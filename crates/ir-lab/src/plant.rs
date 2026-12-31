//! Mistakes on purpose, to see which the checks catch.

use crate::check::Rng;
use crate::value::{Bin, Fun, Op, Rel, Term, W};

/// One wrong edit of a live value, and what it was.
pub fn plant(f: &mut Fun, r: &mut Rng) -> Option<&'static str> {
    let live = f.live();
    let vs: Vec<usize> = (0..f.ops.len())
        .filter(|&v| {
            live[v]
                && !matches!(
                    f.ops[v],
                    Op::Param(_) | Op::Sp(_) | Op::Entry(_) | Op::Undef(_) | Op::Copy(_)
                )
        })
        .collect();
    let brs: Vec<usize> = f
        .live_blocks()
        .filter(|&b| matches!(f.blocks[b].term, Term::Br(..)))
        .collect();
    if vs.is_empty() {
        return None;
    }
    for _ in 0..50 {
        if !brs.is_empty() && r.below(12) == 0 {
            let b = r.one(&brs);
            if let Term::Br(_, x, y) = &mut f.blocks[b].term {
                std::mem::swap(x, y);
            }
            return Some("a branch the other way round");
        }
        let v = r.one(&vs);
        let k = r.below(3);
        let (op, say) = match f.ops[v].clone() {
            Op::Const(c) => (
                Op::Const([c.wrapping_add(1), c.wrapping_sub(1), c ^ 0x80][k]),
                "a constant a little off",
            ),
            Op::Bin(o, a, b) => match (o, k) {
                (Bin::Add, _) => (
                    Op::Bin([Bin::Sub, Bin::Or, Bin::Xor][k], a, b),
                    "another operation",
                ),
                (Bin::Sub, 0) => (Op::Bin(o, b, a), "operands swapped"),
                (Bin::Sub, _) => (Op::Bin(Bin::Add, a, b), "another operation"),
                (Bin::And, _) => (
                    Op::Bin([Bin::Or, Bin::Xor, Bin::Add][k], a, b),
                    "another operation",
                ),
                (Bin::Or, _) => (
                    Op::Bin([Bin::And, Bin::Xor, Bin::Add][k], a, b),
                    "another operation",
                ),
                (Bin::Shr, _) => (Op::Bin(Bin::Sar, a, b), "a shift's sign"),
                (Bin::Sar, _) => (Op::Bin(Bin::Shr, a, b), "a shift's sign"),
                (Bin::SDiv, _) => (Op::Bin(Bin::UDiv, a, b), "a division's sign"),
                (Bin::Mul, _) => (Op::Bin(Bin::Add, a, b), "another operation"),
                _ => continue,
            },
            Op::Rel(o, a, b) => {
                let n = match (o, k) {
                    (Rel::Eq, _) => Rel::Ne,
                    (Rel::Ne, _) => Rel::Eq,
                    (Rel::Ult, 0) => Rel::Ule,
                    (Rel::Ult, _) => Rel::Slt,
                    (Rel::Ule, 0) => Rel::Ult,
                    (Rel::Ule, _) => Rel::Sle,
                    (Rel::Slt, 0) => Rel::Sle,
                    (Rel::Slt, _) => Rel::Ult,
                    (Rel::Sle, 0) => Rel::Slt,
                    (Rel::Sle, _) => Rel::Ule,
                };
                (Op::Rel(n, a, b), "another comparison")
            }
            Op::Sel(c, a, b) => (Op::Sel(c, b, a), "a choice the other way round"),
            Op::Bits { v, lo, n, signed } => match k {
                0 => (
                    Op::Bits {
                        v,
                        lo,
                        n,
                        signed: !signed,
                    },
                    "a narrowing's sign",
                ),
                1 if n > 1 => (
                    Op::Bits {
                        v,
                        lo,
                        n: n - 1,
                        signed,
                    },
                    "a bit too few",
                ),
                _ if lo + n < 32 => (
                    Op::Bits {
                        v,
                        lo,
                        n: n + 1,
                        signed,
                    },
                    "a bit too many",
                ),
                // Dropped: "it already fits".
                _ => (Op::Copy(v), "a narrowing dropped"),
            },
            Op::LNot(a) => (Op::Copy(a), "a not dropped"),
            Op::Load(w, a) => (
                Op::Load(if w == W::B { W::H } else { W::B }, a),
                "a load's width",
            ),
            Op::Store(w, a, x) => match k {
                0 => {
                    for b in &mut f.blocks {
                        b.effs.retain(|&e| e != v);
                    }
                    return Some("a store dropped");
                }
                _ => (
                    Op::Store(if w == W::B { W::H } else { W::B }, a, x),
                    "a store's width",
                ),
            },
            Op::Call(to, mut a) if a.len() > 1 => {
                a.swap(0, 1);
                (Op::Call(to, a), "two arguments swapped")
            }
            Op::Phi(mut a) if a.len() > 1 => {
                let x = a[0].1;
                a[0].1 = a[1].1;
                a[1].1 = x;
                (Op::Phi(a), "a join's values swapped")
            }
            _ => continue,
        };
        // Two effects the other way round.
        if f.ops[v].is_effect() && r.below(3) == 0 {
            for b in &mut f.blocks {
                if let Some(i) = b.effs.iter().position(|&e| e == v)
                    && i + 1 < b.effs.len()
                    && !f.ops[b.effs[i + 1]].uses().contains(&v)
                {
                    b.effs.swap(i, i + 1);
                    return Some("two effects the other way round");
                }
            }
        }
        if op == f.ops[v] {
            continue;
        }
        f.ops[v] = op;
        return Some(say);
    }
    None
}
