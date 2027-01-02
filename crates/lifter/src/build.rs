//! From the per-block IR to whole-function SSA ([`crate::value`]).

use crate::facts::{Home, Origin};
use crate::game::Game;
use crate::mode::{Modes, START};
use crate::value::{At, Bin, Block, Cpu, Fun, Op, Rel, Seen, Term, To, V, W, Wait, Why};
use crate::waits;
use crate::word::{bios_changes, bios_declines, bios_divides, bios_takes};
use analysis::ir::{self, BinOp, BitOp, Exit};
use armv4t::decode::{Instr, decode_arm, decode_thumb};
use armv4t::interp::Bank;
use armv4t::sem::{PsrMask, Reg, ShiftType, Width};
use codegen::func::{GBlock, Plan, exits};
use std::collections::{BTreeMap, BTreeSet};

/// A variable while building: r0-r14, then N, Z, C, V; or a stack slot.
pub type Var = i32;
const FLAGS: Var = 16;
/// r13 and r14 of each bank that isn't the caller's.
const BANKED: Var = 20;
/// What is in one of those, if the function didn't set it.
const THEIRS: Why = Why::Said("a register of another mode");
/// What the console doesn't keep.
pub const THEIR_FLAGS: &str = "the flags of who was interrupted";

/// The variable for a register or a flag.
fn var(at: At) -> Var {
    match at {
        At::Reg(n) => n as Var,
        At::Flag(n) => FLAGS + n as Var,
        At::Stack(_) => unreachable!("the stack is memory here"),
    }
}
/// The other way around.
fn place(x: Var) -> At {
    match x {
        FLAGS.. => At::Flag((x - FLAGS) as u8),
        _ => At::Reg(x as u8),
    }
}

/// Reads of a variable a block doesn't define, to be joined later.
pub struct Joins {
    /// Each block's last value of each variable.
    pub out: Vec<BTreeMap<Var, V>>,
    /// The values standing for a variable as the block starts.
    pub live_in: BTreeMap<(usize, Var), V>,
}

impl Joins {
    pub fn new(n: usize) -> Joins {
        Joins {
            out: vec![BTreeMap::new(); n],
            live_in: BTreeMap::new(),
        }
    }
    pub fn read(&mut self, f: &mut Fun, b: usize, x: Var) -> V {
        if let Some(&v) = self.out[b].get(&x) {
            return v;
        }
        let v = *self
            .live_in
            .entry((b, x))
            .or_insert_with(|| f.add(Op::Undef(Why::Said("unresolved"))));
        self.out[b].insert(x, v);
        v
    }
    pub fn write(&mut self, b: usize, x: Var, v: V) {
        self.out[b].insert(x, v);
    }
    /// Make each live-in value a phi, a copy or the function's own input.
    pub fn finish(
        mut self,
        f: &mut Fun,
        home: &dyn Fn(Var) -> Option<Home>,
        entry: &dyn Fn(Var) -> Op,
    ) {
        let preds = f.preds();
        let mut work: Vec<(usize, Var)> = self.live_in.keys().copied().collect();
        while let Some((b, x)) = work.pop() {
            let v = self.live_in[&(b, x)];
            let mut args = Vec::new();
            for &p in &preds[b] {
                let known = self.live_in.contains_key(&(p, x)) || self.out[p].contains_key(&x);
                let a = self.read(f, p, x);
                if !known {
                    work.push((p, x));
                }
                if !args.contains(&(p, a)) {
                    args.push((p, a));
                }
            }
            if b == 0 {
                let e = f.add(entry(x));
                if args.is_empty() {
                    f.ops[v] = Op::Copy(e);
                    continue;
                }
                // The entry block never has predecessors (see `build`).
                unreachable!("entry block with predecessors");
            }
            if args.len() == 1 {
                f.ops[v] = Op::Copy(args[0].1);
            } else {
                f.ops[v] = Op::Phi(args);
                f.blocks[b].phis.push(v);
                if let Some(home) = home(x) {
                    let at = f.blocks[b].at;
                    f.origin.insert(
                        Origin {
                            at,
                            join: true,
                            home,
                        },
                        v,
                    );
                }
            }
        }
    }
}

fn width(w: Width) -> W {
    match w {
        Width::Byte => W::B,
        Width::Half => W::H,
        Width::Word => W::W,
    }
}

/// What a load does to what it got where the address isn't its width's
/// multiple is in [`Op::Load`], but for [`crate::value::Seen::odd`]: `op`, of the instruction that loaded `l`, if it
/// is that.
fn turned(f: &Fun, op: &Op, l: V) -> Option<Op> {
    match *op {
        Op::Bin(Bin::Ror, a, _) if a == l => Some(Op::Copy(l)),
        // `ldrsh`'s.
        Op::Bin(Bin::Sar, a, _) => match f.ops[a] {
            Op::Bits { v, signed, .. } if signed && v == l => Some(Op::Copy(a)),
            _ => None,
        },
        _ => None,
    }
}

fn shift_bin(k: ShiftType) -> Bin {
    match k {
        ShiftType::Lsl => Bin::Shl,
        ShiftType::Lsr => Bin::Shr,
        ShiftType::Asr => Bin::Sar,
        ShiftType::Ror => Bin::Ror,
    }
}

/// What a function gives back as it was, after what it gives: the last of
/// [`Term::Leave`].
pub const KEEPS: [Var; 9] = [4, 5, 6, 7, 8, 9, 10, 11, 13];

struct Builder<'a> {
    w: &'a Game,
    f: Fun,
    j: Joins,
    of_key: BTreeMap<u32, usize>,
    /// The stack pointer at each call.
    sps: Vec<V>,
    modes: Option<Modes>,
    /// Whose r13 and r14 there are now, if not the caller's.
    away: Option<Bank>,
}

impl Builder<'_> {
    fn block(&mut self, at: u32) -> usize {
        self.f.blocks.push(Block {
            at,
            phis: vec![],
            effs: vec![],
            term: Term::Stop,
            dead: false,
        });
        self.j.out.push(BTreeMap::new());
        self.f.blocks.len() - 1
    }
    /// Which variable register `r` is in the mode it is in.
    fn banked(&self, r: Var) -> Var {
        match self.away {
            Some(bank) if matches!(r, 13 | 14) => BANKED + 2 * bank as Var + r - 13,
            _ => r,
        }
    }
    fn reg(&mut self, b: usize, r: Var) -> V {
        let r = self.banked(r);
        self.j.read(&mut self.f, b, r)
    }
    fn write(&mut self, b: usize, r: Var, v: V) {
        self.j.write(b, self.banked(r), v);
    }
    fn cpu(&mut self, b: usize, at: u32, what: Cpu, args: Vec<V>) -> V {
        self.eff(b, at, Op::Call(To::Cpu(what), args))
    }
    /// Takes the console's stack pointer for r13, in a mode that isn't the
    /// caller's.
    fn sp(&mut self, b: usize, at: u32) {
        if self.away.is_some() {
            let sp = self.cpu(b, at, Cpu::Sp, vec![]);
            self.write(b, 13, sp);
        }
    }
    fn eff(&mut self, b: usize, at: u32, op: Op) -> V {
        let v = self.f.add(op);
        self.f.blocks[b].effs.push(v);
        self.f.at.insert(v, at);
        v
    }

    fn call(&mut self, b: usize, at: u32, to: To) -> Result<(), String> {
        // A BIOS call of which more than a result is read.
        let all = self.f.seen.bios.get(&at).copied();
        let w = self.w;
        let to = match (to, self.f.seen.known.get(&at)) {
            (To::Ptr(_), Some(&k)) => To::Fn(k),
            (to, _) => to,
        };
        let c_like = |n: usize| (0..n).map(At::arg).collect::<Vec<At>>();
        let (takes, gives) = match &to {
            To::Fn(k) => {
                let s = (w.sigs.get(k)).ok_or_else(|| format!("calls {k:#x}, no function"))?;
                (s.params.iter().map(|p| p.at).collect(), s.gives.clone())
            }
            // What a pointer call passes is worked out once the stack is
            // (`frame::trailing`): all four until then.
            To::Ptr(_) => (c_like(4), vec![At::Reg(0)]),
            To::Wait(..) | To::Cpu(_) => unreachable!("made where its instruction is"),
            To::Swi(n) => {
                if let Some((a, by)) = bios_divides(*n) {
                    let (a, by) = (self.reg(b, a as Var), self.reg(b, by as Var));
                    self.divide(b, a, by);
                    return Ok(());
                }
                let (args, gives) = bios_takes(*n).ok_or_else(|| format!("BIOS call {n:#x}"))?;
                match all {
                    Some(r3) if r3 && bios_declines(*n) => (c_like(4), vec![]),
                    _ if gives => (c_like(args), vec![At::Reg(0)]),
                    _ => (c_like(args), vec![]),
                }
            }
        };
        let mut args = Vec::new();
        for at_ in takes {
            args.push(match at_ {
                At::Stack(n) => {
                    let sp = self.reg(b, 13);
                    let o = self.f.add(Op::Const(4 * n));
                    let a = self.f.add(Op::Bin(Bin::Add, sp, o));
                    self.eff(b, at, Op::Load(W::W, a))
                }
                r => self.reg(b, var(r)),
            });
        }
        // Of another stack nothing is the function's own.
        if self.away.is_none() {
            let sp = self.reg(b, 13);
            self.sps.push(sp);
        }
        let swi = match to {
            To::Swi(n) => Some(n),
            _ => None,
        };
        let (who, kept) = match to {
            To::Fn(k) if self.f.by_hand => (Some(k), w.kept(k)),
            To::Fn(k) => (Some(k), vec![]),
            _ => (None, vec![]),
        };
        let c = self.eff(b, at, Op::Call(to, args));
        if let (Some(n), Some(_)) = (swi, all) {
            for r in (0..4).filter(|r| bios_changes(n) >> r & 1 != 0) {
                let v = self.f.add(Op::Nth(c, r));
                self.write(b, r as Var, v);
            }
            return Ok(());
        }
        for r in [0, 1, 2, 3, 12, 14, FLAGS, FLAGS + 1, FLAGS + 2, FLAGS + 3] {
            let same = |n| matches!(r, 12 | 14) || r == 2 && bios_changes(n) & 4 == 0;
            if kept.contains(&(r as usize)) || swi.is_some_and(same) {
                continue;
            }
            // Where a callee has where it returns to, nobody has anything.
            let back = |k| r < 4 && w.sums.get(k).is_some_and(|s| s.lr_left >> r & 1 != 0);
            let why = match who {
                Some(k) if back(k) => Why::Left(None, place(r)),
                Some(k) if r == 0 && gives.is_empty() && w.returns(k).is_some() => Why::Mute(k),
                _ => swi.map_or(Why::Left(who, place(r)), |n| Why::Bios(n, place(r), at)),
            };
            let gone = self.f.add(Op::Undef(why));
            self.write(b, r, gone);
        }
        if let [one] = gives[..] {
            if let At::Reg(r) = one {
                let home = Home::Reg(r);
                let o = Origin {
                    at,
                    join: false,
                    home,
                };
                self.f.origin.insert(o, c);
            }
            self.write(b, var(one), c);
        } else {
            for (n, &r) in gives.iter().enumerate() {
                let v = self.f.add(Op::Nth(c, n));
                self.write(b, var(r), v);
            }
        }
        Ok(())
    }

    /// The BIOS's division: the quotient, the rest and how big the quotient
    /// is.
    fn divide(&mut self, b: usize, x: V, by: V) {
        let f = &mut self.f;
        let q = f.add(Op::Bin(Bin::SDiv, x, by));
        let rest = f.add(Op::Bin(Bin::SRem, x, by));
        let zero = f.add(Op::Const(0));
        let less = f.add(Op::Rel(Rel::Slt, q, zero));
        let turned = f.add(Op::Neg(q));
        let size = f.add(Op::Sel(less, turned, q));
        for (r, v) in [(0, q), (1, rest), (3, size)] {
            self.j.write(b, r, v);
        }
    }

    /// The register the instruction at `at` loads.
    fn loads(&self, at: u32, thumb: bool) -> Option<u8> {
        let word = self.w.word(at & !3)?;
        let i = match thumb {
            true => decode_thumb((word >> (8 * (at & 2))) as u16, at),
            false => decode_arm(word, at),
        };
        match i {
            Instr::Load { rd, .. } => Some(rd as u8),
            _ => None,
        }
    }

    fn goto(&mut self, b: usize, k: u32, at: u32) -> Result<(), String> {
        if let Some(&t) = self.of_key.get(&k) {
            self.f.blocks[b].term = Term::Jump(t);
            return Ok(());
        }
        if k >> 25 != 0x0800_0000 >> 25 {
            // Code the game has put in RAM.
            let p = self.f.add(Op::Const(k));
            self.call(b, at, To::Ptr(p))?;
            self.leave(b, at);
            return Ok(());
        }
        if !self.w.sigs.contains_key(&k) {
            // A compare tree's last branch, past every value there is, or one
            // into what discovery took for no code.
            self.f.assumed.insert(match self.w.ctx_at(k).disc.never(k) {
                true => "a branch discovery proved never taken",
                false => "a branch to where discovery has no code",
            });
            self.f.blocks[b].term = Term::Stop;
            return Ok(());
        }
        // Another function's entry: a tail call.
        self.call(b, at, To::Fn(k))?;
        self.leave(b, at);
        Ok(())
    }

    /// After a tail call: back to this function's caller, as the callee
    /// returns there.
    fn leave(&mut self, b: usize, at: u32) {
        let lr = self.f.add(Op::Entry(14));
        self.leave_to(b, lr, at);
    }
    fn leave_to(&mut self, b: usize, to: V, at: u32) {
        // With a stack of its own it has nobody to return to.
        if self.modes.as_ref().is_some_and(|m| m.own) {
            self.f.blocks[b].term = Term::Stop;
            return;
        }
        let gives = self.f.sig.gives.clone();
        let regs = (gives.into_iter().map(var))
            .chain(KEEPS)
            .map(|r| self.reg(b, r))
            .collect();
        self.f.blocks[b].term = Term::Leave(to, regs, at);
    }

    /// A block apart for what `b` does only where `g` is so, and the one that
    /// both go on in.
    fn aside(&mut self, b: usize, g: V, at: u32) -> (Option<usize>, usize) {
        let (t, on) = (self.block(at), self.block(at));
        self.f.blocks[b].term = Term::Br(g, t, on);
        self.f.blocks[t].term = Term::Jump(on);
        self.j.out[t] = self.j.out[b].clone();
        (Some(t), on)
    }

    /// What `v` is by way `t` of where that meets another.
    fn come(&self, v: V, t: usize) -> V {
        let v = self.f.now(v);
        match &self.f.ops[v] {
            Op::Phi(a) => a.iter().find(|x| x.0 == t).map_or(v, |x| x.1),
            _ => v,
        }
    }

    /// Whether two conditions are worked out alike from the same values.
    fn same(&self, a: V, b: V, deep: usize) -> bool {
        let (a, b) = (self.f.now(a), self.f.now(b));
        let (x, y) = (&self.f.ops[a], &self.f.ops[b]);
        let (i, j) = (x.uses(), y.uses());
        let kind = |o: &Op| {
            let mut o = o.clone();
            o.uses_mut().into_iter().for_each(|u| *u = 0);
            o
        };
        a == b
            || deep > 0
                && i.len() == j.len()
                && !matches!(x, Op::Undef(_) | Op::Phi(_) | Op::Call(..) | Op::Load(..))
                && kind(x) == kind(y)
                && i.iter().zip(&j).all(|(a, b)| self.same(*a, *b, deep - 1))
    }

    fn gblock(&mut self, gb: &GBlock) -> Result<(), String> {
        let xs = exits(self.w.ctx_at(gb.key), gb);
        let mut b = self.of_key[&gb.key];
        let mode = self.modes.as_ref().map_or(START, |m| m.at(gb.key));
        self.away = self.modes.as_ref().and_then(|m| m.away(mode));
        let mut map: Vec<V> = Vec::with_capacity(gb.block.insts.len());
        let mut at = gb.key & !1;
        // What this instruction loaded, if more than a byte.
        let mut last = None;
        // Where a conditional one does what it does with memory.
        let mut aside = None;
        let mut way = (0, 0, 0);
        // What was made from such a load: the block before, the one apart and
        // the one after.
        let mut apart: BTreeMap<V, (usize, usize, usize)> = BTreeMap::new();
        // The block apart of the instruction before, and its condition.
        let (mut before, mut open) = (None, None);
        for (i, inst) in gb.block.insts.iter().enumerate() {
            let m = |v: ir::ValueId| map[v.index()];
            let guard = inst.guard.map(m);
            let f = &mut self.f;
            let op = match inst.op {
                ir::Op::Insn(a) => {
                    at = a & !1;
                    (last, before) = (None, open.take());
                    aside = None;
                    Op::Undef(Why::Said("marker"))
                }
                ir::Op::Const(c) | ir::Op::Pool(c) => Op::Const(c),
                ir::Op::Bin(o, x, y) => {
                    let o = match o {
                        BinOp::Add => Bin::Add,
                        BinOp::Sub => Bin::Sub,
                        BinOp::And => Bin::And,
                        BinOp::Or => Bin::Or,
                        BinOp::Xor => Bin::Xor,
                        BinOp::Mul => Bin::Mul,
                    };
                    Op::Bin(o, m(x), m(y))
                }
                ir::Op::Not(x) => Op::Not(m(x)),
                ir::Op::MulLongLo { a, b, .. } => Op::Bin(Bin::Mul, m(a), m(b)),
                ir::Op::MulLongHi { signed, a, b } => {
                    Op::Bin(if signed { Bin::MulHiS } else { Bin::MulHiU }, m(a), m(b))
                }
                ir::Op::Adc { a, b, c } => {
                    let s = f.add(Op::Bin(Bin::Add, m(a), m(b)));
                    Op::Bin(Bin::Add, s, m(c))
                }
                ir::Op::Shift { kind, v, amount } => Op::Bin(shift_bin(kind), m(v), m(amount)),
                ir::Op::Rrx { v, carry_in } => {
                    let one = f.add(Op::Const(1));
                    let x = f.add(Op::Bin(Bin::Shr, m(v), one));
                    let k = f.add(Op::Const(31));
                    let c = f.add(Op::Bin(Bin::Shl, m(carry_in), k));
                    Op::Bin(Bin::Or, x, c)
                }
                ir::Op::Sext { v, bits } => Op::Bits {
                    v: m(v),
                    lo: 0,
                    n: bits as u8,
                    signed: true,
                },
                // A choice is made after both: what was only loaded on one of
                // two ways is joined where they meet.
                ir::Op::Select { c, a, b } | ir::Op::BSelect { c, a, b } => {
                    match apart.get(&m(a)) {
                        Some(&(from, way, on)) => {
                            let v = self.f.add(Op::Phi(vec![(from, m(b)), (way, m(a))]));
                            self.f.blocks[on].phis.push(v);
                            map.push(v);
                            continue;
                        }
                        None => Op::Sel(m(c), m(a), m(b)),
                    }
                }
                ir::Op::BitToWord(x) => Op::Copy(m(x)),
                ir::Op::Bit(x) => Op::Const(x as u32),
                ir::Op::AdcCarry { a, b, c } => Op::Carry(m(a), m(b), m(c)),
                ir::Op::AdcOverflow { a, b, c } => Op::Over(m(a), m(b), m(c)),
                ir::Op::MulCarry { .. } => Op::Undef(Why::Said("carry of a multiply")),
                ir::Op::ShiftCarry {
                    kind,
                    v,
                    amount,
                    carry_in,
                } => Op::ShCarry {
                    kind: kind as u8,
                    v: m(v),
                    amt: m(amount),
                    cin: m(carry_in),
                },
                ir::Op::TestBit { v, n } => Op::Bits {
                    v: m(v),
                    lo: n as u8,
                    n: 1,
                    signed: false,
                },
                ir::Op::IsZero(x) => {
                    let z = f.add(Op::Const(0));
                    Op::Rel(Rel::Eq, m(x), z)
                }
                ir::Op::BNot(x) => Op::LNot(m(x)),
                ir::Op::BBin(o, x, y) => {
                    let o = match o {
                        BitOp::And => Bin::And,
                        BitOp::Or => Bin::Or,
                        BitOp::Xor => Bin::Xor,
                    };
                    Op::Bin(o, m(x), m(y))
                }
                ir::Op::GetReg(Reg(r)) => Op::Copy(self.reg(aside.unwrap_or(b), r as Var)),
                ir::Op::GetFlag(x) => Op::Copy(self.reg(aside.unwrap_or(b), FLAGS + x as Var)),
                ir::Op::SetReg(..) | ir::Op::SetFlag(..) => {
                    let (x, v) = match inst.op {
                        ir::Op::SetReg(Reg(r), v) => (r as Var, m(v)),
                        ir::Op::SetFlag(x, v) => (FLAGS + x as Var, m(v)),
                        _ => unreachable!(),
                    };
                    let v = match guard {
                        Some(g) if aside.is_none() => {
                            let old = self.reg(b, x);
                            self.f.add(Op::Sel(g, v, old))
                        }
                        _ => v,
                    };
                    self.write(aside.unwrap_or(b), x, v);
                    if x == 13 && self.away.is_some() {
                        self.cpu(aside.unwrap_or(b), at, Cpu::SetSp, vec![v]);
                    }
                    if self.banked(x) != x {
                        // Of whom it is its number doesn't say.
                    } else if let Ok(r @ 0..=14) = u8::try_from(x) {
                        let home = Home::Reg(r);
                        let o = Origin {
                            at,
                            join: false,
                            home,
                        };
                        self.f.origin.insert(o, v);
                    }
                    Op::Undef(Why::Said("marker"))
                }
                ir::Op::YieldFlag(..) | ir::Op::Timing(_) => Op::Undef(Why::Said("marker")),
                ir::Op::Load { width: w, addr } => {
                    if let (Some(g), None) = (guard, aside) {
                        let from = b;
                        (aside, b) = self.aside(b, g, at);
                        way = (from, b - 1, b);
                        open = aside.map(|t| (g, t));
                    }
                    let odd = w == Width::Half && self.f.seen.odd.contains(&at);
                    let from = match odd {
                        true => {
                            let even = self.f.add(Op::Const(!1));
                            self.f.add(Op::Bin(Bin::And, m(addr), even))
                        }
                        false => m(addr),
                    };
                    let v = self.eff(aside.unwrap_or(b), at, Op::Load(width(w), from));
                    if aside.is_some() {
                        apart.insert(v, way);
                    }
                    last = (width(w) != W::B && !odd).then_some(v);
                    // The block may not say where it goes: a write to a
                    // register it writes again is dropped.
                    if let Some(r) = self.loads(at, gb.block.thumb) {
                        let home = Home::Reg(r);
                        let o = Origin {
                            at,
                            join: false,
                            home,
                        };
                        self.f.origin.insert(o, v);
                    }
                    map.push(v);
                    continue;
                }
                ir::Op::Store {
                    width: w,
                    addr,
                    value,
                } => {
                    if let (Some(g), None) = (guard, aside) {
                        (aside, b) = self.aside(b, g, at);
                        open = aside.map(|t| (g, t));
                    }
                    let v = self.eff(
                        aside.unwrap_or(b),
                        at,
                        Op::Store(width(w), m(addr), m(value)),
                    );
                    map.push(v);
                    continue;
                }
                ir::Op::Exit(e) => {
                    let x = xs
                        .iter()
                        .find(|x| x.index == i)
                        .ok_or("an exit with no plan")?;
                    let mut one_way = None;
                    let (t, cont) = match guard {
                        // With what it loaded, and no way back from there.
                        Some(_) if aside.is_some() => (aside.take().unwrap(), Some(b)),
                        // `ldmeq fp, {fp, sp, lr}; bxeq lr`: one way too.
                        Some(g)
                            if let Some((h, t)) = before
                                && self.same(g, h, 4) =>
                        {
                            one_way = Some(t);
                            (t, Some(b))
                        }
                        Some(g) => {
                            let t = self.block(x.at);
                            let c = self.block(x.at);
                            self.f.blocks[b].term = Term::Br(g, t, c);
                            // Both start with what this block had.
                            self.j.out[t] = self.j.out[b].clone();
                            self.j.out[c] = self.j.out[b].clone();
                            (t, Some(c))
                        }
                        None => (b, None),
                    };
                    let target = match e {
                        Exit::Jump(v) | Exit::JumpExchange(v) | Exit::ExceptionReturn(v) => {
                            let v = m(v);
                            // `mov pc`: the code there is of the same kind.
                            let same = matches!(e, Exit::Jump(_))
                                && (self.f.seen.tails.contains(&x.at)
                                    || (self.w.ctx_at(x.at))
                                        .table_targets(x.at, gb.block.thumb)
                                        .is_some());
                            let v = one_way.map_or(v, |t| self.come(v, t));
                            Some(match gb.block.thumb {
                                true if same => {
                                    let one = self.f.add(Op::Const(1));
                                    self.f.add(Op::Bin(Bin::Or, v, one))
                                }
                                _ => v,
                            })
                        }
                        _ => None,
                    };
                    if let Plan::Static(k) = x.plan
                        && let Some(w) = waits::back(self.w, x.at, k, gb.block.thumb)
                    {
                        self.eff(t, x.at, Op::Call(To::Wait(w, x.at), vec![]));
                        if let (Wait::Idle, Some(c)) = (w, cont) {
                            self.eff(c, x.at, Op::Call(To::Wait(Wait::Left, x.at), vec![]));
                        }
                    }
                    self.exit(t, x.at, x.plan, target, gb.block.thumb)?;
                    if let Some(t) = one_way {
                        // It no longer goes on where the others do.
                        for p in self.f.blocks[b].phis.clone() {
                            if let Op::Phi(a) = &mut self.f.ops[p] {
                                a.retain(|x| x.0 != t);
                            }
                        }
                    }
                    match cont {
                        Some(c) => b = c,
                        None => return Ok(()),
                    }
                    Op::Undef(Why::Said("marker"))
                }
                // The flags are variables here, the rest the console has.
                ir::Op::GetCpsr => {
                    let mut all = self.cpu(b, at, Cpu::Cpsr, vec![]);
                    for k in 0..4 {
                        let flag = self.reg(b, FLAGS + k);
                        let (one, zero) = (Op::Const(1 << (31 - k)), Op::Const(0));
                        let (one, zero) = (self.f.add(one), self.f.add(zero));
                        let bit = self.f.add(Op::Sel(flag, one, zero));
                        all = self.f.add(Op::Bin(Bin::Or, all, bit));
                    }
                    Op::Copy(all)
                }
                // The flags in it are only there to be put back.
                ir::Op::GetSpsr => {
                    let x = self.cpu(b, at, Cpu::Spsr, vec![]);
                    let flags = self.f.add(Op::Undef(Why::Said(THEIR_FLAGS)));
                    let m = self.f.add(Op::Const(0xf000_0000));
                    let flags = self.f.add(Op::Bin(Bin::And, flags, m));
                    Op::Bin(Bin::Or, x, flags)
                }
                ir::Op::SetCpsr { v, mask } => {
                    if mask.contains(PsrMask::CONTROL) {
                        let modes = self.modes.as_ref().expect("its code was looked at");
                        let (on, all) = modes.goes(gb, v);
                        let away = modes.away(on);
                        let to = match all {
                            Some(c) => self.f.add(Op::Const(c)),
                            None => self.low(m(v)),
                        };
                        self.cpu(b, at, Cpu::SetCpsr, vec![to]);
                        if away != self.away {
                            self.away = away;
                            self.sp(b, at);
                        }
                    }
                    for k in (0..4).filter(|_| mask.contains(PsrMask::FLAGS)) {
                        let bit = Op::Bits {
                            v: m(v),
                            lo: 31 - k as u8,
                            n: 1,
                            signed: false,
                        };
                        let bit = self.f.add(bit);
                        self.write(b, FLAGS + k, bit);
                    }
                    Op::Undef(Why::Said("marker"))
                }
                ir::Op::SetSpsr { v, mask } => {
                    if mask.contains(PsrMask::CONTROL) {
                        let to = self.low(m(v));
                        self.cpu(b, at, Cpu::SetSpsr, vec![to]);
                    }
                    Op::Undef(Why::Said("marker"))
                }
                ir::Op::GetUserReg(_) | ir::Op::SetUserReg(..) => {
                    return Err("uses another mode's registers".into());
                }
            };
            let op = last.and_then(|l| turned(&self.f, &op, l)).unwrap_or(op);
            let of = op.uses().iter().find_map(|a| apart.get(a).copied());
            let v = self.f.add(op);
            apart.extend(of.map(|of| (v, of)));
            map.push(v);
        }
        Err("a block without an end".into())
    }

    /// The low byte of a status.
    fn low(&mut self, v: V) -> V {
        let m = self.f.add(Op::Const(0xff));
        self.f.add(Op::Bin(Bin::And, v, m))
    }

    fn exit(
        &mut self,
        b: usize,
        at: u32,
        plan: Plan,
        target: Option<V>,
        thumb: bool,
    ) -> Result<(), String> {
        match plan {
            Plan::Static(k) | Plan::Rekey(k) => self.goto(b, k, at),
            Plan::Call { target, ret } => {
                self.call(b, at, To::Fn(target))?;
                self.after(b, ret)
            }
            Plan::CallVia { reg, ret, .. } => {
                let p = self.reg(b, reg.index() as Var);
                self.call(b, at, To::Ptr(p))?;
                self.after(b, ret)
            }
            Plan::Dynamic {
                ret: Some(ret),
                target: t,
                ..
            } => {
                let to = match t {
                    Some(k) => To::Fn(k),
                    None => To::Ptr(target.ok_or("a call with no target")?),
                };
                self.call(b, at, to)?;
                self.after(b, ret)
            }
            Plan::Dynamic {
                ret: None,
                target: Some(k),
                ..
            } => self.goto(b, k, at),
            Plan::Dynamic {
                ret: None,
                target: None,
                ..
            } => {
                let v = target.ok_or("a jump with no target")?;
                let ctx = self.w.ctx_at(at);
                if let Some(ts) = ctx.table_targets(at, thumb) {
                    // The jump's value is a word of a table: which index
                    // gives which block is read later (`simp::switches`).
                    let mut cases = Vec::new();
                    for t in ts {
                        let &t2 = self
                            .of_key
                            .get(&t)
                            .ok_or("a table's target outside the function")?;
                        cases.push((t, t2));
                    }
                    if ctx.given_jumps.contains_key(&at) {
                        self.f.assumed.insert(crate::tables::INDEX);
                    }
                    self.f.blocks[b].term = Term::Switch(v, cases, None);
                    return Ok(());
                }
                // Who is jumped to returns where r14 says.
                let own = self.modes.as_ref().is_some_and(|m| m.own);
                let to = match self.f.seen.tails.contains(&at) || own {
                    true => {
                        let lr = self.reg(b, 14);
                        self.call(b, at, To::Ptr(v))?;
                        lr
                    }
                    false => v,
                };
                self.leave_to(b, to, at);
                Ok(())
            }
            Plan::Swi { next } => {
                let n = self.w.ctx_at(at).read_swi(at, thumb);
                self.call(b, at, To::Swi(n))?;
                // The program starts anew.
                if let 0 | 0x26 = n {
                    self.f.blocks[b].term = Term::Stop;
                    return Ok(());
                }
                self.goto(b, next, at)
            }
            Plan::Undefined { .. } => {
                self.f.blocks[b].term = Term::Stop;
                Ok(())
            }
            Plan::Unwind => Err("restores another function's frame".into()),
        }
    }

    fn after(&mut self, b: usize, ret: u32) -> Result<(), String> {
        match self.of_key.get(&ret) {
            Some(&t) => {
                self.f.blocks[b].term = Term::Jump(t);
                Ok(())
            }
            None => {
                self.f.blocks[b].term = Term::Stop;
                Ok(())
            }
        }
    }
}

/// A BIOS call's number, from the code.
pub(crate) trait Swi {
    fn read_swi(&self, at: u32, thumb: bool) -> u8;
}
impl Swi for codegen::func::Ctx<'_> {
    fn read_swi(&self, at: u32, thumb: bool) -> u8 {
        let o = (at - self.base) as usize;
        if thumb { self.rom[o] } else { self.rom[o + 2] }
    }
}

/// The function at `key` as SSA, its stack still memory. `by_hand`: see
/// [`Fun::by_hand`]; `seen`: what it showed the last time.
pub fn build(w: &Game, key: u32, by_hand: bool, seen: &Seen) -> Result<Fun, String> {
    let func = w.blocks.get(&key).ok_or("no such function")?;
    let modes = crate::mode::of(w, key)?;
    let f = Fun {
        key,
        sig: w.sigs[&key].clone(),
        ops: vec![],
        blocks: vec![],
        objs: vec![],
        frame: Some(0),
        at: BTreeMap::new(),
        origin: BTreeMap::new(),
        fired: BTreeMap::new(),
        small: vec![],
        cut: BTreeMap::new(),
        by_hand,
        seen: seen.clone(),
        spoils: BTreeSet::new(),
        saves: BTreeSet::new(),
        assumed: Default::default(),
    };
    let mut b = Builder {
        w,
        f,
        j: Joins::new(0),
        of_key: BTreeMap::new(),
        sps: vec![],
        away: modes.as_ref().and_then(|m| m.away(m.came)),
        modes,
    };
    // A block of its own at the entry, so that no loop comes back to it.
    b.block(key & !1);
    for &k in func.blocks.keys() {
        let n = b.block(k & !1);
        b.of_key.insert(k, n);
    }
    b.f.blocks[0].term = Term::Jump(b.of_key[&key]);
    b.sp(0, key & !1);
    for gb in func.blocks.values() {
        b.gblock(gb)?;
    }
    let Builder { mut f, j, sps, .. } = b;
    let takes: BTreeMap<At, usize> = (f.sig.params.iter().enumerate())
        .map(|(n, p)| (p.at, n))
        .collect();
    let home = |x: Var| match x {
        0..=14 => Some(Home::Reg(x as u8)),
        _ => None,
    };
    j.finish(&mut f, &home, &|x| match x {
        13 => Op::Sp(0),
        _ => match takes.get(&place(x)) {
            Some(&n) => Op::Param(n),
            _ if x >= BANKED => Op::Undef(THEIRS),
            None if matches!(x, 4..=11 | 14) => Op::Entry(x as u8),
            None => Op::Undef(Why::Came(place(x))),
        },
    });
    f.clean();
    // What another mode's r14 was is put on that one's stack and taken back,
    // and is of no use to anyone here.
    let moves = (f.live_blocks().flat_map(|b| &f.blocks[b].effs))
        .filter(|&&e| matches!(f.ops[e], Op::Call(To::Cpu(Cpu::SetSp), _)));
    let pushes: BTreeSet<u32> = moves.filter_map(|e| f.at.get(e).copied()).collect();
    for b in 0..f.blocks.len() {
        let effs = std::mem::take(&mut f.blocks[b].effs);
        let (gone, effs): (Vec<V>, Vec<V>) = effs.into_iter().partition(|&e| match f.ops[e] {
            Op::Store(_, _, v) => f.ops[f.now(v)] == Op::Undef(THEIRS),
            _ => false,
        });
        for e in gone {
            if let Op::Store(_, a, _) = f.ops[e]
                && !theirs(&f, &pushes, e, a)
            {
                return Err("stores another mode's r14 where that one's stack isn't".into());
            }
        }
        f.blocks[b].effs = effs;
    }
    // Through joins: where loops nest, each can be of another and the same.
    let (mut todo, mut seen, mut down) = (sps, BTreeSet::new(), BTreeSet::new());
    while let Some(v) = todo.pop().map(|v| f.now(v)) {
        match &f.ops[v] {
            _ if !seen.insert(v) => {}
            Op::Phi(all) => todo.extend(all.iter().map(|x| x.1)),
            _ => {
                down.insert(crate::frame::sp_of(&f, v, 0));
            }
        }
    }
    f.frame = match down.iter().copied().collect::<Vec<_>>()[..] {
        [] => Some(0),
        [Some(o)] if o <= 0 => Some(-o as u32),
        _ => most(w, &f, &seen),
    };
    Ok(f)
}

/// Whether store `e` to `a` is on the stack of another mode: a `push`, which
/// moves that one's r13, or so far from what is in that.
fn theirs(f: &Fun, pushes: &BTreeSet<u32>, e: V, a: V) -> bool {
    f.at.get(&e).is_some_and(|at| pushes.contains(at))
        || matches!(f.ops[far(f, a)], Op::Call(To::Cpu(Cpu::Sp), _))
}

/// What `v` is a known number away from.
fn far(f: &Fun, v: V) -> V {
    let v = f.now(v);
    if let Op::Bin(Bin::Add | Bin::Sub, x, n) = f.ops[v]
        && let Op::Const(_) = f.ops[f.now(n)]
    {
        return far(f, x);
    }
    v
}

/// The most stack it can have at a call, where an array on it is as long as
/// some number says: `all`, the stack pointers there, are each so far below
/// one that is known. `None`: nobody knows, or it is more than such an array
/// could be.
fn most(w: &Game, f: &Fun, all: &BTreeSet<V>) -> Option<u32> {
    let mut f = f.clone();
    f.clean();
    let f = &f;
    let live = f.live();
    let maybe = crate::simp::maybe_bits(f, &|f, v| w.narrow(f, v));
    // Of what nothing uses no bits are known.
    let up_to = |v: V| live[v].then_some(maybe[v] as i64);
    let deep = |v: V| {
        let (mut v, mut deep) = (f.now(v), 0i64);
        for _ in 0..8 {
            if let Some(o) = crate::frame::sp_of(f, v, 0) {
                return Some(deep - o as i64);
            }
            let Op::Bin(Bin::Add, a, b) = f.ops[v] else {
                return None;
            };
            // The code's `a - x` is `a + !x + 1`.
            deep += match f.ops[b] {
                Op::Const(c) => -(c as i32 as i64),
                Op::Not(x) => up_to(x)? + 1,
                _ => return None,
            };
            v = a;
        }
        None
    };
    let phi = |v: &&V| !matches!(f.ops[**v], Op::Phi(_));
    let all: Option<Vec<i64>> = all.iter().filter(phi).map(|&v| deep(v)).collect();
    let most = all?.into_iter().max()?;
    (0..0x1000).contains(&most).then_some(most as u32)
}
