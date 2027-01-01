//! How good the check is: faults of the kinds a lifter makes, put into
//! functions that agree, and how many of them it lets pass.
//!
//! Some change nothing (a field offset nothing tells apart, a bound that is
//! never met), so that none passing isn't to be had.

use crate::check::check;
use crate::game::Game;
use crate::inputs::Rng;
use crate::mem::Mem;
use crate::simp::{maybe_bits, needed_bits};
use crate::value::{Bin, Fun, Op, Rel, Term, V, W};
use crate::view::World;
use crate::views::{view, whole};
use rayon::prelude::*;

/// A kind of fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fault {
    StoreOfZeroDropped,
    StoreWidth,
    FieldOffset,
    LessOrEqual,
    SignOfCompare,
    SideDropped,
    SignOfWidening,
}

pub const ALL: [Fault; 7] = [
    Fault::StoreOfZeroDropped,
    Fault::StoreWidth,
    Fault::FieldOffset,
    Fault::LessOrEqual,
    Fault::SignOfCompare,
    Fault::SideDropped,
    Fault::SignOfWidening,
];

impl Fault {
    pub fn name(self) -> &'static str {
        match self {
            Fault::StoreOfZeroDropped => "a store of 0 dropped",
            Fault::StoreWidth => "a store of another width",
            Fault::FieldOffset => "a field 4 further",
            Fault::LessOrEqual => "< for <=, or <= for <",
            Fault::SignOfCompare => "a signed compare for an unsigned one",
            Fault::SideDropped => "one side of && or || dropped",
            Fault::SignOfWidening => "widened with the wrong sign",
        }
    }

    /// Where `f` can have it: an operation, or a block.
    pub(crate) fn places(self, g: &Game, f: &Fun) -> Vec<usize> {
        if self == Fault::SideDropped {
            let preds = f.preds();
            let side = |&b: &usize| {
                let bl = &f.blocks[b];
                let Term::Br(_, x, y) = bl.term else {
                    return false;
                };
                let shares = |&p: &usize| match f.blocks[p].term {
                    Term::Br(_, a, c) => [a, c].iter().any(|s| *s == x || *s == y),
                    _ => false,
                };
                x != y && preds[b].len() == 1 && preds[b].iter().any(shares)
            };
            return f.live_blocks().filter(side).collect();
        }
        let live = f.live();
        // Where the sign can't be set, or nobody looks, it is no fault.
        let may = maybe_bits(f, &|f, v| g.narrow(f, v));
        let needed = needed_bits(g, f);
        // Nor where it is only told from numbers either sign reads alike.
        let mut told = vec![false; f.ops.len()];
        for v in (0..f.ops.len()).filter(|&v| live[v]) {
            for u in f.ops[v].uses() {
                let alike = match (&f.ops[v], &f.ops[u]) {
                    (Op::Rel(Rel::Eq | Rel::Ne, a, b), Op::Bits { n, .. }) => {
                        let with = f.konst(if *a == u { *b } else { *a });
                        with.is_some_and(|c| c >> (n - 1) == 0)
                    }
                    _ => false,
                };
                told[u] |= !alike;
            }
        }
        for v in f.live_blocks().flat_map(|b| f.blocks[b].term.uses()) {
            told[v] = true;
        }
        let effs = f.live_blocks().flat_map(|b| f.blocks[b].effs.iter());
        let effs: std::collections::BTreeSet<V> = effs.copied().collect();
        let apart = match self {
            Fault::LessOrEqual => apart(f),
            _ => Default::default(),
        };
        let has = |&x: &V| {
            let op = &f.ops[x];
            if !(effs.contains(&x) || live[x] && !op.is_effect()) {
                return false;
            }
            let far = |a: V| !matches!(f.ops[a], Op::Sp(_));
            match (self, op) {
                (Fault::StoreOfZeroDropped, Op::Store(_, a, zero)) => {
                    far(*a) && f.konst(*zero) == Some(0)
                }
                (Fault::StoreWidth, Op::Store(_, a, _)) => far(*a),
                (Fault::FieldOffset, Op::Load(_, a) | Op::Store(_, a, _)) => far(*a),
                (Fault::LessOrEqual, Op::Rel(r, ..)) => {
                    !matches!(r, Rel::Eq | Rel::Ne) && !apart.contains(&x)
                }
                (Fault::SignOfCompare, Op::Rel(r, a, b)) => {
                    !matches!(r, Rel::Eq | Rel::Ne) && (may[*a] | may[*b]) >> 31 != 0
                }
                (Fault::SignOfWidening, Op::Bits { lo: 0, n, v, .. }) => {
                    matches!(n, 8 | 16)
                        && told[x]
                        && may[*v] >> (n - 1) & 1 != 0
                        && needed[x] >> n != 0
                }
                _ => false,
            }
        };
        (0..f.ops.len()).filter(has).collect()
    }

    /// `f` with the fault at `p`.
    fn put(self, f: &Fun, p: usize) -> Fun {
        let mut f = f.clone();
        if self == Fault::SideDropped {
            let preds = f.preds();
            let Term::Br(_, x, y) = f.blocks[p].term else {
                unreachable!()
            };
            let shared = f.blocks[preds[p][0]].term.succs();
            f.blocks[p].term = Term::Jump(if shared.contains(&x) { y } else { x });
            return f;
        }
        let further = |f: &mut Fun, a: V| {
            let four = f.add(Op::Const(4));
            f.add(Op::Bin(Bin::Add, a, four))
        };
        f.ops[p] = match (self, f.ops[p].clone()) {
            (Fault::StoreOfZeroDropped, op) => {
                for b in &mut f.blocks {
                    b.effs.retain(|e| *e != p);
                }
                op
            }
            (Fault::StoreWidth, Op::Store(w, a, v)) => {
                Op::Store(if w == W::H { W::B } else { W::H }, a, v)
            }
            (Fault::FieldOffset, Op::Load(w, a)) => Op::Load(w, further(&mut f, a)),
            (Fault::FieldOffset, Op::Store(w, a, v)) => Op::Store(w, further(&mut f, a), v),
            (Fault::LessOrEqual, Op::Rel(r, a, b)) => {
                let r = match r {
                    Rel::Ult => Rel::Ule,
                    Rel::Ule => Rel::Ult,
                    Rel::Slt => Rel::Sle,
                    _ => Rel::Slt,
                };
                Op::Rel(r, a, b)
            }
            (Fault::SignOfCompare, Op::Rel(r, a, b)) => {
                let r = match r {
                    Rel::Ult => Rel::Slt,
                    Rel::Ule => Rel::Sle,
                    Rel::Slt => Rel::Ult,
                    _ => Rel::Ule,
                };
                Op::Rel(r, a, b)
            }
            (_, Op::Bits { v, lo, n, signed }) => Op::Bits {
                v,
                lo,
                n,
                signed: !signed,
            },
            (_, op) => op,
        };
        f
    }
}

/// The branches' conditions on two values that an earlier branch told apart:
/// with those, `<` is `<=`.
fn apart(f: &Fun) -> std::collections::BTreeSet<V> {
    let preds = f.preds();
    let sides = |v: V| match f.ops[v] {
        Op::Rel(r, a, b) => Some((r, [a, b])),
        _ => None,
    };
    // One number is one value or another.
    let same = |a: V, b: V| a == b || f.konst(a).is_some() && f.konst(a) == f.konst(b);
    let told = |b: usize, of: [V; 2]| {
        let (mut at, mut seen) = (b, 0);
        while let [p] = preds[at][..]
            && seen < f.blocks.len()
        {
            if let Term::Br(c, yes, no) = f.blocks[p].term
                && let Some((r @ (Rel::Eq | Rel::Ne), [x, y])) = sides(c)
                && at == (if r == Rel::Eq { no } else { yes })
                && yes != no
                && (same(x, of[0]) && same(y, of[1]) || same(x, of[1]) && same(y, of[0]))
            {
                return true;
            }
            (at, seen) = (p, seen + 1);
        }
        false
    };
    let of = |b: usize| match f.blocks[b].term {
        Term::Br(c, ..) => sides(c).filter(|s| told(b, s.1)).map(|_| c),
        _ => None,
    };
    f.live_blocks().filter_map(of).collect()
}

/// What came of one: the fault, the function, and whether it passed.
pub type Tried = (Fault, u32, bool);

/// Puts up to `count` faults of each kind into the values of functions `ks`,
/// and checks each on `runs` inputs.
pub fn all(g: &Game, ks: &[u32], count: usize, runs: usize, base: &Mem) -> Vec<Tried> {
    let mut todo = vec![];
    for fault in ALL {
        let mut at: Vec<(u32, usize)> = (ks.par_iter())
            .filter_map(|&k| Some((k, crate::lift::values(g, k).ok()?)))
            .flat_map_iter(|(k, f)| fault.places(g, f).into_iter().map(move |p| (k, p)))
            .collect();
        at.sort_by_key(|&(k, p)| Rng((k as u64) << 32 | p as u64).word());
        at.truncate(count);
        todo.extend(at.into_iter().map(|(k, p)| (fault, k, p)));
    }
    let (w, base) = (whole(g), std::sync::Mutex::new(base.clone()));
    let one = |m: &mut Mem, &(fault, k, p): &(Fault, u32, usize)| {
        let f = fault.put(crate::lift::values(g, k).unwrap(), p);
        let w = World::new(&w, &g.devices.words);
        let v = check((&w, &view(g, &f, None)), m, runs, 1, &mut |c, m, i| {
            c.values(m, i)
        });
        (fault, k, v.wrong.is_none())
    };
    todo.par_iter()
        .map_init(|| base.lock().unwrap().clone(), one)
        .collect()
}
