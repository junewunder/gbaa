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
use crate::value::{B, Bin, Fun, Op, Term, To, V, Wait};
use analysis::idle::{is_idle_edge, is_spin_at, is_spin_edge};
use std::collections::{BTreeMap, BTreeSet};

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

/// One of the game's list that isn't the way back of a loop: it would do
/// nothing, and nobody would know.
pub fn no_loop(g: &Game) -> Option<u32> {
    let of = |at: u32| is_spin_at(g.ctx.disc, g.rom, g.ctx.base, at, &g.spins);
    g.spins.iter().copied().find(|&at| !of(at))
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

/// The loops that nothing in them ends and that have no wait, or have it on
/// one way round and not on another: only time could, or an interrupt, and
/// none passes. Each by where it starts.
///
/// It is a search for such loops, no proof that there is none. What is in
/// memory a function that the loop calls may change, for all that is known
/// here: such a loop isn't told of. A store through a pointer that has
/// nothing to do with what is looked at is taken not to change that. The
/// remedy is the game's list, which every build reads, and not a wait in
/// this print alone.
pub fn endless(f: &Fun) -> Vec<u32> {
    let mut found = vec![];
    // Blocks to look in, and the loop whose waits were taken out of them.
    type Of = (BTreeSet<B>, Option<(B, BTreeSet<B>)>);
    let mut work: Vec<Of> = vec![(f.live_blocks().collect(), None)];
    while let Some((within, past)) = work.pop() {
        for l in rounds(f, &within) {
            let head = l.iter().copied().min_by_key(|&b| {
                let outside = |p: &B| within.contains(p) && !l.contains(p);
                let from = (within.iter()).filter(|p| f.blocks[**p].term.succs().contains(&b));
                (!(b == 0 || from.copied().any(|p| outside(&p))), b)
            });
            let head = head.expect("a loop has blocks");
            // What goes round past a wait is a loop of its own.
            let waits = |b: &B| f.blocks[*b].effs.iter().any(|&e| wait(f, e).is_some());
            if l.iter().any(waits) {
                let rest = l.iter().copied().filter(|b| !waits(b)).collect();
                work.push((rest, Some((head, l))));
                continue;
            }
            let whole = past.as_ref().filter(|p| l.contains(&p.0)).map(|p| &p.1);
            let whole = whole.unwrap_or(&l);
            if (Loop { f, l: &l, whole }).is_endless() {
                found.push(f.blocks[head].at);
            }
            // Those inside it.
            work.push((l.into_iter().filter(|&b| b != head).collect(), None));
        }
    }
    found.sort_unstable();
    found
}

/// The largest loops among some blocks.
fn rounds(f: &Fun, within: &BTreeSet<B>) -> Vec<BTreeSet<B>> {
    let next = |b: B| {
        let to = f.blocks[b].term.succs().into_iter();
        to.filter(|s| within.contains(s))
    };
    let mut back: BTreeMap<B, Vec<B>> = BTreeMap::new();
    for &b in within {
        next(b).for_each(|s| back.entry(s).or_default().push(b));
    }
    // The blocks, each after all that it leads to alone.
    let (mut order, mut seen) = (vec![], BTreeSet::new());
    for &b in within {
        let mut path = vec![(b, false)];
        while let Some((b, done)) = path.pop() {
            if done {
                order.push(b);
            } else if seen.insert(b) {
                path.push((b, true));
                path.extend(next(b).map(|s| (s, false)));
            }
        }
    }
    let (mut out, mut had) = (vec![], BTreeSet::new());
    for &b in order.iter().rev() {
        let (mut l, mut path) = (BTreeSet::new(), vec![b]);
        while let Some(b) = path.pop() {
            if had.insert(b) {
                l.insert(b);
                path.extend(back.get(&b).into_iter().flatten());
            }
        }
        if l.len() > 1 || l.iter().any(|&b| next(b).any(|s| s == b)) {
            out.push(l);
        }
    }
    out
}

/// What an address comes from.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Root {
    At(u32),
    Stack,
    From(V),
}

struct Loop<'a> {
    f: &'a Fun,
    l: &'a BTreeSet<B>,
    /// The same with its other ways round, which have a wait.
    whole: &'a BTreeSet<B>,
}

impl Loop<'_> {
    fn is_endless(&self) -> bool {
        let f = self.f;
        let effs = || self.l.iter().flat_map(|&b| &f.blocks[b].effs);
        let ways = || self.l.iter().map(|&b| &f.blocks[b].term);
        let phis = self.l.iter().flat_map(|&b| &f.blocks[b].phis);
        let own: BTreeSet<V> = effs().chain(phis).copied().collect();
        // What a value is made from that isn't from before the loop.
        let from = |v: V| match &f.ops[v] {
            o if (o.is_effect() || matches!(o, Op::Phi(_))) && !own.contains(&v) => vec![],
            o => o.uses().to_vec(),
        };
        // All that decides whether it goes on.
        let out = |l: &BTreeSet<B>| -> Vec<&Term> {
            let goes = |t: &&Term| t.succs().iter().any(|s| !l.contains(s));
            ways().filter(goes).collect()
        };
        // With no way out, whom it calls has the others' turns come.
        let closed = self.whole.iter().all(|&b| {
            let to = f.blocks[b].term.succs();
            to.iter().all(|s| self.whole.contains(s))
        });
        if closed && effs().any(|&e| matches!(f.ops[e], Op::Call(..))) {
            return false;
        }
        let mut work: Vec<V> = out(self.l).into_iter().flat_map(Term::uses).collect();
        let mut asked = BTreeSet::new();
        while let Some(v) = work.pop() {
            if asked.insert(v) {
                work.extend(from(v));
                // Which of them it is goes by the way that was taken.
                if matches!(f.ops[v], Op::Phi(_)) && from(v).len() > 1 {
                    work.extend(ways().flat_map(Term::uses));
                }
            }
        }
        let may = |v: V| own.contains(&v) && effs().any(|&e| self.meets(e, v));
        // Worked out from what it was: a count, a pointer that goes along.
        // What only gathers bits, loses them or turns them over and back gets
        // nowhere by itself: a second round has seen all that it can be.
        let counted = |v: V| {
            let (mut work, mut seen) = (from(v), BTreeSet::new());
            while let Some(u) = work.pop() {
                if seen.insert(u) {
                    work.extend(from(u));
                }
            }
            let stays = matches!(
                f.ops[v],
                Op::Phi(_)
                    | Op::Copy(_)
                    | Op::Sel(..)
                    | Op::Bits { lo: 0, .. }
                    | Op::Bin(Bin::Or | Bin::And | Bin::Xor, ..)
            );
            !stays && seen.contains(&v)
        };
        !asked.iter().any(|&v| may(v) || counted(v))
    }

    /// Whether what `s` does may be why `e` gives something else: a call gives
    /// what it likes, and changes all but a device. A store changes of a
    /// device only the very register.
    fn meets(&self, s: V, e: V) -> bool {
        let f = self.f;
        let (to, a, w, b) = match (&f.ops[s], &f.ops[e]) {
            (_, Op::Call(..)) => return true,
            (Op::Call(..), Op::Load(..)) => return !f.io_load(e),
            (Op::Store(to, a, _), Op::Load(w, b)) => (to, a, w, b),
            _ => return false,
        };
        let ((p, a), (q, b)) = (self.apart(*a), self.apart(*b));
        let over = a < b + w.bytes() as i64 && b < a + to.bytes() as i64;
        if p == q {
            return over;
        }
        let (Some(p), Some(q)) = (p, q) else {
            return false;
        };
        !f.io_load(e) && !self.roots(p).is_disjoint(&self.roots(q))
    }

    /// What an address is worked out from. What is read again from one place
    /// is the same each time, as far as is known here.
    fn roots(&self, v: V) -> BTreeSet<Root> {
        let f = self.f;
        let (mut work, mut seen, mut out) = (vec![v], BTreeSet::new(), BTreeSet::new());
        while let Some(v) = work.pop() {
            if !seen.insert(v) {
                continue;
            }
            match &f.ops[v] {
                // A number that is no address tells nothing.
                Op::Const(c) if *c >> 24 == 0 => {}
                Op::Const(c) => {
                    out.insert(Root::At(*c));
                }
                // The stack is one, wherever in it.
                Op::Sp(_) => {
                    out.insert(Root::Stack);
                }
                Op::Param(_) | Op::Entry(_) | Op::Call(..) => {
                    out.insert(Root::From(v));
                }
                o => work.extend(o.uses()),
            }
        }
        out
    }

    /// An address as a start, if it isn't a number, and how far from it.
    fn apart(&self, v: V) -> (Option<V>, i64) {
        let f = self.f;
        let v = f.now(v);
        match f.ops[v] {
            Op::Const(c) => (None, c as i64),
            Op::Bin(Bin::Add, a, k) if let Some(k) = f.konst(k) => {
                let (b, o) = self.apart(a);
                (b, o + k as i32 as i64)
            }
            _ => (Some(v), 0),
        }
    }
}
