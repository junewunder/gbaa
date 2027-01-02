//! `lift-check [--data DIR] [--only NAME]... [--jobs N]`: the test programs
//! (`programs.toml`) through the lifter and played (`just lift-check`). Run
//! from the repo root, with gbaa-read, gbaa-recompile and route-check built.
//!
//! For each program:
//!
//! 1. It is made a program of its own (`gbaa-read crate`), with what is
//!    written by hand for it (`hand`), if anything, and built, as is the play
//!    build that it is held against.
//! 2. `route-check --native` plays it on the program's route: every frame's
//!    picture, sound, memory and registers are the play build's.
//! 3. If they are, the same is done to the ROM with one store taken out
//!    (`plant`), a fault that the check must see as a difference.
//!
//! A program that is known to fail (`known`) must fail in that way: it fails
//! the check if it fails in another, or passes. Likewise, the functions that
//! the lifter can't convert must be those its table names (`missing`).
//!
//! N programs are worked at once (default 4). Cargo builds one crate at a
//! time. One that fails stops no other. The last lines group the failures by
//! cause, and the functions that the lifter couldn't convert by why. What each
//! step said is in `out/lift-check/`.

mod cause;
mod programs;

use codegen::names::sha1_hex;
use programs::{Program, Verdict};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

const USAGE: &str = "usage: lift-check [--data DIR] [--only NAME]... [--jobs N]";
const LOGS: &str = "out/lift-check";
/// How long a program may be played: it takes seconds.
const ROUTE_SECONDS: &str = "600";

struct Args {
    data: PathBuf,
    only: Vec<String>,
    jobs: usize,
}

fn args() -> Result<Args, String> {
    let data = std::env::var_os("GBAA_DATA").map(PathBuf::from);
    let home = || Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share/gbaa"));
    let mut a = Args {
        data: data.or_else(home).ok_or("no $HOME")?,
        only: vec![],
        jobs: 4,
    };
    let mut words = std::env::args().skip(1);
    while let Some(word) = words.next() {
        let value = words.next().ok_or(USAGE)?;
        match word.as_str() {
            "--data" => a.data = value.into(),
            "--only" => a.only.push(value),
            "--jobs" => a.jobs = value.parse().ok().filter(|n| *n > 0).ok_or(USAGE)?,
            _ => return Err(USAGE.into()),
        }
    }
    Ok(a)
}

/// Runs a command with what it says in LOGS/`log`. The error is `what`, with
/// its first line that is one.
fn run(command: &mut Command, log: &str, what: &str) -> Result<(), String> {
    let at = format!("{LOGS}/{log}.txt");
    let say = |e: std::io::Error| format!("{at}: {e}");
    let out = std::fs::File::create(&at).map_err(say)?;
    let err = out.try_clone().map_err(say)?;
    let program = command.get_program().to_owned();
    let ended = command.stdout(out).stderr(err).status();
    if ended.map_err(|e| format!("{program:?}: {e}"))?.success() {
        return Ok(());
    }
    let said = std::fs::read_to_string(&at).map_err(say)?;
    let why = said.lines().find(|l| l.starts_with("error"));
    let why = why.or(said.lines().last()).unwrap_or("no word of why");
    Err(format!("{what} ({at}): {why}"))
}

/// The facts in the folder `hand` as a facts file of `rom`, in a folder of its
/// own: the ROM with the fault is another, and has the same ones.
fn facts(hand: &str, of: &str, rom: &Path) -> Result<String, String> {
    let (from, to) = (format!("{hand}/facts.toml"), format!("{LOGS}/{of}.facts"));
    let said = std::fs::read_to_string(&from).map_err(|e| format!("{from}: {e}"))?;
    let sha = sha1_hex(&std::fs::read(rom).map_err(|e| format!("{}: {e}", rom.display()))?);
    let all = format!("[facts]\nformat = 1\nrom_sha1 = \"{sha}\"\n\n{said}");
    let written = std::fs::create_dir_all(&to);
    let written = written.and_then(|()| std::fs::write(format!("{to}/hand.toml"), all));
    written.map_err(|e| format!("{to}: {e}"))?;
    Ok(to)
}

struct Check<'a> {
    data: &'a Path,
    /// Cargo waits for its own lock anyway, but says nothing of whose turn
    /// it is.
    cargo: Mutex<()>,
}

/// How a program went.
struct Went {
    verdict: Verdict,
    /// Why functions weren't converted, one line each.
    missing: Vec<String>,
}

impl Check<'_> {
    fn program(&self, name: &str, p: &Program) -> Went {
        let report = format!("out/lift-{name}/report.txt");
        // One of an earlier run says nothing of this one.
        let _ = std::fs::remove_file(&report);
        let passed = self.played(name, p);
        let report = std::fs::read_to_string(report).unwrap_or_default();
        let missing = programs::missing(&report);
        Went {
            verdict: p.verdict(passed, &missing),
            missing: missing.into_values().collect(),
        }
    }

    fn played(&self, name: &str, p: &Program) -> Result<(), String> {
        let rom = self.data.join(&p.rom);
        self.lifted(p, name, &rom)?;
        let play = format!("out/{name}");
        let mut recompile = Command::new("target/release/gbaa-recompile");
        recompile.arg(&rom).arg(&play).args(["--timing", "native"]);
        let log = |step: &str| format!("{name}.{step}");
        run(&mut recompile, &log("recompile"), "no play build")?;
        self.built(&play, &log("play"))?;
        let built = |of: &str| format!("target/recompiled/release/gbaa-{of}");
        let native = |of: &str| built(&format!("native-{of}"));
        let route = |planted: Option<&str>| {
            // A lift that waits for what never comes would hold up the rest;
            // `timeout` ends the programs that route-check runs too.
            let mut route = Command::new("timeout");
            route.args(["-k", "5", ROUTE_SECONDS, "target/release/route-check"]);
            route.args(["--native", &native(name), &built(name), &p.route]);
            if let Some(other) = planted {
                route.args(["--planted", &native(other)]);
            }
            let log = log(if planted.is_some() {
                "planted"
            } else {
                "route"
            });
            run(&mut route, &log, "").map_err(|why| {
                let said = std::fs::read_to_string(format!("{LOGS}/{log}.txt"));
                said.map_or(why, |said| cause::of_route(&said).to_string())
            })
        };
        // The fault is only worth making where there's a pass to doubt.
        route(None)?;
        let other = format!("{name}-planted");
        let say = |e: std::io::Error| format!("{}: {e}", rom.display());
        let mut bytes = std::fs::read(&rom).map_err(say)?;
        programs::without_store(&mut bytes, p.plant)?;
        let rom = PathBuf::from(format!("{LOGS}/{other}.gba"));
        std::fs::write(&rom, bytes).map_err(|e| format!("{}: {e}", rom.display()))?;
        self.lifted(p, &other, &rom)?;
        route(Some(&other))
    }

    /// The program `p` from `rom`, printed and built as `of`.
    fn lifted(&self, p: &Program, of: &str, rom: &Path) -> Result<(), String> {
        let out = format!("out/lift-{of}");
        let mut read = Command::new("target/release/gbaa-read");
        read.arg("crate").arg(rom).args(["--out", &out]);
        read.args(["--name", &format!("gbaa-native-{of}")]);
        read.args(["--names", "names"]);
        if let Some(hand) = &p.hand {
            read.args(["--hand", &format!("{hand}/hand.rs")]);
            let facts = facts(hand, of, rom)?;
            read.args(["--facts", &facts]);
        }
        // Programs share the cores, not one's functions.
        read.env("RAYON_NUM_THREADS", "1");
        run(&mut read, &format!("{of}.read"), "not printed")?;
        self.built(&out, of)
    }

    fn built(&self, out: &str, log: &str) -> Result<(), String> {
        let mut cargo = Command::new("scripts/build-lock");
        cargo.args(["cargo", "build", "-q", "--release", "--manifest-path"]);
        cargo.arg(format!("{out}/Cargo.toml"));
        cargo.args(["--target-dir", "target/recompiled"]);
        let _turn = self.cargo.lock().unwrap_or_else(|held| held.into_inner());
        run(&mut cargo, &format!("{log}.build"), "doesn't build")
    }
}

fn check() -> Result<bool, String> {
    let a = args()?;
    let text = std::fs::read_to_string(programs::FILE);
    let text = text.map_err(|e| format!("{}: {e}", programs::FILE))?;
    let mut all = programs::programs(&text).map_err(|e| format!("{}: {e}", programs::FILE))?;
    if let Some(no) = a.only.iter().find(|n| !all.contains_key(*n)) {
        return Err(format!("{}: no program {no}", programs::FILE));
    }
    all.retain(|name, _| a.only.is_empty() || a.only.contains(name));
    let there = |p: &&Program| a.data.join(&p.rom).is_file();
    if let Some(p) = all.values().find(|p| !there(p)) {
        let rom = a.data.join(&p.rom);
        let made = "just agb-tests and just c-tests make them";
        return Err(format!("no {}: {made}", rom.display()));
    }
    std::fs::create_dir_all(LOGS).map_err(|e| format!("{LOGS}: {e}"))?;
    let check = Check {
        data: &a.data,
        cargo: Mutex::new(()),
    };
    let all: Vec<(&String, &Program)> = all.iter().collect();
    let (next, went) = (AtomicUsize::new(0), Mutex::new(BTreeMap::new()));
    std::thread::scope(|threads| {
        for _ in 0..a.jobs.min(all.len()) {
            threads.spawn(|| {
                while let Some((name, p)) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let went_ = check.program(name, p);
                    match &went_.verdict {
                        Verdict::Passed => println!("lift-check: {name}: passed"),
                        Verdict::Known(why) => println!("lift-check: {name}: known: {why}"),
                        Verdict::Failed(why) => println!("lift-check: {name}: FAIL: {why}"),
                    }
                    let mut went = went.lock().unwrap_or_else(|held| held.into_inner());
                    went.insert(name.as_str(), went_);
                }
            });
        }
    });
    let went = went.into_inner().unwrap_or_else(|held| held.into_inner());
    let all = |of: fn(&Went) -> Vec<String>| -> Vec<(&str, String)> {
        let each = went.iter();
        each.flat_map(|(name, w)| of(w).into_iter().map(|why| (*name, why)))
            .collect()
    };
    let missing = all(|w| w.missing.clone());
    println!("lift-check: {} functions not converted", missing.len());
    for (cause, mut programs) in cause::by_cause(&missing) {
        let functions = programs.len();
        programs.dedup();
        println!("  {functions} in {}: {cause}", programs.len());
    }
    let known = all(|w| match &w.verdict {
        Verdict::Known(why) => vec![why.clone()],
        _ => vec![],
    });
    let failed = all(|w| match &w.verdict {
        Verdict::Failed(why) => vec![why.clone()],
        _ => vec![],
    });
    let (of, bad) = (went.len(), failed.len());
    let passed = of - bad - known.len();
    println!(
        "lift-check: {passed} of {of} programs passed, {} fail as known",
        known.len()
    );
    for (how, which) in [("known: ", &known), ("", &failed)] {
        for (cause, programs) in cause::by_cause(which) {
            println!(
                "  {how}{} ({}): {cause}",
                programs.len(),
                programs.join(", ")
            );
        }
    }
    Ok(bad == 0)
}

fn main() -> ExitCode {
    analysis::cap::require_cap("lift-check");
    match check() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(why) => {
            eprintln!("lift-check: {why}");
            ExitCode::from(2)
        }
    }
}
