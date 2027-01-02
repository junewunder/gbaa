//! How a block's insts become Rust expressions and statements. Most of rustc's cost in
//! a generated crate is in its front end, which grows with the number of
//! statements and locals, so the printer binds as few as it can:
//!
//! - constants are literals at their uses;
//! - a value used once is printed inside its use, if it is pure, or a read
//!   with no write to what it reads (nor a `rt::stall`) between it and the
//!   statement it ends up in, or a load with no other access between and whose use runs
//!   unconditionally (not under a guard or in one arm of a `select`);
//! - the results of one `add_with_carry`, `shift` or `mul_long` that are
//!   used apart (a result and its carry) come from one call bound to a
//!   tuple, since the IR keeps them as separate insts;
//! - a shift by a constant is a plain `<<`, `>>` or `rotate_right`, and
//!   so is a rotate by a register when its carry isn't used.
//!
//! The printer only reorders what can't tell: a pure value is the same
//! wherever it is computed, a read moves only where no write could change
//! it, and a load keeps its place among the bus accesses and runs exactly
//! once.

use crate::func::Clock;
use crate::locals::{Locals, Point};
use crate::names::{Kind, SourceMap};
use analysis::ir::{BinOp, BitOp, Inst, Op, ValueId};
use armv4t::sem::{Flag, ShiftType, Width};
use proc_macro2::{Delimiter, Group, Ident, Literal, Span, TokenStream, TokenTree};
use quote::{format_ident, quote};
use std::collections::HashMap;

#[cfg(test)]
mod tests;

pub fn v(i: ValueId) -> Ident {
    format_ident!("v{}", i.0)
}

fn ident(name: impl std::fmt::Debug) -> Ident {
    Ident::new(&format!("{name:?}"), Span::call_site())
}

/// Whether the inst at `op` produces a bit (`bool`) rather than a word.
pub fn is_bit(op: &Op) -> bool {
    matches!(
        op,
        Op::Bit(_)
            | Op::AdcCarry { .. }
            | Op::AdcOverflow { .. }
            | Op::MulCarry { .. }
            | Op::ShiftCarry { .. }
            | Op::TestBit { .. }
            | Op::IsZero(_)
            | Op::BNot(_)
            | Op::BBin(..)
            | Op::BSelect { .. }
            | Op::GetFlag(_)
    )
}

/// A word literal: decimal below 256, else hex in groups of four. With
/// `typed`, suffixed, for places where nothing else gives it a type.
pub(crate) fn word(x: u32, typed: bool) -> TokenStream {
    let mut s = if x < 256 {
        x.to_string()
    } else if x <= 0xFFFF {
        format!("{x:#x}")
    } else {
        format!("0x{:x}_{:04x}", x >> 16, x & 0xFFFF)
    };
    if typed {
        s.push_str("_u32");
    }
    s.parse().unwrap()
}

/// The alignment `ir::eval` applies to an access's address.
fn mask(w: Width) -> TokenStream {
    match w {
        Width::Byte => quote!(),
        Width::Half => quote!(&!1),
        Width::Word => quote!(&!3),
    }
}

/// A shift amount, if it is a constant: its low byte, as the shifter
/// reads it.
fn const_amount(insts: &[Inst], amount: ValueId) -> Option<u32> {
    match insts[amount.index()].op {
        Op::Const(n) | Op::Pool(n) => Some(n & 0xFF),
        _ => None,
    }
}

/// Which of a multi-result prim's results an inst is, and the call's
/// identity (the prim and the operands its results share).
fn slot(insts: &[Inst], op: &Op) -> Option<(Key, usize)> {
    use Op::*;
    Some(match *op {
        Adc { a, b, c } => (Key::Adc(a, b, c), 0),
        AdcCarry { a, b, c } => (Key::Adc(a, b, c), 1),
        AdcOverflow { a, b, c } => (Key::Adc(a, b, c), 2),
        MulLongLo { signed, a, b } => (Key::MulLong(signed, a, b), 0),
        MulLongHi { signed, a, b } => (Key::MulLong(signed, a, b), 1),
        // A shift by a constant is printed natively, no call to share.
        Shift { kind, v, amount } if const_amount(insts, amount).is_none() => {
            (Key::Shift(kind, v, amount), 0)
        }
        ShiftCarry {
            kind, v, amount, ..
        } if const_amount(insts, amount).is_none() => (Key::Shift(kind, v, amount), 1),
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Adc(ValueId, ValueId, ValueId),
    MulLong(bool, ValueId, ValueId),
    Shift(ShiftType, ValueId, ValueId),
}

/// The results of one call that several insts share.
struct Tuple {
    key: Key,
    /// The first member's index: where the call is bound.
    at: usize,
    /// The member in each result slot.
    slots: [Option<usize>; 3],
}

impl Tuple {
    /// The operands the call names.
    fn operands(&self, insts: &[Inst]) -> Vec<ValueId> {
        match self.key {
            Key::Adc(a, b, c) => vec![a, b, c],
            Key::MulLong(_, a, b) => vec![a, b],
            Key::Shift(_, x, n) => {
                let mut o = vec![x, n];
                o.extend(self.carry_in(insts));
                o
            }
        }
    }

    /// A shift's carry in, if its carry is one of the results.
    fn carry_in(&self, insts: &[Inst]) -> Option<ValueId> {
        match self.slots[1].map(|s| insts[s].op) {
            Some(Op::ShiftCarry { carry_in, .. }) => Some(carry_in),
            _ => None,
        }
    }
}

/// What one inst's value becomes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    /// Not printed: nothing uses it (or it is printed with its tuple).
    Gone,
    /// Bound by a `let` (or a tuple) at its place.
    Bound,
    /// Printed inside its one use.
    Inline,
}

/// What a printed value is as an operand: an atom (a name, a literal, a
/// call) or something an operator needs parenthesised.
struct E {
    t: TokenStream,
    atom: bool,
}

impl E {
    fn atom(t: TokenStream) -> E {
        E { t, atom: true }
    }

    fn compound(t: TokenStream) -> E {
        E { t, atom: false }
    }

    /// As an operand of an operator, a cast or a method call.
    fn operand(self) -> TokenStream {
        if self.atom {
            self.t
        } else {
            TokenTree::Group(Group::new(Delimiter::Parenthesis, self.t)).into()
        }
    }
}

/// One block's printing plan: which values are bound, inlined or gone.
pub struct Printer<'a> {
    insts: &'a [Inst],
    form: Vec<Form>,
    /// How many times each value is printed by name or inline.
    uses: Vec<usize>,
    /// The tuple each of its members belongs to.
    tuple_of: Vec<Option<usize>>,
    tuples: Vec<Tuple>,
    /// The tuple bound just before each inst.
    tuple_at: Vec<Option<usize>>,
    /// For the last flag write of a run (see [`flag_runs`]), the run.
    flag_run: Vec<Option<Vec<usize>>>,
    /// Whether each inst is a flag write in a run of two or more.
    in_run: Vec<bool>,
    /// The CPU state the function holds in locals.
    loc: &'a Locals,
    /// The source map a named print names pool words from.
    names: Option<&'a SourceMap>,
    /// How the code keeps time.
    clock: Clock,
}

/// One use of a value: the statement it is printed in (a tuple's is its
/// place), and whether it runs there only conditionally: in one arm of a
/// `select`, or under the statement's guard.
#[derive(Clone, Copy)]
struct Use {
    by: usize,
    cond: bool,
}

impl<'a> Printer<'a> {
    /// Plans `insts`. `stall_before[i]`: a `rt::stall` is printed just
    /// before inst `i` (a call on the whole machine, so nothing moves past
    /// it).
    /// `loc`: what the function holds in locals.
    pub fn new(insts: &'a [Inst], stall_before: &[bool], loc: &'a Locals) -> Printer<'a> {
        let n = insts.len();
        let printed = |i: usize| printed_operands(insts, &insts[i].op);

        // Live insts, backwards: effects, and whatever a live inst's
        // printed form names.
        let mut live = vec![false; n];
        for i in (0..n).rev() {
            let inst = &insts[i];
            if !(live[i] || inst.op.is_root()) {
                continue;
            }
            live[i] = true;
            for o in printed(i).into_iter().chain(inst.guard) {
                live[o.index()] = true;
            }
        }

        // Tuples: the live results of one call, two or more, if all their
        // operands are defined before the first of them.
        let mut first: HashMap<Key, usize> = HashMap::new();
        let mut tuples: Vec<Tuple> = Vec::new();
        let mut tuple_of = vec![None; n];
        for (i, inst) in insts.iter().enumerate() {
            if !live[i] || inst.guard.is_some() {
                continue;
            }
            let Some((key, s)) = slot(insts, &inst.op) else {
                continue;
            };
            match first.get(&key) {
                Some(&t)
                    if tuples[t].slots[s].is_none()
                        && inst.op.operands().iter().all(|o| o.index() < tuples[t].at) =>
                {
                    tuples[t].slots[s] = Some(i);
                    tuple_of[i] = Some(t);
                }
                Some(_) => {}
                None => {
                    first.insert(key, tuples.len());
                    tuple_of[i] = Some(tuples.len());
                    let mut slots = [None; 3];
                    slots[s] = Some(i);
                    tuples.push(Tuple { key, at: i, slots });
                }
            }
        }
        for t in &mut tuples {
            if t.slots.iter().flatten().count() < 2 {
                for m in t.slots.iter().flatten() {
                    tuple_of[*m] = None;
                }
                t.slots = [None; 3];
            }
        }
        let mut tuple_at = vec![None; n];
        for (k, t) in tuples.iter().enumerate() {
            if t.slots.iter().any(Option::is_some) {
                tuple_at[t.at] = Some(k);
            }
        }

        // Uses, by the statement each is printed in.
        let mut uses: Vec<Vec<Use>> = vec![Vec::new(); n];
        let mut add = |o: ValueId, by: usize, cond: bool| uses[o.index()].push(Use { by, cond });
        for (i, inst) in insts.iter().enumerate() {
            if let Some(t) = tuple_at[i] {
                for o in tuples[t].operands(insts) {
                    add(o, i, false);
                }
            }
            if !live[i] || tuple_of[i].is_some() {
                continue;
            }
            let arms = match inst.op {
                Op::Select { a, b, .. } | Op::BSelect { a, b, .. } => vec![a, b],
                _ => vec![],
            };
            // A `YieldFlag`'s value is written only on its exit's yield path.
            let guarded = inst.guard.is_some() || matches!(inst.op, Op::YieldFlag(..));
            for o in printed(i) {
                add(o, i, guarded || arms.contains(&o));
            }
            if let Some(g) = inst.guard {
                add(g, i, false);
            }
        }

        // Bus barriers, as prefix counts over the insts before each index:
        // accesses, exits, timing ops and stalls.
        let mut acc = vec![0u32; n + 1];
        for (i, inst) in insts.iter().enumerate() {
            // A timing op too: an `ldm`'s count must come before its loads.
            let x = matches!(
                inst.op,
                Op::Load { .. } | Op::Store { .. } | Op::Exit(_) | Op::Timing(_)
            );
            acc[i + 1] = acc[i] + stall_before[i] as u32 + x as u32;
        }

        // Forms, backwards so each value's one user is decided first.
        // `pos[i]`: the statement an inlined value ends up in; `cond[i]`:
        // whether it runs there only conditionally.
        let mut form = vec![Form::Gone; n];
        let mut pos = vec![0; n];
        let mut cond = vec![false; n];
        for i in (0..n).rev() {
            let inst = &insts[i];
            if !live[i] {
                continue;
            }
            form[i] = Form::Bound;
            if inst.guard.is_some() || tuple_of[i].is_some() || uses[i].is_empty() {
                continue;
            }
            if matches!(inst.op, Op::Const(_) | Op::Pool(_) | Op::Bit(_)) {
                form[i] = Form::Inline;
                continue;
            }
            let [u] = uses[i][..] else { continue };
            let (p, c) = if form[u.by] == Form::Inline {
                (pos[u.by], cond[u.by] || u.cond)
            } else {
                (u.by, u.cond)
            };
            // Nothing between here and there that could change a read or
            // reorder an access.
            let at_exit = matches!(insts[p].op, Op::Exit(_) | Op::YieldFlag(..));
            let ok = match inst.op {
                op if is_read(&op) => {
                    !at_exit
                        && !stall_before[i + 1..=p].contains(&true)
                        && !insts[i + 1..p].iter().any(|w| changes(&w.op, &op))
                }
                // A load runs exactly once, where it was.
                // Not into another access either: both borrow `m.bus`.
                Op::Load { .. } => {
                    !matches!(
                        insts[p].op,
                        Op::Exit(_) | Op::Load { .. } | Op::Store { .. }
                    ) && !c
                        && acc[p] == acc[i + 1]
                        && !stall_before[p]
                }
                op => !op.is_root(),
            };
            if ok {
                form[i] = Form::Inline;
                pos[i] = p;
                cond[i] = c;
            }
        }
        // With the flags in locals each write is one assignment.
        let flag_runs = if loc.flags {
            vec![None; n]
        } else {
            flag_runs(insts, stall_before)
        };
        Printer {
            loc,
            insts,
            form,
            uses: uses.iter().map(Vec::len).collect(),
            tuple_of,
            tuples,
            tuple_at,
            in_run: flag_runs
                .iter()
                .flatten()
                .flatten()
                .fold(vec![false; n], |mut v, &i| {
                    v[i] = true;
                    v
                }),
            flag_run: flag_runs,
            names: None,
            clock: Clock::Exact,
        }
    }

    /// Prints for `clock` ([`crate::func::Config::clock`]).
    pub fn clocked(mut self, clock: Clock) -> Printer<'a> {
        self.clock = clock;
        self
    }

    /// How the code keeps time.
    pub fn clock(&self) -> Clock {
        self.clock
    }

    /// Names the pool words that land in `names`' data as `addr!(name)`
    /// or `addr!(name + off)`; `None` prints them as literals.
    pub fn named(mut self, names: Option<&'a SourceMap>) -> Printer<'a> {
        self.names = names;
        self
    }

    /// The identifier of the fn for the function whose entry is `key`.
    pub fn fn_ident(&self, key: u32) -> Ident {
        match self.names {
            Some(n) => n.fn_ident(key),
            None => crate::lower::fn_name(key),
        }
    }

    /// What the function holds in locals.
    pub fn locals(&self) -> &'a Locals {
        self.loc
    }

    /// `i`'s value as a function argument or the right side of a `let`.
    pub fn arg(&self, i: ValueId) -> TokenStream {
        self.val(i, false).t
    }

    /// `i`'s value as an operand of an operator. `typed`: nothing else
    /// gives a literal in it a type (a method's receiver, a cast, `==`).
    fn opnd(&self, i: ValueId, typed: bool) -> TokenStream {
        self.val(i, typed).operand()
    }

    fn val(&self, i: ValueId, typed: bool) -> E {
        if self.form[i.index()] != Form::Inline {
            let id = v(i);
            return E::atom(quote!(#id));
        }
        self.expr(&self.insts[i.index()].op, typed)
    }

    /// The expression a value-producing op computes, with its operands
    /// printed by [`Self::val`].
    fn expr(&self, op: &Op, typed: bool) -> E {
        use Op::*;
        match *op {
            Const(x) => E::atom(word(x, typed)),
            Pool(x) => E::atom(match self.names.and_then(|n| n.data_at(x)) {
                Some((id, 0)) => {
                    let id = format_ident!("{id}");
                    quote!(addr!(#id))
                }
                Some((id, off)) => {
                    let (id, off) = (format_ident!("{id}"), word(off, false));
                    quote!(addr!(#id + #off))
                }
                // A function's key (`TaskDummy`), as a callback's word.
                None => match self.names.and_then(|n| n.ident(Kind::Func, x)) {
                    Some(id) => {
                        let id = format_ident!("{id}");
                        quote!(addr!(#id))
                    }
                    None => word(x, typed),
                },
            }),
            Bit(b) => E::atom(quote!(#b)),
            Bin(o, a, b) => {
                let method = |name: &str| {
                    let f = format_ident!("{name}");
                    let (a, b) = (self.opnd(a, true), self.arg(b));
                    E::atom(quote!(#a.#f(#b)))
                };
                let x = || self.opnd(a, typed);
                let y = || self.opnd(b, typed);
                match o {
                    BinOp::Add => method("wrapping_add"),
                    BinOp::Sub => method("wrapping_sub"),
                    BinOp::Mul => method("wrapping_mul"),
                    BinOp::And => {
                        let (a, b) = (x(), y());
                        E::compound(quote!(#a & #b))
                    }
                    BinOp::Or => {
                        let (a, b) = (x(), y());
                        E::compound(quote!(#a | #b))
                    }
                    BinOp::Xor => {
                        let (a, b) = (x(), y());
                        E::compound(quote!(#a ^ #b))
                    }
                }
            }
            Not(a) | BNot(a) => {
                let a = self.opnd(a, typed);
                E::compound(quote!(!#a))
            }
            MulLongLo { signed, a, b } | MulLongHi { signed, a, b } => {
                let (a, b) = (self.arg(a), self.arg(b));
                let n = Literal::usize_unsuffixed(matches!(op, MulLongHi { .. }) as usize);
                E::atom(quote!(prim::mul_long(#signed, #a, #b).#n))
            }
            Adc { a, b, c } | AdcCarry { a, b, c } | AdcOverflow { a, b, c } => {
                let (a, b, c) = (self.arg(a), self.arg(b), self.arg(c));
                let n = Literal::usize_unsuffixed(match op {
                    Adc { .. } => 0,
                    AdcCarry { .. } => 1,
                    _ => 2,
                });
                E::atom(quote!(prim::add_with_carry(#a, #b, #c).#n))
            }
            MulCarry {
                kind,
                a,
                b,
                acc_lo,
                acc_hi,
            } => {
                let (k, a, b) = (ident(kind), self.arg(a), self.arg(b));
                let (lo, hi) = (self.opnd(acc_lo, true), self.opnd(acc_hi, true));
                E::atom(
                    quote!(prim::mul_carry(MulKind::#k, #a, #b, (#hi as u64) << 32 | #lo as u64)),
                )
            }
            Shift { kind, v: x, amount } => match const_amount(self.insts, amount) {
                Some(n) => self.shift_by(kind, x, n, typed),
                // A rotate by the low byte is one by the amount mod 32, as
                // `rotate_right` takes it (0 leaves the value).
                None if kind == ShiftType::Ror => {
                    let (x, n) = (self.opnd(x, true), self.arg(amount));
                    E::atom(quote!(#x.rotate_right(#n)))
                }
                None => {
                    let (k, x, n) = (ident(kind), self.arg(x), self.arg(amount));
                    E::atom(quote!(prim::shift(ShiftType::#k, #x, #n, false).0))
                }
            },
            ShiftCarry {
                kind,
                v: x,
                amount,
                carry_in,
            } => match const_amount(self.insts, amount) {
                Some(n) => self.carry_by(kind, x, n, carry_in),
                None => {
                    let (k, x, n, c) = (
                        ident(kind),
                        self.arg(x),
                        self.arg(amount),
                        self.arg(carry_in),
                    );
                    E::atom(quote!(prim::shift(ShiftType::#k, #x, #n, #c).1))
                }
            },
            Rrx { v: x, carry_in } => {
                let (x, c) = (self.arg(x), self.arg(carry_in));
                E::atom(quote!(prim::rrx(#x, #c).0))
            }
            Sext { v: x, bits } => {
                let (x, bits) = (self.arg(x), Literal::u32_unsuffixed(bits));
                E::atom(quote!(prim::sext(#x, #bits)))
            }
            Select { c, a, b } | BSelect { c, a, b } => {
                let (c, a, b) = (self.arg(c), self.val(a, typed).t, self.val(b, typed).t);
                E::compound(quote!(if #c { #a } else { #b }))
            }
            BitToWord(b) => {
                let b = self.opnd(b, false);
                E::compound(quote!(#b as u32))
            }
            TestBit { v: x, n } => bit(self.opnd(x, true), n),
            IsZero(x) => {
                let x = self.opnd(x, true);
                E::compound(quote!(#x == 0))
            }
            BBin(o, a, b) => {
                let (a, b) = (self.opnd(a, false), self.opnd(b, false));
                E::compound(match o {
                    BitOp::And => quote!(#a & #b),
                    BitOp::Or => quote!(#a | #b),
                    BitOp::Xor => quote!(#a ^ #b),
                })
            }
            GetReg(r) => E::atom(self.loc.reg(r.index())),
            GetUserReg(r) => {
                let n = Literal::u8_unsuffixed(r.0);
                self.synced(Point::Read, quote!(m.cpu.user_reg(Reg(#n))))
            }
            GetFlag(f) => match self.loc.flag(f) {
                Some(x) => E::atom(x),
                None => {
                    let f = ident(f);
                    E::atom(quote!(m.cpu.flag(Flag::#f)))
                }
            },
            GetCpsr => E::atom(self.loc.cpsr()),
            GetSpsr => self.synced(Point::Read, quote!(m.cpu.spsr())),
            Load { width, addr } => {
                let (w, a) = (ident(width), self.address(width, addr));
                E::atom(quote!(m.bus.load(Width::#w, #a)))
            }
            _ => unreachable!("not a value: {op:?}"),
        }
    }

    /// An access's aligned address.
    fn address(&self, w: Width, addr: ValueId) -> TokenStream {
        let m = mask(w);
        if m.is_empty() {
            self.arg(addr)
        } else {
            let a = self.opnd(addr, false);
            quote!(#a #m)
        }
    }

    /// `prim::shift(kind, x, n, _).0` for a constant `n` (its low byte).
    fn shift_by(&self, kind: ShiftType, x: ValueId, n: u32, typed: bool) -> E {
        use ShiftType::*;
        let k = Literal::u32_unsuffixed(n);
        match (kind, n) {
            (_, 0) => self.val(x, typed),
            (Lsl, 1..=31) => {
                let x = self.opnd(x, typed);
                E::compound(quote!(#x << #k))
            }
            (Lsr, 1..=31) => {
                let x = self.opnd(x, typed);
                E::compound(quote!(#x >> #k))
            }
            (Lsl | Lsr, _) => E::atom(word(0, typed)),
            (Asr, _) => {
                let (x, k) = (self.opnd(x, true), Literal::u32_unsuffixed(n.min(31)));
                E::compound(quote!(((#x as i32) >> #k) as u32))
            }
            (Ror, _) if n & 31 == 0 => self.val(x, typed),
            (Ror, _) => {
                let (x, k) = (self.opnd(x, true), Literal::u32_unsuffixed(n & 31));
                E::atom(quote!(#x.rotate_right(#k)))
            }
        }
    }

    /// `prim::shift(kind, x, n, carry_in).1` for a constant `n`.
    fn carry_by(&self, kind: ShiftType, x: ValueId, n: u32, carry_in: ValueId) -> E {
        use ShiftType::*;
        let i = match (kind, n) {
            (_, 0) => return self.val(carry_in, false),
            (Lsl, 1..=32) => 32 - n,
            (Lsr, 1..=32) => n - 1,
            (Lsl | Lsr, _) => return E::atom(quote!(false)),
            (Asr, _) => n.min(32) - 1,
            (Ror, _) => (n + 31) & 31,
        };
        bit(self.opnd(x, true), i)
    }

    /// The statement that binds the tuple placed at inst `i`, if any.
    pub fn tuple_before(&self, i: usize) -> Option<TokenStream> {
        let t = &self.tuples[self.tuple_at[i]?];
        let n = if matches!(t.key, Key::Adc(..)) { 3 } else { 2 };
        let names = t.slots[..n].iter().map(|s| match s {
            Some(m) => {
                let id = v(ValueId(*m as u32));
                quote!(#id)
            }
            None => quote!(_),
        });
        let call = match t.key {
            Key::Adc(a, b, c) => {
                let (a, b, c) = (self.arg(a), self.arg(b), self.arg(c));
                quote!(prim::add_with_carry(#a, #b, #c))
            }
            Key::MulLong(signed, a, b) => {
                let (a, b) = (self.arg(a), self.arg(b));
                quote!(prim::mul_long(#signed, #a, #b))
            }
            Key::Shift(kind, x, n) => {
                let c = match t.carry_in(self.insts) {
                    Some(c) => self.arg(c),
                    None => quote!(false),
                };
                let (k, x, n) = (ident(kind), self.arg(x), self.arg(n));
                quote!(prim::shift(ShiftType::#k, #x, #n, #c))
            }
        };
        Some(quote!(let (#(#names),*) = #call;))
    }

    /// The statement that prints inst `i`, if it is a value (`None` for
    /// effects, exits and markers; empty if it is printed elsewhere or
    /// not at all).
    pub fn value(&self, i: usize) -> Option<TokenStream> {
        let inst = &self.insts[i];
        let op = &inst.op;
        if op.is_root() && !matches!(op, Op::Load { .. }) {
            return None;
        }
        if self.form[i] != Form::Bound || self.tuple_of[i].is_some() {
            return Some(quote!());
        }
        let e = self.expr(op, false).t;
        let guard = inst.guard.map(|g| self.guard(g));
        // A load nothing uses is still a bus access.
        if self.uses[i] == 0 {
            return Some(match guard {
                Some(g) => quote!(if #g { #e; }),
                None => quote!(#e;),
            });
        }
        let id = v(ValueId(i as u32));
        let (ty, zero) = if is_bit(op) {
            (quote!(bool), quote!(false))
        } else {
            (quote!(u32), quote!(0))
        };
        Some(match guard {
            Some(g) => quote!(let #id: #ty = if #g { #e } else { #zero };),
            None => quote!(let #id: #ty = #e;),
        })
    }

    /// A guard, as an `if`'s condition.
    pub fn guard(&self, g: ValueId) -> TokenStream {
        let e = self.val(g, false);
        if matches!(
            self.insts[g.index()].op,
            Op::Select { .. } | Op::BSelect { .. }
        ) && self.form[g.index()] == Form::Inline
        {
            e.operand()
        } else {
            e.t
        }
    }

    /// The statement an effect performs (exits and markers aside).
    pub fn effect(&self, i: usize) -> TokenStream {
        use Op::*;
        let op = &self.insts[i].op;
        match *op {
            SetReg(r, x) => self.loc.set_reg(r.index(), self.arg(x)),
            SetUserReg(r, x) => {
                let n = Literal::u8_unsuffixed(r.0);
                self.around(
                    Point::Psr,
                    self.arg(x),
                    |x| quote!(m.cpu.set_user_reg(Reg(#n), #x);),
                )
            }
            SetFlag(..) if self.in_run[i] => match &self.flag_run[i] {
                Some(run) => self.flags(run),
                None => quote!(),
            },
            SetFlag(f, x) => match self.loc.flag(f) {
                Some(id) => {
                    let x = self.arg(x);
                    quote!(#id = #x;)
                }
                None => {
                    let (f, x) = (ident(f), self.arg(x));
                    quote!(m.cpu.set_flag(Flag::#f, #x);)
                }
            },
            // Printed on its exit's yield path, by `yield_flags`.
            YieldFlag(..) => quote!(),
            SetCpsr { v: x, mask } => {
                let k = Literal::u8_unsuffixed(mask.0);
                self.around(
                    Point::Psr,
                    self.arg(x),
                    |x| quote!(m.cpu.msr_cpsr(#x, PsrMask(#k));),
                )
            }
            SetSpsr { v: x, mask } => {
                let k = Literal::u8_unsuffixed(mask.0);
                self.around(
                    Point::Psr,
                    self.arg(x),
                    |x| quote!(m.cpu.msr_spsr(#x, PsrMask(#k));),
                )
            }
            Store { width, addr, value } => {
                let (w, a) = (ident(width), self.address(width, addr));
                let x = self.arg(value);
                quote!(m.bus.store(Width::#w, #a, #x);)
            }
            _ => unreachable!("not an effect: {op:?}"),
        }
    }

    /// Statement `s` of argument `x` with what point `p` needs around
    /// it: the argument computed first (it may itself read the CPU).
    fn around(
        &self,
        p: Point,
        x: TokenStream,
        s: impl Fn(TokenStream) -> TokenStream,
    ) -> TokenStream {
        let a = self.loc.sync(p);
        let (before, after) = (a.before, a.after);
        if before.is_empty() && after.is_empty() {
            return s(x);
        }
        let s = s(quote!(x));
        quote!({ let x = #x; #before #s #after })
    }

    /// Expression `e` with what point `p` needs before it (a point that
    /// reloads nothing).
    fn synced(&self, p: Point, e: TokenStream) -> E {
        let a = self.loc.sync(p);
        debug_assert!(a.after.is_empty());
        let before = a.before;
        if before.is_empty() {
            return E::atom(e);
        }
        E::atom(quote!({ #before #e }))
    }

    /// A run of flag writes as one write of the CPSR's flag bits:
    /// `Cpu::set_flag`'s, with every value computed first.
    fn flags(&self, run: &[usize]) -> TokenStream {
        self.cpsr_flags(run.iter().map(|&i| {
            let Op::SetFlag(f, x) = self.insts[i].op else {
                unreachable!()
            };
            (f, x)
        }))
    }

    /// What an exit's yield path writes: the [`Op::YieldFlag`]s at
    /// `yields`, as one write of the CPSR's flag bits (none if empty).
    pub fn yield_flags(&self, yields: &[usize]) -> TokenStream {
        if yields.is_empty() {
            return quote!();
        }
        if self.loc.flags {
            // Into the locals; the yield path writes them back.
            return yields
                .iter()
                .map(|&i| {
                    let Op::YieldFlag(f, x) = self.insts[i].op else {
                        unreachable!()
                    };
                    let (id, x) = (self.loc.flag(f).unwrap(), self.arg(x));
                    quote!(#id = #x;)
                })
                .collect();
        }
        self.cpsr_flags(yields.iter().map(|&i| {
            let Op::YieldFlag(f, x) = self.insts[i].op else {
                unreachable!()
            };
            (f, x)
        }))
    }

    /// Flag values written into the CPSR at once.
    fn cpsr_flags(&self, writes: impl Iterator<Item = (Flag, ValueId)>) -> TokenStream {
        let (mut clear, mut set, mut bits) = (0u32, 0u32, Vec::new());
        for (f, x) in writes {
            let b = f.cpsr_bit();
            clear |= 1 << b;
            match self.insts[x.index()].op {
                Op::Bit(true) => set |= 1 << b,
                Op::Bit(false) => {}
                _ => {
                    let (x, b) = (self.opnd(x, false), Literal::u32_unsuffixed(b));
                    bits.push(quote!((#x as u32) << #b));
                }
            }
        }
        let clear = word(!clear, false);
        let set = (set != 0).then(|| word(set, false)).into_iter();
        quote!(m.cpu.cpsr = m.cpu.cpsr & #clear #(| #set)* #(| #bits)*;)
    }
}

/// `(x >> i) & 1 != 0`.
fn bit(x: TokenStream, i: u32) -> E {
    if i == 0 {
        return E::compound(quote!(#x & 1 != 0));
    }
    let i = Literal::u32_unsuffixed(i);
    E::compound(quote!((#x >> #i) & 1 != 0))
}

fn is_read(op: &Op) -> bool {
    use Op::*;
    matches!(
        op,
        GetReg(_) | GetUserReg(_) | GetFlag(_) | GetCpsr | GetSpsr
    )
}

/// Whether running `w` may change what `read` reads (or anything: an exit
/// leaves the block).
fn changes(w: &Op, read: &Op) -> bool {
    use Op::*;
    match (w, read) {
        // A mode change rebanks everything.
        (SetCpsr { .. } | Exit(_), _) => true,
        (SetReg(a, _), GetReg(b)) => a == b,
        // The user bank and the current one may be the same registers.
        (SetReg(..) | SetUserReg(..), GetUserReg(_)) | (SetUserReg(..), GetReg(_)) => true,
        (SetFlag(a, _), GetFlag(b)) => a == b,
        (SetFlag(..), GetCpsr) => true,
        // In user and system mode the SPSR read is the CPSR.
        (SetSpsr { .. } | SetFlag(..), GetSpsr) => true,
        _ => false,
    }
}

/// Runs of flag writes printed as one CPSR write, each at its last
/// write: two or more under one guard, of different flags, with only
/// pure values between them. The values move after whatever is between,
/// and the writes after the values, so nothing between may read the CPU
/// or touch the bus.
fn flag_runs(insts: &[Inst], stall_before: &[bool]) -> Vec<Option<Vec<usize>>> {
    let mut runs = vec![None; insts.len()];
    let mut i = 0;
    while i < insts.len() {
        let Op::SetFlag(..) = insts[i].op else {
            i += 1;
            continue;
        };
        let (guard, mut run, mut flags) = (insts[i].guard, vec![i], 0u8);
        let mut k = i;
        loop {
            if let Op::SetFlag(f, _) = insts[k].op {
                flags |= 1 << f.index();
            }
            k += 1;
            let Some(next) = insts.get(k) else { break };
            if stall_before[k] {
                break;
            }
            match next.op {
                Op::SetFlag(f, _) if next.guard == guard && flags & 1 << f.index() == 0 => {
                    run.push(k)
                }
                ref op if is_read(op) => break,
                ref op if op.is_root() => break,
                _ => {}
            }
        }
        let last = *run.last().unwrap();
        if run.len() > 1 {
            runs[last] = Some(run);
        }
        i = last + 1;
    }
    runs
}

/// The operands `op`'s printed form names: a shift by a constant may drop
/// its value or its carry in, and leaves out the amount (a literal).
fn printed_operands(insts: &[Inst], op: &Op) -> Vec<ValueId> {
    use ShiftType::*;
    match *op {
        Op::Shift { kind, v, amount } => match const_amount(insts, amount) {
            None => vec![v, amount],
            Some(n) if n >= 32 && matches!(kind, Lsl | Lsr) => vec![],
            Some(_) => vec![v],
        },
        Op::ShiftCarry {
            kind,
            v,
            amount,
            carry_in,
        } => match const_amount(insts, amount) {
            None => vec![v, amount, carry_in],
            Some(0) => vec![carry_in],
            Some(n) if n > 32 && matches!(kind, Lsl | Lsr) => vec![],
            Some(_) => vec![v],
        },
        // The exit's target is printed (or not) by its plan; counting it
        // keeps a value it names bound.
        _ => op.operands(),
    }
}
