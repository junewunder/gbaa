//! The CPU's modes, of which an interrupt handler and the code that sets a
//! game up go through two. Each has its own r13 and r14 (fast interrupts',
//! which no game here is in, more), so `msr` takes one stack away and brings
//! another. That is all that is read here: to what mode each `msr` goes, by
//! the code alone, and which of them is the one the function came in.
//!
//! In that one r13 and r14 are what they are in any function. In another,
//! r13 is the console's stack pointer as it stands ([`crate::value::Cpu::Sp`]), each set of
//! it is a `SetSp`, and what is pushed is stored to memory: nobody
//! says how much of such a stack there is, and who is called in that mode
//! goes on from it.

pub use crate::arm::START;
use crate::game::Game;
use analysis::ir::{self, BinOp, Exit};
use armv4t::interp::{Bank, mode};
use armv4t::sem::{PsrMask, Reg};
use codegen::func::{ExitInfo, GBlock, Plan, exits, fold};
use std::collections::{BTreeMap, BTreeSet};

/// The mode that isn't known yet: as it came.
const CAME: u32 = !0;

/// The modes of a function that asks for or changes the CPU's.
#[derive(Clone, Debug)]
pub struct Modes {
    /// The one it came in.
    pub came: u32,
    /// Whether it gives itself a stack in that, so that no r13 is its
    /// caller's: then it is no function that returns.
    pub own: bool,
    /// Whether it puts back a status that it was given or loaded: nobody says
    /// that this has the mode it is in.
    pub given: bool,
    /// The one each block starts in, by its key, and what is known there.
    of: BTreeMap<u32, (u32, Regs)>,
}

/// What is known of a word: bits that are 0, that are 1, and of its mode
/// that are those of [`CAME`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Bits {
    zero: u32,
    one: u32,
    came: u32,
}

/// What is known of each register.
type Regs = [Bits; 15];

impl Bits {
    /// What both know.
    fn meet(self, b: Bits) -> Bits {
        Bits {
            zero: self.zero & b.zero,
            one: self.one & b.one,
            came: self.came & b.came,
        }
    }
    fn of(c: u32) -> Bits {
        Bits {
            zero: !c,
            one: c,
            came: 0,
        }
    }
    fn not(self) -> Bits {
        Bits {
            zero: self.one,
            one: self.zero,
            came: 0,
        }
    }
    fn and(self, b: Bits) -> Bits {
        Bits {
            zero: self.zero | b.zero,
            one: self.one & b.one,
            came: self.came & (b.came | b.one) | b.came & self.one,
        }
    }
    fn or(self, b: Bits) -> Bits {
        Bits {
            zero: self.zero & b.zero,
            one: self.one | b.one,
            came: self.came & (b.came | b.zero) | b.came & self.zero,
        }
    }
    /// The bits `m`, if all are known.
    fn all(self, m: u32) -> Option<u32> {
        ((self.zero | self.one) & m == m).then_some(self.one & m)
    }
}

/// A block in mode `m`, and what is known where it starts.
struct Here<'a> {
    b: &'a ir::Block,
    m: u32,
    /// The mode the function came in.
    came: u32,
    regs: &'a Regs,
}

impl Here<'_> {
    fn bits(&self, v: ir::ValueId) -> Bits {
        let m = self.m;
        match self.b.insts[v.index()].op {
            ir::Op::Const(c) | ir::Op::Pool(c) => Bits::of(c),
            ir::Op::Not(a) => self.bits(a).not(),
            ir::Op::Bin(BinOp::And, x, y) => self.bits(x).and(self.bits(y)),
            ir::Op::Bin(BinOp::Or, x, y) => self.bits(x).or(self.bits(y)),
            ir::Op::GetReg(r) => self.regs.get(r.index()).copied().unwrap_or_default(),
            // Only code in ARM can ask. What it came in is never a constant:
            // that it is this one is only taken to be so.
            ir::Op::GetCpsr if m == self.came => Bits {
                zero: 0x20,
                one: 0,
                came: 0x1f,
            },
            ir::Op::GetCpsr => Bits {
                zero: !m & 0x3f,
                one: m & 0x1f,
                came: 0,
            },
            _ => Bits::default(),
        }
    }

    /// The registers at its exit `n`.
    fn after(&self, n: usize, calls: bool) -> Regs {
        let mut regs = *self.regs;
        for i in &self.b.insts[..n] {
            if let ir::Op::SetReg(r, v) = i.op
                && let Some(to) = regs.get_mut(r.index())
            {
                let x = self.bits(v);
                *to = if i.guard.is_some() { to.meet(x) } else { x };
            }
        }
        // r13 and r14 may be another mode's next.
        let gone: &[usize] = if calls {
            &[0, 1, 2, 3, 12, 13, 14]
        } else {
            &[13, 14]
        };
        gone.iter().for_each(|&r| regs[r] = Bits::default());
        regs
    }
}

fn bank(m: u32) -> Bank {
    Bank::of_mode(m)
}

/// What an instruction writes to the part of the status that has the mode.
fn control(i: &ir::Inst) -> Option<ir::ValueId> {
    match i.op {
        ir::Op::SetCpsr { v, mask } if mask.contains(PsrMask::CONTROL) => Some(v),
        _ => None,
    }
}

/// The mode a block goes on in at its end, and whether that is only taken to
/// be so ([`Modes::given`]).
fn goes(h: &Here) -> Result<(u32, bool), String> {
    let (b, m) = (h.b, h.m);
    // `msr` ends a block.
    let Some(v) = b.insts.iter().find_map(control) else {
        return Ok((m, false));
    };
    let x = h.bits(v);
    let to = match x.all(0x1f) {
        _ if x.came & 0x1f == 0x1f => h.came,
        Some(to) => to,
        None if matches!(m, CAME | START) => return Ok((m, true)),
        None => return Err("goes into a CPU mode that isn't a constant".into()),
    };
    if x.zero & 0x20 == 0 {
        return Err("writes the CPU's status with what may be Thumb's bit".into());
    }
    match to {
        CAME | mode::IRQ | mode::SVC | mode::ABT | mode::UND | mode::SYS => Ok((to, false)),
        mode::USR => Err("goes into user mode, which nothing it writes leaves again".into()),
        mode::FIQ => Err("goes into the mode of fast interrupts, with r8 to r12 of its own".into()),
        _ => Err("goes into a CPU mode that there isn't".into()),
    }
}

/// A way out of a block.
struct Way {
    /// Which of its instructions.
    index: usize,
    to: Vec<u32>,
    /// Whether it can leave the function.
    leaves: bool,
    calls: bool,
}

fn ways(w: &Game, k: u32, gb: &GBlock) -> Vec<Way> {
    let blocks = &w.blocks[&k].blocks;
    let way = |e: ExitInfo| {
        let (mut to, mut leaves, calls) = match e.plan {
            Plan::Static(t) | Plan::Rekey(t) => (vec![t], false, false),
            Plan::Swi { next: t } => (vec![t], false, true),
            Plan::Call { ret, .. } | Plan::CallVia { ret, .. } => (vec![ret], false, true),
            Plan::Dynamic { ret: Some(t), .. } => (vec![t], false, true),
            Plan::Dynamic {
                target: Some(t), ..
            } => (vec![t], false, false),
            Plan::Dynamic { .. } => match w.ctx_at(e.at).table_targets(e.at, e.thumb) {
                Some(all) => (all, false, false),
                None => (vec![], true, false),
            },
            Plan::Undefined { .. } | Plan::Unwind => (vec![], false, false),
        };
        leaves |= to.iter().any(|t| !blocks.contains_key(t));
        to.retain(|t| blocks.contains_key(t));
        Way {
            index: e.index,
            to,
            leaves,
            calls,
        }
    };
    exits(w.ctx_at(gb.key), gb).into_iter().map(way).collect()
}

/// What is known where each block of `k` starts, by the modes it can be in
/// there, if the function came in `came`.
type Walked = BTreeMap<u32, BTreeMap<u32, Regs>>;

/// That, the modes it leaves in, and [`Modes::given`].
fn walk(w: &Game, k: u32, came: u32) -> Result<(Walked, BTreeSet<u32>, bool), String> {
    let mut given = false;
    let blocks = &w.blocks[&k].blocks;
    let mut of = Walked::new();
    let mut left = BTreeSet::new();
    let mut work = vec![(k, came, Regs::default())];
    while let Some((b, m, regs)) = work.pop() {
        let Some(gb) = blocks.get(&b) else { continue };
        let had = of.entry(b).or_default();
        let now = had
            .get(&m)
            .map_or(regs, |r| std::array::from_fn(|n| r[n].meet(regs[n])));
        if had.insert(m, now) == Some(now) {
            continue;
        }
        let h = Here {
            b: &gb.block,
            m,
            came,
            regs: &now,
        };
        let (last, taken) = goes(&h)?;
        given |= taken;
        let msr = (gb.block.insts.iter()).position(|i| control(i).is_some());
        for way in ways(w, k, gb) {
            // A branch on a condition may be before it.
            let m = if msr.is_some_and(|n| n < way.index) {
                last
            } else {
                m
            };
            if way.leaves {
                left.insert(m);
            }
            let regs = h.after(way.index, way.calls);
            work.extend(way.to.into_iter().map(|t| (t, m, regs)));
        }
    }
    Ok((of, left, given))
}

/// The modes of `k`, if it has to do with them; or what of it nothing here
/// has a rule for.
pub fn of(w: &Game, k: u32) -> Result<Option<Modes>, String> {
    let blocks = &w.blocks[&k].blocks;
    let all = || blocks.values().flat_map(|gb| &gb.block.insts);
    if all().any(|i| matches!(i.op, ir::Op::Exit(Exit::ExceptionReturn(_)))) {
        return Err("returns from an exception".into());
    }
    if all().any(|i| matches!(i.op, ir::Op::GetUserReg(_) | ir::Op::SetUserReg(..))) {
        return Err("uses another mode's registers".into());
    }
    let sets = |i: &ir::Inst| matches!(i.op, ir::Op::SetCpsr { .. } | ir::Op::SetSpsr { .. });
    if all().any(|i| sets(i) && i.guard.is_some()) {
        return Err("writes a status of the CPU on a condition".into());
    }
    let asks = |i: &ir::Inst| {
        use ir::Op::{GetCpsr, GetSpsr, SetCpsr, SetSpsr};
        matches!(i.op, GetCpsr | GetSpsr | SetCpsr { .. } | SetSpsr { .. })
    };
    if !all().any(asks) {
        return Ok(None);
    }
    // First without knowing what it came in: it returns in the same.
    let (at, left, _) = walk(w, k, CAME)?;
    let has = |b: &u32, m: u32| at.get(b).is_some_and(|all| all.contains_key(&m));
    let sets = |gb: &GBlock| {
        let b = &gb.block;
        let sp = |i: &ir::Inst| match i.op {
            ir::Op::SetReg(Reg::SP, v) => fold(b, v).is_some(),
            _ => false,
        };
        b.insts.iter().any(sp)
    };
    let own = |m: u32| blocks.iter().any(|(b, gb)| has(b, m) && sets(gb));
    let status = |gb: &GBlock| {
        let has = |i: &ir::Inst| matches!(i.op, ir::Op::GetSpsr | ir::Op::SetSpsr { .. });
        gb.block.insts.iter().any(has)
    };
    // Somebody was interrupted, and no game here has a handler of its own for
    // anything but interrupts.
    let asked = blocks.iter().any(|(b, gb)| has(b, CAME) && status(gb));
    // A handler may give who it calls a stack of its own, too.
    let own = own(CAME) || !asked && own(START);
    let came = match left.iter().filter(|m| **m != CAME).collect::<Vec<_>>()[..] {
        _ if own => START,
        [] if asked => mode::IRQ,
        [] => START,
        [&one] => one,
        _ => return Err("leaves in more than one CPU mode".into()),
    };
    let (at, left, given) = walk(w, k, came)?;
    if !own && left.iter().any(|&m| m != came) {
        return Err("leaves in another CPU mode than it came in".into());
    }
    let one = |(b, all): (u32, BTreeMap<u32, Regs>)| match all.len() {
        1 => Ok((b, all.into_iter().next().unwrap())),
        _ => Err("comes to one place in two CPU modes".to_string()),
    };
    let of: BTreeMap<u32, (u32, Regs)> = at.into_iter().map(one).collect::<Result<_, _>>()?;
    let none = |(b, (m, _)): (&u32, &(u32, Regs))| bank(*m) == Bank::User && status(&blocks[b]);
    if of.iter().any(none) {
        return Err("asks for the status of who was interrupted, where nobody was".into());
    }
    Ok(Some(Modes {
        came,
        own,
        given,
        of,
    }))
}

impl Modes {
    /// The mode block `key` starts in.
    pub fn at(&self, key: u32) -> u32 {
        self.of.get(&key).map_or(self.came, |x| x.0)
    }

    /// Whose r13 and r14 a block in `m` has, if not those of the function's
    /// caller.
    pub fn away(&self, m: u32) -> Option<Bank> {
        Some(bank(m)).filter(|b| self.own || *b != bank(self.came))
    }

    /// The mode that `gb`, which ends in `msr` of `v`, goes on in; and the
    /// low byte of that, if all of it is known.
    pub fn goes(&self, gb: &GBlock, v: ir::ValueId) -> (u32, Option<u32>) {
        let none = (self.came, Regs::default());
        let (m, regs) = self.of.get(&gb.key).unwrap_or(&none);
        let h = Here {
            b: &gb.block,
            m: *m,
            came: self.came,
            regs,
        };
        (goes(&h).map_or(*m, |to| to.0), h.bits(v).all(0xdf))
    }
}
