//! Build only in out/. An attempt can be a whole pret tree, a unified
//! diff against the built tree, or a lift cut.
use crate::book::{GameEntry, data};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const OUT: &str = "out/mod-bench";

/// Why a command ended without a verdict of its own.
#[derive(Debug, PartialEq)]
pub struct Failed {
    pub why: String,
    /// Nothing is wrong with the lift: this machine lacks the memory or a
    /// file from outside the repo. The program exits 75.
    pub could_not_run: bool,
}

impl Failed {
    pub fn could_not_run(why: String) -> Self {
        Self {
            why,
            could_not_run: true,
        }
    }
}

impl From<String> for Failed {
    fn from(why: String) -> Self {
        Self {
            why,
            could_not_run: false,
        }
    }
}

impl From<&str> for Failed {
    fn from(why: &str) -> Self {
        why.to_string().into()
    }
}

impl From<Failed> for String {
    fn from(failed: Failed) -> Self {
        failed.why
    }
}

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

fn capped(gb: u64) -> Result<Command, Failed> {
    let available = available_mb()? / 1024;
    if available < gb + 3 {
        return Err(Failed::could_not_run(format!(
            "only {available} GB available, need {} GB; try again later",
            gb + 3
        )));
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
        let edit = |file: &str, with: &dyn Fn(&str) -> Result<String, String>| {
            let path = dir.join(file);
            let src = fs::read_to_string(&path).map_err(|e| e.to_string())?;
            put(&path, with(&src)?.as_bytes())
        };
        edit("src/main.rs", &hosted)?;
        edit("Cargo.toml", &|src| Ok(profiled(src, "bench")))?;
        put(&dir.join("src/bench_host.rs"), HOST.as_bytes())?;
    }
    Ok(compile(&dir, "bench")?)
}

/// Use an existing stock guest-layout crate without modifying it.
pub fn stock(base: &Path, game: &GameEntry) -> Result<PathBuf, Failed> {
    if crate::book::read(&base.join("rom.gba"))? != crate::book::read(&game.rom())? {
        return Err("stock lift and game ROM differ".into());
    }
    let dir = Path::new(OUT).join("stock");
    copy_crate(base, &dir, "compare", Vec::new())?;
    compile(&dir, "compare")
}

const HOST: &str = include_str!("host.rs");

/// The lift's main.rs with the benchmark host in place of its own.
fn hosted(main: &str) -> Result<String, String> {
    let entry = "native_host::main(NAME, true, Game::new,";
    if !main.contains(entry) {
        return Err("missing guest-layout native entry".into());
    }
    Ok(
        main.replacen(entry, "native_host::main(NAME, true, bench_host::make,", 1)
            + "\nmod bench_host;\n",
    )
}

/// The lift's Cargo.toml with a profile that builds the crate quickly.
fn profiled(cargo: &str, name: &str) -> String {
    format!(
        "{cargo}\n[profile.release.package.gbaa-native-{name}]\nopt-level = 0\nincremental = true\n"
    )
}

/// Write a file unless it already says this: a new time on an unchanged
/// source makes cargo build the whole crate again, which takes minutes.
fn put(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// The justfile's `build-recompiled`, without just: the harness runs this
/// where there may be none.
fn compile(dir: &Path, name: &str) -> Result<PathBuf, Failed> {
    run(capped(7)?
        .args(["cargo", "build", "-q", "--release", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .args(["--target-dir", "target/recompiled"])
        // `compare-lift --score` prints one line.
        .stdout(std::io::stderr()))?;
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
    for file in ["rom.gba", "build.rs", "pcs.txt"] {
        let bytes = fs::read(base.join(file)).map_err(|e| format!("{file}: {e}"))?;
        put(&dir.join(file), &bytes)?;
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
        if file.file_name() == "main.rs" {
            src = hosted(&src)?;
        }
        put(&dir.join("src").join(file.file_name()), src.as_bytes())?;
    }
    if !pending.is_empty() {
        return Err("original cut differs from supplied stock lift".into());
    }
    put(&dir.join("src/bench_host.rs"), HOST.as_bytes())?;
    let src = fs::read_to_string(base.join("Cargo.toml")).map_err(|e| e.to_string())?;
    let name = src
        .lines()
        .find_map(|l| l.strip_prefix("name = \""))
        .ok_or("missing crate name")?
        .trim_end_matches('"');
    let cargo = src.replace(name, &format!("gbaa-native-{kind}"));
    put(&dir.join("Cargo.toml"), profiled(&cargo, kind).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_made_again_touches_only_what_changed() {
        let root = std::env::temp_dir().join(format!("gbaa-copy-crate-{}", std::process::id()));
        let (base, dir) = (root.join("lift"), root.join("stock"));
        fs::create_dir_all(base.join("src")).unwrap();
        for (file, text) in [
            ("rom.gba", "rom"),
            ("build.rs", "fn main() {}"),
            ("pcs.txt", ""),
            ("Cargo.toml", "name = \"gbaa-native-emerald\"\n"),
            (
                "src/main.rs",
                "fn main() { native_host::main(NAME, true, Game::new, 0) }",
            ),
            ("src/a.rs", "one"),
        ] {
            fs::write(base.join(file), text).unwrap();
        }
        let files = [
            "rom.gba",
            "build.rs",
            "pcs.txt",
            "Cargo.toml",
            "src/main.rs",
            "src/bench_host.rs",
            "src/a.rs",
        ];
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1);
        let copy = || {
            copy_crate(&base, &dir, "compare", Vec::new()).unwrap();
            let mut fresh = Vec::new();
            for name in files {
                let file = fs::File::options()
                    .write(true)
                    .open(dir.join(name))
                    .unwrap();
                if file.metadata().unwrap().modified().unwrap() != old {
                    fresh.push(name);
                    file.set_modified(old).unwrap();
                }
            }
            fresh
        };
        assert_eq!(copy(), files);
        assert!(copy().is_empty());
        fs::write(base.join("src/a.rs"), "two").unwrap();
        assert_eq!(copy(), ["src/a.rs"]);
        let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap();
        assert_eq!(read("src/a.rs"), "two");
        assert!(read("src/main.rs").contains("bench_host::make"));
        assert!(read("Cargo.toml").contains("release.package.gbaa-native-compare]"));
        fs::remove_dir_all(root).unwrap();
    }
}
