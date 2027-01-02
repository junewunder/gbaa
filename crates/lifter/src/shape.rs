//! From the program graph to nested statements: conditions joined and
//! branches arranged first, then the nesting, then loops in their usual
//! forms.

use crate::expr::ring;
pub use crate::prog::{stores, walk, walk_all, walk_place};
use crate::simp::eval_bin;
use crate::tree::{Edge, Go, K, Local, Node, Place, Prog, Root, S, T, Var, X, dominators, not};
use crate::value::{Bin, V};
use std::collections::{BTreeMap, BTreeSet};

/// Whether running `x` can be seen (or can see what others did).
fn calls(x: &X) -> bool {
    let mut c = false;
    walk(x, &mut |x| c |= matches!(x.k, K::Call(..)));
    c
}

/// What a run of a statement or an expression does, in order.
#[derive(Clone, Copy, PartialEq)]
enum Did {
    /// Read a variable; the second: only on some runs.
    Var(Var, bool),
    Set(Var),
    /// Read memory.
    Look,
    /// Read what may be a device's.
    Ask,
    /// Wrote memory, called, or read a device's register.
    Act,
}

fn did(x: &X, some: bool, out: &mut Vec<Did>) {
    use crate::tree::{Callee, Root, Step};
    match &x.k {
        K::Var(v) => out.push(Did::Var(*v, some)),
        K::Read(p) => {
            did_place(p, some, out);
            let fixed = match &p.root {
                Root::Global(a) => Some(*a),
                Root::Raw(x) => match x.k {
                    K::Int(c) => Some(c),
                    _ => None,
                },
                _ => None,
            };
            let device = fixed.is_some_and(|a| a >> 24 == 4);
            out.push(match device {
                true => Did::Act,
                false if p.load.asks => Did::Ask,
                false => Did::Look,
            });
        }
        K::And(a, b) | K::Or(a, b) => {
            did(a, some, out);
            did(b, true, out);
        }
        K::If(c, a, b) => {
            did(c, some, out);
            did(a, true, out);
            did(b, true, out);
        }
        K::Call(c, a, _) => {
            if let Callee::Ptr(p) = c {
                did(p, some, out);
            }
            a.iter().for_each(|a| did(a, some, out));
            out.push(Did::Act);
        }
        K::Not(a) | K::Neg(a) | K::LNot(a) | K::Cast(a) | K::Nth(a, _) => did(a, some, out),
        K::Many(a) => a.iter().for_each(|a| did(a, some, out)),
        K::Bin(_, a, b) | K::Rel(_, a, b) => {
            did(a, some, out);
            did(b, some, out);
        }
        K::Addr(p) => did_place(p, some, out),
        K::Int(_) | K::Unset | K::Func(_) => {}
    }
    fn did_place(p: &Place, some: bool, out: &mut Vec<Did>) {
        if let Root::Ptr(x) | Root::Raw(x) = &p.root {
            did(x, some, out);
        }
        for s in &p.steps {
            if let Step::Idx(x, _) | Step::At(x, _) = s {
                did(x, some, out);
            }
        }
    }
}

/// The same for lines without branches; `None` for others.
fn did_all(s: &[S]) -> Option<Vec<Did>> {
    let mut out = vec![];
    for s in s {
        match s {
            S::Let(v, x) | S::Set(v, x) => {
                did(x, false, &mut out);
                out.push(Did::Set(*v));
            }
            S::Do(x) => did(x, false, &mut out),
            S::Store(p, x) => {
                // Which of the two is first is nothing to rely on.
                let p = X {
                    k: K::Addr(Box::new(p.clone())),
                    t: T::U32,
                };
                for x in [&p, x, &p] {
                    did(x, false, &mut out);
                }
                out.push(Did::Act);
            }
            S::Decl(_) => {}
            _ => return None,
        }
    }
    Some(out)
}

/// Whether what gives `x` can be done after `past` instead of before, and
/// give the same: nothing it reads was changed, and nothing sees it late.
fn passes(x: &X, past: &[Did]) -> bool {
    let mut own = vec![];
    did(x, false, &mut own);
    let has = |d| own.contains(&d);
    let (looks, asks, acts) = (has(Did::Look), has(Did::Ask), has(Did::Act));
    past.iter().all(|d| match d {
        Did::Var(..) => true,
        Did::Set(v) => !reads(x, *v),
        Did::Look => !acts,
        Did::Ask => !acts && !asks,
        Did::Act => !acts && !asks && !looks,
    })
}

/// Whether two expressions can be done in either order.
pub fn either_first(a: &X, b: &X) -> bool {
    let mut past = vec![];
    did(b, false, &mut past);
    passes(a, &past)
}

/// Whether it reads through a pointer that `c` doesn't: done where `c` says
/// no, it may be of no address at all.
fn strays(x: &X, c: &X) -> bool {
    let through = |x: &X| {
        let mut all = vec![];
        walk(x, &mut |x| {
            if let K::Read(p) = &x.k
                && let Root::Ptr(x) | Root::Raw(x) = &p.root
            {
                all.push((**x).clone());
            }
        });
        all
    };
    let known = through(c);
    through(x).iter().any(|p| !known.contains(p))
}

/// Whether `x`, in `v` before `then`, can be written there in place of `v`.
/// This alone decides if an expression of the tree may move to a later
/// place.
fn can_wait(v: Var, x: &X, then: &[Did]) -> bool {
    let is = |d: &Did| matches!(d, Did::Var(w, _) if *w == v);
    let Some(last) = then.iter().rposition(is) else {
        // Nobody asks: only what it does counts.
        return !calls(x);
    };
    let mut own = vec![];
    did(x, false, &mut own);
    if then[..last].contains(&Did::Set(v)) {
        return false;
    }
    // Done once, whatever happens.
    let once = then.iter().filter(|d| is(d)).count() == 1 && then[last] == Did::Var(v, false);
    let often = !own.contains(&Did::Act) && !own.contains(&Did::Ask);
    (once || often) && passes(x, &then[..last])
}

fn reads(x: &X, v: Var) -> bool {
    let mut r = false;
    walk(x, &mut |x| r |= x.k == K::Var(v));
    r
}

fn preds(g: &[Node]) -> Vec<Vec<usize>> {
    let mut p = vec![vec![]; g.len()];
    let mut seen = vec![false; g.len()];
    let mut work = vec![0];
    while let Some(b) = work.pop() {
        if std::mem::replace(&mut seen[b], true) {
            continue;
        }
        for e in g[b].to.edges() {
            p[e.to].push(b);
            work.push(e.to);
        }
    }
    p
}

pub struct Counts {
    pub joined: usize,
}

/// Takes out where a variable is given what nothing set and has nothing yet:
/// it starts as that. `params`: how many of the first have something.
pub fn unset(g: &mut [Node], params: usize) {
    let none = |s: &(Var, X)| s.1.k == K::Unset;
    let all = g.iter().flat_map(|n| n.to.edges());
    let all: BTreeSet<Var> = (all.flat_map(|e| &e.set).filter(|s| none(s)))
        .map(|s| s.0)
        .filter(|&v| v >= params)
        .collect();
    for v in all {
        // Where it may have something: after what gives it that.
        let sets = |s: &S| matches!(s, S::Let(x, _) | S::Set(x, _) if *x == v);
        let mut work: Vec<usize> = (0..g.len()).filter(|&b| g[b].s.iter().any(sets)).collect();
        for e in g.iter().flat_map(|n| n.to.edges()) {
            if e.set.iter().any(|s| s.0 == v && !none(s)) {
                work.push(e.to);
            }
        }
        let mut has = BTreeSet::new();
        while let Some(b) = work.pop() {
            if has.insert(b) {
                work.extend(g[b].to.edges().iter().map(|e| e.to));
            }
        }
        for b in (0..g.len()).filter(|b| !has.contains(b)) {
            for e in g[b].to.edges_mut() {
                e.set.retain(|s| s.0 != v || !none(s));
            }
        }
        unset_once(g, v);
    }
}

/// Where several ways out of a block give `v` what nothing set, or one of
/// them does, it is that in front of them: where nobody reads what it had
/// any more, and nothing sets it in between.
fn unset_once(g: &mut [Node], v: Var) {
    let none = |s: &(Var, X)| s.0 == v && s.1.k == K::Unset;
    let at: Vec<usize> = (0..g.len())
        .flat_map(|b| {
            let edges = g[b].to.edges().into_iter();
            edges.filter(|e| e.set.iter().any(none)).map(move |_| b)
        })
        .collect();
    let (idom, num) = dominators(g.len(), &|b| g[b].to.edges().iter().map(|e| e.to).collect());
    let over = |mut a: usize, mut b: usize| {
        while a != b {
            while num[a] > num[b] {
                a = idom[a];
            }
            while num[b] > num[a] {
                b = idom[b];
            }
        }
        a
    };
    if at.iter().any(|&b| num[b] == usize::MAX) {
        return;
    }
    let Some(top) = at.iter().copied().reduce(over) else {
        return;
    };
    if g[top].to.edges().len() < 2 {
        return;
    }
    // From there on, until it is set or given that.
    let mut work: Vec<usize> = vec![];
    let mut seen = BTreeSet::from([top]);
    let mut left: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut ok = match &g[top].to {
        Go::If(x, ..) | Go::Switch(x, ..) => !reads(x, v),
        _ => false,
    };
    let mut out = |b: usize, work: &mut Vec<usize>, ok: &mut bool| {
        for (n, e) in g[b].to.edges().into_iter().enumerate() {
            *ok &= !e.set.iter().any(|s| reads(&s.1, v));
            if e.set.iter().any(none) {
                left.insert((b, n));
            } else if !e.set.iter().any(|s| s.0 == v) {
                work.push(e.to);
            }
        }
    };
    out(top, &mut work, &mut ok);
    while let Some(b) = work.pop() {
        // Round again to there, what is read there is what it had.
        if !seen.insert(b) && b != top {
            continue;
        }
        ok &= !g[b].s.iter().any(|s| mentions(s, v));
        ok &= match &g[b].to {
            Go::If(x, ..) | Go::Switch(x, ..) | Go::Ret(Some(x)) => !reads(x, v),
            _ => true,
        };
        if !ok {
            return;
        }
        if b != top {
            out(b, &mut work, &mut ok);
        }
    }
    if !ok || left.len() < at.len() {
        return;
    }
    let t = g.iter().flat_map(|n| n.to.edges()).flat_map(|e| &e.set);
    let x = t.filter(|s| none(s)).map(|s| s.1.clone()).next().unwrap();
    for n in g.iter_mut() {
        for e in n.to.edges_mut() {
            e.set.retain(|s| !none(s));
        }
    }
    g[top].s.push(S::Set(v, x));
}

/// Returns where they are taken, conditions joined, choices as values.
pub fn simplify(g: &mut Vec<Node>, vars: &[Local]) -> Counts {
    let mut n = Counts { joined: 0 };
    loop {
        let mut changed = false;
        let p = preds(g);
        let reach: Vec<bool> = (0..g.len()).map(|b| b == 0 || !p[b].is_empty()).collect();
        // A block that only returns something is copied to where it is
        // jumped to, as one node for each thing returned.
        for b in 0..g.len() {
            if !reach[b] {
                continue;
            }
            let mut to = g[b].to.clone();
            for e in to.edges_mut() {
                let t = &g[e.to];
                let Go::Ret(r) = &t.to else { continue };
                if !t.s.is_empty() || e.set.is_empty() {
                    continue;
                }
                let r2 = match r {
                    None => None,
                    Some(x) => {
                        let mut x = x.clone();
                        let mut then = vec![];
                        did(&x, false, &mut then);
                        let alone = e.set.len() == 1 || !e.set.iter().any(|s| calls(&s.1));
                        if !alone || !e.set.iter().all(|(v, y)| can_wait(*v, y, &then)) {
                            continue;
                        }
                        // All the edge's copies at once.
                        let set = e.set.clone();
                        subst(&mut x, &|v| {
                            set.iter().find(|s| s.0 == v).map(|s| s.1.clone())
                        });
                        Some(x)
                    }
                };
                let to = Go::Ret(r2);
                let k = g
                    .iter()
                    .position(|n| n.s.is_empty() && n.to == to)
                    .unwrap_or_else(|| {
                        g.push(Node { s: vec![], to });
                        g.len() - 1
                    });
                *e = Edge { to: k, set: vec![] };
                changed = true;
            }
            g[b].to = to;
        }
        if changed {
            continue;
        }
        // An empty block that only goes on: straight to where it goes. Not
        // a loop's head: the loop would be joined with the one around it.
        let (idom, num) = dominators(g.len(), &|b| g[b].to.edges().iter().map(|e| e.to).collect());
        let mut head = vec![false; g.len()];
        for b in (0..g.len()).filter(|&b| reach[b]) {
            for e in g[b].to.edges() {
                let mut x = b;
                while x != e.to && x != 0 && num[x] > num[e.to] {
                    x = idom[x];
                }
                head[e.to] |= x == e.to;
            }
        }
        for b in 0..g.len() {
            if !reach[b] {
                continue;
            }
            let mut to = g[b].to.clone();
            for e in to.edges_mut() {
                if let Go::To(n) = &g[e.to].to
                    && g[e.to].s.is_empty()
                    && n.to != e.to
                    && !head[e.to]
                    && (n.set.is_empty()
                        || e.set.is_empty()
                            && n.set.len() == 1
                            && matches!(n.set[0].1.k, K::Int(_) | K::Var(_)))
                {
                    e.to = n.to;
                    e.set.extend(n.set.iter().cloned());
                    changed = true;
                }
            }
            // A table nothing gets past: its commonest target is the rest.
            if let Go::Switch(_, cases, d) = &mut to
                && d.is_none()
            {
                let mut n: Vec<(usize, Edge)> = vec![];
                for (_, e) in cases.iter() {
                    match n.iter_mut().find(|x| x.1 == *e) {
                        Some(x) => x.0 += 1,
                        None => n.push((1, e.clone())),
                    }
                }
                if let Some((k, e)) = n.into_iter().max_by_key(|x| x.0)
                    && k >= 4
                {
                    cases.retain(|c| c.1 != e);
                    *d = Some(e);
                    changed = true;
                }
            }
            g[b].to = to;
        }
        if changed {
            continue;
        }
        for b in 0..g.len() {
            if !reach[b] {
                continue;
            }
            // `if x <= 64 { match x { .., _ => d } } else { d }`: the match.
            if let Go::If(c, x, y) = &g[b].to
                && let Some(s) =
                    covered(g, &p, c, x, y).or_else(|| covered(g, &p, &not(c.clone()), y, x))
            {
                g[b].to = s;
                changed = true;
                break;
            }
            let Go::If(c, x, y) = g[b].to.clone() else {
                continue;
            };
            if x == y {
                if !calls(&c) {
                    g[b].to = Go::To(x);
                    changed = true;
                    break;
                }
                continue;
            }
            // `a || b`, `a && b`: nothing but the second test in its block.
            let alone = |e: &Edge| {
                let one = e.set.is_empty() && e.to != b && p[e.to].len() == 1;
                if one { test(g, e.to) } else { None }
            };
            let and = |a: X, b: X| X {
                k: K::And(Box::new(a), Box::new(b)),
                t: T::Bool,
            };
            let or = |a: X, b: X| X {
                k: K::Or(Box::new(a), Box::new(b)),
                t: T::Bool,
            };
            let mut done = None;
            if let Some((d, q, r)) = alone(&x) {
                if r == y {
                    done = Some(Go::If(and(c.clone(), d), q, r));
                } else if q == y {
                    done = Some(Go::If(and(c.clone(), not(d)), r, q));
                }
            }
            if done.is_none()
                && let Some((d, q, r)) = alone(&y)
            {
                if q == x {
                    done = Some(Go::If(or(c.clone(), d), q, r));
                } else if r == x {
                    done = Some(Go::If(or(c.clone(), not(d)), r, q));
                }
            }
            if let Some(d) = done {
                g[b].to = d;
                n.joined += 1;
                changed = true;
                break;
            }
            // `return a || b`.
            if let (Go::Ret(Some(r)), Go::Ret(Some(q))) = (&g[x.to].to, &g[y.to].to)
                && g[x.to].s.is_empty()
                && g[y.to].s.is_empty()
                && x.set.is_empty()
                && y.set.is_empty()
                && let (K::Int(r1), K::Int(q1)) = (&r.k, &q.k)
                && r1 + q1 == 1
                && *r1 < 2
            {
                let v = if *r1 == 1 { c } else { not(c) };
                let v = if r.t == T::Bool {
                    v
                } else {
                    X {
                        k: K::Cast(Box::new(v)),
                        t: r.t.clone(),
                    }
                };
                g[b].to = Go::Ret(Some(v));
                changed = true;
                break;
            }
            // One variable set to one of two things.
            let arm = |e: &Edge| -> Option<(Edge, Vec<(Var, X)>)> {
                if !e.set.is_empty() {
                    return Some((
                        Edge {
                            to: e.to,
                            set: vec![],
                        },
                        e.set.clone(),
                    ));
                }
                let t = &g[e.to];
                if p[e.to].len() == 1
                    && t.s.is_empty()
                    && let Go::To(n) = &t.to
                {
                    return Some((
                        Edge {
                            to: n.to,
                            set: vec![],
                        },
                        n.set.clone(),
                    ));
                }
                Some((e.clone(), vec![]))
            };
            if let (Some((e1, s1)), Some((e2, s2))) = (arm(&x), arm(&y))
                && e1 == e2
                && s1.len() == 1
                && s2.len() == 1
                && s1[0].0 == s2[0].0
            {
                let v = s1[0].0;
                let (a, b2) = (s1[0].1.clone(), s2[0].1.clone());
                let t = vars[v].t.clone();
                let val = match (&a.k, &b2.k) {
                    (K::Int(1), K::Int(0)) if !matches!(t, T::Ptr(_)) => cast(c, &t),
                    (K::Int(0), K::Int(1)) if !matches!(t, T::Ptr(_)) => cast(not(c), &t),
                    _ => X {
                        k: K::If(Box::new(c), Box::new(a), Box::new(b2)),
                        t,
                    },
                };
                g[b].to = Go::To(Edge {
                    to: e1.to,
                    set: vec![(v, val)],
                });
                changed = true;
                break;
            }
        }
        if changed {
            continue;
        }
        // Chains.
        for b in 0..g.len() {
            if !reach[b] {
                continue;
            }
            if let Go::To(e) = g[b].to.clone()
                && e.to != b
                && p[e.to].len() == 1
            {
                let next = std::mem::replace(
                    &mut g[e.to],
                    Node {
                        s: vec![],
                        to: Go::Stop,
                    },
                );
                g[b].s.extend(sequence(&e.set).0);
                g[b].s.extend(next.s);
                g[b].to = next.to;
                changed = true;
                break;
            }
        }
        // A tree of comparisons of one value is a switch.
        if !changed {
            for b in 0..g.len() {
                if reach[b]
                    && let Some(s) = decisions(g, &p, b)
                {
                    g[b].to = s;
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            return n;
        }
    }
}

/// The test a block is, its variables written out where nothing else reads
/// them and that makes it little longer.
fn test(g: &[Node], b: usize) -> Option<(X, Edge, Edge)> {
    let Go::If(c, x, y) = &g[b].to else {
        return None;
    };
    let mut c = c.clone();
    if g[b].s.is_empty() {
        return Some((c, x.clone(), y.clone()));
    }
    let mut most = size(&c) + 8;
    for s in g[b].s.iter().rev() {
        let S::Set(v, x) = s else { return None };
        let count = |x: &X| {
            let mut n = 0;
            walk(x, &mut |x| n += (x.k == K::Var(*v)) as usize);
            n
        };
        let mut then = vec![];
        did(&c, false, &mut then);
        if count(&c) != uses(g, *v) || !can_wait(*v, x, &then) {
            return None;
        }
        most += size(x);
        subst(&mut c, &|w| (w == *v).then(|| x.clone()));
        if size(&c) > most {
            return None;
        }
    }
    Some((c, x.clone(), y.clone()))
}

fn size(x: &X) -> usize {
    let mut n = 0;
    walk(x, &mut |_| n += 1);
    n
}

/// Every loop with one way in. Of one that is jumped into past its head, as
/// where the compiler knew how the first round's test comes out, what is from
/// there to the head is written once more, for who jumps there. Its head is
/// the way in that leaves the least to write twice. Gives the calls and loads
/// in what was, if there was one.
pub fn one_way_in(g: &mut Vec<Node>) -> Option<BTreeSet<V>> {
    let mut ahead = None;
    while let Some((ring, ins)) = entered_twice(g) {
        // What is run from the other ways in before it comes to `head`.
        let before = |head: usize| {
            let (mut got, mut work) = (BTreeSet::new(), ins.clone());
            while let Some(b) = work.pop() {
                if b != head && ring.contains(&b) && got.insert(b) {
                    work.extend(g[b].to.edges().iter().map(|e| e.to));
                }
            }
            got
        };
        // Nothing jumps to the start from before it.
        let heads = ins.iter().filter(|&&h| h == 0 || !ring.contains(&0));
        let all = heads.map(|&h| before(h));
        let least = all.min_by_key(|t| t.iter().map(|&b| bulk(&g[b])).sum::<usize>());
        let twice: Vec<usize> = least.unwrap().into_iter().collect();
        let at = g.len();
        let done = twice.iter().flat_map(|&b| done(&g[b]));
        ahead.get_or_insert_with(BTreeSet::new).extend(done);
        g.extend(twice.iter().map(|&b| g[b].clone()).collect::<Vec<_>>());
        for b in (0..g.len()).filter(|b| !ring.contains(b)) {
            for e in g[b].to.edges_mut() {
                if let Ok(n) = twice.binary_search(&e.to) {
                    e.to = at + n;
                }
            }
        }
    }
    ahead
}

/// The calls and loads in a block.
fn done(n: &Node) -> BTreeSet<V> {
    let mut all = BTreeSet::new();
    let mut of = |x: &X| match &x.k {
        K::Read(p) => all.extend(p.load.of),
        K::Call(_, _, e) => all.extend(e.of),
        _ => {}
    };
    walk_all(&n.s, &mut of);
    for e in n.to.edges() {
        e.set.iter().for_each(|s| walk(&s.1, &mut of));
    }
    if let Go::If(x, ..) | Go::Switch(x, ..) | Go::Ret(Some(x)) = &n.to {
        walk(x, &mut of);
    }
    stores(&n.s, &mut |p| all.extend(p.load.of));
    all
}

/// A loop with more than one way in, and those: none around it has more.
fn entered_twice(g: &[Node]) -> Option<(BTreeSet<usize>, Vec<usize>)> {
    let to = |b: usize| g[b].to.edges().iter().map(|e| e.to).collect::<Vec<_>>();
    let from = preds(g);
    let live = (0..g.len()).filter(|&b| b == 0 || !from[b].is_empty());
    let rings = rings(&live.collect(), &to, &from);
    rings.into_iter().find(|r| r.1.len() > 1)
}

/// The loops among the blocks `all`, each with its ways in, outer ones before
/// those in them. What is in a loop with more than one is told from the first.
pub fn rings(
    all: &BTreeSet<usize>,
    to: &dyn Fn(usize) -> Vec<usize>,
    from: &[Vec<usize>],
) -> Vec<(BTreeSet<usize>, Vec<usize>)> {
    let mut out = vec![];
    let mut levels = vec![all.clone()];
    while let Some(level) = levels.pop() {
        // Those that are left last come first; from there, backwards.
        let (mut done, mut left) = (vec![], level.clone());
        while let Some(b) = left.pop_first() {
            let mut work = vec![(b, to(b))];
            while let Some((b, next)) = work.last_mut() {
                match next.pop() {
                    Some(n) if left.remove(&n) => work.push((n, to(n))),
                    Some(_) => {}
                    None => {
                        done.push(*b);
                        work.pop();
                    }
                }
            }
        }
        left = level;
        for &b in done.iter().rev() {
            if !left.remove(&b) {
                continue;
            }
            let (mut ring, mut work) = (BTreeSet::from([b]), vec![b]);
            while let Some(b) = work.pop() {
                let more = from[b].iter().copied().filter(|b| left.remove(b));
                let more: Vec<usize> = more.collect();
                ring.extend(&more);
                work.extend(more);
            }
            if ring.len() == 1 && !to(b).contains(&b) {
                continue;
            }
            let other = |b: &usize| all.contains(b) && !ring.contains(b);
            let enters = |b: &usize| *b == 0 || from[*b].iter().any(other);
            let ins: Vec<usize> = ring.iter().copied().filter(enters).collect();
            let head = ins.first().copied().unwrap_or(b);
            levels.push(ring.iter().copied().filter(|b| *b != head).collect());
            out.push((ring, ins));
        }
    }
    out
}

/// How much there is to read in a block.
fn bulk(n: &Node) -> usize {
    let mut all = n.s.len();
    walk_all(&n.s, &mut |_| all += 1);
    for e in n.to.edges() {
        all += e.set.iter().map(|s| 1 + size(&s.1)).sum::<usize>();
    }
    match &n.to {
        Go::If(x, ..) | Go::Switch(x, ..) | Go::Ret(Some(x)) => all + 1 + size(x),
        _ => all + 1,
    }
}

/// Short ends that the compiler shared, written out where they were: where
/// that leaves less to read, and a jump out of a block most of all.
pub fn untangle(g: &mut Vec<Node>, vars: &[Local]) -> Result<(), String> {
    let mut best = toll(g)?;
    loop {
        let before = best;
        for t in 1..g.len() {
            if let Some(mut new) = copied(g, t) {
                simplify(&mut new, vars);
                if let Ok(n) = toll(&new)
                    && n < best
                {
                    (*g, best) = (new, n);
                }
            }
        }
        if best == before {
            return Ok(());
        }
    }
}

/// How much there is to read in a graph: its lines, what is in them, and a
/// good deal for each label.
fn toll(g: &[Node]) -> Result<usize, String> {
    fn labels(s: &[S]) -> usize {
        let one = |s: &S| match s {
            S::Block(_, a) => 1 + labels(a),
            S::If(_, a, b) => labels(a) + labels(b),
            S::Loop(_, a) | S::While(_, _, a) | S::For(_, _, _, _, a) => labels(a),
            S::Match(_, c, d) => c.iter().map(|c| labels(&c.1)).sum::<usize>() + labels(d),
            _ => 0,
        };
        s.iter().map(one).sum()
    }
    const LINE: usize = 4;
    let mut n = 8 * LINE * labels(&polish(nest(g)?));
    let p = preds(g);
    let mut joined: BTreeSet<Var> = BTreeSet::new();
    for b in (0..g.len()).filter(|&b| b == 0 || !p[b].is_empty()) {
        n += LINE * g[b].s.len();
        walk_all(&g[b].s, &mut |_| n += 1);
        for e in g[b].to.edges() {
            n += LINE * e.set.len();
            for (v, x) in &e.set {
                n += size(x);
                joined.insert(*v);
            }
        }
        match &g[b].to {
            Go::If(x, ..) | Go::Switch(x, ..) | Go::Ret(Some(x)) => n += LINE + size(x),
            Go::Ret(None) | Go::Stop => n += LINE,
            Go::To(_) => {}
        }
    }
    Ok(n + LINE * joined.len())
}

/// The graph with a copy of the short block `t` for each way to it, what
/// is set on the way written where it is read.
fn copied(g: &[Node], t: usize) -> Option<Vec<Node>> {
    let n = &g[t];
    let short = match &n.to {
        Go::To(e) => e.to != t && !n.s.is_empty(),
        Go::Ret(_) => true,
        _ => false,
    };
    if !short || n.s.len() > 2 {
        return None;
    }
    let p = preds(g);
    let (idom, _) = dominators(g.len(), &|b| g[b].to.edges().iter().map(|e| e.to).collect());
    let under = |mut b: usize| {
        while b != t && b != 0 {
            b = idom[b];
        }
        b == t
    };
    let mut from = p[t].clone();
    from.sort();
    from.dedup();
    let lines = n.s.len().max(1);
    if p[t].len() < 2 || p[t].len() * lines > 8 || from.iter().any(|&b| under(b)) {
        return None;
    }
    // What the block does.
    let mut does = did_all(&n.s)?;
    match &n.to {
        Go::To(e) => e.set.iter().for_each(|s| did(&s.1, false, &mut does)),
        Go::Ret(Some(x)) => did(x, false, &mut does),
        _ => {}
    }
    let alone = [n.clone()];
    let own = |v: Var| uses(&alone, v) == uses(g, v);
    let mut new = g.to_vec();
    for b in from {
        let mut to = g[b].to.clone();
        // Cases of one switch that come here alike stay one.
        let mut made: Vec<(Edge, usize)> = vec![];
        for e in to.edges_mut().into_iter().filter(|e| e.to == t) {
            if let Some(m) = made.iter().find(|m| m.0 == *e) {
                *e = Edge {
                    to: m.1,
                    set: vec![],
                };
                continue;
            }
            made.push((e.clone(), new.len()));
            let set = std::mem::take(&mut e.set);
            // As if all else set on the way were set before it is read.
            let inner = |(v, x): &(Var, X)| {
                let mut then = vec![];
                for (w, y) in set.iter().filter(|s| s.0 != *v) {
                    did(y, false, &mut then);
                    then.push(Did::Set(*w));
                }
                then.extend(&does);
                own(*v) && can_wait(*v, x, &then)
            };
            let (inline, rest): (Vec<_>, Vec<_>) = set.iter().cloned().partition(inner);
            let put = |x: &mut X| {
                subst(x, &|v| {
                    let hit = inline.iter().find(|s| s.0 == v);
                    hit.map(|s| s.1.clone())
                })
            };
            let mut s = n.s.clone();
            change(&mut s, &mut |x| put(x));
            let mut end = n.to.clone();
            match &mut end {
                Go::To(e) => e.set.iter_mut().for_each(|s| put(&mut s.1)),
                Go::Ret(Some(x)) => put(x),
                _ => {}
            }
            let (mut all, aside) = sequence(&rest);
            if aside {
                return None;
            }
            all.extend(s);
            e.to = new.len();
            new.push(Node { s: all, to: end });
        }
        new[b].to = to;
    }
    Some(new)
}

/// How often the graph reads a variable.
fn uses(g: &[Node], v: Var) -> usize {
    let mut n = 0;
    let mut count = |x: &X| n += (x.k == K::Var(v)) as usize;
    for b in g {
        walk_all(&b.s, &mut count);
        for e in b.to.edges() {
            e.set.iter().for_each(|s| walk(&s.1, &mut count));
        }
        match &b.to {
            Go::If(x, ..) | Go::Switch(x, ..) | Go::Ret(Some(x)) => walk(x, &mut count),
            _ => {}
        }
    }
    n
}

/// Whether the test `c` in front of a switch is what its default does.
fn covered(g: &[Node], p: &[Vec<usize>], c: &X, x: &Edge, y: &Edge) -> Option<Go> {
    use crate::value::Rel;
    if !x.set.is_empty() || p[x.to].len() != 1 || !g[x.to].s.is_empty() {
        return None;
    }
    let Go::Switch(v, cases, Some(d)) = &g[x.to].to else {
        return None;
    };
    let K::Rel(Rel::Ule | Rel::Ult, a, k) = &c.k else {
        return None;
    };
    let K::Int(k) = k.k else { return None };
    let strip = |mut x: &X| {
        while let K::Cast(y) = &x.k {
            if y.t.signed() || y.t.bits() > x.t.bits() {
                break;
            }
            x = y;
        }
        x.clone()
    };
    if d != y || strip(a) != strip(v) || calls(v) || cases.iter().any(|c| c.0 > k) {
        return None;
    }
    Some(g[x.to].to.clone())
}

fn cast(x: X, t: &T) -> X {
    if x.t == *t {
        x
    } else {
        X {
            k: K::Cast(Box::new(x)),
            t: t.clone(),
        }
    }
}

/// The switch a tree of `x == c` and `x < c` tests at `b` makes.
fn decisions(g: &[Node], p: &[Vec<usize>], b: usize) -> Option<Go> {
    use crate::value::Rel;
    let Go::If(c, ..) = &g[b].to else { return None };
    let subject = |c: &X| -> Option<(X, Rel, u32, bool)> {
        let K::Rel(r, a, k) = &c.k else { return None };
        match (&a.k, &k.k) {
            (_, K::Int(k)) => Some(((**a).clone(), *r, *k, false)),
            (K::Int(k), _) => Some((
                (
                    (*c).clone(),
                    match &c.k {
                        K::Rel(_, _, b) => (**b).clone(),
                        _ => return None,
                    },
                )
                    .1,
                *r,
                *k,
                true,
            )),
            _ => None,
        }
    };
    let (x, ..) = subject(c)?;
    if calls(&x) || !matches!(x.k, K::Var(_)) {
        return None;
    }
    let max: i64 = if x.t.signed() {
        i32::MAX as i64
    } else {
        (1i64 << x.t.bits().min(32)) - 1
    };
    let min: i64 = if x.t.signed() { i32::MIN as i64 } else { 0 };
    let mut points: BTreeMap<i64, Edge> = BTreeMap::new();
    let mut ranges: Vec<(i64, i64, Edge)> = vec![];
    // Each test's tree of tests, by the range of values that reach it.
    let mut work = vec![(b, min, max, BTreeSet::<i64>::new())];
    let mut tests = 0;
    while let Some((n, lo, hi, not)) = work.pop() {
        let Go::If(c, yes, no) = &g[n].to else {
            return None;
        };
        let (_, r, k, left) = subject(c)?;
        let k = if x.t.signed() {
            k as i32 as i64
        } else {
            k as i64
        };
        tests += 1;
        let mut out: Vec<(&Edge, i64, i64, Option<i64>)> = vec![];
        match (r, left) {
            (Rel::Eq, _) => out.extend([(yes, k, k, None), (no, lo, hi, Some(k))]),
            (Rel::Ne, _) => out.extend([(no, k, k, None), (yes, lo, hi, Some(k))]),
            (Rel::Ult | Rel::Slt, false) => out.extend([(yes, lo, k - 1, None), (no, k, hi, None)]),
            (Rel::Ule | Rel::Sle, false) => out.extend([(yes, lo, k, None), (no, k + 1, hi, None)]),
            (Rel::Ult | Rel::Slt, true) => out.extend([(yes, k + 1, hi, None), (no, lo, k, None)]),
            (Rel::Ule | Rel::Sle, true) => out.extend([(yes, k, hi, None), (no, lo, k - 1, None)]),
        }
        for (e, l, h, hole) in out {
            let (l, h) = (l.max(lo), h.min(hi));
            if l > h || (l == h && not.contains(&l)) {
                continue;
            }
            let mut not = not.clone();
            not.extend(hole);
            let t = &g[e.to];
            let more = e.set.is_empty()
                && p[e.to].len() == 1
                && t.s.is_empty()
                && matches!(&t.to, Go::If(c, ..) if subject(c).is_some_and(|s| s.0 == x));
            if more {
                work.push((e.to, l, h, not));
            } else if h - l < 4 && x.t.bits() <= 32 {
                for v in l..=h {
                    if !not.contains(&v) {
                        points.insert(v, e.clone());
                    }
                }
            } else {
                ranges.push((l, h, e.clone()));
            }
        }
    }
    // Everything not a point goes one way.
    if tests < 3 || points.len() < 3 {
        return None;
    }
    let d = ranges.first().map(|r| r.2.clone());
    if ranges.iter().any(|r| Some(&r.2) != d.as_ref()) {
        return None;
    }
    let cases: Vec<(u32, Edge)> = points
        .into_iter()
        .filter(|(_, e)| Some(e) != d.as_ref())
        .map(|(k, e)| (k as u32, e))
        .collect();
    if cases.len() < 2 {
        return None;
    }
    Some(Go::Switch(x, cases, d))
}

fn subst(x: &mut X, f: &dyn Fn(Var) -> Option<X>) {
    if let K::Var(v) = x.k {
        if let Some(y) = f(v) {
            *x = y;
        }
        return;
    }
    each_mut(x, &mut |x| subst(x, f));
    fold(x);
}

/// Constants worked out, and a minus of a minus, once a variable became one.
fn fold(x: &mut X) {
    let c = match &x.k {
        K::Cast(y) => match (&y.k, &x.t) {
            (K::Int(c), T::Bool) => (*c != 0) as u32,
            (K::Int(c), t) => t.wrap(*c),
            _ => {
                *x = crate::expr::to((**y).clone(), &x.t);
                return;
            }
        },
        K::Rel(r, a, b) => match (&a.k, &b.k) {
            (K::Int(p), K::Int(q)) => crate::simp::eval_rel(signed_as(*r, &a.t), *p, *q) as u32,
            _ => return,
        },
        K::LNot(a) => match a.k {
            K::Int(c) => (c == 0) as u32,
            _ => return,
        },
        K::Neg(a) => match &a.k {
            K::Neg(y) if y.t == x.t && a.t == x.t => {
                *x = (**y).clone();
                return;
            }
            _ => return,
        },
        _ => return,
    };
    x.k = K::Int(c);
}

/// A comparison by its operands' type.
fn signed_as(r: crate::value::Rel, t: &T) -> crate::value::Rel {
    use crate::value::Rel::*;
    match (r, t.signed()) {
        (Ult | Slt, true) => Slt,
        (Ult | Slt, false) => Ult,
        (Ule | Sle, true) => Sle,
        (Ule | Sle, false) => Ule,
        (r, _) => r,
    }
}

pub fn each_mut(x: &mut X, f: &mut dyn FnMut(&mut X)) {
    use crate::tree::{Callee, Root, Step};
    match &mut x.k {
        K::Int(_) | K::Unset | K::Func(_) | K::Var(_) => {}
        K::Read(p) | K::Addr(p) => {
            match &mut p.root {
                Root::Ptr(x) | Root::Raw(x) => f(x),
                _ => {}
            }
            for s in &mut p.steps {
                if let Step::Idx(x, _) | Step::At(x, _) = s {
                    f(x);
                }
            }
        }
        K::Not(a) | K::Neg(a) | K::LNot(a) | K::Cast(a) | K::Nth(a, _) => f(a),
        K::Many(a) => a.iter_mut().for_each(f),
        K::Bin(_, a, b) | K::Rel(_, a, b) | K::And(a, b) | K::Or(a, b) => {
            f(a);
            f(b);
        }
        K::If(a, b, c) => {
            f(a);
            f(b);
            f(c);
        }
        K::Call(c, a, _) => {
            if let Callee::Ptr(p) = c {
                f(p);
            }
            a.iter_mut().for_each(f);
        }
    }
}

/// Copies made at once, as one after another. The second part: a variable
/// that must be kept aside first.
pub fn sequence(set: &[(Var, X)]) -> (Vec<S>, bool) {
    let mut left: Vec<(Var, X)> = set.to_vec();
    let mut out = vec![];
    while !left.is_empty() {
        // One whose variable no other still reads.
        let i = (0..left.len()).find(|&i| {
            left.iter()
                .enumerate()
                .all(|(j, l)| i == j || !reads(&l.1, left[i].0))
        });
        match i {
            Some(i) => {
                let (v, x) = left.remove(i);
                out.push(S::Set(v, x));
            }
            None => {
                // A cycle: marked by a set of a fresh variable.
                let (v, x) = left.remove(0);
                let t = usize::MAX - v;
                out.push(S::Let(t, x.clone()));
                left.push((
                    v,
                    X {
                        k: K::Var(t),
                        t: x.t,
                    },
                ));
                let _ = &mut left;
                // The rest may read `v` as it was: it is set last.
                let last = left.pop().unwrap();
                let (rest, _) = sequence(&left);
                out.extend(rest);
                out.push(S::Set(last.0, last.1));
                return (out, true);
            }
        }
    }
    (out, false)
}

struct Nest<'a> {
    g: &'a [Node],
    num: Vec<usize>,
    kids: Vec<Vec<usize>>,
    merge: Vec<bool>,
    head: Vec<bool>,
}

/// Where control goes when a list of statements ends.
#[derive(Clone, Copy, PartialEq)]
enum Next {
    Block(usize),
    /// Round the loop headed there.
    Again(usize),
    End,
}

impl Nest<'_> {
    /// The statements from block `b` on, and all it dominates.
    fn from(&self, b: usize, next: Next) -> Vec<S> {
        if self.head[b] {
            let body = self.inner(b, Next::Again(b));
            return vec![S::Loop(b, body)];
        }
        self.inner(b, next)
    }
    fn inner(&self, b: usize, next: Next) -> Vec<S> {
        // The blocks it dominates that are joined from more than one place
        // follow it, in order, each a label's end.
        let mut joins: Vec<usize> = self.kids[b]
            .iter()
            .copied()
            .filter(|&k| self.merge[k])
            .collect();
        joins.sort_by_key(|&k| self.num[k]);
        self.with(b, &joins, next)
    }
    fn with(&self, b: usize, joins: &[usize], next: Next) -> Vec<S> {
        match joins.split_last() {
            None => self.own(b, next),
            Some((&j, rest)) => {
                let mut s = vec![S::Block(j, self.with(b, rest, Next::Block(j)))];
                s.extend(self.from(j, next));
                s
            }
        }
    }
    fn go(&self, from: usize, e: &Edge, next: Next) -> Vec<S> {
        let mut s = sequence(&e.set).0;
        let t = e.to;
        if self.head[t] && self.num[t] <= self.num[from] {
            if next != Next::Again(t) {
                s.push(S::Continue(t));
            }
        } else if self.merge[t] {
            if next != Next::Block(t) {
                s.push(S::Break(t));
            }
        } else {
            s.extend(self.from(t, next));
        }
        s
    }
    fn own(&self, b: usize, next: Next) -> Vec<S> {
        let n = &self.g[b];
        let mut s = n.s.clone();
        match &n.to {
            Go::To(e) => s.extend(self.go(b, e, next)),
            Go::If(c, x, y) => {
                let (x, y) = (self.go(b, x, next), self.go(b, y, next));
                s.push(S::If(c.clone(), x, y));
            }
            Go::Switch(x, cases, d) => {
                let mut arms: Vec<(Vec<u32>, Edge)> = vec![];
                for (k, e) in cases {
                    if Some(e) == d.as_ref() {
                        continue;
                    }
                    match arms.iter_mut().find(|a| a.1 == *e) {
                        Some(a) => a.0.push(*k),
                        None => arms.push((vec![*k], e.clone())),
                    }
                }
                let arms = arms
                    .into_iter()
                    .map(|(k, e)| (k, self.go(b, &e, next)))
                    .collect();
                let d = match d {
                    Some(d) => self.go(b, d, next),
                    None => vec![S::Stop],
                };
                s.push(S::Match(x.clone(), arms, d));
            }
            Go::Ret(x) => {
                if x.is_some() || next != Next::End {
                    s.push(S::Return(x.clone()));
                }
            }
            Go::Stop => s.push(S::Stop),
        }
        s
    }
}

/// The nesting. A graph with a loop entered in two places has none.
pub fn nest(g: &[Node]) -> Result<Vec<S>, String> {
    let (idom, num) = dominators(g.len(), &|b| g[b].to.edges().iter().map(|e| e.to).collect());
    let live = |b: usize| num[b] != usize::MAX;
    let mut kids = vec![vec![]; g.len()];
    for b in 1..g.len() {
        if live(b) {
            kids[idom[b]].push(b);
        }
    }
    let (mut head, mut fwd) = (vec![false; g.len()], vec![0; g.len()]);
    for b in (0..g.len()).filter(|&b| live(b)) {
        for e in g[b].to.edges() {
            if num[e.to] <= num[b] {
                let mut x = b;
                while x != e.to && x != 0 {
                    x = idom[x];
                }
                if x != e.to {
                    return Err("a loop with two ways in".into());
                }
                head[e.to] = true;
            } else {
                fwd[e.to] += 1;
            }
        }
    }
    // A switch's cases that share a block come to it once.
    let mut merge: Vec<bool> = fwd.iter().map(|&n| n > 1).collect();
    for b in (0..g.len()).filter(|&b| live(b)) {
        if let Go::Switch(_, c, d) = &g[b].to {
            for t in g[b]
                .to
                .edges()
                .iter()
                .map(|e| e.to)
                .collect::<BTreeSet<_>>()
            {
                let es: BTreeSet<Vec<String>> = c
                    .iter()
                    .map(|c| &c.1)
                    .chain(d.as_ref())
                    .filter(|e| e.to == t)
                    .map(|e| e.set.iter().map(|s| format!("{s:?}")).collect())
                    .collect();
                let n = g[b].to.edges().iter().filter(|e| e.to == t).count();
                if fwd[t] == n && es.len() == 1 {
                    merge[t] = false;
                }
            }
        }
        // A bare return is written where it is taken.
        if g[b].s.is_empty()
            && matches!(&g[b].to, Go::Ret(x) if x.as_ref().is_none_or(|x| !calls(x)))
            && !head[b]
        {
            merge[b] = false;
        }
    }
    let n = Nest {
        g,
        num,
        kids,
        merge,
        head,
    };
    Ok(tidy(n.from(0, Next::End)))
}

/// Whether control never comes out of the end of `s`.
fn ends(s: &[S]) -> bool {
    match s.last() {
        Some(S::Return(_) | S::Break(_) | S::Continue(_) | S::Stop) => true,
        Some(S::If(_, a, b)) => ends(a) && ends(b) && !b.is_empty(),
        Some(S::Match(_, c, d)) => c.iter().all(|c| ends(&c.1)) && ends(d),
        // Round and round.
        Some(S::Loop(l, a)) => !uses_break(a, *l),
        _ => false,
    }
}

fn uses_label(s: &[S], l: usize) -> bool {
    s.iter().any(|s| match s {
        S::Break(x) | S::Continue(x) => *x == l,
        S::If(_, a, b) => uses_label(a, l) || uses_label(b, l),
        S::Loop(_, a) | S::Block(_, a) | S::While(_, _, a) | S::For(_, _, _, _, a) => {
            uses_label(a, l)
        }
        S::Match(_, c, d) => c.iter().any(|c| uses_label(&c.1, l)) || uses_label(d, l),
        _ => false,
    })
}

/// How often `s` jumps to `l`, and the same without its last jump.
fn relabel(s: &mut [S], from: usize, to: S) {
    for s in s {
        match s {
            S::Break(x) if *x == from => *s = to.clone(),
            S::If(_, a, b) => {
                relabel(a, from, to.clone());
                relabel(b, from, to.clone());
            }
            S::Loop(_, a) | S::Block(_, a) | S::While(_, _, a) | S::For(_, _, _, _, a) => {
                relabel(a, from, to.clone())
            }
            S::Match(_, c, d) => {
                c.iter_mut()
                    .for_each(|c| relabel(&mut c.1, from, to.clone()));
                relabel(d, from, to.clone());
            }
            _ => {}
        }
    }
}

fn tidy(s: Vec<S>) -> Vec<S> {
    let mut out: Vec<S> = vec![];
    for s in s {
        match s {
            S::Block(l, a) => {
                let mut a = tidy(a);
                if !uses_label(&a, l) {
                    out.extend(a);
                    continue;
                }
                // A block that is one loop: leaving it is leaving the loop.
                if let [S::Loop(m, _) | S::While(m, ..) | S::For(m, ..)] = a[..] {
                    relabel(&mut a, l, S::Break(m));
                    out.extend(a);
                    continue;
                }
                // `'l: { ..; if c { ..; break 'l } rest }`: an else.
                if let Some(b) = else_of(&a, l) {
                    out.extend(tidy(b));
                    continue;
                }
                out.push(S::Block(l, a));
            }
            S::If(c, a, b) => {
                let (a, b) = (tidy(a), tidy(b));
                if a.is_empty() && b.is_empty() {
                    if calls(&c) {
                        out.push(S::Do(c));
                    }
                } else if a.is_empty() {
                    out.push(S::If(not(c), b, vec![]));
                } else if ends(&a)
                    && !b.is_empty()
                    && !(ends(&b) && a.len() > b.len() && b.len() == 1)
                {
                    out.push(S::If(c, a, vec![]));
                    out.extend(b);
                } else if ends(&b) {
                    out.push(S::If(not(c), b, vec![]));
                    out.extend(a);
                } else {
                    out.push(S::If(c, a, b));
                }
            }
            S::Loop(l, a) => {
                let mut a = tidy(a);
                // Falling off the end goes round again.
                if a.last() == Some(&S::Continue(l)) {
                    a.pop();
                }
                out.push(S::Loop(l, a));
            }
            S::Match(x, c, d) => out.push(S::Match(
                x,
                c.into_iter().map(|c| (c.0, tidy(c.1))).collect(),
                tidy(d),
            )),
            s => out.push(s),
        }
    }
    out
}

/// A labelled block whose jumps out are all at the end of arms of its own
/// `if`s, without the label.
fn else_of(a: &[S], l: usize) -> Option<Vec<S>> {
    let i = a
        .iter()
        .position(|s| uses_label(std::slice::from_ref(s), l))?;
    if a.last() == Some(&S::Break(l)) && i == a.len() - 1 {
        return Some(a[..i].to_vec());
    }
    let S::If(c, x, y) = &a[i] else { return None };
    let rest = &a[i + 1..];
    if !y.is_empty() && !rest.is_empty() {
        return None;
    }
    let strip = |s: &[S]| -> Option<Vec<S>> {
        if s.last() == Some(&S::Break(l)) && !uses_label(&s[..s.len() - 1], l) {
            return Some(s[..s.len() - 1].to_vec());
        }
        None
    };
    let mut out = a[..i].to_vec();
    if let Some(x) = strip(x)
        && y.is_empty()
    {
        let rest = if uses_label(rest, l) {
            else_of(rest, l)?
        } else {
            rest.to_vec()
        };
        out.push(S::If(c.clone(), x, rest));
        return Some(out);
    }
    if rest.is_empty() {
        let part = |s: &[S]| {
            if uses_label(s, l) {
                else_of(s, l)
            } else {
                Some(s.to_vec())
            }
        };
        let (x, y) = (part(x)?, part(y)?);
        out.push(S::If(c.clone(), x, y));
        return Some(out);
    }
    None
}

/// `loop` as `while` and `for` where it is one. `total`: how often each
/// variable is read in the whole function.
pub fn loops(s: Vec<S>, vars: &[Local], total: &BTreeMap<Var, usize>) -> Vec<S> {
    let mut out: Vec<S> = vec![];
    for s in s {
        match s {
            S::Loop(l, a) => {
                let mut a = loops(a, vars, total);
                let mut after = vec![];
                // The last way out, if it leaves from inside: out behind it.
                if !uses_break(&a, l)
                    && let Some(i) = (0..a.len()).rev().find(|&i| matches!(&a[i], S::If(_, x, y) if y.is_empty() && ends(x) && !uses_label(x, l)))
                    && let S::If(_, x, _) = &mut a[i]
                {
                    after = std::mem::replace(x, vec![S::Break(l)]);
                }
                // `if c { continue } rest`, and the rest never comes back.
                if after.is_empty()
                    && !uses_break(&a, l)
                    && let Some(i) = a.iter().rposition(|s| matches!(s, S::If(_, x, y) if y.is_empty() && x.last() == Some(&S::Continue(l))))
                    && ends(&a[i + 1..])
                    && !uses_label(&a[i + 1..], l)
                {
                    after = a.split_off(i + 1);
                    let Some(S::If(c, mut x, _)) = a.pop() else {
                        unreachable!()
                    };
                    x.pop();
                    a.push(S::If(not(c), vec![S::Break(l)], vec![]));
                    a.extend(x);
                }
                bottom(&mut a, l, vars, total);
                // Tested at the top.
                if let Some(S::If(c, x, y)) = a.first()
                    && y.is_empty()
                    && x[..] == [S::Break(l)]
                {
                    let c = not(c.clone());
                    a.remove(0);
                    out.push(S::While(l, c, a));
                } else if let Some(S::If(c, x, y)) = a.last()
                    && y.is_empty()
                    && !has_continue(&a, l)
                    && x[..] == [S::Break(l)]
                    && first_holds(&out, &not(c.clone()))
                {
                    // Tested at the bottom, and the first test would pass.
                    let c = not(c.clone());
                    a.pop();
                    out.push(S::While(l, c, a));
                } else {
                    out.push(S::Loop(l, a));
                }
                let r = a_reads(&out);
                counted(&mut out, vars, &r, total);
                out.extend(after);
            }
            S::If(c, a, b) => {
                let (mut a, b) = (loops(a, vars, total), loops(b, vars, total));
                // `if n != 0 { i = 0; loop { ..; i += 1; if n <= i { break } } }`:
                // the loop's own test, made first, says the same.
                if b.is_empty()
                    && let Some(S::Loop(l, body)) = a.last()
                    && !has_continue(body, *l)
                    && let Some(S::If(t, x, y)) = body.last()
                    && y.is_empty()
                    && x[..] == [S::Break(*l)]
                    && a[..a.len() - 1].iter().all(|s| matches!(s, S::Set(..)))
                {
                    let l = *l;
                    let test = not(t.clone());
                    let mut first = test.clone();
                    let sets: Vec<(Var, X)> = a[..a.len() - 1]
                        .iter()
                        .filter_map(|s| {
                            if let S::Set(v, x) = s {
                                Some((*v, x.clone()))
                            } else {
                                None
                            }
                        })
                        .collect();
                    subst(&mut first, &|v| {
                        sets.iter().rev().find(|s| s.0 == v).map(|s| s.1.clone())
                    });
                    // Set even where the loop never runs: nobody else may ask.
                    let mut inside: BTreeMap<Var, usize> = BTreeMap::new();
                    walk_all(&a, &mut |x| {
                        if let K::Var(v) = x.k {
                            *inside.entry(v).or_default() += 1;
                        }
                    });
                    let own = |v: &Var| inside.get(v) == total.get(v);
                    let sets =
                        (sets.iter()).all(|s| !calls(&s.1) && !strays(&s.1, &c) && own(&s.0));
                    if sets && same_test(&c, &first) {
                        let Some(S::Loop(_, mut body)) = a.pop() else {
                            unreachable!()
                        };
                        body.pop();
                        out.extend(a);
                        out.push(S::While(l, test, body));
                        let r = a_reads(&out);
                        counted(&mut out, vars, &r, total);
                        continue;
                    }
                }
                a.shrink_to_fit();
                out.push(S::If(c, a, b));
            }
            S::Block(l, a) => out.push(S::Block(l, loops(a, vars, total))),
            S::While(l, c, a) => {
                out.push(S::While(l, c, loops(a, vars, total)));
                let r = a_reads(&out);
                counted(&mut out, vars, &r, total);
            }
            S::For(l, v, a, b, s) => out.push(S::For(l, v, a, b, loops(s, vars, total))),
            S::Match(x, c, d) => out.push(S::Match(
                x,
                c.into_iter()
                    .map(|c| (c.0, loops(c.1, vars, total)))
                    .collect(),
                loops(d, vars, total),
            )),
            s => out.push(s),
        }
    }
    out
}

fn a_reads(out: &[S]) -> BTreeMap<Var, usize> {
    let mut n = BTreeMap::new();
    if let Some(s) = out.last() {
        walk_all(std::slice::from_ref(s), &mut |x| {
            if let K::Var(v) = x.k {
                *n.entry(v).or_default() += 1;
            }
        });
    }
    n
}

fn uses_break(s: &[S], l: usize) -> bool {
    s.iter().any(|s| match s {
        S::Break(x) => *x == l,
        S::If(_, a, b) => uses_break(a, l) || uses_break(b, l),
        S::Loop(_, a) | S::Block(_, a) | S::While(_, _, a) | S::For(_, _, _, _, a) => {
            uses_break(a, l)
        }
        S::Match(_, c, d) => c.iter().any(|c| uses_break(&c.1, l)) || uses_break(d, l),
        _ => false,
    })
}

/// A loop's exit test brought to its end, where what follows it only steps
/// variables that nothing reads once the loop is left.
fn bottom(a: &mut Vec<S>, l: usize, _vars: &[Local], total: &BTreeMap<Var, usize>) {
    let Some(i) = a
        .iter()
        .rposition(|s| matches!(s, S::If(_, x, y) if y.is_empty() && x[..] == [S::Break(l)]))
    else {
        return;
    };
    if i + 1 == a.len() || i == 0 {
        return;
    }
    let S::If(c, ..) = &a[i] else { return };
    let mut inside: BTreeMap<Var, usize> = BTreeMap::new();
    walk_all(a, &mut |x| {
        if let K::Var(v) = x.k {
            *inside.entry(v).or_default() += 1;
        }
    });
    let steps = a[i + 1..]
        .iter()
        .all(|s| matches!(s, S::Set(v, _) if inside.get(v) == total.get(v)));
    let past = did_all(&a[i + 1..]).unwrap_or_default();
    let ok = steps
        && !past.contains(&Did::Act)
        && !past.contains(&Did::Look)
        && !past.contains(&Did::Ask)
        && passes(c, &past);
    if ok {
        let t = a.remove(i);
        a.push(t);
    }
}

/// Whether two tests are the same: `n != 0` and `0 < n`, for one.
fn same_test(a: &X, b: &X) -> bool {
    use crate::value::Rel;
    if a == b {
        return true;
    }
    let norm = |x: &X| -> Option<(X, bool)> {
        // (y, is it "not 0")
        match &x.k {
            K::Rel(Rel::Ne, p, q) if q.k == K::Int(0) => Some(((**p).clone(), true)),
            K::Rel(Rel::Ult | Rel::Slt, p, q) if p.k == K::Int(0) => {
                let mut y = &**q;
                let mut unsigned = !y.t.signed();
                while let K::Cast(z) = &y.k {
                    if z.t.signed() || z.t.bits() >= y.t.bits() {
                        break;
                    }
                    y = z;
                    unsigned = true;
                }
                unsigned.then(|| (y.clone(), true))
            }
            _ => None,
        }
    };
    let (Some(p), Some(q)) = (norm(a), norm(b)) else {
        return false;
    };
    p == q
}

fn has_continue(s: &[S], l: usize) -> bool {
    s.iter().any(|s| match s {
        S::Continue(x) => *x == l,
        S::If(_, a, b) => has_continue(a, l) || has_continue(b, l),
        S::Loop(_, a) | S::Block(_, a) | S::While(_, _, a) | S::For(_, _, _, _, a) => {
            has_continue(a, l)
        }
        S::Match(_, c, d) => c.iter().any(|c| has_continue(&c.1, l)) || has_continue(d, l),
        _ => false,
    })
}

/// Whether a loop's condition is sure to hold the first time: counters
/// compared with constants, from constants just before.
fn first_holds(before: &[S], c: &X) -> bool {
    let mut c = c.clone();
    subst(&mut c, &|v| start_of(before, v));
    matches!((&c.k, c.t), (K::Int(1), T::Bool))
}

fn start_of(before: &[S], v: Var) -> Option<X> {
    for s in before.iter().rev() {
        match s {
            S::Set(x, y) if *x == v => {
                return if let K::Int(_) = y.k {
                    Some(y.clone())
                } else {
                    None
                };
            }
            S::Set(..) | S::Store(..) | S::Do(_) => {}
            _ => return None,
        }
    }
    None
}

fn sets(s: &[S], v: Var) -> usize {
    s.iter()
        .map(|s| match s {
            S::Set(x, _) | S::Let(x, _) => (*x == v) as usize,
            S::If(_, a, b) => sets(a, v) + sets(b, v),
            S::Loop(_, a) | S::Block(_, a) | S::While(_, _, a) => sets(a, v),
            S::For(_, x, _, _, a) => (*x == v) as usize + sets(a, v),
            S::Match(_, c, d) => c.iter().map(|c| sets(&c.1, v)).sum::<usize>() + sets(d, v),
            _ => 0,
        })
        .sum()
}

/// `i = a; while i < b { ..; i += 1 }` as a `for`, at the end of `out`,
/// and a counter only the loop's test reads as a count.
fn counted(
    out: &mut Vec<S>,
    vars: &[Local],
    inside: &BTreeMap<Var, usize>,
    total: &BTreeMap<Var, usize>,
) {
    use crate::value::Rel;
    let Some(S::While(l, c, body)) = out.last() else {
        return;
    };
    let K::Rel(r, a, b) = &c.k else { return };
    let var = |x: &X| if let K::Var(v) = x.k { Some(v) } else { None };
    // `n > i` is `i < n`; a countdown has its variable on the right.
    let (v, up) = match (var(a), var(b)) {
        (Some(v), _) if sets(body, v) == 1 => (v, true),
        (_, Some(v)) if sets(body, v) == 1 => (v, false),
        _ => return,
    };
    if matches!(vars[v].t, T::Ptr(_)) || has_continue(body, *l) || inside.get(&v) != total.get(&v) {
        return;
    }
    // Its step, last but for others'.
    let Some(at) = body
        .iter()
        .position(|s| matches!(s, S::Set(x, _) if *x == v))
    else {
        return;
    };
    let S::Set(
        _,
        X {
            k: K::Bin(Bin::Add | Bin::Sub, p, q),
            t,
        },
    ) = &body[at]
    else {
        return;
    };
    let S::Set(
        _,
        X {
            k: K::Bin(op, ..), ..
        },
    ) = &body[at]
    else {
        return;
    };
    let K::Int(d) = q.k else { return };
    let d = if *op == Bin::Sub {
        t.wrap(d.wrapping_neg())
    } else {
        d
    };
    if p.k != K::Var(v)
        || !body[at + 1..]
            .iter()
            .all(|s| matches!(s, S::Set(_, x) if !reads(x, v)))
    {
        return;
    }
    let n = out.len();
    let Some(i) = (0..n - 1)
        .rev()
        .take_while(|&i| matches!(&out[i], S::Set(..) | S::Store(..) | S::Do(_)))
        .find(|&i| matches!(&out[i], S::Set(x, _) if *x == v))
    else {
        return;
    };
    if out[i + 1..n - 1].iter().any(|s| mentions(s, v)) {
        return;
    }
    let S::Set(_, start) = &out[i] else { return };
    if !did_all(&out[i + 1..n - 1]).is_some_and(|past| passes(start, &past)) {
        return;
    }
    let start = start.clone();
    let t = vars[v].t.clone();
    let fixed = |x: &X| {
        let mut ok = true;
        walk(x, &mut |x| match &x.k {
            K::Var(w) => ok &= sets(body, *w) == 0,
            K::Read(_) | K::Call(..) => ok = false,
            _ => {}
        });
        ok
    };
    let (from, to) = if up && d == 1 && matches!(r, Rel::Ult | Rel::Slt | Rel::Ule | Rel::Sle) {
        if !fixed(b) || !matches!(start.k, K::Int(_) | K::Var(_)) || calls(&start) {
            return;
        }
        let end = match (r, &b.k) {
            (Rel::Ult | Rel::Slt, _) => (**b).clone(),
            (_, K::Int(k)) => X {
                k: K::Int(k.wrapping_add(1)),
                t: b.t.clone(),
            },
            _ => return,
        };
        (start, end)
    } else if !up
        && t.wrap(d) == t.wrap(u32::MAX)
        && matches!(r, Rel::Ule | Rel::Sle | Rel::Ult | Rel::Slt)
    {
        // Down to a constant, and nothing else reads it.
        let (K::Int(lo), K::Int(hi)) = (&a.k, &start.k) else {
            return;
        };
        let mut n = 0;
        walk_all(&body[..at], &mut |x| n += (x.k == K::Var(v)) as usize);
        let times =
            (*hi as i32 as i64) - (*lo as i32 as i64) + matches!(r, Rel::Ule | Rel::Sle) as i64;
        if n > 0 || times <= 0 || !t.signed() {
            return;
        }
        let k = |c: u32| X {
            k: K::Int(c),
            t: t.clone(),
        };
        (k(0), k(times as u32))
    } else {
        return;
    };
    let Some(S::While(l, _, mut body)) = out.pop() else {
        return;
    };
    body.remove(at);
    out.remove(i);
    out.push(S::For(l, v, from, to, body));
}

/// A `for` whose counter something reads afterwards goes back to a `while`.
fn unfor(s: Vec<S>, vars: &[Local], all: &dyn Fn(Var) -> (usize, usize)) -> Vec<S> {
    s.into_iter()
        .flat_map(|s| match s {
            S::For(l, v, a, b, body) => {
                let body = unfor(body, vars, all);
                let mut inside = 0;
                walk_all(&body, &mut |x| inside += (x.k == K::Var(v)) as usize);
                let (reads, writes) = all(v);
                if reads > inside || writes > 1 {
                    let t = vars[v].t.clone();
                    let i = X {
                        k: K::Var(v),
                        t: t.clone(),
                    };
                    let r = if t.signed() {
                        crate::value::Rel::Slt
                    } else {
                        crate::value::Rel::Ult
                    };
                    let one = X {
                        k: K::Int(1),
                        t: t.clone(),
                    };
                    let mut body = body;
                    body.push(S::Set(
                        v,
                        X {
                            k: K::Bin(Bin::Add, Box::new(i.clone()), Box::new(one)),
                            t,
                        },
                    ));
                    return vec![
                        S::Set(v, a),
                        S::While(
                            l,
                            X {
                                k: K::Rel(r, Box::new(i), Box::new(b)),
                                t: T::Bool,
                            },
                            body,
                        ),
                    ];
                }
                vec![S::For(l, v, a, b, body)]
            }
            S::If(c, a, b) => vec![S::If(c, unfor(a, vars, all), unfor(b, vars, all))],
            S::Loop(l, a) => vec![S::Loop(l, unfor(a, vars, all))],
            S::Block(l, a) => vec![S::Block(l, unfor(a, vars, all))],
            S::While(l, c, a) => vec![S::While(l, c, unfor(a, vars, all))],
            S::Match(x, c, d) => vec![S::Match(
                x,
                c.into_iter()
                    .map(|c| (c.0, unfor(c.1, vars, all)))
                    .collect(),
                unfor(d, vars, all),
            )],
            s => vec![s],
        })
        .collect()
}

/// Fresh variables for the copies that needed one, and the counts of each
/// variable's reads and writes.
fn freshen(s: &mut [S], vars: &mut Vec<Local>) {
    fn fix(x: &mut X, map: &BTreeMap<Var, Var>) {
        if let K::Var(v) = &mut x.k {
            if let Some(n) = map.get(v) {
                *v = *n;
            }
            return;
        }
        each_mut(x, &mut |x| fix(x, map));
    }
    let mut map = BTreeMap::new();
    fn go(s: &mut [S], vars: &mut Vec<Local>, map: &mut BTreeMap<Var, Var>) {
        for s in s {
            match s {
                S::Let(v, x) => {
                    if *v > usize::MAX / 2 {
                        vars.push(Local {
                            name: String::new(),
                            t: x.t.clone(),
                            param: None,
                            from: vec![],
                            origins: vec![],
                        });
                        map.insert(*v, vars.len() - 1);
                        *v = vars.len() - 1;
                    }
                    fix(x, map);
                }
                S::Set(_, x) => fix(x, map),
                S::If(_, a, b) => {
                    go(a, vars, map);
                    go(b, vars, map);
                }
                S::Loop(_, a) | S::Block(_, a) | S::While(_, _, a) | S::For(_, _, _, _, a) => {
                    go(a, vars, map)
                }
                S::Match(_, c, d) => {
                    c.iter_mut().for_each(|c| go(&mut c.1, vars, map));
                    go(d, vars, map);
                }
                _ => {}
            }
        }
    }
    go(s, vars, &mut map);
}

/// Jumps that go where control goes anyway, and the labels nothing needs.
fn polish(s: Vec<S>) -> Vec<S> {
    let mut out = vec![];
    for s in s {
        match s {
            S::Block(l, a) => {
                let mut a = polish(a);
                untail(&mut a, l);
                if uses_label(&a, l) {
                    out.push(S::Block(l, a))
                } else {
                    out.extend(a)
                }
            }
            S::Loop(l, a) => {
                let mut a = polish(a);
                round(&mut a, l);
                out.push(S::Loop(l, a));
            }
            S::While(l, c, a) => {
                let mut a = polish(a);
                round(&mut a, l);
                out.push(S::While(l, c, a));
            }
            S::For(l, v, x, y, a) => {
                let mut a = polish(a);
                round(&mut a, l);
                out.push(S::For(l, v, x, y, a));
            }
            S::If(c, a, b) => {
                let (a, b) = (polish(a), polish(b));
                match (a.is_empty(), b.is_empty()) {
                    (true, true) if !calls(&c) => {}
                    (true, true) => out.push(S::Do(c)),
                    (true, false) => out.push(S::If(not(c), b, vec![])),
                    _ => out.push(S::If(c, a, b)),
                }
            }
            S::Match(x, c, d) => out.push(S::Match(
                x,
                c.into_iter().map(|c| (c.0, polish(c.1))).collect(),
                polish(d),
            )),
            s => out.push(s),
        }
    }
    // What follows a jump is never reached.
    if let Some(i) = out
        .iter()
        .position(|s| matches!(s, S::Break(_) | S::Continue(_) | S::Return(_) | S::Stop))
    {
        out.truncate(i + 1);
    }
    out
}

/// Drop `break 'l` where the block ends anyway.
fn untail(a: &mut Vec<S>, l: usize) {
    if a.last() == Some(&S::Break(l)) {
        a.pop();
    }
    // `if c { ..; break 'l } rest`: an else.
    if let Some(i) = a
        .iter()
        .position(|s| matches!(s, S::If(_, x, y) if y.is_empty() && x.last() == Some(&S::Break(l))))
        && i + 1 < a.len()
        && !uses_label(&a[..i], l)
    {
        let rest = a.split_off(i + 1);
        if let Some(S::If(_, x, y)) = a.last_mut() {
            x.pop();
            *y = rest;
        }
    }
    match a.last_mut() {
        Some(S::If(c, x, y)) => {
            untail(x, l);
            untail(y, l);
            if x.is_empty() && !y.is_empty() {
                let c2 = not(c.clone());
                let y = std::mem::take(y);
                *a.last_mut().unwrap() = S::If(c2, y, vec![]);
            }
        }
        Some(S::Match(_, c, d)) => {
            c.iter_mut().for_each(|c| untail(&mut c.1, l));
            untail(d, l);
        }
        Some(S::Block(_, x)) => untail(x, l),
        // Out of a loop that is last is out of the block.
        Some(S::Loop(m, x) | S::While(m, _, x) | S::For(m, _, _, _, x)) => {
            let m = *m;
            relabel(x, l, S::Break(m));
        }
        _ => {}
    }
}

/// `continue` where the loop's body ends anyway.
fn round(a: &mut Vec<S>, l: usize) {
    if a.last() == Some(&S::Continue(l)) {
        a.pop();
    }
    // `if c { continue } leave`: leave if not.
    if a.len() >= 2
        && ends(&a[a.len() - 1..])
        && matches!(&a[a.len() - 2], S::If(_, x, y) if y.is_empty() && x[..] == [S::Continue(l)])
    {
        let last = a.pop().unwrap();
        let Some(S::If(c, ..)) = a.pop() else {
            unreachable!()
        };
        a.push(S::If(not(c), vec![last], vec![]));
    }
    // `if c { continue } rest`: an if around the rest.
    if let Some(i) = a
        .iter()
        .position(|s| matches!(s, S::If(_, x, y) if y.is_empty() && x[..] == [S::Continue(l)]))
        && i + 1 < a.len()
        && a.len() - i < 4
    {
        let mut rest = a.split_off(i + 1);
        round(&mut rest, l);
        let Some(S::If(c, ..)) = a.pop() else {
            unreachable!()
        };
        a.push(S::If(not(c), rest, vec![]));
    }
    match a.last_mut() {
        Some(S::If(_, x, y)) => {
            round(x, l);
            round(y, l);
        }
        Some(S::Match(_, c, d)) => {
            c.iter_mut().for_each(|c| round(&mut c.1, l));
            round(d, l);
        }
        _ => {}
    }
}

pub fn finish(p: &mut Prog) {
    freshen(&mut p.body, &mut p.vars);
    let body = std::mem::take(&mut p.body);
    let mut n: BTreeMap<Var, usize> = BTreeMap::new();
    walk_all(&body, &mut |x| {
        if let K::Var(v) = x.k {
            *n.entry(v).or_default() += 1;
        }
    });
    let mut body = polish(body);
    for _ in 0..3 {
        body = polish(loops(body, &p.vars, &n));
    }
    let mut n: BTreeMap<Var, usize> = BTreeMap::new();
    walk_all(&body, &mut |x| {
        if let K::Var(v) = x.k {
            *n.entry(v).or_default() += 1;
        }
    });
    let writes = |v: Var| sets(&body, v);
    let w: BTreeMap<Var, usize> = (0..p.vars.len()).map(|v| (v, writes(v))).collect();
    let body = unfor(body, &p.vars, &|v| (n.get(&v).copied().unwrap_or(0), w[&v]));
    p.body = body;
    change(&mut p.body, &mut sums);
    declare(p);
}

/// Whether the compiler can see `v` set before each read, as Rust asks of a
/// `let v;`. `set`: whether it is on entry; `None` back: never comes out.
fn surely(
    s: &[S],
    v: Var,
    mut set: bool,
    out: &mut BTreeMap<usize, bool>,
    bad: &mut bool,
) -> Option<bool> {
    let read = |x: &X, set: bool, bad: &mut bool| *bad |= !set && reads(x, v);
    for s in s {
        match s {
            S::Let(x, y) | S::Set(x, y) => {
                read(y, set, bad);
                set |= *x == v;
            }
            S::Do(x) => read(x, set, bad),
            S::Store(p, x) => {
                read(x, set, bad);
                walk_place(p, &mut |x| *bad |= !set && x.k == K::Var(v));
            }
            S::Decl(_) => {}
            S::If(c, a, b) => {
                read(c, set, bad);
                match (surely(a, v, set, out, bad), surely(b, v, set, out, bad)) {
                    (None, None) => return None,
                    (Some(x), None) | (None, Some(x)) => set = x,
                    (Some(x), Some(y)) => set = x && y,
                }
            }
            S::Loop(l, a) => {
                surely(a, v, set, out, bad);
                set = out.remove(l)?;
            }
            S::While(l, c, a) => {
                read(c, set, bad);
                surely(a, v, set, out, bad);
                out.remove(l);
            }
            S::For(l, _, x, y, a) => {
                read(x, set, bad);
                read(y, set, bad);
                surely(a, v, set, out, bad);
                out.remove(l);
            }
            S::Match(x, c, d) => {
                read(x, set, bad);
                let mut all: Option<bool> = None;
                for a in c.iter().map(|c| &c.1).chain([d]) {
                    if let Some(x) = surely(a, v, set, out, bad) {
                        all = Some(all.unwrap_or(true) && x);
                    }
                }
                set = all?;
            }
            S::Block(l, a) => {
                let x = surely(a, v, set, out, bad);
                set = match (x, out.remove(l)) {
                    (None, None) => return None,
                    (Some(x), None) | (None, Some(x)) => x,
                    (Some(x), Some(y)) => x && y,
                };
            }
            S::Break(l) => {
                let e = out.entry(*l).or_insert(true);
                *e &= set;
                return None;
            }
            S::Continue(_) | S::Stop => return None,
            S::Return(x) => {
                if let Some(x) = x {
                    read(x, set, bad);
                }
                return None;
            }
        }
    }
    Some(set)
}

fn mentions(s: &S, v: Var) -> bool {
    let one = std::slice::from_ref(s);
    let mut r = sets(one, v) > 0;
    walk_all(one, &mut |x| r |= x.k == K::Var(v));
    r
}

/// Each variable's `let`: at its first assignment where everything after
/// is under it, else a declaration in front of the first statement that has
/// it, in the innermost list that holds them all.
fn declare(p: &mut Prog) {
    for v in 0..p.vars.len() {
        if p.vars[v].param.is_none() {
            place_let(&mut p.body, v, &p.vars[v].t.clone());
        }
    }
}

fn place_let(list: &mut Vec<S>, v: Var, t: &T) {
    let at: Vec<usize> = (0..list.len()).filter(|&i| mentions(&list[i], v)).collect();
    let Some(&first) = at.first() else { return };
    if let S::Set(x, y) = &list[first]
        && *x == v
        && !reads(y, v)
    {
        list[first] = S::Let(v, y.clone());
        return;
    }
    if at.len() == 1 {
        // All inside one statement: where it has one list that holds all.
        let inner: Option<&mut Vec<S>> = match &mut list[first] {
            S::For(_, x, ..) if *x == v => return,
            S::If(c, a, b) if !reads(c, v) => match (
                a.iter().any(|s| mentions(s, v)),
                b.iter().any(|s| mentions(s, v)),
            ) {
                (true, false) => Some(a),
                (false, true) => Some(b),
                _ => None,
            },
            S::Block(_, a) => Some(a),
            S::Match(x, c, d) if !reads(x, v) => {
                let mut w: Vec<&mut Vec<S>> = c
                    .iter_mut()
                    .map(|c| &mut c.1)
                    .chain([d])
                    .filter(|a| a.iter().any(|s| mentions(s, v)))
                    .collect();
                if w.len() == 1 { w.pop() } else { None }
            }
            // A loop's body, if each round sets it before reading it.
            S::Loop(_, a) => fresh(a, v).then_some(a),
            S::While(_, c, a) if !reads(c, v) => fresh(a, v).then_some(a),
            S::For(_, _, x, y, a) if !reads(x, v) && !reads(y, v) => fresh(a, v).then_some(a),
            _ => None,
        };
        if let Some(a) = inner {
            return place_let(a, v, t);
        }
    }
    let mut bad = false;
    surely(&list[first..], v, false, &mut BTreeMap::new(), &mut bad);
    let s = if bad {
        S::Let(
            v,
            X {
                k: K::Unset,
                t: t.clone(),
            },
        )
    } else {
        S::Decl(v)
    };
    list.insert(first, s);
}

/// Whether a list sets `v` before anything in it reads it.
fn fresh(a: &[S], v: Var) -> bool {
    for s in a {
        match s {
            S::Set(x, y) if *x == v => return !reads(y, v),
            S::If(c, x, y) if !reads(c, v) => {
                let (p, q) = (
                    x.iter().any(|s| mentions(s, v)),
                    y.iter().any(|s| mentions(s, v)),
                );
                if p || q {
                    let later = a
                        .iter()
                        .skip_while(|t| !std::ptr::eq(*t, s))
                        .skip(1)
                        .any(|s| mentions(s, v));
                    if !later && (!p || fresh(x, v)) && (!q || fresh(y, v)) {
                        return true;
                    }
                    // Set on both ways, or all its uses on one.
                    let all = |l: &[S], has: bool| has && fresh(l, v) || !has && ends(l);
                    if all(x, p) && all(y, q) {
                        return true;
                    }
                    return false;
                }
            }
            S::For(_, x, ..) if *x == v => return true,
            S::Loop(_, x) | S::Block(_, x) if mentions(s, v) => {
                // Later readers could miss it: a jump out may skip the set.
                let later = a
                    .iter()
                    .skip_while(|t| !std::ptr::eq(*t, s))
                    .skip(1)
                    .any(|s| mentions(s, v));
                return !later && fresh(x, v);
            }
            s if mentions(s, v) => return false,
            _ => {}
        }
    }
    false
}

/// What is made of numbers alone is a number: written out it could be one
/// too large for its type.
fn sums(x: &mut X) {
    each_mut(x, &mut sums);
    if let K::Bin(o, a, b) = &x.k
        && let (K::Int(a), K::Int(b)) = (&a.k, &b.k)
        && ring(*o)
        && x.t.is_int()
        && let Some(c) = eval_bin(*o, *a, *b)
    {
        x.k = K::Int(x.t.wrap(c));
    }
}

/// Every expression in `s`, to change.
pub fn change(s: &mut [S], f: &mut dyn FnMut(&mut X)) {
    for s in s {
        match s {
            S::Let(_, x) | S::Set(_, x) | S::Do(x) | S::Return(Some(x)) => f(x),
            S::Store(p, x) => {
                let mut r = X {
                    k: K::Read(Box::new(p.clone())),
                    t: T::U32,
                };
                each_mut(&mut r, f);
                if let K::Read(q) = r.k {
                    *p = *q;
                }
                f(x);
            }
            S::If(c, a, b) => {
                f(c);
                change(a, f);
                change(b, f);
            }
            S::Loop(_, a) | S::Block(_, a) => change(a, f),
            S::While(_, c, a) => {
                f(c);
                change(a, f);
            }
            S::For(_, _, x, y, a) => {
                f(x);
                f(y);
                change(a, f);
            }
            S::Match(x, c, d) => {
                f(x);
                c.iter_mut().for_each(|c| change(&mut c.1, f));
                change(d, f);
            }
            _ => {}
        }
    }
}
