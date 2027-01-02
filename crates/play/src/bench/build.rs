//! Build only in out/. An attempt can be a whole pret tree, a unified
//! diff against the built tree, or a lift cut.
use super::replay::Bins;
use crate::book::{GameEntry, data};
use play::cuts::{self, put};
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
        put(&dir.join("src/bench_host.rs"), host(TODAYS).as_bytes())?;
    }
    compile(&dir, "bench", &[])
}

/// The lift at `base`, with the benchmark's host, in a copy of its own for
/// each game.
pub fn stock(base: &Path, game: &GameEntry) -> Result<PathBuf, Failed> {
    copied(base, "compare", game, &[])
}

/// The same of the new lifter's beside it, and with junk in the locals of
/// its functions.
pub fn replay(new: &Path, game: &GameEntry) -> Result<Bins, Failed> {
    Ok(Bins {
        new: copied(new, "new", game, &[])?,
        filled: copied(new, "filled", game, &["--features", "fill"])?,
    })
}

fn copied(base: &Path, kind: &str, game: &GameEntry, features: &[&str]) -> Result<PathBuf, Failed> {
    if crate::book::read(&base.join("rom.gba"))? != crate::book::read(&game.rom())? {
        return Err("the lift and the game's ROM differ".into());
    }
    let kind = format!("{kind}-{}", game.name);
    let dir = Path::new(OUT).join(&kind);
    // The new lifter's (`gbaa-read crate`) has its functions in a crate.
    if base.join("game").is_dir() {
        copy_program(base, &dir, &kind)?;
    } else {
        copy_crate(base, &dir, &kind, Vec::new())?;
    }
    compile(&dir, &kind, features)
}

/// What [`host`] calls a game and its work RAM, in today's lift and in the
/// new lifter's.
const TODAYS: &str = "
use crate::Game;

pub fn make(host: native_host::AnyHost) -> Box<Game> {
    let mut g = Game::new(host);
    set(&mut g);
    g
}

fn ram(g: &mut Game) -> &mut [u8] {
    &mut g.ram[..]
}
";
const NEW: &str = "
use console::Machine as Game;

fn ram(g: &mut Game) -> &mut [u8] {
    g.ram()
}
";

/// The benchmark's host, for a lift with these.
fn host(has: &str) -> String {
    [include_str!("host.rs"), has].concat()
}

/// Today's lift's main.rs with the benchmark host in place of its own.
fn hosted(main: &str) -> Result<String, String> {
    with_host(
        main,
        "native_host::main(NAME, true, Game::new,",
        "native_host::main(NAME, true, bench_host::make,",
    )
}

/// A main.rs with `old`, where it starts the game, as `new`.
fn with_host(main: &str, old: &str, new: &str) -> Result<String, String> {
    if !main.contains(old) {
        return Err(format!("no `{old}` in the lift's main.rs"));
    }
    Ok(main.replacen(old, new, 1) + "\nmod bench_host;\n")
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
    copy_crate(base, dir, "bench", cuts::read(base, attempt)?)
}

fn copy_crate(base: &Path, dir: &Path, kind: &str, edits: cuts::Edits) -> Result<(), String> {
    cuts::copy(base, dir, edits, &hosted)?;
    put(&dir.join("src/bench_host.rs"), host(TODAYS).as_bytes())?;
    let src = fs::read_to_string(base.join("Cargo.toml")).map_err(|e| e.to_string())?;
    let cargo = src.replace(crate_name(&src)?, &format!("gbaa-native-{kind}"));
    put(&dir.join("Cargo.toml"), profiled(&cargo, kind).as_bytes())
}

/// The program at `base` in `dir`, with the benchmark's host. Its functions
/// stay where they are, so they are compiled once for all of them.
fn copy_program(base: &Path, dir: &Path, kind: &str) -> Result<(), String> {
    let read = |file: &str| {
        let at = base.join(file);
        fs::read(&at).map_err(|e| format!("{}: {e}", at.display()))
    };
    let text = |file: &str| {
        String::from_utf8(read(file)?).map_err(|e| format!("{}: {e}", base.join(file).display()))
    };
    fs::create_dir_all(dir.join("src")).map_err(|e| format!("{}: {e}", dir.display()))?;
    for file in ["rom.gba", "src/hand.rs"] {
        put(&dir.join(file), &read(file)?)?;
    }
    let main = with_host(
        &text("src/main.rs")?,
        "console::main(env!(\"CARGO_PKG_NAME\"), &all, game::entries::MISSING)",
        "console::main_with(env!(\"CARGO_PKG_NAME\"), &all, game::entries::MISSING, bench_host::set)",
    )?;
    put(&dir.join("src/main.rs"), main.as_bytes())?;
    put(&dir.join("src/bench_host.rs"), host(NEW).as_bytes())?;
    let mut cargo: toml::Table = text("Cargo.toml")?
        .parse()
        .map_err(|e| format!("{}: {e}", base.join("Cargo.toml").display()))?;
    let odd = || {
        format!(
            "{}: not a printed game's",
            base.join("Cargo.toml").display()
        )
    };
    let package = cargo.get_mut("package").and_then(toml::Value::as_table_mut);
    package
        .ok_or_else(odd)?
        .insert("name".into(), format!("gbaa-native-{kind}").into());
    let on = (cargo.get_mut("dependencies"))
        .and_then(toml::Value::as_table_mut)
        .ok_or_else(odd)?;
    let console = on.get("console").and_then(|c| c.get("path"));
    let crates = (console.and_then(toml::Value::as_str))
        .and_then(|at| Path::new(at).parent())
        .ok_or_else(odd)?
        .to_path_buf();
    let game = std::path::absolute(base.join("game")).map_err(|e| e.to_string())?;
    // What the host names, as the console has them.
    for (name, at) in [
        ("game", game),
        ("native-host", crates.join("native-host")),
        ("runtime", crates.join("runtime")),
    ] {
        let at = at.to_str().ok_or_else(odd)?;
        on.insert(name.into(), toml::toml! { path = at }.into());
    }
    put(&dir.join("Cargo.toml"), cargo.to_string().as_bytes())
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

    #[test]
    fn a_printed_game_gets_the_host_and_keeps_its_functions_where_they_are() {
        let root = std::env::temp_dir().join(format!("gbaa-copy-program-{}", std::process::id()));
        let (base, dir) = (root.join("lift"), root.join("compare"));
        fs::create_dir_all(base.join("src")).unwrap();
        for (file, text) in [
            ("rom.gba", "rom"),
            ("src/hand.rs", "hand"),
            (
                "src/main.rs",
                "console::main(env!(\"CARGO_PKG_NAME\"), &all, game::entries::MISSING)",
            ),
            (
                "Cargo.toml",
                "[package]\nname = \"gbaa-native-emerald\"\n[features]\nfill = [\"game/fill\"]\n\
                 [dependencies]\ngame = { path = \"game\" }\n\
                 console = { path = \"/r/crates/console\" }\n",
            ),
        ] {
            fs::write(base.join(file), text).unwrap();
        }
        copy_program(&base, &dir, "compare-x").unwrap();
        let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap();
        assert!(read("src/main.rs").contains("MISSING, bench_host::set)\nmod bench_host;"));
        assert!(read("src/bench_host.rs").contains("g.ram()"));
        let cargo: toml::Table = read("Cargo.toml").parse().unwrap();
        assert_eq!(
            cargo["package"]["name"].as_str(),
            Some("gbaa-native-compare-x")
        );
        let path = |name: &str| cargo["dependencies"][name]["path"].as_str().unwrap();
        assert_eq!(Path::new(path("game")), base.join("game"));
        assert_eq!(path("runtime"), "/r/crates/runtime");
        fs::remove_dir_all(root).unwrap();
    }
}
