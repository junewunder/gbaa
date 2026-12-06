//! What a register holds at a block's start, as a sum of another's
//! (readable/index-fold-cross-block): `r6 = species << 2` before a loop
//! makes r6 four times what the loop's `species` reads, so an address
//! the loop builds from r6 indexes by `species`
//! (`gEvolutionTable[species][i]`); `r6 = 0x58` makes `r6 * v48` 0x58
//! steps of `v48`.
//!
//! Over the function's blocks, forwards, from nothing known at entry: a
//! register's [`Fact`] holds at a block's start where every way in says
//! the same. Inside a block a value is followed through its sum
//! ([`affine_by`]: adds, subtracts, shifts left and multiplies by
//! constants) down to the registers the block read on the way in
//! (`GetReg`, which the builder emits only before a block's first write
//! of the register, so it is the value coming in); a register a write
//! under a condition or a mode change leaves unsure is known as nothing.
//! A fact about `r` in terms of `y` holds only while `y` keeps the value
//! it had: a write to `y`, or a call (r0-r3, r12, lr), ends it.
//!
//! **A fact changes no address.** The printer only prints the same sum
//! from other names: `rX = rY * s + c` is proved, so `p + rX * k` and
//! `p + rY * (s * k) + c * k` are the same word.

use std::collections::BTreeSet;

use analysis::ir::{BinOp, Inst, Op, ValueId};

use super::fields::After;

/// What a register holds at a block's start: a constant, or another
/// register's value there (`y`) times `s` plus `c` (wrapping).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fact {
    Const(u32),
    Lin { y: u8, s: u32, c: u32 },
}

/// A block's registers' facts on the way in.
pub type Facts = [Option<Fact>; 16];

/// A sum: a constant plus leaves scaled by constants.
pub type Sum<K> = (u32, Vec<(K, u32)>);

/// `x` as a constant plus leaves scaled by constants ([`Sum`]), through
/// adds, subtracts (Thumb's `a + !b + 1` too), shifts left and
/// multiplies by a constant, `depth` deep. `pre(x)` is `x`'s sum where
/// the caller knows it without its op (a typed constant is a leaf, a
/// register read its [`Fact`]); `leaf(x)` where the op is no sum (or
/// past `depth`); `konst(x)` a constant operand of a shift or multiply.
/// The same leaf's scales are summed; `None` past four leaves.
pub fn affine_by<K: Copy + Eq>(
    insts: &[Inst],
    x: ValueId,
    depth: u32,
    pre: &dyn Fn(ValueId) -> Option<Sum<K>>,
    leaf: &dyn Fn(ValueId) -> Option<Sum<K>>,
    konst: &dyn Fn(ValueId) -> Option<u32>,
) -> Option<Sum<K>> {
    if let Some(s) = pre(x) {
        return Some(s);
    }
    if depth == 0 {
        return leaf(x);
    }
    let lin = |y: ValueId| affine_by(insts, y, depth - 1, pre, leaf, konst);
    let sum = |a: ValueId, b: ValueId, neg: bool| {
        let (ca, mut ta) = lin(a)?;
        let (cb, tb) = lin(b)?;
        let m = if neg { u32::MAX } else { 1 };
        for (l, s) in tb {
            match ta.iter_mut().find(|(k, _)| *k == l) {
                Some((_, t)) => *t = t.wrapping_add(s.wrapping_mul(m)),
                None => ta.push((l, s.wrapping_mul(m))),
            }
        }
        ta.retain(|&(_, s)| s != 0);
        (ta.len() <= 4).then_some((ca.wrapping_add(cb.wrapping_mul(m)), ta))
    };
    let scale = |y: ValueId, k: u32| {
        let (c, t) = lin(y)?;
        let t: Vec<_> = t
            .into_iter()
            .map(|(l, s)| (l, s.wrapping_mul(k)))
            .filter(|&(_, s)| s != 0)
            .collect();
        Some((c.wrapping_mul(k), t))
    };
    match insts[x.index()].op {
        Op::Const(c) | Op::Pool(c) => Some((c, Vec::new())),
        Op::Bin(BinOp::Add, a, b) => sum(a, b, false),
        Op::Bin(BinOp::Sub, a, b) => sum(a, b, true),
        Op::Adc { a, b, c } => match (&insts[c.index()].op, &insts[b.index()].op) {
            (Op::Bit(false), _) => sum(a, b, false),
            (Op::Bit(true), &Op::Not(z)) => sum(a, z, true),
            _ => leaf(x),
        },
        Op::Shift {
            kind: armv4t::sem::ShiftType::Lsl,
            v,
            amount,
        } => match konst(amount) {
            Some(n) if n & 0xff < 32 => scale(v, 1 << (n & 0xff)),
            _ => leaf(x),
        },
        Op::Bin(BinOp::Mul, a, b) => match (konst(a), konst(b)) {
            (_, Some(k)) => scale(a, k),
            (Some(k), _) => scale(b, k),
            _ => leaf(x),
        },
        _ => leaf(x),
    }
}

/// A register read's sum by what the block knows on the way in: its
/// constant, `c + y * s`, or itself.
fn entry_sum(facts: &Facts, r: usize) -> Sum<u8> {
    match facts[r] {
        Some(Fact::Const(k)) => (k, Vec::new()),
        Some(Fact::Lin { y, s, c }) => (c, vec![(y, s)]),
        None => (0, vec![(r as u8, 1)]),
    }
}

/// Whether the block changes registers wholesale (a user-bank write or
/// `msr cpsr`'s mode change), after which a read is no longer the value
/// coming in.
fn rebanks(op: &Op) -> bool {
    matches!(op, Op::SetUserReg(..) | Op::SetCpsr { .. })
}

/// Each block's [`Facts`] on the way in (`None`: no way in reaches it),
/// by an index into `blocks` (`blocks[0]` the entry). `out` as
/// [`super::fields::flow`]'s; the `SetReg`s in `skip` (a `for`'s steps
/// the printer leaves out) are writes of nothing known.
pub fn flow(
    blocks: &[&[Inst]],
    out: &dyn Fn(usize, usize) -> Vec<(usize, After)>,
    skip: &BTreeSet<(usize, usize)>,
) -> Vec<Option<Facts>> {
    let mut ins: Vec<Option<Facts>> = vec![None; blocks.len()];
    if let Some(e) = ins.first_mut() {
        *e = Some([None; 16]);
    }
    for round in 0.. {
        let mut changed = false;
        for b in 0..blocks.len() {
            let Some(entry) = ins[b] else {
                continue;
            };
            let insts = blocks[b];
            // Each register's value now: unwritten (the one coming in),
            // a value, or unsure.
            let mut cur: [Option<ValueId>; 16] = [None; 16];
            let mut written = 0u16;
            let mut unsure = 0u16;
            let mut wild = false;
            let pre = |x: ValueId| match insts[x.index()].op {
                Op::GetReg(r) => Some(entry_sum(&entry, r.index())),
                _ => None,
            };
            let konst = |x: ValueId| match insts[x.index()].op {
                Op::Const(c) | Op::Pool(c) => Some(c),
                Op::GetReg(r) => match entry[r.index()] {
                    Some(Fact::Const(k)) => Some(k),
                    _ => None,
                },
                _ => None,
            };
            for (i, inst) in insts.iter().enumerate() {
                match inst.op {
                    ref op if rebanks(op) => wild = true,
                    Op::SetReg(r, v) => {
                        let bit = 1 << r.index();
                        written |= bit;
                        if inst.guard.is_some() || skip.contains(&(b, i)) {
                            unsure |= bit;
                        } else {
                            unsure &= !bit;
                            cur[r.index()] = Some(v);
                        }
                    }
                    Op::Exit(_) => {
                        let mut now: Facts = [None; 16];
                        if !wild {
                            for (r, f) in now.iter_mut().enumerate().take(15) {
                                let bit = 1 << r;
                                let sum = if unsure & bit != 0 {
                                    None
                                } else if written & bit != 0 {
                                    let v = cur[r].expect("an unguarded write");
                                    affine_by(insts, v, 10, &pre, &|_| None, &konst)
                                } else {
                                    Some(entry_sum(&entry, r))
                                };
                                *f = match sum {
                                    Some((k, t)) if t.is_empty() => Some(Fact::Const(k)),
                                    Some((c, t)) => match t[..] {
                                        [(y, s)]
                                            if written & (1 << y) == 0
                                                && (usize::from(y), s, c) != (r, 1, 0) =>
                                        {
                                            Some(Fact::Lin { y, s, c })
                                        }
                                        _ => None,
                                    },
                                    None => None,
                                };
                            }
                        }
                        for (s, after) in out(b, i) {
                            let mut next = now;
                            if let After::Call(_) = after {
                                let gone = |r: usize| matches!(r, 0..=3 | 12 | 14);
                                for (r, f) in next.iter_mut().enumerate() {
                                    let lost = match f {
                                        Some(Fact::Lin { y, .. }) => gone(usize::from(*y)),
                                        _ => false,
                                    };
                                    if gone(r) || lost {
                                        *f = None;
                                    }
                                }
                            }
                            let joined = match &ins[s] {
                                None => next,
                                Some(old) => {
                                    let mut j = *old;
                                    for r in 0..16 {
                                        if j[r] != next[r] {
                                            j[r] = None;
                                        }
                                    }
                                    j
                                }
                            };
                            if ins[s] != Some(joined) {
                                ins[s] = Some(joined);
                                changed = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        // Every state only loses facts after its first, so this ends;
        // the cap is for a mistake.
        if !changed || round > 64 {
            break;
        }
    }
    ins
}

/// What a block's reads know, for [`super::fields`]' sums: its facts on
/// the way in, and its register reads (`GetReg`), by register, while
/// they are the value coming in.
#[derive(Clone, Debug, Default)]
pub struct Known {
    pub facts: Option<Facts>,
    pub gets: [Option<ValueId>; 16],
}

impl Known {
    /// Block `insts`' [`Known`] with `facts` on the way in: none where it
    /// rebanks registers.
    pub fn of(insts: &[Inst], facts: Option<Facts>) -> Known {
        let mut k = Known {
            facts,
            gets: [None; 16],
        };
        for (i, inst) in insts.iter().enumerate() {
            match inst.op {
                ref op if rebanks(op) => return Known::default(),
                Op::GetReg(r) if k.gets[r.index()].is_none() => {
                    k.gets[r.index()] = Some(ValueId(i as u32));
                }
                _ => {}
            }
        }
        k
    }

    /// The fact about register read `x` (`GetReg`), if any.
    pub fn fact(&self, insts: &[Inst], x: ValueId) -> Option<Fact> {
        match insts[x.index()].op {
            Op::GetReg(r) if self.gets[r.index()] == Some(x) => self.facts?[r.index()],
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use analysis::ir::Exit;
    use armv4t::sem::Reg;

    fn inst(op: Op) -> Inst {
        Inst { op, guard: None }
    }

    #[test]
    fn a_scaled_register_is_known_in_the_next_block() {
        let r = Reg;
        // Block 0: r6 = r4 << 2; r7 = 0x58; jump to 1.
        let b0 = [
            inst(Op::GetReg(r(4))),
            inst(Op::Const(2)),
            inst(Op::Shift {
                kind: armv4t::sem::ShiftType::Lsl,
                v: ValueId(0),
                amount: ValueId(1),
            }),
            inst(Op::SetReg(r(6), ValueId(2))),
            inst(Op::Const(0x58)),
            inst(Op::SetReg(r(7), ValueId(4))),
            inst(Op::Exit(Exit::Jump(ValueId(1)))),
        ];
        // Block 1: r4 = r4 + 1 (r6's fact ends), loops to itself.
        let b1 = [
            inst(Op::GetReg(r(4))),
            inst(Op::Const(1)),
            inst(Op::Bin(BinOp::Add, ValueId(0), ValueId(1))),
            inst(Op::SetReg(r(4), ValueId(2))),
            inst(Op::Exit(Exit::Jump(ValueId(1)))),
        ];
        let blocks: [&[Inst]; 2] = [&b0, &b1];
        let out = |b: usize, _| match b {
            0 => vec![(1, After::Jump)],
            _ => vec![(1, After::Jump)],
        };
        let ins = flow(&blocks, &out, &BTreeSet::new());
        let one = ins[1].expect("reached");
        // r4 changes in the loop, so r6 = r4 * 4 holds on neither way
        // in; r7's constant does.
        assert_eq!(one[6], None);
        assert_eq!(one[7], Some(Fact::Const(0x58)));
        // Without the loop, r6's holds.
        let out = |b: usize, _| match b {
            0 => vec![(1, After::Jump)],
            _ => vec![],
        };
        let ins = flow(&blocks, &out, &BTreeSet::new());
        let one = ins[1].expect("reached");
        assert_eq!(one[6], Some(Fact::Lin { y: 4, s: 4, c: 0 }));
        // A call keeps r4-r11, and facts about them.
        let out = |b: usize, _| match b {
            0 => vec![(1, After::Call(None))],
            _ => vec![],
        };
        let ins = flow(&blocks, &out, &BTreeSet::new());
        assert_eq!(
            ins[1].expect("reached")[6],
            Some(Fact::Lin { y: 4, s: 4, c: 0 })
        );
    }
}
