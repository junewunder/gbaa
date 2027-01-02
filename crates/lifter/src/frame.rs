//! The stack: saved registers, spills and arguments become values; what
//! has its address taken stays, as an object of its own.

use crate::build::{Joins, KEEPS};
use crate::callers::Table;
use crate::game::Game;
use crate::simp::Rules;
use crate::value::{At, Bin, Fun, Home, Obj, Op, Sig, Term, To, V, W, Why};
use std::collections::{BTreeMap, BTreeSet};

/// How many words above its entry sp a function reads.
pub fn incoming(f: &Fun) -> usize {
    let mut n = 0;
    for b in f.live_blocks() {
        for &e in &f.blocks[b].effs {
            if let Op::Load(_, a) = f.ops[e]
                && let Some(o) = sp_of(f, a, 0)
                && (0..64).contains(&o)
            {
                n = n.max(o as usize / 4 + 1);
            }
        }
    }
    n
}

/// How a function's code, before any rule, uses its stack.
#[derive(Clone, Debug, Default)]
pub struct Uses {
    /// How far the frame goes down.
    pub deep: u32,
    /// Offsets from the entry sp it loads itself (not for a call to take),
    /// and those it stores to.
    pub loads: BTreeSet<i32>,
    pub stores: BTreeSet<i32>,
    /// The instructions that do.
    pub at: BTreeSet<u32>,
}

/// Those of a call's arguments that its callee has on the stack.
fn on_stack<'a>(s: &'a Sig, args: &'a [V]) -> impl Iterator<Item = V> + 'a {
    let all = s.params.iter().zip(args);
    all.filter(|(p, _)| matches!(p.at, At::Stack(_)))
        .map(|x| *x.1)
}

pub fn uses(w: &Game, f: &Fun) -> Uses {
    let mut u = Uses::default();
    let offs = (0..f.ops.len()).filter_map(|v| sp_of(f, v, 0));
    u.deep = -offs.min().unwrap_or(0).min(0) as u32;
    let effs = || f.live_blocks().flat_map(|b| &f.blocks[b].effs);
    let args: BTreeSet<V> = effs()
        .filter_map(|&e| match &f.ops[e] {
            Op::Call(To::Fn(k), a) => w.sigs.get(k).map(|s| on_stack(s, a)),
            _ => None,
        })
        .flatten()
        .collect();
    for e in effs().filter(|e| !args.contains(e)) {
        let (to, a) = match f.ops[*e] {
            Op::Load(_, a) => (&mut u.loads, a),
            Op::Store(_, a, _) => (&mut u.stores, a),
            _ => continue,
        };
        if let Some(o) = sp_of(f, a, 0) {
            to.insert(o);
            u.at.extend(f.at.get(e));
        }
    }
    u
}

pub fn sp_of(f: &Fun, v: V, depth: usize) -> Option<i32> {
    match f.ops[f.now(v)] {
        Op::Sp(o) => Some(o),
        Op::Bin(crate::value::Bin::Add, a, b) if depth < 20 => {
            let (a, b) = if f.konst(a).is_some() { (b, a) } else { (a, b) };
            Some(sp_of(f, a, depth + 1)? + konst_deep(f, b)? as i32)
        }
        _ => None,
    }
}
fn konst_deep(f: &Fun, v: V) -> Option<u32> {
    match f.ops[v] {
        Op::Const(c) => Some(c),
        Op::Bin(o, a, b) => crate::simp::eval_bin(o, konst_deep(f, a)?, konst_deep(f, b)?),
        _ => None,
    }
}

/// Why a stack address is needed as an address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Escape {
    /// Passed to a call as argument `n`.
    Arg(To, usize),
    Stored,
    Computed,
}

/// Every stack address used other than to load or store there.
pub fn escapes(f: &Fun) -> BTreeMap<i32, Vec<Escape>> {
    let live = f.live();
    let mut out: BTreeMap<i32, Vec<Escape>> = BTreeMap::new();
    for v in (0..f.ops.len()).filter(|&v| live[v]) {
        let sp = |x: V| match f.ops[x] {
            Op::Sp(o) => Some(o),
            _ => None,
        };
        match &f.ops[v] {
            Op::Load(..) => {}
            Op::Store(_, a, x) => {
                // What the stack pointer was, put by as a register is.
                if let Some(o) = sp(*x).filter(|&o| o < 0 || sp(*a).is_none()) {
                    out.entry(o).or_default().push(Escape::Stored);
                }
            }
            Op::Call(to, args) => {
                for (i, a) in args.iter().enumerate() {
                    if let Some(o) = sp(*a) {
                        out.entry(o).or_default().push(Escape::Arg(to.clone(), i));
                    }
                }
            }
            op => {
                for u in op.uses() {
                    if let Some(o) = sp(u) {
                        out.entry(o).or_default().push(Escape::Computed);
                    }
                }
            }
        }
    }
    out
}

/// How far past each pointer it is given a function surely gets, where the
/// offsets are constants: a local whose address it takes is that long.
pub fn reach(w: &Game, f: &Fun) -> Vec<u32> {
    fn base(f: &Fun, v: V) -> Option<(usize, u32)> {
        match f.ops[v] {
            Op::Param(n) => Some((n, 0)),
            Op::Bin(Bin::Add, a, c) => {
                let (n, o) = base(f, a)?;
                let c = f.konst(c).filter(|c| *c < FAR)?;
                Some((n, o + c)).filter(|x| x.1 < FAR)
            }
            _ => None,
        }
    }
    let mut out = vec![0; f.sig.params.len()];
    let mut far = |v: V, size: u32| {
        if size > 0
            && let Some((n, o)) = base(f, v)
            && let Some(r) = out.get_mut(n)
        {
            *r = FAR.min(o + size).max(*r);
        }
    };
    for &e in f.live_blocks().flat_map(|b| &f.blocks[b].effs) {
        match &f.ops[e] {
            Op::Load(wd, a) | Op::Store(wd, a, _) => far(*a, wd.bytes()),
            Op::Call(to, args) => {
                for (i, &a) in args.iter().enumerate() {
                    far(a, through(w, f, to, args, i));
                }
            }
            _ => {}
        }
    }
    out
}

/// How far past its argument `n` function `k` can get at all: nowhere else
/// does the address go, as far as its values show. Nothing if it may.
pub fn within(w: &Game, k: u32, n: usize, depth: usize) -> Option<u32> {
    let f = w.values.get(&k)?.as_ref().ok()?;
    if depth == 0 {
        return None;
    }
    let live = f.live();
    let mut of: BTreeMap<V, u32> = (0..f.ops.len())
        .filter(|&v| live[v] && f.ops[v] == Op::Param(n))
        .map(|v| (v, 0))
        .collect();
    let mut work: Vec<V> = of.keys().copied().collect();
    let mut far = 0;
    while let Some(v) = work.pop() {
        let at = of[&v];
        if f.live_blocks()
            .any(|b| f.blocks[b].term.uses().contains(&v))
        {
            return None;
        }
        for u in (0..f.ops.len()).filter(|&u| live[u] && f.ops[u].uses().contains(&v)) {
            match &f.ops[u] {
                Op::Load(wd, _) => far = far.max(at + wd.bytes()),
                Op::Store(wd, _, x) if *x != v => far = far.max(at + wd.bytes()),
                Op::Bin(Bin::Add, _, c) => {
                    let c = f.konst(*c).filter(|c| *c < FAR && at < FAR)?;
                    of.insert(u, at + c);
                    work.push(u);
                }
                Op::Call(To::Fn(k), args) => {
                    for i in (0..args.len()).filter(|&i| args[i] == v) {
                        far = far.max(at + within(w, *k, i, depth - 1)?);
                    }
                }
                _ => return None,
            }
        }
    }
    Some(far)
}

/// The stretches of its frame that what a function calls can get at, where
/// they are all known.
pub fn lent(w: &Game, f: &Fun) -> Option<Vec<std::ops::Range<i32>>> {
    let mut out = vec![];
    for (o, e) in escapes(f) {
        for e in e {
            let Escape::Arg(To::Fn(k), n) = e else {
                return None;
            };
            out.push(o..o + within(w, k, n, DEEP)? as i32);
        }
    }
    Some(out)
}

/// How many calls deep [`within`] goes.
const DEEP: usize = 8;

/// No reach is followed further.
const FAR: u32 = 0x4000;

/// How far past argument `i` a call gets, as far as it is known.
fn through(w: &Game, f: &Fun, to: &To, args: &[V], i: usize) -> u32 {
    let size = || args.get(2).and_then(|&n| f.konst(n));
    // The BIOS copies, and the functions that only call them.
    let copy = |fast: bool| {
        let c = size().unwrap_or(0);
        let n = (c & 0x1f_ffff).next_multiple_of(if fast { 8 } else { 1 });
        let unit = if fast || c >> 26 & 1 != 0 { 4 } else { 2 };
        match i {
            0 if c >> 24 & 1 != 0 => unit,
            0 | 1 => n * unit,
            _ => 0,
        }
    };
    let n = match to {
        To::Swi(0xb) => copy(false),
        To::Swi(0xc) => copy(true),
        To::Fn(k) => match w.name(*k).as_deref() {
            Some("CpuSet") => copy(false),
            Some("CpuFastSet") => copy(true),
            Some("memcpy" | "memmove") if i < 2 => size().unwrap_or(0),
            Some("memset") if i == 0 => size().unwrap_or(0),
            _ => (w.reach.get(k)).map_or(0, |r| r.get(i).copied().unwrap_or(0)),
        },
        _ => 0,
    };
    n.min(FAR)
}

/// What every index added to a stack address is a multiple of, whether to add
/// one is all it is used for, and whether all else is to step on from it.
struct Steps {
    by: u32,
    only: bool,
    walks: bool,
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// What `v` is a multiple of, a stack address in it left out. `over`: the
/// loop variables it is in the middle of.
fn multiple(f: &Fun, v: V, over: &mut Vec<V>) -> u32 {
    match &f.ops[v] {
        Op::Sp(_) => 0,
        Op::Const(c) => (*c as i32).unsigned_abs(),
        _ if over.contains(&v) => 0,
        _ if over.len() > 8 => 1,
        Op::Bin(o, a, b) => {
            over.push(v);
            let m = multiple(f, *a, over);
            let m = match (o, f.konst(*b)) {
                (Bin::Shl, Some(c @ 0..16)) => m.saturating_mul(1 << c),
                (Bin::Mul, Some(c @ 1..0x1_0000)) => m.saturating_mul(c),
                (Bin::Add | Bin::Sub, _) => gcd(m, multiple(f, *b, over)),
                _ => 1,
            };
            over.pop();
            m
        }
        Op::Phi(a) => {
            over.push(v);
            let m = a.iter().fold(0, |m, x| gcd(m, multiple(f, x.1, over)));
            over.pop();
            m
        }
        _ => 1,
    }
}

fn steps(f: &Fun) -> BTreeMap<i32, Steps> {
    fn base(f: &Fun, v: V, depth: usize) -> Option<i32> {
        match f.ops[v] {
            Op::Sp(o) => Some(o),
            Op::Bin(Bin::Add, a, b) if depth > 0 => {
                base(f, a, depth - 1).or_else(|| base(f, b, depth - 1))
            }
            _ => None,
        }
    }
    let live = f.live();
    let mut out: BTreeMap<i32, Steps> = BTreeMap::new();
    let none = || Steps {
        by: 0,
        only: true,
        walks: true,
    };
    for v in (0..f.ops.len()).filter(|&v| live[v]) {
        let uses = match &f.ops[v] {
            Op::Load(..) => continue,
            Op::Store(_, _, x) => vec![*x],
            Op::Bin(Bin::Add, ..) => {
                if let Some(o) = base(f, v, 4) {
                    let s = out.entry(o).or_insert_with(none);
                    s.by = gcd(s.by, multiple(f, v, &mut vec![]));
                }
                continue;
            }
            op => op.uses().to_vec(),
        };
        for o in uses.iter().filter_map(|&x| match f.ops[x] {
            Op::Sp(o) => Some(o),
            _ => None,
        }) {
            let s = out.entry(o).or_insert_with(none);
            s.only = false;
            if matches!(f.ops[v], Op::Phi(_)) {
                s.by = gcd(s.by, multiple(f, v, &mut vec![]));
            } else {
                s.walks = false;
            }
        }
    }
    out.retain(|_, s| s.by > 0);
    out
}

/// How many rounds at most a loop is looked at.
const ROUNDS: i64 = 0x1000;

/// Of what each loop that counts to a number steps through, the value in its
/// last round, or the first if that is more.
fn lasts(f: &Fun) -> BTreeMap<V, Most> {
    let mut out = BTreeMap::new();
    for t in f.live_blocks() {
        let Term::Br(c, a, b) = f.blocks[t].term else {
            continue;
        };
        for (h, on) in [(a, true), (b, false)] {
            // What each of the loop's variables starts at and is changed by.
            let step = |&p: &V| {
                let Op::Phi(all) = &f.ops[p] else { return None };
                let back = f.now(all.iter().find(|x| x.0 == t)?.1);
                let by = match f.ops[back] {
                    Op::Bin(Bin::Add, x, n) if f.now(x) == p => f.konst(f.now(n))? as i32,
                    _ => return None,
                };
                let mut from = all.iter().filter(|x| x.0 != t).map(|x| last(f, x.1, &out));
                let first = from.next()??;
                from.all(|x| x == Some(first))
                    .then_some((p, back, first, by as i64))
            };
            let all: Vec<_> = f.blocks[h].phis.iter().filter_map(step).collect();
            let rounds = all.iter().find_map(|&(p, back, (sp, first), by)| {
                let of = |v: V, x: i64| match f.now(v) {
                    v if v == p => Some(x as u32),
                    v if v == back => Some((x + by) as u32),
                    v => f.konst(v),
                };
                let goes = |x: i64| match f.ops[f.now(c)] {
                    Op::Rel(r, a, b) => Some(crate::word::eval_rel(r, of(a, x)?, of(b, x)?) == on),
                    _ => None,
                };
                let mut n = 0;
                while sp.is_none() && n < ROUNDS {
                    if !goes(first + n * by)? {
                        return Some(n);
                    }
                    n += 1;
                }
                None
            });
            if let Some(n) = rounds {
                let at = |(p, _, (sp, x), by): (V, V, Most, i64)| (p, (sp, x.max(x + n * by)));
                out.extend(all.into_iter().map(at));
            }
        }
    }
    out
}

/// A number, or so far from a stack address.
type Most = (Option<i32>, i64);

/// What `v` is at most, as far as loops that count say.
fn last(f: &Fun, v: V, lasts: &BTreeMap<V, Most>) -> Option<Most> {
    let v = f.now(v);
    match f.ops[v] {
        Op::Sp(o) => Some((Some(o), 0)),
        Op::Const(c) => Some((None, c as i32 as i64)),
        Op::Phi(_) => lasts.get(&v).copied(),
        Op::Bin(o, a, b) => {
            let ((sp, x), (tp, y)) = (last(f, a, lasts)?, last(f, b, lasts)?);
            match (o, sp, tp) {
                (Bin::Add, _, None) | (Bin::Add, None, _) => Some((sp.or(tp), x + y)),
                (Bin::Mul, None, None) if x >= 0 && y >= 0 => Some((None, x.checked_mul(y)?)),
                (Bin::Shl, None, None) if x >= 0 && (0..16).contains(&y) => {
                    Some((None, x.checked_mul(1 << y)?))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// What `v` is where each variable in it is the least number it is ever set to
/// outright: a loop's, in its first round. `over`: the variables it is in the
/// middle of.
fn first(f: &Fun, v: V, over: &mut Vec<V>) -> Option<Most> {
    let v = f.now(v);
    match &f.ops[v] {
        Op::Sp(o) => Some((Some(*o), 0)),
        Op::Const(c) => Some((None, *c as i32 as i64)),
        Op::Phi(_) if over.contains(&v) || over.len() > 4 => None,
        Op::Phi(a) => {
            over.push(v);
            let all = a.iter().filter_map(|x| first(f, x.1, over));
            let least = all.filter(|x| x.0.is_none()).min();
            over.pop();
            least
        }
        Op::Bits { v, lo: 0, n, .. } => {
            first(f, *v, over).filter(|x| x.0.is_none() && (0..1 << (n - 1)).contains(&x.1))
        }
        Op::Bin(o, a, b) => {
            let ((sp, x), (tp, y)) = (first(f, *a, over)?, first(f, *b, over)?);
            match (o, sp, tp) {
                (Bin::Add, _, None) | (Bin::Add, None, _) => Some((sp.or(tp), x + y)),
                (Bin::Mul, None, None) => Some((None, x.checked_mul(y)?)),
                (Bin::Shl, None, None) if (0..16).contains(&y) => {
                    Some((None, x.checked_mul(1 << y)?))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// The variables that `v` is worked out from, not what those are set to.
fn of_variables(f: &Fun, v: V, out: &mut BTreeSet<V>) {
    let v = f.now(v);
    match &f.ops[v] {
        Op::Phi(_) => _ = out.insert(v),
        o if o.is_effect() => {}
        o => o.uses().iter().for_each(|&x| of_variables(f, x, out)),
    }
}

/// The stack addresses an index is added to that is 0 for some load or store:
/// there is an element there. Not where a test of its variable keeps it from
/// that, as in `if (i > 0) a[i - 1]`. That says nothing where it is of two that
/// change, nor of one that only changes after it.
fn entered(f: &Fun) -> BTreeSet<i32> {
    let (up, _) = crate::tree::dominators(f.blocks.len(), &|b| f.blocks[b].term.succs());
    let preds = f.preds();
    // Whether the way from `d` to what it has to go through to get to `b`
    // isn't taken with the first values.
    let mut set = BTreeMap::new();
    for b in f.live_blocks() {
        set.extend(f.blocks[b].phis.iter().map(|&p| (p, b)));
    }
    // Whether `p` is set before the end of `d`, by every way there.
    let before = |p: V, d: usize| {
        let over = |&at: &usize| Some(up[at]).filter(|&d| d != at);
        set.get(&p)
            .is_some_and(|&b| std::iter::successors(Some(d), over).any(|at| at == b))
    };
    let kept = |d: usize, b: usize, of: &BTreeSet<V>| {
        let Term::Br(c, yes, no) = f.blocks[d].term else {
            return false;
        };
        let way = match (b == yes, b == no) {
            (true, false) if preds[b].len() == 1 => true,
            (false, true) if preds[b].len() == 1 => false,
            _ => return false,
        };
        let Op::Rel(r, x, y) = f.ops[f.now(c)] else {
            return false;
        };
        let mut all = BTreeSet::new();
        of_variables(f, x, &mut all);
        of_variables(f, y, &mut all);
        if all.len() != 1 || !all.is_subset(of) || !of.iter().all(|&p| before(p, d)) {
            return false;
        }
        let is = |v| match first(f, v, &mut vec![]) {
            Some((None, n)) => Some(n as u32),
            _ => None,
        };
        let (Some(x), Some(y)) = (is(x), is(y)) else {
            return false;
        };
        crate::word::eval_rel(r, x, y) != way
    };
    let mut out = BTreeSet::new();
    for b in f.live_blocks() {
        for &e in &f.blocks[b].effs {
            if let Op::Load(_, a) | Op::Store(_, a, _) = f.ops[e]
                && let Some((Some(o), 0)) = first(f, a, &mut vec![])
            {
                let mut of = BTreeSet::new();
                of_variables(f, a, &mut of);
                let over = |&at: &usize| Some(up[at]).filter(|&d| d != at);
                let mut ways = std::iter::successors(Some(b), over);
                if ways.all(|at| up[at] == at || !kept(up[at], at, &of)) {
                    out.insert(o);
                }
            }
        }
    }
    out
}

/// How far loops that count load and store from each stack address: where the
/// last of it ends.
fn walked(f: &Fun) -> BTreeMap<i32, i32> {
    let lasts = lasts(f);
    let mut out = BTreeMap::new();
    for &e in f.live_blocks().flat_map(|b| &f.blocks[b].effs) {
        if let Op::Load(w, a) | Op::Store(w, a, _) = f.ops[e]
            && let Some((Some(o), n)) = last(f, a, &lasts)
            && (1..FAR as i64).contains(&n)
        {
            let end = out.entry(o).or_insert(o);
            *end = (*end).max(o + n as i32 + w.bytes() as i32);
        }
    }
    out
}

/// The stack addresses that are no local's start, but inside one or just
/// before it. What a compiler adds an index to has the index's constant part
/// in it: `a[i - 1]` starts an element before `a`, `a[i + 1]` and
/// `a[i].second` inside it. Gives the start each is inside of, which is below
/// it, or an element before.
fn astray(
    f: &Fun,
    starts: &[i32],
    used: &dyn Fn(i32, i32, W) -> bool,
    given: &dyn Fn(i32) -> bool,
) -> BTreeMap<i32, i32> {
    let (steps, entered) = (steps(f), entered(f));
    let of = |o: i32| steps.get(&o).filter(|_| !given(o));
    let mut out: BTreeMap<i32, i32> = BTreeMap::new();
    // Parts of a row.
    let mut row: Option<(i32, u32)> = None;
    for &o in starts {
        let s = of(o);
        match (s, row) {
            (Some(s), Some((r, by))) if ((o - r) as u32) < s.by && (o % 4 != 0 || by == s.by) => {
                out.insert(o, r);
            }
            _ => row = s.map(|s| (o, s.by)),
        }
    }
    // One before the first, and the second.
    for &o in starts {
        // One that a loop steps through from there has an element there.
        let Some(s) = of(o).filter(|s| s.walks) else {
            continue;
        };
        if let Some(r) = out.get(&o) {
            // A row goes as its start does.
            if out.get(r).is_none_or(|n| n < r) {
                continue;
            }
            out.remove(&o);
        }
        let Some(&n) = starts.iter().find(|n| **n - o == s.by as i32) else {
            continue;
        };
        if !s.only || entered.contains(&o) || used(o, o + s.by.min(4) as i32, W::B) {
            if of(n).is_some_and(|t| t.by == s.by && t.only) {
                out.insert(n, o);
            }
        } else if out.get(&n).map_or(n % 4 == 0, |r| *r != o) {
            // An array starts at a word.
            out.insert(o, n);
        }
    }
    // What starts elsewhere is further on in the one below, with no variable
    // (a word) between them.
    let mut below: Option<i32> = None;
    for &o in starts {
        if out.contains_key(&o) {
            continue;
        }
        match below {
            Some(p) if o % 4 != 0 && of(o).is_some_and(|s| s.only) && !used(p + 1, o, W::W) => {
                out.insert(o, p);
            }
            _ => below = of(o).map(|_| o),
        }
    }
    out
}

/// The function's frame as values, objects and results. `sizes`: of the
/// objects someone gave a type. One that leaves out a word the code sets
/// for whoever has the object's address isn't used ([`Fun::small`]).
pub fn resolve(
    w: &Game,
    f: &mut Fun,
    rules: &Rules,
    sizes: &BTreeMap<i32, u32>,
) -> Result<(), String> {
    objects(w, f, rules, sizes, &BTreeSet::new())
}

/// `walls`: words of the frame that are no object's, though nothing uses
/// them any more.
fn objects(
    w: &Game,
    f: &mut Fun,
    rules: &Rules,
    sizes: &BTreeMap<i32, u32>,
    walls: &BTreeSet<i32>,
) -> Result<(), String> {
    rules.run(f);
    let esc = escapes(f);
    if esc.keys().any(|&o| o >= 0) && !f.sig.params.iter().any(|p| matches!(p.at, At::Stack(_))) {
        // An address at or above the entry sp only as the restored sp.
        if esc.iter().any(|(&o, e)| o > 0 || o == 0 && !e.is_empty()) {
            return Err("takes an address in its caller's frame".into());
        }
    }
    // The direct accesses: offset -> (width, is a store, of an entry value).
    let mut acc: Vec<(i32, W, bool, bool)> = Vec::new();
    let mut saves = BTreeSet::new();
    for b in f.live_blocks() {
        for &e in &f.blocks[b].effs {
            match f.ops[e] {
                Op::Load(wd, a) => {
                    if let Op::Sp(o) = f.ops[a] {
                        acc.push((o, wd, false, false));
                    }
                }
                Op::Store(wd, a, x) => {
                    if let Op::Sp(o) = f.ops[a] {
                        let by = match f.ops[x] {
                            Op::Entry(r) => Some(At::Reg(r)),
                            _ => None,
                        };
                        saves.extend(by);
                        // Also where it was given something there.
                        if let Op::Param(n) = f.ops[x]
                            && let at @ At::Reg(4..=11) = f.sig.params[n].at
                        {
                            saves.insert(at);
                        }
                        acc.push((o, wd, true, by.is_some()));
                    }
                }
                _ => {}
            }
        }
    }
    f.saves.extend(saves);
    let saved = acc
        .iter()
        .filter(|a| a.3 && a.0 < 0)
        .map(|a| a.0)
        .min()
        .unwrap_or(0);
    let mut far: BTreeMap<i32, u32> = BTreeMap::new();
    for &e in f.live_blocks().flat_map(|b| &f.blocks[b].effs) {
        if let Op::Call(to, args) = &f.ops[e] {
            for (i, &a) in args.iter().enumerate() {
                if let Op::Sp(o) = f.ops[a] {
                    let n = far.entry(o).or_default();
                    *n = through(w, f, to, args, i).max(*n);
                }
            }
        }
    }
    // Each escaping address starts an object.
    let mut objs: Vec<Obj> = Vec::new();
    let mut starts: Vec<i32> = esc.keys().copied().filter(|&o| o < 0).collect();
    let used = |o: i32, end: i32, w: W| acc.iter().any(|a| (o..end).contains(&a.0) && a.1 >= w);
    let inside = astray(f, &starts, &used, &|o| sizes.contains_key(&o));
    // What a loop goes through is one thing, be it that the code goes on from
    // one array into the next: there it finds what that one has.
    let walked = walked(f);
    let (mut ends, mut before) = (None::<(i32, i32)>, i32::MIN);
    starts.retain(|o| {
        let end = walked.get(o).copied().unwrap_or(*o);
        match (inside.get(o), &mut ends) {
            (Some(n), _) if n > o => {
                before = before.max(end);
                return false;
            }
            (Some(_), Some(e)) => e.1 = e.1.max(end),
            (None, Some(e)) if *o < e.1 && ![o, &e.0].iter().any(|o| sizes.contains_key(o)) => {
                e.1 = e.1.max(end);
            }
            (None, _) => {
                ends = Some((*o, end.max(std::mem::replace(&mut before, i32::MIN))));
            }
            (Some(_), None) => {}
        }
        let (s, e) = ends.unwrap_or((*o, *o));
        let n = far.entry(s).or_default();
        *n = (*n).max((e - s) as u32);
        s == *o && !inside.contains_key(o)
    });
    // What it saves is nobody's to have the address of: that is past the end
    // of what lies below, where a copy ends, or an index goes back from.
    let below = starts.iter().any(|&o| o < saved);
    starts.retain(|o| !below || *o < saved || sizes.contains_key(o));
    for (i, &o) in starts.iter().enumerate() {
        if objs.last().is_some_and(|p: &Obj| o < p.off + p.size as i32) {
            continue;
        }
        let top = walls.range(o + 1..).next().map_or(saved, |&w| w.min(saved));
        let mut end = starts
            .get(i + 1)
            .copied()
            .unwrap_or(top)
            .min(top)
            .max(o + 1);
        let mut elem = 0;
        let mut known = sizes.get(&o).copied();
        for e in &esc[&o] {
            if let Escape::Arg(To::Fn(k), n) = e
                && let Some(t) = w.param(*k, *n).and_then(|t| t.to())
            {
                let s = w.size(t);
                if matches!(t, codegen::types::Ty::Named(_)) {
                    known = known.or(Some(s));
                } else {
                    elem = s;
                }
            }
        }
        // Something that takes any memory (memcpy) may take it all.
        let whole = esc[&o].iter().any(|e| match e {
            Escape::Arg(To::Fn(k), n) => w.param(*k, *n).is_none_or(|t| t.to().is_none()),
            Escape::Arg(..) => true,
            // An array the code indexes.
            Escape::Computed => true,
            Escape::Stored => false,
        }) && !sizes.contains_key(&o);
        let guess = !sizes.contains_key(&o) && end - o > known.unwrap_or(elem) as i32;
        if let Some(&s) = sizes.get(&o) {
            end = o + s as i32;
        } else if !whole {
            // Up to the next word the code uses as a variable of its own: one
            // it only reads was set by who has this address.
            let least = o + known.unwrap_or(1) as i32;
            let set = |o: i32| acc.iter().any(|a| a.2 && a.0 & !3 == o & !3);
            for a in acc.iter().filter(|a| a.0 >= least && a.0 > o && set(a.0)) {
                let part = if known.is_some() || elem == 0 {
                    a.1 != W::W
                } else {
                    a.1.bytes() == elem && elem < 4
                };
                if !part {
                    end = end.min(a.0);
                }
            }
        }
        if !sizes.contains_key(&o) {
            end = end.max((o + far.get(&o).map_or(0, |n| *n as i32)).min(top));
        }
        objs.push(Obj {
            off: o,
            size: (end - o) as u32,
            guess,
        });
    }
    if let Some(o) = too_small(&acc, &objs, sizes, saved) {
        let mut rest = sizes.clone();
        let given = rest.remove(&o).unwrap();
        objects(w, f, rules, &rest, walls)?;
        if let Some(b) = f.objs.iter().find(|b| b.off == o) {
            f.small.push((o, given, b.size));
        }
        return Ok(());
    }
    let in_obj = |o: i32| {
        objs.iter()
            .any(|b| (b.off..b.off + b.size as i32).contains(&o))
    };
    // A word that only ever keeps one local's address is that address: who
    // gets it says how long the local is.
    let kept = |o: i32| {
        let mut of = BTreeSet::new();
        for &e in f.live_blocks().flat_map(|b| &f.blocks[b].effs) {
            if let Op::Store(_, a, x) = f.ops[e]
                && f.ops[a] == Op::Sp(o)
            {
                let Op::Sp(x) = f.ops[x] else { return None };
                of.insert(x);
            }
        }
        of.first().copied().filter(|_| of.len() == 1)
    };
    let whole = |o: i32| {
        acc.iter()
            .all(|a| (a.0 - o).abs() >= 4 || a.0 == o && a.1 == W::W)
    };
    let loads = acc.iter().filter(|a| !a.2 && a.0 < 0 && !in_obj(a.0));
    let loads: BTreeSet<i32> = loads.map(|a| a.0).collect();
    let of: BTreeMap<i32, i32> = (loads.into_iter().filter(|o| whole(*o)))
        .filter_map(|o| Some((o, kept(o)?)))
        .collect();
    if !of.is_empty() {
        let sp: Vec<Option<i32>> = (f.ops.iter())
            .map(|o| match o {
                Op::Sp(o) => Some(*o),
                _ => None,
            })
            .collect();
        for op in &mut f.ops {
            if let Op::Load(_, a) = *op
                && let Some(x) = sp[a].and_then(|o| of.get(&o))
            {
                *op = Op::Sp(*x);
            }
        }
        for b in &mut f.blocks {
            b.effs.retain(|e| match f.ops[*e] {
                Op::Store(_, a, _) => sp[a].is_none_or(|o| !of.contains_key(&o)),
                Op::Sp(_) => false,
                _ => true,
            });
        }
        let walls = walls.iter().chain(of.keys()).copied().collect();
        return objects(w, f, rules, sizes, &walls);
    }
    // Overlapping accesses that aren't one variable stay memory too.
    let mut slot: BTreeMap<i32, W> = BTreeMap::new();
    let mut mixed: BTreeSet<i32> = BTreeSet::new();
    for a in &acc {
        if in_obj(a.0) {
            continue;
        }
        let e = slot.entry(a.0).or_insert(a.1);
        if a.2 && *e != a.1 {
            let stores: BTreeSet<W> = acc
                .iter()
                .filter(|x| x.0 == a.0 && x.2)
                .map(|x| x.1)
                .collect();
            if stores.len() > 1 {
                mixed.insert(a.0);
            }
        }
        *e = (*e).max(a.1);
    }
    let mut last: Option<(i32, i32)> = None;
    for (&o, wd) in &slot {
        if let Some((p, end)) = last
            && o < end
        {
            mixed.insert(p);
            mixed.insert(o);
        }
        last = Some((o, o + wd.bytes() as i32));
    }
    if !mixed.is_empty() {
        let (lo, hi) = (
            *mixed.first().unwrap() & !3,
            (*mixed.last().unwrap() | 3) + 1,
        );
        if lo >= 0 {
            return Err("mixed-width accesses to its stack arguments".into());
        }
        // One object for each word they touch.
        let mut words: BTreeSet<i32> = mixed.iter().map(|o| o & !3).collect();
        words.retain(|o| !in_obj(*o));
        let _ = hi;
        for o in words {
            objs.push(Obj {
                off: o,
                size: 4,
                guess: false,
            });
        }
        objs.sort_by_key(|o| o.off);
    }
    let in_obj = |o: i32| {
        objs.iter()
            .any(|b| (b.off..b.off + b.size as i32).contains(&o))
    };

    // Where calls find what they take on the stack: the frame's lowest
    // words, written and never read back but by a call. A call to a function
    // reads its own (`build::call`); through a pointer, nothing says how
    // many, so it takes the words written for it.
    let mut read: BTreeMap<i32, (bool, bool)> = BTreeMap::new();
    let taken: BTreeSet<V> = f
        .live_blocks()
        .flat_map(|b| &f.blocks[b].effs)
        .filter_map(|&e| match &f.ops[e] {
            Op::Call(To::Fn(k), a) => w.sigs.get(k).map(|s| on_stack(s, a)),
            _ => None,
        })
        .flatten()
        .collect();
    let mut by_ptr = false;
    for b in f.live_blocks() {
        for &e in &f.blocks[b].effs {
            match f.ops[e] {
                Op::Call(To::Ptr(_), _) => by_ptr = true,
                Op::Load(_, a) if let Op::Sp(o) = f.ops[a] => {
                    if !taken.contains(&e) && only_merged(f, e, o) {
                        continue;
                    }
                    let r = read.entry(o).or_default();
                    if taken.contains(&e) {
                        r.0 = true;
                    } else {
                        r.1 = true;
                    }
                }
                _ => {}
            }
        }
    }
    // Put by only to make room, by a `push` of registers it has to give back:
    // what nothing had set. Stored there on its own, it is for somebody.
    let keeps: BTreeSet<u32> = (f.live_blocks().flat_map(|b| &f.blocks[b].effs))
        .filter(|&&e| match f.ops[e] {
            Op::Store(_, a, x) if matches!(f.ops[a], Op::Sp(_)) => match f.ops[x] {
                Op::Entry(_) => true,
                Op::Param(n) => matches!(f.sig.params[n].at, At::Reg(4..=14)),
                _ => false,
            },
            _ => false,
        })
        .filter_map(|e| f.at.get(e).copied())
        .collect();
    let room = |o: i32| {
        let mut effs = f.live_blocks().flat_map(|b| &f.blocks[b].effs);
        effs.all(|&e| match f.ops[e] {
            Op::Store(_, a, x) if matches!(f.ops[a], Op::Sp(p) if p == o) => {
                matches!(f.ops[x], Op::Undef(_))
                    && f.at.get(&e).is_some_and(|at| keeps.contains(at))
            }
            _ => true,
        })
    };
    let mut passed: Vec<i32> = vec![];
    // Whether there is such a word where the next argument would be.
    let mut made = false;
    if by_ptr && let Some(low) = acc.iter().map(|a| a.0).min() {
        let mut o = low;
        while o < saved
            && !in_obj(o)
            && acc.iter().any(|a| a.0 == o && a.2)
            && !room(o)
            && !read.get(&o).is_some_and(|r| r.1)
        {
            passed.push(o);
            o += 4;
        }
        made = acc.iter().any(|a| a.0 == o && a.2) && o < saved && !in_obj(o) && room(o);
    }
    // A word written that nothing here reads: part of the object below it,
    // which whoever has that one's address reads (`frame.size = n`, where
    // only `&frame` goes anywhere).
    let unread: BTreeSet<(i32, W)> = acc
        .iter()
        .filter(|a| a.2 && !a.3 && a.0 < 0 && !in_obj(a.0) && !passed.contains(&a.0))
        .filter(|a| !read.contains_key(&a.0))
        .map(|a| (a.0, a.1))
        .collect();
    for (o, wd) in unread {
        let Some(i) = objs.iter().rposition(|b| b.off < o) else {
            continue;
        };
        let end = objs[i].off + objs[i].size as i32;
        let other = acc
            .iter()
            .any(|a| (end..o).contains(&a.0) && read.contains_key(&a.0));
        if !other && !sizes.contains_key(&objs[i].off) && o >= end {
            objs[i].size = (o + wd.bytes() as i32 - objs[i].off) as u32;
            objs[i].guess = true;
        }
    }
    let in_obj = |o: i32| {
        objs.iter()
            .any(|b| (b.off..b.off + b.size as i32).contains(&o))
    };
    // Those of them written right before some call. One that isn't may be for
    // any call after it, and if there is none it is for nobody.
    let mut near: BTreeSet<i32> = BTreeSet::new();
    for b in f.live_blocks() {
        let mut fresh = BTreeSet::new();
        for &e in &f.blocks[b].effs {
            match &f.ops[e] {
                Op::Store(_, a, _) if let Op::Sp(o) = f.ops[*a] => _ = fresh.insert(o),
                Op::Call(to, _) => {
                    if matches!(to, To::Ptr(_)) {
                        near.extend(passed.iter().take_while(|o| fresh.contains(o)));
                    }
                    fresh.clear();
                }
                _ => {}
            }
        }
    }

    let mut j = Joins::new(f.blocks.len());
    for b in f.live_blocks().collect::<Vec<_>>() {
        let mut fresh: BTreeMap<i32, V> = BTreeMap::new();
        for e in std::mem::take(&mut f.blocks[b].effs) {
            if let Op::Store(_, a, x) = f.ops[e]
                && let Op::Sp(o) = f.ops[a]
            {
                fresh.insert(o, x);
            }
            if let Op::Call(to, _) = &f.ops[e] {
                if matches!(to, To::Ptr(_)) {
                    for o in &passed {
                        let x = match fresh.get(o) {
                            Some(&x) => x,
                            None if near.contains(o) => break,
                            None => j.read(f, b, *o),
                        };
                        let Op::Call(_, args) = &mut f.ops[e] else {
                            unreachable!()
                        };
                        args.push(x);
                    }
                }
                fresh.clear();
            }
            match f.ops[e] {
                Op::Load(wd, a) if matches!(f.ops[a], Op::Sp(o) if !in_obj(o)) => {
                    let Op::Sp(o) = f.ops[a] else { unreachable!() };
                    let v = j.read(f, b, o);
                    f.ops[e] = if wd == W::W {
                        Op::Copy(v)
                    } else {
                        Op::Bits {
                            v,
                            lo: 0,
                            n: 8 * wd.bytes() as u8,
                            signed: false,
                        }
                    };
                }
                Op::Store(_, a, x) if matches!(f.ops[a], Op::Sp(o) if !in_obj(o)) => {
                    let Op::Sp(o) = f.ops[a] else { unreachable!() };
                    j.write(b, o, x);
                }
                _ => f.blocks[b].effs.push(e),
            }
        }
    }
    let sig = f.sig.clone();
    let home = |o: i32| u32::try_from(-o).ok().map(Home::Stack);
    j.finish(f, &home, &|o| {
        if o < 0 {
            return Op::Undef(Why::Said("a stack word nothing set"));
        }
        let at = At::Stack(o as u32 / 4);
        sig.takes(at).map_or(Op::Undef(Why::Came(at)), Op::Param)
    });
    f.objs = objs;
    for (o, n) in inside {
        if n > o {
            indexed(f, o, n);
        }
    }
    trailing(w, f, made);
    rules.run(f);
    // Leaving: to the caller, with its registers as they came.
    let mut off = None;
    for b in f.live_blocks().collect::<Vec<_>>() {
        let Term::Leave(to, regs, at) = f.blocks[b].term.clone() else {
            continue;
        };
        if f.ops[to] != Op::Entry(14) {
            if let Some(t) = f.table_of(to) {
                return Err(format!(
                    "jumps by the table at {t:#010x}, and its index is seen to have no limit: \
                     what was checked may be another load of it"
                ));
            }
            f.seen.tails.insert(at);
            off = Some(format!(
                "leaves by a jump that isn't a return ({:?})",
                f.ops[to]
            ));
            continue;
        }
        let (gives, keeps) = regs.split_at(f.sig.gives.len());
        for (&v, r) in keeps.iter().zip(KEEPS) {
            let at = At::Reg(r as u8);
            let same = match f.ops[v] {
                Op::Entry(x) => x as i32 == r,
                Op::Param(n) => f.sig.params[n].at == at,
                Op::Sp(0) => r == 13,
                _ => false,
            };
            if r == 13 && !same {
                return Err("doesn't give sp back".into());
            }
            if !same && !f.sig.gives.contains(&at) {
                f.spoils.insert(at);
            }
        }
        f.blocks[b].term = Term::Ret(gives.to_vec());
    }
    if let Some(why) = off {
        return Err(why);
    }
    nobodys(w, f);
    rules.run(f);
    Ok(())
}

/// What a variable has that not every way sets: in the code, what its caller
/// had in the register.
pub const NOT_SET: &str = "a variable not set on some way";

/// Has those of r4-r11 and r14 that it puts by on the stack be nothing where
/// it reads them as they came: they are its own from there on, and what it
/// reads is a variable that not every way sets. What it doesn't put by it was
/// given, and so was the rest of a function that is given any of r4-r12: it
/// was written by hand, and goes by no rule of C. So was one that uses such a
/// register without any way setting it, if all who call it can be asked to
/// pass it: it may be an argument, unless it turns out that none of them has
/// anything to pass ([`crate::odd::unpassed`]).
fn nobodys(w: &Game, f: &mut Fun) {
    for v in 0..f.ops.len() {
        if let Op::Entry(r) = f.ops[v]
            && w.nobodys.contains(&(f.key, At::Reg(r)))
        {
            f.ops[v] = Op::Undef(Why::Said(NOT_SET));
        }
    }
    if (f.sig.params.iter()).any(|p| matches!(p.at, At::Reg(4..=12))) {
        return;
    }
    let named = w.called.contains(&f.key) && !w.held.contains(&f.key);
    // Whether anything but a join uses `v`.
    let live = f.live();
    let direct = |f: &Fun, v: V| {
        let other = |o: &Op| !matches!(o, Op::Phi(_)) && o.any_use(|x| x == v);
        (0..f.ops.len()).any(|u| live[u] && other(&f.ops[u]))
            || (f.live_blocks()).any(|b| f.blocks[b].term.uses().contains(&v))
    };
    for v in 0..f.ops.len() {
        if let Op::Entry(r @ (4..=11 | 14)) = f.ops[v]
            && f.saves.contains(&At::Reg(r))
            && !(r != 14 && named && direct(f, v))
        {
            f.ops[v] = Op::Undef(Why::Said(NOT_SET));
        }
    }
}

/// Has what adds an index to stack address `o` add it to local `n`, above it.
fn indexed(f: &mut Fun, o: i32, n: i32) {
    for v in 0..f.ops.len() {
        let Op::Bin(Bin::Add, a, b) = f.ops[v] else {
            continue;
        };
        let x = match (&f.ops[a], &f.ops[b]) {
            (Op::Sp(p), _) if *p == o => b,
            (_, Op::Sp(p)) if *p == o => a,
            _ => continue,
        };
        let s = f.add(Op::Sp(n));
        let s = f.add(Op::Bin(Bin::Add, s, x));
        let c = f.add(Op::Const((o - n) as u32));
        f.ops[v] = Op::Bin(Bin::Add, s, c);
    }
}

/// An object whose given size can't be: it goes over what the function saves
/// or was given, or the code goes over its end, or sets
/// a word after it that nothing here reads, or reads one that nothing here
/// sets, so it is somebody's who has the object's address.
fn too_small(
    acc: &[(i32, W, bool, bool)],
    objs: &[Obj],
    sizes: &BTreeMap<i32, u32>,
    saved: i32,
) -> Option<i32> {
    let end = |b: &Obj| b.off + b.size as i32;
    // Into what the function saves for its callers.
    let far = |b: &&Obj| sizes.contains_key(&b.off) && end(b) > saved;
    if let Some(b) = objs.iter().find(far) {
        return Some(b.off);
    }
    let mut mine = acc.iter().filter(|a| a.0 < saved && !a.3);
    let bad = |a: &&(i32, W, bool, bool)| {
        let b = objs.iter().rev().find(|b| b.off <= a.0)?;
        if !sizes.contains_key(&b.off) {
            return None;
        }
        let other = |x: &&(i32, W, bool, bool)| x.0 == a.0 && x.2 != a.2;
        let over = a.0 < end(b) && a.0 + a.1.bytes() as i32 > end(b);
        // What lies between is a variable, and this one after it.
        let apart = |x: &(i32, W, bool, bool)| {
            (end(b)..a.0).contains(&x.0) && acc.iter().any(|y| y.0 == x.0 && y.2 != x.2)
        };
        let alone = a.0 >= end(b) && !acc.iter().any(|x| other(&x)) && !acc.iter().any(apart);
        (over || alone).then_some(b.off)
    };
    mine.find_map(|a| bad(&a))
}

/// Whether what `v` loads from stack word `o` only goes back there: a
/// field set in a word nothing has set.
fn only_merged(f: &Fun, v: V, o: i32) -> bool {
    let live = f.live();
    let mut from = BTreeSet::from([v]);
    loop {
        let n = from.len();
        for u in (0..f.ops.len()).filter(|&u| live[u]) {
            if from.contains(&u) || !f.ops[u].uses().iter().any(|x| from.contains(x)) {
                continue;
            }
            match f.ops[u] {
                Op::Store(_, a, _) if matches!(f.ops[a], Op::Sp(p) if p == o) => {}
                Op::Bin(..) | Op::Bits { .. } | Op::Copy(_) => {
                    from.insert(u);
                }
                _ => return false,
            }
        }
        if from.len() == n {
            break;
        }
    }
    !f.live_blocks()
        .any(|b| f.blocks[b].term.uses().iter().any(|x| from.contains(x)))
}

/// Which values are what nothing set, on some path at least.
pub fn unset(f: &Fun) -> Vec<bool> {
    let mut un: Vec<bool> = f.ops.iter().map(|o| matches!(o, Op::Undef(_))).collect();
    loop {
        let mut again = false;
        for v in 0..f.ops.len() {
            if !un[v]
                && let Op::Phi(a) = &f.ops[v]
                && a.iter().any(|x| un[x.1])
            {
                un[v] = true;
                again = true;
            }
        }
        if !again {
            return un;
        }
    }
}

/// What is taken to be so of a `push {r3, lr}` in a function that calls through
/// a pointer: an argument would look the same.
pub const ROOM: &str =
    "what is pushed along with the registers it gives back is no argument of a call by pointer";

/// Drop a call's last arguments where nothing set them: the callee has a
/// form that takes fewer (C's `GetMonData2` and `GetMonData3` at one
/// address), or takes them from a pointer's type nobody knows. Not one that
/// this function's own code hands on, nor one in a place that C has none in:
/// nobody says that a function takes that but its code.
///
/// Through a pointer, a register only some ways set is most often nobody's
/// argument either, and had what it has for something else. But nothing shows
/// that, unless the pointer is from a table in the cartridge: there it is
/// passed if something in the table takes it. Else, unless someone says how
/// many that call passes, what is dropped is noted in [`Fun::cut`].
fn trailing(w: &Game, f: &mut Fun, made: bool) {
    let undef: Vec<bool> = f.ops.iter().map(|o| matches!(o, Op::Undef(_))).collect();
    let came = |o: &Op| match o {
        Op::Undef(Why::Came(at)) => Some(*at),
        _ => None,
    };
    let came: Vec<Option<At>> = f.ops.iter().map(came).collect();
    let left = |o: &Op| matches!(o, Op::Undef(Why::Bios(..) | Why::Left(Some(_), At::Reg(0))));
    let left: Vec<bool> = f.ops.iter().map(left).collect();
    let handed_on = |o: &Op| {
        let Op::Undef(why) = o else { return false };
        matches!(why, Why::Left(Some(_), _) | Why::Mute(_) | Why::Bios(..))
    };
    let handed_on: Vec<bool> = f.ops.iter().map(handed_on).collect();
    let via_phi = unset(f);
    let back = |v: V| f.ops[f.now(v)] == Op::Entry(14);
    let back: Vec<bool> = (0..f.ops.len()).map(back).collect();
    let through = |o: &Op| match o {
        Op::Call(To::Ptr(p), _) => crate::callers::table(w, f, *p),
        _ => None,
    };
    let tables: Vec<Option<Table>> = f.ops.iter().map(through).collect();
    let more = |v: V| match &tables[v] {
        Some(t) => t.takes.max(t.near) > 4,
        None => matches!(f.ops[v], Op::Call(To::Ptr(_), _)),
    };
    if made
        && f.live_blocks()
            .any(|b| f.blocks[b].effs.iter().any(|&e| more(e)))
    {
        f.assumed.insert(ROOM);
    }
    // Whether a function's code makes something of an argument.
    let reads = |k: u32, i: usize| {
        let sum = w.sums.get(k).filter(|_| i < 4);
        sum.is_none_or(|s| s.params >> i & 1 != 0)
    };
    // What a call left in the next places and the callee does read is passed,
    // whatever C would have there.
    let real = |v: V| -> usize {
        let Op::Call(To::Fn(_), args) = &f.ops[v] else {
            return 0;
        };
        let real = |(i, &a): (usize, &V)| {
            let left = matches!(f.ops[a], Op::Undef(Why::Left(Some(_), _) | Why::Mute(_)));
            left && crate::unset::uses(w, f, v, i) == crate::unset::Reads::Yes
        };
        let all = args.iter().enumerate();
        all.map(real).rposition(|r| r).map_or(0, |n| n + 1)
    };
    let real: Vec<usize> = match w.through {
        true => (0..f.ops.len()).map(real).collect(),
        false => vec![0; f.ops.len()],
    };
    // What came and the callee makes nothing of is nobody's to pass.
    let idle = |v: V| -> Vec<usize> {
        let (Op::Call(To::Fn(_), args), true) = (&f.ops[v], w.through) else {
            return vec![];
        };
        let all = args.iter().enumerate().filter(|a| came[*a.1].is_some());
        let all = all.filter(|a| crate::unset::uses(w, f, v, a.0) <= crate::unset::Reads::Told);
        all.map(|a| a.0).collect()
    };
    let idle: Vec<Vec<usize>> = (0..f.ops.len()).map(idle).collect();
    for v in 0..f.ops.len() {
        // r3 as it came, which the call may leave there.
        if let Op::Call(To::Swi(_), _) = f.ops[v]
            && f.at.get(&v).and_then(|at| f.seen.bios.get(at)) == Some(&true)
        {
            continue;
        }
        let Op::Call(to, args) = &mut f.ops[v] else {
            continue;
        };
        let set = |args: &[V], gone: &[bool]| {
            let last = args.iter().rposition(|&a| !gone[a]);
            last.map_or(0, |n| n + 1)
        };
        let idle = &idle[v];
        let asked = |(i, v): (usize, V)| {
            let To::Fn(k) = *to else { return false };
            if left[v] {
                return reads(k, i) && crate::unset::looks(w, k, i);
            }
            let at = w.sigs.get(&k).and_then(|s| Some(s.params.get(i)?.at));
            // Who says how many it takes knows of those it only hands on.
            let ours = w.code.get(&f.key).filter(|_| !f.sig.given);
            // Nor does that know of one that the callee only gives back.
            let back = || !reads(k, i) && !w.sigs[&k].given;
            crate::unset::looks(w, k, i)
                && !idle.contains(&i)
                && match came[v] {
                    _ if at.is_some_and(|at| at != At::arg(i)) => true,
                    Some(at) => ours.is_some_and(|s| s.takes(at).is_some() || back()),
                    None => false,
                }
        };
        // What one called by name left in the next place may be passed too.
        let more: Vec<bool> = args.iter().map(|&a| handed_on[a]).collect();
        let stored = |(i, v): (usize, V)| matches!(to, To::Ptr(_)) && i >= 4 && came[v].is_some();
        let keep = (args.iter().copied().enumerate()).rposition(|a| asked(a) || stored(a));
        let keep = keep.map_or(0, |n| n + 1).max(real[v]);
        args.truncate(set(args, &undef).max(keep));
        let To::Ptr(p) = to else { continue };
        // What was put on the stack for it as it came is one: whoever calls
        // this function is to say what it is.
        if args.iter().skip(4).any(|&a| came[a].is_some()) {
            continue;
        }
        // Nor does anyone pass where it comes back to.
        let set = |args: &[V], gone: &[bool]| {
            let last = args.iter().rposition(|&a| !gone[a] && !back[a]);
            last.map_or(0, |n| n + 1)
        };
        // The callee's address in the last one is none.
        let all = args.iter().rposition(|&a| !undef[a] && !back[a] && a != *p);
        let all = all.map_or(0, |n| n + 1);
        // Arguments fill r0-r3 from the first on, and only a pair of
        // words may leave r1 out: past a register nothing set is what
        // the function itself had there, such as the callee's address.
        if let Some(gap) = args.iter().take(4).position(|&a| undef[a] || back[a])
            && !(gap == 1 && args.len() >= 4 && !undef[args[2]] && args[3] != *p)
        {
            args.truncate(gap);
        }
        let sure = set(args, &via_phi);
        let Some(&at) = f.at.get(&v) else { continue };
        let said = w.facts.passes(at);
        let table = &tables[v];
        let most = table.as_ref().map_or(0, |t| t.takes);
        args.truncate(sure.max(said.unwrap_or(most)));
        // All it may call is known, and none of it takes more.
        let known = said.is_none() && table.as_ref().is_some_and(|t| t.near <= args.len());
        let more = args.len() < 4 && more.get(args.len()) == Some(&true);
        if (args.len() < all || more) && !known {
            f.cut.insert(at, all.max(args.len() + more as usize));
        }
    }
}

/// For what: argument `i` of function `k`.
pub fn handed(i: usize, k: u32) -> String {
    format!(", to pass it to 0x{k:08x} as argument {i}")
}

/// What something live needs that nothing defines, and what for. What a
/// callee never looks at may be anything, and a join may have on some way
/// what nothing reads on that one.
pub fn lacks(w: &Game, f: &Fun) -> Vec<(Why, String)> {
    let live = f.live();
    let none = |v: V| match f.ops[v] {
        Op::Undef(w) => Some(w),
        Op::Entry(r) => Some(Why::Came(At::Reg(r))),
        _ => None,
    };
    let mut out = vec![];
    for v in (0..f.ops.len()).filter(|&v| live[v]) {
        match &f.ops[v] {
            Op::Call(To::Fn(k), args) => {
                let args = args.iter().enumerate();
                for (i, &u) in args.filter(|a| crate::unset::looks(w, *k, a.0)) {
                    let Some(why) = none(u) else { continue };
                    if w.through && crate::unset::uses(w, f, v, i) <= crate::unset::Reads::Told {
                        continue;
                    }
                    out.push((why, handed(i, k & !1)));
                }
            }
            Op::Phi(a) => {
                // A register as it came isn't what nothing set, nor as the
                // BIOS left it.
                let has = |o: &Op| matches!(o, Op::Entry(_) | Op::Undef(Why::Bios(..)));
                let came = a.iter().filter(|x| has(&f.ops[x.1]));
                out.extend(came.filter_map(|x| Some((none(x.1)?, String::new()))));
            }
            op => out.extend(
                op.uses()
                    .iter()
                    .filter_map(|&u| Some((none(u)?, String::new()))),
            ),
        }
    }
    let ends = f.live_blocks().flat_map(|b| f.blocks[b].term.uses());
    out.extend(ends.filter_map(|u| Some((none(u)?, String::new()))));
    out
}

/// Whether something live needs a value nothing defines, so that what is
/// there may not be all the function does.
pub fn missing(w: &Game, f: &Fun) -> Option<String> {
    let mut all = lacks(w, f).into_iter();
    let (why, what) = all.find(|(w, _)| !matches!(w, Why::Came(a) if a.saved()))?;
    Some(format!("needs {why}{what}"))
}

/// Where the BIOS's memory ends.
const BIOS_END: u32 = 0x4000;

/// Why it is no function that can be called: it uses what it has no way to
/// get ([`crate::odd`] is done).
pub fn holes(w: &Game, f: &Fun) -> Option<String> {
    if let Some(r) = f.spoils.first() {
        return Some(format!("doesn't give {r} back"));
    }
    // What it makes there isn't what is printed.
    let to = |e: &V| match f.ops[*e] {
        Op::Store(_, a, _) => f.konst(a),
        _ => None,
    };
    let mut stores = f.live_blocks().flat_map(|b| &f.blocks[b].effs);
    if let Some(a) = stores.find_map(|e| to(e).filter(|&a| w.runs_there(a))) {
        return Some(format!("writes over the code at {a:#010x}"));
    }
    let from = |v: V| match f.ops[v] {
        Op::Load(_, a) => f.konst(a).is_some_and(|a| a < BIOS_END),
        _ => false,
    };
    let live = f.live();
    if w.bios_divides && (0..f.ops.len()).any(|v| live[v] && from(v)) {
        return Some("reads the BIOS's memory, which its division changes".into());
    }
    let said = |w: &Why| match w {
        Why::Said(what) => *what != crate::build::THEIR_FLAGS,
        w => matches!(w, Why::Left(None, _)),
    };
    let (why, what) = lacks(w, f).into_iter().find(|(w, _)| !said(w))?;
    Some(format!("needs {why}{what}"))
}
