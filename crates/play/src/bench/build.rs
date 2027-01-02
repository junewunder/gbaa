//! Build only in out/. An attempt can be a whole pret tree, a unified
//! diff against the built tree, or a lift cut.
use crate::book::{GameEntry, data};
use play::cuts::{self, put};
use std::collections::BTreeMap;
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

/// The programs that compare-lift plays, built.
pub struct Bins {
    pub lift: PathBuf,
    /// The same with junk in the frames of its functions (`bench::ram`). None
    /// compares no RAM.
    pub filled: Option<PathBuf>,
}

impl Bins {
    /// How many play a case at once.
    pub fn hosts(&self) -> u64 {
        1 + u64::from(self.filled.is_some())
    }
}

/// The lift at `base`, with the benchmark's host, in copies of its own for
/// each game.
pub fn stock(base: &Path, game: &GameEntry) -> Result<Bins, Failed> {
    of_game(base, game)?;
    let functions = std::path::absolute(base.join("game")).map_err(|e| e.to_string())?;
    let one = |kind: &str, features: &[&str]| {
        let kind = format!("{kind}-{}", game.name);
        let dir = Path::new(OUT).join(&kind);
        copy_program(base, &dir, &kind, &functions, NEW)?;
        compile(&dir, &kind, features)
    };
    Ok(Bins {
        lift: one("compare", &[])?,
        filled: Some(one("filled", &["--features", "fill"])?),
    })
}

/// The lift at `base`, each of whose functions counts when it starts, for the
/// host to send (`GBAA_COUNT`). With the program, each count's function, by
/// its key.
pub fn counting(base: &Path, game: &GameEntry) -> Result<(PathBuf, Vec<u32>), Failed> {
    of_game(base, game)?;
    let kind = format!("count-{}", game.name);
    let dir = Path::new(OUT).join(&kind);
    let keys = counted(base, &dir, &kind)?;
    Ok((compile(&dir, &kind, &[])?, keys))
}

fn of_game(base: &Path, game: &GameEntry) -> Result<(), String> {
    if crate::book::read(&base.join("rom.gba"))? != crate::book::read(&game.rom())? {
        return Err("the lift and the game's ROM differ".into());
    }
    Ok(())
}

/// A copy of the program at `base` in `dir`, with functions of its own that
/// count, each at its key's place in the keys given back.
fn counted(base: &Path, dir: &Path, kind: &str) -> Result<Vec<u32>, String> {
    let entries = read_text(&base.join("game/src/entries.rs"))?;
    let keys: BTreeMap<&str, u32> = entries.lines().filter_map(entry).collect();
    let mut places: Vec<u32> = keys.values().copied().collect();
    places.sort_unstable();
    places.dedup();
    let (from, to) = (base.join("game"), dir.join("game"));
    let mut files = vec![PathBuf::from("Cargo.toml")];
    let mut folders = vec![PathBuf::from("src")];
    while let Some(folder) = folders.pop() {
        let at = from.join(&folder);
        let say = |e: std::io::Error| format!("{}: {e}", at.display());
        fs::create_dir_all(to.join(&folder)).map_err(say)?;
        for file in fs::read_dir(&at).map_err(say)? {
            let file = file.map_err(say)?;
            let is_dir = file.file_type().map_err(say)?.is_dir();
            if is_dir { &mut folders } else { &mut files }.push(folder.join(file.file_name()));
        }
    }
    for file in files {
        let mut text = read_text(&from.join(&file))?;
        if file == Path::new("src/lib.rs") {
            text += "pub mod ran;\n";
        } else if file.starts_with("src/code") {
            text = counts(&text, &keys, &places);
        } else if file == Path::new("Cargo.toml") {
            // Cargo would take it for the one it is a copy of.
            let name = crate_name(&text)?.to_string();
            text = text.replacen(&name, &format!("gbaa-native-{kind}-game"), 1);
        }
        put(&to.join(&file), text.as_bytes())?;
    }
    put(&to.join("src/ran.rs"), RAN.as_bytes())?;
    let game = std::path::absolute(&to).map_err(|e| e.to_string())?;
    copy_program(base, dir, kind, &game, NEW_COUNTS)?;
    Ok(places)
}

const RAN: &str = "\
//! How often each function started, by its place among the keys.
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

pub static RAN: [AtomicU32; 1 << 16] = [const { AtomicU32::new(0) }; 1 << 16];

pub fn ran(place: usize) {
    RAN[place].fetch_add(1, Relaxed);
}
";

/// The name and the key of a line of a printed game's `ALL`:
/// `(0x08000101, |r, g| { let x = name(`.
fn entry(line: &str) -> Option<(&str, u32)> {
    let (key, rest) = line
        .trim_start()
        .strip_prefix("(0x")?
        .split_once(", |r, g| { ")?;
    let (name, _) = rest
        .strip_prefix("let x = ")
        .unwrap_or(rest)
        .split_once('(')?;
    Some((name, u32::from_str_radix(key, 16).ok()?))
}

/// A module whose functions count.
fn counts(src: &str, keys: &BTreeMap<&str, u32>, places: &[u32]) -> String {
    let mut out = String::with_capacity(src.len() + src.len() / 16);
    for line in src.split_inclusive('\n') {
        out += line;
        let starts = line.trim_end().ends_with('{');
        let name = line.strip_prefix("pub fn ").filter(|_| starts);
        let name = name.and_then(|l| l.split_once('('));
        let key = name.and_then(|(name, _)| keys.get(name));
        if let Some(place) = key.and_then(|key| places.binary_search(key).ok()) {
            out += &format!("    crate::ran::ran({place});\n");
        }
    }
    out
}

fn read_text(at: &Path) -> Result<String, String> {
    fs::read_to_string(at).map_err(|e| format!("{}: {e}", at.display()))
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

fn low_sp() -> u32 {
    u32::MAX
}

static RAN: &[std::sync::atomic::AtomicU32] = &[];
";
const NEW: &str = r#"
use console::Machine as Game;

fn ram(g: &mut Game) -> &mut [u8] {
    g.ram()
}

#[cfg(feature = "fill")]
fn low_sp() -> u32 {
    guest::LOW_SP.load(Relaxed)
}
#[cfg(not(feature = "fill"))]
fn low_sp() -> u32 {
    u32::MAX
}

static RAN: &[std::sync::atomic::AtomicU32] = &[];
"#;
/// The same for functions that count.
const NEW_COUNTS: &str = r#"
use console::Machine as Game;

fn ram(g: &mut Game) -> &mut [u8] {
    g.ram()
}

#[cfg(feature = "fill")]
fn low_sp() -> u32 {
    guest::LOW_SP.load(Relaxed)
}
#[cfg(not(feature = "fill"))]
fn low_sp() -> u32 {
    u32::MAX
}

static RAN: &[std::sync::atomic::AtomicU32] = &game::ran::RAN;
"#;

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
    cuts::copy(base, dir, edits, &|file, src| match file {
        "main.rs" => hosted(&src),
        _ => Ok(src),
    })?;
    put(&dir.join("src/bench_host.rs"), host(TODAYS).as_bytes())?;
    let src = fs::read_to_string(base.join("Cargo.toml")).map_err(|e| e.to_string())?;
    let cargo = src.replace(crate_name(&src)?, &format!("gbaa-native-{kind}"));
    put(&dir.join("Cargo.toml"), profiled(&cargo, kind).as_bytes())
}

/// The program at `base` in `dir`, with the benchmark's host (`has` as in
/// [`host`]) and its functions from `game`: where they are, or a copy.
fn copy_program(base: &Path, dir: &Path, kind: &str, game: &Path, has: &str) -> Result<(), String> {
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
    put(&dir.join("src/bench_host.rs"), host(has).as_bytes())?;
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
    // What the host names, as the console has them.
    for name in ["native-host", "runtime"] {
        let at = crates.join(name);
        let at = at.to_str().ok_or_else(odd)?;
        on.insert(name.into(), toml::toml! { path = at }.into());
    }
    let package = crate_name(&read_text(&game.join("Cargo.toml"))?)?.to_string();
    let at = game.to_str().ok_or_else(odd)?;
    let game = toml::toml! {
        path = at
        package = package
    };
    on.insert("game".into(), game.into());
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

    /// A printed game's program in `base`, with a function called by its
    /// address, and one that only hands on to it.
    fn printed(base: &Path) {
        fs::create_dir_all(base.join("src")).unwrap();
        fs::create_dir_all(base.join("game/src/code")).unwrap();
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
                 [dependencies]\ngame = { path = \"game\", package = \"gbaa-native-emerald-game\" }\n\
                 console = { path = \"/r/crates/console\" }\n",
            ),
            (
                "game/Cargo.toml",
                "[package]\nname = \"gbaa-native-emerald-game\"\n\n[lib]\nname = \"game\"\n",
            ),
            ("game/src/lib.rs", "pub mod code;\npub mod entries;\n"),
            (
                "game/src/entries.rs",
                "pub const ALL: &[Entry] = &[\n\
                 \x20   (0x08000201, |r, g| { let x = Two(r.takes(Reg::R0), g); Ok(()) }),\n\
                 \x20   (0x08000101, |r, g| { f_08000100(g)?; r.gives(&[]); Ok(()) }),\n];\n",
            ),
            (
                "game/src/code/a.rs",
                "pub fn f_08000100(g: &mut Game) -> Result<(), Exit> {\n    Ok(())\n}\n\
                 #[stack(0x8)]\npub fn Two(a: u32, g: &mut Game) -> u32 {\n    a\n}\n\
                 pub fn three() {\n}\n",
            ),
        ] {
            fs::write(base.join(file), text).unwrap();
        }
    }

    #[test]
    fn a_printed_game_gets_the_host_and_keeps_its_functions_where_they_are() {
        let root = std::env::temp_dir().join(format!("gbaa-copy-program-{}", std::process::id()));
        let (base, dir) = (root.join("lift"), root.join("compare"));
        printed(&base);
        copy_program(&base, &dir, "compare-x", &base.join("game"), NEW).unwrap();
        let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap();
        assert!(read("src/main.rs").contains("MISSING, bench_host::set)\nmod bench_host;"));
        assert!(read("src/bench_host.rs").contains("g.ram()"));
        let cargo: toml::Table = read("Cargo.toml").parse().unwrap();
        assert_eq!(
            cargo["package"]["name"].as_str(),
            Some("gbaa-native-compare-x")
        );
        let on = |name: &str, what: &str| cargo["dependencies"][name][what].as_str().unwrap();
        assert_eq!(Path::new(on("game", "path")), base.join("game"));
        assert_eq!(on("game", "package"), "gbaa-native-emerald-game");
        assert_eq!(on("runtime", "path"), "/r/crates/runtime");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_function_counts_in_a_copy_that_is_a_package_of_its_own() {
        let root = std::env::temp_dir().join(format!("gbaa-counted-{}", std::process::id()));
        let (base, dir) = (root.join("lift"), root.join("count"));
        printed(&base);
        let keys = counted(&base, &dir, "count-x").unwrap();
        assert_eq!(keys, [0x0800_0101, 0x0800_0201]);
        let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap();
        let code = read("game/src/code/a.rs");
        assert!(
            code.contains("Exit> {\n    crate::ran::ran(0);\n"),
            "{code}"
        );
        assert!(code.contains("u32 {\n    crate::ran::ran(1);\n"), "{code}");
        assert_eq!(code.matches("ran::ran").count(), 2, "{code}");
        assert!(read("game/src/lib.rs").ends_with("pub mod ran;\n"));
        assert!(read("src/bench_host.rs").contains("&game::ran::RAN"));
        let name = "gbaa-native-count-x-game";
        assert_eq!(crate_name(&read("game/Cargo.toml")), Ok(name));
        assert!(read("Cargo.toml").contains(name));
        fs::remove_dir_all(root).unwrap();
    }
}
