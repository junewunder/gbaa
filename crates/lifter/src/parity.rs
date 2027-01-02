//! Which halves the code loads from an address that may be odd. Off its
//! alignment a half comes turned into the register, its low byte on top: a
//! load of a `u16` has no place for that, and no program in C means it. So it
//! is only taken for a load of that kind where something looks at the top and
//! something shows that the address may be odd: a byte's index added to one
//! that isn't, here or in a caller. An address that comes from where nobody sees is taken to be even,
//! as the check takes it ([`crate::check`]).

use crate::game::Game;
use crate::simp::needed_bits;
use crate::value::{Bin, Fun, Op, To, V, W};
use rayon::prelude::*;
use std::collections::BTreeSet;

/// What is known of a number's last bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Last {
    Zero,
    /// It comes from where nobody sees.
    Any,
    /// It counts one by one, or was set.
    Maybe,
}

/// That of each of `f`'s values; `came`: those of its arguments that a caller
/// passes something that may be odd.
fn last(f: &Fun, came: &BTreeSet<(u32, usize)>) -> Vec<Last> {
    use Last::*;
    let live = f.live();
    let mut l = vec![Zero; f.ops.len()];
    loop {
        let mut more = false;
        for v in (0..f.ops.len()).filter(|&v| live[v]) {
            let g = |x: V| l[x];
            let bit = |c: u32| if c & 1 == 0 { Zero } else { Maybe };
            let new = match &f.ops[v] {
                Op::Const(c) => bit(*c),
                Op::Sp(o) => bit(*o as u32),
                Op::Param(n) if came.contains(&(f.key, *n)) => Maybe,
                // So few that they are an index.
                Op::Bits { n: ..8, .. } => Maybe,
                Op::Copy(a) | Op::Neg(a) | Op::Bits { v: a, lo: 0, .. } => g(*a),
                Op::Phi(a) => a.iter().map(|x| g(x.1)).max().unwrap_or(Any),
                Op::Sel(_, a, b) => g(*a).max(g(*b)),
                Op::Bin(o, a, b) => match (o, f.konst(*b)) {
                    (Bin::And, Some(c)) if c & 1 == 0 => Zero,
                    (Bin::And, Some(c)) if c < 0xff => Maybe,
                    (Bin::And, _) => g(*a).min(g(*b)),
                    (Bin::Shl, Some(1..)) => Zero,
                    (Bin::Mul, _) => g(*a).min(g(*b)),
                    (Bin::Add | Bin::Sub | Bin::Or | Bin::Xor, _) => g(*a).max(g(*b)),
                    _ => Any,
                },
                _ => Any,
            };
            if new > l[v] {
                (l[v], more) = (new, true);
            }
        }
        if !more {
            return l;
        }
    }
}

/// Finds those loads, for [`Game::odds`]; gives the functions that have new
/// ones.
pub fn find(g: &mut Game) -> BTreeSet<u32> {
    let fs: Vec<&Fun> = g.values.values().flatten().collect();
    // The arguments passed, by function and number, and the loads.
    type Found = (Vec<(u32, usize)>, Vec<u32>);
    let mut came = BTreeSet::new();
    let all = loop {
        let all: Vec<Found> = (fs.par_iter())
            .map(|f| {
                let (l, live) = (last(f, &came), f.live());
                let needed = needed_bits(g, f);
                let (mut passed, mut odd) = (vec![], vec![]);
                for v in (0..f.ops.len()).filter(|&v| live[v]) {
                    match &f.ops[v] {
                        Op::Call(To::Fn(k), args) => {
                            let odd = (0..args.len()).filter(|&i| l[args[i]] == Last::Maybe);
                            passed.extend(odd.map(|i| (*k, i)));
                        }
                        // The rest of it is as of one that isn't turned: the
                        // one byte there.
                        Op::Load(W::H, a) if l[*a] == Last::Maybe && needed[v] >> 16 != 0 => {
                            odd.extend(f.at.get(&v))
                        }
                        _ => {}
                    }
                }
                (passed, odd)
            })
            .collect();
        let n = came.len();
        came.extend(all.iter().flat_map(|a| a.0.iter().copied()));
        if came.len() == n {
            break all;
        }
    };
    let found = fs.iter().zip(all).map(|(f, a)| (f.key, a.1));
    let found: Vec<(u32, Vec<u32>)> = found.filter(|f| !f.1.is_empty()).collect();
    let mut new = BTreeSet::new();
    for (k, at) in found {
        let has = g.odds.entry(k).or_default();
        for a in at {
            if has.insert(a) {
                new.insert(k);
            }
        }
    }
    new
}
