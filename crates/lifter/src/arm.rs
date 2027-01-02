//! The reference: a function's ARM code, run by the interpreter, each call
//! it makes answered by the [`Checker`].

use crate::check::{
    BIOS, Bad, Checker, End, Event, LOW, OUTSIDE, Ran, Reg, SP, SPENT, STEPS, Seen, bios,
};
use crate::inputs::{Input, Junk, Rng, Role};
use crate::mem::{Mem, STACK, stack};
use crate::value::{self, At, W, Wait};
use crate::word::{bios_divided, bios_divides};
use armv4t::decode::Instr;
use armv4t::interp::{Bank, Cpu, mode};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

const SENTINEL: u32 = 0x00ff_ff00;
/// Words above sp a call's arguments are looked for in.
const ABOVE: usize = 16;

/// What is known of a function's own code.
#[derive(Clone, Debug, Hash)]
pub struct Code {
    /// Its blocks: start and end.
    pub own: BTreeMap<u32, u32>,
    /// How far its frame goes down.
    pub deep: u32,
    /// Stack words it loads itself, and those it uses at all, by their
    /// address, and the instructions that do.
    pub loads: BTreeSet<u32>,
    pub words: BTreeSet<u32>,
    pub direct: BTreeSet<u32>,
    /// The stretches between its branches, start and end: not the padding
    /// after a call that doesn't come back.
    pub parts: BTreeMap<u32, u32>,
    /// Of each branch with more than one way out, where they go: to code, or
    /// [`OUT`]. Of a load or store on a condition, [`DONE`] and [`PASSED`].
    pub ways: BTreeMap<u32, BTreeSet<u32>>,
    /// The branches back at which time passes.
    pub waits: BTreeMap<u32, Wait>,
    pub turns: BTreeMap<u32, Turn>,
    /// The CPU's mode it is run in, if it has to do with that, and whether
    /// it has a stack of its own there ([`crate::mode`]).
    pub mode: Option<(u32, bool)>,
    /// Code of its own that runs in work RAM: where, and its bytes.
    pub copied: Option<(u32, &'static [u8])>,
}

/// The mode a program is started in. What code that never returns came in no
/// return says: it is this, as is that of a function which only holds
/// interrupts back for a while.
pub const START: u32 = mode::SYS;

/// What only code that changes the CPU's mode sees of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// Its low byte, and those of who was interrupted in each mode.
    cpsr: u32,
    spsr: [u32; 6],
    /// The stack pointer of each, where that is no matter of its frame: 0.
    sp: [u32; 6],
    /// Whose is its caller's.
    frame: Option<Bank>,
}

impl Status {
    fn bank(&self) -> usize {
        Bank::of_mode(self.cpsr) as usize
    }

    /// The stack pointer, if that is no matter of the function's frame.
    pub fn sp(&mut self) -> Option<&mut u32> {
        let now = Bank::of_mode(self.cpsr);
        (self.frame != Some(now)).then(|| &mut self.sp[now as usize])
    }

    /// The same of a CPU.
    fn of(&self, cpu: &Cpu) -> Status {
        let now = cpu.bank();
        let sp = |(n, bank): (usize, &[u32; 7])| match n {
            _ if self.frame.is_some_and(|b| b as usize == n) => 0,
            _ if now as usize == n => cpu.r[13],
            _ => bank[5],
        };
        let all: Vec<u32> = cpu.banks.iter().enumerate().map(sp).collect();
        Status {
            cpsr: cpu.cpsr & 0xdf,
            spsr: cpu.spsr.map(|x| x & 0xff),
            sp: all.try_into().unwrap(),
            frame: self.frame,
        }
    }

    /// The CPU it is of, with `junk` in every r14 and status that has room.
    fn cpu(&self, mut junk: impl FnMut() -> u32) -> Cpu {
        let mut cpu = Cpu {
            cpsr: self.cpsr,
            ..Cpu::default()
        };
        for n in 0..6 {
            cpu.banks[n] = [0, 0, 0, 0, 0, self.sp[n], junk()];
            cpu.spsr[n] = self.spsr[n] | junk() & 0xf000_0000;
        }
        cpu.r[13] = self.sp[self.bank()];
        cpu
    }

    /// What `what` gives, and does.
    pub fn ask(&mut self, what: value::Cpu, x: u32) -> u32 {
        use value::Cpu::*;
        let n = self.bank();
        match what {
            Cpsr => return self.cpsr,
            Spsr => return self.spsr[n],
            Sp => return self.sp[n],
            SetCpsr => {
                self.cpsr = x & 0xff;
                // Others may come now, and leave who they interrupted there.
                if x & 0x80 == 0 {
                    self.spsr[Bank::Irq as usize] = self.cpsr;
                }
            }
            SetSpsr => self.spsr[n] = x & 0xff,
            SetSp => self.sp[n] = x,
        }
        0
    }
}

impl Code {
    /// What a run starts with. The stacks are in work RAM, as a game's, above
    /// and below where its code may look for their end.
    pub fn status(&self, seed: u64) -> Option<Status> {
        let (cpsr, own) = self.mode?;
        let mut r = Rng(seed ^ 0x3a);
        let mut word = || r.word();
        let frame = (!own).then_some(Bank::of_mode(cpsr));
        let mut sp = [0; 6];
        let ends = [0x0300_1000, 0x0300_7700, 0x0203_c000][word() as usize % 3];
        for n in (0..6).filter(|n| frame.is_none_or(|b| b as usize != *n)) {
            sp[n] = ends + 0x80 * n as u32 + (word() & 0x3c);
        }
        // An interrupt comes with others held back.
        let held = if cpsr == mode::IRQ {
            0x80
        } else {
            word() & 0xc0
        };
        Some(Status {
            cpsr: cpsr | held,
            spsr: std::array::from_fn(|_| word() & 0xff),
            sp,
            frame,
        })
    }
}

/// Where a way goes that leads to none of the function's blocks: back, or to
/// another function.
pub const OUT: u32 = 0;

/// The ways of a load or store on a condition, which goes on to the next
/// instruction by both: it was done, or not.
pub const DONE: u32 = 1;
pub const PASSED: u32 = 2;

/// What a load makes of its address where that isn't a multiple of its
/// width.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Turn {
    /// The word or half turned.
    Turned,
    /// `ldrsh`: the byte there.
    Byte,
    /// `ldm`: nothing, it loads from the multiple below.
    Below,
}

impl Turn {
    pub fn load(self, mem: &mut Mem, w: W, a: u32) -> u32 {
        match self {
            Turn::Turned => mem.register(w, a, false),
            Turn::Byte => mem.register(w, a, true),
            Turn::Below => mem.load(w, a),
        }
    }
}

impl Code {
    /// How the load at `at` takes an address off its alignment.
    pub fn turn(&self, at: Option<&u32>) -> Turn {
        let t = at.and_then(|at| self.turns.get(at));
        t.copied().unwrap_or(Turn::Turned)
    }

    /// Whether `a` is in the frame, or its caller's.
    pub fn near(&self, a: u32) -> bool {
        (SP - self.deep..SP + 0x1000).contains(&a)
    }

    /// Whether the instruction at `pc` runs past an object of the frame to
    /// access `a`: over a variable or a saved register, or the caller's.
    /// C code doesn't; made-up sizes and indexes make it.
    fn past(&self, pc: u32, a: u32) -> bool {
        self.near(a) && !self.direct.contains(&pc) && (a >= SP || self.words.contains(&(a & !3)))
    }

    /// Whether a block starts here: where a call that comes back comes back
    /// to.
    fn starts(&self, pc: u32) -> bool {
        self.own.contains_key(&pc)
    }

    /// Whether `pc` is in it; `last`: the block that was so the last time.
    fn has(&self, pc: u32, last: &mut Range<u32>) -> bool {
        if !last.contains(&pc) {
            let b = self.own.range(..=pc).next_back();
            *last = b.map_or(0..0, |(b, e)| *b..*e);
        }
        last.contains(&pc)
    }
}

/// The words already given, and the one that is missing.
type Want<'a> = Option<(&'a BTreeSet<u32>, &'a mut Option<(u32, W, Role)>)>;

/// Where a function finds what it is given, where C has it for those that
/// aren't here, and leaves what it gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handed {
    pub takes: Vec<At>,
    pub gives: Vec<At>,
}

/// As C has it: one result.
impl Default for Handed {
    fn default() -> Handed {
        Handed {
            takes: vec![],
            gives: vec![At::Reg(0)],
        }
    }
}

impl Handed {
    pub fn at(&self, n: usize) -> At {
        self.takes.get(n).copied().unwrap_or(At::arg(n))
    }
}

/// What is in a register or a flag, and the other way around.
fn get(cpu: &Cpu, mem: &mut Mem, at: At) -> u32 {
    match at {
        At::Reg(r) => cpu.r[r as usize],
        At::Flag(f) => cpu.cpsr >> (31 - f) & 1,
        At::Stack(n) => mem.load(W::W, cpu.r[13].wrapping_add(4 * n)),
    }
}
fn set(cpu: &mut Cpu, at: At, x: u32) {
    match at {
        At::Reg(r) => cpu.r[r as usize] = x,
        At::Flag(f) => cpu.cpsr = cpu.cpsr & !(1 << (31 - f)) | (x & 1) << (31 - f),
        At::Stack(_) => {}
    }
}

fn set_flags(cpu: &mut Cpu, x: u32) {
    cpu.cpsr = cpu.cpsr & 0x0fff_ffff | x & 0xf000_0000;
}

/// The words the code has put on the stack that nothing has taken yet.
struct Frame {
    saved: [u32; 15],
    put: BTreeSet<u32>,
    /// Where it keeps the registers it has to give back.
    kept: BTreeSet<u32>,
    /// The lowest stack address that somebody else has.
    out: u32,
}

impl Frame {
    /// The instruction just run wrote these.
    fn wrote(&mut self, c: &Checker, mem: &Mem, from: usize) {
        let mut at: Vec<u32> = mem.undo[from..].iter().map(|u| u.0).collect();
        at.retain(|a| a % 4 == 0 || stack(*a));
        let word = |a: u32| (0..4).fold(0, |s, i| s | (mem.get((a & !3) + i) as u32) << (8 * i));
        // A `push` of registers it has to give back.
        let keeps = at.iter().any(|&a| self.saved[4..].contains(&word(a)));
        for a in at {
            let word = word(a);
            if !stack(a) || c.in_obj(a) {
                // Where others look: an address put here is out.
                if stack(word) && a % 4 == 0 {
                    self.out = self.out.min(word);
                }
            } else if !(SP - c.arm.deep..SP).contains(&a) {
                // A wild pointer's doing, and no frame of ours.
            } else if keeps
                && (0..4)
                    .any(|r| self.saved[r] == word && c.f.sig.takes(At::Reg(r as u8)).is_none())
            {
                // A register that has nothing, put by there to make room.
                self.put.remove(&(a & !3));
            } else if c.arm.loads.contains(&(a & !3)) || self.saved[4..].contains(&word) {
                self.put.remove(&(a & !3));
                if self.saved[4..].contains(&word) {
                    self.kept.insert(a & !3);
                }
            } else {
                self.put.insert(a & !3);
            }
        }
    }

    /// A call: what it takes, and what it can read that we don't have.
    fn call(&mut self, c: &Checker, t: &mut crate::check::Event, sp: u32) {
        let callee = c.callee(t.to);
        t.arm.by_pointer = callee.is_none();
        match callee {
            None => {
                while self.put.remove(&(sp + 4 * t.arm.passed as u32)) {
                    t.arm.passed += 1;
                }
            }
            Some(s) => {
                for at in &s.to.takes {
                    if let At::Stack(n) = at {
                        self.put.remove(&(sp + 4 * n));
                    }
                }
            }
        }
        let params = callee.map_or(4, |s| s.bits.len());
        for (k, &a) in t.args.iter().enumerate().take(params) {
            let read = callee.is_none_or(|s| s.bits[k] != 0);
            if read && (sp..SP).contains(&a) {
                self.out = self.out.min(a);
            }
        }
        let lost = self.put.split_off(&self.out);
        t.arm.lost = lost
            .into_iter()
            .map(|a| a.wrapping_sub(SP) as i32)
            .collect();
    }
}

/// The instruction at pc, and the number of the BIOS call it is, if it is one.
fn fetch(cpu: &Cpu, mem: &mut Mem) -> (Instr, Option<u8>) {
    let (i, raw) = mem.fetch(cpu.pc, cpu.thumb());
    let swi = if cpu.thumb() {
        (raw >> 8 == 0xdf).then_some(raw as u8)
    } else {
        (raw >> 24 == 0xef).then_some((raw >> 16) as u8)
    };
    (i, swi)
}

fn size(cpu: &Cpu) -> u32 {
    if cpu.thumb() { 2 } else { 4 }
}

/// rN, if the code at `k` is a lone `bx rN`: a compiler's way to call through
/// a register.
fn stub(rom: &[u8], k: u32) -> Option<usize> {
    use armv4t::decode::{Cond, Reg, decode_arm, decode_thumb};
    let a = k & !1;
    let o = a.checked_sub(0x0800_0000)? as usize;
    let i = if k & 1 != 0 {
        let b = rom.get(o..o + 2)?;
        decode_thumb(u16::from_le_bytes(b.try_into().unwrap()), a)
    } else {
        let b = rom.get(o..o + 4)?;
        decode_arm(u32::from_le_bytes(b.try_into().unwrap()), a)
    };
    match i {
        Instr::Bx { rm, cond: Cond::Al } if rm != Reg::Lr && rm != Reg::Pc => Some(rm as usize),
        _ => None,
    }
}

impl Checker<'_> {
    /// The ARM code itself, on `i`. Where it loads a word for an address
    /// and finds none, one is put in `i` and it starts again. Leaves the
    /// memory as it was.
    pub fn reference(&mut self, mem: &mut Mem, i: &mut Input) -> Result<Ran, Bad> {
        let mut given = i.held.clone();
        let mut a = loop {
            let mut want = None;
            mem.loads = Some(vec![]);
            let r = self.arm(mem, i, Some((&given, &mut want)));
            let loads = mem.loads.take().unwrap();
            mem.reset();
            for (a, w) in loads {
                let hot = &mut self.make.seen.hot;
                if (0x0200_0000..0x0800_0000).contains(&a) && hot.len() < 200 {
                    hot.insert((a, w));
                }
            }
            let Some((a, w, role)) = want else { break r? };
            given.insert(a);
            self.make.learn(i, a, w, role);
        };
        i.gave = std::mem::take(&mut a.0.gave);
        // Again with other junk: what differs is nothing's. Two words can do
        // the same by chance (`x & 3`), so where a variable of ours has junk
        // that one is tried too.
        let ours = self.v.unset.iter().any(|u| *u);
        let others = [Some(Junk::Turned), ours.then_some(Junk::Ours)];
        for other in others.into_iter().flatten() {
            let other = Input {
                junk_is: other,
                ..i.clone()
            };
            let b = self.arm(mem, &other, None);
            mem.reset();
            let b = b.map_err(|_| Bad::Other("goes by what nothing set"))?;
            self.nothings(&mut a, &b, i.real)?;
        }
        Ok(a)
    }

    /// Notes in `a` what `b`, a run that differs in its junk only, did
    /// otherwise. From where they part `a` is cut off.
    pub fn nothings(&self, a: &mut Ran, b: &Ran, real: bool) -> Result<(), Bad> {
        let (n, m) = (a.0.events.len(), b.0.events.len());
        a.0.left = a.0.left.filter(|x| b.0.left == Some(*x));
        for (k, (x, y)) in a.0.events.iter_mut().zip(&b.0.events).enumerate() {
            let args = x.args.iter().zip(&y.args).enumerate();
            let args = args.filter(|(_, (p, q))| p != q).map(|a| a.0);
            x.arm.junk_args.extend(args);
            x.arm.junk_mem.extend(junk(&x.mem, &y.mem));
            if x.to != y.to || !unset(&mut x.regs, &y.regs) {
                a.0.events.truncate(k);
                a.1 = None;
                a.0.parted = true;
                return Ok(());
            }
            let used = |k: &usize| {
                let c = self.callee(x.to);
                c.is_some_and(|c| c.bits.get(*k).is_some_and(|b| *b != 0))
            };
            if real && x.arm.junk_args.iter().any(used) {
                return Err(Bad::Other("a real callee gets what nothing set"));
            }
        }
        if n != m {
            a.0.events.truncate(n.min(m));
            a.1 = None;
            a.0.parted = true;
        }
        if let (Some(x), Some(y)) = (&mut a.1, &b.1)
            && !unset(&mut x.regs, &y.regs)
        {
            a.1 = None;
            a.0.parted = true;
        }
        if let (Some(x), Some(y)) = (&a.1, &b.1) {
            let other = x.ret.iter().zip(&y.ret).enumerate();
            let other = other.filter(|(_, (p, q))| p != q).map(|r| r.0);
            a.0.loose.ret.extend(other);
            a.0.loose.mem.extend(junk(&x.mem, &y.mem));
        }
        Ok(())
    }

    /// Whether the code does as much as `a` did with other words in place
    /// of the arguments, and the bits of them, that we say it doesn't look
    /// at. `Some`: what it does instead.
    pub fn unsaid(&self, mem: &mut Mem, i: &Input, a: &Ran) -> Option<String> {
        let i = Input {
            unsaid: i.seed | 1,
            ..i.clone()
        };
        let b = self.arm(mem, &i, None);
        mem.reset();
        let d = match b {
            Ok(b) => self.differ(a, &b, true)?,
            Err(e) => format!("{e:?}"),
        };
        Some(format!(
            "it looks at more of its arguments than we say: with others, {d}"
        ))
    }

    /// One run. `want`: where to say which word it needs to be an address
    /// and isn't, but for those given.
    pub(crate) fn arm(&self, mem: &mut Mem, i: &Input, want: Want) -> Result<Ran, Bad> {
        let mut t = self.enter(mem, i);
        match self.steps(mem, i, want, &mut t) {
            Ok(e) => Ok((t, Some(e))),
            Err(Bad::Steps | Bad::Stopped) => Ok((t, None)),
            Err(e) => Err(e),
        }
    }

    fn steps(
        &self,
        mem: &mut Mem,
        i: &Input,
        mut want: Want,
        t: &mut crate::check::Trace,
    ) -> Result<End, Bad> {
        let mut r = Rng(i.junk ^ 0x55);
        let mut cpu = Cpu {
            cpsr: 0x1f,
            ..Cpu::default()
        };
        if let Some(s) = &t.status {
            cpu = s.cpu(|| mem.given(i.unset(&mut r)));
        }
        cpu.cpsr |= (self.f.key & 1) << 5;
        for x in cpu.r.iter_mut() {
            *x = mem.given(i.unset(&mut r));
        }
        let takes: Vec<At> = self.f.sig.params.iter().map(|p| p.at).collect();
        set_flags(&mut cpu, mem.given(i.unset(&mut r)));
        for (&at, p) in takes.iter().zip(self.params(i)) {
            set(&mut cpu, at, p);
        }
        cpu.r[13] = match &t.status {
            Some(s) if s.frame.is_none() => s.sp[s.bank()],
            _ => SP,
        };
        // Who calls it is code of its own kind: `pop {pc}` changes none.
        cpu.r[14] = SENTINEL | self.f.key & 1;
        // Arguments we don't know of are no junk: whether the code looks at
        // one is asked apart.
        let mut others = Rng(i.seed ^ i.unsaid);
        // But those that our values have as they came, and say so, are.
        let known = |r: &u8| takes.contains(&At::Reg(*r)) || self.v.came.contains(r);
        for r in (0..4).filter(|r| !known(r)) {
            cpu.r[r as usize] = others.word();
        }
        let saved = cpu.r;
        let mut frame = Frame {
            saved,
            put: BTreeSet::new(),
            kept: BTreeSet::new(),
            out: SP,
        };
        cpu.pc = self.f.key & !1;
        // The state some steps ago: if it comes again with nothing asked in
        // between, it always will.
        let (mut then, mut there) = (None, 0);
        let (mut here, mut block) = (0..0, 0..0);
        mem.over = false;
        for n in 0..STEPS {
            if mem.spent() {
                return Err(SPENT);
            }
            t.ran += 1;
            // A device that gives something else each time may end it.
            let now = || {
                let done = (mem.undo.len(), t.events.len(), mem.asked);
                (cpu.pc, cpu.cpsr, cpu.r, done)
            };
            if there == cpu.pc && then == Some(now()) {
                return Ok(self.end(mem, t, false, vec![]));
            }
            if n % 500 == 0 {
                (then, there) = (Some(now()), cpu.pc);
            }
            let at = cpu.pc;
            if !here.contains(&at)
                && let Some((&b, &e)) = self.arm.parts.range(..=at).next_back()
            {
                here = b..e;
                // A run that is cut short is only compared up to its last call.
                t.reached.entry(b).or_insert(t.events.len());
            }
            let (instr, swi) = fetch(&cpu, mem);
            if let Some(s) = &mut mem.steps {
                s.step(at, &cpu.r, instr, swi);
            }
            if let Some(s) = &t.status {
                t.status = Some(s.of(&cpu));
            }
            // A BIOS call is answered here, not taken.
            if let Some(n) = swi {
                if let Some((a, by)) = bios_divides(n) {
                    divide(&mut cpu, a, by)?;
                    continue;
                }
                let a = cpu.r[..4].to_vec();
                let all = self.answer(t, mem, i, BIOS | n as u32, a)?;
                cpu.r[..4].copy_from_slice(&all);
                if let 0 | 0x26 = n {
                    return Err(Bad::Stopped);
                }
                cpu.pc = at + size(&cpu);
                continue;
            }
            let done = cpu.cond_passes(instr.cond());
            if let Some(x) = access(&cpu, &instr).filter(|_| done) {
                // What it loads by an argument it makes nothing of.
                let idle = x.load && i.unsaid != 0;
                if !x.at.is_multiple_of(x.w.bytes()) && !idle {
                    t.off.push(at);
                }
                mem.sought = mem.sought.filter(|a| x.sp || *a != x.at);
                if !x.sp && self.arm.past(at, x.at) && !self.in_obj(x.at) {
                    return Err(Bad::Other(OUTSIDE));
                }
                if let Some((given, want)) = &mut want
                    && let Some(&role) = self.make.roles.loads.get(&at)
                    && x.load
                    && x.at >> 24 != 8
                    && !given.contains(&x.at)
                    && !role.fits(mem.aside(|m| m.load(x.w, x.at)))
                {
                    **want = Some((x.at, x.w, role));
                    return Err(Bad::Steps);
                }
            }
            let from = mem.undo.len();
            if let Some(asks) = &mut mem.asks {
                asks.before(at, &cpu.r, &instr);
            }
            let next = at + size(&cpu);
            cpu.execute_decoded(mem, instr);
            if mem.over {
                return Err(Bad::Other("the code writes over itself"));
            }
            // Every branch ends a stretch.
            if let Some(ways) = self.arm.ways.get(&at)
                && (next >= here.end || ways.contains(&DONE))
            {
                let to = match ways.contains(&DONE) {
                    true if done => DONE,
                    true => PASSED,
                    false if ways.contains(&cpu.pc) => cpu.pc,
                    false => OUT,
                };
                t.went.entry((at, to)).or_insert(t.events.len());
            }
            if cpu.cpsr & 0x1f == mode::UND {
                // No instruction: nobody says what comes of it.
                return Err(Bad::Stopped);
            }
            if mem.undo.len() > from {
                frame.wrote(self, mem, from);
            }
            if let Instr::Msr { spsr, fields, .. } = instr
                && (fields.c && !spsr && done)
            {
                let to = value::Cpu::SetCpsr.id();
                self.answer(t, mem, i, to, vec![cpu.cpsr & 0xff])?;
                if let Some(s) = &t.status {
                    cpu.spsr[Bank::Irq as usize] = s.spsr[Bank::Irq as usize];
                }
            }
            if let Some(&w) = self.arm.waits.get(&at) {
                let w = match (w, cpu.pc == at + size(&cpu)) {
                    (w, false) => Some(w),
                    (Wait::Idle, true) => Some(Wait::Left),
                    _ => None,
                };
                if let Some(w) = w {
                    self.answer(t, mem, i, w.id(at), vec![])?;
                }
                continue;
            }
            if cpu.pc == SENTINEL {
                return self.left(&cpu, &saved, mem, t);
            }
            let key = cpu.pc | cpu.thumb() as u32;
            let linked = cpu.r[14] & !1 == at + size(&cpu);
            if self.arm.has(cpu.pc, &mut block) && !(linked && key == self.f.key) {
                continue;
            }
            if cpu.pc == at + size(&cpu) && !linked && !self.w.is(key) {
                // Off the end of the code: after a call that doesn't come
                // back, say.
                return Err(Bad::Stopped);
            }
            // A `bx rN` stub: on to where it goes.
            let to = match stub(mem.rom, key) {
                Some(x) => cpu.r[x],
                None => key,
            };
            let to = value::pointed(to);
            let known = self.callee(to).map(|c| c.to.clone());
            let handed = known.clone().unwrap_or_default();
            let all = match known {
                Some(h) => h.takes.len(),
                None => 4 + ABOVE,
            };
            let a: Vec<u32> = (0..all).map(|n| get(&cpu, mem, handed.at(n))).collect();
            let n = t.events.len();
            let idle = match want {
                Some(_) => mem.aside(|m| self.idle(m, at, to, &a)),
                // The other runs are held to what the first one shows.
                None => BTreeSet::new(),
            };
            let mut call = Event {
                to,
                args: a.clone(),
                mem: BTreeMap::new(),
                regs: vec![],
                status: None,
                arm: Seen {
                    at,
                    idle,
                    ..Seen::default()
                },
            };
            if self.w.division(to).is_none() {
                frame.call(self, &mut call, cpu.r[13]);
            }
            if want.is_some() && !call.arm.lost.is_empty() && mem.aside(|m| self.misses(m, &call)) {
                call.arm.lost.clear();
            }
            if i.real {
                mem.shut.clone_from(&frame.kept);
            }
            t.at = at;
            let gave = self.answer(t, mem, i, to, a);
            mem.shut.clear();
            // One that the run ends in is a call like any other.
            if let Some(e) = t.events.get_mut(n) {
                e.arm = call.arm;
            }
            let gave = gave?;
            // What is made up of a callee may be written anywhere.
            mem.over = false;
            let kept = match self.f.by_hand {
                true => self.w.kept(to),
                false => &[],
            };
            for k in [1, 2, 3, 12] {
                let junk = mem.given(i.unset(&mut r));
                if !kept.contains(&k) {
                    cpu.r[k] = junk;
                }
            }
            // What the code of a callee leaves in r0 is there to read, though
            // we say it gives nothing; if it leaves nothing, that is junk.
            // Through a pointer, one word is what the levels take.
            let junk = mem.given(i.unset(&mut r));
            if !kept.contains(&0) {
                cpu.r[0] = junk;
            }
            let back = cpu.r[14];
            cpu.r[14] = mem.given(i.unset(&mut r));
            set_flags(&mut cpu, mem.given(i.unset(&mut r)));
            for (at, x) in self.handed(to).gives.into_iter().zip(gave) {
                set(&mut cpu, at, x);
            }
            if back & !1 == SENTINEL {
                // A tail call's callee returned for us.
                return self.left(&cpu, &saved, mem, t);
            }
            if !self.arm.starts(back & !1) {
                return Err(Bad::Stopped);
            }
            cpu.pc = back & !1;
            cpu.cpsr = (cpu.cpsr & !0x20) | (back & 1) << 5;
        }
        Err(Bad::Steps)
    }

    /// Whether the callee, run here for real, leaves the words alone that we
    /// say are nowhere: what was put there was for nobody.
    fn misses(&self, mem: &mut Mem, call: &Event) -> bool {
        let Some(c) = self.callee(call.to) else {
            return false;
        };
        if self.v.lent.as_ref().is_some_and(|l| {
            !call
                .arm
                .lost
                .iter()
                .any(|o| l.iter().any(|l| reaches(l, *o)))
        }) {
            return true;
        }
        let loads = mem.loads.take();
        let from = mem.undo.len();
        let lost = call.arm.lost.iter();
        mem.shut = lost.map(|o| SP.wrapping_add_signed(*o)).collect();
        let args = c.fit(&call.args);
        let r = mem.aside(|mem| callee(mem, call.to, &args, &c.to, &mut 120_000));
        mem.shut.clear();
        let touched = std::mem::take(&mut mem.touched);
        mem.back(from);
        mem.loads = loads;
        r.is_ok() && !touched
    }

    /// The argument registers that the call at `at` doesn't pass, of those
    /// its callee's summary has it read, and that change nothing it does
    /// here. A summary takes a register for read where it is only kept, or
    /// set by two instructions of which one always runs.
    fn idle(&self, mem: &mut Mem, at: u32, to: u32, args: &[u32]) -> BTreeSet<usize> {
        let (Some(not), Some(c)) = (self.short.get(&at), self.callee(to)) else {
            return BTreeSet::new();
        };
        let loads = mem.loads.take();
        let from = mem.undo.len();
        let mut run = |args: &[u32]| {
            let r = mem
                .aside(|mem| callee(mem, to, args, &c.to, &mut 5_000))
                .ok();
            let wrote = mem.written(from, |a| !(STACK.0..LOW).contains(&a));
            mem.back(from);
            r.map(|r| (r, wrote))
        };
        let as_is = run(args);
        let same = |&k: &usize| {
            let others = [!args[k], args[k] ^ 1, 0, 0x0200_4000];
            as_is.is_some()
                && others.iter().all(|&x| {
                    let mut args = args.to_vec();
                    args[k] = x;
                    run(&args) == as_is
                })
        };
        let idle = not.iter().copied().filter(|&k| c.bits[k] != 0);
        let idle = idle.collect::<Vec<_>>();
        let idle = idle.into_iter().filter(same).collect();
        mem.loads = loads;
        idle
    }

    /// Back at the caller.
    fn left(
        &self,
        cpu: &Cpu,
        saved: &[u32; 15],
        mem: &mut Mem,
        t: &mut crate::check::Trace,
    ) -> Result<End, Bad> {
        let changed = |&r: &usize| cpu.r[r] != saved[r] && !self.gives.contains(&At::Reg(r as u8));
        if (4..12).any(|r| changed(&r)) {
            return Err(Bad::Other("the code changes r4-r11"));
        }
        if t.status.as_ref().is_some_and(|s| s.frame.is_none()) {
            // Who is jumped to has nobody to come back to.
            return Err(Bad::Stopped);
        }
        if cpu.r[13] != SP {
            return Err(Bad::Other("the code moves sp"));
        }
        let gives = self.gives.iter().map(|&at| get(cpu, mem, at)).collect();
        // Where a call comes back to is right after it.
        let back = |x: u32| {
            let after = |e: &Event| (e.arm.at..=e.arm.at + 4).contains(&(x & !1));
            x & !1 == SENTINEL || t.events.iter().any(after)
        };
        t.left = Some(cpu.r[0]).filter(|&x| !back(x));
        Ok(self.end(mem, t, true, gives))
    }
}

/// The bytes two runs with other junk don't agree on.
fn junk(a: &BTreeMap<u32, u8>, b: &BTreeMap<u32, u8>) -> BTreeSet<u32> {
    if a == b {
        return BTreeSet::new();
    }
    let keys = a.keys().chain(b.keys());
    keys.filter(|k| a.get(k) != b.get(k)).copied().collect()
}

/// Notes in `a` what two runs with other junk did otherwise with devices.
/// Whether they went to the same ones.
fn unset(a: &mut [Reg], b: &[Reg]) -> bool {
    for (x, y) in a.iter_mut().zip(b) {
        let (p, q) = (&x.touch, &y.touch);
        if (p.at, p.w, p.put.is_some()) != (q.at, q.w, q.put.is_some()) {
            return false;
        }
        x.junk |= p.put != q.put;
        x.junk_mem.extend(junk(&x.mem, &y.mem));
    }
    a.len() == b.len()
}

/// Runs function `to` for real, for at most `steps`, which it takes from, its stack at a place of its own, the same
/// for both sides.
/// Gives what it leaves where `by` says.
pub fn callee(
    mem: &mut Mem,
    to: u32,
    args: &[u32],
    by: &Handed,
    steps: &mut usize,
) -> Result<Vec<u32>, Bad> {
    let mut cpu = Cpu {
        cpsr: 0x1f | (to & 1) << 5,
        ..Cpu::default()
    };
    for (k, x) in cpu.r.iter_mut().enumerate() {
        *x = 0x5a5a_0000 + k as u32;
    }
    for (k, &a) in args.iter().enumerate() {
        match by.at(k) {
            At::Stack(n) => mem.store(W::W, LOW + 4 * n, a),
            at => set(&mut cpu, at, a),
        }
    }
    cpu.r[13] = LOW;
    cpu.r[14] = SENTINEL | to & 1;
    cpu.pc = to & !1;
    while *steps > 0 {
        *steps -= 1;
        if mem.spent() {
            return Err(SPENT);
        }
        if !matches!(cpu.pc >> 24, 3 | 8) {
            return Err(Bad::Other("a callee runs off"));
        }
        let (instr, swi) = fetch(&cpu, mem);
        if let Some(s) = &mut mem.steps {
            s.step(cpu.pc, &cpu.r, instr, swi);
        }
        if let Some((a, by)) = swi.and_then(bios_divides) {
            divide(&mut cpu, a, by)?;
            continue;
        }
        if let Some(n) = swi {
            let a = cpu.r[..4].to_vec();
            let had = mem.work;
            let x = bios(mem, n, &a)?.ok_or(Bad::Other("a callee's BIOS call"))?;
            cpu.r[..4].copy_from_slice(&x);
            *steps = steps.saturating_sub((mem.work - had) as usize);
            cpu.pc += size(&cpu);
            continue;
        }
        if let Some(asks) = &mut mem.asks {
            asks.before(cpu.pc, &cpu.r, &instr);
        }
        cpu.execute_decoded(mem, instr);
        if cpu.pc == SENTINEL {
            return Ok(by.gives.iter().map(|&at| get(&cpu, mem, at)).collect());
        }
    }
    Err(Bad::Steps)
}

/// The BIOS's division, of register `a` by register `by`, and on.
fn divide(cpu: &mut Cpu, a: usize, by: usize) -> Result<(), Bad> {
    let all = bios_divided(cpu.r[a], cpu.r[by]).ok_or(Bad::Other("divides by zero"))?;
    for (r, x) in [0, 1, 3].into_iter().zip(all) {
        cpu.r[r] = x;
    }
    cpu.pc += size(cpu);
    Ok(())
}

/// A load or store about to happen.
struct Access {
    at: u32,
    w: W,
    load: bool,
    /// By sp itself.
    sp: bool,
}

/// What the next instruction accesses, if it isn't a word of its own pool.
fn access(cpu: &Cpu, i: &Instr) -> Option<Access> {
    use armv4t::decode::{Index, MemSize, Offset, Shift};
    let reg = |r: armv4t::decode::Reg| {
        if r as usize == 15 {
            cpu.pc
        } else {
            cpu.r[r as usize]
        }
    };
    let load = matches!(i, Instr::Load { .. });
    match *i {
        Instr::Load { size, addr, .. } | Instr::Store { size, addr, .. } => {
            let w = match size {
                MemSize::Word => W::W,
                MemSize::Half | MemSize::SignedHalf => W::H,
                _ => W::B,
            };
            if addr.rn as usize == 15 {
                return None;
            }
            let o = match (addr.index, addr.offset) {
                (Index::Post { .. }, _) => 0,
                (_, Offset::Imm(x)) => x as u32,
                (
                    _,
                    Offset::Reg {
                        rm,
                        shift: Shift::Lsl(k),
                        subtract,
                    },
                ) => {
                    let x = reg(rm) << k;
                    if subtract { x.wrapping_neg() } else { x }
                }
                _ => return None,
            };
            let at = reg(addr.rn).wrapping_add(o);
            let sp = addr.rn as usize == 13;
            Some(Access { at, w, load, sp })
        }
        Instr::Block { rn, .. } => Some(Access {
            at: reg(rn),
            w: W::W,
            load,
            sp: rn as usize == 13,
        }),
        _ => None,
    }
}

/// Whether `l` has some of the word at `o`.
fn reaches(l: &std::ops::Range<i32>, o: i32) -> bool {
    l.start < o + 4 && o < l.end
}
