//! The print itself, run: the crate of a game ([`crate::whole`]) built by
//! the compiler, and each of its functions run beside the tree it was
//! printed from, which [`crate::check`] holds to the ARM code. What the
//! compiler reads otherwise than we meant it (a type's width, an order, a
//! name that is something else there) shows here and nowhere before.
//!
//! [`make`] writes two crates: `game`, the print with every call between its
//! functions going to [`hook`] and a [`tick`] in every loop, and `run`, a
//! program of a few lines that has the console it asks for from here and
//! does [`main`]. Both sides run on the check's own inputs, with the stack
//! in work RAM where neither has anything else, and have to make the same
//! calls with the same arguments and memory, use the same devices in the same
//! order, wait at the same places, and end the same.
//!
//! The verdicts are a file, a line a function: its address and `same`,
//! `differs: why` or `unseen: why`. `same` is followed by how many runs were,
//! how many of them only as far as the tree's run went, which was stopped (a
//! loop without end always is), and how many were left out and why: what the program would end in, at a
//! pointer to where nothing of its kind can be, and what the tree has no run
//! for to hold it to.

use crate::arm::Status;
use crate::check::{self, BIOS, Bad, Checker, End, Event, JUNK, Ran, Reg, SP, Trace, UP};
use crate::game::Game;
use crate::inputs::{Gave, Input};
use crate::mem::{Mem, REGIONS, device, real, stack};
use crate::print::func_name;
use crate::tree::Prog;
pub use crate::value::pointed;
use crate::value::{At, Cpu, W};
use crate::view::{Whole, World};
use crate::views::{view, whole as whole_of};
use crate::whole::{Crate, Face, of_word, of_words, to_words, whole, word, write};
use rayon::prelude::*;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::null_mut;

#[cfg(test)]
mod tests;

// ---- the crates ----

/// What the print's words are there, and who is told of what it does.
const HEARD: &str = include_str!("text/heard.rs.txt");
const RUN: &str = include_str!("text/run.rs.txt");

/// How many functions go in one table: what the compiler takes in one piece.
const PIECE: usize = 1000;

/// The functions `ks` as the crate `game`.
pub fn heard(g: &mut Game, ks: &[u32], guest: &Path) -> Result<Crate, String> {
    let mut c = whole(g, ks, guest)?;
    for (n, t) in &mut c.files {
        if n.starts_with("src/code/") && !n.ends_with("/mod.rs") {
            *t = listened(t).map_err(|e| format!("{n}: {e}"))?;
        }
    }
    let mut out = HEARD.replace("JUNK", &format!("{JUNK:#x}"));
    for &k in c.calls.keys() {
        out += &stub(g, k);
    }
    let all: Vec<u32> = c.calls.keys().copied().collect();
    let pieces = all.chunks(PIECE).enumerate();
    for (i, ks) in pieces.clone() {
        let _ = writeln!(out, "static T{i}: &[(u32, F)] = &[");
        ks.iter().for_each(|&k| out += &entry(g, k));
        out += "];\n";
    }
    let names: Vec<String> = pieces.map(|(i, _)| format!("T{i}")).collect();
    let _ = writeln!(
        out,
        "pub static ALL: &[&[(u32, F)]] = &[{}];",
        names.join(", ")
    );
    c.files.insert("src/heard.rs".into(), out);
    put(
        &mut c,
        "src/lib.rs",
        "pub mod game;",
        "pub mod game;\npub mod heard;",
    )?;
    put(&mut c, "src/game.rs", "code::*", "heard::*")?;
    put(&mut c, "src/game.rs", " uninit,", "")?;
    Ok(c)
}

fn put(c: &mut Crate, file: &str, old: &str, new: &str) -> Result<(), String> {
    let t = c.files.get_mut(file).ok_or(format!("no {file}"))?;
    if t.matches(old).count() != 1 {
        return Err(format!("{file} doesn't have one {old:?}"));
    }
    *t = t.replace(old, new);
    Ok(())
}

/// A file of the print with its functions under another name, so that who
/// calls them calls a [`stub`], a tick in each loop, and locals in memory
/// that start as what is there.
fn listened(t: &str) -> Result<String, String> {
    let mut out = String::new();
    for l in t.lines() {
        let (code, note) = l.split_once(" // ").unwrap_or((l, ""));
        let first = code.trim_start();
        let first = match first.split_once(": ") {
            Some((label, rest)) if label.starts_with('\'') => rest,
            _ => first,
        };
        if let Some(rest) = code.strip_prefix("pub fn ") {
            let _ = writeln!(out, "pub fn t_{rest}");
        } else if ["loop ", "while ", "for "]
            .iter()
            .any(|w| first.starts_with(w))
        {
            if !code.ends_with('{') {
                return Err(format!("a loop that goes on in the next line: {l}"));
            }
            let _ = writeln!(out, "{code} crate::heard::tick();");
        } else if let Some(at) = note.split("stack.").nth(1)
            && code.ends_with("= uninit();")
        {
            let at = at.split(|c: char| !c.is_ascii_alphanumeric()).next();
            let code = code.replace("uninit()", &format!("crate::heard::left({})", at.unwrap()));
            let _ = writeln!(out, "{code}");
        } else {
            let _ = writeln!(out, "{code}");
        }
    }
    Ok(out)
}

/// What is called in place of `k`.
fn stub(g: &Game, k: u32) -> String {
    let f = Face::of(g, k);
    let mut ps: Vec<String> = (f.takes.iter().enumerate())
        .map(|(i, t)| format!("a{i}: {t}"))
        .collect();
    if f.console {
        ps.push("g: &mut Game".into());
    }
    let stands = if f.console { "stands(g.sp);\n    " } else { "" };
    let words: Vec<String> = (f.takes.iter().enumerate())
        .map(|(i, t)| word(t, &format!("a{i}")))
        .collect();
    let (ret, back) = match &f.gives {
        Some(t) => (t.as_str(), of_words(t, "r")),
        None => ("()", "()".into()),
    };
    let (ret, back) = match f.stops {
        true => (format!("Result<{ret}, Exit>"), format!("Ok({back})")),
        false => (ret.into(), back),
    };
    format!(
        "pub fn {}({}) -> {ret} {{\n    {stands}let r = hook({k:#010x}, &[{}]);\n    {back}\n}}\n",
        func_name(g, k),
        ps.join(", "),
        words.join(", ")
    )
}

/// How to run the printed `k`.
fn entry(g: &Game, k: u32) -> String {
    let f = Face::of(g, k);
    let mut args: Vec<String> = (f.takes.iter().enumerate())
        .map(|(i, t)| of_word(t, &format!("p[{i}]")))
        .collect();
    if f.console {
        args.push("g".into());
    }
    let call = format!("code::t_{}({})", func_name(g, k), args.join(", "));
    let call = call + if f.stops { "?" } else { "" };
    let r = match &f.gives {
        Some(t) => format!("let r = {call}; Ok(vec![{}])", to_words(t, "r").join(", ")),
        None => format!("{call}; Ok(vec![])"),
    };
    format!("    ({k:#010x}, |p, g| {{ {r} }}),\n")
}

/// Writes both crates in `dir`, for the functions `ks`.
pub fn make(g: &mut Game, ks: &[u32], dir: &Path) -> Result<(), String> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let game = heard(g, ks, &here.join("../guest"))?;
    write(&game.files, &dir.join("game"))?;
    let mut run = Crate::default();
    let toml = format!(
        "[package]\nname = \"run\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n\
         [dependencies]\ngame = {{ path = \"../game\" }}\nguest = {{ path = {:?} }}\n\
         lifter = {{ path = {:?} }}\n\n[workspace]\n\n\
         # As `game` says of itself, which only counts here. There is too much of\n\
         # it to make it fast.\n\
         [profile.dev]\noverflow-checks = false\ndebug-assertions = false\ndebug = false\n\n\
         [profile.release.package.game]\nopt-level = 0\ncodegen-units = 256\n",
        here.join("../guest"),
        here
    );
    run.files.insert("Cargo.toml".into(), toml);
    run.files.insert("src/main.rs".into(), RUN.into());
    write(&run.files, &dir.join("run"))
}

/// What the program is given.
pub struct Asked<'a> {
    pub rom: &'a Path,
    pub names: &'a Path,
    pub facts: Option<&'a Path>,
    /// How many runs of a function are compared, at most.
    pub runs: usize,
    /// Where the verdicts go.
    pub to: &'a Path,
}

/// Builds the program in `dir` with `cargo` (which may be one that waits for
/// its turn) and runs it till every function has its line.
pub fn run(dir: &Path, mut cargo: Command, profile: &str, a: &Asked) -> Result<(), String> {
    let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let target = dir.join("target");
    let built = (cargo.args(["build", "-q", "--profile", profile]))
        .env("RUSTUP_AUTO_INSTALL", "0")
        .arg("--manifest-path")
        .arg(dir.join("run/Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .status()
        .map_err(|e| format!("cargo: {e}"))?;
    if !built.success() {
        return Err("the print doesn't build".into());
    }
    std::fs::write(a.to, "").map_err(|e| err(a.to, e))?;
    let kind = if profile == "dev" { "debug" } else { profile };
    let program = target.join(kind).join("run");
    // It ends at a function that crashes, with that one's line written, and
    // goes on with the others when started again.
    let mut had = 0;
    loop {
        let s = Command::new(&program)
            .args([a.rom, a.names, a.facts.unwrap_or(Path::new("-")), a.to])
            .arg(a.runs.to_string())
            .status()
            .map_err(|e| err(&program, e))?;
        if s.success() {
            return Ok(());
        }
        let now = std::fs::read(a.to).map_err(|e| err(a.to, e))?.len();
        if s.code() != Some(CRASHED) || now == had {
            return Err(format!("{}: {s}", program.display()));
        }
        had = now;
    }
}

// ---- in the program: the console ----

/// The bytes of work RAM, as `guest` has it.
pub const RAM: usize = EWRAM + 0x8000;
const EWRAM: usize = 0x4_0000;

/// Bytes outside work RAM that the print was handed a pointer to, and what
/// they were then.
struct Lent {
    at: u32,
    n: usize,
    was: Vec<u8>,
    /// Aligned as any type needs.
    now: Box<[u64]>,
    /// It may write them.
    write: bool,
}

/// The run of the print on this thread.
struct Now {
    c: *const Checker<'static>,
    i: *const Input,
    t: *mut Trace,
    mem: *mut Mem,
    ram: *mut [u8; RAM],
    /// The tree's run.
    tree: *const Ran,
    /// Whether its locals are where both can see them.
    locals: bool,
    ticks: usize,
    /// How often it used a device since its last call, and memory's writes up
    /// to the last time, or that call.
    used: usize,
    from: usize,
    /// What it did with a device after the tree was stopped that the tree
    /// hadn't since its last call.
    strange: Option<String>,
    /// Its console's stack pointer, if that was said since the last call.
    sp: Option<u32>,
    lent: Vec<Lent>,
}

thread_local! {
    static NOW: Cell<*mut Now> = const { Cell::new(null_mut()) };
    /// The function being run, for whoever finds it crashed.
    static AT: Cell<u32> = const { Cell::new(0) };
}

/// Why a run of the print was ended from here.
enum Stop {
    Bad(Bad),
    Wrong(String),
    /// An index past what it goes into.
    Astray,
    /// The tree's run was ended here.
    Over,
    /// A reference to where there is no such thing, or what else no host
    /// goes on from.
    Nowhere(String),
}

/// What a run of the print that isn't the tree's comes to.
enum Not {
    Wrong(String),
    /// It isn't, as far as the tree's run went: that was stopped.
    Part,
    /// Nothing: a host would end there. The tree had what it needs.
    Nowhere(String),
}

fn stop(s: Stop) -> ! {
    std::panic::resume_unwind(Box::new(s))
}

/// The parts of [`Now`], for as long as the caller looks.
fn now<'a>() -> &'a mut Now {
    // SAFETY: `beside` has it there while the print runs, which is the only
    // thing that gets here, and nothing keeps it over a call.
    unsafe { &mut *NOW.get() }
}

/// Where a byte of work RAM is in `guest`'s.
fn at(a: u32) -> Option<usize> {
    match a >> 24 {
        2 => Some(a as usize % EWRAM),
        3 => Some(EWRAM + a as usize % (RAM - EWRAM)),
        _ => None,
    }
}

impl Now {
    fn get(&self, a: u32) -> u8 {
        // SAFETY: both are this run's.
        unsafe {
            match at(a) {
                Some(o) => (&*self.ram)[o],
                None => (*self.mem).get(a),
            }
        }
    }
    fn put(&mut self, a: u32, x: u8) {
        // SAFETY: as above.
        unsafe {
            match at(a) {
                Some(o) => (&mut *self.ram)[o] = x,
                None => (*self.mem).put(a, x),
            }
        }
    }

    /// Has what was written through pointers where it belongs.
    fn back(&mut self) {
        let mut all = std::mem::take(&mut self.lent);
        for l in all.iter_mut().filter(|l| l.write) {
            let now: Vec<u8> = l.now.iter().flat_map(|w| w.to_le_bytes()).collect();
            for k in 0..l.n {
                if now[k] != l.was[k] {
                    self.put(l.at.wrapping_add(k as u32), now[k]);
                }
            }
            l.was.copy_from_slice(&now[..l.n]);
        }
        // The pointers are still somebody's.
        self.lent = all;
    }

    fn lend(&mut self, a: u32, n: usize, write: bool) -> *mut u8 {
        self.back();
        let was: Vec<u8> = (0..n).map(|k| self.get(a.wrapping_add(k as u32))).collect();
        let mut now = vec![0u64; n.div_ceil(8).max(1)];
        for (k, x) in was.iter().enumerate() {
            now[k / 8] |= (*x as u64) << (8 * (k % 8));
        }
        let now = now.into_boxed_slice();
        // No printed line holds this many.
        if self.lent.len() > 64 {
            self.lent.drain(..32);
        }
        self.lent.push(Lent {
            at: a,
            n,
            was,
            now,
            write,
        });
        self.lent.last_mut().unwrap().now.as_mut_ptr().cast()
    }

    /// What the tree did with devices since as many calls, and whether it was
    /// stopped after that.
    fn regs(&self) -> (&[Reg], bool) {
        // SAFETY: as in `get`.
        let (t, tree) = unsafe { (&*self.t, &*self.tree) };
        match (tree.0.events.get(t.events.len()), &tree.1) {
            (Some(e), _) => (&e.regs, false),
            (None, Some(e)) => (&e.regs, !e.back),
            (None, None) => (&[], true),
        }
    }

    /// The print uses what is at `a`, if that is a device: held to the
    /// tree's.
    fn uses(&mut self, a: u32, n: u32, put: Option<u32>) {
        let w = width(n);
        if !device(a, w) {
            return;
        }
        let (all, more) = self.regs();
        let Some(r) = all.get(self.used).cloned() else {
            if more {
                // In a loop that does nothing more it is one of its round's.
                let its = |r: &Reg| (r.touch.at, r.touch.w, r.touch.put) == (a, w, put);
                if !all.iter().any(its) {
                    let did = || format!("uses {a:#x} ({w:?}, {put:x?}), and the tree doesn't");
                    self.strange.get_or_insert_with(did);
                }
                return;
            }
            stop(Stop::Wrong(format!("uses {a:#x}, after the last device")));
        };
        if (r.touch.at, r.touch.w, r.touch.put) != (a, w, put) {
            let (x, of) = (put, &r.touch);
            stop(Stop::Wrong(format!(
                "uses {a:#x} ({w:?}, {x:x?}), not {:#x} ({:?}, {:x?})",
                of.at, of.w, of.put
            )));
        }
        self.used += 1;
        // A loop that looks at one for long writes nothing.
        if self.used < 256 || !r.mem.is_empty() {
            self.out();
            // SAFETY: as in `get`.
            let (c, mem) = unsafe { (&*self.c, &*self.mem) };
            if let Some(d) = memory(c, self.from, mem, &r.mem, self.locals) {
                stop(Stop::Wrong(format!("at {a:#x} {d}")));
            }
            self.from = mem.undo.len();
        }
    }

    /// Whether it did less with devices than the tree by here.
    fn unused(&self) -> Option<String> {
        let r = self.regs().0.get(self.used)?;
        Some(format!("doesn't use {:#x}", r.touch.at))
    }

    /// Whether it did less than the tree, which didn't come back: it goes on
    /// for longer, so that it has done all that.
    fn less(&self) -> Option<String> {
        // SAFETY: as in `get`.
        let (t, tree) = unsafe { (&*self.t, &self.tree.as_ref().unwrap().0) };
        let (n, of) = (t.events.len(), tree.events.len());
        if n < of {
            return Some(format!("makes {n} calls, not {of} or more"));
        }
        let (ours, trees) = (waits(t), waits(tree));
        let waits = || format!("waits at {ours:x?}, not {trees:x?} or more");
        (self.unused()).or_else(|| (!ours.starts_with(&trees)).then(waits))
    }

    /// The stack pointer of the console in the mode it is in now.
    fn stack(&mut self) -> u32 {
        // SAFETY: as in `get`.
        unsafe {
            let own = (*self.t).status.as_mut().and_then(Status::sp);
            own.map_or((*self.c).sp(), |sp| *sp)
        }
    }

    /// Notes in the status where the console's stack is; or where the tree's
    /// was at call `e`, if whom it calls isn't handed the console.
    fn stacks(&mut self, e: Option<&Event>) {
        let said = self.sp.take();
        // SAFETY: as in `get`.
        let Some(sp) = (unsafe { (*self.t).status.as_mut().and_then(Status::sp) }) else {
            return;
        };
        let trees = || e?.status.clone()?.sp().copied();
        *sp = said.or_else(trees).unwrap_or(*sp);
    }

    /// Notes in the check's memory what the print wrote in its RAM.
    fn out(&mut self) {
        self.back();
        // SAFETY: as in `get`.
        let (mem, ram) = unsafe { (&mut *self.mem, &*self.ram) };
        for (r, from) in [(1, 0), (2, EWRAM)] {
            let (start, size) = REGIONS[r];
            for p in (0..size as usize).step_by(4096) {
                let new = &ram[from + p..][..4096];
                if mem.ram[r][p..][..4096] == *new {
                    continue;
                }
                for (k, &x) in new.iter().enumerate() {
                    if mem.ram[r][p + k] != x {
                        mem.put(start + (p + k) as u32, x);
                    }
                }
            }
        }
    }
}

fn width(n: u32) -> W {
    match n {
        1 => W::B,
        2 => W::H,
        _ => W::W,
    }
}

/// Where time passed, as far as the print says: not out of which loop.
fn waits(t: &Trace) -> Vec<(usize, usize, u32)> {
    let left = crate::value::Wait::Left.id(0);
    let any = |w: u32| if w >> 28 == left >> 28 { left } else { w };
    t.waits.iter().map(|w| (w.0, w.1, any(w.2))).collect()
}

pub fn rom() -> &'static [u8] {
    // SAFETY: as in `Now::get`.
    unsafe { (*now().mem).rom }
}
pub fn far(a: u32, n: usize, lies: bool) -> *const u8 {
    plain(a, n, lies);
    let rom = rom();
    match a.checked_sub(0x0800_0000) {
        Some(o) if (o as usize) < rom.len() && o as usize + n <= rom.len() => {
            rom[o as usize..].as_ptr()
        }
        _ => now().lend(a, n, false),
    }
}
pub fn far_mut(a: u32, n: usize, lies: bool) -> *mut u8 {
    plain(a, n, lies);
    now().lend(a, n, true)
}
/// No reference here is to a device, or off its alignment: what that gives is
/// the console's to say, and the tree's run ends there.
fn plain(a: u32, n: usize, lies: bool) {
    if !lies {
        stop(Stop::Nowhere(format!("{a:#010x} is off its alignment")));
    }
    if device(a, W::B) || n == 2 && device(a, W::H) {
        stop(Stop::Nowhere(format!("{a:#010x} is a device")));
    }
}
/// The CPU's load: a word or a half off its alignment comes turned. `guest`
/// has room for the low bits of that.
pub fn load(a: u32, n: u32) -> u32 {
    let c = now();
    c.back();
    let at = a & !(n - 1);
    c.uses(at, n, None);
    let w = width(n);
    let x = match device(at, w) {
        // SAFETY: as in `Now::get`. It counts them.
        true => unsafe { (*c.mem).load(w, at) },
        false => (0..n).fold(0, |x, k| x | (c.get(at.wrapping_add(k)) as u32) << (8 * k)),
    };
    x.rotate_right(8 * (a - at))
}
pub fn store(a: u32, n: u32, x: u32) {
    let c = now();
    c.back();
    let at = a & !(n - 1);
    c.uses(at, n, Some(x & (!0 >> (32 - 8 * n))));
    if device(at, width(n)) {
        // SAFETY: as in `Now::get`.
        return unsafe { (*c.mem).store(width(n), at, x) };
    }
    for k in 0..n {
        c.put(at.wrapping_add(k), (x >> (8 * k)) as u8);
    }
}
/// Past a table's end: further in the memory it is in.
pub fn past(first: *mut u8, off: isize, n: usize) -> *mut u8 {
    let at = first.wrapping_offset(off);
    let c = now();
    let ram = c.ram as usize;
    let lent = (c.lent.iter()).map(|l| (l.now.as_ptr() as usize, l.n));
    let rom = (rom().as_ptr() as usize, rom().len());
    let mut all = [(ram, EWRAM), (ram + EWRAM, RAM - EWRAM), rom]
        .into_iter()
        .chain(lent);
    let has = |(from, size): (usize, usize), p: *const u8| {
        (p as usize)
            .checked_sub(from)
            .is_some_and(|o| o + n <= size)
    };
    if !all.any(|m| has(m, first) && has(m, at)) {
        stop(Stop::Astray);
    }
    at
}
pub fn idle() {
    // Which loop it is the print doesn't say.
    // SAFETY: as in `Now::get`.
    let (t, tree) = unsafe { (&*now().t, &*now().tree) };
    let at = tree.0.events.get(t.events.len()).map(|e| e.to);
    let id = crate::value::Wait::Idle.id(0);
    hook(at.filter(|to| to >> 28 == id >> 28).unwrap_or(id), &[]);
}
pub fn waited() {
    hook(crate::value::Wait::Left.id(0), &[]);
}
pub fn spin(at: u32) {
    hook(crate::value::Wait::Spin.id(at), &[]);
}
/// What it leaves in r0-r3.
pub fn bios(n: u8, args: &[u32]) -> (u32, u32, u32, u32) {
    let all = hook(BIOS | n as u32, args);
    (all[0], all[1], all[2], all[3])
}
/// The console's stack pointer, which goes with every call that is handed the
/// console.
pub fn stands(sp: u32) {
    now().sp = Some(sp);
}
/// What the print asks of the CPU.
pub fn cpu(what: Cpu, x: u32) -> u32 {
    // SAFETY: as in `Now::get`.
    match unsafe { &mut (*now().t).status } {
        Some(s) => s.ask(what, x),
        None => stop(Stop::Wrong("has to do with the CPU's mode".into())),
    }
}
/// The stack pointer in the next mode, from that in this.
pub fn set_cpsr(sp: u32, to: u32) -> u32 {
    stands(sp);
    hook(Cpu::SetCpsr.id(), &[to]);
    now().stack()
}
/// Round again in a loop.
pub fn tick() {
    let c = now();
    c.ticks += 1;
    if c.ticks > crate::run::STEPS {
        stop(Stop::Bad(Bad::Steps));
    }
}
/// What is on the stack where a local `at` bytes below the function's sp is.
pub fn left(at: u32, to: &mut [u8]) {
    let c = now();
    // SAFETY: as in `Now::get`.
    let sp = unsafe { (*c.c).sp() };
    for (k, x) in to.iter_mut().enumerate() {
        *x = c.get(sp - at + k as u32);
    }
}

/// A call by registers, as one of a function written by hand is: of what is
/// in them it passes what the function takes. Each is known by its number in
/// `guest`'s list: r0-r12, then N, Z, C and V.
pub fn enter(to: u32, has: impl Fn(usize) -> u32) -> Vec<(usize, u32)> {
    let n = now();
    // SAFETY: as in `Now::get`.
    let places = unsafe { &*n.c }.handed(to);
    let number = |at: &At| match *at {
        At::Reg(r) => r as usize,
        At::Flag(f) => 13 + f as usize,
        At::Stack(_) => stop(Stop::Wrong(format!("{to:#x} takes words on the stack"))),
    };
    let args: Vec<u32> = places.takes.iter().map(|at| has(number(at))).collect();
    let gives = places.gives.iter().map(number);
    gives.zip(hook(to, &args)).collect()
}

/// What a call gives where one word is taken.
pub fn first(r: Vec<u32>) -> u32 {
    r.first().copied().unwrap_or(0)
}

/// A call the print makes: held to the tree's, and answered like it.
pub fn hook(to: u32, mut args: &[u32]) -> Vec<u32> {
    let n = now();
    n.out();
    // SAFETY: as in `Now::get`.
    let (c, i, t, mem, tree) = unsafe { (&*n.c, &*n.i, &mut *n.t, &mut *n.mem, &*n.tree) };
    n.stacks(tree.0.events.get(t.events.len()));
    let wait = [crate::value::Wait::Left, crate::value::Wait::Spin];
    let passes = wait.iter().any(|w| w.id(0) >> 28 == to >> 28);
    if c.w.division(to).is_none() && !passes {
        let nth = t.events.len();
        match tree.0.events.get(nth) {
            None if nth >= i.calls => {}
            None if !back(tree) => stop(Stop::Over),
            None => stop(Stop::Wrong(format!("a call to {to:#x}, after the last"))),
            Some(e) => {
                // What the tree doesn't pass the print has to have something
                // for, and says it is nothing.
                if args.len() > e.args.len() && args[e.args.len()..].iter().all(|&x| unset(x)) {
                    args = &args[..e.args.len()];
                }
                let differ = match () {
                    _ if e.to != to => Some(format!("goes to {to:#x}, not {:#x}", e.to)),
                    _ if e.args != args => Some(format!("has {args:x?}, not {:x?}", e.args)),
                    _ if e.status != t.status => Some(format!(
                        "finds the CPU with {:x?}, not {:x?}",
                        t.status, e.status
                    )),
                    _ => memory(c, t.from, mem, &e.mem, n.locals).or_else(|| n.unused()),
                };
                if let Some(d) = differ {
                    stop(Stop::Wrong(format!("call {nth} ({to:#x}) {d}")));
                }
            }
        }
    }
    let had = mem.undo.len();
    let calls = t.events.len();
    let r = c.answer(t, mem, i, to, args.to_vec());
    if t.events.len() > calls {
        (n.used, n.from) = (0, t.from);
    }
    // SAFETY: as in `Now::get`.
    let ram = unsafe { &mut *n.ram };
    for &(a, _) in &mem.undo[had..] {
        if let Some(o) = at(a) {
            ram[o] = mem.get(a);
        }
    }
    match r {
        Ok(r) => r,
        Err(b) => stop(Stop::Bad(b)),
    }
}

/// Whether an argument is `uninit()`, of any type.
fn unset(x: u32) -> bool {
    let all = [JUNK as u8 as u32, JUNK as i8 as u32, JUNK as u16 as u32];
    x == JUNK || x == JUNK as i16 as u32 || x == 1 || all.contains(&x)
}

/// Whether the tree's run came to an end of the function.
fn back(tree: &Ran) -> bool {
    tree.1.as_ref().is_some_and(|e| e.back)
}

/// Where memory isn't as the tree left it since there were `from` writes.
/// `locals`: and on the stack.
fn memory(
    c: &Checker,
    from: usize,
    mem: &Mem,
    tree: &BTreeMap<u32, u8>,
    locals: bool,
) -> Option<String> {
    let of = tree.iter().map(|(&a, &x)| (a, x));
    let of = of.filter(|x| locals || !c.stack(x.0));
    let mut wrong = of.filter(|&(a, x)| mem.get(a) != x);
    if let Some((a, x)) = wrong.next() {
        return Some(format!("finds {:#x} at {a:#x}, not {x:#x}", mem.get(a)));
    }
    let mut wrote = mem.undo[from..].iter().map(|u| u.0);
    let ours = |a: u32| !c.stack(a) && !device(a, W::B);
    let a = wrote.find(|a| ours(*a) && !tree.contains_key(a))?;
    Some(format!("finds {a:#x} written"))
}

// ---- in the program: the runs ----

/// A printed function, on words; an error is the program told to end.
pub type F<H> = fn(&[u32], &mut <H as Host>::Console) -> Result<Vec<u32>, <H as Host>::Exit>;

/// The program's console, which is none of ours.
pub trait Host {
    type Console;
    type Exit;
    /// One with its work RAM there, and its stack.
    fn new(ram: *mut [u8; RAM], sp: u32) -> Self::Console;
    fn sp(g: &mut Self::Console) -> &mut u32;
}

/// What the program ends with at a function that crashed.
const CRASHED: i32 = 77;
/// How long one function may take before it is taken to have crashed.
const LONG: u64 = 120;

/// Where the stack of a run is tried: where games have theirs, then
/// anywhere.
fn places() -> impl Iterator<Item = u32> {
    let iwram = (0..0x1f).map(|k| 0x0300_7f00 - 0x400 * k);
    iwram.chain((0..0xff).map(|k| 0x0203_ff00 - 0x400 * k))
}

/// The print's run on `i`, compared with the tree's, which is on the same
/// stack.
fn beside<H: Host>(
    c: &Checker,
    mem: &mut Mem,
    i: &Input,
    (p, tree): (&Prog, &Ran),
    f: F<H>,
    ram: &mut Box<[u8; RAM]>,
) -> Result<(), Not> {
    let mut t = c.enter(mem, i);
    ram[..EWRAM].copy_from_slice(&mem.ram[1]);
    ram[EWRAM..].copy_from_slice(&mem.ram[2]);
    let at: *mut [u8; RAM] = &raw mut **ram;
    let mut g = H::new(at, c.sp());
    let mut n = Now {
        c: (&raw const *c).cast(),
        i,
        t: &raw mut t,
        mem: &raw mut *mem,
        ram: at,
        tree,
        locals: !p.lent.is_empty(),
        ticks: 0,
        used: 0,
        from: t.from,
        strange: None,
        sp: None,
        lent: vec![],
    };
    *H::sp(&mut g) = n.stack();
    NOW.set(&raw mut n);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&i.params, &mut g)));
    let wrong = match r {
        Ok(Ok(_)) if matches!(tree.1, Some(End { back: false, .. })) => further(i),
        Ok(Ok(ret)) => {
            now().out();
            stands(*H::sp(&mut g));
            now().stacks(None);
            ended(c, mem, &t, tree, ret)
                .or_else(|| now().unused())
                .or_else(|| (*H::sp(&mut g) != c.sp()).then(|| "leaves its stack".into()))
                .map_or(Ok(()), |w| Err(Not::Wrong(w)))
        }
        Ok(Err(_)) => Err(Not::Wrong("ends the program".into())),
        Err(p) => stopped(c, i, mem, p, tree),
    };
    NOW.set(null_mut());
    wrong
}

fn ended(c: &Checker, mem: &Mem, t: &Trace, tree: &Ran, ret: Vec<u32>) -> Option<String> {
    let end = match &tree.1 {
        None => return Some("comes back where the tree was stopped".into()),
        Some(e) => e,
    };
    let (n, of) = (t.events.len(), tree.0.events.len());
    if n != of {
        return Some(format!("makes {n} calls, not {of}"));
    }
    if let Some(d) = memory(c, t.from, mem, &end.mem, false) {
        return Some(format!("its end {d}"));
    }
    if t.status != end.status {
        let (ours, trees) = (&t.status, &end.status);
        return Some(format!("leaves the CPU with {ours:x?}, not {trees:x?}"));
    }
    if ret != end.ret {
        return Some(format!("returns {ret:x?}, not {:x?}", end.ret));
    }
    let (ours, trees) = (waits(t), waits(&tree.0));
    (ours != trees).then(|| format!("waits at {ours:x?}, not {trees:x?}"))
}

/// The print went on from where the tree's run was in a loop: wrong if that
/// has no end, else it is only faster.
fn further(i: &Input) -> Result<(), Not> {
    if let Some(w) = now().less() {
        return Err(Not::Wrong(w));
    }
    match i.stays {
        true => Err(Not::Wrong("goes on, and the tree stays in a loop".into())),
        false => Err(Not::Nowhere("the tree's run takes too long".into())),
    }
}

fn stopped(
    c: &Checker,
    i: &Input,
    mem: &mut Mem,
    p: Box<dyn std::any::Any + Send>,
    tree: &Ran,
) -> Result<(), Not> {
    let wrong = |w: String| Err(Not::Wrong(w));
    let done = || now().less().map_or(Ok(()), wrong);
    let cut = || done().and(Err(Not::Part));
    let s = match p.downcast::<Stop>() {
        Ok(s) => *s,
        Err(p) => {
            let m = p.downcast_ref::<String>().map(String::as_str);
            let m = m.or(p.downcast_ref::<&str>().copied()).unwrap_or("");
            // After a call that doesn't come back.
            let ends = m.contains("unreachable") && tree.1.is_none();
            return match () {
                _ if ends => cut(),
                _ => wrong(format!("panics: {m}")),
            };
        }
    };
    match s {
        // What comes after the last call it may make is nobody's to tell.
        Stop::Bad(Bad::Stopped) if tree.1.is_none() => cut(),
        Stop::Over | Stop::Bad(Bad::Stopped) if tree.1.is_some() && !back(tree) => further(i),
        Stop::Over => wrong("goes on where the tree was stopped".into()),
        Stop::Bad(Bad::Steps) if !back(tree) => {
            let Some(end) = tree.1.as_ref() else {
                return wrong("stays in a loop where the tree goes on".into());
            };
            now().out();
            if !i.stays {
                return cut();
            }
            let strange = || now().strange.take();
            let differs = memory(c, now().from, mem, &end.mem, false).or_else(strange);
            differs.map_or_else(done, |d| wrong(format!("its last loop {d}")))
        }
        Stop::Bad(b) => wrong(format!("{b:?} where the tree goes on")),
        Stop::Astray => wrong("an index past its table, where the tree has none".into()),
        Stop::Wrong(w) => wrong(w),
        Stop::Nowhere(w) => Err(Not::Nowhere(w)),
    }
}

/// `i` with the stack at `sp`: every address on it that the run starts with.
fn moved(i: &Input, sp: u32) -> Input {
    let to = |a: u32| match stack(a) {
        true => a.wrapping_sub(SP).wrapping_add(sp),
        false => a,
    };
    let gave = |g: &Gave| Gave {
        gives: g.gives.iter().map(|&x| to(x)).collect(),
        puts: g.puts.iter().map(|&(a, x)| (to(a), x)).collect(),
        ..g.clone()
    };
    Input {
        params: i.params.iter().map(|&p| to(p)).collect(),
        pokes: (i.pokes.iter())
            .map(|&(a, w, x)| (to(a), w, to(x)))
            .collect(),
        gave: i.gave.iter().map(gave).collect(),
        ..i.clone()
    }
}

/// A place for the stack of `p` that a run which touched `all` had nothing
/// at, and how far down it may go.
fn place(c: &Checker, p: &Prog, all: &[u32]) -> Option<(u32, u32)> {
    let down = c.arm.deep.max(p.frame).next_multiple_of(4) + 0x40;
    let used: BTreeSet<u32> = all.iter().map(|&a| real(a)).collect();
    let free = |sp: &u32| {
        let end = sp + UP.min(0x100);
        real(sp - down) == sp - down && used.range(sp - down..end).next().is_none()
    };
    Some((places().find(free)?, down))
}

/// `i` with every number small that it starts with and its run, which loaded
/// `loads`, had: what isn't an address may be an index.
fn small(m: &mut Mem, i: &Input, loads: &[(u32, W)]) -> Input {
    let less = |x: u32| {
        if (2..10).contains(&(x >> 24)) {
            x
        } else {
            x & 3
        }
    };
    for &(a, w, x) in &i.pokes {
        m.store(w, a, x);
    }
    let mut pokes = i.pokes.clone();
    // A word may hold an address whatever size a part of it was read with.
    let at: BTreeSet<u32> = loads.iter().map(|l| real(l.0) & !3).collect();
    for a in at.into_iter().filter(|a| matches!(a >> 24, 2 | 3)) {
        let x = m.load(W::W, a);
        let parts = (0..4).map(|k| (x >> (8 * k) & 3) << (8 * k));
        let parts = if loads.contains(&(a, W::W)) {
            x & 3
        } else if loads.contains(&(a, W::H)) || loads.contains(&(a + 2, W::H)) {
            x & 0x0003_0003
        } else {
            parts.sum()
        };
        let x = if less(x) == x { x } else { parts };
        pokes.push((a, W::W, x));
    }
    m.reset();
    Input {
        params: i.params.iter().map(|&p| less(p)).collect(),
        pokes,
        stays: false,
        gave: (i.gave.iter())
            .map(|g| Gave {
                gives: g.gives.iter().map(|&x| less(x)).collect(),
                ..g.clone()
            })
            .collect(),
        ..i.clone()
    }
}

/// The tree and the print on `i`, with a stack in work RAM: whether they do
/// the same.
fn twice<H: Host>(
    c: &Checker,
    m: &mut Mem,
    i: &Input,
    p: &Prog,
    f: F<H>,
    ram: &mut Box<[u8; RAM]>,
) -> Result<(), Not> {
    let none = |w: &str| Not::Nowhere(w.into());
    m.astray = false;
    m.loads = Some(vec![]);
    let first = c.tree(m, i);
    let loads = m.loads.take().unwrap_or_default();
    let touched = loads.iter().map(|l| l.0).chain(m.undo.iter().map(|u| u.0));
    let at = place(c, p, &touched.collect::<Vec<u32>>());
    m.reset();
    first.map_err(|e| none(&no_run(&e)))?;
    let (sp, down) = at.ok_or_else(|| none("its stack has no place"))?;
    let i = moved(i, sp);
    c.put(sp, down);
    m.astray = false;
    let (had, most) = (m.work, m.most);
    let tree = c.tree(m, &i);
    m.reset();
    let tree = tree.map_err(|e| none(&no_run(&e)))?;
    if m.astray {
        return Err(none(PAST));
    }
    if m.spent() {
        return Err(none(TIRED));
    }
    // As it does the same, it takes about as much; one that goes on and on
    // is told. Not where the tree was stopped in a loop: that was after so many
    // steps, and the print is after as many rounds.
    let took = m.work - had;
    m.most = m.work.saturating_add(2 * took + 1000);
    let r = beside::<H>(c, m, &i, (p, &tree), f, ram);
    let spent = m.spent() && (tree.1.is_none() || back(&tree));
    m.most = most;
    match (spent, r) {
        (true, r) => Err(Not::Wrong(match r {
            Err(Not::Wrong(w)) => w,
            _ => "takes more than twice the work of the tree".into(),
        })),
        (false, r) => r,
    }
}

/// Why the tree's run isn't there to hold the print's to.
fn no_run(e: &Bad) -> String {
    match e {
        Bad::Misaligned(a) => format!("the tree refers to {a:#x}, off its alignment"),
        Bad::Past(a) => format!("the tree goes outside a local, to {a:#x}"),
        Bad::Other(e) => format!("the tree's run ends: {e}"),
        e => format!("the tree has no run: {e:?}"),
    }
}

/// Why a run that goes astray is left out.
const PAST: &str = "it goes past the end of something";

/// And why one is that had no more work left that it may take.
const TIRED: &str = "the work it may take ran out";

/// What came of a function.
#[derive(Debug)]
enum Said {
    /// In so many runs, so many of them only till the tree was stopped, and
    /// why how many were left out.
    Same(usize, usize, BTreeMap<String, usize>),
    Differs(String),
    Unseen(String),
}

fn one<H: Host>(
    (g, w): (&Game, &Whole),
    k: u32,
    f: F<H>,
    runs: usize,
    mem: &mut Mem,
    ram: &mut Box<[u8; RAM]>,
) -> Said {
    let Ok(l) = crate::lift::lift(g, k) else {
        return Said::Unseen("not converted".into());
    };
    let (mut same, mut parts, mut wrong, mut astray) = (0, 0, None, 0);
    let mut out: BTreeMap<String, usize> = BTreeMap::new();
    let mut side = |c: &Checker, m: &mut Mem, i: &Input| {
        m.loads = Some(vec![]);
        let r = c.tree(m, i);
        let loads = m.loads.take().unwrap_or_default();
        let r = r?;
        m.reset();
        // The same again, with the stack where the print has it, and with
        // small numbers should it go past the end of something.
        let mut i = i.clone();
        for again in [false, true] {
            if again {
                i = small(m, &i, &loads);
            }
            let went = astray;
            match twice::<H>(c, m, &i, &l.tree, f, ram) {
                Ok(()) => same += 1,
                Err(Not::Part) => (same, parts) = (same + 1, parts + 1),
                Err(Not::Wrong(w)) => wrong = Some(w),
                Err(Not::Nowhere(w)) => {
                    astray += m.astray as usize;
                    *out.entry(kind(&w)).or_default() += 1;
                }
            }
            m.reset();
            c.put(SP, SP - crate::mem::STACK.0);
            if astray == went {
                break;
            }
        }
        if same >= runs || wrong.is_some() || astray >= 16 * runs {
            // Enough.
            m.most = m.work;
        }
        Ok(r)
    };
    let v = view(g, l.values, Some(&l.tree));
    let w = World::new(w, &g.devices.words);
    check::check((&w, &v), mem, runs.div_ceil(2), 1, &mut side);
    mem.reset();
    match (wrong, same) {
        (Some(w), _) => Said::Differs(w),
        (_, 0) if !out.is_empty() => {
            Said::Unseen(format!("every run left out: {}", check::reasons(&out)))
        }
        (_, 0) => Said::Unseen("no run to compare".into()),
        (_, n) => Said::Same(n, parts, out),
    }
}

/// A reason without the address in it, which is another in every run.
fn kind(w: &str) -> String {
    let words = w.split(' ').map(|w| match w.starts_with("0x") {
        true => "an address",
        false => w,
    });
    words.collect::<Vec<&str>>().join(" ")
}

/// The program: `ROM NAMES FACTS|- TO RUNS`. Adds to `TO` the lines of those
/// of `all` it doesn't have.
pub fn main<H: Host>(all: &[&[(u32, F<H>)]]) -> Result<(), String> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [rom, names, facts, to, runs] = &a[..] else {
        return Err("run ROM NAMES FACTS|- TO RUNS".into());
    };
    let runs: usize = runs.parse().map_err(|_| "how many runs?")?;
    let err = |e: std::io::Error| format!("{to}: {e}");
    let had = std::fs::read_to_string(to).map_err(err)?;
    let had: BTreeSet<&str> = had.lines().filter_map(|l| l.split(' ').next()).collect();
    let file = std::fs::File::options()
        .append(true)
        .open(to)
        .map_err(err)?;
    let facts = Some(PathBuf::from(facts)).filter(|f| f != Path::new("-"));
    let mut g = Game::load(Path::new(rom), Path::new(names), facts.as_deref())?;
    g.settle();
    // As the crate was made.
    let fs: Vec<(u32, F<H>)> = all.iter().flat_map(|t| t.iter().copied()).collect();
    let has: BTreeSet<u32> = fs.iter().map(|f| f.0).collect();
    let others: Vec<u32> = g.quiet.difference(&has).copied().collect();
    crate::reach::hand(&mut g, &others);
    std::panic::set_hook(Box::new(|_| {}));
    crash::watch(&file);
    let (w, base) = (whole_of(&g), Mem::new(g.rom));
    let todo = fs.par_iter().filter(|f| !had.contains(&*name(f.0)));
    let failed = todo.map_init(
        || (base.clone(), Box::new([0; RAM])),
        |(mem, ram), &(k, f)| {
            AT.set(k);
            let _late = crash::Late::new(k);
            let said = match one::<H>((&g, &w), k, f, runs, mem, ram) {
                Said::Same(n, parts, out) => {
                    let mut said = format!("same {n}");
                    if parts > 0 {
                        said += &format!(", {parts} of them till the tree was stopped");
                    }
                    let m: usize = out.values().sum();
                    if m > 0 {
                        said += &format!(", {m} left out: {}", check::reasons(&out));
                    }
                    said
                }
                Said::Differs(w) => format!("differs: {}", w.replace('\n', " ")),
                Said::Unseen(w) => format!("unseen: {w}"),
            };
            // In one piece, for those that write beside it.
            (&file).write_all(format!("{} {said}\n", name(k)).as_bytes())
        },
    );
    failed.reduce(|| Ok(()), |a, b| a.and(b)).map_err(err)
}

fn name(k: u32) -> String {
    format!("{:#010x}", k & !1)
}

/// What a print that is wrong can do to the program that runs it.
mod crash {
    use super::{AT, CRASHED, LONG, name};
    use std::ffi::c_void;
    use std::fs::File;
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::time::{Duration, Instant};

    unsafe extern "C" {
        fn signal(n: i32, to: extern "C" fn(i32)) -> usize;
        fn write(fd: i32, from: *const c_void, n: usize) -> isize;
        fn _exit(code: i32) -> !;
    }
    static TO: AtomicI32 = AtomicI32::new(-1);
    static RUNS: Mutex<Vec<(u32, Instant)>> = Mutex::new(vec![]);

    /// A function that is running, till this is dropped.
    pub struct Late(u32);
    impl Late {
        pub fn new(k: u32) -> Late {
            RUNS.lock().unwrap().push((k, Instant::now()));
            Late(k)
        }
    }
    impl Drop for Late {
        fn drop(&mut self) {
            RUNS.lock().unwrap().retain(|r| r.0 != self.0);
        }
    }

    /// A line for the function that did it, and the end.
    extern "C" fn crashed(_: i32) {
        let mut line = *b"0x00000000 differs: crashes\n";
        let k = AT.get() & !1;
        for (i, x) in line[2..10].iter_mut().enumerate() {
            *x = b"0123456789abcdef"[(k >> (28 - 4 * i) & 15) as usize];
        }
        // SAFETY: both may be called anywhere.
        unsafe {
            write(TO.load(Ordering::Relaxed), line.as_ptr().cast(), line.len());
            _exit(CRASHED)
        }
    }

    pub fn watch(to: &File) {
        TO.store(to.as_raw_fd(), Ordering::Relaxed);
        // SIGILL, SIGABRT, SIGBUS, SIGFPE, SIGSEGV.
        for n in [4, 6, 7, 8, 11] {
            // SAFETY: `crashed` keeps to what a handler may do.
            unsafe { signal(n, crashed) };
        }
        let mut to = to.try_clone().expect("the file is open");
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(5));
                let runs = RUNS.lock().unwrap();
                let late = |r: &&(u32, Instant)| r.1.elapsed().as_secs() > LONG;
                if let Some(r) = runs.iter().find(late) {
                    let _ =
                        to.write_all(format!("{} unseen: takes too long\n", name(r.0)).as_bytes());
                    // SAFETY: nothing is left to do.
                    unsafe { _exit(CRASHED) }
                }
            }
        });
    }
}
