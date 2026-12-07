//! The lift's repeated pure regions: a clone count over every printed
//! function's blocks (readable/lift-clone-count;
//! `docs/native-port-design.md`, "LLM rewrites that add helpers and change
//! signatures", Shared helpers). They are the candidates an LLM pass names
//! as helpers, and the patterns the lifter's helpers match.
//!
//! A region is maximal and pure:
//!
//! - an **expression tree**: in one block's SSA, a value made only of pure
//!   ops and unguarded loads, used by something that isn't (a register or
//!   flag write, a store, an exit, a guard), taken back through its
//!   operands as far as they are pure ops or loads. A load joins a tree
//!   only when no store (or PSR or user-bank write) lies between it and
//!   where the tree's value is used, so the region only loads and
//!   computes;
//! - a **diamond**: a block that leaves on a guard to one arm and else
//!   goes on to the other (its own rest, or the block after), the two
//!   arms each only loading and computing, both writing the same one
//!   register the lift keeps and meeting at the same block
//!   ([`diamonds`]). Katam's `TaskGetStructPtr` is one: the task's
//!   `structOffset` as IWRAM bytes or, with `flags & 0x10`, EWRAM words.
//!   Each is counted again with the head's values that two of its parts
//!   share as inputs (its core), so the lookup of a task passed in and of
//!   `gCurTask` loaded in place are one form.
//!
//! The IR's own spellings are folded so that one source shape is one
//! form: `adc` with a constant carry in as an add or a compare (`sub`),
//! chains of constant adds as one, a load's rotate for a misaligned
//! address left out, `!!b` as `b`, a commutative op's constant on its
//! right. Flag writes, dead writes (the printer's) and a skipped
//! instruction's time use no value.
//!
//! Each region is normalised ([`Form`]): its inputs (the registers and
//! values it reads from outside) numbered by role, `a0`, `a1`, … in the
//! order the region first reads them, and its constants kept. Regions of
//! one form are listed by occurrences times size (its ops, constants left
//! out), with the functions they are in and each site's first guest
//! instruction (what a `[[helper]]`'s `like` names).

use crate::func::GBlock;
use analysis::ir::{BinOp, BitOp, Exit, Inst, Op, ValueId};
use armv4t::sem::prim::MulKind;
use armv4t::sem::{Reg, ShiftType, Width};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;

/// Regions smaller than this many ops aren't counted: one op is no helper.
pub const MIN_SIZE: usize = 2;

/// The most values a region's text visits (a value used twice is visited
/// twice: the text is a tree) before the region is left out. A DAG of
/// values each used twice, as an unrolled division's 32 rounds of
/// `adcs`/`adc` are, would otherwise print as 2^32 nodes; a region this
/// big is no helper candidate.
pub const MAX_VISITS: usize = 4096;

/// A region's normal form and its size.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Form {
    /// The text: `add(lsl(ld16(add(a0, 0x6)), 0x2), 0x2000000)`.
    pub text: String,
    /// Its ops, constants and inputs left out.
    pub size: usize,
}

/// Where one region is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Site {
    /// The code context's index (0 the ROM, then each IWRAM copy).
    pub code: usize,
    /// The function's key.
    pub func: u32,
    /// The guest address of the region's first instruction.
    pub at: u32,
}

/// One repeated form and its sites, distinct by address.
#[derive(Clone, Debug)]
pub struct Clone {
    pub form: Form,
    pub sites: Vec<Site>,
}

impl Clone {
    /// Occurrences times size: the list's order.
    pub fn score(&self) -> usize {
        self.sites.len() * self.form.size
    }

    /// The functions it is in, in key order.
    pub fn funcs(&self) -> BTreeSet<(usize, u32)> {
        self.sites.iter().map(|s| (s.code, s.func)).collect()
    }
}

/// Counts regions as blocks are added ([`Count::block`]), then lists the
/// repeated ones ([`Count::finish`]).
#[derive(Default)]
pub struct Count {
    /// By form's text: its size (the largest seen: a value two parts
    /// share counts once) and its sites.
    forms: HashMap<String, (usize, BTreeSet<Site>)>,
}

impl Count {
    /// Add one printed function's blocks, with its dead writes by block
    /// key (a write the lift leaves out uses nothing): its expression
    /// trees and diamonds.
    pub fn func(
        &mut self,
        code: usize,
        func: u32,
        blocks: &BTreeMap<u32, GBlock>,
        dead: &BTreeMap<u32, Vec<bool>>,
    ) {
        let none = Vec::new();
        let dead_of = |b: &GBlock| {
            dead.get(&b.key)
                .filter(|d| d.len() == b.block.insts.len())
                .map_or(&none[..], |d| &d[..])
        };
        for b in blocks.values() {
            for (form, at) in trees(&b.block.insts, dead_of(b)) {
                self.add(form, Site { code, func, at });
            }
        }
        for (form, at) in diamonds(blocks, dead_of) {
            self.add(form, Site { code, func, at });
        }
    }

    fn add(&mut self, form: Form, site: Site) {
        if form.size >= MIN_SIZE {
            let e = self.forms.entry(form.text).or_default();
            e.0 = e.0.max(form.size);
            e.1.insert(site);
        }
    }

    /// The forms seen at two sites or more, by score, then text.
    pub fn finish(self) -> Vec<Clone> {
        let mut v: Vec<Clone> = self
            .forms
            .into_iter()
            .filter(|(_, (_, s))| s.len() >= 2)
            .map(|(text, (size, sites))| Clone {
                form: Form { text, size },
                sites: sites.into_iter().collect(),
            })
            .collect();
        v.sort_by(|a, b| {
            b.score()
                .cmp(&a.score())
                .then_with(|| a.form.text.cmp(&b.form.text))
        });
        v
    }
}

/// Whether `op` may be inside a region: a pure op, or an unguarded load.
fn inside(i: &Inst) -> bool {
    match i.op {
        Op::Load { .. } => i.guard.is_none(),
        op => matches!(
            op,
            Op::Const(_)
                | Op::Pool(_)
                | Op::Bin(..)
                | Op::Not(_)
                | Op::MulLongLo { .. }
                | Op::MulLongHi { .. }
                | Op::Adc { .. }
                | Op::Shift { .. }
                | Op::Rrx { .. }
                | Op::Sext { .. }
                | Op::Select { .. }
                | Op::BitToWord(_)
                | Op::Bit(_)
                | Op::AdcCarry { .. }
                | Op::MulCarry { .. }
                | Op::AdcOverflow { .. }
                | Op::ShiftCarry { .. }
                | Op::TestBit { .. }
                | Op::IsZero(_)
                | Op::BNot(_)
                | Op::BBin(..)
                | Op::BSelect { .. }
        ),
    }
}

/// Whether `op` is a write a load may not be moved past: memory, the
/// PSRs, the user bank.
fn barrier(op: &Op) -> bool {
    matches!(
        op,
        Op::Store { .. } | Op::SetCpsr { .. } | Op::SetSpsr { .. } | Op::SetUserReg(..)
    )
}

/// Each inst's barrier epoch and the guest address of the instruction it
/// belongs to (the last `Insn` at or before it; 0 before the first).
fn positions(insts: &[Inst]) -> (Vec<u32>, Vec<u32>) {
    let (mut epoch, mut at) = (0, 0);
    let mut epochs = Vec::with_capacity(insts.len());
    let mut ats = Vec::with_capacity(insts.len());
    for i in insts {
        if let Op::Insn(a) = i.op {
            at = a;
        }
        epochs.push(epoch);
        ats.push(at);
        if barrier(&i.op) {
            epoch += 1;
        }
    }
    (epochs, ats)
}

/// Builds one region's normal form from the values it is rooted at.
struct Norm<'a> {
    insts: &'a [Inst],
    epochs: &'a [u32],
    ats: &'a [u32],
    /// The epoch of where the region's value is used: a load from another
    /// is an input.
    epoch: u32,
    inputs: HashMap<usize, usize>,
    /// The next input's number: an arm's go on from its head's.
    next_input: usize,
    /// What a register the region reads stands for, where it isn't an
    /// input: an arm's read of its head's value.
    regs: HashMap<u8, String>,
    /// The ops seen, for the size (a value used twice counts once).
    ops: BTreeSet<usize>,
    /// The ops visited since it was last taken: a diamond's parts'.
    seen: BTreeSet<usize>,
    /// Values taken as inputs though they could be part of it.
    cut: HashSet<usize>,
    first: u32,
    /// The values visited so far ([`MAX_VISITS`]).
    visits: usize,
    /// Whether it went past [`MAX_VISITS`]: its text is cut short and the
    /// region isn't counted.
    over: bool,
}

impl<'a> Norm<'a> {
    fn new(insts: &'a [Inst], epochs: &'a [u32], ats: &'a [u32], epoch: u32) -> Self {
        Norm {
            insts,
            epochs,
            ats,
            epoch,
            inputs: HashMap::new(),
            next_input: 0,
            regs: HashMap::new(),
            ops: BTreeSet::new(),
            seen: BTreeSet::new(),
            cut: HashSet::new(),
            first: u32::MAX,
            visits: 0,
            over: false,
        }
    }

    /// Whether the value at `i` is part of the region, not an input.
    fn joins(&self, i: usize) -> bool {
        let inst = &self.insts[i];
        !self.cut.contains(&i)
            && inside(inst)
            && (!matches!(inst.op, Op::Load { .. }) || self.epochs[i] == self.epoch)
    }

    /// The op at `v`, if it is part of the region.
    fn op(&self, v: ValueId) -> Option<Op> {
        self.joins(v.index()).then(|| self.insts[v.index()].op)
    }

    /// The constant at `v`, if it is one in the region.
    fn konst(&self, v: ValueId) -> Option<u32> {
        match self.op(v)? {
            Op::Const(c) | Op::Pool(c) => Some(c),
            _ => None,
        }
    }

    /// `v` as one step of adding a constant, if it is one: its other
    /// operand and the constant. `add` and `adc` with a constant carry in
    /// (`adds`, `cmn`, and `subs`/`cmp` of a constant: `adc(x, !k, 1)`),
    /// and `sub` of a constant.
    fn add_step(&self, v: ValueId) -> Option<(ValueId, u32)> {
        let (a, b, carry) = match self.op(v)? {
            Op::Bin(BinOp::Add, a, b) => (a, b, 0),
            Op::Bin(BinOp::Sub, a, b) => {
                return Some((a, self.konst(b)?.wrapping_neg()));
            }
            Op::Adc { a, b, c } => match self.op(c)? {
                Op::Bit(c) => (a, b, u32::from(c)),
                _ => return None,
            },
            _ => return None,
        };
        match (self.konst(a), self.konst(b)) {
            (_, Some(k)) => Some((a, k.wrapping_add(carry))),
            (Some(k), None) => Some((b, k.wrapping_add(carry))),
            (None, None) => None,
        }
    }

    /// `v` as a value that isn't an add of a constant, plus the sum of
    /// the constants added to it, if it is such an add; every add in the
    /// chain but the first is counted as part of the region but no op.
    fn add_const(&mut self, v: ValueId) -> Option<(ValueId, u32)> {
        let (mut base, mut sum) = (v, 0u32);
        while let Some((x, k)) = self.add_step(base) {
            self.first = self.first.min(self.ats[base.index()]);
            sum = sum.wrapping_add(k);
            base = x;
        }
        (base != v).then_some((base, sum))
    }

    /// `v` as `a - b`, if it is the IR's: `adc(a, !b, 1)`, or `sub`. Or
    /// `a + b`: `adc(a, b, 0)`.
    fn sub_or_add(&self, op: Op) -> Option<(&'static str, ValueId, ValueId)> {
        match op {
            Op::Bin(BinOp::Sub, a, b) => Some(("sub", a, b)),
            Op::Adc { a, b, c } => match (self.op(c)?, self.op(b)) {
                (Op::Bit(true), Some(Op::Not(x))) => Some(("sub", a, x)),
                (Op::Bit(false), _) => Some(("add", a, b)),
                _ => None,
            },
            _ => None,
        }
    }

    /// The load under `op`, if `op` is the IR's rotate of it by its
    /// address's low bits: `ror(ldN(a), lsl(and(a, m), 3))`.
    fn rotated_load(&self, op: Op) -> Option<ValueId> {
        let Op::Shift {
            kind: ShiftType::Ror,
            v,
            amount,
        } = op
        else {
            return None;
        };
        let Op::Load { addr, .. } = self.op(v)? else {
            return None;
        };
        let Op::Shift {
            kind: ShiftType::Lsl,
            v: low,
            amount: three,
        } = self.op(amount)?
        else {
            return None;
        };
        let Op::Bin(BinOp::And, a, _) = self.op(low)? else {
            return None;
        };
        (a == addr && self.konst(three) == Some(3)).then_some(v)
    }

    fn input(&mut self, i: usize) -> String {
        if let Op::GetReg(r) = self.insts[i].op
            && let Some(t) = self.regs.get(&r.0)
        {
            return t.clone();
        }
        let n = *self.inputs.entry(i).or_insert(self.next_input);
        if n == self.next_input {
            self.next_input += 1;
        }
        format!("a{n}")
    }

    fn text(&mut self, v: ValueId) -> String {
        self.visits += 1;
        if self.visits > MAX_VISITS {
            self.over = true;
        }
        if self.over {
            return String::new();
        }
        let i = v.index();
        if !self.joins(i) {
            return self.input(i);
        }
        let op = self.insts[i].op;
        match op {
            Op::Const(c) | Op::Pool(c) => return format!("{c:#x}"),
            Op::Bit(b) => return b.to_string(),
            _ => {}
        }
        self.seen.insert(i);
        self.first = self.first.min(self.ats[i]);
        // The IR's spellings the printed lift doesn't show, one way each:
        // an add (`adc` with no carry in) of constants folded, a load's
        // rotate for a misaligned address left out, `!!b` as `b`.
        if let Some((base, k)) = self.add_const(v) {
            let b = self.text(base);
            return match k {
                0 => b,
                k => {
                    self.ops.insert(i);
                    format!("add({b}, {k:#x})")
                }
            };
        }
        if let Some(l) = self.rotated_load(op) {
            return self.text(l);
        }
        if let Op::BNot(x) = op
            && let Some(Op::BNot(y)) = self.op(x)
        {
            return self.text(y);
        }
        self.ops.insert(i);
        if let Some((k, a, b)) = self.sub_or_add(op) {
            let (a, b) = (self.text(a), self.text(b));
            return format!("{k}({a}, {b})");
        }
        // A commutative op's constant on its right, as compilers mostly
        // have it.
        let op = match op {
            Op::Bin(k, a, b)
                if k != BinOp::Sub && self.konst(a).is_some() && self.konst(b).is_none() =>
            {
                Op::Bin(k, b, a)
            }
            op => op,
        };
        let mut t = |v: ValueId| self.text(v);
        match op {
            Op::Bin(k, a, b) => {
                let k = match k {
                    BinOp::Add => "add",
                    BinOp::Sub => "sub",
                    BinOp::And => "and",
                    BinOp::Or => "or",
                    BinOp::Xor => "xor",
                    BinOp::Mul => "mul",
                };
                let (a, b) = (t(a), t(b));
                format!("{k}({a}, {b})")
            }
            Op::Not(a) => format!("not({})", t(a)),
            Op::MulLongLo { signed, a, b } | Op::MulLongHi { signed, a, b } => {
                let hi = matches!(op, Op::MulLongHi { .. });
                let (a, b) = (t(a), t(b));
                format!(
                    "{}mull_{}({a}, {b})",
                    if signed { "s" } else { "u" },
                    if hi { "hi" } else { "lo" }
                )
            }
            Op::Adc { a, b, c } | Op::AdcCarry { a, b, c } | Op::AdcOverflow { a, b, c } => {
                let k = match op {
                    Op::Adc { .. } => "adc",
                    Op::AdcCarry { .. } => "adc_c",
                    _ => "adc_v",
                };
                let (a, b, c) = (t(a), t(b), t(c));
                format!("{k}({a}, {b}, {c})")
            }
            Op::Shift { kind, v, amount } => {
                let (v, n) = (t(v), t(amount));
                format!("{}({v}, {n})", shift(kind))
            }
            Op::ShiftCarry {
                kind,
                v,
                amount,
                carry_in,
            } => {
                let (v, n, c) = (t(v), t(amount), t(carry_in));
                format!("{}_c({v}, {n}, {c})", shift(kind))
            }
            Op::Rrx { v, carry_in } => {
                let (v, c) = (t(v), t(carry_in));
                format!("rrx({v}, {c})")
            }
            Op::Sext { v, bits } => format!("sext{bits}({})", t(v)),
            Op::Select { c, a, b } | Op::BSelect { c, a, b } => {
                let (c, a, b) = (t(c), t(a), t(b));
                format!("sel({c}, {a}, {b})")
            }
            Op::BitToWord(v) => format!("word({})", t(v)),
            Op::MulCarry {
                kind,
                a,
                b,
                acc_lo,
                acc_hi,
            } => {
                let k = match kind {
                    MulKind::Short => "mul",
                    MulKind::LongUnsigned => "umull",
                    MulKind::LongSigned => "smull",
                };
                let (a, b, l, h) = (t(a), t(b), t(acc_lo), t(acc_hi));
                format!("{k}_c({a}, {b}, {l}, {h})")
            }
            Op::TestBit { v, n } => format!("bit{n}({})", t(v)),
            Op::IsZero(v) => format!("is0({})", t(v)),
            Op::BNot(v) => format!("bnot({})", t(v)),
            Op::BBin(k, a, b) => {
                let k = match k {
                    BitOp::And => "band",
                    BitOp::Or => "bor",
                    BitOp::Xor => "bxor",
                };
                let (a, b) = (t(a), t(b));
                format!("{k}({a}, {b})")
            }
            Op::Load { width, addr } => {
                let w = match width {
                    Width::Byte => 8,
                    Width::Half => 16,
                    Width::Word => 32,
                };
                format!("ld{w}({})", t(addr))
            }
            // Not pure: `joins` keeps them out.
            _ => unreachable!("{op} in a region"),
        }
    }

    fn form(&self, text: String) -> Form {
        Form {
            text,
            size: self.ops.len(),
        }
    }
}

fn shift(k: ShiftType) -> &'static str {
    match k {
        ShiftType::Lsl => "lsl",
        ShiftType::Lsr => "lsr",
        ShiftType::Asr => "asr",
        ShiftType::Ror => "ror",
    }
}

/// Whether inst `i` is a write the lift leaves out.
fn is_dead(dead: &[bool], i: usize) -> bool {
    dead.get(i).copied().unwrap_or(false)
}

/// One block's maximal expression trees: each with the guest address of
/// its first instruction. `dead` marks the writes the lift leaves out
/// (empty: none).
pub fn trees(insts: &[Inst], dead: &[bool]) -> Vec<(Form, u32)> {
    let (epochs, ats) = positions(insts);
    // Where each region value is used from outside every region: the
    // first such use's epoch is the tree's.
    let mut roots: BTreeMap<usize, u32> = BTreeMap::new();
    for (j, inst) in insts.iter().enumerate() {
        // A flag write is no use of a value the printed lift shows (a
        // branch's condition is its guard's), nor is a dead write, nor a
        // skipped instruction's time.
        if inside(inst)
            || matches!(inst.op, Op::SetFlag(..) | Op::YieldFlag(..) | Op::Timing(_))
            || is_dead(dead, j)
        {
            continue;
        }
        for v in inst.op.operands().into_iter().chain(inst.guard) {
            let i = v.index();
            if inside(&insts[i]) {
                roots.entry(i).or_insert(epochs[j]);
            }
        }
    }
    let mut out = Vec::new();
    for (i, epoch) in roots {
        let mut n = Norm::new(insts, &epochs, &ats, epoch);
        let text = n.text(ValueId(i as u32));
        if !n.ops.is_empty() && !n.over {
            out.push((n.form(text), n.first));
        }
    }
    out
}

/// The one register `insts[range]` write that the lift keeps, and its
/// value, if they write one and otherwise only load and compute: no
/// store, no flag the lift keeps, nothing guarded.
fn one_write(
    insts: &[Inst],
    range: std::ops::Range<usize>,
    dead: &[bool],
) -> Option<(Reg, ValueId)> {
    let mut w = None;
    for j in range {
        let i = &insts[j];
        match i.op {
            Op::SetReg(..) | Op::SetFlag(..) if is_dead(dead, j) => {}
            Op::SetReg(r, v) if i.guard.is_none() && w.is_none_or(|(r0, _)| r0 == r) => {
                w = Some((r, v));
            }
            Op::Insn(_) | Op::Timing(_) | Op::GetReg(_) | Op::GetFlag(_) | Op::YieldFlag(..) => {}
            _ if inside(i) => {}
            _ => return None,
        }
    }
    w
}

/// Where a block's last exit goes: a constant jump or a fall.
fn next(insts: &[Inst]) -> Option<u32> {
    let last = insts.last()?;
    match last.op {
        Op::Exit(Exit::Fallthrough(a)) => Some(a),
        Op::Exit(Exit::Jump(v)) => match insts[v.index()].op {
            Op::Const(a) | Op::Pool(a) => Some(a),
            _ => None,
        },
        _ => None,
    }
}

/// The value register `r` holds at inst `at` of `insts`: its last
/// unguarded write before, else its read at the block's start; `None`
/// where a guarded write (or none at all) leaves it unknown.
fn reg_at(insts: &[Inst], at: usize, r: Reg) -> Option<ValueId> {
    for i in insts[..at].iter().rev() {
        if let Op::SetReg(w, v) = i.op
            && w == r
        {
            return i.guard.is_none().then_some(v);
        }
    }
    insts[..at]
        .iter()
        .position(|i| i.op == Op::GetReg(r))
        .map(|j| ValueId(j as u32))
}

/// The diamonds of one function: a block that leaves at its one guarded
/// exit by a constant jump to one arm and else goes on to the other (the
/// rest of the block, or the block it falls or jumps to), the arms
/// writing the same one register the lift keeps, only loading and
/// computing, and going on to the same block. The form is
/// `if(cond, taken, else)`: the condition the guard's, as a tree of the
/// head block, the arms' values with what they read of the head's
/// registers as the head has it, inputs numbered across all three.
/// `dead_of` gives a block's dead writes.
pub fn diamonds<'b>(
    blocks: &'b BTreeMap<u32, GBlock>,
    dead_of: impl Fn(&'b GBlock) -> &'b [bool] + 'b,
) -> Vec<(Form, u32)>
where
    Vec<bool>: 'b,
{
    let by_start: HashMap<u32, &GBlock> = blocks.values().map(|b| (b.block.start, b)).collect();
    let mut out = Vec::new();
    for b in blocks.values() {
        let insts = &b.block.insts;
        let dead = dead_of(b);
        let exits: Vec<usize> = (0..insts.len())
            .filter(|&i| matches!(insts[i].op, Op::Exit(_)))
            .collect();
        // One side exit, then the block's own end.
        let [side, end] = exits[..] else { continue };
        let (Op::Exit(Exit::Jump(t)), Some(g)) = (insts[side].op, insts[side].guard) else {
            continue;
        };
        let (Op::Const(taken) | Op::Pool(taken)) = insts[t.index()].op else {
            continue;
        };
        let Some(after) = next(insts) else { continue };
        let Some(&ta) = by_start.get(&taken) else {
            continue;
        };
        let (tinsts, tdead) = (&ta.block.insts, dead_of(ta));
        let Some((tr, tv)) = one_write(tinsts, 0..tinsts.len().saturating_sub(1), tdead) else {
            continue;
        };
        let Some(join) = next(tinsts) else { continue };
        // The else arm: the head's rest, else (if that writes nothing) the
        // block it goes on to.
        let inline = one_write(insts, side + 1..end, dead);
        let (er, ev, fall) = match inline {
            Some((r, v)) => (r, v, None),
            None => {
                if insts[side + 1..end].iter().enumerate().any(|(j, i)| {
                    !matches!(i.op, Op::Insn(_) | Op::Timing(_) | Op::YieldFlag(..))
                        && !inside(i)
                        && !is_dead(dead, side + 1 + j)
                }) {
                    continue;
                }
                let Some(&fa) = by_start.get(&after) else {
                    continue;
                };
                let fi = &fa.block.insts;
                let Some((r, v)) = one_write(fi, 0..fi.len().saturating_sub(1), dead_of(fa)) else {
                    continue;
                };
                (r, v, Some(fa))
            }
        };
        let ejoin = match fall {
            None => Some(after),
            Some(fa) => next(&fa.block.insts),
        };
        if tr != er || ejoin != Some(join) {
            continue;
        }
        let d = Diamond {
            insts,
            g,
            side,
            end,
            taken: (ta, tv),
            fall: fall.map(|fa| (fa, ev)),
            inline: ev,
        };
        let Some((form, at, parts)) = d.form(&HashSet::new()) else {
            continue;
        };
        out.push((form.clone(), at));
        // Its core: what two of its parts (the condition and the arms)
        // share of the head, as inputs. Katam's lookup of `gCurTask`'s
        // struct is the same with the task loaded in the head or passed.
        let mut count: HashMap<usize, usize> = HashMap::new();
        for p in &parts {
            for &i in p {
                *count.entry(i).or_default() += 1;
            }
        }
        let cut: HashSet<usize> = count
            .into_iter()
            .filter(|&(_, c)| c >= 2)
            .map(|(i, _)| i)
            .collect();
        if !cut.is_empty()
            && let Some((core, _, _)) = d.form(&cut)
            && core != form
        {
            out.push((core, at));
        }
    }
    out
}

/// One diamond found ([`diamonds`]): its head block's insts, the guard
/// and the head's two exits, and each arm with the value it writes. The
/// else arm is the head's rest (`inline`) unless it has a block of its
/// own (`fall`).
struct Diamond<'a> {
    insts: &'a [Inst],
    g: ValueId,
    side: usize,
    end: usize,
    taken: (&'a GBlock, ValueId),
    fall: Option<(&'a GBlock, ValueId)>,
    inline: ValueId,
}

impl Diamond<'_> {
    /// Its form with the head's values `cut` taken as inputs, its first
    /// guest address, and the head's values each part (the condition,
    /// the taken arm, the else arm) reads. None if a part's text went past
    /// [`MAX_VISITS`].
    fn form(&self, cut: &HashSet<usize>) -> Option<(Form, u32, [BTreeSet<usize>; 3])> {
        let (epochs, ats) = positions(self.insts);
        let mut n = Norm::new(self.insts, &epochs, &ats, epochs[self.side]);
        n.cut = cut.clone();
        let cond = n.text(self.g);
        let cond_seen = std::mem::take(&mut n.seen);
        let (then, ts) = self.arm(self.taken.0, self.taken.1, &mut n, self.side)?;
        let then_seen = std::mem::take(&mut n.seen);
        let (els, es) = match self.fall {
            // The rest of the head is counted in its own ops.
            None => (n.text(self.inline), 0),
            Some((fa, ev)) => self.arm(fa, ev, &mut n, self.end)?,
        };
        let else_seen = std::mem::take(&mut n.seen);
        if n.over {
            return None;
        }
        Some((
            Form {
                text: format!("if({cond}, {then}, {els})"),
                size: n.ops.len() + ts + es + 1,
            },
            n.first.min(ats[self.side]),
            [cond_seen, then_seen, else_seen],
        ))
    }

    /// An arm in a block of its own, `a`, writing `v`: its text and ops,
    /// with each register it reads the head's value of it at inst `at`,
    /// rendered by `n`, the head's. None if its text went past
    /// [`MAX_VISITS`].
    fn arm(&self, a: &GBlock, v: ValueId, n: &mut Norm, at: usize) -> Option<(String, usize)> {
        let insts = &a.block.insts;
        let (e, s) = positions(insts);
        let epoch = *e.last().unwrap_or(&0);
        // First which registers it reads, then the head's values of them.
        let mut probe = Norm::new(insts, &e, &s, epoch);
        probe.text(v);
        if probe.over {
            return None;
        }
        let mut read: Vec<(usize, Reg)> = probe
            .inputs
            .iter()
            .filter_map(|(&i, &k)| match insts[i].op {
                Op::GetReg(r) => Some((k, r)),
                _ => None,
            })
            .collect();
        read.sort();
        let mut regs = HashMap::new();
        for (_, r) in read {
            if let Some(hv) = reg_at(self.insts, at, r) {
                regs.insert(r.0, n.text(hv));
            }
        }
        let mut m = Norm::new(insts, &e, &s, epoch);
        m.regs = regs;
        m.next_input = n.next_input;
        let t = m.text(v);
        n.next_input = m.next_input;
        (!m.over).then_some((t, m.ops.len()))
    }
}

/// The report's section: a line counting the repeated forms, then the top
/// `top` by score, each with its first `fns` functions (by name where
/// `names` has one) and its first site.
pub fn report(clones: &[Clone], names: &BTreeMap<u32, String>, top: usize, fns: usize) -> String {
    let mut s = String::new();
    let sites: usize = clones.iter().map(|c| c.sites.len()).sum();
    writeln!(
        s,
        "repeated pure regions (readable/lift-clone-count; clones.txt lists them all): {} forms of {MIN_SIZE} ops or more at two sites or more, {sites} sites; the first {} by sites x ops:",
        clones.len(),
        top.min(clones.len()),
    )
    .unwrap();
    for c in clones.iter().take(top) {
        s.push_str(&line(c, names, fns));
    }
    s
}

/// One clone: `sites x ops = score  form`, then its functions.
pub fn line(c: &Clone, names: &BTreeMap<u32, String>, fns: usize) -> String {
    let funcs = c.funcs();
    let mut shown: Vec<String> = funcs
        .iter()
        .take(fns)
        .map(|&(code, k)| {
            let n = names.get(&k).map_or(String::new(), |n| format!(" {n}"));
            let copy = if code == 0 {
                String::new()
            } else {
                format!(" (copy {code})")
            };
            format!("f_{k:08x}{n}{copy}")
        })
        .collect();
    if funcs.len() > fns {
        shown.push(format!("and {} more", funcs.len() - fns));
    }
    let first = c.sites[0];
    format!(
        "  {} x {} = {}  {}\n    in {} functions, first at {:#010x}: {}\n",
        c.sites.len(),
        c.form.size,
        c.score(),
        c.form.text,
        funcs.len(),
        first.at,
        shown.join(", ")
    )
}

/// The whole list, `clones.txt`: every repeated form, all its functions.
pub fn list(clones: &[Clone], names: &BTreeMap<u32, String>) -> String {
    let sites: usize = clones.iter().map(|c| c.sites.len()).sum();
    let mut s = format!(
        "# The lift's repeated pure regions (readable/lift-clone-count): {} forms of {MIN_SIZE} ops or more at two sites or more, {sites} sites, by sites x ops\n",
        clones.len()
    );
    for c in clones {
        s.push_str(&line(c, names, usize::MAX));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use analysis::ir::Block;

    fn i(op: Op) -> Inst {
        Inst { op, guard: None }
    }

    fn v(n: u32) -> ValueId {
        ValueId(n)
    }

    /// `rd = (ld16(rs + 6) << 2) + 0x2000000`, then a store through it.
    fn arm_like(rs: u8, rd: u8) -> Vec<Inst> {
        vec![
            i(Op::Insn(0x100)),
            i(Op::GetReg(Reg(rs))),
            i(Op::Const(6)),
            i(Op::Bin(BinOp::Add, v(1), v(2))),
            i(Op::Load {
                width: Width::Half,
                addr: v(3),
            }),
            i(Op::Const(2)),
            i(Op::Shift {
                kind: ShiftType::Lsl,
                v: v(4),
                amount: v(5),
            }),
            i(Op::Pool(0x0200_0000)),
            i(Op::Bin(BinOp::Add, v(6), v(7))),
            i(Op::SetReg(Reg(rd), v(8))),
        ]
    }

    #[test]
    fn same_tree_in_other_registers_is_one_form() {
        let a = trees(&arm_like(2, 0), &[]);
        let b = trees(&arm_like(5, 3), &[]);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].0, b[0].0);
        assert_eq!(a[0].0.text, "add(lsl(ld16(add(a0, 0x6)), 0x2), 0x2000000)");
        assert_eq!(a[0].0.size, 4);
        assert_eq!(a[0].1, 0x100);
    }

    #[test]
    fn a_tree_past_the_visit_bound_is_left_out() {
        // x1 = x0 ^ x0, x2 = x1 ^ x1, … 40 times, as an unrolled division's
        // rounds use each value twice: 2^40 nodes as a tree. It must end
        // at once and count nothing.
        let mut insts = vec![i(Op::Insn(0x100)), i(Op::GetReg(Reg(0)))];
        for k in 1..=40 {
            insts.push(i(Op::Bin(BinOp::Xor, v(k), v(k))));
        }
        insts.push(i(Op::SetReg(Reg(1), v(41))));
        assert!(trees(&insts, &[]).is_empty());
    }

    #[test]
    fn a_load_before_a_store_is_an_input() {
        // x = ld32(r0); st32(r1, 0); r2 = x + 1: the load can't move past
        // the store into the add's region.
        let insts = vec![
            i(Op::GetReg(Reg(0))),
            i(Op::Load {
                width: Width::Word,
                addr: v(0),
            }),
            i(Op::GetReg(Reg(1))),
            i(Op::Const(0)),
            i(Op::Store {
                width: Width::Word,
                addr: v(2),
                value: v(3),
            }),
            i(Op::Const(1)),
            i(Op::Bin(BinOp::Add, v(1), v(5))),
            i(Op::Const(3)),
            i(Op::Bin(BinOp::Mul, v(6), v(7))),
            i(Op::SetReg(Reg(2), v(8))),
        ];
        let t: Vec<String> = trees(&insts, &[])
            .into_iter()
            .map(|(f, _)| f.text)
            .collect();
        assert!(t.contains(&"mul(add(a0, 0x1), 0x3)".to_string()), "{t:?}");
    }

    fn gb(start: u32, insts: Vec<Inst>) -> GBlock {
        GBlock {
            key: start | 1,
            block: Block {
                start,
                thumb: true,
                insts,
            },
            insns: Vec::new(),
            end: start + 2,
        }
    }

    /// A function: if (ld16(r2 + 0x12) & 0x10) r0 = ld16(r2 + 6) * 4 +
    /// 0x2000000 else r0 = ld16(r2 + 6) + 0x3000000; then the join.
    fn lookup(rd: u8) -> BTreeMap<u32, GBlock> {
        let head = vec![
            i(Op::Insn(0x200)),
            i(Op::GetReg(Reg(2))),
            i(Op::Const(0x12)),
            i(Op::Bin(BinOp::Add, v(1), v(2))),
            i(Op::Load {
                width: Width::Half,
                addr: v(3),
            }),
            i(Op::Const(0x10)),
            i(Op::Bin(BinOp::And, v(4), v(5))),
            i(Op::IsZero(v(6))),
            i(Op::Const(0x220)),
            Inst {
                op: Op::Exit(Exit::Jump(v(8))),
                guard: Some(v(7)),
            },
            i(Op::Exit(Exit::Fallthrough(0x210))),
        ];
        let mut ewram = arm_like(2, rd);
        ewram.push(i(Op::Const(0x230)));
        ewram.push(i(Op::Exit(Exit::Jump(v(10)))));
        let iwram = vec![
            i(Op::GetReg(Reg(2))),
            i(Op::Const(6)),
            i(Op::Bin(BinOp::Add, v(0), v(1))),
            i(Op::Load {
                width: Width::Half,
                addr: v(2),
            }),
            i(Op::Pool(0x0300_0000)),
            i(Op::Bin(BinOp::Add, v(3), v(4))),
            i(Op::SetReg(Reg(rd), v(5))),
            i(Op::Exit(Exit::Fallthrough(0x230))),
        ];
        let join = vec![i(Op::Exit(Exit::Fallthrough(0x232)))];
        [(0x200, head), (0x210, ewram), (0x220, iwram), (0x230, join)]
            .into_iter()
            .map(|(a, b)| (a | 1, gb(a, b)))
            .collect()
    }

    #[test]
    fn a_diamond_writing_one_register() {
        let d = diamonds(&lookup(0), |_| &[]);
        assert_eq!(d.len(), 1);
        assert_eq!(
            d[0].0.text,
            "if(is0(and(ld16(add(a0, 0x12)), 0x10)), add(ld16(add(a0, 0x6)), 0x3000000), add(lsl(ld16(add(a0, 0x6)), 0x2), 0x2000000))"
        );
        assert_eq!(d[0].1, 0x200);
        let mut c = Count::default();
        c.func(0, 0x201, &lookup(0), &BTreeMap::new());
        c.func(0, 0x301, &lookup(0), &BTreeMap::new());
        let l = c.finish();
        // The diamond, the arms' trees and the condition's; the diamond
        // is the largest, so first.
        assert!(l[0].form.text.starts_with("if("), "{l:?}");
        assert_eq!(l[0].sites.len(), 2);
        assert!(line(&l[0], &BTreeMap::new(), 1).contains("f_00000201, and 1 more"));
    }

    #[test]
    fn arms_writing_other_registers_are_no_diamond() {
        let mut f = lookup(0);
        let b = f.get_mut(&0x221).unwrap();
        b.block.insts[6] = i(Op::SetReg(Reg(1), v(5)));
        assert!(diamonds(&f, |_| &[]).is_empty());
    }
}
