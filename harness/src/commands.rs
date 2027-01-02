//! gbaa's own commands, which the factory's checks and jobs run and june
//! can run by hand: `gbaa check`, `gbaa lift`, `gbaa native-route`,
//! `gbaa compare-lift`, `gbaa replay`, `gbaa pret-gate`, `gbaa pret-score`,
//! `gbaa pret-score-ci` and `gbaa lift-metrics`. Each but `compare-lift` and
//! `replay`, which have no recipe, does what the justfile recipe of the same
//! name does, without just. They keep what the recipes guaranteed: every compile
//! takes the machine's build lock (`scripts/build-lock`, at
//! CARGO_BUILD_JOBS=6), and a heavy tool runs under a memory cap of its own
//! (the justfile's `{{cap}}`: a `systemd-run --scope` with MemoryMax and no
//! swap, skipped when FACTORY_CAPPED_IN is set, since the caller's scope
//! already caps it, or off Linux).
//!
//! The justfile's recipes stay as june's tooling; a change to one of the
//! recipes this file mirrors belongs here too.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A command that did not succeed: the exit code to end with and why.
#[derive(Debug, PartialEq, Eq)]
pub struct Failed {
    pub code: i32,
    pub why: String,
}

/// Exit code for "could not run here" (no ROM, too little RAM): no verdict,
/// as wf and `just unit` read it.
pub const COULD_NOT_RUN: i32 = 75;

pub type Done = Result<(), Failed>;

pub(crate) fn failed(code: i32, why: impl Into<String>) -> Failed {
    Failed {
        code,
        why: why.into(),
    }
}

/// The checkout the commands run in, and how they cap.
pub struct Repo {
    pub root: PathBuf,
    pub state_dir: PathBuf,
    pub data: PathBuf,
    /// The caller already caps this process (FACTORY_CAPPED_IN is set), or
    /// there is no systemd (off Linux): a heavy tool runs without a scope.
    pub uncapped: bool,
}

impl Repo {
    pub fn at(root: &Path) -> Repo {
        let capped_in = std::env::var_os("FACTORY_CAPPED_IN").is_some_and(|v| !v.is_empty());
        Repo {
            root: root.to_path_buf(),
            state_dir: root.join(".wf"),
            data: crate::data_dir(),
            uncapped: capped_in || !cfg!(target_os = "linux"),
        }
    }

    /// `env CARGO_BUILD_JOBS=6 scripts/build-lock WORDS…`: the justfile's
    /// `{{lock}}`.
    pub fn locked<S: AsRef<OsStr>>(&self, words: &[S]) -> Command {
        let mut command = Command::new(self.root.join("scripts/build-lock"));
        command
            .args(words)
            .env("CARGO_BUILD_JOBS", "6")
            .current_dir(&self.root);
        command
    }

    /// A compile under the build lock: `cargo ARGS…`.
    pub fn cargo(&self, args: &[&str]) -> Command {
        let mut words = vec!["cargo"];
        words.extend_from_slice(args);
        self.locked(&words)
    }

    /// The justfile's `{{cap}} MemoryMax=MEMORY PROGRAM`: its own scope with
    /// that cap and no swap, or the program alone when [`Repo::uncapped`].
    pub fn capped(&self, memory: &str, program: impl AsRef<OsStr>) -> Command {
        let mut command = if self.uncapped {
            Command::new(program)
        } else {
            let mut scope = Command::new("systemd-run");
            scope
                .args(["--user", "--scope", "-q", "-p", "MemorySwapMax=0", "-p"])
                .arg(format!("MemoryMax={memory}"))
                .arg(program);
            scope
        };
        command.current_dir(&self.root);
        command
    }

    /// A plain command in the checkout, for which rustup installs nothing by
    /// itself (`scripts/build-lock` says why).
    pub fn plain(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(&self.root)
            .env("RUSTUP_AUTO_INSTALL", "0");
        command
    }

    pub fn bin(&self, name: &str) -> PathBuf {
        self.root.join("target/release").join(name)
    }
}

/// Runs a command to its end; its exit code, or 1 when a signal ended it.
pub(crate) fn code_of(command: &mut Command) -> Result<i32, Failed> {
    let started = std::time::Instant::now();
    let status = command
        .status()
        .map_err(|error| failed(1, format!("{}: {error}", described(command))))?;
    if std::env::var_os("GBAA_LIFT_TIMINGS").is_some() {
        eprintln!(
            "gbaa: {:.3}s {}",
            started.elapsed().as_secs_f64(),
            described(command)
        );
    }
    Ok(exit_code(status))
}

/// The code a shell would give: the exit code, or 128 + the signal that
/// killed it (137: SIGKILL, as an OOM kill under a scope's cap ends).
fn exit_code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal))
        .unwrap_or(1)
}

pub fn run(command: &mut Command) -> Done {
    match code_of(command)? {
        0 => Ok(()),
        code => Err(failed(
            code,
            format!("{} exited {code}", described(command)),
        )),
    }
}

fn described(command: &Command) -> String {
    std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|word| word.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

fn os(text: &str) -> OsString {
    OsString::from(text)
}

/// `gbaa lift-metrics [ARGS]`: the lift's metrics against their bars,
/// nothing built (gbaa-lift-check --metrics-only), about 15 s.
pub fn lift_metrics(repo: &Repo, args: &[OsString]) -> Done {
    run(&mut repo.cargo(&[
        "build",
        "-q",
        "--release",
        "-p",
        "codegen",
        "--bin",
        "gbaa-lift",
        "--bin",
        "gbaa-lift-check",
    ]))?;
    run(repo
        .capped("4G", repo.bin("gbaa-lift-check"))
        .arg("crates/codegen/lift-check.toml")
        .arg("--data")
        .arg(&repo.data)
        .arg("--metrics-only")
        .args(args))
}

/// `gbaa pret-score [ARGS]`: the lifts in out/lift-<name> scored against
/// pret, about 15 s.
pub fn pret_score(repo: &Repo, args: &[OsString]) -> Done {
    run(&mut repo.cargo(&["build", "-q", "--release", "-p", "pret-score"]))?;
    run(repo
        .capped("4G", repo.bin("pret-score"))
        .arg("--data")
        .arg(&repo.data)
        .args(args))
}

/// Build the tools together so Cargo chooses the same dependency features
/// for gbaa-lift in every check (pret-score enables syn/visit).
fn build_tools(repo: &Repo, extra: &[&str]) -> Done {
    run(repo
        .cargo(&[
            "build",
            "-q",
            "--release",
            "-p",
            "pret-score",
            "-p",
            "codegen",
            "--bin",
            "pret-score",
            "--bin",
            "gbaa-lift",
        ])
        .args(extra))
}

fn with_lift_cache<'a>(repo: &Repo, command: &'a mut Command) -> Result<&'a mut Command, Failed> {
    Ok(command
        .env(
            "GBAA_LIFT_WRAPPER",
            std::env::current_exe().map_err(|e| failed(1, e.to_string()))?,
        )
        .env("GBAA_LIFT_STATE", &repo.state_dir))
}

/// `gbaa pret-score-ci [ARGS]` scores both games and exits 79 for a missing ROM.
pub fn pret_score_ci(repo: &Repo, args: &[OsString]) -> Done {
    build_tools(repo, &[])?;
    run(
        with_lift_cache(repo, &mut repo.capped("6G", repo.bin("pret-score")))?
            .arg("--data")
            .arg(&repo.data)
            .arg("--lift")
            .args(args),
    )
}

/// `gbaa pret-gate [ARGS]` measures HEAD and its base (pret-gate's doc).
pub fn pret_gate(repo: &Repo, args: &[OsString]) -> Done {
    run(&mut repo.cargo(&[
        "build",
        "-q",
        "--release",
        "-p",
        "pret-score",
        "--bin",
        "pret-gate",
    ]))?;
    run(
        with_lift_cache(repo, &mut repo.plain(repo.bin("pret-gate")))?
            .arg("--data")
            .arg(&repo.data)
            .args(args),
    )
}

/// GB of RAM available, as `free -g`'s available column says it.
fn available_gib() -> Result<u64, Failed> {
    let meminfo = std::fs::read_to_string("/proc/meminfo")
        .map_err(|error| failed(1, format!("/proc/meminfo: {error}")))?;
    meminfo_available_gib(&meminfo).ok_or_else(|| failed(1, "/proc/meminfo has no MemAvailable"))
}

pub fn meminfo_available_gib(meminfo: &str) -> Option<u64> {
    let line = meminfo
        .lines()
        .find(|line| line.starts_with("MemAvailable:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib / (1 << 20))
}

/// GBAA_GEN_NEED_GB, else 4: what a generated crate's build needs free
/// beyond the 3 GB kept back.
pub fn gen_need_gib() -> u64 {
    std::env::var("GBAA_GEN_NEED_GB")
        .ok()
        .and_then(|need| need.parse().ok())
        .unwrap_or(4)
}

/// The justfile's `build-recompiled OUT [FEATURES]`: a generated crate built
/// in release into target/recompiled, refusing with 75 below NEED + 3 GB
/// available, and capped at what was available less 3 GB, no swap. That
/// scope is its own even under FACTORY_CAPPED_IN, as the recipe's was: a
/// build's peak (Emerald's about 7 GB) is not counted in the check's cap.
pub fn build_recompiled(repo: &Repo, out: &Path, features: Option<&str>, need: u64) -> Done {
    let available = available_gib()?;
    if available < need + 3 {
        return Err(failed(
            COULD_NOT_RUN,
            format!(
                "only {available} GB available, need {} GB to build {}; try again later",
                need + 3,
                out.display()
            ),
        ));
    }
    let mut words: Vec<OsString> = Vec::new();
    if cfg!(target_os = "linux") {
        words.extend(["systemd-run", "--user", "--scope", "-q", "-p"].map(os));
        words.push(OsString::from(format!("MemoryMax={}G", available - 3)));
        words.extend(["-p", "MemorySwapMax=0"].map(os));
    }
    words.extend(["cargo", "build", "-q", "--release", "--manifest-path"].map(os));
    words.push(out.join("Cargo.toml").into_os_string());
    words.extend(["--target-dir", "target/recompiled"].map(os));
    if let Some(features) = features {
        words.push(os("--features"));
        words.push(os(features));
    }
    run(&mut repo.locked(&words))
}

/// The justfile's `recompile ROM OUT FLAGS…`: ROM recompiled into a crate
/// at OUT, its stdout into `stdout` when given.
pub fn recompile(
    repo: &Repo,
    rom: &Path,
    out: &Path,
    flags: &[&str],
    stdout: Option<&Path>,
) -> Done {
    run(&mut repo.cargo(&[
        "build",
        "-q",
        "--release",
        "-p",
        "codegen",
        "--bin",
        "gbaa-recompile",
    ]))?;
    let mut command = repo.capped("8G", repo.bin("gbaa-recompile"));
    command
        .arg(rom)
        .arg(out)
        .args(flags)
        .arg("--names-dir")
        .arg(repo.data.join("names"));
    if let Some(path) = stdout {
        let file = File::create(repo.root.join(path))
            .map_err(|error| failed(1, format!("{}: {error}", path.display())))?;
        command.stdout(Stdio::from(file));
    }
    run(&mut command)
}

/// A lift's name: the ROM's file name lowercased, less `.gba`, or the
/// value of a `--name` in its flags.
pub fn lift_name(rom: &Path, flags: &[OsString]) -> String {
    let named = flags
        .windows(2)
        .rev()
        .find(|pair| pair[0] == "--name")
        .map(|pair| pair[1].to_string_lossy().into_owned());
    named.unwrap_or_else(|| {
        let file = rom
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        file.strip_suffix(".gba").unwrap_or(&file).to_lowercase()
    })
}

/// The lift's own files: holes, helpers and protos, the repo's
/// (`holes/<name>.toml`) before the private one (`mods/<name>/holes.toml`),
/// the list of its functions in the new lifter's form (`mods/<name>/forms.txt`:
/// it turns all of a game's builds to them, `scripts/lift`) and a commercial
/// game's bars (`mods/<name>/bars.toml`), each unless FLAGS give it.
pub fn lift_files(root: &Path, name: &str, flags: &[OsString]) -> Vec<OsString> {
    let mut words = Vec::new();
    for (flag, kind) in [
        ("--holes", "holes"),
        ("--helpers", "helpers"),
        ("--protos", "protos"),
    ] {
        let public = format!("{kind}/{name}.toml");
        let private = format!("mods/{name}/{kind}.toml");
        if let Some(found) = [public, private]
            .into_iter()
            .find(|path| root.join(path).is_file())
        {
            words.push(os(flag));
            words.push(OsString::from(found));
        }
    }
    let forms = format!("mods/{name}/forms.txt");
    if root.join(&forms).is_file() && !flags.iter().any(|flag| flag == "--forms") {
        words.push(os("--forms"));
        words.push(OsString::from(forms));
    }
    let bars = format!("mods/{name}/bars.toml");
    if root.join(&bars).is_file() && !flags.iter().any(|flag| flag == "--bars") {
        words.push(os("--bars"));
        words.push(OsString::from(bars));
    }
    words
}

/// `gbaa lift ROM [OUT] [FLAGS]`: ROM lifted to OUT (default
/// out/lift-<name>) with its own files, built (guest-pc), and where the
/// built program stops recorded (gbaa-first-stop). A failed build's code
/// comes first, then the lift's, then first-stop's.
pub fn lift(repo: &Repo, rom: &Path, out: Option<&Path>, flags: &[OsString], need: u64) -> Done {
    build_tools(repo, &["--bin", "gbaa-first-stop"])?;
    lift_built(repo, rom, out, flags, need)
}

fn lift_built(repo: &Repo, rom: &Path, out: Option<&Path>, flags: &[OsString], need: u64) -> Done {
    let name = lift_name(rom, flags);
    let out = out.map_or_else(
        || PathBuf::from(format!("out/lift-{name}")),
        Path::to_path_buf,
    );
    // Spell out the default too, so an ordinary lift and a route share a key.
    let mut inputs = lift_files(&repo.root, &name, flags);
    if flags.is_empty()
        && let Some(stem) = rom.file_stem()
    {
        inputs.extend([os("--name"), os(&stem.to_string_lossy().to_lowercase())]);
    }
    inputs.extend_from_slice(flags);
    let lifted = crate::generated::lift(repo, rom, &out, &inputs)?;
    let built = build_recompiled(repo, &out, Some("guest-pc"), need);
    if let Err(why) = &built {
        eprintln!("gbaa lift: {}", why.why);
    }
    let mut first_stop = repo.plain(repo.bin("gbaa-first-stop"));
    first_stop.arg(&out);
    if built.is_err() {
        first_stop.arg("--not-built");
    }
    let first = code_of(&mut first_stop)?;
    built?;
    if lifted != 0 {
        return Err(failed(lifted, format!("gbaa-lift exited {lifted}")));
    }
    if first != 0 {
        return Err(failed(first, format!("gbaa-first-stop exited {first}")));
    }
    Ok(())
}

/// The scorer already built the tool and runs both games in its own capped scope.
pub fn score_lift(repo: &Repo, args: &[OsString]) -> Done {
    let [rom, out, flags @ ..] = args else {
        return Err(failed(2, "expected ROM OUT [FLAGS]"));
    };
    let code = crate::generated::lift(repo, Path::new(rom), Path::new(out), flags)?;
    if code == 0 {
        Ok(())
    } else {
        Err(failed(code, format!("gbaa-lift exited {code}")))
    }
}

/// The ROM a route file's header names (`rom = "…"`, `$HOME` expanded).
pub fn route_rom(route: &str, home: &str) -> Option<PathBuf> {
    let line = route.lines().find(|line| line.starts_with("rom = \""))?;
    let rom = line.strip_prefix("rom = \"")?.strip_suffix('"')?;
    Some(PathBuf::from(match rom.strip_prefix("$HOME") {
        Some(rest) => format!("{home}{rest}"),
        None => rom.to_owned(),
    }))
}

/// `gbaa native-route NAME [NEED]`: a game's native route against a fresh
/// lift, as units/NAME-native.toml's header runs it: the lift (its build
/// needing NEED GB), the play build at --timing native into out/NAME-play,
/// then route-check --native. 75 with no ROM or too little RAM.
pub fn native_route(repo: &Repo, name: &str, need: u64) -> Done {
    let route = format!("units/{name}-native.toml");
    let text = std::fs::read_to_string(repo.root.join(&route))
        .map_err(|error| failed(2, format!("native-route: no {route}: {error}")))?;
    let home = std::env::var("HOME").unwrap_or_default();
    let rom = route_rom(&text, &home)
        .ok_or_else(|| failed(2, format!("native-route: {route} names no rom")))?;
    if !rom.is_file() {
        return Err(failed(
            COULD_NOT_RUN,
            format!("native-route: no ROM at {}", rom.display()),
        ));
    }
    build_tools(
        repo,
        &[
            "-p",
            "route-check",
            "--bin",
            "route-check",
            "--bin",
            "gbaa-recompile",
            "--bin",
            "gbaa-first-stop",
        ],
    )?;
    let native = || {
        let out = PathBuf::from(format!("out/lift-{name}"));
        lift_built(repo, &rom, Some(&out), &[os("--name"), os(name)], need)
    };
    let play = || {
        let out = PathBuf::from(format!("out/{name}-play"));
        crate::generated::play(repo, &rom, &out, &format!("{name}-play"))?;
        build_recompiled(repo, &out, None, gen_need_gib())
    };
    // Allow each generator the factory route's 8 GiB budget, plus the
    // normal reserve. The Cargo builds still take the build lock and check
    // available memory independently. Cargo serializes target/recompiled.
    let budget = need
        .max(8)
        .saturating_add(gen_need_gib().max(8))
        .saturating_add(3);
    if available_gib().is_ok_and(|available| available >= budget) {
        std::thread::scope(|scope| {
            let playing = scope.spawn(play);
            let lifted = native();
            let played = playing
                .join()
                .map_err(|_| failed(1, "play build panicked"))?;
            lifted.and(played)
        })?;
    } else {
        native()?;
        play()?;
    }
    run(repo
        .capped("8G", repo.bin("route-check"))
        .env(
            "WF_GBAA_PASS_CACHE",
            std::env::current_exe().map_err(|e| failed(1, e.to_string()))?,
        )
        .env("WF_GBAA_PASS_STATE", &repo.state_dir)
        .arg("--native")
        .arg(format!("target/recompiled/release/gbaa-native-{name}"))
        .arg(format!("target/recompiled/release/gbaa-{name}-play"))
        .arg(&route)
        .args(["--name", name]))
}

/// The playthrough cases, one file each (docs/mod-benchmark.md).
const CASES: &str = "crates/play/cases";

/// `gbaa compare-lift [ARGS]`: Emerald lifted through the cache into
/// out/lift-emerald, then every playthrough case played on the lift and on
/// the ROM, comparing each frame's picture and sound (`gbaa-play
/// compare-lift`, which takes ARGS).
/// It fails when a passing case breaks or a known failure changes. 75 with
/// no ROM or save, or too little RAM.
pub fn compare_lift(repo: &Repo, args: &[OsString]) -> Done {
    let rom = player(repo)?;
    let name = crate::Game::Emerald.name();
    let out = format!("out/lift-{name}");
    emerald(repo, &rom, &out, lift_files(&repo.root, name, &[]))?;
    // It builds the lift with a host of its own, in a scope of its own.
    compare(repo, "4G", &[os("--base"), os(&out)], args)
}

/// `gbaa replay [ARGS]`: the same cases on Emerald in the new lifter's form
/// (out/lift-emerald), in today's (out/lift-today) and on the ROM, with all
/// of RAM compared (`gbaa-play compare-lift --replay`, which takes ARGS).
/// Both lifts are the cache's. A byte that differs from today's has to be
/// the ROM's, or one that the ROM leaves unset, which two more runs show. 2
/// where no list of functions in the new form (`mods/emerald/forms.txt`) is,
/// 75 as `compare-lift`.
/// Goes when today's lifter does (#185).
pub fn replay(repo: &Repo, args: &[OsString]) -> Done {
    let name = crate::Game::Emerald.name();
    let new = lift_files(&repo.root, name, &[]);
    let today = in_todays_form(&new)
        .ok_or_else(|| failed(2, format!("replay: no mods/{name}/forms.txt")))?;
    let rom = player(repo)?;
    let out = format!("out/lift-{name}");
    emerald(repo, &rom, &out, new)?;
    emerald(repo, &rom, TODAY, today)?;
    let builds = [os("--base"), os(TODAY), os("--replay"), os(&out)];
    compare(repo, "16G", &builds, args)
}

/// Emerald's lift with every function in today's form.
const TODAY: &str = "out/lift-today";

/// A lift's FILES without its list of functions in the new form, if it has
/// one.
fn in_todays_form(files: &[OsString]) -> Option<Vec<OsString>> {
    let at = files.iter().position(|word| word == "--forms")?;
    Some([&files[..at], &files[at + 2..]].concat())
}

/// gbaa-play and gbaa-lift, built; Emerald's ROM, which they play and lift.
fn player(repo: &Repo) -> Result<PathBuf, Failed> {
    let rom = crate::roms_dir().join(crate::Game::Emerald.rom());
    if !rom.is_file() {
        return Err(failed(
            COULD_NOT_RUN,
            format!("no ROM at {}", rom.display()),
        ));
    }
    // Apart from gbaa-play, whose features could make another gbaa-lift of
    // it, with a cache key of its own.
    build_tools(repo, &[])?;
    run(&mut repo.cargo(&[
        "build",
        "-q",
        "--release",
        "-p",
        "play",
        "--bin",
        "gbaa-play",
    ]))?;
    Ok(rom)
}

/// Emerald's ROM lifted through the cache to OUT with FILES.
fn emerald(repo: &Repo, rom: &Path, out: &str, mut files: Vec<OsString>) -> Done {
    files.extend([os("--name"), os(crate::Game::Emerald.name())]);
    match crate::generated::lift(repo, rom, Path::new(out), &files)? {
        0 => Ok(()),
        code => Err(failed(code, format!("gbaa-lift exited {code}"))),
    }
}

/// The playthrough cases on BUILDS.
fn compare(repo: &Repo, cap: &str, builds: &[OsString], args: &[OsString]) -> Done {
    run(repo
        .capped(cap, repo.bin("gbaa-play"))
        .env("GBAA_DATA", &repo.data)
        .arg("compare-lift")
        .args(builds)
        .args(args))
}

/// Whether the playthrough cases differ from the merge-base with
/// origin/main, uncommitted and new files included.
pub fn cases_changed(repo: &Repo) -> Result<bool, Failed> {
    let git = |args: &[&str]| -> Result<String, Failed> {
        let mut command = repo.plain("git");
        let output = command
            .args(args)
            .output()
            .map_err(|error| failed(1, format!("git: {error}")))?;
        if !output.status.success() {
            return Err(failed(
                1,
                format!(
                    "{}: {}",
                    described(&command),
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let base = git(&["merge-base", "HEAD", "origin/main"])?;
    let changed = git(&["diff", "--name-only", &base, "--", CASES])?;
    let new = git(&["ls-files", "--others", "--exclude-standard", "--", CASES])?;
    Ok(!changed.is_empty() || !new.is_empty())
}

/// `gbaa cases-unchanged`: fails if a playthrough case changed, for a gate
/// that leaves the cases out.
pub fn cases_unchanged(repo: &Repo) -> Done {
    if cases_changed(repo)? {
        return Err(failed(
            1,
            format!(
                "a file under {CASES} differs from the merge-base with origin/main, but this gate was chosen without the playthrough cases: another commit on the branch brought it in. Nothing needs fixing for this: submit again, and the gate is chosen anew and plays them"
            ),
        ));
    }
    Ok(())
}

/// The justfile's `rebuildable`: route-check --missing over units/*.toml,
/// failing when a file there has no source; untracked files are listed.
pub fn rebuildable(repo: &Repo) -> Done {
    run(&mut repo.cargo(&["build", "-q", "--release", "-p", "route-check"]))?;
    let mut units: Vec<PathBuf> = std::fs::read_dir(repo.root.join("units"))
        .map_err(|error| failed(1, format!("units/: {error}")))?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .filter_map(|path| path.strip_prefix(&repo.root).ok().map(Path::to_path_buf))
        .collect();
    units.sort();
    let missing = run(repo
        .plain(repo.bin("route-check"))
        .env("GBAA_DATA", &repo.data)
        .arg("--missing")
        .args(&units));
    let listed = repo
        .plain("git")
        .args(["ls-files", "--others", "--exclude-standard"])
        .output()
        .map_err(|error| failed(1, format!("git ls-files: {error}")))?;
    let untracked = String::from_utf8_lossy(&listed.stdout);
    if !untracked.trim().is_empty() {
        println!(
            "untracked (commit or ignore before landing):\n{}",
            untracked.trim_end()
        );
    }
    missing.map_err(|_| failed(1, "rebuildable: files on disk with no source (above)"))
}

/// The lift check's program the merge gate runs: a game's hardware at
/// once (c/hw/SCENE.md), its table in lift-check.toml.
const GATE_PROGRAM: &str = "c-hw-agbcc";

/// What the native check reads of a program's table.
#[derive(serde::Deserialize)]
struct GateProgram {
    rom: PathBuf,
    route: String,
    planted_store: u32,
    planted_layout: u32,
}

fn gate_program(text: &str) -> Result<GateProgram, String> {
    let mut file: toml::Table = text.parse().map_err(|error| format!("{error}"))?;
    file.get_mut("program")
        .and_then(|programs| programs.as_table_mut()?.remove(GATE_PROGRAM))
        .ok_or_else(|| format!("no [program.{GATE_PROGRAM}]"))?
        .try_into()
        .map_err(|error| format!("program.{GATE_PROGRAM}: {error}"))
}

/// `gbaa native-check`: [`GATE_PROGRAM`]'s lift against its play build on
/// its route, every frame, at the guest's layout and the play layout, and
/// two planted faults that must be caught: a wrong store, and a global the
/// play layout misplaces. Needs `just c-tests`' ROM in $GBAA_DATA.
pub fn native_check(repo: &Repo) -> Done {
    let file = "crates/codegen/lift-check.toml";
    let program = std::fs::read_to_string(repo.root.join(file))
        .map_err(|error| error.to_string())
        .and_then(|text| gate_program(&text))
        .map_err(|error| failed(1, format!("{file}: {error}")))?;
    let rom = repo.data.join(&program.rom);
    if !rom.is_file() {
        return Err(failed(1, format!("no {}: run just c-tests", rom.display())));
    }
    build_tools(
        repo,
        &[
            "-p",
            "route-check",
            "--bin",
            "route-check",
            "--bin",
            "gbaa-recompile",
        ],
    )?;
    let out = PathBuf::from(format!("out/{GATE_PROGRAM}"));
    crate::generated::play(repo, &rom, &out, GATE_PROGRAM)?;
    build_recompiled(repo, &out, None, gen_need_gib())?;
    let lift = |suffix: &str, flags: &[&str]| -> Result<String, Failed> {
        let name = format!("{GATE_PROGRAM}{suffix}");
        let out = PathBuf::from(format!("out/lift-{name}"));
        let mut words = vec![os("--name"), os(&name)];
        words.extend(flags.iter().map(|flag| os(flag)));
        match crate::generated::lift(repo, &rom, &out, &words)? {
            0 => build_recompiled(repo, &out, Some("guest-pc"), gen_need_gib())?,
            code => return Err(failed(code, format!("gbaa-lift of {name} exited {code}"))),
        }
        Ok(format!("target/recompiled/release/gbaa-native-{name}"))
    };
    let store = format!("{:#010x}", program.planted_store);
    let misplaced = format!("--plant-layout={:#010x}", program.planted_layout);
    run(repo
        .capped("8G", repo.bin("route-check"))
        .arg("--native")
        .arg(lift("", &[])?)
        .arg(format!("target/recompiled/release/gbaa-{GATE_PROGRAM}"))
        .arg(&program.route)
        .arg("--packed")
        .arg(lift("-packed", &["--layout", "packed"])?)
        .arg("--planted")
        .arg(lift("-planted", &["--plant", &store])?)
        .arg("--planted-packed")
        .arg(lift(
            "-planted-packed",
            &["--layout", "packed", &misplaced],
        )?))
}

/// `gbaa check`: the merge gate, as `just check`: the no_std builds,
/// rebuildable, fmt, clippy, the tests, then the native check.
pub fn check(repo: &Repo) -> Done {
    run(&mut repo.cargo(&[
        "build",
        "-p",
        "runtime",
        "-p",
        "armv4t",
        "--target",
        "riscv32imac-unknown-none-elf",
    ]))?;
    rebuildable(repo)?;
    run(repo.plain("cargo").args(["fmt", "--check"]))?;
    run(&mut repo.cargo(&[
        "clippy",
        "--workspace",
        "--all-targets",
        "--",
        "-D",
        "warnings",
    ]))?;
    run(&mut repo.cargo(&["test", "-q", "--workspace", "--no-run"]))?;
    run(repo.plain("cargo").args(["test", "--workspace"]))?;
    native_check(repo)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(command: &Command) -> Vec<String> {
        std::iter::once(command.get_program())
            .chain(command.get_args())
            .map(|word| word.to_string_lossy().into_owned())
            .collect()
    }

    fn repo(uncapped: bool) -> Repo {
        Repo {
            root: PathBuf::from("/repo"),
            state_dir: PathBuf::from("/repo/.wf"),
            data: PathBuf::from("/data"),
            uncapped,
        }
    }

    #[test]
    fn the_gate_program_has_a_route_and_both_planted_faults() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let text = std::fs::read_to_string(root.join("crates/codegen/lift-check.toml")).unwrap();
        let program = gate_program(&text).unwrap();
        assert!(root.join(&program.route).is_file());
        // Without one of them the check would pass and prove nothing.
        let bare = text.replace("planted_layout = ", "# ");
        assert!(gate_program(&bare).is_err());
    }

    #[test]
    fn a_changed_added_or_removed_case_counts_and_other_files_do_not() {
        let tmp = tempfile::tempdir().unwrap();
        let mut repo = repo(true);
        repo.root = tmp.path().to_path_buf();
        let git = |args: &[&str]| {
            let who = ["-c", "user.name=t", "-c", "user.email=t@localhost"];
            let done = repo.plain("git").args(who).args(args).output().unwrap();
            assert!(done.status.success(), "{done:?}");
        };
        let case = repo.root.join(CASES).join("emerald/grass.toml");
        let other = repo.root.join("crates/play/src.rs");
        std::fs::create_dir_all(case.parent().unwrap()).unwrap();
        std::fs::write(&case, "one").unwrap();
        std::fs::write(&other, "one").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "base"]);
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let rule = crate::Rule {
            crates: vec![String::from("play")],
            pret_gate: None,
            routes: Vec::new(),
        };
        // What the gate then asks of the machine: the slot only to play.
        let changed = || {
            let changed = cases_changed(&repo).unwrap();
            let gate = crate::unit_checks(&rule, changed);
            let waits = gate.iter().any(|check| !check.slots.is_empty());
            assert_eq!(waits, changed);
            changed
        };
        assert!(!changed());
        std::fs::write(&other, "two").unwrap();
        assert!(!changed());
        std::fs::write(&case, "two").unwrap();
        assert!(changed());
        git(&["commit", "-qam", "changed"]);
        assert!(changed());
        std::fs::write(&case, "one").unwrap();
        assert!(!changed());
        let new = case.with_file_name("new.toml");
        std::fs::write(&new, "").unwrap();
        assert!(changed());
        std::fs::remove_file(new).unwrap();
        std::fs::remove_file(case).unwrap();
        assert!(changed());
    }

    #[test]
    fn a_case_merged_in_after_the_gate_was_chosen_fails_it_and_is_then_played() {
        let tmp = tempfile::tempdir().unwrap();
        let mut repo = repo(true);
        repo.root = tmp.path().to_path_buf();
        let git = |args: &[&str]| {
            let who = ["-c", "user.name=t", "-c", "user.email=t@localhost"];
            let done = repo.plain("git").args(who).args(args).output().unwrap();
            assert!(done.status.success(), "{done:?}");
        };
        let commit = |file: &str| {
            let path = repo.root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
            git(&["add", "."]);
            git(&["commit", "-qm", file]);
        };
        git(&["init", "-q", "-b", "repair"]);
        commit("base");
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&["checkout", "-q", "-b", "theirs"]);
        commit(&format!("{CASES}/emerald/new.toml"));
        git(&["checkout", "-q", "repair"]);
        commit("crates/play/src.rs");

        let rule = crate::Rule {
            crates: vec![String::from("play")],
            pret_gate: None,
            routes: Vec::new(),
        };
        let landing = || crate::landing_checks(&rule, cases_changed(&repo).unwrap());
        let looks = wf::Check::Run(crate::cases_unchanged_check());
        let plays = wf::Check::Run(crate::compare_lift_check());
        let chosen = landing();
        assert!(chosen.contains(&looks) && !chosen.contains(&plays));
        assert_eq!(cases_unchanged(&repo), Ok(()));

        git(&["merge", "-q", "--no-edit", "theirs"]);
        assert_eq!(cases_unchanged(&repo).unwrap_err().code, 1);
        let chosen = landing();
        assert!(chosen.contains(&plays) && !chosen.contains(&looks));
    }

    #[test]
    fn a_compile_takes_the_build_lock_at_six_jobs() {
        let command = repo(false).cargo(&["build", "-p", "pret-score"]);
        assert_eq!(
            words(&command),
            [
                "/repo/scripts/build-lock",
                "cargo",
                "build",
                "-p",
                "pret-score"
            ]
        );
        assert!(
            command
                .get_envs()
                .any(|(key, value)| key == "CARGO_BUILD_JOBS" && value == Some(OsStr::new("6")))
        );
    }

    #[test]
    fn a_heavy_tool_gets_a_scope_unless_its_caller_caps_it() {
        assert_eq!(
            words(&repo(false).capped("4G", "/repo/target/release/pret-score")),
            [
                "systemd-run",
                "--user",
                "--scope",
                "-q",
                "-p",
                "MemorySwapMax=0",
                "-p",
                "MemoryMax=4G",
                "/repo/target/release/pret-score"
            ]
        );
        assert_eq!(
            words(&repo(true).capped("4G", "/repo/target/release/pret-score")),
            ["/repo/target/release/pret-score"]
        );
    }

    #[test]
    fn a_lift_is_named_by_its_rom_or_by_name() {
        let rom = Path::new("/roms/Metroid Fusion.gba");
        assert_eq!(lift_name(rom, &[]), "metroid fusion");
        assert_eq!(
            lift_name(rom, &[os("--name"), os("fusion"), os("--x")]),
            "fusion"
        );
    }

    #[test]
    fn a_routes_rom_comes_from_its_header_with_home_expanded() {
        let route = "# how\nrom = \"$HOME/ROMs/gba/Pokemon - Emerald Version.gba\"\n[[step]]\nrom = \"no\"\n";
        assert_eq!(
            route_rom(route, "/home/j"),
            Some(PathBuf::from(
                "/home/j/ROMs/gba/Pokemon - Emerald Version.gba"
            ))
        );
        assert_eq!(route_rom("name = \"x\"\n", "/home/j"), None);
    }

    #[test]
    fn available_memory_reads_as_free_g_does() {
        let meminfo = "MemTotal:       32000000 kB\nMemAvailable:   13950000 kB\n";
        assert_eq!(meminfo_available_gib(meminfo), Some(13));
    }

    #[test]
    fn a_lift_finds_the_repos_files_before_the_private_ones() {
        let root = std::env::temp_dir().join(format!("gbaa-lift-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for path in [
            "holes/g.toml",
            "mods/g/holes.toml",
            "mods/g/protos.toml",
            "mods/g/forms.txt",
            "mods/g/bars.toml",
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let found = |flags: &[OsString]| -> Vec<String> {
            lift_files(&root, "g", flags)
                .iter()
                .map(|word| word.to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(
            found(&[]),
            [
                "--holes",
                "holes/g.toml",
                "--protos",
                "mods/g/protos.toml",
                "--forms",
                "mods/g/forms.txt",
                "--bars",
                "mods/g/bars.toml"
            ]
        );
        assert_eq!(
            found(&[os("--bars"), os("x.toml"), os("--forms"), os("x.txt")]),
            ["--holes", "holes/g.toml", "--protos", "mods/g/protos.toml"]
        );
        let words = |all: &[&str]| all.iter().map(|w| os(w)).collect::<Vec<_>>();
        let today = in_todays_form(&lift_files(&root, "g", &[]));
        let rest = [
            "--holes",
            "holes/g.toml",
            "--protos",
            "mods/g/protos.toml",
            "--bars",
            "mods/g/bars.toml",
        ];
        assert_eq!(today, Some(words(&rest)));
        assert_eq!(in_todays_form(&words(&rest)), None);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
