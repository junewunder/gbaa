//! Loops in which a program waits: on a real console time passes in them,
//! ours has to be told to let it. Which they are is read from the code alone
//! (`armv4t::idle`), and is the same for every build of a game: a loop that
//! only looks, and one that calls and could be waiting through what it
//! calls. The branch back is a call to a [`Wait`], so nothing moves across
//! it, no loop loses it, and the check sees it where the ARM code has it.

use crate::game::Game;
use crate::value::{B, Bin, Fun, Op, Term, To, V, Wait};
use analysis::idle::{is_idle_edge, is_spin_edge};
use std::collections::BTreeSet;

/// What a branch at `at` to `k` is the way back of.
pub fn back(w: &Game, at: u32, k: u32, thumb: bool) -> Option<Wait> {
    let fetch = |a: u32| {
        let word = w.word(a & !3).unwrap_or(0);
        if thumb {
            word >> (8 * (a & 2)) & 0xffff
        } else {
            word
        }
    };
    let to = k & !1;
    if is_idle_edge(fetch, at, to, thumb) {
        return Some(Wait::Idle);
    }
    is_spin_edge(fetch, at, to, thumb).then_some(Wait::Spin)
}

/// The waits a function has, each with its branch's address.
pub fn all(f: &Fun) -> impl Iterator<Item = (Wait, u32)> + '_ {
    let effs = f.live_blocks().flat_map(|b| &f.blocks[b].effs);
    effs.filter_map(|&e| wait(f, e))
}

fn wait(f: &Fun, e: V) -> Option<(Wait, u32)> {
    match f.ops[e] {
        Op::Call(To::Wait(w, at), _) => Some((w, at)),
        _ => None,
    }
}

/// Drops those no one waits at: a loop that goes by a count ends by itself,
/// and not every branch back is a loop's.
pub fn sift(f: &mut Fun) {
    let preds = f.preds();
    let mut not = vec![];
    for b in f.live_blocks() {
        let Term::Jump(head) = f.blocks[b].term else {
            continue;
        };
        for &e in &f.blocks[b].effs {
            if let Some((Wait::Spin, _)) = wait(f, e) {
                let tests = preds[b].iter().chain([&head, &b]);
                if tests.into_iter().any(|&t| counts(f, t, head)) || !leads(f, head, b) {
                    not.push((b, e));
                }
            }
        }
    }
    for (b, e) in not {
        f.blocks[b].effs.retain(|x| *x != e);
    }
}

/// Whether the code goes from one block to another.
fn leads(f: &Fun, from: B, to: B) -> bool {
    let (mut seen, mut todo) = (BTreeSet::new(), vec![from]);
    while let Some(b) = todo.pop() {
        if seen.insert(b) {
            todo.extend(f.blocks[b].term.succs());
        }
    }
    seen.contains(&to)
}

/// Whether the test at the end of `b` is of what goes up or down by as much
/// on each pass of the loop from `head`.
fn counts(f: &Fun, b: B, head: B) -> bool {
    let Term::Br(c, ..) = f.blocks[b].term else {
        return false;
    };
    // What is counted from, and whether something was added.
    let from = |mut v: V| {
        let mut moved = false;
        loop {
            match f.ops[v] {
                Op::Bits { v: x, lo: 0, .. } => v = x,
                Op::Bin(Bin::Add, x, k) if f.konst(k).is_some_and(|k| k != 0) => {
                    (v, moved) = (x, true)
                }
                _ => return (v, moved),
            }
        }
    };
    let steps = |v: V| {
        let (p, _) = from(v);
        f.blocks[head].phis.contains(&p)
            && matches!(&f.ops[p], Op::Phi(all) if all.iter().any(|a| from(a.1) == (p, true)))
    };
    matches!(f.ops[c], Op::Rel(_, x, y) if steps(x) || steps(y))
}
