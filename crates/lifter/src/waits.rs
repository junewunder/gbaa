//! Loops in which a program waits: on a real console time passes in them,
//! ours has to be told to let it. Which they are is read from the code alone
//! (`armv4t::idle`), and is the same for every build of a game: a loop that
//! only looks, and one that calls and could be waiting through what it
//! calls, and the few that a game's list adds
//! (`crates/runtime/spins.toml`). One that goes by a count is marked like the others: passes are
//! counted till time has to go on, and every build has to count the same.
//! The branch back is a call to a [`Wait`], so nothing moves across
//! it, no loop loses it, and the check sees it where the ARM code has it.

use crate::game::Game;
use crate::value::{Fun, Op, To, V, Wait};
use analysis::idle::{is_idle_edge, is_spin_edge};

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
    let listed = to <= at && w.spins.contains(&at);
    (listed || is_spin_edge(fetch, at, to, thumb)).then_some(Wait::Spin)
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
