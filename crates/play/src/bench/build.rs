//! Build only in out/. An attempt can be a whole pret tree, a unified
//! diff against the built tree, or a lift cut.
use crate::book::{GameEntry, data};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const OUT: &str = "out/mod-bench";

fn run(cmd: &mut Command) -> Result<(), String> {
    let status = cmd.status().map_err(|e| format!("{cmd:?}: {e}"))?;
    if !status.success() {
        return Err(format!("{cmd:?}: {status}"));
    }
    Ok(())
}

/// MB of memory available, as `free`'s last column says it.
pub fn available_mb() -> Result<u64, String> {
    let info = fs::read_to_string("/proc/meminfo").map_err(|e| format!("/proc/meminfo: {e}"))?;
    info.lines()
        .find_map(|l| l.strip_prefix("MemAvailable:"))
        .and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok())
        .map(|kb| kb / 1024)
        .ok_or_else(|| "cannot read available memory".into())
}

fn capped(gb: u64) -> Result<Command, String> {
    let available = available_mb()? / 1024;
    if available < gb + 3 {
        return Err(format!("only {available} GB available, need {} GB", gb + 3));
    }
    let mut cmd = Command::new("scripts/build-lock");
    cmd.env("CARGO_BUILD_JOBS", "6").args([
        "systemd-run",
        "--user",
        "--scope",
        "-q",
        "-p",
        "MemorySwapMax=0",
        "-p",
        &format!("MemoryMax={}G", available - 3),
    ]);
    Ok(cmd)
}

pub fn c(attempt: &Path) -> Result<PathBuf, String> {
    let dir = Path::new(OUT).join(format!("pret-{}", std::process::id()));
    let stock = data("src/pokeemerald");
    let source = if attempt.is_dir() { attempt } else { &stock };
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let result = (|| {
        run(Command::new("rsync")
            .args(["-a", "--exclude=.git"])
            .arg(source.join("."))
            .arg(&dir))?;
        if !attempt.is_dir() {
            run(Command::new("patch")
                .args(["-p1", "--batch", "--forward", "-d"])
                .arg(&dir)
                .stdin(fs::File::open(attempt).map_err(|e| e.to_string())?))?;
        }
        let tc = data("toolchains/arm-gnu-toolchain-15.2.rel1-x86_64-arm-none-eabi");
        run(capped(3)?
            .args(["make", "-s", "-j6", "-C"])
            .arg(&dir)
            .env("DEVKITARM", tc)
            .stdout(Stdio::null()))?;
        for ext in ["gba", "elf"] {
            let file = format!("pokeemerald.{ext}");
            fs::copy(dir.join(&file), Path::new(OUT).join(&file)).map_err(|e| e.to_string())?;
        }
        Ok(Path::new(OUT).join("pokeemerald.gba"))
    })();
    fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
    result
}

pub fn lift(game: &GameEntry, attempt: &Path) -> Result<PathBuf, String> {
    let dir = Path::new(OUT).join("native");
    if let Some(base) = std::env::var_os("GBAA_BENCH_BASE") {
        from_stock(Path::new(&base), &dir, attempt)?;
    } else {
        let log = fs::File::create(Path::new(OUT).join("lift.log")).map_err(|e| e.to_string())?;
        run(capped(7)?
            .arg("target/release/gbaa-lift")
            .arg(game.rom())
            .arg(&dir)
            .args([
                "--name",
                "bench",
                "--holes",
                "mods/emerald/holes.toml",
                "--replace",
            ])
            .arg(attempt.join("replace.toml"))
            .stdout(log))?;
    }
    compile(&dir, "bench")
}

/// Use an existing stock guest-layout crate without modifying it.
pub fn stock(base: &Path, game: &GameEntry) -> Result<PathBuf, String> {
    if crate::book::read(&base.join("rom.gba"))? != crate::book::read(&game.rom())? {
        return Err("stock lift and game ROM differ".into());
    }
    let dir = Path::new(OUT).join("stock");
    copy_crate(base, &dir, "compare", Vec::new())?;
    compile(&dir, "compare")
}

fn compile(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let main = dir.join("src/main.rs");
    let src = fs::read_to_string(&main).map_err(|e| e.to_string())?;
    let entry = "native_host::main(NAME, true, Game::new,";
    if !src.contains(entry) {
        return Err("missing guest-layout native entry".into());
    }
    fs::write(
        main,
        src.replacen(entry, "native_host::main(NAME, true, bench_host::make,", 1)
            + "\nmod bench_host;\n",
    )
    .map_err(|e| e.to_string())?;
    fs::write(dir.join("src/bench_host.rs"), include_str!("host.rs")).map_err(|e| e.to_string())?;
    let cargo = dir.join("Cargo.toml");
    let profile = fs::read_to_string(&cargo).map_err(|e| e.to_string())?;
    fs::write(
        cargo,
        profile + &format!("\n[profile.release.package.gbaa-native-{name}]\nopt-level = 0\nincremental = true\n"),
    )
    .map_err(|e| e.to_string())?;
    run(Command::new("just")
        .arg("build-recompiled")
        .arg(dir)
        // `compare-lift --score` prints one line.
        .stdout(std::io::stderr())
        .env("GBAA_GEN_NEED_GB", "7"))?;
    Ok(format!("target/recompiled/release/gbaa-native-{name}").into())
}
// For repeated tries the OUT of the original --cut is already the
// complete stock crate. Reuse it only for exact copies of that print,
// performing the same whole-function substitution as --replace.
fn from_stock(base: &Path, dir: &Path, attempt: &Path) -> Result<(), String> {
    use codegen::{
        names::sha1_hex,
        native::{Holes, cut},
    };
    let manifest = attempt.join("replace.toml");
    let holes = Holes::parse(&fs::read_to_string(&manifest).map_err(|e| e.to_string())?)?;
    let (cuts, orig) = cut::read_files(&manifest, &holes.cut_files)?;
    if cuts.is_empty()
        || holes.cut_rom != Some(sha1_hex(&crate::book::read(&base.join("rom.gba"))?))
    {
        return Err("expected cuts of this ROM".into());
    }
    let mut pending = Vec::new();
    for (key, text) in cuts {
        let original = fs::read_to_string(orig.get(&key).ok_or("cut needs orig/")?)
            .map_err(|e| e.to_string())?;
        let (_, body) = original.split_once("\n\n").ok_or("no cut header")?;
        if cut::with_head(body) != original || !body.contains(&format!("pub fn x_{key:08x}(")) {
            return Err(format!("invalid original cut {key:#x}"));
        }
        pending.push((body.to_string(), text));
    }
    copy_crate(base, dir, "bench", pending)
}

fn copy_crate(
    base: &Path,
    dir: &Path,
    kind: &str,
    mut pending: Vec<(String, String)>,
) -> Result<(), String> {
    fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
    for file in ["rom.gba", "Cargo.toml", "build.rs", "pcs.txt"] {
        fs::copy(base.join(file), dir.join(file)).map_err(|e| e.to_string())?;
    }
    for file in fs::read_dir(base.join("src")).map_err(|e| e.to_string())? {
        let file = file.map_err(|e| e.to_string())?;
        let mut src = fs::read_to_string(file.path()).map_err(|e| e.to_string())?;
        pending.retain(|(body, text)| {
            if !src.contains(body) {
                return true;
            }
            src = src.replacen(body, text, 1);
            false
        });
        fs::write(dir.join("src").join(file.file_name()), src).map_err(|e| e.to_string())?;
    }
    if !pending.is_empty() {
        return Err("original cut differs from supplied stock lift".into());
    }
    let cargo = dir.join("Cargo.toml");
    let src = fs::read_to_string(&cargo).map_err(|e| e.to_string())?;
    let name = src
        .lines()
        .find_map(|l| l.strip_prefix("name = \""))
        .ok_or("missing crate name")?
        .trim_end_matches('"');
    fs::write(cargo, src.replace(name, &format!("gbaa-native-{kind}")))
        .map_err(|e| e.to_string())?;
    Ok(())
}
