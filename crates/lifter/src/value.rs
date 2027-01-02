//! The value level: one function as SSA over its whole body, with no
//! registers, flags or (where nothing needs it) stack pointer.
//!
//! Every value is a 32-bit word; a truth value is 0 or 1. Pure values float
//! (they belong to no block and are computed where they are used); loads,
//! stores and calls are *effects*, in order in their block.

use crate::mem::device;
use smallvec::{SmallVec, smallvec};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

pub type V = usize;
pub type B = usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Bin {
    Add,
    Sub,
    Mul,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Sar,
    Ror,
    SDiv,
    UDiv,
    SRem,
    URem,
    MulHiU,
    MulHiS,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Rel {
    Eq,
    Ne,
    Ult,
    Ule,
    Slt,
    Sle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum W {
    B,
    H,
    W,
}

impl W {
    pub fn bytes(self) -> u32 {
        match self {
            W::B => 1,
            W::H => 2,
            W::W => 4,
        }
    }
    pub fn mask(self) -> u32 {
        match self {
            W::B => 0xff,
            W::H => 0xffff,
            W::W => !0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum To {
    Fn(u32),
    Ptr(V),
    Swi(u8),
    /// Not a call in the code: time passes at the branch there.
    Wait(Wait, u32),
    /// Nor this: what it asks of the CPU's status, or does to it.
    Cpu(Cpu),
}

/// What only code that goes from one of the CPU's modes to another has to do
/// with ([`crate::mode`]). A status is its low byte: the mode and what is held
/// back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Cpu {
    Cpsr,
    /// Another mode has its own stack.
    SetCpsr,
    /// That of who was interrupted.
    Spsr,
    SetSpsr,
    /// The console's stack pointer, in the mode it is in.
    Sp,
    SetSp,
}

impl Cpu {
    pub const ALL: [Cpu; 6] = {
        use Cpu::*;
        [Cpsr, SetCpsr, Spsr, SetSpsr, Sp, SetSp]
    };
    /// What a run knows one by, as [`Wait::id`].
    pub fn id(self) -> u32 {
        0x5000_0000 | self as u32
    }
    /// Whether it only asks, so that one whose answer nobody uses is nothing.
    pub fn asks(self) -> bool {
        matches!(self, Cpu::Cpsr | Cpu::Spsr | Cpu::Sp)
    }
}

/// Where a program lets time pass ([`crate::waits`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Wait {
    /// Round again in a loop that only looks.
    Idle,
    /// Out of such a loop.
    Left,
    /// Round again in a loop that may be waiting through what it calls.
    Spin,
}

impl Wait {
    /// What a run knows one by, as it knows a function by its address.
    pub fn id(self, at: u32) -> u32 {
        (self as u32 + 2) << 28 | at
    }
}

/// What a run knows one by that is called through pointer `to`: where there is
/// no memory that is no [`Wait::id`] or any other such number, though made-up
/// pointers can look like one.
pub fn pointed(to: u32) -> u32 {
    match to >> 28 {
        0 => to,
        _ => to | 0xf000_0000,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Const(u32),
    /// The `n`th argument word.
    Param(usize),
    /// Register `n` (r4-r11, lr) as it came.
    Entry(u8),
    /// The stack pointer as it came, plus this.
    Sp(i32),
    /// A value nothing defines, and why.
    Undef(Why),
    Copy(V),
    Not(V),
    Neg(V),
    /// Of a truth value.
    LNot(V),
    Bin(Bin, V, V),
    Rel(Rel, V, V),
    Sel(V, V, V),
    /// Bits `lo..lo+n` of a word, zero- or sign-extended.
    Bits {
        v: V,
        lo: u8,
        n: u8,
        signed: bool,
    },
    /// Carry and overflow of `a + b + c`.
    Carry(V, V, V),
    Over(V, V, V),
    /// Carry out of a shift.
    ShCarry {
        kind: u8,
        v: V,
        amt: V,
        cin: V,
    },
    /// What the CPU's load leaves in the register ([`crate::mem::Mem::register`]).
    Load(W, V),
    Store(W, V, V),
    Call(To, Vec<V>),
    /// The `n`th of what a call gives that gives more than one thing
    /// ([`Sig::gives`]). Nothing else uses what such a call is.
    Nth(V, usize),
    Phi(Vec<(B, V)>),
}

impl Op {
    pub fn is_effect(&self) -> bool {
        matches!(self, Op::Load(..) | Op::Store(..) | Op::Call(..))
    }
    pub fn uses(&self) -> SmallVec<[V; 4]> {
        use Op::*;
        match self {
            Const(_) | Param(_) | Entry(_) | Sp(_) | Undef(_) => smallvec![],
            Copy(a) | Not(a) | Neg(a) | LNot(a) | Load(_, a) | Nth(a, _) => smallvec![*a],
            Bits { v, .. } => smallvec![*v],
            Bin(_, a, b) | Rel(_, a, b) | Store(_, a, b) => smallvec![*a, *b],
            Sel(a, b, c) | Carry(a, b, c) | Over(a, b, c) => smallvec![*a, *b, *c],
            ShCarry { v, amt, cin, .. } => smallvec![*v, *amt, *cin],
            Call(To::Ptr(p), args) => args.iter().chain([p]).copied().collect(),
            Call(_, args) => args.iter().copied().collect(),
            Phi(a) => a.iter().map(|a| a.1).collect(),
        }
    }
    /// Whether `is` holds for any of them.
    pub fn any_use(&self, is: impl Fn(V) -> bool) -> bool {
        use Op::*;
        match self {
            Const(_) | Param(_) | Entry(_) | Sp(_) | Undef(_) => false,
            Copy(a) | Not(a) | Neg(a) | LNot(a) | Load(_, a) | Nth(a, _) => is(*a),
            Bits { v, .. } => is(*v),
            Bin(_, a, b) | Rel(_, a, b) | Store(_, a, b) => is(*a) || is(*b),
            Sel(a, b, c) | Carry(a, b, c) | Over(a, b, c) => is(*a) || is(*b) || is(*c),
            ShCarry { v, amt, cin, .. } => is(*v) || is(*amt) || is(*cin),
            Call(to, args) => matches!(to, To::Ptr(p) if is(*p)) || args.iter().any(|a| is(*a)),
            Phi(a) => a.iter().any(|a| is(a.1)),
        }
    }
    /// The same, in the same order, to be changed.
    pub fn uses_mut(&mut self) -> SmallVec<[&mut V; 4]> {
        use Op::*;
        match self {
            Const(_) | Param(_) | Entry(_) | Sp(_) | Undef(_) => smallvec![],
            Copy(a) | Not(a) | Neg(a) | LNot(a) | Load(_, a) | Nth(a, _) => smallvec![a],
            Bits { v, .. } => smallvec![v],
            Bin(_, a, b) | Rel(_, a, b) | Store(_, a, b) => smallvec![a, b],
            Sel(a, b, c) | Carry(a, b, c) | Over(a, b, c) => smallvec![a, b, c],
            ShCarry { v, amt, cin, .. } => smallvec![v, amt, cin],
            Call(To::Ptr(p), args) => args.iter_mut().chain([p]).collect(),
            Call(_, args) => args.iter_mut().collect(),
            Phi(a) => a.iter_mut().map(|a| &mut a.1).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Term {
    Jump(B),
    Br(V, B, B),
    /// Cases by value, then the rest (`None`: can't happen).
    Switch(V, Vec<(u32, B)>, Option<B>),
    /// Before the stack is resolved: a jump to `V` with these register
    /// values (r0, r1, r4-r11, sp).
    Leave(V, Vec<V>, u32),
    Ret(Vec<V>),
    /// Doesn't come back.
    Stop,
}

impl Term {
    pub fn succs(&self) -> Vec<B> {
        match self {
            Term::Jump(b) => vec![*b],
            Term::Br(_, a, b) => vec![*a, *b],
            Term::Switch(_, c, d) => c.iter().map(|x| x.1).chain(*d).collect(),
            _ => vec![],
        }
    }
    pub fn succs_mut(&mut self) -> Vec<&mut B> {
        match self {
            Term::Jump(b) => vec![b],
            Term::Br(_, a, b) => vec![a, b],
            Term::Switch(_, c, d) => c.iter_mut().map(|x| &mut x.1).chain(d.as_mut()).collect(),
            _ => vec![],
        }
    }
    pub fn uses_mut(&mut self) -> SmallVec<[&mut V; 4]> {
        match self {
            Term::Br(v, ..) | Term::Switch(v, ..) => smallvec![v],
            Term::Leave(v, r, _) => std::iter::once(v).chain(r.iter_mut()).collect(),
            Term::Ret(r) => r.iter_mut().collect(),
            _ => smallvec![],
        }
    }
    pub fn uses(&self) -> SmallVec<[V; 4]> {
        match self {
            Term::Br(v, ..) | Term::Switch(v, ..) => smallvec![*v],
            Term::Leave(v, r, _) => std::iter::once(v).chain(r).copied().collect(),
            Term::Ret(r) => r.iter().copied().collect(),
            _ => smallvec![],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub struct Block {
    pub at: u32,
    pub phis: Vec<V>,
    pub effs: Vec<V>,
    pub term: Term,
    pub dead: bool,
}

/// What is known of an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Where {
    Unknown,
    /// Of something in RAM or the cartridge, or 0.
    OrNone,
    Memory,
}

impl Where {
    /// Of what is made from nothing else.
    fn leaf(o: &Op) -> Where {
        match o {
            Op::Sp(_) | Op::Call(To::Cpu(Cpu::Sp), _) => Where::Memory,
            Op::Const(0) => Where::OrNone,
            Op::Const(c) if matches!(c >> 24, 2 | 3 | 5..0xd) => Where::Memory,
            _ => Where::Unknown,
        }
    }
}

/// A stack object that must stay addressable.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Obj {
    pub off: i32,
    pub size: u32,
    /// Its extent isn't known, only bounded by what else the frame holds.
    pub guess: bool,
}

impl Obj {
    pub fn contains(&self, o: i32) -> bool {
        (self.off..self.off + self.size as i32).contains(&o)
    }
}

/// Where in the machine a function finds something it is given, or leaves
/// something it gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum At {
    Reg(u8),
    /// N, Z, C or V, by number: a truth value.
    Flag(u8),
    /// The word so many above the stack pointer it is called with.
    Stack(u32),
}

impl At {
    /// Where C puts the `n`th argument word.
    pub fn arg(n: usize) -> At {
        match n {
            0..4 => At::Reg(n as u8),
            _ => At::Stack(n as u32 - 4),
        }
    }
    /// The bits there are in such a place.
    pub fn mask(self) -> u32 {
        match self {
            At::Flag(_) => 1,
            _ => !0,
        }
    }
    /// The register, if it is one that a call leaves as it was unless it says
    /// so.
    pub fn saved(self) -> bool {
        matches!(self, At::Reg(4..=11))
    }
}

impl std::fmt::Display for At {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            At::Reg(n) => write!(f, "r{n}"),
            At::Flag(n) => write!(f, "flag_{}", ["n", "z", "c", "v"][*n as usize & 3]),
            At::Stack(n) => write!(f, "s{n}"),
        }
    }
}

/// Why nothing defines a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Why {
    /// It is what its caller had there, and it isn't said to take that.
    Came(At),
    /// It is what the function called there left, and that isn't said to give
    /// it; `None`: one called through a pointer.
    Left(Option<u32>, At),
    /// What this BIOS call left there, and where that is made. Who reads it has
    /// the call give it ([`Seen::bios`]).
    Bios(u8, At, u32),
    /// What this function gives in r0, which is said to give nothing.
    Mute(u32),
    Said(&'static str),
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Why::Came(a) => write!(f, "{a} as it came"),
            Why::Left(Some(k), a) => write!(f, "{a} as 0x{:08x} left it", k & !1),
            Why::Left(None, a) => write!(f, "{a} as a call left it"),
            Why::Bios(n, a, _) => write!(f, "{a} as BIOS call {n:#x} left it"),
            Why::Mute(k) => write!(f, "what 0x{:08x} gives, said to give nothing", k & !1),
            Why::Said(s) => f.write_str(s),
        }
    }
}

/// What a call passes and gives back. Made from C that is r0-r3, then the
/// stack, and r0, or r0 and r1 for 64 bits; code written by hand takes and
/// gives what it likes, and has those after the others
/// ([`crate::odd`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Sig {
    pub name: String,
    pub params: Vec<Par>,
    /// Where it leaves what it gives.
    pub gives: Vec<At>,
    /// Someone said how many it takes (else it is what its code reads).
    pub given: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Par {
    pub name: String,
    pub at: At,
    /// The bits of it the function looks at: all, until its code is known.
    pub bits: u32,
}

impl Sig {
    /// The argument it finds there.
    pub fn takes(&self, at: At) -> Option<usize> {
        self.params.iter().position(|p| p.at == at)
    }
}

impl Par {
    /// Whether the function looks at it.
    pub fn read(&self) -> bool {
        self.bits != 0
    }
}

/// Where in the machine code a value was first put: what a local of a
/// function is known by, whatever the rules make of the function later.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Origin {
    /// The instruction, or for a value that joins several the first of the
    /// block they join at.
    pub at: u32,
    pub join: bool,
    pub home: Home,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Home {
    Reg(u8),
    /// The stack word this far below the stack pointer the function was
    /// called with.
    Stack(u32),
}

impl std::fmt::Display for Origin {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "0x{:08x}-", self.at)?;
        if self.join {
            f.write_str("join-")?;
        }
        match self.home {
            Home::Reg(r) => write!(f, "r{r}"),
            Home::Stack(o) => write!(f, "s{o}"),
        }
    }
}

/// What only a function's values show of its jumps and calls, each by its
/// address: it is built again with them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Seen {
    /// The jumps that are calls through a pointer, whose callee returns to
    /// this function's caller.
    pub tails: BTreeSet<u32>,
    /// The calls through a pointer that always are to one function, and to
    /// which.
    pub known: BTreeMap<u32, u32>,
    /// The BIOS calls that give all they leave in r0-r3, as something reads
    /// more of it than a result in r0, and whether that is r3.
    pub bios: BTreeMap<u32, bool>,
    /// The loads of a half whose address may be odd ([`crate::parity`]), by
    /// what its callers show too.
    pub odd: BTreeSet<u32>,
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub struct Fun {
    pub key: u32,
    pub sig: Sig,
    pub ops: Vec<Op>,
    pub blocks: Vec<Block>,
    pub objs: Vec<Obj>,
    /// How many bytes of stack it has when it calls, or at most has if that is
    /// not always as many.
    pub frame: Option<u32>,
    /// Where an effect came from, for messages.
    pub at: BTreeMap<V, u32>,
    /// Where values were first put in a register or a stack word: what a
    /// fact about a local names.
    pub origin: BTreeMap<Origin, V>,
    /// How often each rule fired.
    pub fired: BTreeMap<&'static str, usize>,
    /// Given sizes of stack objects (by offset) that leave words out, and
    /// what the code shows instead.
    pub small: Vec<(i32, u32, u32)>,
    /// The calls through a pointer that are taken not to pass the last of
    /// what is in the registers, as only some ways set it, and how many that
    /// would be with it.
    pub cut: BTreeMap<u32, usize>,
    /// It counts on registers that C takes to be gone after a call: only
    /// code written by hand does.
    pub by_hand: bool,
    /// What its values showed of where it goes, when it was built before.
    pub seen: Seen,
    /// Registers it doesn't give back to its caller as they were, and isn't
    /// said to give.
    pub spoils: BTreeSet<At>,
    /// Those it puts by on the stack.
    pub saves: BTreeSet<At>,
    /// Facts used that the code alone doesn't prove.
    pub assumed: BTreeSet<&'static str>,
}

impl Fun {
    pub fn add(&mut self, op: Op) -> V {
        self.ops.push(op);
        self.ops.len() - 1
    }
    /// The value that is there now for what was `v`.
    pub fn now(&self, mut v: V) -> V {
        for _ in 0..self.ops.len() {
            match self.ops[v] {
                Op::Copy(x) => v = x,
                _ => break,
            }
        }
        v
    }
    /// The values each origin names, the nearest first: a load, and its low
    /// bits as the register got them, are one variable, whichever of the
    /// two has it.
    pub fn known(&self) -> Vec<(Origin, Vec<V>)> {
        let mut outer: BTreeMap<V, Vec<V>> = BTreeMap::new();
        for v in 0..self.ops.len() {
            if let Some(x) = self.wider(v) {
                outer.entry(x).or_default().push(v);
            }
        }
        let one = |(&o, &v): (&Origin, &V)| {
            let mut r = vec![self.now(v)];
            r.extend(outer.get(&r[0]).into_iter().flatten());
            let mut x = r[0];
            while let Some(y) = self.wider(x) {
                r.push(y);
                x = y;
            }
            (o, r)
        };
        self.origin.iter().map(one).collect()
    }
    /// What `v` is the low bits of.
    fn wider(&self, v: V) -> Option<V> {
        match self.ops[v] {
            Op::Bits { v, lo: 0, .. } => Some(self.now(v)),
            Op::Bin(Bin::And, a, b) if self.konst(b).is_some_and(|m| m & (m + 1) == 0) => {
                Some(self.now(a))
            }
            _ => None,
        }
    }
    /// What each value is known by: where it was made before where it was
    /// joined, and the first place of several.
    pub fn origins(&self) -> BTreeMap<V, Origin> {
        let mut out: BTreeMap<V, Origin> = BTreeMap::new();
        for (&o, &v) in &self.origin {
            let e = out.entry(self.now(v)).or_insert(o);
            if (o.join, o) < (e.join, *e) {
                *e = o;
            }
        }
        out
    }
    pub fn konst(&self, v: V) -> Option<u32> {
        match self.ops[v] {
            Op::Const(c) => Some(c),
            _ => None,
        }
    }
    pub fn live_blocks(&self) -> impl Iterator<Item = B> + '_ {
        (0..self.blocks.len()).filter(|&b| !self.blocks[b].dead)
    }
    pub fn preds(&self) -> Vec<Vec<B>> {
        let mut p = vec![vec![]; self.blocks.len()];
        for b in self.live_blocks() {
            for s in self.blocks[b].term.succs() {
                p[s].push(b);
            }
        }
        p
    }

    /// Follow copies in every operand.
    pub fn resolve(&mut self) {
        let copy = |ops: &[Op], u: &V| matches!(ops[*u], Op::Copy(_));
        // Few are, so look first: this is asked after every rule.
        for v in 0..self.ops.len() {
            if self.ops[v].any_use(|u| copy(&self.ops, &u)) {
                let mut op = self.ops[v].clone();
                for u in op.uses_mut() {
                    *u = self.now(*u);
                }
                self.ops[v] = op;
            }
        }
        for b in 0..self.blocks.len() {
            let mut of = self.blocks[b].term.uses();
            if of.iter().any(|u| copy(&self.ops, u)) {
                of.iter_mut().for_each(|u| *u = self.now(*u));
                let all = self.blocks[b].term.uses_mut().into_iter();
                all.zip(of).for_each(|(u, now)| *u = now);
            }
        }
    }

    /// Replace every use of `from` by `with`.
    pub fn replace(&mut self, from: V, with: V) {
        for (i, op) in self.ops.iter_mut().enumerate() {
            if i == with && !matches!(op, Op::Phi(_)) {
                continue;
            }
            for u in op.uses_mut() {
                if *u == from {
                    *u = with;
                }
            }
        }
        for b in &mut self.blocks {
            for u in b.term.uses_mut() {
                if *u == from {
                    *u = with;
                }
            }
        }
    }

    /// Phis whose arguments are all one value, dead blocks and unused
    /// values, dropped until nothing changes.
    pub fn clean(&mut self) {
        loop {
            self.resolve();
            let mut changed = self.unreachable() | self.nothings() | self.never();
            for b in 0..self.blocks.len() {
                if self.blocks[b].dead {
                    continue;
                }
                let phis = std::mem::take(&mut self.blocks[b].phis);
                let mut kept = Vec::new();
                for p in phis {
                    let Op::Phi(args) = &self.ops[p] else {
                        continue;
                    };
                    let mut one = None;
                    let mut same = true;
                    for &(_, a) in args {
                        if a == p {
                            continue;
                        }
                        match one {
                            None => one = Some(a),
                            Some(o)
                                if o == a
                                    || matches!(
                                        (&self.ops[o], &self.ops[a]),
                                        (Op::Undef(_), Op::Undef(_))
                                    )
                                    || (self.ops[o] == self.ops[a]
                                        && matches!(
                                            self.ops[o],
                                            Op::Const(_) | Op::Sp(_) | Op::Param(_) | Op::Entry(_)
                                        )) => {}
                            _ => same = false,
                        }
                    }
                    if same {
                        self.ops[p] = match one {
                            Some(o) => Op::Copy(o),
                            None => Op::Undef(Why::Said("a loop with no way in")),
                        };
                        changed = true;
                    } else {
                        kept.push(p);
                    }
                }
                self.blocks[b].phis = kept;
            }
            self.resolve();
            changed |= self.dce();
            if !changed {
                break;
            }
        }
    }

    /// Joins that only ever have what nothing set, round a loop or not: they
    /// are the first of it.
    fn nothings(&mut self) -> bool {
        let undef = |v: V| matches!(self.ops[v], Op::Undef(_));
        let joins = self.live_blocks().flat_map(|b| &self.blocks[b].phis);
        let mut all: BTreeSet<V> = joins.copied().collect();
        loop {
            let n = all.len();
            let has = |v: &V| match &self.ops[*v] {
                Op::Phi(a) => a.iter().all(|x| undef(x.1) || all.contains(&x.1)),
                _ => false,
            };
            all = all.iter().copied().filter(has).collect();
            if all.len() == n {
                break;
            }
        }
        let first = |v: V| {
            let (mut todo, mut seen) = (vec![v], BTreeSet::new());
            while let Some(x) = todo.pop() {
                match &self.ops[x] {
                    Op::Undef(_) => return Some(x),
                    Op::Phi(a) if seen.insert(x) => todo.extend(a.iter().rev().map(|x| x.1)),
                    _ => {}
                }
            }
            None
        };
        let of: Vec<(V, Option<V>)> = all.iter().map(|&v| (v, first(v))).collect();
        for (v, u) in of {
            let why = u.map(|u| self.ops[u].clone());
            self.ops[v] = why.unwrap_or(Op::Undef(Why::Said("nothing on any path")));
            if let Some(&at) = u.and_then(|u| self.at.get(&u)) {
                self.at.insert(v, at);
            }
        }
        for b in &mut self.blocks {
            b.phis.retain(|p| !all.contains(p));
        }
        !all.is_empty()
    }

    /// What a loop's variable came with, where only the way out reads it and
    /// the first time round doesn't leave: a register as the caller had it,
    /// for a variable the loop always sets.
    fn never(&mut self) -> bool {
        let mut gone = vec![];
        for b in self.live_blocks() {
            let Term::Br(c, x, y) = self.blocks[b].term else {
                continue;
            };
            let came = |v: V| matches!(self.ops[v], Op::Param(_) | Op::Entry(_));
            let args = |p: V| match &self.ops[p] {
                Op::Phi(a) => &a[..],
                _ => &[],
            };
            for &p in &self.blocks[b].phis {
                for &(from, _) in args(p).iter().filter(|a| came(a.1)) {
                    let first = |v: V| {
                        let v = match self.blocks[b].phis.contains(&v) {
                            true => args(v).iter().find(|a| a.0 == from)?.1,
                            false => v,
                        };
                        self.konst(v)
                    };
                    let Op::Rel(o, l, r) = self.ops[c] else {
                        continue;
                    };
                    let (Some(l), Some(r)) = (first(l), first(r)) else {
                        continue;
                    };
                    let not = if crate::word::eval_rel(o, l, r) { y } else { x };
                    if x != y && self.only_past(p, b, not) {
                        gone.push((p, from));
                    }
                }
            }
        }
        for &(p, from) in &gone {
            let u = self.add(Op::Undef(Why::Said("nothing the function ever reads")));
            if let Op::Phi(a) = &mut self.ops[p] {
                for a in a.iter_mut().filter(|a| a.0 == from) {
                    a.1 = u;
                }
            }
        }
        !gone.is_empty()
    }

    /// Whether `v` is read only past the edge from `b` to `to`.
    fn only_past(&self, v: V, b: usize, to: usize) -> bool {
        let mut seen = vec![false; self.blocks.len()];
        let mut work = vec![0];
        while let Some(n) = work.pop() {
            if !std::mem::replace(&mut seen[n], true) {
                let out = self.blocks[n].term.succs();
                work.extend(out.into_iter().filter(|&s| (n, s) != (b, to)));
            }
        }
        // What is made of it may be read where it is made or anywhere after.
        let live = self.live();
        let mut of = BTreeSet::from([v]);
        loop {
            let n = of.len();
            for u in (0..self.ops.len()).filter(|&u| live[u]) {
                let pure = !self.ops[u].is_effect() && !matches!(self.ops[u], Op::Phi(_));
                if pure && self.ops[u].uses().iter().any(|x| of.contains(x)) {
                    of.insert(u);
                }
            }
            if of.len() == n {
                break;
            }
        }
        self.live_blocks().all(|n| {
            let bl = &self.blocks[n];
            let joins = bl.phis.iter().all(|&p| match &self.ops[p] {
                Op::Phi(a) => a
                    .iter()
                    .all(|a| !of.contains(&a.1) || !seen[a.0] || (a.0, n) == (b, to)),
                _ => true,
            });
            let effs = bl.effs.iter().filter(|&&e| live[e]);
            let reads = effs.flat_map(|&e| self.ops[e].uses());
            joins && (!seen[n] || !reads.chain(bl.term.uses()).any(|x| of.contains(&x)))
        })
    }

    fn unreachable(&mut self) -> bool {
        let mut seen = vec![false; self.blocks.len()];
        let mut work = vec![0];
        while let Some(b) = work.pop() {
            if !std::mem::replace(&mut seen[b], true) {
                work.extend(self.blocks[b].term.succs());
            }
        }
        let mut changed = false;
        for (b, s) in seen.iter().enumerate() {
            if !s && !self.blocks[b].dead {
                self.blocks[b].dead = true;
                changed = true;
            }
        }
        // Phi arguments follow the edges that are left.
        let preds = self.preds();
        for b in 0..self.blocks.len() {
            if self.blocks[b].dead {
                continue;
            }
            for &p in &self.blocks[b].phis.clone() {
                if let Op::Phi(args) = &mut self.ops[p] {
                    let n = args.len();
                    args.retain(|(f, _)| preds[b].contains(f));
                    changed |= args.len() != n;
                }
            }
        }
        changed
    }

    /// The values something needs.
    pub fn live(&self) -> Vec<bool> {
        let mut live = vec![false; self.ops.len()];
        let mut work: Vec<V> = Vec::new();
        for b in self.live_blocks() {
            let bl = &self.blocks[b];
            work.extend(bl.term.uses());
            work.extend(bl.effs.iter().copied().filter(|&e| match &self.ops[e] {
                Op::Call(To::Cpu(c), _) => !c.asks(),
                Op::Store(..) | Op::Call(..) => true,
                _ => self.stays(e),
            }));
        }
        while let Some(v) = work.pop() {
            if !std::mem::replace(&mut live[v], true) {
                work.extend(self.ops[v].uses());
            }
        }
        live
    }

    /// A load that stays even if unused: no compiler writes one but for what
    /// it does to a device, and only of memory it is known to do nothing.
    fn stays(&self, e: V) -> bool {
        let Op::Load(_, a) = self.ops[e] else {
            return false;
        };
        let all = || self.in_memory(a, &|_, _| Where::Unknown);
        self.io_load(e) || self.by_itself(a, 8).unwrap_or_else(all) == Where::Unknown
    }

    /// Whether `a` is surely an address in RAM or the cartridge; `too`: what
    /// else is known to be one, which is asked once of each value.
    pub fn in_memory(&self, a: V, too: &dyn Fn(V, &Op) -> Where) -> Where {
        let (mut all, mut i) = (vec![a], 0);
        let mut known: BTreeMap<V, Where> = BTreeMap::new();
        while let Some(&v) = all.get(i) {
            i += 1;
            let is = known.entry(v).or_insert_with(|| too(v, &self.ops[v]));
            if *is > Where::Unknown {
                continue;
            }
            let of = match &self.ops[v] {
                Op::Bin(Bin::Add | Bin::Sub, ..) | Op::Copy(_) | Op::Sel(..) | Op::Phi(_) => {
                    self.ops[v].uses()
                }
                _ => continue,
            };
            let new: BTreeSet<V> = of.into_iter().filter(|u| !all.contains(u)).collect();
            all.extend(new);
        }
        // Each is until something it is made from isn't.
        let mut is: BTreeMap<V, Where> = all.iter().map(|&v| (v, Where::Memory)).collect();
        loop {
            let mut again = false;
            for &v in all.iter().rev() {
                // So far from nothing is no device either.
                let by = |p: V, n: V| match is[&p] {
                    Where::OrNone if self.konst(n).is_none() => Where::Unknown,
                    p => p,
                };
                let now = match &self.ops[v] {
                    _ if known[&v] > Where::Unknown => known[&v],
                    Op::Bin(Bin::Add, a, b) => by(*a, *b).max(by(*b, *a)),
                    Op::Bin(Bin::Sub, a, b) => by(*a, *b),
                    Op::Copy(a) => is[a],
                    Op::Sel(_, a, b) => is[a].min(is[b]),
                    Op::Phi(from) => {
                        let all = from.iter().map(|x| is[&x.1]);
                        all.min().unwrap_or(Where::Unknown)
                    }
                    o => Where::leaf(o),
                };
                again |= is.insert(v, now) != Some(now);
            }
            if !again {
                return is[&a];
            }
        }
    }

    /// What [`Fun::in_memory`] says of `a` where nothing else is known, if it
    /// is made in few steps and by no loop: asked of every load after every
    /// rule.
    pub(crate) fn by_itself(&self, a: V, left: u8) -> Option<Where> {
        let left = left.checked_sub(1)?;
        let is = |v: V| self.by_itself(v, left);
        let by = |p: V, n: V| {
            Some(match is(p)? {
                Where::OrNone if self.konst(n).is_none() => Where::Unknown,
                p => p,
            })
        };
        Some(match &self.ops[a] {
            Op::Phi(_) => return None,
            Op::Bin(Bin::Add, a, b) => by(*a, *b)?.max(by(*b, *a)?),
            Op::Bin(Bin::Sub, a, b) => by(*a, *b)?,
            Op::Copy(a) => is(*a)?,
            Op::Sel(_, a, b) => is(*a)?.min(is(*b)?),
            o => Where::leaf(o),
        })
    }

    /// The table in the cartridge that the word `v` is loaded from by an
    /// index.
    pub fn table_of(&self, v: V) -> Option<u32> {
        let Op::Load(W::W, a) = self.ops[v] else {
            return None;
        };
        let Op::Bin(Bin::Add, a, b) = self.ops[a] else {
            return None;
        };
        let at = self.konst(a).or_else(|| self.konst(b))?;
        (at >> 25 == 4).then_some(at)
    }

    /// The object that stack address `o` is past the end of, where no other
    /// lies above it.
    pub fn past(&self, o: i32) -> Option<usize> {
        let i = (0..self.objs.len()).max_by_key(|&i| self.objs[i].off)?;
        let b = &self.objs[i];
        (b.off + b.size as i32 <= o && o < 0).then_some(i)
    }

    /// A load of a device's register, or from so far of one.
    pub fn io_load(&self, e: V) -> bool {
        let Op::Load(w, a) = self.ops[e] else {
            return false;
        };
        let (mut work, mut seen) = (vec![a], BTreeSet::new());
        while let Some(v) = work.pop() {
            match &self.ops[v] {
                Op::Const(c) if device(*c, w) => return true,
                Op::Bin(Bin::Add | Bin::Sub, a, b) | Op::Sel(_, a, b) => work.extend([*a, *b]),
                Op::Copy(a) => work.push(*a),
                // Round a loop, say.
                Op::Phi(from) if seen.insert(v) => work.extend(from.iter().map(|f| f.1)),
                _ => {}
            }
        }
        false
    }

    pub fn dce(&mut self) -> bool {
        let live = self.live();
        let mut changed = false;
        for b in 0..self.blocks.len() {
            let bl = &mut self.blocks[b];
            let n = bl.effs.len() + bl.phis.len();
            bl.effs.retain(|&e| live[e]);
            bl.phis.retain(|&e| live[e]);
            changed |= n != bl.effs.len() + bl.phis.len();
        }
        changed
    }

    /// Where each phi and effect is.
    pub fn home(&self) -> BTreeMap<V, B> {
        let mut h = BTreeMap::new();
        for b in self.live_blocks() {
            for &v in self.blocks[b].phis.iter().chain(&self.blocks[b].effs) {
                h.insert(v, b);
            }
        }
        h
    }

    /// The function as text. One value a line, each named once; only what
    /// is used.
    pub fn text(&self, name: &dyn Fn(u32) -> Option<String>) -> String {
        let live = self.live();
        let mut s = String::new();
        let nm = |c: u32| name(c).map(|n| format!(" ({n})")).unwrap_or_default();
        let r = |v: V| match &self.ops[v] {
            Op::Const(c) if *c < 10 => format!("{c}"),
            Op::Const(c) => format!("{c:#x}{}", nm(*c)),
            Op::Param(n) => self
                .sig
                .params
                .get(*n)
                .map_or(format!("arg{n}"), |p| p.name.clone()),
            Op::Sp(o) => format!("&stack[{o}]"),
            Op::Entry(n) => format!("entry_r{n}"),
            Op::Undef(w) => format!("undefined<{w}>"),
            _ => format!("v{v}"),
        };
        let rs = |vs: &[V]| vs.iter().map(|&v| r(v)).collect::<Vec<_>>().join(", ");
        let show = |v: V| -> String {
            let l = |x: &dyn std::fmt::Debug| format!("{x:?}").to_lowercase();
            match &self.ops[v] {
                Op::Not(a) => format!("not {}", r(*a)),
                Op::Neg(a) => format!("neg {}", r(*a)),
                Op::LNot(a) => format!("lnot {}", r(*a)),
                Op::Bin(o, a, b) => format!("{} {}, {}", l(o), r(*a), r(*b)),
                Op::Rel(o, a, b) => format!("{} {}, {}", l(o), r(*a), r(*b)),
                Op::Sel(c, a, b) => format!("select {}, {}, {}", r(*c), r(*a), r(*b)),
                Op::Bits { v, lo, n, signed } => {
                    format!(
                        "{}bits {}[{lo}..{}]",
                        if *signed { "s" } else { "u" },
                        r(*v),
                        lo + n
                    )
                }
                Op::Load(w, a) => format!("load{} [{}]", w.bytes() * 8, r(*a)),
                Op::Store(w, a, x) => format!("store{} [{}], {}", w.bytes() * 8, r(*a), r(*x)),
                Op::Call(To::Fn(k), a) => format!(
                    "call {}({})",
                    name(*k).unwrap_or(format!("f_{k:08x}")),
                    rs(a)
                ),
                Op::Call(To::Ptr(p), a) => format!("call *{}({})", r(*p), rs(a)),
                Op::Call(To::Swi(n), a) => format!("bios {n:#x}({})", rs(a)),
                Op::Call(To::Wait(w, at), _) => format!("{w:?} at {at:#x}"),
                Op::Call(To::Cpu(c), a) => format!("{c:?}({})", rs(a)),
                Op::Phi(a) => {
                    let a: Vec<String> =
                        a.iter().map(|(b, v)| format!("b{b}: {}", r(*v))).collect();
                    format!("phi [{}]", a.join(", "))
                }
                o => format!("{o:?}"),
            }
        };
        let ps: Vec<String> = self.sig.params.iter().map(|p| p.name.clone()).collect();
        let _ = writeln!(
            s,
            "fn {}({}) -> {}",
            self.sig.name,
            ps.join(", "),
            match &self.sig.gives[..] {
                [] => "nothing".into(),
                all => all.iter().map(At::to_string).collect::<Vec<_>>().join(", "),
            }
        );
        for o in &self.objs {
            let _ = writeln!(
                s,
                "  stack object at {}: {} bytes{}",
                o.off,
                o.size,
                if o.guess { " (size guessed)" } else { "" }
            );
        }
        let mut done = vec![false; self.ops.len()];
        for b in self.live_blocks() {
            let bl = &self.blocks[b];
            let _ = writeln!(s, "b{b}:");
            for &p in &bl.phis {
                done[p] = true;
                let _ = writeln!(s, "  v{p} = {}", show(p));
            }
            // A pure value prints before the first line that needs it.
            let mut pure = |v: V, s: &mut String| {
                let mut stack = vec![(v, false)];
                while let Some((v, post)) = stack.pop() {
                    let leaf = matches!(
                        self.ops[v],
                        Op::Const(_)
                            | Op::Param(_)
                            | Op::Sp(_)
                            | Op::Entry(_)
                            | Op::Undef(_)
                            | Op::Phi(_)
                    );
                    if leaf || self.ops[v].is_effect() || done[v] || !live[v] {
                        continue;
                    }
                    if post {
                        done[v] = true;
                        let _ = writeln!(s, "  v{v} = {}", show(v));
                    } else {
                        stack.push((v, true));
                        stack.extend(self.ops[v].uses().into_iter().map(|u| (u, false)));
                    }
                }
            };
            for &e in &bl.effs {
                for u in self.ops[e].uses() {
                    pure(u, &mut s);
                }
                let used = !matches!(self.ops[e], Op::Store(..));
                let _ = writeln!(
                    s,
                    "  {}{}",
                    if used {
                        format!("v{e} = ")
                    } else {
                        String::new()
                    },
                    show(e)
                );
            }
            for u in bl.term.uses() {
                pure(u, &mut s);
            }
            // A value a later block's phi takes from here.
            for t in bl.term.succs() {
                for &p in &self.blocks[t].phis {
                    if let Op::Phi(a) = &self.ops[p] {
                        for &(f, v) in a {
                            if f == b {
                                pure(v, &mut s);
                            }
                        }
                    }
                }
            }
            let _ = match &bl.term {
                Term::Jump(t) => writeln!(s, "  goto b{t}"),
                Term::Br(c, a, z) => writeln!(s, "  if {} goto b{a} else b{z}", r(*c)),
                Term::Switch(v, c, d) => {
                    let c: Vec<String> = c.iter().map(|(k, b)| format!("{k}: b{b}")).collect();
                    writeln!(
                        s,
                        "  switch {} [{}{}]",
                        r(*v),
                        c.join(", "),
                        d.map(|d| format!(", else b{d}")).unwrap_or_default()
                    )
                }
                Term::Leave(v, ..) => writeln!(s, "  leave to {}", r(*v)),
                Term::Ret(v) => writeln!(s, "  return {}", rs(v)),
                Term::Stop => writeln!(s, "  stop"),
            };
        }
        s
    }
}
