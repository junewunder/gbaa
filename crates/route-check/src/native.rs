//! `route-check --native NATIVE PLAY ROUTE [--holes
//! FILE] [--name NAME] [--packed BIN] [--planted-packed BIN] [--dense BIN] [--planted BIN]`: a native program against its play build
//! (docs/native-port-design.md, section 7; `just native-check`).
//!
//! Runs PLAY (the ROM's recompiled build, at `--timing native`, concurrently
//! with `--interp` for the lowest sp, which only the interpreter keeps,
//! and whose records must be the compiled run's) and NATIVE
//! (the native program's check build, `--layout guest`) on the route's
//! presses for its frames, each writing a record of every frame as it is
//! presented (`--native-record`, crates/native-record), and compares them
//! frame by frame:
//!
//! - the picture (its hash);
//! - EWRAM and IWRAM, but the guest stack (from the lowest `sp` the play
//!   build reached, which its interpreter reports, to IWRAM's end: the
//!   stacks and the BIOS's words above them), the destinations of code copies
//!   (`Discovery::copies` that a RAM entry lies in: the native program runs
//!   that code as Rust and copies none of it), the destinations of the
//!   lifter's holes file's `[[copy]]` entries (the code a game copies to
//!   RAM itself, which the native program likewise runs as Rust and never
//!   writes; the file is `--holes FILE`, else found as `just lift` finds
//!   it, by the game's name: `holes/<name>.toml`, else
//!   `mods/<name>/holes.toml`, the name `--name NAME`'s or the ROM's file
//!   name lowercased), its `[[stack]]`s and `[[garbage]]` (bytes the game
//!   writes and never reads, a struct's padding);
//! - the I/O registers the library models ([`IO`]): the display's,
//!   `DISPSTAT`'s writable bits, `VCOUNT`, the sound registers (with
//!   `SOUNDCNT_X`'s channel status, which the shared mixer sets), wave
//!   RAM, the FIFOs' last stores, the timers' reloads and controls, the
//!   serial port's registers and `KEYCNT` (kept as stored, with no
//!   partner), `IE`, `IF`, `WAITCNT`, `IME`. Not DMA or `KEYINPUT` (latched
//!   after the present, when the play build records);
//! - palette, VRAM and OAM;
//! - each frame's audio (its samples' count and hash), when both make
//!   some: the library mixes with the play build's own sound path, so a
//!   native program records its samples as the play build does. Play's
//!   silence equals a program's none (a host that records none); play's
//!   sound against none fails unless `--no-audio WHY` says why it may
//!   pass, and the pass line says "audio NOT compared".
//!
//! and fails at the first difference, naming the frame, the region and the
//! byte (address, play's value, native's). `--packed BIN`: the same
//! program's play layout must draw NATIVE's frames (frame hashes), and
//! its records must be NATIVE's, nothing skipped (RAM as the guest lays it
//! out, which a packed program records); a difference there names the
//! guest layout's value and the play layout's.
//! `--planted-packed BIN`: a play layout with a planted fault (`gbaa-lift
//! --plant-layout`, a global placed wrong), which that comparison must
//! catch; its first difference is printed.
//! `--dense BIN`: the program lifted with dense function IDs
//! (`gbaa-lift --fn-ids dense`, unit `native/fnref-dense`) must draw
//! NATIVE's frames and record the same but RAM, which holds its IDs
//! where NATIVE has keys.
//! `--planted BIN` (any number): a build with a planted fault (one wrong
//! store, or an old behaviour a lifter flag brings back), which must
//! differ; its first difference is printed. A lowest sp outside IWRAM
//! fails: its skip would cover other RAM.
//!
//! Each binary may be followed by its own flags, space-separated, as
//! `--same-states` takes them.

use crate::ram::{Ram, left};
use crate::{Stop, Stop::*, file, tail};
use guest::JUNK;
use native_record::{Frame, Reader, Region};
use route::{Route, Vars};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The I/O halfwords compared, `start..end` (even), the bits of each
/// compared, and what they are.
pub const IO: &[(u32, u32, u16, &str)] = &[
    (0x000, 0x004, 0xFFFF, "DISPCNT"),
    (0x004, 0x006, 0xFFFF, "DISPSTAT (writable bits)"),
    (0x006, 0x008, 0xFFFF, "VCOUNT"),
    (0x008, 0x056, 0xFFFF, "the display's registers"),
    (0x060, 0x084, 0xFFFF, "the sound registers"),
    (0x084, 0x086, 0xFFFF, "SOUNDCNT_X"),
    (0x086, 0x0A0, 0xFFFF, "SOUNDBIAS and wave RAM"),
    (0x0A0, 0x0A8, 0xFFFF, "the FIFOs' last stores"),
    (0x100, 0x110, 0xFFFF, "the timers' reloads and controls"),
    (0x120, 0x130, 0xFFFF, "the serial registers"),
    (0x132, 0x160, 0xFFFF, "KEYCNT, RCNT and the JOY bus"),
    (0x200, 0x204, 0xFFFF, "IE and IF"),
    (0x204, 0x206, 0xFFFF, "WAITCNT"),
    (0x208, 0x20A, 0xFFFF, "IME"),
];

/// IWRAM's start and end: the stacks lie below its end.
const IWRAM_BASE: u32 = 0x0300_0000;
const IWRAM_END: u32 = 0x0300_8000;

/// A range of RAM the check skips, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Skip {
    pub start: u32,
    pub end: u32,
    pub why: String,
    pub only: Option<Only>,
}

/// What the native program must have for bytes to be skipped
/// ([`crate::ram::left`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Only {
    /// This word, where the ROM has an address its code goes on at: a task
    /// switcher's.
    GoesOn(u32),
    /// What a variable has that nothing set.
    Junk,
}

/// The options after `--native NATIVE PLAY ROUTE`.
#[derive(Default)]
pub struct Extra {
    /// `--holes FILE`: the lifter's holes file, whose `[[copy]]`
    /// destinations are skipped. Without it, found by the game's name.
    pub holes: Option<String>,
    /// `--name NAME`: the game's name, as `gbaa-lift --name` takes it, to
    /// find its holes file (default: the ROM's file name lowercased).
    pub name: Option<String>,
    pub packed: Option<String>,
    /// `--planted-packed BIN`: a play layout whose planted fault
    /// `--packed`'s comparison must catch.
    pub planted_packed: Option<String>,
    /// `--dense BIN`: the program lifted with dense function IDs
    /// (`gbaa-lift --fn-ids dense`).
    pub dense: Option<String>,
    pub planted: Vec<String>,
    /// `--no-audio WHY`: the native program makes no audio and the run may
    /// pass without its audio compared, for this reason.
    pub no_audio: Option<String>,
}

pub fn parse_extra(rest: &[String]) -> Result<Extra, String> {
    let mut e = Extra::default();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        let v = it.next().ok_or(format!("{a} needs a value"))?.clone();
        match a.as_str() {
            "--holes" => e.holes = Some(v),
            "--name" => e.name = Some(v),
            "--packed" => e.packed = Some(v),
            "--planted-packed" => e.planted_packed = Some(v),
            "--dense" => e.dense = Some(v),
            "--planted" => e.planted.push(v),
            "--no-audio" => e.no_audio = Some(v),
            _ => return Err(format!("unknown argument {a:?}")),
        }
    }
    Ok(e)
}

/// The whole check. Ok: what passed.
pub fn run(
    native: &str,
    play: &str,
    route: &str,
    extra: &Extra,
    vars: &Vars,
) -> Result<String, Stop> {
    let r = Route::read(Path::new(route), vars).map_err(Bad)?;
    if r.state.is_some() {
        return Err(Bad(format!(
            "{route} starts from a state: a native program starts at power-on"
        )));
    }
    if !r.rom.exists() {
        return Err(Bad(format!("ROM {} is missing", r.rom.display())));
    }
    let name = Path::new(route)
        .file_stem()
        .map_or(String::new(), |s| s.to_string_lossy().into_owned());
    let out = PathBuf::from("out/native-check").join(&name);
    if out.exists() {
        std::fs::remove_dir_all(&out).map_err(|e| Unrun(format!("{}: {e}", out.display())))?;
    }
    std::fs::create_dir_all(&out).map_err(|e| Unrun(format!("{}: {e}", out.display())))?;
    let frames = r.frames();

    // What the native program never writes, known before any run: code
    // copies. Printed now, so they show even when a run fails.
    let rom = std::fs::read(&r.rom).map_err(|e| Unrun(format!("{}: {e}", r.rom.display())))?;
    let mut fixed = code_copies(rom);
    let mut stacks = Vec::new();
    if let Some(f) = holes_file(Path::new(""), &r.rom, extra) {
        let text = std::fs::read_to_string(&f).map_err(|e| Bad(format!("{}: {e}", f.display())))?;
        let ram = Ram::parse(&text, &f).map_err(|e| Bad(format!("{}: {e}", f.display())))?;
        fixed.extend(ram.copies);
        stacks = ram.stacks;
        fixed.extend(stacks.iter().cloned());
        fixed.extend(ram.garbage);
    }
    if let Some(f) = named(&r.rom, extra).map(|n| PathBuf::from(format!("mods/{n}/leftovers.toml")))
        && f.is_file()
    {
        let text = std::fs::read_to_string(&f).map_err(|e| Bad(format!("{}: {e}", f.display())))?;
        let all = left(&text).map_err(|e| Bad(format!("{}: {e}", f.display())))?;
        fixed.extend(all);
    }
    for s in &fixed {
        let only = match s.only {
            Some(Only::GoesOn(word)) => format!(" where the lift has {word:#010x}"),
            Some(Only::Junk) => " where the lift has junk".into(),
            None => String::new(),
        };
        println!(
            "native {name}: not compared {:#010x}..{:#010x}{only}: {}",
            s.start, s.end, s.why
        );
    }

    // Independent runs, each with its own scope and files. The interpreter
    // also tracks the lowest stack pointer. Keep failure priority stable.
    let interp_log = std::thread::scope(|scope| {
        let interpreted = scope.spawn(|| {
            runner(
                &out,
                "interp",
                play,
                &r,
                &["--timing", "native", "--interp"],
                true,
            )
        });
        let lifted = scope.spawn(|| runner(&out, "native", native, &r, &[], true));
        runner(&out, "play", play, &r, &["--timing", "native"], true)?;
        let log = interpreted
            .join()
            .map_err(|_| Unrun("interpreter runner panicked".into()))??;
        lifted
            .join()
            .map_err(|_| Unrun("native runner panicked".into()))??;
        Ok::<_, Stop>(log)
    })?;
    let low_sp = lowest_sp(&interp_log).ok_or(Unrun(format!(
        "{play} --interp didn't report its lowest sp ({})",
        out.join("interp.log").display()
    )))?;

    // The skip runs from the lowest sp in IWRAM to IWRAM's end. An sp
    // outside IWRAM (r13 used as a scratch register, or a task's stack in
    // EWRAM) passes only inside a stack the holes file names, which is
    // skipped whole.
    if !(IWRAM_BASE..=IWRAM_END).contains(&low_sp) {
        return Err(Fail(format!(
            "the play build's sp was never in IWRAM (lowest {low_sp:#010x}): no guest stack to skip"
        )));
    }
    if let Some(out_sp) = outside_sp(&interp_log) {
        outside_held(out_sp, &stacks).map_err(Fail)?;
    }
    let stack = Skip {
        start: low_sp,
        end: IWRAM_END,
        why: format!("the guest stack, from the lowest sp {low_sp:#010x}"),
        only: None,
    };
    println!(
        "native {name}: not compared {:#010x}..{:#010x}: {}",
        stack.start, stack.end, stack.why
    );
    let mut skips = vec![stack];
    skips.extend(fixed);

    compare(
        &out.join("play.rec"),
        &out.join("interp.rec"),
        ("play", "interpreter"),
        &[],
        frames,
    )
    .map_err(|e| match e {
        Differ::Fail(f) => Fail(format!(
            "the play build's compiled code differs from its interpreter (so from itself): {f}"
        )),
        Differ::Unrun(f) => Unrun(f),
    })?;
    let (said, loud) = compare(
        &out.join("play.rec"),
        &out.join("native.rec"),
        PLAY_NATIVE,
        &skips,
        frames,
    )
    .map_err(|e| match e {
        Differ::Fail(f) => Fail(format!("native differs from play: {f}")),
        Differ::Unrun(f) => Unrun(f),
    })?;
    // Sound the native program can't make: a fail, unless the run says
    // why it may pass without it.
    let said = match (loud, &extra.no_audio) {
        (0, _) => said,
        (_, Some(why)) => format!("{said} (--no-audio: {why})"),
        (n, None) => {
            return Err(Fail(format!(
                "the play build made sound in {n} frames and the native program none: {said}; \
                 give --no-audio WHY to pass without it"
            )));
        }
    };
    let mut parts = vec![format!("{frames} frames, {said}")];

    if let Some(p) = &extra.packed {
        runner(&out, "packed", p, &r, &[], true)?;
        same_as_guest_layout(&out, "packed", frames)?;
        parts.push(format!(
            "the play layout draws the same {frames} frames, its records the same"
        ));
    }
    if let Some(p) = &extra.planted_packed {
        let bin = p.split_whitespace().next().unwrap_or_default();
        runner(&out, "planted-packed", p, &r, &[], true)?;
        match same_as_guest_layout(&out, "planted-packed", frames) {
            Ok(()) => {
                return Err(Fail(format!(
                    "the planted layout fault ({bin}) matched the guest layout: the check can't see it"
                )));
            }
            Err(Fail(f)) => {
                println!("native {name}: planted layout fault caught ({bin}): {f}");
                parts.push(format!("planted layout fault caught ({bin}: {f})"));
            }
            Err(e) => return Err(e),
        }
    }
    if let Some(p) = &extra.dense {
        // Dense function IDs (native/fnref-dense): RAM holds IDs where
        // NATIVE holds keys, so RAM isn't compared; the rest of the
        // records is, the picture and the audio with it.
        runner(&out, "dense", p, &r, &[], true)?;
        let ram = [Skip {
            start: 0x0200_0000,
            end: IWRAM_END,
            why: "dense IDs where the guest has keys".into(),
            only: None,
        }];
        compare(
            &out.join("native.rec"),
            &out.join("dense.rec"),
            ("ROM keys", "dense IDs"),
            &ram,
            frames,
        )
        .map_err(|e| match e {
            Differ::Fail(f) => Fail(format!(
                "the dense IDs' build differs from the ROM keys' (RAM not compared): {f}"
            )),
            Differ::Unrun(f) => Unrun(f),
        })?;
        parts.push(format!(
            "the dense IDs' build draws the same {frames} frames, its records the same but RAM"
        ));
    }
    for (i, p) in extra.planted.iter().enumerate() {
        let run = match i {
            0 => "planted".to_string(),
            _ => format!("planted-{}", i + 1),
        };
        let bin = p.split_whitespace().next().unwrap_or_default();
        // A planted fault the build stops on (its own `native-stop:`, a
        // check of the prelude's: a guest-pc build's misaligned load,
        // native/lift-aligned-params) is caught, as a route would fail on it.
        if let Err(e) = runner(&out, &run, p, &r, &[], true) {
            let log = std::fs::read_to_string(out.join(format!("{run}.log"))).unwrap_or_default();
            match (e, log.lines().find(|l| l.starts_with("native-stop:"))) {
                (Fail(_), Some(stop)) => {
                    let f = format!("it stopped: {}", stop.trim());
                    println!("native {name}: planted fault caught ({bin}): {f}");
                    parts.push(format!("planted fault caught ({bin}: {f})"));
                    continue;
                }
                (e, _) => return Err(e),
            }
        }
        match compare(
            &out.join("play.rec"),
            &out.join(format!("{run}.rec")),
            PLAY_NATIVE,
            &skips,
            frames,
        ) {
            Ok(_) => {
                return Err(Fail(format!(
                    "the planted fault ({bin}) matched the play build: the check can't see it"
                )));
            }
            Err(Differ::Unrun(e)) => return Err(Unrun(e)),
            Err(Differ::Fail(f)) => {
                println!("native {name}: planted fault caught ({bin}): {f}");
                parts.push(format!("planted fault caught ({bin}: {f})"));
            }
        }
    }
    Ok(parts.join("; "))
}

/// Whether RUN, a play-layout build's run in `out`, drew NATIVE's frames
/// and recorded what it did; `Fail` names the first difference.
fn same_as_guest_layout(out: &Path, run: &str, frames: u64) -> Result<(), Stop> {
    let (a, b) = (
        read_hashes(&out.join("native-hashes.txt"))?,
        read_hashes(&out.join(format!("{run}-hashes.txt")))?,
    );
    if let Some(i) = (0..a.len().max(b.len())).find(|&i| a.get(i) != b.get(i)) {
        return Err(Fail(format!(
            "the play layout draws differently from the guest layout at frame {}: {} and {}",
            i + 1,
            a.get(i).map_or("(none)", String::as_str),
            b.get(i).map_or("(none)", String::as_str)
        )));
    }
    // Its records too, whole: both are native programs, so nothing is
    // skipped (a byte the layout moved shows here first).
    compare(
        &out.join("native.rec"),
        &out.join(format!("{run}.rec")),
        ("guest layout", "play layout"),
        &[],
        frames,
    )
    .map(|_| ())
    .map_err(|e| match e {
        Differ::Fail(f) => Fail(format!(
            "the play layout's record differs from the guest layout's: {f}"
        )),
        Differ::Unrun(f) => Unrun(f),
    })
}

/// Run `cmd` (a binary and its flags) along `r` into `out`: NAME.rec (if
/// `record`), NAME-hashes.txt, NAME.txt and NAME.log. A play build (given
/// `flags`) gets the ROM first. Returns its stderr.
pub(crate) fn runner(
    out: &Path,
    name: &str,
    cmd: &str,
    r: &Route,
    flags: &[&str],
    record: bool,
) -> Result<String, Stop> {
    let play = !flags.is_empty();
    let mut words = cmd.split_whitespace();
    let bin = words.next().ok_or(Bad(format!("{name}: no binary")))?;
    let mut c = Command::new("systemd-run");
    c.args([
        "--user",
        "--scope",
        "-q",
        "-p",
        "MemoryMax=3G",
        "-p",
        "MemorySwapMax=0",
    ])
    .arg(bin);
    if play {
        c.arg(&r.rom);
    }
    c.args(words)
        .args(["--headless", "--frames", &r.frames().to_string()]);
    if !r.input.is_empty() {
        c.args(["--input", &r.input]);
    }
    c.args(flags);
    if record {
        c.arg("--native-record")
            .arg(out.join(format!("{name}.rec")));
    }
    let (stdout, stderr) = (
        out.join(format!("{name}.txt")),
        out.join(format!("{name}.log")),
    );
    let start = std::time::Instant::now();
    let status = c
        .arg("--frame-hashes")
        .arg(out.join(format!("{name}-hashes.txt")))
        .stdin(Stdio::null())
        .stdout(file(&stdout)?)
        .stderr(file(&stderr)?)
        .status()
        .map_err(|e| Unrun(format!("{bin}: {e}")))?;
    if std::env::var_os("GBAA_LIFT_TIMINGS").is_some() {
        eprintln!("route-check: {name} {:.3}s", start.elapsed().as_secs_f64());
    }
    if !status.success() {
        return Err(Fail(format!(
            "{bin} exited with an error ({}: {})",
            stderr.display(),
            tail(&stderr)
        )));
    }
    std::fs::read_to_string(&stderr).map_err(|e| Unrun(format!("{}: {e}", stderr.display())))
}

/// gbaa-desktop's `lowest sp 0x…` line.
fn lowest_sp(log: &str) -> Option<u32> {
    let l = log
        .lines()
        .find_map(|l| l.strip_prefix("gbaa-desktop: lowest sp 0x"))?;
    u32::from_str_radix(l.trim(), 16).ok()
}

/// gbaa-desktop's `sp outside IWRAM 0x…..=0x…` line: the lowest and
/// highest sp it saw outside IWRAM (none: no line).
fn outside_sp(log: &str) -> Option<(u32, u32)> {
    let l = log
        .lines()
        .find_map(|l| l.strip_prefix("gbaa-desktop: sp outside IWRAM 0x"))?;
    let (lo, hi) = l.trim().split_once("..=0x")?;
    Some((
        u32::from_str_radix(lo, 16).ok()?,
        u32::from_str_radix(hi, 16).ok()?,
    ))
}

/// Every sp outside IWRAM, `lo..=hi`, lies in one of the holes file's
/// `[[stack]]`s (`start..=end`: an empty stack's sp is its end); else the
/// failure, naming them.
fn outside_held((lo, hi): (u32, u32), stacks: &[Skip]) -> Result<(), String> {
    if stacks.iter().any(|s| s.start <= lo && hi <= s.end) {
        return Ok(());
    }
    Err(format!(
        "the play build's sp went outside IWRAM, {lo:#010x}..={hi:#010x}, and no [[stack]] of \
         the holes file holds it all (a task's stack elsewhere names its range there; else r13 \
         as a scratch register, which this check doesn't handle)"
    ))
}

/// The copies of code out of ROM into IWRAM (agb's `.iwram`): the native
/// program runs that code as Rust functions and copies none of it. The
/// whole copy is skipped, so a variable copied with the code (an agb
/// `#[link_section = ".iwram"]` static) isn't compared: the skip says so.
/// Copies into EWRAM are compared whole (agb's `.ewram` carries `.data`).
fn code_copies(rom: Vec<u8>) -> Vec<Skip> {
    let d = codegen::pass_cache::discover(&rom, &[]);
    d.copies
        .iter()
        .filter(|&&(_, dst, n)| {
            (IWRAM_BASE..IWRAM_END).contains(&dst)
                && d.ram_entries
                    .iter()
                    .any(|&e| (dst..dst + n).contains(&(e & !1)))
        })
        .map(|&(src, dst, n)| Skip {
            start: dst,
            end: (dst + n).min(IWRAM_END),
            why: format!("code copied from ROM {src:#010x} (and any variables copied with it)"),
            only: None,
        })
        .collect()
}

/// The holes file the lifter takes for this ROM: `--holes FILE`, else
/// `holes/<name>.toml`, else `mods/<name>/holes.toml` (a commercial game's,
/// private), under ROOT (the checkout: `just lift` looks there); `None`
/// if there is none.
fn holes_file(root: &Path, rom: &Path, extra: &Extra) -> Option<PathBuf> {
    if let Some(f) = &extra.holes {
        return Some(PathBuf::from(f));
    }
    let name = named(rom, extra)?;
    [
        root.join(format!("holes/{name}.toml")),
        root.join(format!("mods/{name}/holes.toml")),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// The game's name: `--name`'s, else its ROM's.
fn named(rom: &Path, extra: &Extra) -> Option<String> {
    let stem = || Some(rom.file_stem()?.to_string_lossy().to_lowercase());
    extra.name.clone().or_else(stem)
}

fn read_hashes(p: &Path) -> Result<Vec<String>, Stop> {
    Ok(std::fs::read_to_string(p)
        .map_err(|e| Unrun(format!("{}: {e}", p.display())))?
        .lines()
        .map(String::from)
        .collect())
}

pub enum Differ {
    Fail(String),
    Unrun(String),
}

/// The two sides' names in a difference: the record compared against,
/// then the one checked.
pub type Sides = (&'static str, &'static str);

/// The usual pair: the play build and the native program.
pub const PLAY_NATIVE: Sides = ("play", "native");

/// Compare two records frame by frame, naming a difference's values by
/// `sides` (`a`'s name, then `b`'s). Ok: what was compared, and how
/// many frames had sound in `a` that `b` didn't make (no audio at all).
pub fn compare(
    a: &Path,
    b: &Path,
    sides: Sides,
    skips: &[Skip],
    frames: u64,
) -> Result<(String, u64), Differ> {
    let (na, nb) = sides;
    let open =
        |p: &Path| Reader::open(p).map_err(|e| Differ::Unrun(format!("{}: {e}", p.display())));
    let (mut ra, mut rb) = (open(a)?, open(b)?);
    let mut n = 0;
    // Frames whose audio both made, or play's was silent (as the native
    // program's none is), or play's wasn't.
    let (mut compared, mut silent, mut loud) = (0, 0, 0);
    let mut passed = Passed::default();
    loop {
        let fa = ra
            .read_frame()
            .map_err(|e| Differ::Unrun(format!("{}: {e}", a.display())))?;
        let fb = rb
            .read_frame()
            .map_err(|e| Differ::Unrun(format!("{}: {e}", b.display())))?;
        let (fa, fb) = match (fa, fb) {
            (None, None) => break,
            (Some(x), Some(y)) => (x, y),
            (x, _) => {
                return Err(Differ::Fail(format!(
                    "{} ends after {n} frames",
                    if x.is_none() { na } else { nb }
                )));
            }
        };
        n += 1;
        if let Some(d) = frame_diff(fa, fb, sides, skips, &mut passed) {
            return Err(Differ::Fail(d));
        }
        match (fa.audio, fb.audio) {
            (Some(_), Some(_)) => compared += 1,
            // Silence the native program can't make is silence still.
            (Some(x), None) if x.silent => silent += 1,
            (Some(_), None) => loud += 1,
            _ => {}
        }
    }
    if n != frames {
        return Err(Differ::Fail(format!("{n} frames recorded, not {frames}")));
    }
    let audio = if loud > 0 {
        format!(
            "audio NOT compared: the native program makes none, and play's had sound in {loud} \
             of {n} frames"
        )
    } else if compared > 0 {
        format!("audio the same in {compared} frames")
    } else if silent > 0 {
        format!("audio silent in both ({silent} frames: the native program makes none)")
    } else {
        "audio: neither makes any".into()
    };
    Ok((
        format!(
            "0 differences in pictures, RAM, I/O, palette, VRAM and OAM{}; {audio}",
            passed.line()
        ),
        loud,
    ))
}

/// What differed and was let pass ([`let_pass`]): the words that tasks go on
/// at, the bytes of registers, and in how many frames.
#[derive(Default)]
struct Passed {
    words: BTreeSet<u32>,
    bytes: BTreeSet<u32>,
    frames: usize,
    last: Option<u64>,
}

impl Passed {
    fn add(&mut self, frame: u64, addr: u32, only: Only) {
        match only {
            Only::GoesOn(_) => self.words.insert(addr & !3),
            Only::Junk => self.bytes.insert(addr),
        };
        self.frames += usize::from(self.last.replace(frame) != Some(frame));
    }

    /// For the end of the pass line: nothing, if nothing was.
    fn line(&self) -> String {
        if self.frames == 0 {
            return String::new();
        }
        format!(
            "; let pass in {} frames: {} words of where a task goes on, {} bytes of registers \
             that nobody set",
            self.frames,
            self.words.len(),
            self.bytes.len()
        )
    }
}

/// The first difference between two frames' records, named. What differs and
/// may is added to `passed`.
fn frame_diff(
    a: &Frame,
    b: &Frame,
    (na, nb): Sides,
    skips: &[Skip],
    passed: &mut Passed,
) -> Option<String> {
    let f = a.frame;
    if a.frame != b.frame {
        return Some(format!("frame numbers {} and {}", a.frame, b.frame));
    }
    for r in Region::ALL {
        let (x, y) = (a.region(r), b.region(r));
        // Most bytes agree, even when there are differences in the stack
        // or ignored registers. Only differing bytes need a mask lookup.
        if x == y {
            continue;
        }
        let mut first = None;
        let mut count = 0;
        for i in 0..x.len() {
            if x[i] == y[i] {
                continue;
            }
            let addr = r.base() + i as u32;
            let mask = mask(r, addr, skips);
            if (x[i] ^ y[i]) & mask == 0 {
                continue;
            }
            if let Some(only) = let_pass(addr, word(x, i), word(y, i), skips) {
                passed.add(f, addr, only);
                continue;
            }
            count += 1;
            first.get_or_insert(i);
        }
        if let Some(i) = first {
            let addr = r.base() + i as u32;
            let mut s = format!(
                "frame {f}: {} byte {addr:#010x}: {na} {:#04x}, {nb} {:#04x}",
                r.name(),
                x[i],
                y[i]
            );
            if r == Region::Io {
                let o = i as u32 & !1;
                write!(s, " ({})", io_name(o)).unwrap();
            }
            write!(s, "; {count} bytes differ in {}", r.name()).unwrap();
            if a.hash != b.hash {
                write!(s, ", and the picture").unwrap();
            }
            return Some(s);
        }
    }
    if a.hash != b.hash {
        return Some(format!(
            "frame {f}: the picture: {na} {:016x}, {nb} {:016x}",
            a.hash, b.hash
        ));
    }
    if let (Some(x), Some(y)) = (a.audio, b.audio)
        && x != y
    {
        return Some(format!(
            "frame {f}: audio: {na} {} samples hash {:016x}, {nb} {} samples hash {:016x}",
            x.samples, x.hash, y.samples, y.hash
        ));
    }
    None
}

/// The word that byte `i` is of.
fn word(ram: &[u8], i: usize) -> u32 {
    let word = ram.get(i & !3..).and_then(|w| w.first_chunk());
    word.map_or(0, |w| u32::from_le_bytes(*w))
}

/// What lets the byte at `addr`, of these words, pass: one that the native
/// program can't have as the ROM does, and it has there what it is said to.
fn let_pass(addr: u32, play: u32, native: u32, skips: &[Skip]) -> Option<Only> {
    let all = skips.iter().filter(|s| (s.start..s.end).contains(&addr));
    all.filter_map(|s| s.only).find(|only| match *only {
        Only::GoesOn(word) => word == native && matches!(play >> 24, 8 | 9) && play & 1 != 0,
        Only::Junk => {
            let i = addr as usize % 4;
            native.to_le_bytes()[i] == JUNK[i]
        }
    })
}

/// The bits of byte `addr` of region `r` compared.
fn mask(r: Region, addr: u32, skips: &[Skip]) -> u8 {
    if r == Region::Io {
        let o = addr - r.base();
        return IO
            .iter()
            .find(|&&(s, e, _, _)| (s..e).contains(&(o & !1)))
            .map_or(0, |&(_, _, m, _)| (m >> (8 * (o & 1))) as u8);
    }
    if (skips.iter()).any(|s| s.only.is_none() && (s.start..s.end).contains(&addr)) {
        0
    } else {
        0xFF
    }
}

fn io_name(o: u32) -> &'static str {
    IO.iter()
        .find(|&&(s, e, _, _)| (s..e).contains(&o))
        .map_or("?", |&(_, _, _, n)| n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_first_differing_byte_outside_the_skips() {
        let (mut a, mut b) = (Frame::new(), Frame::new());
        a.frame = 3;
        b.frame = 3;
        let skips = [Skip {
            start: 0x0300_7F00,
            end: IWRAM_END,
            why: "stack".into(),
            only: None,
        }];
        // In the stack: skipped.
        b.region_mut(Region::Iwram)[0x7F10] = 1;
        assert_eq!(
            frame_diff(&a, &b, PLAY_NATIVE, &skips, &mut Passed::default()),
            None
        );
        // DMA's registers and KEYINPUT: not compared.
        b.set_io16(0x0B0, 5);
        b.set_io16(0x130, 0x03FE);
        assert_eq!(
            frame_diff(&a, &b, PLAY_NATIVE, &skips, &mut Passed::default()),
            None
        );
        // The serial port's: compared, now the library keeps them.
        b.set_io16(0x128, 0x0080);
        assert!(
            frame_diff(&a, &b, PLAY_NATIVE, &skips, &mut Passed::default())
                .unwrap()
                .contains("serial")
        );
        b.set_io16(0x128, 0);
        b.set_io16(0x134, 0x8000);
        assert!(
            frame_diff(&a, &b, PLAY_NATIVE, &skips, &mut Passed::default())
                .unwrap()
                .contains("RCNT")
        );
        b.set_io16(0x134, 0);
        // A timer: compared, now the library has the play build's.
        b.set_io16(0x102, 0x0080);
        assert!(
            frame_diff(&a, &b, PLAY_NATIVE, &skips, &mut Passed::default())
                .unwrap()
                .contains("timers")
        );
        b.set_io16(0x102, 0);
        b.region_mut(Region::Ewram)[0xC0] = 2;
        assert_eq!(
            frame_diff(&a, &b, PLAY_NATIVE, &skips, &mut Passed::default()).unwrap(),
            "frame 3: EWRAM byte 0x020000c0: play 0x00, native 0x02; 1 bytes differ in EWRAM"
        );
        let mut c = Frame::new();
        c.frame = 3;
        c.set_io16(0x82, 0x100);
        assert!(
            frame_diff(&a, &c, PLAY_NATIVE, &skips, &mut Passed::default())
                .unwrap()
                .contains("0x04000083")
        );
        assert!(
            frame_diff(&a, &c, PLAY_NATIVE, &skips, &mut Passed::default())
                .unwrap()
                .contains("sound registers")
        );
    }

    #[test]
    fn names_the_sides_it_is_given() {
        let (a, mut b) = (Frame::new(), Frame::new());
        b.region_mut(Region::Ewram)[0xC4] = 1;
        assert_eq!(
            frame_diff(
                &a,
                &b,
                ("guest layout", "play layout"),
                &[],
                &mut Passed::default()
            )
            .unwrap(),
            "frame 0: EWRAM byte 0x020000c4: guest layout 0x00, play layout 0x01; \
             1 bytes differ in EWRAM"
        );
    }

    #[test]
    fn reads_the_lowest_sp() {
        let log = "x\ngbaa-desktop: lowest sp 0x03007e40\n";
        assert_eq!(lowest_sp(log), Some(0x0300_7E40));
        assert_eq!(lowest_sp("nothing"), None);
        assert_eq!(outside_sp(log), None);
        let log = "gbaa-desktop: lowest sp 0x03007e40\ngbaa-desktop: sp outside IWRAM 0x0203bfc0..=0x0203cbe0\n";
        assert_eq!(outside_sp(log), Some((0x0203_bfc0, 0x0203_cbe0)));
    }

    #[test]
    fn stacks_outside_iwram_must_be_named() {
        let text = "[[stack]]\nstart = 0x0203bee0\nend = 0x0203ffe0\nwhy = \"task stacks\"\n";
        let stacks = Ram::parse(text, Path::new("mods/x/holes.toml"))
            .unwrap()
            .stacks;
        assert_eq!((stacks[0].start, stacks[0].end), (0x0203_bee0, 0x0203_ffe0));
        assert!(stacks[0].why.contains("task stacks"));
        // Inside, an empty stack's sp at the end included: held.
        assert!(outside_held((0x0203_bfc0, 0x0203_ffe0), &stacks).is_ok());
        // Past either end, or with no [[stack]]: not.
        assert!(outside_held((0x0203_bed0, 0x0203_c000), &stacks).is_err());
        assert!(outside_held((0x0203_bfc0, 0x0203_ffe4), &stacks).is_err());
        assert!(outside_held((0x0203_bfc0, 0x0203_c000), &[]).is_err());
    }

    #[test]
    fn a_task_goes_on_where_the_native_program_cant_say() {
        let skips = left(
            "[[leftover]]\nstart = 0x02000000\nend = 0x02000004\nfrom = \"x\"\n\
             [[returns]]\nstart = 0x03000010\nend = 0x03000014\nlift = 0x08000301\nwhy = \"x\"\n",
        )
        .unwrap();
        let same = |at: usize, play: u32, native: u32| {
            let (mut a, mut b) = (Frame::new(), Frame::new());
            a.region_mut(Region::Iwram)[at..at + 4].copy_from_slice(&play.to_le_bytes());
            b.region_mut(Region::Iwram)[at..at + 4].copy_from_slice(&native.to_le_bytes());
            frame_diff(&a, &b, PLAY_NATIVE, &skips, &mut Passed::default()).is_none()
        };
        assert!(same(0x10, 0x0800_9413, 0x0800_0301));
        // Another place, another word of the native program's, and no address.
        assert!(!same(0x14, 0x0800_9413, 0x0800_0301));
        assert!(!same(0x10, 0x0800_9413, 0x0800_0303));
        assert!(!same(0x10, 0, 0x0800_0301));
        assert!(!same(0x10, 0x0800_9412, 0x0800_0301));
        let bad = "[[returns]]\nstart = 0x10\nend = 0x10\nlift = 1\nwhy = \"x\"\n";
        assert!(left(bad).is_err());
    }

    #[test]
    fn what_is_let_pass_is_counted() {
        let skips = left(
            "[[returns]]\nstart = 0x03000010\nend = 0x03000018\nlift = 0x08000301\nwhy = \"x\"\n\
             [[register]]\nstart = 0x03000020\nend = 0x03000024\nfrom = \"x\"\n",
        )
        .unwrap();
        let (mut a, mut b) = (Frame::new(), Frame::new());
        for at in [0x10, 0x14] {
            a.region_mut(Region::Iwram)[at..at + 4].copy_from_slice(&0x0800_9413u32.to_le_bytes());
            b.region_mut(Region::Iwram)[at..at + 4].copy_from_slice(&0x0800_0301u32.to_le_bytes());
        }
        b.region_mut(Region::Iwram)[0x22] = JUNK[2];
        let mut passed = Passed::default();
        for frame in 1..=3 {
            (a.frame, b.frame) = (frame, frame);
            assert_eq!(frame_diff(&a, &b, PLAY_NATIVE, &skips, &mut passed), None);
        }
        assert_eq!(
            passed.line(),
            "; let pass in 3 frames: 2 words of where a task goes on, 1 bytes of registers that \
             nobody set"
        );
        assert_eq!(Passed::default().line(), "");
    }

    #[test]
    fn a_register_that_nobody_set_may_be_junk() {
        let skips =
            left("[[register]]\nstart = 0x03000012\nend = 0x03000014\nfrom = \"x\"\n").unwrap();
        let same = |at: usize, native: u8| {
            let (a, mut b) = (Frame::new(), Frame::new());
            b.region_mut(Region::Iwram)[at] = native;
            frame_diff(&a, &b, PLAY_NATIVE, &skips, &mut Passed::default()).is_none()
        };
        assert!(same(0x12, JUNK[2]) && same(0x13, JUNK[3]));
        // Another value, and the bytes beside them.
        assert!(!same(0x12, JUNK[3]));
        assert!(!same(0x11, JUNK[1]) && !same(0x14, JUNK[0]));
    }

    #[test]
    fn skips_the_holes_files_copies() {
        let text = r#"
[[copy]]
src = 0x08000104
dst = 0x03000c7c
len = 0x230
roots = [0x03000c7c]
why = "a dispatcher"

[[copy]]
src = 0x08004464
dst = 0x02010000
len = 0x10
roots = [0x02010001]
why = "a Thumb function"
"#;
        let skips = Ram::parse(text, Path::new("mods/x/holes.toml"))
            .unwrap()
            .copies;
        assert_eq!(
            skips.iter().map(|s| (s.start, s.end)).collect::<Vec<_>>(),
            [(0x0300_0C7C, 0x0300_0EAC), (0x0201_0000, 0x0201_0010)]
        );
        assert!(skips[0].why.contains("0x08000104"));
        assert!(skips[0].why.contains("mods/x/holes.toml"));
        // Inside a copy: skipped; just past its end: compared.
        let (a, mut b) = (Frame::new(), Frame::new());
        b.region_mut(Region::Iwram)[0xC7C] = 1;
        b.region_mut(Region::Iwram)[0xEAB] = 1;
        assert_eq!(
            frame_diff(&a, &b, PLAY_NATIVE, &skips, &mut Passed::default()),
            None
        );
        b.region_mut(Region::Iwram)[0xEAC] = 1;
        assert!(
            frame_diff(&a, &b, PLAY_NATIVE, &skips, &mut Passed::default())
                .unwrap()
                .contains("0x03000eac")
        );
    }

    #[test]
    fn finds_the_holes_file_by_name() {
        let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
        let rom = Path::new("/roms/No Such Game.gba");
        let given = Extra {
            holes: Some("h.toml".into()),
            ..Extra::default()
        };
        assert_eq!(holes_file(root, rom, &given), Some(PathBuf::from("h.toml")));
        // A name with no file: none.
        assert_eq!(holes_file(root, rom, &Extra::default()), None);
        // By the ROM's file name lowercased, or --name: native-spike's.
        let spike = Some(root.join("holes/native-spike.toml"));
        let found = holes_file(root, Path::new("/x/Native-Spike.gba"), &Extra::default());
        assert_eq!(found, spike);
        let named = Extra {
            name: Some("native-spike".into()),
            ..Extra::default()
        };
        assert_eq!(holes_file(root, rom, &named), spike);
    }
}
