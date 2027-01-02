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
use std::collections::BTreeMap;

/// What a jump by a table of those takes as so.
pub const INDEX: &str = "the index of a table is as it was when it was checked";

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
        let mut f = crate::build::build(g, k, false, &Default::default()).ok()?;
        Rules { w: g }.run(&mut f);
        Some(jumps(g, &f))
    });
    of.flatten_iter().collect()
}

fn jumps(g: &Game, f: &Fun) -> Vec<(u32, Vec<u32>)> {
    let preds = f.preds();
    let (up, _) = crate::tree::dominators(f.blocks.len(), &|b| f.blocks[b].term.succs());
    let over = |a: usize, mut b: usize| {
        while b != a && up[b] != b && up[b] != usize::MAX {
            b = up[b];
        }
        b == a
    };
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
        let n = (f.live_blocks()).find_map(|d| match f.blocks[d].term {
            Term::Br(c, yes, no) => {
                let (n, on) = limit(f, c, index)?;
                let way = if on { yes } else { no };
                // No way to the jump but by the check.
                (yes != no && preds[way] == [d] && over(way, b)).then_some(n)
            }
            _ => None,
        })?;
        let to = |i: u32| Some(key(g.word(base + 4 * i).filter(|t| t >> 25 == 4)?, true));
        Some((at, (0..n).map(to).collect::<Option<Vec<u32>>>()?))
    };
    f.live_blocks().filter_map(one).collect()
}

/// How many numbers from 0 on are left of the word that `index` is loaded
/// from where `c` is so, or where it isn't.
fn limit(f: &Fun, c: V, index: V) -> Option<(u32, bool)> {
    let Op::Load(W::W, at) = f.ops[index] else {
        return None;
    };
    let same = |x: V| match f.ops[x] {
        Op::Load(W::W, a) => a == at || f.konst(a).is_some() && f.konst(a) == f.konst(at),
        _ => false,
    };
    let (n, on) = match f.ops[c] {
        Op::Rel(Rel::Ult, x, k) if same(x) => (f.konst(k)?, true),
        Op::Rel(Rel::Ule, x, k) if same(x) => (f.konst(k)?.checked_add(1)?, true),
        Op::Rel(Rel::Ult, k, x) if same(x) => (f.konst(k)?.checked_add(1)?, false),
        Op::Rel(Rel::Ule, k, x) if same(x) => (f.konst(k)?, false),
        Op::LNot(c) => {
            let (n, on) = limit(f, c, index)?;
            return Some((n, !on));
        }
        _ => return None,
    };
    (2..=0x400).contains(&n).then_some((n, on))
}
