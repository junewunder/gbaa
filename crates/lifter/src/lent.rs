//! Whether what was on the stack before gets out of a function that puts an
//! array or a struct there and doesn't fill it on every way.
//!
//! The runs that are compared don't tell. Most of them make up what a callee
//! does with what it is lent, and that fills it or leaves it as luck has it.
//! So the function runs again with the game's own code in place of every
//! callee that is lent something, more than once, each time with other words
//! on the stack: what it or they then do otherwise goes by those, or only
//! carries them along ([`crate::carried`]).

use crate::check::{Checker, Ran, Side, Verdict};
use crate::inputs::{Input, Junk, Rng};
use crate::mem::{Mem, device, stack};
use crate::value::W;
use armv4t::decode::{AluOp, Cond, Instr, MemSize, Offset, Operand2, Shift};
use std::collections::BTreeSet;

/// What ARM code decided by, and gave to devices: where, and the numbers.
#[derive(Clone, Debug, Default)]
pub struct Asks {
    of: Vec<(u32, [u32; 2])>,
    flags: Flags,
}

/// What the flags were set by.
#[derive(Clone, Copy, Debug, Default)]
enum Flags {
    #[default]
    Nothing,
    /// Two numbers, one taken from the other or added to it.
    Two(u32, u32),
    /// A number.
    One(u32),
    /// What this register gets.
    Gets(usize),
}

/// How many are kept at most.
const MOST: usize = 200_000;

impl Asks {
    /// Before instruction `i` at `pc`. A number that decides is noted, not
    /// only how: two that nothing set seldom fall on two sides of `< 5`.
    pub fn before(&mut self, pc: u32, r: &[u32; 15], i: &Instr) {
        let reg = |x: armv4t::decode::Reg| r.get(x as usize).copied().unwrap_or(pc);
        let mut note = |x: [u32; 2]| {
            if self.of.len() < MOST {
                self.of.push((pc, x));
            }
        };
        if let Flags::Gets(n) = self.flags {
            self.flags = Flags::One(r.get(n).copied().unwrap_or(0));
        }
        match (i.cond(), self.flags) {
            (Cond::Al | Cond::Nv, _) | (_, Flags::Nothing) => {}
            (_, Flags::Two(a, b)) => note([a, b]),
            // One bit: that is never the same in all runs.
            (Cond::Mi | Cond::Pl | Cond::Cs | Cond::Cc | Cond::Vs | Cond::Vc, _) => {}
            (_, Flags::One(x)) => note([x, 0]),
            (_, Flags::Gets(_)) => {}
        }
        match *i {
            Instr::Store { size, rd, addr, .. } => {
                let w = match size {
                    MemSize::Word => W::W,
                    MemSize::Half | MemSize::SignedHalf => W::H,
                    _ => W::B,
                };
                let at = match addr.offset {
                    Offset::Imm(o) => reg(addr.rn).wrapping_add(o as u32),
                    Offset::Reg { rm, .. } => reg(addr.rn).wrapping_add(reg(rm)),
                };
                if device(at, w) {
                    note([at, reg(rd) & w.mask()]);
                }
            }
            Instr::Alu {
                op, s, rd, rn, op2, ..
            } => {
                let (b, plain) = match op2 {
                    Operand2::Imm { value, .. } => (value, true),
                    Operand2::Reg { rm, shift } => (reg(rm), shift == Shift::Lsl(0)),
                    Operand2::RegShiftReg { rm, .. } => (reg(rm), false),
                };
                let a = reg(rn);
                self.flags = match op {
                    AluOp::Cmp | AluOp::Cmn => Flags::Two(a, b),
                    AluOp::Tst if plain => Flags::One(a & b),
                    AluOp::Teq if plain => Flags::One(a ^ b),
                    AluOp::Tst | AluOp::Teq => Flags::Two(a, b),
                    _ if !s => return,
                    AluOp::Add | AluOp::Sub | AluOp::Rsb => Flags::Two(a, b),
                    _ => Flags::Gets(rd as usize),
                };
            }
            Instr::Mul { s: true, rd, .. } => self.flags = Flags::Gets(rd as usize),
            _ => {}
        }
    }
}

/// How often a function is looked at, and how often on one way through it.
const LOOKS: usize = 48;
const SAME: usize = 3;
/// How much work ([`Mem::work`]) a look may be, apart from what the runs are.
const WORK: u64 = 3_000_000;

/// How many steps one callee that is lent something takes at most, and all of
/// a run.
const EACH: usize = 200_000;
const ALL: usize = 1_000_000;

/// The calls of a run that lend what not everything is set in.
#[derive(Clone, Debug, Default)]
pub struct Lends {
    /// Those that the game's own code answered, by which event they are.
    pub shown: Vec<usize>,
    /// Those that it couldn't.
    pub blind: Vec<usize>,
    /// How many steps that code took in all.
    pub steps: usize,
}

/// Looks at the way through the function that the run `arm` on `i` went.
pub fn look(c: &Checker, base: &mut Mem, i: &Input, arm: &Ran, v: &mut Verdict, side: &mut Side) {
    if v.not_set.is_some() || c.objs.is_empty() {
        return;
    }
    {
        let mut looked = c.looked.borrow_mut();
        let all: usize = looked.values().sum();
        let n = looked
            .entry(arm.0.went.keys().copied().collect())
            .or_default();
        if all >= LOOKS || *n >= SAME {
            return;
        }
        *n += 1;
    }
    let (work, most) = (base.work, base.most);
    base.most = work.saturating_add(WORK);
    let lends = !c.v.lent.as_ref().is_some_and(Vec::is_empty);
    // With all its callees real it may not get through.
    for real in [i.real, false] {
        let mut i = i.clone();
        i.lends = lends;
        if i.real && !real {
            i.gave.clear();
        }
        i.real = real;
        if gets(c, base, &mut i, v, side) || !real {
            break;
        }
    }
    v.cut |= base.spent();
    (base.work, base.most) = (work, most);
}

/// Whether there was a run on `i`. What comes of it goes into `v`.
fn gets(c: &Checker, base: &mut Mem, i: &mut Input, v: &mut Verdict, side: &mut Side) -> bool {
    let run = |base: &mut Mem, i: &Input| {
        base.asks = Some(Asks::default());
        let r = c.arm(base, i, None);
        let asks = base.asks.take().unwrap_or_default();
        base.reset();
        r.map(|r| (r, asks))
    };
    let Ok((mut a, asked)) = run(base, i) else {
        return false;
    };
    let at = |n: &usize| a.0.events.get(*n).map(|e| e.arm.at);
    v.filled.extend(a.0.lends.shown.iter().filter_map(at));
    for at in a.0.lends.blind.iter().filter_map(at) {
        v.unfilled.insert(at, c.passes.contains_key(&at));
    }
    i.gave = std::mem::take(&mut a.0.gave);
    let others = [Junk::Below, Junk::Zeros].map(|junk_is| Input {
        junk_is,
        ..i.clone()
    });
    let (mut out, mut led) = (false, false);
    for other in &others {
        match run(base, other) {
            Ok((b, asks)) => {
                led |= asks.of != asked.of;
                out |= parts(c, &mut a, &b);
            }
            Err(_) => led |= !base.spent(),
        }
    }
    if base.spent() || !out && !led {
        return true;
    }
    // An index that was made up can go past the array, which ours never does.
    let mut ours = |base: &mut Mem, i: &Input| {
        let r = side(c, base, i);
        base.reset();
        r
    };
    let Ok(mut a) = ours(base, i) else {
        return true;
    };
    // What decides is in the code's run alone.
    let mut does = led;
    for other in &others {
        does |= match ours(base, other) {
            Ok(b) => parts(c, &mut a, &b),
            Err(_) => !base.spent(),
        };
    }
    if !does || base.spent() {
        return true;
    }
    let carries = match led {
        true => None,
        false => crate::carried::carried(c, base, i, side),
    };
    match carries {
        Some(all) => v.carries = v.carries.max(all.len()),
        None => *v.not_set.get_or_insert(0) += 1,
    }
    true
}

/// Whether `b`, a run with other words on the stack, does otherwise than `a`.
fn parts(c: &Checker, a: &mut Ran, b: &Ran) -> bool {
    let to = |r: &Ran| -> Vec<u32> { r.0.events.iter().map(|e| e.to).collect() };
    let other = to(a) != to(b) || a.1.is_some() != b.1.is_some();
    other || c.nothings(a, b, false).is_err() || c.leaks(a)
}

impl Checker<'_> {
    /// What the call `n` of a run gives, by the game's own code, if it is lent
    /// something of the frame. Where that can't be run, what nothing set there
    /// is filled, so that what comes after shows by itself.
    pub fn lend(
        &self,
        t: &mut crate::check::Trace,
        mem: &mut Mem,
        i: &Input,
        to: u32,
        args: &[u32],
    ) -> Option<Vec<u32>> {
        let n = t.events.len() - 1;
        let args = match (self.callee(to), self.passes.get(&t.at)) {
            (Some(c), None) => c.fit(args),
            (_, n) => args[..n.copied().unwrap_or(4).min(4).min(args.len())].to_vec(),
        };
        let lent = self.objects(mem, &args);
        // Of an address put in memory nobody knows who takes it up.
        if lent.is_empty() && self.v.lent.is_some() {
            return None;
        }
        if self.w.has_code(to) {
            let (from, asks) = (mem.undo.len(), mem.asks.clone());
            // One long callee leaves the others theirs.
            let most = EACH.min(ALL.saturating_sub(t.lends.steps));
            let mut left = most;
            mem.over = false;
            let r = crate::arm::callee(mem, to, &args, &self.handed(to), &mut left);
            t.lends.steps += most - left;
            let past = std::mem::take(&mut mem.touched) | std::mem::take(&mut mem.over);
            if let (Ok(r), false) = (r, past) {
                t.lends.shown.push(n);
                return Some(r);
            }
            mem.back(from);
            mem.asks = asks;
        }
        let set: BTreeSet<u32> = mem.undo[t.start..].iter().map(|u| u.0).collect();
        let open = lent.into_iter().flatten().filter(|a| !set.contains(a));
        let open: Vec<u32> = open.collect();
        if !open.is_empty() {
            t.lends.blind.push(n);
        }
        for a in open {
            mem.put(a, Rng(i.seed ^ a as u64).word() as u8);
        }
        None
    }

    /// The objects of the frame that `args` lead to, and those that these do.
    fn objects(&self, mem: &Mem, args: &[u32]) -> Vec<std::ops::Range<u32>> {
        let here = |a: u32| {
            let o = self.objs.iter().find(|o| o.contains(&self.home(a)))?;
            let start = a - (self.home(a) - o.start);
            Some(start..start + (o.end - o.start))
        };
        let mut all: Vec<std::ops::Range<u32>> = vec![];
        let mut todo = args.to_vec();
        while let Some(a) = todo.pop() {
            let Some(o) = here(a).filter(|o| stack(a) && !all.contains(o)) else {
                continue;
            };
            let words = (o.start.next_multiple_of(4)..o.end.saturating_sub(3)).step_by(4);
            let word = |a: u32| u32::from_le_bytes(std::array::from_fn(|k| mem.get(a + k as u32)));
            todo.extend(words.map(word));
            all.push(o);
        }
        all
    }
}
