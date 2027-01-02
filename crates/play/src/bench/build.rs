//! Build only in out/. An attempt can be a whole pret tree, a unified
//! diff against the built tree, or a lift cut.
use super::replay::Bins;
use crate::book::{GameEntry, data};
use codegen::names::SourceMap;
use play::cuts::{self, put};
use std::collections::HashMap;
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

pub fn c(attempt: &Path) -> Result<PathBuf, Failed> {
    let dir = Path::new(OUT).join(format!("pret-{}", std::process::id()));
    let stock = data("src/pokeemerald");
    let source = if attempt.is_dir() { attempt } else { &stock };
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let result = (|| -> Result<PathBuf, Failed> {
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

pub fn lift(game: &GameEntry, attempt: &Path) -> Result<PathBuf, Failed> {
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
    compile(&dir, "bench", &[])
}

/// Use an existing stock guest-layout crate without modifying it. Each game
/// has a copy and a program of its own.
pub fn stock(base: &Path, game: &GameEntry) -> Result<PathBuf, Failed> {
    if crate::book::read(&base.join("rom.gba"))? != crate::book::read(&game.rom())? {
        return Err("stock lift and game ROM differ".into());
    }
    let kind = format!("compare-{}", game.name);
    let dir = Path::new(OUT).join(&kind);
    copy_crate(base, &dir, &kind, Vec::new(), &as_is)?;
    compile(&dir, &kind, &[])
}

/// The crate at `base`, and every function counts when it starts, for the
/// host to send (`GBAA_COUNT`). With the program, each count's function, by
/// its key: those whose address the name or `map` gives.
pub fn counting(
    base: &Path,
    game: &GameEntry,
    map: &SourceMap,
) -> Result<(PathBuf, Vec<u32>), Failed> {
    if crate::book::read(&base.join("rom.gba"))? != crate::book::read(&game.rom())? {
        return Err("the lift is of another ROM".into());
    }
    let named = map.functions.iter().map(|(key, f)| (f.name.as_str(), *key));
    let named: HashMap<&str, u32> = named.collect();
    let mut keys = Vec::new();
    for file in fs::read_dir(base.join("src")).map_err(|e| e.to_string())? {
        let path = file.map_err(|e| e.to_string())?.path();
        let src = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        keys.extend(src.lines().filter_map(|line| function(line, &named)));
    }
    keys.sort_unstable();
    keys.dedup();
    let kind = format!("count-{}", game.name);
    let dir = Path::new(OUT).join(&kind);
    let each = |src: String| counted(&src, &named, &keys);
    copy_crate(base, &dir, &kind, Vec::new(), &each)?;
    Ok((compile(&dir, &kind, &[])?, keys))
}

/// The key of the function whose own code starts after this line. It may be
/// in any of its forms: the others are a line each, and hand on to it.
fn function(line: &str, named: &HashMap<&str, u32>) -> Option<u32> {
    let (name, rest) = line.strip_prefix("pub fn ")?.split_once('(')?;
    if !rest.starts_with("g: &mut Game") || !line.trim_end().ends_with(" {") {
        return None;
    }
    match name.strip_prefix("f_").or(name.strip_prefix("x_")) {
        Some(key) if key.len() == 8 => u32::from_str_radix(key, 16).ok(),
        _ => named.get(name).copied(),
    }
}

/// A module whose functions count, each at its key's place in `keys`.
fn counted(src: &str, named: &HashMap<&str, u32>, keys: &[u32]) -> String {
    let mut out = String::with_capacity(src.len() + src.len() / 16);
    for line in src.split_inclusive('\n') {
        let place = function(line, named).and_then(|key| keys.binary_search(&key).ok());
        out += line;
        if let Some(i) = place {
            out += &format!("    crate::bench_host::ran({i});\n");
        }
    }
    out
}

fn as_is(src: String) -> String {
    src
}

/// A crate with the new lifter's functions (`scripts/lift`), and the same with junk in the
/// locals of its functions.
pub fn replay(new: &Path, game: &GameEntry) -> Result<Bins, Failed> {
    if crate::book::read(&new.join("rom.gba"))? != crate::book::read(&game.rom())? {
        return Err("new lift and game ROM differ".into());
    }
    let one = |kind: &str, features: &[&str]| {
        let kind = format!("{kind}-{}", game.name);
        let dir = Path::new(OUT).join(&kind);
        copy_crate(new, &dir, &kind, Vec::new(), &as_is)?;
        compile(&dir, &kind, features)
    };
    Ok(Bins {
        new: one("new", &[])?,
        filled: one("filled", &["--features", "fill"])?,
    })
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
pub fn profiled(cargo: &str, name: &str) -> String {
    format!(
        "{cargo}\n[profile.release.package.gbaa-native-{name}]\nopt-level = 0\nincremental = true\n"
    )
}

/// The justfile's `build-recompiled`, without just: the harness runs this
/// where there may be none.
fn compile(dir: &Path, name: &str, features: &[&str]) -> Result<PathBuf, Failed> {
    run(capped(7)?
        .args(["cargo", "build", "-q", "--release", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .args(["--target-dir", "target/recompiled"])
        .args(features)
        // `compare-lift --score` prints one line.
        .stdout(std::io::stderr()))?;
    Ok(format!("target/recompiled/release/gbaa-native-{name}").into())
}
// For repeated tries the OUT of the original --cut is already the
// complete stock crate. Reuse it only for exact copies of that print,
// performing the same whole-function substitution as --replace.
fn from_stock(base: &Path, dir: &Path, attempt: &Path) -> Result<(), String> {
    copy_crate(base, dir, "bench", cuts::read(base, attempt)?, &as_is)
}

fn copy_crate(
    base: &Path,
    dir: &Path,
    kind: &str,
    edits: cuts::Edits,
    each: &dyn Fn(String) -> String,
) -> Result<(), String> {
    cuts::copy(base, dir, edits, &|file, src| match file {
        "main.rs" => hosted(&src),
        _ => Ok(each(src)),
    })?;
    put(&dir.join("src/bench_host.rs"), HOST.as_bytes())?;
    let src = fs::read_to_string(base.join("Cargo.toml")).map_err(|e| e.to_string())?;
    let cargo = src.replace(crate_name(&src)?, &format!("gbaa-native-{kind}"));
    // The new lifter's functions, which stay where they are.
    let game = std::path::absolute(base.join("game")).map_err(|e| e.to_string())?;
    let cargo = cargo.replace("path = \"game\"", &format!("path = \"{}\"", game.display()));
    put(&dir.join("Cargo.toml"), profiled(&cargo, kind).as_bytes())
}

/// The package a lift's Cargo.toml names.
pub fn crate_name(cargo: &str) -> Result<&str, String> {
    let name = cargo.lines().find_map(|l| l.strip_prefix("name = \""));
    Ok(name.ok_or("missing crate name")?.trim_end_matches('"'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_function_counts_once_and_not_what_hands_on_to_it() {
        let src = "pub fn f_08000101(g: &mut Game) -> u32 { x_08000101(g, Regs::new()) }\n\
            pub fn x_08000101(g: &mut Game, s: Regs) -> u32 {\n    return 1;\n}\n\
            pub fn x_08000201(g: &mut Game, s: Regs) -> u32 { Two(g) }\n\
            pub fn Two(g: &mut Game) -> u32 {\n    return 2;\n}\n\
            pub fn Three(g: &mut Game) {\n}\n\
            pub fn rom_at(o: usize) -> u32 {\n}\n";
        let named = HashMap::from([("Two", 0x0800_0201), ("rom_at", 0x0800_0301)]);
        let keys: Vec<u32> = src.lines().filter_map(|l| function(l, &named)).collect();
        assert_eq!(keys, [0x0800_0101, 0x0800_0201]);
        let out = counted(src, &named, &keys);
        assert!(out.contains("{\n    crate::bench_host::ran(0);\n    return 1;"));
        assert!(out.contains("{\n    crate::bench_host::ran(1);\n    return 2;"));
        assert_eq!(out.matches("bench_host").count(), 2);
    }

    #[test]
    fn a_copy_made_again_touches_only_what_changed() {
        let root = std::env::temp_dir().join(format!("gbaa-copy-crate-{}", std::process::id()));
        let (base, dir) = (root.join("lift"), root.join("stock"));
        fs::create_dir_all(base.join("src")).unwrap();
        for (file, text) in [
            ("rom.gba", "rom"),
            ("build.rs", "fn main() {}"),
            ("pcs.txt", ""),
            (
                "Cargo.toml",
                "name = \"gbaa-native-emerald\"\ngame = { path = \"game\" }\n",
            ),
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
            copy_crate(&base, &dir, "compare", Vec::new(), &as_is).unwrap();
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
        let game = format!("path = \"{}\"", base.join("game").display());
        assert!(read("Cargo.toml").contains(&game));
        fs::remove_dir_all(root).unwrap();
    }
}
