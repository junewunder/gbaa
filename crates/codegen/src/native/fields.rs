// Condemned: the new lifter (crates/lifter) replaces this; issue #185 deletes it. Only fix bugs.
//! Accesses as named fields, from the source map's types (unit
//! `native/lift-typed-access`): a load or store through a pointer the
//! value sets can't place prints `g.get(Ref::<t::Kirby>::new(r4).hp())`,
//! not `ld16(g, r4.wrapping_add(0x54) & !1)`.
//!
//! Nothing here proves where a pointer points. A pointer's type is taken
//! from the game's names files (`gbaa-lift --names DIR`, a decomp's DWARF
//! through `pret-names`) and carried through its function:
//!
//! - **Seeds.** A parameter the function's prototype makes a pointer
//!   (r0-r3 at entry); a constant address in a typed datum; a pointer
//!   field loaded through a typed pointer; r0 after a call to a function
//!   whose prototype returns a pointer; and, where the flow has nothing,
//!   the DWARF variable a register is the home of (`[locals]`), if it is
//!   a pointer. The last is what types most of a game whose objects come
//!   out of a task's data by arithmetic (the Amazing Mirror's
//!   `TaskGetStructPtr`): agbcc keeps `kirby` in one register for its
//!   scope.
//! - **Steps.** A typed pointer plus or minus a constant is that many
//!   bytes on in its object; plus anything else, an element of the array
//!   there, or the same place in another object of its type (`p + i`).
//!   An access through `p + i * s`, `s` the size of that array's
//!   elements or of `p`'s type, prints the element by its index
//!   (`.idx(i)`, `.add(i)`; [`pointer_indexed`], native/lift-index-names);
//!   through `p + i * s + j * s2`, an element of an array inside that one
//!   too (`.idx(i).idx(j)`, C's `gEvolutionTable[species][i]`;
//!   readable/index-fold). The sum is followed through subtracts as well
//!   (`(i << 3) - i`) and the constants added to `p` print in the path,
//!   not on `p`. A register the sum reads that an earlier block set to a
//!   constant, or to a multiple of another register this block reads
//!   (`r6 = species << 2` before a loop), counts as that
//!   ([`super::reg_facts`]; readable/index-fold-cross-block); where the
//!   block doesn't read the other register, a load's or store's index is
//!   that register's local ([`Leaf::Reg`]; `r1 = i * 68` in a loop's
//!   first block, `gSprites[i]` after an `if`;
//!   readable/index-fold-unread-register). agbcc's
//!   narrowing and scaling of a `u8` in one pair of shifts,
//!   `(i << 24) >> 22`, is `(i as u8) * 4`: the index prints
//!   `u32::from(i as u8)` ([`Indexed::narrow`];
//!   readable/index-fold-narrowed).
//!   A word a frame's local slot holds ([`super::frame`]) is what every
//!   store to the slot stored.
//! - **Joins.** Over the function's blocks, forwards: a register is
//!   typed at a block's start where every way in agrees. A call keeps
//!   r4-r11 (AAPCS) and gives r0 its callee's type.
//!
//! **A wrong type changes no byte read.** The printed access calls the
//! same `ld*`/`st*` on the same address as the untyped one: the accessors
//! ([`crate::types::Types::markers`]) only add the
//! field's offset, which is the constant the code added. So nothing is
//! checked at run time, and the type is a label: a temporary in a
//! variable's register that happens to be dereferenced at one of its
//! type's fields prints as that field. Only an access that lands on a
//! field, or inside one, is printed typed. Which of the bitfields sharing
//! bytes an access is, by the bits it changes or reads, is
//! [`super::bitfields`]'.

use std::collections::BTreeMap;

use analysis::ir::{BinOp, Inst, Op, ValueId};
use armv4t::sem::{ShiftType, Width};

use super::reg_facts::{self, Fact, Known};
use crate::names::{Home, Local};
use crate::types::{Step, Ty, Types};

/// What the names files give the lift's types.
#[derive(Clone, Debug, Default)]
pub struct Maps {
    pub types: Types,
    /// Each function's DWARF variables, by its key.
    pub locals: BTreeMap<u32, Vec<Local>>,
}

/// A value that is an address `off` bytes into a `ty`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct At {
    pub ty: Ty,
    pub off: u32,
}

/// What follows an exit, for the flow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    /// The registers as they are.
    Jump,
    /// A call returned: r0-r3, r12 and lr are the callee's, r0 its
    /// prototype's (`Some`: the callee's key).
    Call(Option<u32>),
}

type Regs = [Option<At>; 16];

/// A typed access whose address is a typed pointer plus a value scaled
/// by a constant, and maybe a constant on top (`base + i * s + c`;
/// native/lift-index-names): what prints it as an element,
/// `.idx(i)` or `.add(i)` ([`pointer_indexed`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Indexed {
    /// The pointer, and where it points.
    pub base: ValueId,
    pub at: At,
    /// The index, and the bytes one step of it is.
    pub i: Leaf,
    pub s: u32,
    /// The constants added, in the scaled sum or after, less those taken
    /// off (two's complement): where the element is, with the base.
    pub c: u32,
    /// A second index into an array inside the first's element, and the
    /// bytes one step of it is (`base + i * s + j * s2 + c`,
    /// `gEvolutionTable[species][i]`; readable/index-fold).
    pub j: Option<(Leaf, u32)>,
    /// The index is `i`'s low 8 or 16 bits, not the whole of it: agbcc
    /// narrows and scales a `u8` in one pair of shifts, `(i << 24) >> 22`
    /// for `(i as u8) * 4` (readable/index-fold-narrowed). Printed
    /// `u32::from(i as u8)` ([`index_text`]), one term: the same word.
    pub narrow: Option<u32>,
}

/// An index of an [`Indexed`]: a value of its block's, or a register's
/// value coming into the block where no value of the block's reads it
/// before the access (readable/index-fold-unread-register): `r1 = r2 *
/// 68` in a loop's first block, `gSprites[r2]` blocks later. The printer
/// names the register's local (`r2`), which holds that value there:
/// [`flow_stepped`] takes only a register live into the block (so every
/// write reaching it prints as the local's own), unwritten in it before
/// the access, and only for a load's or store's address (which print
/// where they are, so the read can't move past a write).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Leaf {
    Val(ValueId),
    Reg(u8),
}

impl Leaf {
    /// The value, where it is one.
    pub fn val(self) -> Option<ValueId> {
        match self {
            Leaf::Val(v) => Some(v),
            Leaf::Reg(_) => None,
        }
    }
}

/// `i` (the printed [`Indexed::i`], an operand) as the index it is:
/// narrowed to its low bits where [`Indexed::narrow`] says so.
pub fn index_text(x: &Indexed, i: &str) -> String {
    match x.narrow {
        Some(8) => format!("u32::from({})", super::casts::cast(i, "u8")),
        Some(16) => format!("u32::from({})", super::casts::cast(i, "u16")),
        _ => i.to_string(),
    }
}

/// What [`flow`] finds: by block (an index into its `blocks`) and inst,
/// each typed access's place, and those that index an element.
#[derive(Clone, Debug, Default)]
pub struct Flow {
    pub access: BTreeMap<(usize, usize), At>,
    pub index: BTreeMap<(usize, usize), Indexed>,
    /// The values (adds) that are a typed pointer plus a scaled index,
    /// an element's address however it is used (native/lift-element-address;
    /// [`address_indexed`]).
    pub value: BTreeMap<(usize, usize), Indexed>,
    /// The reads of a pointer a `for` steps beside its variable
    /// ([`Steps`]): each the element it is, with itself as base and
    /// index (the printer names both).
    pub stepped: BTreeMap<(usize, usize), Indexed>,
}

/// Pointers a `for` steps beside its variable, printed as the element
/// they are (unit `native/lift-for-index`): by block (an index into
/// `blocks`) and register, the bytes one round steps it; and the steps'
/// `SetReg`s, by block and inst, which the flow leaves out, as the
/// printed code does: the register keeps its value from before the loop,
/// what it points at there.
#[derive(Clone, Debug, Default)]
pub struct Steps {
    pub reads: BTreeMap<(usize, usize), u32>,
    pub skip: std::collections::BTreeSet<(usize, usize)>,
}

/// The typed accesses of one function: by block (an index into
/// `blocks`) and inst, where the address is in its object, and the ones
/// that are a typed pointer plus a scaled index ([`Flow`]).
///
/// `blocks[0]` is the entry. `out(b, i)` says where the exit at inst `i`
/// of block `b` goes on in the function; `slot(b, i)` names the frame's
/// local slot the access there is of, if it is one.
pub fn flow(
    maps: &Maps,
    entry: u32,
    blocks: &[&[Inst]],
    out: impl Fn(usize, usize) -> Vec<(usize, After)>,
    slot: impl Fn(usize, usize) -> Option<i32>,
) -> Flow {
    flow_stepped(maps, entry, blocks, out, slot, &Steps::default(), &[])
}

/// [`flow`], with the pointers `steps` names stepped beside a `for`'s
/// variable: each read of one is an element ([`Flow::stepped`]), and an
/// access through it, or it plus a constant, indexes that element.
/// `named[b]` (bit `n` for rN; none past its end) are the registers
/// whose local holds their value at block `b`'s start, as printed: an
/// access's index may be one of them where the block doesn't read it
/// before ([`Leaf::Reg`]; readable/index-fold-unread-register).
pub fn flow_stepped(
    maps: &Maps,
    entry: u32,
    blocks: &[&[Inst]],
    out: impl Fn(usize, usize) -> Vec<(usize, After)>,
    slot: impl Fn(usize, usize) -> Option<i32>,
    steps: &Steps,
    named: &[u16],
) -> Flow {
    let t = &maps.types;
    let locals = maps.locals.get(&entry).map_or(&[][..], Vec::as_slice);
    // What each variable points at, if it is a pointer.
    let pointees: Vec<Option<Ty>> = locals
        .iter()
        .map(|l| match l.home {
            Home::Reg(_) => t.pointee(l.ty.as_deref()?),
            Home::Slot(_) => None,
        })
        .collect();
    // A pointer variable whose home is `r` at `pc`: the narrowest scope.
    let local = |r: usize, pc: u32, next: u32| -> Option<At> {
        let n = (0..locals.len())
            .filter(|&n| {
                let l = &locals[n];
                l.home == Home::Reg(r as u8) && l.from <= next && pc < l.to
            })
            .min_by_key(|&n| locals[n].to - locals[n].from)?;
        pointees[n].clone().map(|ty| At { ty, off: 0 })
    };
    let mut ins: Vec<Option<Regs>> = vec![None; blocks.len()];
    let mut start: Regs = Default::default();
    if let Some(p) = t.proto_of(entry) {
        for (r, a) in p.args.iter().enumerate() {
            if let Some((_, Some(ty))) = a {
                start[r] = Some(At {
                    ty: ty.clone(),
                    off: 0,
                });
            }
        }
    }
    if !blocks.is_empty() {
        ins[0] = Some(start);
    }
    // A slot's word: unset, or what every store to it stored.
    let mut slots: BTreeMap<i32, Option<At>> = BTreeMap::new();
    let mut access = BTreeMap::new();
    let mut index = BTreeMap::new();
    let mut value = BTreeMap::new();
    let mut stepped = BTreeMap::new();
    // What each block's registers hold on the way in, as sums of each
    // other (readable/index-fold-cross-block).
    let facts = reg_facts::flow(blocks, &out, &steps.skip);
    for round in 0.. {
        let mut changed = false;
        access.clear();
        index.clear();
        value.clear();
        stepped.clear();
        for b in 0..blocks.len() {
            let Some(mut regs) = ins[b].clone() else {
                continue;
            };
            let insts = blocks[b];
            let known = Known::of(insts, facts[b]);
            // The registers an access's index may name unread.
            let unread = named.get(b).copied().unwrap_or(0);
            let mut vt: Vec<Option<At>> = vec![None; insts.len()];
            let mut pc = 0u32;
            let konst = |x: ValueId| literal(insts, x);
            for (i, inst) in insts.iter().enumerate() {
                match inst.op {
                    Op::Insn(a) => pc = a,
                    Op::Const(c) | Op::Pool(c) => {
                        vt[i] = t.global_at(c).map(|(k, ty)| At {
                            ty: ty.clone(),
                            off: c - k,
                        });
                    }
                    Op::GetReg(r) => {
                        vt[i] = regs[r.index()].clone().or_else(|| local(r.index(), pc, pc));
                        if let Some(&s) = steps.reads.get(&(b, r.index()))
                            && let Some(at) = &vt[i]
                        {
                            let v = ValueId(i as u32);
                            stepped.insert(
                                (b, i),
                                Indexed {
                                    base: v,
                                    at: at.clone(),
                                    i: Leaf::Val(v),
                                    s,
                                    c: 0,
                                    j: None,
                                    narrow: None,
                                },
                            );
                        }
                    }
                    Op::Bin(op @ (BinOp::Add | BinOp::Sub), x, y) => {
                        let (tx, ty) = (&vt[x.index()], &vt[y.index()]);
                        vt[i] = match (tx, ty, konst(x), konst(y), op) {
                            (Some(p), None, _, Some(c), BinOp::Add) => moved(t, p, c),
                            (None, Some(p), Some(c), _, BinOp::Add) => moved(t, p, c),
                            (Some(p), None, _, Some(c), BinOp::Sub) => {
                                moved(t, p, c.wrapping_neg())
                            }
                            (Some(p), None, _, None, BinOp::Add) => Some(indexed(t, p)),
                            (None, Some(p), None, _, BinOp::Add) => Some(indexed(t, p)),
                            _ => None,
                        };
                        if op == BinOp::Add
                            && let Some(x) = index_of(insts, &vt, &known, ValueId(i as u32), 0, i)
                        {
                            value.insert((b, i), x);
                        }
                    }
                    // A typed word load's rotate, which its typed `get`
                    // prints without (native/lift-aligned-loads): the
                    // pointer it loaded.
                    Op::Shift { v, amount, .. }
                        if vt[v.index()].is_some()
                            && super::aligned::load_shift(insts, v, amount).is_some() =>
                    {
                        vt[i] = vt[v.index()].clone();
                    }
                    // Thumb's `adds rd, rn, #k` and `mov rd, rn` (`adds
                    // rd, rn, #0`), `subs` as `a + !b + 1`: an add with
                    // a known carry in.
                    Op::Adc { a, b: y, c } => {
                        let carry = match insts[c.index()].op {
                            Op::Bit(c) => Some(u32::from(c)),
                            _ => None,
                        };
                        // The other operand as a constant: itself, or the
                        // complement of one.
                        let k = |x: ValueId| match insts[x.index()].op {
                            Op::Not(z) => konst(z).map(|c| !c),
                            _ => konst(x),
                        };
                        let (ta, tb) = (&vt[a.index()], &vt[y.index()]);
                        vt[i] = match (ta, tb, carry) {
                            (Some(p), None, Some(c)) => match k(y) {
                                Some(n) => moved(t, p, n.wrapping_add(c)),
                                None => Some(indexed(t, p)),
                            },
                            (None, Some(p), Some(c)) => match k(a) {
                                Some(n) => moved(t, p, n.wrapping_add(c)),
                                None => Some(indexed(t, p)),
                            },
                            _ => None,
                        };
                        if let Some(x) = index_of(insts, &vt, &known, ValueId(i as u32), 0, i) {
                            value.insert((b, i), x);
                        }
                    }
                    Op::Load { width, addr } => {
                        if let Some(s) = slot(b, i) {
                            vt[i] = slots.get(&s).cloned().flatten();
                        } else if let Some(p) = &vt[addr.index()] {
                            access.insert((b, i), p.clone());
                            if let Some(x) = stepped_at(insts, &stepped, b, addr)
                                .or_else(|| index_of(insts, &vt, &known, addr, unread, i))
                            {
                                index.insert((b, i), x);
                            }
                            if width == Width::Word
                                && let Some((_, Ty::Ptr(to))) = t.walk(&p.ty, p.off, 4, None)
                            {
                                vt[i] = Some(At { ty: *to, off: 0 });
                            }
                        }
                    }
                    Op::Store { addr, value, .. } => {
                        if let Some(s) = slot(b, i) {
                            let v = vt[value.index()].clone();
                            let new = match slots.get(&s) {
                                None => v,
                                Some(old) if *old == v => v,
                                Some(_) => None,
                            };
                            if slots.get(&s) != Some(&new) {
                                slots.insert(s, new);
                                changed = true;
                            }
                        } else if let Some(p) = &vt[addr.index()] {
                            access.insert((b, i), p.clone());
                            if let Some(x) = stepped_at(insts, &stepped, b, addr)
                                .or_else(|| index_of(insts, &vt, &known, addr, unread, i))
                            {
                                index.insert((b, i), x);
                            }
                        }
                    }
                    Op::SetReg(..) if steps.skip.contains(&(b, i)) => {}
                    Op::SetReg(r, v) => {
                        let r = r.index();
                        // The flow has nothing: the variable whose home
                        // the register is from here, if the value could
                        // be a pointer.
                        if vt[v.index()].is_none() && pointerish(&insts[v.index()].op) {
                            vt[v.index()] = local(r, pc, pc + 4);
                        }
                        let new = vt[v.index()].clone();
                        regs[r] = match inst.guard {
                            Some(_) if regs[r] != new => None,
                            _ => new,
                        };
                    }
                    Op::Exit(_) => {
                        for (s, after) in out(b, i) {
                            let mut next = regs.clone();
                            if let After::Call(callee) = after {
                                for r in [0, 1, 2, 3, 12, 14] {
                                    next[r] = None;
                                }
                                next[0] = callee
                                    .and_then(|k| t.proto_of(k))
                                    .and_then(|p| p.ret.clone())
                                    .map(|ty| At { ty, off: 0 });
                            }
                            let joined = match &ins[s] {
                                None => next,
                                Some(old) => {
                                    let mut j = old.clone();
                                    for r in 0..16 {
                                        if j[r] != next[r] {
                                            j[r] = None;
                                        }
                                    }
                                    j
                                }
                            };
                            if ins[s].as_ref() != Some(&joined) {
                                ins[s] = Some(joined);
                                changed = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        // Every state only loses types but a slot's first, so this ends;
        // the cap is for a mistake.
        if !changed || round > 64 {
            break;
        }
    }
    Flow {
        access,
        index,
        value,
        stepped,
    }
}

/// `addr` as a stepped pointer's read ([`Steps`]) plus maybe a constant:
/// that element, `c` bytes in.
fn stepped_at(
    insts: &[Inst],
    stepped: &BTreeMap<(usize, usize), Indexed>,
    b: usize,
    addr: ValueId,
) -> Option<Indexed> {
    let konst = |x: ValueId| literal(insts, x);
    let read = |x: ValueId| stepped.get(&(b, x.index()));
    if let Some(x) = read(addr) {
        return Some(x.clone());
    }
    let (x, y) = match insts[addr.index()].op {
        Op::Bin(BinOp::Add, x, y) => (x, y),
        Op::Adc { a, b: y, c } if insts[c.index()].op == Op::Bit(false) => (a, y),
        _ => return None,
    };
    let (p, c) = match (read(x), read(y)) {
        (Some(p), None) => (p, konst(y)?),
        (None, Some(p)) => (p, konst(x)?),
        _ => return None,
    };
    Some(Indexed { c, ..p.clone() })
}

/// `addr` as `base + i * s + c`: a typed pointer plus a value the block
/// doesn't know scaled by a constant (through shifts left, multiplies
/// and adds of it to itself: `((i << 2) + i) << 3` is `i * 40`), and
/// maybe constants added or taken off, in the scaled sum or after; `c`
/// all of them.
fn indexed_at(insts: &[Inst], vt: &[Option<At>], addr: ValueId) -> Option<Indexed> {
    let konst = |x: ValueId| literal(insts, x);
    let no_carry = |c: ValueId| insts[c.index()].op == Op::Bit(false);
    // The two operands of an add, with no carry in.
    let add = |x: ValueId| match insts[x.index()].op {
        Op::Bin(BinOp::Add, a, b) => Some((a, b)),
        Op::Adc { a, b, c } if no_carry(c) => Some((a, b)),
        _ => None,
    };
    // A small constant on top (not an address the types place).
    let small = |x: ValueId| konst(x).filter(|_| vt[x.index()].is_none());
    let (sum, c) = match add(addr) {
        Some((x, y)) => match (small(x), small(y)) {
            (None, Some(c)) if vt[x.index()].is_some() => (x, c),
            (Some(c), None) if vt[y.index()].is_some() => (y, c),
            _ => (addr, 0),
        },
        None => (addr, 0),
    };
    let (x, y) = add(sum)?;
    let (base, other) = match (&vt[x.index()], &vt[y.index()]) {
        (Some(_), None) => (x, y),
        (None, Some(_)) => (y, x),
        _ => return None,
    };
    if konst(other).is_some() {
        return None;
    }
    // A constant taken off the scaled index (`(i - 1) * s` folded to
    // `i * s - s`; Thumb's `subs` is `a + !k + 1`).
    let (other, less) = match insts[other.index()].op {
        Op::Bin(BinOp::Sub, m, k) if let Some(k) = konst(k) => (m, k),
        Op::Adc { a, b, c } if insts[c.index()].op == Op::Bit(true) => match insts[b.index()].op {
            Op::Not(k) if let Some(k) = konst(k) => (a, k),
            _ => (other, 0),
        },
        _ => (other, 0),
    };
    let (k, i) = linear(insts, other, 8);
    let (i, s) = i?;
    if s == 0 || konst(i).is_some() {
        return None;
    }
    // The constants in the sum go with the one on top: [`element`]
    // finds the element they land in.
    Some(Indexed {
        base,
        at: vt[base.index()].clone()?,
        i: Leaf::Val(i),
        s,
        c: c.wrapping_add(k).wrapping_sub(less),
        j: None,
        narrow: None,
    })
}

/// `x` if it is a literal or a pool word.
pub(super) fn literal(insts: &[Inst], x: ValueId) -> Option<u32> {
    match insts[x.index()].op {
        Op::Const(c) | Op::Pool(c) => Some(c),
        _ => None,
    }
}

/// `x` as `c + leaf * s`: `(c, Some((leaf, s)))`, or `(c, None)` for a
/// constant. Through adds with no carry in, shifts left and multiplies
/// by constants, `depth` deep; a sum of two other values is a leaf.
fn linear(insts: &[Inst], x: ValueId, depth: u32) -> (u32, Option<(ValueId, u32)>) {
    let leaf = (0, Some((x, 1)));
    if depth == 0 {
        return leaf;
    }
    let lin = |y: ValueId| linear(insts, y, depth - 1);
    let konst = |y: ValueId| literal(insts, y);
    let sum = |a: ValueId, b: ValueId| {
        let ((ca, ta), (cb, tb)) = (lin(a), lin(b));
        let c = ca.wrapping_add(cb);
        match (ta, tb) {
            (None, t) | (t, None) => (c, t),
            (Some((la, sa)), Some((lb, sb))) if la == lb => (c, Some((la, sa.wrapping_add(sb)))),
            _ => leaf,
        }
    };
    let scale = |y: ValueId, k: u32| {
        let (c, t) = lin(y);
        (c.wrapping_mul(k), t.map(|(l, s)| (l, s.wrapping_mul(k))))
    };
    match insts[x.index()].op {
        Op::Const(c) | Op::Pool(c) => (c, None),
        Op::Bin(BinOp::Add, a, b) => sum(a, b),
        Op::Adc { a, b, c } if insts[c.index()].op == Op::Bit(false) => sum(a, b),
        Op::Shift {
            kind: ShiftType::Lsl,
            v,
            amount,
        } => match konst(amount).map(|n| n & 0xFF) {
            Some(n) if n < 32 => scale(v, 1 << n),
            _ => leaf,
        },
        Op::Bin(BinOp::Mul, a, b) => match (konst(a), konst(b)) {
            (_, Some(k)) => scale(a, k),
            (Some(k), _) => scale(b, k),
            _ => leaf,
        },
        _ => leaf,
    }
}

/// `addr` as an element ([`Indexed`]): [`indexed_sum`]'s, which follows
/// the sum further (`(i * 5 + j) * 8` is two indices, `(i * 4 - i) * 4`
/// one step of 12; readable/index-fold); else [`indexed_at`]'s, whose
/// index may be a sum of two (`(i + j) * 8`), its base peeled of the
/// constants added to a typed pointer ([`peel`]). `regs` as
/// [`affine`]'s, for the access at inst `at`.
fn index_of(
    insts: &[Inst],
    vt: &[Option<At>],
    known: &Known,
    addr: ValueId,
    regs: u16,
    at: usize,
) -> Option<Indexed> {
    indexed_sum(insts, vt, known, addr, regs, at)
        .or_else(|| indexed_at(insts, vt, addr).map(|x| peel(insts, vt, x)))
}

/// `x` with its base the typed pointer the base adds constants to (`p`
/// for `p + 0x61e`), the constants in `c`: the same address, printed
/// from `p` (`Ref::<t::View>::new(p).ids().idx(i)`, not
/// `Ref::<t::View>::to(p.wrapping_add(0x61e), 0x61e).ids().idx(i)`).
fn peel(insts: &[Inst], vt: &[Option<At>], mut x: Indexed) -> Indexed {
    while let Some((p, k)) = plus_const(insts, vt, x.base) {
        x.c = x.c.wrapping_add(k);
        x.at = vt[p.index()].clone().expect("typed");
        x.base = p;
    }
    x
}

/// `v` as a typed pointer plus a constant that isn't itself one (two's
/// complement for one taken off): an add, or Thumb's `adds`/`subs`.
fn plus_const(insts: &[Inst], vt: &[Option<At>], v: ValueId) -> Option<(ValueId, u32)> {
    let konst = |x: ValueId| match insts[x.index()].op {
        Op::Const(c) | Op::Pool(c) if vt[x.index()].is_none() => Some(c),
        _ => None,
    };
    let typed = |x: ValueId| vt[x.index()].is_some();
    match insts[v.index()].op {
        Op::Bin(BinOp::Add, a, b) | Op::Adc { a, b, .. }
            if matches!(insts[v.index()].op, Op::Bin(..))
                || matches!(insts[v.index()].op, Op::Adc { c, .. } if insts[c.index()].op == Op::Bit(false)) =>
        {
            match (konst(a), konst(b)) {
                (None, Some(k)) if typed(a) => Some((a, k)),
                (Some(k), None) if typed(b) => Some((b, k)),
                _ => None,
            }
        }
        Op::Bin(BinOp::Sub, a, b) if typed(a) => Some((a, konst(b)?.wrapping_neg())),
        Op::Adc { a, b, c } if typed(a) && insts[c.index()].op == Op::Bit(true) => {
            match insts[b.index()].op {
                Op::Not(k) => Some((a, konst(k)?.wrapping_neg())),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `x` as a constant plus values scaled by constants, `(c, [(leaf,
/// s)…])`, through adds, subtracts (Thumb's `a + !b + 1` too), shifts
/// left and multiplies by constants, `depth` deep: `((i << 3) - i) << 2`
/// is `i * 28` ([`reg_facts::affine_by`]). A typed constant is a leaf,
/// not a number; a typed pointer's sums are followed like any other's,
/// down to the pointer. An untyped register read the block knows on the
/// way in ([`reg_facts::Known`]; readable/index-fold-cross-block) is its
/// constant, or its multiple of another register the block reads before
/// `x` (`r6 = species << 2` in an earlier block: `species * 4`), or of
/// one of `regs` (bit `n` for rN) the block doesn't read before `x` nor
/// write before inst `at`, the access: that register's value coming in
/// ([`Leaf::Reg`]; readable/index-fold-unread-register). A plain
/// copy or offset stays the register it is. A logical shift right of a
/// shift left by 24 or 16 by less is a narrowed leaf scaled up
/// (`(i << 24) >> 22` is `(i as u8) * 4`; readable/index-fold-narrowed):
/// the block's own `(i << 24) >> 24` where it has one before, else `i`
/// narrowed; a leaf is `(value, bits kept)`, 32 for the whole value. The same
/// leaf's scales are summed; `None` past four leaves.
fn affine(
    insts: &[Inst],
    vt: &[Option<At>],
    known: &Known,
    x: ValueId,
    depth: u32,
    regs: u16,
    at: usize,
) -> Option<reg_facts::Sum<(Leaf, u32)>> {
    let fact = |y: ValueId| known.fact(insts, y).filter(|_| vt[y.index()].is_none());
    let plain = |y: ValueId| literal(insts, y);
    let pre = |y: ValueId| match insts[y.index()].op {
        Op::Const(_) | Op::Pool(_) if vt[y.index()].is_some() => {
            Some((0, vec![((Leaf::Val(y), 32), 1)]))
        }
        Op::GetReg(_) => match fact(y)? {
            Fact::Const(k) => Some((k, Vec::new())),
            Fact::Lin { y: r, s, c } if s > 1 => {
                let leaf = match known.gets[usize::from(r)].filter(|g| g.index() < x.index()) {
                    Some(g) => Leaf::Val(g),
                    None if regs & 1 << r != 0
                        && !insts[..at].iter().any(
                            |i| matches!(i.op, Op::SetReg(q, _) if q.index() == usize::from(r)),
                        ) =>
                    {
                        Leaf::Reg(r)
                    }
                    None => return None,
                };
                Some((c, vec![((leaf, 32), s)]))
            }
            Fact::Lin { .. } => None,
        },
        Op::Shift {
            kind: ShiftType::Lsr,
            v: hi,
            amount,
        } => {
            let n = plain(amount)?;
            let Op::Shift {
                kind: ShiftType::Lsl,
                v: z,
                amount: m,
            } = insts[hi.index()].op
            else {
                return None;
            };
            let m = plain(m)?;
            // `(i << 24) >> 24` alone is the narrowed value, a leaf.
            if !matches!(m, 16 | 24) || n == 0 || n >= m || vt[z.index()].is_some() {
                return None;
            }
            // The block's own narrowing of `z` before, if it has one: it
            // prints by its name.
            let had = (0..y.index()).map(|w| ValueId(w as u32)).find(|&w| {
                matches!(insts[w.index()].op, Op::Shift { kind: ShiftType::Lsr, v: h, amount }
                    if plain(amount) == Some(m)
                        && matches!(insts[h.index()].op, Op::Shift { kind: ShiftType::Lsl, v, amount }
                            if v == z && plain(amount) == Some(m)))
            });
            let leaf = had.map_or((Leaf::Val(z), 32 - m), |w| (Leaf::Val(w), 32));
            Some((0, vec![(leaf, 1 << (m - n))]))
        }
        _ => None,
    };
    let konst = |y: ValueId| match insts[y.index()].op {
        Op::Const(c) | Op::Pool(c) => Some(c),
        _ => match fact(y)? {
            Fact::Const(k) => Some(k),
            Fact::Lin { .. } => None,
        },
    };
    reg_facts::affine_by(
        insts,
        x,
        depth,
        &pre,
        &|y| Some((0, vec![((Leaf::Val(y), 32), 1)])),
        &konst,
    )
}

/// `addr` as `base + i * s + c`, or `base + i * s + j * s2 + c` (`s >
/// s2`), from its sum ([`affine`]): one typed pointer, one or two other
/// values scaled up (by more than nothing, less than half the space),
/// constants (readable/index-fold). [`element`] finds whether an array
/// of such elements, and one inside it, is there.
fn indexed_sum(
    insts: &[Inst],
    vt: &[Option<At>],
    known: &Known,
    addr: ValueId,
    regs: u16,
    at: usize,
) -> Option<Indexed> {
    let (c, terms) = affine(insts, vt, known, addr, 10, regs, at)?;
    let mut base = None;
    let mut idx = Vec::new();
    for ((l, bits), s) in terms {
        match l {
            Leaf::Val(v) if vt[v.index()].is_some() && bits == 32 => {
                if s != 1 || base.is_some() {
                    return None;
                }
                base = Some(v);
            }
            Leaf::Val(v) if matches!(insts[v.index()].op, Op::Const(_) | Op::Pool(_)) => {
                return None;
            }
            _ if s as i32 <= 0 => return None,
            _ => idx.push((l, bits, s)),
        }
    }
    let base = base?;
    idx.sort_by_key(|&(_, _, s)| std::cmp::Reverse(s));
    let whole = |bits: u32| bits == 32;
    // A narrowed second index has no way to print yet: only the first's.
    let (i, narrow, s, j) = match idx[..] {
        [(i, b, s)] => (i, b, s, None),
        [(i, b, s), (j, b2, s2)] if s > s2 && whole(b2) => (i, b, s, Some((j, s2))),
        _ => return None,
    };
    Some(Indexed {
        base,
        at: vt[base.index()].clone()?,
        i,
        s,
        c,
        j,
        narrow: (!whole(narrow)).then_some(narrow),
    })
}

/// Whether a value of `op` could be a pointer: not a narrow load, a
/// shift, a small constant or a bit.
fn pointerish(op: &Op) -> bool {
    match *op {
        Op::Load { width, .. } => width == Width::Word,
        Op::GetReg(_)
        | Op::Bin(BinOp::Add | BinOp::Sub, ..)
        | Op::Adc { .. }
        | Op::Select { .. } => true,
        Op::Const(c) | Op::Pool(c) => c >= 0x0200_0000,
        _ => false,
    }
}

/// `p` moved `c` bytes (two's complement): still in its object, or
/// nothing.
fn moved(t: &Types, p: &At, c: u32) -> Option<At> {
    let off = p.off.wrapping_add(c);
    (off < t.size(&p.ty).max(1)).then(|| At {
        ty: p.ty.clone(),
        off,
    })
}

/// `p` plus an amount the block doesn't know: an element of the array at
/// `p`, or the same place in another `p.ty` (`p + i`).
fn indexed(t: &Types, p: &At) -> At {
    let (mut ty, mut off) = (&p.ty, p.off);
    loop {
        match ty {
            Ty::Array(e, _) => {
                let es = t.size(e).max(1);
                return At {
                    ty: (**e).clone(),
                    off: off % es,
                };
            }
            Ty::Named(_) => match t.field_at(ty, off) {
                Some((f, o)) => (ty, off) = (f, o),
                None => return p.clone(),
            },
            _ => return p.clone(),
        }
    }
}

/// `ty` as the lifted crate writes it: a marker of the `t` module, an
/// integer, an array, a `Ref`.
pub fn rust(t: &Types, ty: &Ty) -> String {
    match ty {
        Ty::U8 => "u8".into(),
        Ty::U16 => "u16".into(),
        Ty::U32 => "u32".into(),
        Ty::I8 => "i8".into(),
        Ty::I16 => "i16".into(),
        Ty::I32 => "i32".into(),
        Ty::Ptr(to) => format!("Ref<{}>", rust(t, to)),
        Ty::Array(e, n) => format!("[{}; {n}]", rust(t, e)),
        Ty::Named(n) => match t.marker(n) {
            Some(id) => format!("t::{id}"),
            None => "u8".into(),
        },
        Ty::Bytes(n) => format!("[u8; {n}]"),
    }
}

/// The printed pointer to the `w` bytes at `at`, reached from `p`, a
/// printed value `k` bytes into the object (`k <= at.off`): its
/// expression, and whether the whole access is named (else its last step
/// is `.field::<uN>(off)`). `None` where it lands on no field. `bits`
/// picks one of the bitfields the access holds ([`super::bitfields`]).
pub fn pointer(
    t: &Types,
    at: &At,
    w: u32,
    p: &str,
    k: u32,
    bits: Option<(u32, u32)>,
) -> Option<(String, bool)> {
    let (steps, rest) = t.path(&at.ty, at.off, w, bits);
    if steps.is_empty() && rest.is_some() {
        return None;
    }
    let ty = rust(t, &at.ty);
    let mut e = match k {
        0 => format!("Ref::<{ty}>::new({p})"),
        k => format!("Ref::<{ty}>::to({p}, {k:#x})"),
    };
    for s in &steps {
        match s {
            Step::Field(f) => e.push_str(&format!(".{f}()")),
            Step::Idx(n) => e.push_str(&format!(".idx({n})")),
        }
    }
    if let Some(o) = rest {
        e.push_str(&format!(".field::<u{}>({o:#x})", 8 * w));
    }
    Some((e, rest.is_none()))
}

/// Whether the `w` bytes an indexed access ([`Indexed`]) reaches are a
/// whole signed integer of its element ([`Types::signed_at`]).
pub fn indexed_signed(t: &Types, x: &Indexed, w: u32) -> bool {
    element(t, x, "", "", "", false).is_some_and(|(_, elem, off, _)| t.signed_at(&elem, off, w))
}

/// The printed pointer to the `w` bytes an indexed access ([`Indexed`])
/// reaches, from the printed base `p` and index `i`: an element of the
/// array of `x.s`-byte elements the base points into
/// (`Ref::<[t::Obj; 4]>::new(p).idx(i).color()`, the base `k` elements
/// in as `.idx(i.wrapping_add(k))`), or, where a whole object of the
/// base's type is `x.s` bytes, the `i`th object on from it
/// (`Ref::<t::Body>::new(p).add(i).color()`). The same address as the
/// code's: the base less its offset in its object, the steps to the
/// element, the element's own offset. As [`pointer`] returns; `None`
/// where neither fits or it lands on no field.
pub fn pointer_indexed(
    t: &Types,
    x: &Indexed,
    w: u32,
    p: &str,
    i: &str,
    j: &str,
) -> Option<(String, bool)> {
    pointer_indexed_at(t, x, w, p, i, j, false)
}

/// As [`pointer_indexed`], with `p` the start of the base's object where
/// `start` (a register holding it, [`super::field_base`]), not the base.
pub fn pointer_indexed_at(
    t: &Types,
    x: &Indexed,
    w: u32,
    p: &str,
    i: &str,
    j: &str,
    start: bool,
) -> Option<(String, bool)> {
    let (mut e, elem, off, _) = element(t, x, p, i, j, start)?;
    if off.checked_add(w).is_none_or(|end| end > t.size(&elem)) {
        return None;
    }
    let (steps, rest) = t.path(&elem, off, w, None);
    if steps.is_empty() && rest.is_some() {
        return None;
    }
    push_steps(&mut e, &steps);
    if let Some(o) = rest {
        e.push_str(&format!(".field::<u{}>({o:#x})", 8 * w));
    }
    Some((e, rest.is_none()))
}

/// The printed address an indexed value ([`Indexed`]) is, from the
/// printed base `p` and index `i` (native/lift-element-address): the
/// element's (`Ref::<[t::Mon; 6]>::new(gParty).idx(i).addr()`, C's
/// `&gParty[i]`), or a field's in it where the constant added lands
/// on one's first byte (`.idx(i).hp().addr()`, `&gParty[i].hp`; the
/// outermost such field). The same value as the code's, as
/// [`pointer_indexed`]'s. `None` where no element fits, the offset is
/// no field's start, or a step is one byte; or, for a `global` base (a
/// constant address), where it isn't in an array of such steps.
pub fn address_indexed(
    t: &Types,
    x: &Indexed,
    global: bool,
    p: &str,
    i: &str,
    j: &str,
) -> Option<String> {
    // A byte sum is no element's address.
    if x.s < 2 {
        return None;
    }
    let (mut e, elem, off, other) = element(t, x, p, i, j, false)?;
    // A global that isn't an array has no `i`th: an address past it
    // (modern GCC's section anchor plus an offset to another global).
    if global && other {
        return None;
    }
    if off >= t.size(&elem).max(1) {
        return None;
    }
    push_steps(&mut e, &field_start(t, &elem, off)?);
    e.push_str(".addr()");
    Some(e)
}

/// The steps from a `ty` to the outermost field (or array element) that
/// starts `off` bytes in: none for 0. Not a bitfield's accessor.
fn field_start(t: &Types, ty: &Ty, off: u32) -> Option<Vec<Step>> {
    if off == 0 {
        return Some(Vec::new());
    }
    let (step, inner, o) = match ty {
        Ty::Array(e, n) => {
            let es = t.size(e);
            if es == 0 || off / es >= *n {
                return None;
            }
            (Step::Idx(off / es), &**e, off % es)
        }
        Ty::Named(name) => {
            let (_, fs) = t.fields_of(name)?;
            let &(id, f_off, f_ty, _) = fs.iter().find(|&&(_, f_off, f_ty, bits)| {
                !bits && f_off <= off && off < f_off + t.size(f_ty).max(1)
            })?;
            (Step::Field(id.to_string()), f_ty, off - f_off)
        }
        _ => return None,
    };
    let mut steps = field_start(t, inner, o)?;
    steps.insert(0, step);
    Some(steps)
}

fn push_steps(e: &mut String, steps: &[Step]) {
    for s in steps {
        match s {
            Step::Field(f) => e.push_str(&format!(".{f}()")),
            Step::Idx(n) => e.push_str(&format!(".idx({n})")),
        }
    }
}

/// The element an indexed value reaches, from the printed base `p` and
/// index `i`: its printed `Ref` (an element of the array of `x.s`-byte
/// elements the base points into, `.idx(i)`, or the `i`th object of the
/// base's type on from it, `.add(i)`), its type, the offset into it and
/// whether it is the latter; with a second index `j` ([`Indexed::j`]),
/// the element of the array of its elements in that one (`.idx(j)`).
/// `start`: `p` is the object's start, not the base.
fn element(
    t: &Types,
    x: &Indexed,
    p: &str,
    i: &str,
    j: &str,
    start: bool,
) -> Option<(String, Ty, u32, bool)> {
    let (mut e, elem, off, other) = element1(t, x, p, i, start)?;
    let Some((_, s2)) = x.j else {
        return Some((e, elem, off, other));
    };
    let (to, inner, k, o) = t.array_at(&elem, off, s2).filter(|_| s2 > 1)?;
    push_steps(&mut e, &to);
    e.push_str(&match k {
        0 => format!(".idx({j})"),
        k => format!(".idx({j}.wrapping_add({k:#x}))"),
    });
    Some((e, inner, o, other))
}

/// [`element`] by the first index alone.
fn element1(
    t: &Types,
    x: &Indexed,
    p: &str,
    i: &str,
    start: bool,
) -> Option<(String, Ty, u32, bool)> {
    let b = &x.at;
    let ty = rust(t, &b.ty);
    let mut e = match b.off {
        _ if start => format!("Ref::<{ty}>::new({p})"),
        0 => format!("Ref::<{ty}>::new({p})"),
        k => format!("Ref::<{ty}>::to({p}, {k:#x})"),
    };
    let s = i64::from(x.s);
    if s == 0 {
        return None;
    }
    // Where in the base's object the constants land: the base's own
    // offset and what is added (`i * s + c`), signed.
    let off = i64::from(b.off.wrapping_add(x.c) as i32);
    let size = i64::from(t.size(&b.ty));
    // `i` plus `q` elements.
    let idx = |q: i64| match q {
        0 => i.to_string(),
        q if q > 0 => format!("{i}.wrapping_add({q:#x})"),
        q => format!("{i}.wrapping_sub({:#x})", -q),
    };
    // Before the object: `&a[i - j]`, its `- j * s` folded into the
    // constant (`i * s - s + a`), so `j` elements back; a few at most
    // (else a constant that is no offset in the object).
    let back = if off < 0 { (-off + s - 1) / s } else { 0 };
    let array = (back <= 4 && off + back * s < size)
        .then(|| t.array_at(&b.ty, (off + back * s) as u32, x.s))
        .flatten();
    match array {
        // A byte offset into a struct is no element, but where a
        // constant reaches past its start into an array of bytes in it
        // (`p->name[i]`, `p + 0x46 + i`; readable/index-fold).
        Some((to, elem, k, o)) if x.s > 1 || to.is_empty() || off > 0 => {
            push_steps(&mut e, &to);
            e.push_str(&format!(".idx({})", idx(i64::from(k) - back)));
            Some((e, elem, o, false))
        }
        _ if size == s && off.div_euclid(s).abs() <= 16 => {
            e.push_str(&format!(".add({})", idx(off.div_euclid(s))));
            Some((e, b.ty.clone(), off.rem_euclid(s) as u32, true))
        }
        _ => None,
    }
}

/// The accessors of the accesses that load or store several fields at
/// once ([`crate::types::Types::joined`], native/lift-bitfields), by
/// struct, offset and width: each one's name and the fields it holds.
pub type Joined = BTreeMap<(String, u32, u32), (String, Vec<String>)>;

/// Whether an earlier batch could change a choice in [`joined_pointer`].
pub(super) fn conflicts(earlier: &Joined, batch: &Joined) -> bool {
    batch.iter().any(|(key, (name, ids))| {
        if let Some((old, _)) = earlier.get(key) {
            return old != name;
        }
        ids.len() > 1
            && earlier
                .iter()
                .any(|((st, _, _), (n, _))| st == &key.0 && n == name)
    })
}

/// The printed pointer of an access of `w` bytes at `at` that holds
/// bitfields with others, from `p`, `k` bytes into the object: through
/// the accessor named for its fields (`.left_up_speed_hue()`), which
/// `joined` gets if it lacks it. `None` where it holds no bitfield.
pub fn joined_pointer(
    t: &Types,
    joined: &mut Joined,
    at: &At,
    w: u32,
    p: &str,
    k: u32,
) -> Option<String> {
    let (steps, st, off, ids) = t.joined(&at.ty, at.off, w)?;
    t.marker(&st)?;
    let key = (st.clone(), off, w);
    let name = match joined.get(&key) {
        Some((n, _)) => n.clone(),
        None => {
            let mut n = ids.join("_");
            // One field alone has the field's own accessor's name (pret's
            // `u32 numFrames : 8` of MonSpritesGfxManager, a whole byte).
            if ids.len() == 1 || joined.iter().any(|((s, _, _), (m, _))| *s == st && *m == n) {
                n = format!("{n}_at{off}_u{}", 8 * w);
            }
            joined.insert(key, (n.clone(), ids));
            n
        }
    };
    let ty = rust(t, &at.ty);
    let mut e = match k {
        0 => format!("Ref::<{ty}>::new({p})"),
        k => format!("Ref::<{ty}>::to({p}, {k:#x})"),
    };
    for s in &steps {
        match s {
            Step::Field(f) => e.push_str(&format!(".{f}()")),
            Step::Idx(n) => e.push_str(&format!(".idx({n})")),
        }
    }
    e.push_str(&format!(".{name}()"));
    Some(e)
}

/// The names of the values the field the `w` bytes at `at` are takes
/// (`[values]`; native/lift-value-names), by value: only where the access
/// is the whole field.
pub fn values<'t>(t: &'t Types, at: &At, w: u32) -> Option<&'t BTreeMap<u32, String>> {
    let (steps, rest) = t.path(&at.ty, at.off, w, None);
    if rest.is_some() || steps.is_empty() {
        return None;
    }
    t.values_of(&at.ty, &steps)
}

/// The lifted crate's `t` module: every struct and union of the names
/// files as a marker type, its fields accessors on `Ref`; and the
/// accessors the lift's joined accesses take ([`joined_pointer`]).
pub fn module(t: &Types, joined: &Joined) -> String {
    let m = t.markers();
    let js = joined.iter().filter_map(|((st, off, w), (name, ids))| {
        let id = quote::format_ident!("{}", t.marker(st)?);
        let n = quote::format_ident!("{name}");
        let ty = quote::format_ident!("u{}", 8 * w);
        let off = proc_macro2::Literal::u32_unsuffixed(*off);
        let doc = format!(
            " The {w} bytes at {off} that hold `{}` together, as one access loads or stores them",
            ids.join("`, `")
        );
        Some(quote::quote! {
            impl Ptr<#id> {
                #[doc = #doc]
                pub const fn #n(self) -> Ptr<#ty> {
                    self.field(#off)
                }
            }
        })
    });
    let text = crate::emit::pretty(quote::quote! {
        /// The names files' structs and unions as marker types, each
        /// field an accessor on a `Ref` to one (native/lift-typed-access;
        /// `codegen::native::fields`).
        #[allow(non_upper_case_globals, non_camel_case_types, non_snake_case, dead_code)]
        pub mod t {
            use crate::{Bits, Guest, Ptr};
            #m
            #(#js)*
        }
    });
    format!("{FIELDS_PRELUDE}\n{text}")
}

/// What the `t` module's accessors and the typed accesses need of the
/// lifted crate, written into it only when a lift has types.
const FIELDS_PRELUDE: &str = include_str!("prelude_fields.rs");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::SourceMap;
    use analysis::ir::Exit;
    use armv4t::sem::{Reg, ShiftType};

    const SHA: &str = "0000000000000000000000000000000000000000";

    /// ((i << 2) + i) << 3, plus gTasks, plus 4: agbcc's `&gTasks[i].isActive`.
    #[test]
    fn a_strength_reduced_index_is_a_scale_of_its_value() {
        let mut b: Vec<Inst> = Vec::new();
        let mut op = |op| {
            b.push(Inst { op, guard: None });
            ValueId(b.len() as u32 - 1)
        };
        let (i, r6) = (op(Op::GetReg(Reg(4))), op(Op::GetReg(Reg(6))));
        let (tasks, f) = (op(Op::Const(0x0300_5e00)), op(Op::Bit(false)));
        let [two, three, four, k] = [2, 3, 4, 36].map(|c| op(Op::Const(c)));
        let lsl = |v, amount| Op::Shift {
            kind: ShiftType::Lsl,
            v,
            amount,
        };
        let x4 = op(lsl(i, two));
        let x5 = op(Op::Adc { a: x4, b: i, c: f });
        let x40 = op(lsl(x5, three));
        let sum = op(Op::Bin(BinOp::Add, x40, tasks));
        let at = op(Op::Bin(BinOp::Add, sum, four));
        // With the array in a register, the sum of two values is a leaf.
        let sum6 = op(Op::Bin(BinOp::Add, x40, r6));
        let at6 = op(Op::Bin(BinOp::Add, sum6, four));
        // A multiply by a constant scales too.
        let m = op(Op::Bin(BinOp::Mul, k, i));
        assert_eq!(linear(&b, at, 8), (0x0300_5e04, Some((i, 40))));
        assert_eq!(linear(&b, at6, 8), (4, Some((sum6, 1))));
        assert_eq!(linear(&b, m, 8), (0, Some((i, 36))));
    }

    #[test]
    fn joined_accessors_need_reprinting_when_an_earlier_batch_claimed_the_name() {
        let batch = |off, name: &str| {
            Joined::from([(
                ("Object".into(), off, 4),
                (name.to_string(), vec!["a".into(), "b".into()]),
            )])
        };
        let first = batch(0, "a_b");
        assert!(!conflicts(&first, &first));
        assert!(conflicts(&first, &batch(4, "a_b")));
        assert!(conflicts(&batch(4, "a_b_at4_u32"), &batch(4, "a_b")));
    }

    fn maps() -> Maps {
        let text = format!(
            r#"
[map]
rom_sha1 = "{SHA}"
source = "test"
format = 1

[functions]
0x08000001 = {{ name = "Update", size = 16, proto = "void Update(struct Kirby *kirby, u32 n)" }}
0x08000011 = {{ name = "Find", size = 16, proto = "struct Kirby *Find(void)" }}

[data]
0x03000010 = {{ name = "gKirbys", size = 32, proto = "struct Kirby [4]" }}

[locals]
0x08000011 = [
  {{ name = "k", reg = 5, from = 0x08000010, to = 0x08000020, type = "struct Kirby *" }},
]

[types."struct Vec"]
kind = "struct"
size = 4
fields = [
  {{ name = "x", off = 0, size = 2, type = "s16" }},
  {{ name = "y", off = 2, size = 2, type = "s16" }},
]

[types."struct Kirby"]
kind = "struct"
size = 8
fields = [
  {{ name = "pos", off = 0, size = 4, type = "struct Vec" }},
  {{ name = "next", off = 4, size = 4, type = "struct Kirby *" }},
]
"#
        );
        let m = SourceMap::from_texts(SHA, &[&text]).unwrap();
        Maps {
            types: m.typed.clone(),
            locals: m.locals.clone(),
        }
    }

    fn inst(op: Op) -> Inst {
        Inst { op, guard: None }
    }

    #[test]
    fn a_parameter_types_its_fields_and_the_pointer_it_loads() {
        let m = maps();
        // r0: kirby. y = kirby->pos.y; n = kirby->next; n->pos.x = y.
        let b = [
            inst(Op::Insn(0x0800_0000)),
            inst(Op::GetReg(Reg(0))),
            inst(Op::Const(2)),
            inst(Op::Bin(BinOp::Add, ValueId(1), ValueId(2))),
            inst(Op::Load {
                width: Width::Half,
                addr: ValueId(3),
            }),
            inst(Op::Const(4)),
            inst(Op::Bin(BinOp::Add, ValueId(1), ValueId(5))),
            inst(Op::Load {
                width: Width::Word,
                addr: ValueId(6),
            }),
            inst(Op::Store {
                width: Width::Half,
                addr: ValueId(7),
                value: ValueId(4),
            }),
            inst(Op::Exit(Exit::Jump(ValueId(1)))),
        ];
        let a = flow(&m, 0x0800_0001, &[&b], |_, _| Vec::new(), |_, _| None).access;
        let p = |i: usize, w: u32, v: &str, k: u32| {
            pointer(&m.types, &a[&(0, i)], w, v, k, None).map(|(e, named)| {
                assert!(named);
                e
            })
        };
        assert_eq!(
            p(4, 2, "r0", 0).as_deref(),
            Some("Ref::<t::Kirby>::new(r0).pos().y()")
        );
        assert_eq!(
            p(7, 4, "v3", 4).as_deref(),
            Some("Ref::<t::Kirby>::to(v3, 0x4).next()")
        );
        assert_eq!(
            p(8, 2, "v7", 0).as_deref(),
            Some("Ref::<t::Kirby>::new(v7).pos().x()")
        );
        // A byte of `next` is inside a field, not one.
        assert_eq!(
            pointer(
                &m.types,
                &At {
                    ty: a[&(0, 7)].ty.clone(),
                    off: 5
                },
                1,
                "p",
                5,
                None
            ),
            Some((
                "Ref::<t::Kirby>::to(p, 0x5).next().field::<u8>(0x1)".into(),
                false
            ))
        );
    }

    #[test]
    fn a_global_an_index_a_call_and_a_variable_type_a_register() {
        let m = maps();
        // Block 0: r4 = &gKirbys[i]; call Find. Block 1: r5 = r0 + r1 (a
        // variable's home: `k`); *(r4 + 4); *(r0 + 4); *(r5).
        let b0 = [
            inst(Op::Insn(0x0800_0010)),
            inst(Op::Const(0x0300_0010)),
            inst(Op::GetReg(Reg(1))),
            inst(Op::Bin(BinOp::Add, ValueId(1), ValueId(2))),
            inst(Op::SetReg(Reg(4), ValueId(3))),
            inst(Op::Exit(Exit::Jump(ValueId(1)))),
        ];
        let b1 = [
            inst(Op::Insn(0x0800_0014)),
            inst(Op::GetReg(Reg(4))),
            inst(Op::Const(4)),
            inst(Op::Bin(BinOp::Add, ValueId(1), ValueId(2))),
            inst(Op::Load {
                width: Width::Word,
                addr: ValueId(3),
            }),
            inst(Op::GetReg(Reg(0))),
            inst(Op::Bin(BinOp::Add, ValueId(5), ValueId(2))),
            inst(Op::Load {
                width: Width::Word,
                addr: ValueId(6),
            }),
            inst(Op::GetReg(Reg(1))),
            inst(Op::Bin(BinOp::And, ValueId(5), ValueId(8))),
            inst(Op::Bin(BinOp::Add, ValueId(9), ValueId(8))),
            inst(Op::SetReg(Reg(5), ValueId(10))),
            inst(Op::Load {
                width: Width::Half,
                addr: ValueId(10),
            }),
            inst(Op::Exit(Exit::Jump(ValueId(1)))),
        ];
        let a = flow(
            &m,
            0x0800_0011,
            &[&b0, &b1],
            |b, _| match b {
                0 => vec![(1, After::Call(Some(0x0800_0011)))],
                _ => Vec::new(),
            },
            |_, _| None,
        )
        .access;
        let kirby = Ty::Named("struct Kirby".into());
        let at = |off| At {
            ty: kirby.clone(),
            off,
        };
        // r4 survives the call; r0 is the callee's; r5's value takes the
        // variable's type.
        assert_eq!(a.get(&(1, 4)), Some(&at(4)));
        assert_eq!(a.get(&(1, 7)), Some(&at(4)));
        assert_eq!(a.get(&(1, 12)), Some(&at(0)));
    }

    #[test]
    fn a_scaled_index_prints_as_an_element() {
        let m = maps();
        // r0: kirby. gKirbys[r1].next, the index as i << 3;
        // kirby[r1].pos.y, as (i << 2) + (i << 2).
        let b = [
            inst(Op::Insn(0x0800_0000)),
            inst(Op::GetReg(Reg(1))),
            inst(Op::Const(3)),
            inst(Op::Shift {
                kind: armv4t::sem::ShiftType::Lsl,
                v: ValueId(1),
                amount: ValueId(2),
            }),
            inst(Op::Const(0x0300_0010)),
            inst(Op::Bin(BinOp::Add, ValueId(4), ValueId(3))),
            inst(Op::Const(4)),
            inst(Op::Bin(BinOp::Add, ValueId(5), ValueId(6))),
            inst(Op::Load {
                width: Width::Word,
                addr: ValueId(7),
            }),
            inst(Op::GetReg(Reg(0))),
            inst(Op::Const(2)),
            inst(Op::Shift {
                kind: armv4t::sem::ShiftType::Lsl,
                v: ValueId(1),
                amount: ValueId(10),
            }),
            inst(Op::Bin(BinOp::Add, ValueId(11), ValueId(11))),
            inst(Op::Bin(BinOp::Add, ValueId(9), ValueId(12))),
            inst(Op::Bin(BinOp::Add, ValueId(13), ValueId(10))),
            inst(Op::Load {
                width: Width::Half,
                addr: ValueId(14),
            }),
            inst(Op::Exit(Exit::Jump(ValueId(1)))),
        ];
        let f = flow(&m, 0x0800_0001, &[&b], |_, _| Vec::new(), |_, _| None);
        let p = |i: usize, w: u32| {
            let x = &f.index[&(0, i)];
            assert_eq!(x.i, Leaf::Val(ValueId(1)));
            pointer_indexed(&m.types, x, w, "p", "i", "").map(|(e, named)| {
                assert!(named);
                e
            })
        };
        assert_eq!(
            p(8, 4).as_deref(),
            Some("Ref::<[t::Kirby; 4]>::new(p).idx(i).next()")
        );
        assert_eq!(
            p(15, 2).as_deref(),
            Some("Ref::<t::Kirby>::new(p).add(i).pos().y()")
        );
        // A step that is no element's size is no index.
        let mut x = f.index[&(0, 15)].clone();
        x.s = 4;
        assert_eq!(pointer_indexed(&m.types, &x, 2, "p", "i", ""), None);
    }

    #[test]
    fn a_scaled_index_s_sum_prints_as_the_element_s_address() {
        let m = maps();
        // &gKirbys[r1] (i << 3), &gKirbys[r1].next; &kirby[r1] and
        // &kirby[r1].pos.y ((i << 2) + (i << 2)), passed to a call.
        let b = [
            inst(Op::Insn(0x0800_0000)),
            inst(Op::GetReg(Reg(1))),
            inst(Op::Const(3)),
            inst(Op::Shift {
                kind: armv4t::sem::ShiftType::Lsl,
                v: ValueId(1),
                amount: ValueId(2),
            }),
            inst(Op::Const(0x0300_0010)),
            inst(Op::Bin(BinOp::Add, ValueId(4), ValueId(3))),
            inst(Op::Const(4)),
            inst(Op::Bin(BinOp::Add, ValueId(5), ValueId(6))),
            inst(Op::SetReg(Reg(2), ValueId(7))),
            inst(Op::GetReg(Reg(0))),
            inst(Op::Const(2)),
            inst(Op::Shift {
                kind: armv4t::sem::ShiftType::Lsl,
                v: ValueId(1),
                amount: ValueId(10),
            }),
            inst(Op::Bin(BinOp::Add, ValueId(11), ValueId(11))),
            inst(Op::Bin(BinOp::Add, ValueId(9), ValueId(12))),
            inst(Op::Bin(BinOp::Add, ValueId(13), ValueId(10))),
            inst(Op::Const(1)),
            inst(Op::Bin(BinOp::Add, ValueId(13), ValueId(15))),
            inst(Op::SetReg(Reg(0), ValueId(14))),
            inst(Op::Exit(Exit::Jump(ValueId(1)))),
        ];
        let f = flow(&m, 0x0800_0001, &[&b], |_, _| Vec::new(), |_, _| None);
        let a = |i: usize, global: bool| {
            let x = &f.value[&(0, i)];
            assert_eq!(x.i, Leaf::Val(ValueId(1)));
            address_indexed(&m.types, x, global, "p", "i", "")
        };
        assert_eq!(
            a(5, true).as_deref(),
            Some("Ref::<[t::Kirby; 4]>::new(p).idx(i).addr()")
        );
        assert_eq!(
            a(7, true).as_deref(),
            Some("Ref::<[t::Kirby; 4]>::new(p).idx(i).next().addr()")
        );
        assert_eq!(
            a(13, false).as_deref(),
            Some("Ref::<t::Kirby>::new(p).add(i).addr()")
        );
        assert_eq!(
            a(14, false).as_deref(),
            Some("Ref::<t::Kirby>::new(p).add(i).pos().y().addr()")
        );
        // A constant base that is one object, not an array, has no `i`th.
        assert_eq!(a(13, true), None);
        // `&gKirbys[i - 1]`, its `- 8` folded: i * 8 - 8 + gKirbys.
        let mut x = f.value[&(0, 5)].clone();
        x.c = 8u32.wrapping_neg();
        assert_eq!(
            address_indexed(&m.types, &x, true, "p", "i", "").as_deref(),
            Some("Ref::<[t::Kirby; 4]>::new(p).idx(i.wrapping_sub(0x1)).addr()")
        );
        // `&gKirbys[i + 1].next`: i * 8 + 12.
        x.c = 12;
        assert_eq!(
            address_indexed(&m.types, &x, true, "p", "i", "").as_deref(),
            Some("Ref::<[t::Kirby; 4]>::new(p).idx(i.wrapping_add(0x1)).next().addr()")
        );
        // An offset that is no field's start is no field's address.
        assert_eq!(a(16, false), None);
    }

    #[test]
    fn a_slot_holds_what_was_stored_and_a_join_that_disagrees_is_untyped() {
        let m = maps();
        // Block 0: slot = r0 (kirby); r4 = r0; to 1 or 2. Block 1: r4 =
        // r1 (an integer); to 2. Block 2: *(slot + 4), *(r4 + 4).
        let b0 = [
            inst(Op::GetReg(Reg(0))),
            inst(Op::GetReg(Reg(13))),
            inst(Op::Store {
                width: Width::Word,
                addr: ValueId(1),
                value: ValueId(0),
            }),
            inst(Op::SetReg(Reg(4), ValueId(0))),
            inst(Op::Exit(Exit::Jump(ValueId(0)))),
        ];
        let b1 = [
            inst(Op::GetReg(Reg(1))),
            inst(Op::SetReg(Reg(4), ValueId(0))),
            inst(Op::Exit(Exit::Jump(ValueId(0)))),
        ];
        let b2 = [
            inst(Op::GetReg(Reg(13))),
            inst(Op::Load {
                width: Width::Word,
                addr: ValueId(0),
            }),
            inst(Op::Const(4)),
            inst(Op::Bin(BinOp::Add, ValueId(1), ValueId(2))),
            inst(Op::Load {
                width: Width::Word,
                addr: ValueId(3),
            }),
            inst(Op::GetReg(Reg(4))),
            inst(Op::Bin(BinOp::Add, ValueId(5), ValueId(2))),
            inst(Op::Load {
                width: Width::Word,
                addr: ValueId(6),
            }),
            inst(Op::Exit(Exit::Jump(ValueId(0)))),
        ];
        let a = flow(
            &m,
            0x0800_0001,
            &[&b0, &b1, &b2],
            |b, _| match b {
                0 => vec![(1, After::Jump), (2, After::Jump)],
                1 => vec![(2, After::Jump)],
                _ => Vec::new(),
            },
            |b, i| ((b == 0 && i == 2) || (b == 2 && i == 1)).then_some(-4),
        )
        .access;
        assert!(a.contains_key(&(2, 4)), "through the slot's pointer");
        assert!(!a.contains_key(&(2, 7)), "r4 is a pointer one way only");
    }

    /// `p = kirby->next` (a word load and its rotate), then `p` a stepped
    /// pointer (native/lift-for-index): its read is the element, and an
    /// access through it plus 2 that element's `pos.y`.
    #[test]
    fn a_stepped_pointer_reads_the_element_a_loaded_pointer_typed() {
        use armv4t::sem::ShiftType;
        let m = maps();
        let b = [
            inst(Op::Insn(0x0800_0000)),
            inst(Op::GetReg(Reg(0))),
            inst(Op::Const(4)),
            inst(Op::Bin(BinOp::Add, ValueId(1), ValueId(2))),
            inst(Op::Load {
                width: Width::Word,
                addr: ValueId(3),
            }),
            inst(Op::Const(3)),
            inst(Op::Bin(BinOp::And, ValueId(3), ValueId(5))),
            inst(Op::Shift {
                kind: ShiftType::Lsl,
                v: ValueId(6),
                amount: ValueId(5),
            }),
            inst(Op::Shift {
                kind: ShiftType::Ror,
                v: ValueId(4),
                amount: ValueId(7),
            }),
            inst(Op::SetReg(Reg(1), ValueId(8))),
            inst(Op::GetReg(Reg(1))),
            inst(Op::Const(2)),
            inst(Op::Bin(BinOp::Add, ValueId(10), ValueId(11))),
            inst(Op::Load {
                width: Width::Half,
                addr: ValueId(12),
            }),
            inst(Op::Exit(Exit::Jump(ValueId(1)))),
        ];
        // Without steps: the rotate keeps the loaded pointer's type.
        let plain = flow(&m, 0x0800_0001, &[&b], |_, _| Vec::new(), |_, _| None);
        assert!(plain.access.contains_key(&(0, 13)));
        assert!(plain.stepped.is_empty() && !plain.index.contains_key(&(0, 13)));
        let mut steps = Steps::default();
        steps.reads.insert((0, 1), 8);
        let f = flow_stepped(
            &m,
            0x0800_0001,
            &[&b],
            |_, _| Vec::new(),
            |_, _| None,
            &steps,
            &[],
        );
        let x = &f.stepped[&(0, 10)];
        assert_eq!(
            address_indexed(&m.types, x, false, "r1", "i", "").as_deref(),
            Some("Ref::<t::Kirby>::new(r1).add(i).addr()")
        );
        let y = &f.index[&(0, 13)];
        assert_eq!((y.base, y.i, y.c), (ValueId(10), Leaf::Val(ValueId(10)), 2));
        assert_eq!(
            pointer_indexed(&m.types, y, 2, "r1", "i", "")
                .map(|(e, _)| e)
                .as_deref(),
            Some("Ref::<t::Kirby>::new(r1).add(i).pos().y()")
        );
    }

    fn table_maps() -> Maps {
        let text = format!(
            r#"
[map]
rom_sha1 = "{SHA}"
source = "test"
format = 1

[functions]
0x08000001 = {{ name = "Mix", size = 16, proto = "void Mix(struct Blender *b, u32 i)" }}

[data]
0x03000100 = {{ name = "gEvos", size = 160, type = "struct Evo [4][5]" }}
0x03000200 = {{ name = "gMons", size = 36, type = "struct Mon [3]" }}

[types."struct Evo"]
kind = "struct"
size = 8
fields = [
  {{ name = "method", off = 0, size = 2, type = "u16" }},
  {{ name = "target", off = 4, size = 2, type = "u16" }},
]

[types."struct Mon"]
kind = "struct"
size = 12
fields = [
  {{ name = "hp", off = 2, size = 2, type = "u16" }},
]

[types."struct Blender"]
kind = "struct"
size = 32
fields = [
  {{ name = "state", off = 0, size = 4, type = "u32" }},
  {{ name = "name", off = 16, size = 8, type = "u8 [8]" }},
]
"#
        );
        let m = SourceMap::from_texts(SHA, &[&text]).unwrap();
        Maps {
            types: m.typed.clone(),
            locals: m.locals.clone(),
        }
    }

    #[test]
    fn a_sum_of_two_scaled_indices_prints_as_two_elements() {
        let m = table_maps();
        // gEvos[r1][r2].target, as (r2 << 3) + ((r1 << 2) + r1 << 3) +
        // gEvos + 4; gMons[r1].hp, as ((r1 << 2) - r1 << 2) + gMons + 2;
        // b->name[r2], as b + 0x10 + r2.
        let lsl = |v: u32, n: u32| {
            inst(Op::Shift {
                kind: armv4t::sem::ShiftType::Lsl,
                v: ValueId(v),
                amount: ValueId(n),
            })
        };
        let add = |a: u32, b: u32| inst(Op::Bin(BinOp::Add, ValueId(a), ValueId(b)));
        let b = [
            inst(Op::Insn(0x0800_0000)),
            inst(Op::GetReg(Reg(1))),
            inst(Op::GetReg(Reg(2))),
            inst(Op::Const(2)),
            lsl(1, 3),
            add(4, 1),
            inst(Op::Const(3)),
            lsl(5, 6),
            lsl(2, 6),
            add(8, 7),
            inst(Op::Const(0x0300_0100)),
            add(9, 10),
            inst(Op::Const(4)),
            add(11, 12),
            inst(Op::Load {
                width: Width::Half,
                addr: ValueId(13),
            }),
            // 15: gMons
            inst(Op::Bin(BinOp::Sub, ValueId(4), ValueId(1))),
            lsl(15, 3),
            inst(Op::Const(0x0300_0202)),
            add(16, 17),
            inst(Op::Load {
                width: Width::Half,
                addr: ValueId(18),
            }),
            // 20: b->name[r2]
            inst(Op::GetReg(Reg(0))),
            inst(Op::Const(0x10)),
            add(20, 21),
            add(22, 2),
            inst(Op::Load {
                width: Width::Byte,
                addr: ValueId(23),
            }),
            inst(Op::Exit(Exit::Jump(ValueId(1)))),
        ];
        let f = flow(&m, 0x0800_0001, &[&b], |_, _| Vec::new(), |_, _| None);
        let p = |i: usize, w: u32| {
            let x = &f.index[&(0, i)];
            pointer_indexed(&m.types, x, w, "p", "i", "j").map(|(e, named)| {
                assert!(named);
                e
            })
        };
        let x = &f.index[&(0, 14)];
        assert_eq!(
            (x.i, x.s, x.j),
            (Leaf::Val(ValueId(1)), 40, Some((Leaf::Val(ValueId(2)), 8)))
        );
        assert_eq!(
            p(14, 2).as_deref(),
            Some("Ref::<[[t::Evo; 5]; 4]>::new(p).idx(i).idx(j).target()")
        );
        assert_eq!(
            (f.index[&(0, 19)].i, f.index[&(0, 19)].s),
            (Leaf::Val(ValueId(1)), 12)
        );
        assert_eq!(
            p(19, 2).as_deref(),
            Some("Ref::<[t::Mon; 3]>::to(p, 0x2).idx(i).hp()")
        );
        // The base is the parameter, not its sum with 0x10.
        let x = &f.index[&(0, 24)];
        assert_eq!(
            (x.base, x.i, x.s, x.c),
            (ValueId(20), Leaf::Val(ValueId(2)), 1, 0x10)
        );
        assert_eq!(
            p(24, 1).as_deref(),
            Some("Ref::<t::Blender>::new(p).name().idx(i)")
        );
        // At the struct's start, a byte sum is no element.
        let mut x = f.index[&(0, 24)].clone();
        x.c = 0;
        assert_eq!(pointer_indexed(&m.types, &x, 4, "p", "i", ""), None);
    }

    #[test]
    fn an_index_the_block_does_not_read_is_its_register() {
        let m = table_maps();
        // Block 0: r6 = r1 * 12, before the loop.
        let b0 = [
            inst(Op::Insn(0x0800_0000)),
            inst(Op::GetReg(Reg(1))),
            inst(Op::Const(12)),
            inst(Op::Bin(BinOp::Mul, ValueId(1), ValueId(2))),
            inst(Op::SetReg(Reg(6), ValueId(3))),
            inst(Op::Exit(Exit::Jump(ValueId(1)))),
        ];
        // Block 1: gMons[r1].hp as r6 + gMons + 2; r1 itself unread.
        let b1 = [
            inst(Op::Insn(0x0800_0010)),
            inst(Op::GetReg(Reg(6))),
            inst(Op::Const(0x0300_0202)),
            inst(Op::Bin(BinOp::Add, ValueId(1), ValueId(2))),
            inst(Op::Load {
                width: Width::Half,
                addr: ValueId(3),
            }),
            inst(Op::Exit(Exit::Jump(ValueId(1)))),
        ];
        let out = |b: usize, _| match b {
            0 => vec![(1, After::Jump)],
            _ => Vec::new(),
        };
        let run = |b1: &[Inst], named: &[u16]| {
            flow_stepped(
                &m,
                0x0800_0001,
                &[&b0, b1],
                out,
                |_, _| None,
                &Steps::default(),
                named,
            )
        };
        // r1 named at block 1's start: the index is its value coming in.
        let f = run(&b1, &[0, 1 << 1]);
        let x = &f.index[&(1, 4)];
        assert_eq!((x.i, x.s), (Leaf::Reg(1), 12));
        assert_eq!(
            pointer_indexed(&m.types, x, 2, "p", "r1", "")
                .map(|e| e.0)
                .as_deref(),
            Some("Ref::<[t::Mon; 3]>::to(p, 0x2).idx(r1).hp()")
        );
        // Not named (not live there): no index by it.
        let f = run(&b1, &[0, 0]);
        assert!(f.index.get(&(1, 4)).is_none_or(|x| x.s != 12));
        // Written in the block before the access: its local no longer
        // holds what came in.
        let mut w = b1.to_vec();
        w.insert(4, inst(Op::SetReg(Reg(1), ValueId(2))));
        let f = run(&w, &[0, 1 << 1]);
        assert!(f.index.get(&(1, 5)).is_none_or(|x| x.s != 12));
    }

    #[test]
    fn a_scale_set_in_an_earlier_block_indexes() {
        let m = table_maps();
        let lsl = |v: u32, n: u32| {
            inst(Op::Shift {
                kind: armv4t::sem::ShiftType::Lsl,
                v: ValueId(v),
                amount: ValueId(n),
            })
        };
        let add = |a: u32, b: u32| inst(Op::Bin(BinOp::Add, ValueId(a), ValueId(b)));
        // Block 0: r6 = r1 << 2, before the loop.
        let b0 = [
            inst(Op::Insn(0x0800_0000)),
            inst(Op::GetReg(Reg(1))),
            inst(Op::Const(2)),
            lsl(1, 2),
            inst(Op::SetReg(Reg(6), ValueId(3))),
            inst(Op::Exit(Exit::Jump(ValueId(1)))),
        ];
        // Block 1: gEvos[r1][r2].target as (r2 << 3) + ((r6 + r1) << 3)
        // + gEvos + 4; r6 alone has no index it is a multiple of here.
        let b1 = [
            inst(Op::Insn(0x0800_0010)),
            inst(Op::GetReg(Reg(6))),
            inst(Op::GetReg(Reg(1))),
            inst(Op::GetReg(Reg(2))),
            add(1, 2),
            inst(Op::Const(3)),
            lsl(4, 5),
            lsl(3, 5),
            add(7, 6),
            inst(Op::Const(0x0300_0104)),
            add(8, 9),
            inst(Op::Load {
                width: Width::Half,
                addr: ValueId(10),
            }),
            inst(Op::Exit(Exit::Jump(ValueId(1)))),
        ];
        let out = |b: usize, _| match b {
            0 => vec![(1, After::Jump)],
            _ => Vec::new(),
        };
        let f = flow(&m, 0x0800_0001, &[&b0, &b1], out, |_, _| None);
        let x = &f.index[&(1, 11)];
        assert_eq!(
            (x.i, x.s, x.j),
            (Leaf::Val(ValueId(2)), 40, Some((Leaf::Val(ValueId(3)), 8)))
        );
        assert_eq!(
            pointer_indexed(&m.types, x, 2, "p", "i", "j")
                .map(|e| e.0)
                .as_deref(),
            Some("Ref::<[[t::Evo; 5]; 4]>::to(p, 0x4).idx(i).idx(j).target()")
        );
        // A loop back that changes r1 ends what r6 is.
        let out = |_, _| vec![(1, After::Jump)];
        let b1_loop = {
            let mut b = b1.to_vec();
            b.insert(11 + 1, inst(Op::SetReg(Reg(1), ValueId(3))));
            b
        };
        let f = flow(&m, 0x0800_0001, &[&b0, &b1_loop], out, |_, _| None);
        assert!(f.index.get(&(1, 11)).is_none_or(|x| x.s != 40));
    }

    #[test]
    fn a_u8_index_narrowed_and_scaled_at_once_prints_narrowed() {
        let m = table_maps();
        let shift = |kind, v: u32, n: u32| {
            inst(Op::Shift {
                kind,
                v: ValueId(v),
                amount: ValueId(n),
            })
        };
        use armv4t::sem::ShiftType::{Lsl, Lsr};
        let add = |a: u32, b: u32| inst(Op::Bin(BinOp::Add, ValueId(a), ValueId(b)));
        // gMons[(u8)r1].hp as (((r1 << 24) >> 22) * 3) + gMons + 2:
        // `(r1 as u8) * 12`; then (r1 << 24) >> 25, no whole step.
        let b = [
            inst(Op::Insn(0x0800_0000)),
            inst(Op::GetReg(Reg(1))),
            inst(Op::Const(24)),
            shift(Lsl, 1, 2),
            inst(Op::Const(22)),
            shift(Lsr, 3, 4),
            inst(Op::Const(3)),
            inst(Op::Bin(BinOp::Mul, ValueId(5), ValueId(6))),
            inst(Op::Const(0x0300_0202)),
            add(7, 8),
            inst(Op::Load {
                width: Width::Half,
                addr: ValueId(9),
            }),
            inst(Op::Const(25)),
            shift(Lsr, 3, 11),
            add(12, 8),
            inst(Op::Load {
                width: Width::Half,
                addr: ValueId(13),
            }),
            inst(Op::Exit(Exit::Jump(ValueId(1)))),
        ];
        let f = flow(&m, 0x0800_0001, &[&b], |_, _| Vec::new(), |_, _| None);
        let x = &f.index[&(0, 10)];
        assert_eq!((x.i, x.s, x.narrow), (Leaf::Val(ValueId(1)), 12, Some(8)));
        let i = index_text(x, "r1");
        assert_eq!(i, "u32::from(r1 as u8)");
        assert_eq!(
            pointer_indexed(&m.types, x, 2, "p", &i, "")
                .map(|e| e.0)
                .as_deref(),
            Some("Ref::<[t::Mon; 3]>::to(p, 0x2).idx(u32::from(r1 as u8)).hp()")
        );
        // A right shift past the left one is no scale of a narrowed index.
        assert!(f.index.get(&(0, 14)).is_none_or(|x| x.narrow.is_none()));
        // With the block's own `(r1 << 24) >> 24` (4) before, the index
        // is that value, whole.
        let b2 = [
            inst(Op::Insn(0x0800_0000)),
            inst(Op::GetReg(Reg(1))),
            inst(Op::Const(24)),
            shift(Lsl, 1, 2),
            shift(Lsr, 3, 2),
            inst(Op::SetReg(Reg(2), ValueId(4))),
            shift(Lsl, 1, 2),
            inst(Op::Const(22)),
            shift(Lsr, 6, 7),
            inst(Op::Const(3)),
            inst(Op::Bin(BinOp::Mul, ValueId(8), ValueId(9))),
            inst(Op::Const(0x0300_0202)),
            add(10, 11),
            inst(Op::Load {
                width: Width::Half,
                addr: ValueId(12),
            }),
            inst(Op::Exit(Exit::Jump(ValueId(1)))),
        ];
        let f = flow(&m, 0x0800_0001, &[&b2], |_, _| Vec::new(), |_, _| None);
        let x = &f.index[&(0, 13)];
        assert_eq!((x.i, x.s, x.narrow), (Leaf::Val(ValueId(4)), 12, None));
    }
}
