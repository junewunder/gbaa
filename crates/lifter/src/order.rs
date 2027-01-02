//! Whether a program calls and loads as its code does. What a call gives and
//! does is its own affair, and a device sees every load, and when, and most
//! pointers could be to one for all that is known. What may follow what is
//! asked, not what some runs do: each pair of these that the program can do
//! one after the other, the code can too, and the other way round. Nor is any
//! done twice where the code goes round no loop in between. Of the other loads
//! only this, that no other call comes before one than in the code.

use crate::facts::Spot;
use crate::game::Game;
use crate::tree::{Callee, K, Maker, Place, Prog, Root, S, Step, Var, X};
use crate::value::{Fun, Op, Rel, Term, To, V};
use codegen::types::Ty;
use std::collections::{BTreeMap, BTreeSet};

/// The start and the end of the function.
const START: V = V::MAX - 1;
const END: V = V::MAX;

type Pairs = BTreeSet<(V, V)>;

/// What may have been done last; nothing: nobody comes here.
#[derive(Clone, Debug, Default, PartialEq)]
struct Last {
    /// The last call, or load that a device may see.
    all: BTreeSet<V>,
    calls: BTreeSet<V>,
    /// What may have been done, in this round of the loops it is in, each with
    /// how many loops it was in there, at most.
    round: BTreeMap<V, usize>,
    /// The same of earlier rounds, by the loop that went round since.
    past: BTreeMap<(usize, V), usize>,
}

impl Last {
    fn none(&self) -> bool {
        self.all.is_empty()
    }

    fn or(mut self, other: Last) -> Last {
        self.all.extend(other.all);
        self.calls.extend(other.calls);
        self.did(other.round);
        self.past.extend(other.past);
        self
    }

    fn did(&mut self, more: BTreeMap<V, usize>) {
        for (e, deep) in more {
            let had = self.round.entry(e).or_default();
            *had = deep.max(*had);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Call,
    /// A load that a device may see.
    Ask,
    Load,
}

/// Whether a device may see a load, for all that is known.
pub enum Asks {
    No,
    Yes,
    /// Only where what is said of these isn't so.
    Unless(BTreeSet<Spot>),
}

/// What a program does in another order than its code, or not as often, for
/// all that is known.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moved {
    /// Calls.
    pub calls: bool,
    /// Loads past a call, which may change what is there.
    pub past: bool,
    /// Loads through some pointer, or as much at once from there.
    pub loads: bool,
    /// Or those, if not all of these are in memory as is said.
    pub unless: BTreeSet<Spot>,
}

/// What may come right after what.
#[derive(Default)]
struct Pass {
    all: Pairs,
    /// Where it stops for what can't be, which nobody has to write.
    stops: Pairs,
    /// Each load and the calls that may be the last before it.
    loads: Pairs,
    /// What may be done twice in one round of the loops it is in.
    twice: BTreeSet<V>,
    /// What each load is of, in a tree.
    of: Vec<(V, Ty)>,
}

/// That of a function's code.
pub struct Order<'a> {
    w: &'a Game,
    f: &'a Fun,
    /// The loads that a device may see.
    pub asked: BTreeSet<V>,
    /// Those that one only may if what is said of something isn't so.
    unless: BTreeMap<V, BTreeSet<Spot>>,
    /// How many loops each call and load is in.
    deep: BTreeMap<V, usize>,
    code: Pass,
}

impl<'a> Order<'a> {
    pub fn of(w: &'a Game, f: &'a Fun) -> Order<'a> {
        let maybe = crate::simp::maybe_bits(f, &|f, v| w.narrow(f, v));
        let m = Maker::new(w, f, maybe);
        let (mut asked, mut unless) = (BTreeSet::new(), BTreeMap::new());
        for e in 0..f.ops.len() {
            match m.asks(e) {
                Asks::No => {}
                Asks::Yes => _ = asked.insert(e),
                Asks::Unless(by) => _ = unless.insert(e, by),
            }
        }
        Order {
            code: Pass::code(f, &asked),
            deep: deep(f),
            w,
            f,
            asked,
            unless,
        }
    }

    /// What `p` does too late for the code, or not where the code does it:
    /// nothing in `known`, which is done where the code does it.
    pub fn late(&self, p: &Prog, known: &BTreeSet<V>) -> Option<BTreeSet<V>> {
        let (t, code) = (self.tree(p, &self.asked, false), &self.code);
        let early = |v: V| if v == START { 0 } else { v + 1 };
        let new = |v: &V| *v < START && !known.contains(v);
        let other = t.all.difference(&code.all);
        let other = other.filter(|p| !code.stops.contains(p));
        let mut other: Vec<(V, V)> = other.copied().collect();
        other.sort_by_key(|&(u, _)| early(u));
        let due = |&(u, v): &(V, V)| {
            let next = code.all.range((u, 0)..=(u, END)).map(|p| p.1);
            next.filter(|d| new(d) && *d != v).collect::<BTreeSet<V>>()
        };
        let past = t.loads.difference(&code.loads).map(|&(c, l)| {
            let before = code.loads.iter().filter(|p| p.1 == l).map(|p| p.0);
            let after = before.filter(|&b| early(b) > early(c));
            let calls: BTreeSet<V> = after.filter(new).collect();
            match calls.is_empty() {
                true => BTreeSet::from([l]).into_iter().filter(new).collect(),
                false => calls,
            }
        });
        let loose = self.tree(p, &self.asked, true);
        let gone = code.all.difference(&loose.all);
        let gone = gone.map(|&(_, v)| BTreeSet::from([v]).into_iter().filter(new).collect());
        let twice = t.twice.iter().filter(|v| new(v)).copied().collect();
        let mut late = other.iter().map(due).chain(past).chain(gone).chain([twice]);
        late.find(|d| !d.is_empty())
    }

    /// What `p` does otherwise than the code.
    pub fn moved(&self, p: &Prog) -> Moved {
        let none = BTreeSet::new();
        let all = self.asked.iter().chain(self.unless.keys());
        let all: BTreeSet<V> = all.copied().collect();
        // Each pair that only one of them has.
        let other = |asked: &BTreeSet<V>| {
            let code = Pass::code(self.f, asked);
            let (t, loose) = (self.tree(p, asked, false), self.tree(p, asked, true));
            let more = t.all.difference(&code.all);
            let more = more.filter(|p| !code.stops.contains(p));
            let mut other: Pairs = more.copied().collect();
            other.extend(code.all.difference(&loose.all));
            other.extend(t.twice.iter().map(|&v| (v, v)));
            (other, t.loads.difference(&code.loads).next().is_some())
        };
        let (calls, past) = other(&none);
        let mut m = Moved {
            calls: !calls.is_empty(),
            past,
            ..Moved::default()
        };
        let wide = self.tree(p, &none, false).of.into_iter();
        let wide: BTreeSet<V> = wide
            .filter(|(e, t)| self.other_size(*e, t))
            .map(|x| x.0)
            .collect();
        m.loads = !m.calls && (!other(&self.asked).0.is_empty() || !wide.is_disjoint(&self.asked));
        if !m.calls && !m.loads {
            let mut pairs = other(&all).0;
            pairs.extend(wide.iter().filter(|e| all.contains(e)).map(|&e| (e, e)));
            let of = pairs.iter().flat_map(|p| [p.0, p.1]);
            m.unless = of
                .filter_map(|v| self.unless.get(&v))
                .flatten()
                .cloned()
                .collect();
            if !pairs.is_empty() && m.unless.is_empty() {
                m.unless = self.unless.values().flatten().cloned().collect();
            }
        }
        m
    }
}

/// How many loops of `f` each of its calls and loads is in.
fn deep(f: &Fun) -> BTreeMap<V, usize> {
    let to = |b: usize| f.blocks[b].term.succs();
    let mut from = vec![vec![]; f.blocks.len()];
    for b in 0..f.blocks.len() {
        to(b).into_iter().for_each(|t| from[t].push(b));
    }
    let all: BTreeSet<usize> = f.live_blocks().collect();
    let rings = crate::shape::rings(&all, &|b| to(b), &from);
    let in_it = |b: usize| rings.iter().filter(|r| r.0.contains(&b)).count();
    let of = |b: usize| f.blocks[b].effs.iter().map(move |&e| (e, in_it(b)));
    all.iter()
        .flat_map(|&b| of(b).collect::<Vec<_>>())
        .collect()
}

impl Order<'_> {
    /// That of `p`. `loose`: with the ways that what its variables hold keeps
    /// it from going.
    fn tree(&self, p: &Prog, asked: &BTreeSet<V>, loose: bool) -> Pass {
        let mut t = Tree {
            asked,
            loose,
            code: &self.deep,
            deep: 0,
            loops: vec![],
            ahead: &p.ahead,
            order: Pass::default(),
            left: BTreeMap::new(),
            again: BTreeMap::new(),
            known: BTreeMap::new(),
            met: BTreeSet::new(),
        };
        let on = t.list(&p.body, start());
        t.order.end(&on);
        t.order
    }

    /// Whether a `t` is more or less at once than the load `e` is of.
    fn other_size(&self, e: V, t: &Ty) -> bool {
        matches!(self.f.ops[e], Op::Load(w, _) if w.bytes() != self.w.size(t))
    }
}

impl Moved {
    pub fn any(&self) -> bool {
        *self != Moved::default()
    }
}

impl Pass {
    /// That of the code of `f`, of whose loads a device may see those `asked`.
    fn code(f: &Fun, asked: &BTreeSet<V>) -> Pass {
        let kind = |e: V| match f.ops[e] {
            Op::Call(..) => Some(Kind::Call),
            Op::Load(..) if asked.contains(&e) => Some(Kind::Ask),
            Op::Load(..) => Some(Kind::Load),
            _ => None,
        };
        let mut out = Pass::default();
        let mut to: BTreeMap<usize, Last> = BTreeMap::from([(0, start())]);
        let mut work = BTreeSet::from([0]);
        while let Some(b) = work.pop_first() {
            let mut last = to[&b].clone();
            let waits = |e: &V| matches!(f.ops[*e], Op::Call(To::Wait(..), _));
            if f.blocks[b].term == Term::Stop && f.blocks[b].effs.iter().all(waits) {
                // Time passes, if at all, on the way to where nobody gets.
                let mut last = last.all;
                for &e in f.blocks[b].effs.iter().chain([&END]) {
                    out.stops.extend(last.iter().map(|&l| (l, e)));
                    last = BTreeSet::from([e]);
                }
                continue;
            }
            for &e in &f.blocks[b].effs {
                if let Some(kind) = kind(e) {
                    last = out.then(last, e, kind, 0);
                }
            }
            match &f.blocks[b].term {
                Term::Ret(_) | Term::Leave(..) => out.end(&last),
                t => {
                    if matches!(t, Term::Switch(_, _, None) | Term::Stop) {
                        out.stops.extend(last.all.iter().map(|&l| (l, END)));
                    }
                    for s in t.succs() {
                        let had = to.entry(s).or_default();
                        let now = had.clone().or(last.clone());
                        if *had != now {
                            *had = now;
                            work.insert(s);
                        }
                    }
                }
            }
        }
        out
    }

    fn then(&mut self, last: Last, e: V, kind: Kind, deep: usize) -> Last {
        let one = BTreeSet::from([e]);
        if last.none() {
            return last;
        }
        if kind == Kind::Load {
            self.loads.extend(last.calls.iter().map(|&c| (c, e)));
            return last;
        }
        self.all.extend(last.all.iter().map(|&l| (l, e)));
        let mut round = last.round;
        if round.insert(e, deep).is_some() {
            self.twice.insert(e);
        }
        Last {
            calls: match kind {
                Kind::Call => one.clone(),
                _ => last.calls,
            },
            all: one,
            round,
            past: last.past,
        }
    }

    fn end(&mut self, last: &Last) {
        self.all.extend(last.all.iter().map(|&l| (l, END)));
    }
}

fn start() -> Last {
    let one = BTreeSet::from([START]);
    Last {
        all: one.clone(),
        calls: one,
        round: BTreeMap::new(),
        past: BTreeMap::new(),
    }
}

struct Tree<'a> {
    asked: &'a BTreeSet<V>,
    loose: bool,
    /// How many loops each call and load is in, in the code, and how many
    /// this is in here.
    code: &'a BTreeMap<V, usize>,
    deep: usize,
    /// The loops this is in.
    loops: Vec<usize>,
    /// What the printer wrote once more in front of its loop.
    ahead: &'a BTreeSet<V>,
    order: Pass,
    /// What may have been the last where each loop or block is left or gone
    /// round again.
    left: BTreeMap<usize, Last>,
    again: BTreeMap<usize, Last>,
    /// What variables surely hold here: as far as from one statement to those
    /// after it.
    known: BTreeMap<Var, u32>,
    /// All that was done so far, in any way through it.
    met: BTreeSet<V>,
}

impl Tree<'_> {
    fn list(&mut self, s: &[S], mut last: Last) -> Last {
        for s in s {
            if last.none() {
                break;
            }
            last = self.one(s, last);
        }
        last
    }

    fn one(&mut self, s: &S, last: Last) -> Last {
        match s {
            S::Do(x) => self.x(x, last),
            S::Let(v, x) | S::Set(v, x) => {
                match x.k {
                    K::Int(c) => self.known.insert(*v, c),
                    _ => self.known.remove(v),
                };
                self.x(x, last)
            }
            S::Decl(_) => last,
            S::Store(p, x) => {
                // Which of the two is first is nothing to rely on.
                let one = self.x(x, last.clone());
                let one = self.place(p, one);
                let other = self.at(p, last);
                let other = self.x(x, other);
                one.or(self.load(p, other))
            }
            S::If(c, a, b) => {
                let (yes, no) = self.test(c, last);
                let a = self.inside(a, yes);
                a.or(self.inside(b, no))
            }
            S::Match(x, all, other) => {
                let last = self.x(x, last);
                let all = all.iter().map(|c| &c.1).chain([other]);
                all.fold(Last::default(), |to, a| to.or(self.inside(a, last.clone())))
            }
            S::Block(l, a) => {
                let on = self.inside(a, last);
                let left = self.left.remove(l).unwrap_or_default();
                on.or(self.out(left))
            }
            S::Loop(l, a) => self.round(*l, None, a, last),
            S::While(l, c, a) => self.round(*l, Some(c), a, last),
            S::For(l, _, from, to, a) => {
                let last = self.x(from, last);
                let last = self.x(to, last);
                let starts = match (&from.k, &to.k) {
                    (K::Int(a), K::Int(b)) if !self.loose => *b <= i32::MAX as u32 && a < b,
                    _ => false,
                };
                let on = self.round(*l, None, a, last.clone());
                // It ends where it would go round again, or never starts.
                let again = self.again.remove(l).unwrap_or_default();
                let on = on.or(self.out(again));
                if starts { on } else { on.or(last) }
            }
            S::Break(l) => self.goes(last, |t| t.left.entry(*l).or_default()),
            S::Continue(l) => self.goes(last, |t| t.again.entry(*l).or_default()),
            S::Return(x) => {
                let last = match x {
                    Some(x) => self.x(x, last),
                    None => last,
                };
                self.order.end(&last);
                Last::default()
            }
            S::Stop => {
                self.order.end(&last);
                Last::default()
            }
        }
    }

    fn goes(&mut self, last: Last, to: impl for<'t> Fn(&'t mut Self) -> &'t mut Last) -> Last {
        let to = to(self);
        *to = std::mem::take(to).or(last);
        Last::default()
    }

    /// `last` where this is: all rounds of a loop that was left are the same
    /// round of those it is in.
    fn out(&self, mut last: Last) -> Last {
        let past = std::mem::take(&mut last.past).into_iter();
        let (past, done) = past.partition(|((l, _), _)| self.loops.contains(l));
        last.past = past;
        let done: BTreeMap<(usize, V), usize> = done;
        last.did(done.into_iter().map(|((_, e), deep)| (e, deep)).collect());
        last
    }

    /// A loop, with what it asks first each time round. What it goes round
    /// again with stays in `again`.
    fn round(&mut self, l: usize, c: Option<&X>, a: &[S], mut from: Last) -> Last {
        self.again.remove(&l);
        self.deep += 1;
        self.loops.push(l);
        // What was written once more in front of its loop was a round of it,
        // where this is that loop: one just as deep as the code has it in, and
        // it was in none like that yet.
        let rounds = |(e, deep): &(V, usize)| {
            self.ahead.contains(e) && self.code.get(e) == Some(&self.deep) && *deep < self.deep
        };
        let (before, round) = from.round.into_iter().partition(rounds);
        from.round = round;
        let before: BTreeMap<V, usize> = before;
        let asks = |t: &mut Tree, last: Last| match c {
            Some(c) => t.test(c, last),
            None => (last, Last::default()),
        };
        let out_there = std::mem::take(&mut self.met);
        let (mut on, mut out) = asks(self, from);
        loop {
            let end = self.inside(a, on.clone());
            self.goes(end, |t| t.again.entry(l).or_default());
            // What is done in it is done anew from here.
            let mut again = self.out(self.again[&l].clone());
            let (done, round) = (again.round.into_iter()).partition(|d| self.met.contains(&d.0));
            again.round = round;
            let done: BTreeMap<V, usize> = done;
            (again.past).extend(done.into_iter().map(|(e, deep)| ((l, e), deep)));
            let (yes, no) = asks(self, again);
            out = out.or(no);
            let all = on.clone().or(yes);
            if all == on {
                self.met.extend(out_there);
                self.deep -= 1;
                self.loops.pop();
                let out = out.or(self.left.remove(&l).unwrap_or_default());
                let mut out = self.out(out);
                out.did(before);
                return out;
            }
            on = all;
        }
    }

    /// What may run in some other order or not at all.
    fn inside(&mut self, s: &[S], last: Last) -> Last {
        self.known.clear();
        let on = self.list(s, last);
        self.known.clear();
        on
    }

    /// What was last where `x` is so, and where it isn't.
    fn test(&mut self, x: &X, last: Last) -> (Last, Last) {
        match &x.k {
            K::Int(_) if self.loose => (last.clone(), last),
            K::Int(0) => (Last::default(), last),
            K::Int(_) => (last, Last::default()),
            K::Rel(r, a, b) => match (self.value(a), self.value(b)) {
                (Some(x), Some(y)) => {
                    let less = |x, y| crate::run::less(&a.t, x, y);
                    let so = match r {
                        Rel::Eq => x == y,
                        Rel::Ne => x != y,
                        Rel::Ult | Rel::Slt => less(x, y),
                        Rel::Ule | Rel::Sle => !less(y, x),
                    };
                    match so {
                        true => (last, Last::default()),
                        false => (Last::default(), last),
                    }
                }
                _ => {
                    let last = self.x(x, last);
                    (last.clone(), last)
                }
            },
            K::LNot(a) => {
                let (yes, no) = self.test(a, last);
                (no, yes)
            }
            K::And(a, b) => {
                let (yes, no) = self.test(a, last);
                let (yes, also) = self.test(b, yes);
                (yes, no.or(also))
            }
            K::Or(a, b) => {
                let (yes, no) = self.test(a, last);
                let (also, no) = self.test(b, no);
                (yes.or(also), no)
            }
            K::If(c, a, b) => {
                let (yes, no) = self.test(c, last);
                let (a, b) = (self.test(a, yes), self.test(b, no));
                (a.0.or(b.0), a.1.or(b.1))
            }
            _ => {
                let last = self.x(x, last);
                (last.clone(), last)
            }
        }
    }

    fn value(&self, x: &X) -> Option<u32> {
        match &x.k {
            K::Int(c) => Some(*c),
            K::Var(v) if !self.loose => self.known.get(v).copied(),
            K::Cast(a) => self.value(a).map(|c| x.t.wrap(c)),
            _ => None,
        }
    }

    fn x(&mut self, x: &X, last: Last) -> Last {
        match &x.k {
            K::Int(_) | K::Unset | K::Func(_) | K::Var(_) => last,
            K::Read(p) => self.place(p, last),
            K::Addr(p) => self.at(p, last),
            K::Not(a) | K::Neg(a) | K::Cast(a) | K::Nth(a, _) => self.x(a, last),
            K::Many(all) => all.iter().fold(last, |last, a| self.x(a, last)),
            K::Bin(_, a, b) | K::Rel(_, a, b) => {
                let last = self.x(a, last);
                self.x(b, last)
            }
            K::LNot(_) | K::And(..) | K::Or(..) => {
                let (yes, no) = self.test(x, last);
                yes.or(no)
            }
            K::If(c, a, b) => {
                let (yes, no) = self.test(c, last);
                let a = self.x(a, yes);
                a.or(self.x(b, no))
            }
            K::Call(c, args, e) => {
                let last = match c {
                    Callee::Ptr(p) => self.x(p, last),
                    _ => last,
                };
                let last = args.iter().fold(last, |last, a| self.x(a, last));
                match e.of {
                    Some(e) => self.then(last, e, Kind::Call),
                    None => last,
                }
            }
        }
    }

    /// What is done to get to a place.
    fn at(&mut self, p: &Place, mut last: Last) -> Last {
        if let Root::Ptr(x) | Root::Raw(x) = &p.root {
            last = self.x(x, last);
        }
        for s in &p.steps {
            if let Step::Idx(x, _) | Step::At(x, _) = s {
                last = self.x(x, last);
            }
        }
        last
    }

    /// The same, and it is loaded, if it is.
    fn place(&mut self, p: &Place, last: Last) -> Last {
        let last = self.at(p, last);
        self.load(p, last)
    }

    fn load(&mut self, p: &Place, last: Last) -> Last {
        if let Some(e) = p.load.of {
            self.order.of.push((e, p.ty.clone()));
        }
        match p.load.of {
            Some(e) if self.asked.contains(&e) => self.then(last, e, Kind::Ask),
            Some(e) => self.then(last, e, Kind::Load),
            None => last,
        }
    }

    fn then(&mut self, last: Last, e: V, kind: Kind) -> Last {
        self.met.insert(e);
        self.order.then(last, e, kind, self.deep)
    }
}
