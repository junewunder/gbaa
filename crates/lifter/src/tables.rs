//! Jump tables that discovery finds no limit for, as the code loads the index
//! once to hold it to its limit and once more for the jump. Nothing says that
//! the word is the same then, but the compiler only writes that for C that
//! says the variable twice, so it is taken to be, which the verdict names
//! ([`crate::value::Fun::assumed`]).

use crate::game::Game;
use crate::simp::Rules;
use crate::value::{Bin, Fun, Op, Rel, Term, V, W};
use codegen::func::{Plan, exits, key};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// By the jump's address, where each word of its table goes.
pub fn found(g: &Game) -> BTreeMap<u32, Vec<u32>> {
    let all = g.blocks.par_iter().filter(|(_, f)| {
        f.blocks.values().any(|gb| {
            let open = |p: &Plan| {
                matches!(
                    p,
                    Plan::Dynamic {
                        ret: None,
                        target: None,
                        ..
                    }
                )
            };
            // `mov pc, r0`; a return is a `bx` or a `pop`.
            (exits(g.ctx_at(gb.key), gb).iter()).any(|x| {
                let code = g.word(x.at & !3).map(|w| w >> (8 * (x.at & 2)) & 0xffff);
                let moves = code.is_some_and(|c| c & 0xff87 == 0x4687 && c != 0x46f7);
                gb.block.thumb
                    && open(&x.plan)
                    && moves
                    && g.ctx.table_targets(x.at, true).is_none()
            })
        })
    });
    let of = all.filter_map(|(&k, _)| {
        let mut f = crate::build::build(g, k, false, &BTreeSet::new()).ok()?;
        Rules { w: g }.run(&mut f);
        Some(jumps(g, &f))
    });
    of.flatten_iter().collect()
}

fn jumps(g: &Game, f: &Fun) -> Vec<(u32, Vec<u32>)> {
    let one = |b: usize| {
        let Term::Leave(to, _, at) = f.blocks[b].term else {
            return None;
        };
        let (base, Op::Load(_, a)) = (f.table_of(to)?, &f.ops[to]) else {
            return None;
        };
        let index = f.ops[*a].uses().into_iter().find_map(|x| match f.ops[x] {
            Op::Bin(Bin::Shl, i, n) if f.konst(n) == Some(2) => Some(i),
            _ => None,
        })?;
        let n = (f.live_blocks()).find_map(|b| match f.blocks[b].term {
            Term::Br(c, ..) => limit(f, c, index),
            _ => None,
        })?;
        let to = |i: u32| Some(key(g.word(base + 4 * i).filter(|t| t >> 25 == 4)?, true));
        Some((at, (0..n).map(to).collect::<Option<Vec<u32>>>()?))
    };
    f.live_blocks().filter_map(one).collect()
}

/// How many numbers from 0 on `c` leaves the word that `index` is loaded from.
fn limit(f: &Fun, c: V, index: V) -> Option<u32> {
    let Op::Load(W::W, at) = f.ops[index] else {
        return None;
    };
    let same = |x: V| match f.ops[x] {
        Op::Load(W::W, a) => a == at || f.konst(a).is_some() && f.konst(a) == f.konst(at),
        _ => false,
    };
    let n = match f.ops[c] {
        Op::Rel(Rel::Ult, x, k) if same(x) => f.konst(k)?,
        Op::Rel(Rel::Ule, x, k) if same(x) => f.konst(k)?.checked_add(1)?,
        Op::Rel(Rel::Ult, k, x) if same(x) => f.konst(k)?.checked_add(1)?,
        Op::Rel(Rel::Ule, k, x) if same(x) => f.konst(k)?,
        Op::LNot(c) => return limit(f, c, index),
        _ => return None,
    };
    (2..=0x400).contains(&n).then_some(n)
}
