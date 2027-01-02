//! From the per-block IR to whole-function SSA ([`crate::value`]).

use crate::facts::{Home, Origin};
use crate::game::Game;
use crate::value::{Bin, Block, Fun, Op, Rel, Term, To, V, W, Wait};
use crate::waits;
use crate::word::{bios_divides, bios_takes};
use analysis::ir::{self, BinOp, BitOp, Exit};
use armv4t::decode::{Instr, decode_arm, decode_thumb};
use armv4t::sem::{Reg, ShiftType, Width};
use codegen::func::{GBlock, Plan, exits};
use std::collections::{BTreeMap, BTreeSet};

/// What nothing defines where a register is used that the function isn't said
/// to take.
pub const UNPASSED: &str = "a register its prototype doesn't pass";

/// What nothing defines where a call's result is used that is said to give
/// none. [`Fun::at`] has the function called.
pub const MUTE: &str = "what a call gives that is said to give nothing";

/// What nothing defines where a register is used that C takes to be gone.
pub const GONE: &str = "left by a call";

/// A variable while building: r0-r14, then N, Z, C, V; or a stack slot.
pub type Var = i32;
const FLAGS: Var = 16;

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
            .or_insert_with(|| f.add(Op::Undef("unresolved")));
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
/// multiple is in [`Op::Load`]: `op`, of the instruction that loaded `l`, if it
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

struct Builder<'a> {
    w: &'a Game,
    f: Fun,
    j: Joins,
    of_key: BTreeMap<u32, usize>,
    /// The stack pointer at each call.
    sps: Vec<V>,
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
    fn reg(&mut self, b: usize, r: Var) -> V {
        self.j.read(&mut self.f, b, r)
    }
    fn eff(&mut self, b: usize, at: u32, op: Op) -> V {
        let v = self.f.add(op);
        self.f.blocks[b].effs.push(v);
        self.f.at.insert(v, at);
        v
    }

    fn call(&mut self, b: usize, at: u32, to: To) -> Result<(), String> {
        let (n, ret) = match &to {
            To::Fn(k) => {
                let s = self
                    .w
                    .sigs
                    .get(k)
                    .ok_or_else(|| format!("calls {k:#x}, no function"))?;
                (s.params.len(), s.ret)
            }
            // What a pointer call passes is worked out once the stack is
            // (`frame::trailing`): all four until then.
            To::Ptr(_) => (4, 1),
            To::Wait(..) => unreachable!("a wait is made where its branch is"),
            To::Swi(n) => {
                if let Some((a, by)) = bios_divides(*n) {
                    let (a, by) = (self.reg(b, a as Var), self.reg(b, by as Var));
                    self.divide(b, a, by);
                    return Ok(());
                }
                let (n, gives) = bios_takes(*n).ok_or_else(|| format!("BIOS call {n:#x}"))?;
                (n, gives as u8)
            }
        };
        let mut args = Vec::new();
        for i in 0..n.min(4) {
            args.push(self.reg(b, i as Var));
        }
        for i in 4..n {
            let sp = self.reg(b, 13);
            let o = self.f.add(Op::Const(4 * (i as u32 - 4)));
            let a = self.f.add(Op::Bin(Bin::Add, sp, o));
            args.push(self.eff(b, at, Op::Load(W::W, a)));
        }
        let sp = self.reg(b, 13);
        self.sps.push(sp);
        let swi = matches!(to, To::Swi(_));
        let mute = match to {
            To::Fn(k) => self.w.returns(k).map(|_| k),
            _ => None,
        };
        let (kept, result) = match to {
            To::Fn(k) if self.f.by_hand => (self.w.kept(k), self.w.result(k)),
            To::Fn(k) => (vec![], self.w.result(k)),
            _ => (vec![], 0),
        };
        let c = self.eff(b, at, Op::Call(to, args));
        let gone = self.f.add(Op::Undef(GONE));
        if ret >= 1 && result > 0 {
            // Another than r0, which is as it was.
        } else if ret >= 1 {
            let home = Home::Reg(0);
            let o = Origin {
                at,
                join: false,
                home,
            };
            self.f.origin.insert(o, c);
            self.j.write(b, 0, c);
        } else if let Some(k) = mute {
            let gone = self.f.add(Op::Undef(MUTE));
            self.f.at.insert(gone, k);
            self.j.write(b, 0, gone);
        } else if !kept.contains(&0) {
            self.j.write(b, 0, gone);
        }
        let hi = if ret == 2 {
            self.f.add(Op::Hi(c))
        } else {
            gone
        };
        if ret == 2 || !kept.contains(&1) {
            self.j.write(b, 1, hi);
        }
        for r in [2, 3, 12, 14, FLAGS, FLAGS + 1, FLAGS + 2, FLAGS + 3] {
            if swi && (r == 2 || r == 12 || r == 14) {
                continue;
            }
            if !kept.contains(&(r as usize)) {
                self.j.write(b, r, gone);
            }
        }
        if ret >= 1 && result > 0 {
            self.j.write(b, result as Var, c);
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
            self.leave(b);
            return Ok(());
        }
        if !self.w.sigs.contains_key(&k) {
            // A compare tree's last branch, past every value there is, or one
            // into what discovery took for no code.
            self.f.assumed.insert(match self.w.ctx.disc.never(k) {
                true => "a branch discovery proved never taken",
                false => "a branch to where discovery has no code",
            });
            self.f.blocks[b].term = Term::Stop;
            return Ok(());
        }
        // Another function's entry: a tail call.
        self.call(b, at, To::Fn(k))?;
        self.leave(b);
        Ok(())
    }

    /// After a tail call: back to this function's caller, as the callee
    /// returns there.
    fn leave(&mut self, b: usize) {
        let lr = self.f.add(Op::Entry(14));
        self.leave_to(b, lr);
    }
    fn leave_to(&mut self, b: usize, to: V) {
        let first = self.w.result(self.f.key) as Var;
        let regs = [first, 1, 4, 5, 6, 7, 8, 9, 10, 11, 13]
            .iter()
            .map(|&r| self.reg(b, r))
            .collect();
        self.f.blocks[b].term = Term::Leave(to, regs);
    }

    fn gblock(&mut self, gb: &GBlock) -> Result<(), String> {
        let xs = exits(self.w.ctx, gb);
        let mut b = self.of_key[&gb.key];
        let mut map: Vec<V> = Vec::with_capacity(gb.block.insts.len());
        let mut at = gb.key & !1;
        // What this instruction loaded, if more than a byte.
        let mut last = None;
        for (i, inst) in gb.block.insts.iter().enumerate() {
            let m = |v: ir::ValueId| map[v.index()];
            let guard = inst.guard.map(m);
            let f = &mut self.f;
            let op = match inst.op {
                ir::Op::Insn(a) => {
                    at = a & !1;
                    last = None;
                    Op::Undef("marker")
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
                ir::Op::Select { c, a, b } | ir::Op::BSelect { c, a, b } => {
                    Op::Sel(m(c), m(a), m(b))
                }
                ir::Op::BitToWord(x) => Op::Copy(m(x)),
                ir::Op::Bit(x) => Op::Const(x as u32),
                ir::Op::AdcCarry { a, b, c } => Op::Carry(m(a), m(b), m(c)),
                ir::Op::AdcOverflow { a, b, c } => Op::Over(m(a), m(b), m(c)),
                ir::Op::MulCarry { .. } => Op::Undef("carry of a multiply"),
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
                ir::Op::GetReg(Reg(r)) => Op::Copy(self.reg(b, r as Var)),
                ir::Op::GetFlag(x) => Op::Copy(self.reg(b, FLAGS + x as Var)),
                ir::Op::SetReg(..) | ir::Op::SetFlag(..) => {
                    let (x, v) = match inst.op {
                        ir::Op::SetReg(Reg(r), v) => (r as Var, m(v)),
                        ir::Op::SetFlag(x, v) => (FLAGS + x as Var, m(v)),
                        _ => unreachable!(),
                    };
                    let v = match guard {
                        Some(g) => {
                            let old = self.reg(b, x);
                            self.f.add(Op::Sel(g, v, old))
                        }
                        None => v,
                    };
                    self.j.write(b, x, v);
                    if let Ok(r @ 0..=14) = u8::try_from(x) {
                        let home = Home::Reg(r);
                        let o = Origin {
                            at,
                            join: false,
                            home,
                        };
                        self.f.origin.insert(o, v);
                    }
                    Op::Undef("marker")
                }
                ir::Op::YieldFlag(..) | ir::Op::Timing(_) => Op::Undef("marker"),
                ir::Op::Load { width: w, addr } => {
                    if guard.is_some() {
                        return Err("a conditional load (ARM code)".into());
                    }
                    let v = self.eff(b, at, Op::Load(width(w), m(addr)));
                    last = (width(w) != W::B).then_some(v);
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
                    if guard.is_some() {
                        return Err("a conditional store (ARM code)".into());
                    }
                    let v = self.eff(b, at, Op::Store(width(w), m(addr), m(value)));
                    map.push(v);
                    continue;
                }
                ir::Op::Exit(e) => {
                    let x = xs
                        .iter()
                        .find(|x| x.index == i)
                        .ok_or("an exit with no plan")?;
                    let (t, cont) = match guard {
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
                            Some(m(v))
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
                    match cont {
                        Some(c) => b = c,
                        None => return Ok(()),
                    }
                    Op::Undef("marker")
                }
                ir::Op::GetUserReg(_)
                | ir::Op::SetUserReg(..)
                | ir::Op::GetCpsr
                | ir::Op::GetSpsr
                | ir::Op::SetCpsr { .. }
                | ir::Op::SetSpsr { .. } => {
                    return Err("reads or writes the CPU's mode".into());
                }
            };
            let op = last.and_then(|l| turned(&self.f, &op, l)).unwrap_or(op);
            let v = self.f.add(op);
            map.push(v);
        }
        Err("a block without an end".into())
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
                if let Some(ts) = self.w.ctx.table_targets(at, thumb) {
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
                    self.f.blocks[b].term = Term::Switch(v, cases, None);
                    return Ok(());
                }
                self.leave_to(b, v);
                Ok(())
            }
            Plan::Swi { next } => {
                let n = self.w.ctx.read_swi(at, thumb);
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
/// [`Fun::by_hand`].
pub fn build(w: &Game, key: u32, by_hand: bool) -> Result<Fun, String> {
    let func = w.blocks.get(&key).ok_or("no such function")?;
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
        assumed: Default::default(),
    };
    let mut b = Builder {
        w,
        f,
        j: Joins::new(0),
        of_key: BTreeMap::new(),
        sps: vec![],
    };
    // A block of its own at the entry, so that no loop comes back to it.
    b.block(key & !1);
    for &k in func.blocks.keys() {
        let n = b.block(k & !1);
        b.of_key.insert(k, n);
    }
    b.f.blocks[0].term = Term::Jump(b.of_key[&key]);
    for gb in func.blocks.values() {
        b.gblock(gb)?;
    }
    let Builder { mut f, j, sps, .. } = b;
    let n = f.sig.params.len() as Var;
    let home = |x: Var| match x {
        0..=14 => Some(Home::Reg(x as u8)),
        _ => None,
    };
    j.finish(&mut f, &home, &|x| match x {
        0..=3 if x >= n => Op::Undef(UNPASSED),
        0..=3 => Op::Param(x as usize),
        13 => Op::Sp(0),
        4..=14 => Op::Entry(x as u8),
        _ => Op::Undef("a flag as it came"),
    });
    f.clean();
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
    f.frame = match down.into_iter().collect::<Vec<_>>()[..] {
        [] => Some(0),
        [Some(o)] if o <= 0 => Some(-o as u32),
        _ => None,
    };
    Ok(f)
}
