//! Which variables may be read where nothing has set them: not every way to
//! where a variable is joined sets it, and from one that doesn't, what reads
//! it can be come to, for all that is seen. Of what a branch goes by this is
//! followed: what was so on the way there, and the numbers that variables were
//! given (`if (c) x = 1; .. if (c) f(x);`, or a `found`).

use crate::game::Game;
use crate::value::{Fun, Op, Rel, Term, To, V, Why};
use crate::word::eval_rel;
use std::collections::{BTreeMap, BTreeSet};

/// Where a walk gives up, and the variable is taken to be read.
const MOST: usize = 2000;

/// What is known at some place on a way.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Known {
    /// Joins that have what nothing set.
    unset: BTreeSet<V>,
    /// What branches went by.
    so: BTreeMap<V, bool>,
    /// Joins that have a number.
    is: BTreeMap<V, u32>,
}

/// Those variables, by where they are joined: a way there leaves what was in
/// the register or the stack word before. And those that no way sets.
pub fn not_set(w: &Game, f: &Fun) -> BTreeSet<String> {
    let origins = f.origins();
    let name = |(_, b, v): (usize, usize, V)| match origins.get(&v) {
        Some(o) => o.to_string(),
        None => format!("what is joined at 0x{:08x}", f.blocks[b].at),
    };
    // What no way at all sets is used as it is.
    let used = crate::frame::lacks(w, f).into_iter();
    let used = used.filter_map(|(why, _)| match why {
        Why::Left(None, at) => Some(format!("{at}, as a call left it,")),
        Why::Said(_) => Some("a variable that nothing sets".to_string()),
        _ => None,
    });
    let all = ways(w, f).into_iter().map(name).chain(used);
    all.chain(unpassed(w, f)).collect()
}

/// The arguments that a function called by name looks at and the call doesn't
/// pass, as nothing here set them: the last ones ([`crate::frame`]). The
/// machine has what was in the register, such as what another call left.
fn unpassed(w: &Game, f: &Fun) -> Vec<String> {
    let live = f.live();
    let calls = (f.ops.iter().enumerate()).filter(|c| live[c.0]);
    let short = calls.filter_map(|(v, o)| {
        let Op::Call(To::Fn(k), args) = o else {
            return None;
        };
        let (k, at) = (*k, *f.at.get(&v)?);
        let takes = w.sigs.get(&k)?.params.len();
        let not = (args.len()..takes).filter(move |&i| uses(w, (k, i), &mut BTreeSet::new()));
        Some(not.map(move |i| format!("argument {i} of the call at 0x{at:08x}")))
    });
    short.flatten().collect()
}

/// The ways on which nothing set what may be read after: from which block to
/// which, and what is joined there.
pub fn ways(w: &Game, f: &Fun) -> BTreeSet<(usize, usize, V)> {
    let undef = |v: V| matches!(f.ops[v], Op::Undef(_));
    let args = |v: V| match &f.ops[v] {
        Op::Phi(a) => &a[..],
        _ => &[],
    };
    let mut ways = vec![];
    for b in f.live_blocks() {
        for &v in &f.blocks[b].phis {
            let from = args(v).iter().filter(|a| undef(a.1));
            ways.extend(from.map(|a| (a.0, b, v)));
        }
    }
    if ways.is_empty() {
        return BTreeSet::new();
    }
    let walk = Walk::new(w, f);
    let read = ways.into_iter().filter(|&(p, b, v)| walk.read(p, b, v));
    read.collect()
}

/// Whether function `k` makes something of its argument `i`, or hands it on to
/// one that does: by its values, as they are in the end. `seen`: those that
/// are being looked at.
fn uses(w: &Game, (k, i): (u32, usize), seen: &mut BTreeSet<(u32, usize)>) -> bool {
    if !looks(w, k, i) || !seen.insert((k, i)) {
        return false;
    }
    let Some(Ok(f)) = w.values.get(&k) else {
        return true;
    };
    let live = f.live();
    let its = |v: V| matches!(f.ops[v], Op::Param(n) if n == i);
    let mut ops = (0..f.ops.len()).filter(|&v| live[v]);
    ops.any(|v| match &f.ops[v] {
        Op::Call(To::Fn(to), args) => {
            let mut on = (0..args.len()).filter(|&n| its(args[n]));
            on.any(|n| uses(w, (*to, n), seen))
        }
        // As many as someone says it passes.
        Op::Call(To::Ptr(p), args) => {
            let n = f.at.get(&v).and_then(|&at| w.facts.passes(at));
            its(*p) || args.iter().take(n.unwrap_or(args.len())).any(|&a| its(a))
        }
        op => op.any_use(its),
    }) || (f.live_blocks()).any(|b| f.blocks[b].term.uses().into_iter().any(its))
}

/// Whether function `k` looks at its argument `i`, for all that is known.
pub fn looks(w: &Game, k: u32, i: usize) -> bool {
    let s = w.sigs.get(&k).and_then(|s| s.params.get(i));
    s.is_none_or(|p| p.read())
}

struct Walk<'a> {
    w: &'a Game,
    f: &'a Fun,
    live: Vec<bool>,
    /// The block each is always come to from, last.
    over: Vec<usize>,
}

impl<'a> Walk<'a> {
    fn new(w: &'a Game, f: &'a Fun) -> Walk<'a> {
        let to = |b: usize| f.blocks[b].term.succs();
        Walk {
            w,
            f,
            live: f.live(),
            over: crate::tree::dominators(f.blocks.len(), &to).0,
        }
    }

    /// Whether `v`, joined at `b`, may be read with what it has from `p`.
    fn read(&self, p: usize, b: usize, v: V) -> bool {
        let mut at = Known::default();
        // What every way to `p` went by, the last time it was there.
        let mut to = p;
        while to != 0 && self.over[to] != usize::MAX {
            let over = self.over[to];
            if let Term::Br(c, x, y) = self.f.blocks[over].term
                && let Some(so) = self.only(over, to, x, y)
            {
                at.so.insert(c, so);
            }
            to = over;
        }
        if let Term::Br(c, x, y) = self.f.blocks[p].term
            && x != y
        {
            at.so.insert(c, x == b);
        }
        let mut first = self.goes(p, b, &at);
        first.unset = BTreeSet::from([v]);
        let (mut work, mut seen) = (vec![(b, first)], BTreeSet::new());
        while let Some((b, at)) = work.pop() {
            if at.unset.is_empty() || !seen.insert((b, at.clone())) {
                continue;
            }
            if seen.len() > MOST || self.reads(b, &at.unset) {
                return true;
            }
            let at = self.done(b, at);
            let to = match &self.f.blocks[b].term {
                Term::Br(c, x, y) => match self.so(*c, &at) {
                    Some(so) => vec![if so { *x } else { *y }],
                    None => vec![*x, *y],
                },
                t => t.succs(),
            };
            work.extend(to.into_iter().map(|t| (t, self.goes(b, t, &at))));
        }
        false
    }

    /// Which way the branch at `over` went to come to `to`, if only one
    /// leads there: to `x` if what it goes by is so, or to `y`.
    fn only(&self, over: usize, to: usize, x: usize, y: usize) -> Option<bool> {
        let leads = |first: usize| {
            let (mut work, mut seen) = (vec![first], BTreeSet::from([over]));
            while let Some(b) = work.pop() {
                if b == to {
                    return true;
                }
                if seen.insert(b) {
                    work.extend(self.f.blocks[b].term.succs());
                }
            }
            false
        };
        match (leads(x), leads(y)) {
            (true, false) => Some(true),
            (false, true) => Some(false),
            _ => None,
        }
    }

    /// What is known once it goes from `b` to `to`, whose joins are made anew.
    fn goes(&self, b: usize, to: usize, at: &Known) -> Known {
        let phis = &self.f.blocks[to].phis;
        let mut next = self.without(at, phis);
        for &q in phis {
            let Op::Phi(a) = &self.f.ops[q] else { continue };
            let Some(&(_, x)) = a.iter().find(|a| a.0 == b) else {
                continue;
            };
            if self.of(x, &at.unset) {
                next.unset.insert(q);
            } else if let Some(n) = self.number(x, at) {
                next.is.insert(q, n);
            }
        }
        next
    }

    /// The same after what `b` loads and calls.
    fn done(&self, b: usize, at: Known) -> Known {
        self.without(&at, &self.f.blocks[b].effs)
    }

    /// What is known that isn't of any of `new`.
    fn without(&self, at: &Known, new: &[V]) -> Known {
        let new: BTreeSet<V> = new.iter().copied().collect();
        let mut at = at.clone();
        at.unset.retain(|v| !new.contains(v));
        at.is.retain(|v, _| !new.contains(v));
        at.so.retain(|&v, _| !self.of(v, &new));
        at
    }

    /// Whether `x` is one of `all`, or is worked out from one where it is
    /// used.
    fn of(&self, x: V, all: &BTreeSet<V>) -> bool {
        let (mut todo, mut seen) = (vec![x], BTreeSet::new());
        while let Some(x) = todo.pop() {
            if all.contains(&x) {
                return true;
            }
            let op = &self.f.ops[x];
            if !op.is_effect() && !matches!(op, Op::Phi(_)) && seen.insert(x) {
                todo.extend(op.uses());
            }
        }
        false
    }

    /// Whether block `b` does anything that goes by one of `all`.
    fn reads(&self, b: usize, all: &BTreeSet<V>) -> bool {
        let b = &self.f.blocks[b];
        let effs = b.effs.iter().filter(|&&e| self.live[e]);
        let mut effs = effs.flat_map(|&e| match &self.f.ops[e] {
            Op::Call(To::Fn(k), args) => {
                let args = args.iter().enumerate();
                let args = args.filter(|a| looks(self.w, *k, a.0));
                args.map(|a| *a.1).collect::<Vec<V>>()
            }
            op => op.uses().to_vec(),
        });
        effs.any(|x| self.of(x, all)) || b.term.uses().iter().any(|&x| self.of(x, all))
    }

    fn number(&self, x: V, at: &Known) -> Option<u32> {
        self.f.konst(x).or_else(|| at.is.get(&x).copied())
    }

    /// Whether `c` is so, if that is known.
    fn so(&self, c: V, at: &Known) -> Option<bool> {
        if let Some(n) = self.number(c, at) {
            return Some(n != 0);
        }
        if let Some((_, so)) = at.so.iter().find(|s| self.same(*s.0, c)) {
            return Some(*so);
        }
        match self.f.ops[c] {
            Op::LNot(a) => self.so(a, at).map(|so| !so),
            Op::Rel(r, a, b) => {
                if let (Some(a), Some(b)) = (self.number(a, at), self.number(b, at)) {
                    return Some(eval_rel(r, a, b));
                }
                // The same asked the other way.
                let (r, a, b) = match r {
                    Rel::Eq => (Rel::Ne, a, b),
                    Rel::Ne => (Rel::Eq, a, b),
                    Rel::Ult => (Rel::Ule, b, a),
                    Rel::Ule => (Rel::Ult, b, a),
                    Rel::Slt => (Rel::Sle, b, a),
                    Rel::Sle => (Rel::Slt, b, a),
                };
                let not = |s: &(&V, &bool)| match self.f.ops[*s.0] {
                    Op::Rel(o, x, y) => o == r && self.same(x, a) && self.same(y, b),
                    _ => false,
                };
                at.so.iter().find(not).map(|s| !s.1)
            }
            _ => None,
        }
    }

    /// Whether two are one value, where both are worked out at one place.
    fn same(&self, a: V, b: V) -> bool {
        let (x, y) = (&self.f.ops[a], &self.f.ops[b]);
        a == b
            || !x.is_effect()
                && !matches!(x, Op::Phi(_) | Op::Undef(_))
                && std::mem::discriminant(x) == std::mem::discriminant(y)
                && match (x, y) {
                    (Op::Rel(o, ..), Op::Rel(p, ..)) if o != p => false,
                    (Op::Bin(o, ..), Op::Bin(p, ..)) if o != p => false,
                    (Op::Rel(..) | Op::Bin(..) | Op::Not(_) | Op::Neg(_) | Op::LNot(_), _) => {
                        let (x, y) = (x.uses(), y.uses());
                        x.iter().zip(&y).all(|(a, b)| self.same(*a, *b))
                    }
                    _ => x == y,
                }
    }
}
