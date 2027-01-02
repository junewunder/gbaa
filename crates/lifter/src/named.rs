//! Which numbers may be addresses. `0x02000000` is where a game's heap
//! starts, and also a flag, or a step of a sum made in a register's high
//! half: what a number is used for tells, not what it is.

use crate::facts::Spot;
use crate::game::Game;
use crate::value::{Bin, Fun, Op, Term, To, V, W};
use codegen::types::Ty;

/// What a value is used as, as far as anything shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Used {
    /// Only ever a number.
    Number,
    /// A word that is stored, passed, given back or compared: nobody says
    /// that it is no address.
    Word,
    /// What is loaded from, stored to or called, or is passed as a pointer.
    Address,
}

/// What each value of `f` is used as. A part or a sum of an address is one;
/// what is masked, shifted or multiplied is a number, unless an address
/// comes of a mask.
pub fn used(w: &Game, f: &Fun) -> Vec<Used> {
    use Used::*;
    let live = f.live();
    let mut is = vec![Number; f.ops.len()];
    let mut work: Vec<(V, Used)> = vec![];
    for b in f.live_blocks() {
        if let Term::Ret(r) = &f.blocks[b].term {
            let one = r.len() == 1;
            let as_ = typed(w, &Spot::Returns(f.key & !1)).filter(|_| one);
            work.extend(r.iter().map(|&v| (v, as_.unwrap_or(Word))));
        }
    }
    for v in (0..f.ops.len()).filter(|&v| live[v]) {
        match &f.ops[v] {
            Op::Load(_, a) => work.push((*a, Address)),
            Op::Store(wide, a, x) => {
                work.push((*a, Address));
                // A compiler cuts a number down to what is stored of it, and
                // can't do that to an address.
                let whole = *wide == W::W || matches!(f.ops[*x], Op::Const(_));
                work.extend(whole.then_some((*x, Word)));
            }
            Op::Call(to, args) => {
                let of = |n: usize| match to {
                    To::Fn(k) => typed(w, &Spot::Param(k & !1, n)),
                    _ => None,
                };
                work.extend((args.iter().enumerate()).map(|(n, &a)| (a, of(n).unwrap_or(Word))));
                if let To::Ptr(p) = to {
                    work.push((*p, Address));
                }
            }
            Op::Rel(_, a, b) if !made(f, *a) && !made(f, *b) => {
                work.extend([(*a, Word), (*b, Word)]);
            }
            // What is this far from an address is a number, and the two
            // addresses are still addresses.
            Op::Bin(Bin::Sub, a, b) | Op::Carry(a, b, _) | Op::Over(a, b, _) => {
                work.extend([(*a, Word), (*b, Word)]);
            }
            _ => {}
        }
    }
    while let Some((v, n)) = work.pop() {
        if n <= is[v] {
            continue;
        }
        is[v] = n;
        match &f.ops[v] {
            Op::Copy(a) => work.push((*a, n)),
            Op::Phi(a) => work.extend(a.iter().map(|x| (x.1, n))),
            Op::Sel(_, a, b) | Op::Bin(Bin::Add, a, b) => work.extend([(*a, n), (*b, n)]),
            Op::Bin(Bin::Sub, a, _) => work.push((*a, n)),
            Op::Bin(Bin::And, a, b) if f.konst(*b).is_some_and(aligns) => work.push((*a, n)),
            Op::Bin(Bin::And | Bin::Or | Bin::Xor, a, b) if n == Address => {
                work.extend([(*a, n), (*b, n)]);
            }
            _ => {}
        }
    }
    is
}

/// Whether an `and` with `c` only drops an address's low bits.
fn aligns(c: u32) -> bool {
    c.leading_ones() + c.trailing_zeros() == 32
}

/// Whether `v` is made as only numbers are.
fn made(f: &Fun, v: V) -> bool {
    match &f.ops[v] {
        Op::Bin(Bin::And, _, b) => !f.konst(*b).is_some_and(aligns),
        Op::Bin(Bin::Add | Bin::Sub, ..) => false,
        Op::Bin(..) | Op::Bits { .. } | Op::Load(W::B | W::H, _) => true,
        _ => false,
    }
}

/// What a value is used as where someone says what is at `s`. A word may be
/// an address whatever it is called: C passes those as `u32` too, and the
/// names files have a pointer to a function as one.
fn typed(w: &Game, s: &Spot) -> Option<Used> {
    match w.facts.ty(s)?.ty.as_ref()? {
        Ty::Ptr(_) => Some(Used::Address),
        Ty::U8 | Ty::I8 | Ty::U16 | Ty::I16 => Some(Used::Number),
        _ => None,
    }
}
