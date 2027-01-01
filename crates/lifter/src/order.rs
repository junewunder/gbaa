//! Whether a program calls and loads as its code does. What a call gives and
//! does is its own affair, and a device sees every load, and when, and most
//! pointers could be to one for all that is known. What may follow what is
//! asked, not what some runs do: each pair of these that the program can do
//! one after the other, the code can too. Of the other loads only this, that
//! no other call comes before one than in the code.

use crate::game::Game;
use crate::tree::{Callee, K, Maker, Place, Prog, Root, S, Step, Var, X};
use crate::value::{Fun, Op, Rel, Term, V};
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
}

impl Last {
    fn none(&self) -> bool {
        self.all.is_empty()
    }

    fn or(mut self, other: Last) -> Last {
        self.all.extend(other.all);
        self.calls.extend(other.calls);
        self
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Call,
    /// A load that a device may see.
    Ask,
    Load,
}

/// What may come right after what.
#[derive(Default)]
pub struct Order {
    /// The loads that a device may see, for all that is known.
    pub asked: BTreeSet<V>,
    all: Pairs,
    /// Each load and the calls that may be the last before it.
    loads: Pairs,
}

impl Order {
    /// That of the code of `f`.
    pub fn of(w: &Game, f: &Fun) -> Order {
        let maybe = crate::simp::maybe_bits(f, &|f, v| w.narrow(f, v));
        let m = Maker::new(w, f, maybe);
        let kind = |e: V| match f.ops[e] {
            Op::Call(..) => Some(Kind::Call),
            Op::Load(..) => Some(Kind::Load),
            _ => None,
        };
        let asked = (0..f.ops.len()).filter(|&e| m.asks(e));
        let mut out = Order {
            asked: asked.collect(),
            ..Order::default()
        };
        let mut to: BTreeMap<usize, Last> = BTreeMap::from([(0, start())]);
        let mut work = BTreeSet::from([0]);
        while let Some(b) = work.pop_first() {
            let mut last = to[&b].clone();
            for &e in &f.blocks[b].effs {
                let kind = match out.asked.contains(&e) {
                    true => Some(Kind::Ask),
                    false => kind(e),
                };
                if let Some(kind) = kind {
                    last = out.then(last, e, kind);
                }
            }
            match &f.blocks[b].term {
                Term::Ret(_) | Term::Stop | Term::Leave(..) => out.end(&last),
                t => {
                    // The program stops where no case is.
                    if matches!(t, Term::Switch(_, _, None)) {
                        out.end(&last);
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

    /// Whether `p` calls or loads in another order than this, the code's, or not as often, and
    /// then what it does too late for the code, if that is clear: nothing in
    /// `known`, which is done where the code does it.
    pub fn moved(&self, p: &Prog, known: &BTreeSet<V>) -> Option<BTreeSet<V>> {
        let mut t = Tree::default();
        let on = t.list(&p.body, start());
        t.order.end(&on);
        let t = t.order;
        let early = |v: V| if v == START { 0 } else { v + 1 };
        let new = |v: &V| *v < START && !known.contains(v);
        let mut other: Vec<(V, V)> = t.all.difference(&self.all).copied().collect();
        other.sort_by_key(|&(u, _)| early(u));
        let due = |&(u, v): &(V, V)| {
            let next = self.all.range((u, 0)..=(u, END)).map(|p| p.1);
            next.filter(|d| new(d) && *d != v).collect::<BTreeSet<V>>()
        };
        let calls: Vec<(V, V)> = t.loads.difference(&self.loads).copied().collect();
        if other.is_empty() && calls.is_empty() {
            return None;
        }
        let late = other.iter().map(due).chain(calls.iter().map(|&(c, l)| {
            let before = self.loads.iter().filter(|p| p.1 == l).map(|p| p.0);
            let after = before.filter(|&b| early(b) > early(c));
            let calls: BTreeSet<V> = after.filter(new).collect();
            match calls.is_empty() {
                true => BTreeSet::from([l]).into_iter().filter(new).collect(),
                false => calls,
            }
        }));
        Some(late.into_iter().find(|d| !d.is_empty()).unwrap_or_default())
    }

    fn then(&mut self, last: Last, e: V, kind: Kind) -> Last {
        let one = BTreeSet::from([e]);
        if last.none() {
            return last;
        }
        if kind == Kind::Load {
            self.loads.extend(last.calls.iter().map(|&c| (c, e)));
            return last;
        }
        self.all.extend(last.all.iter().map(|&l| (l, e)));
        Last {
            calls: match kind {
                Kind::Call => one.clone(),
                _ => last.calls,
            },
            all: one,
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
    }
}

#[derive(Default)]
struct Tree {
    order: Order,
    /// What may have been the last where each loop or block is left or gone
    /// round again.
    left: BTreeMap<usize, Last>,
    again: BTreeMap<usize, Last>,
    /// What variables surely hold here: as far as from one statement to those
    /// after it.
    known: BTreeMap<Var, u32>,
}

impl Tree {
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
                on.or(self.left.remove(l).unwrap_or_default())
            }
            S::Loop(l, a) => self.round(*l, None, a, last),
            S::While(l, c, a) => self.round(*l, Some(c), a, last),
            S::For(l, _, from, to, a) => {
                let last = self.x(from, last);
                let last = self.x(to, last);
                let starts = match (&from.k, &to.k) {
                    (K::Int(a), K::Int(b)) => *b <= i32::MAX as u32 && a < b,
                    _ => false,
                };
                let on = self.round(*l, None, a, last.clone());
                // It ends where it would go round again, or never starts.
                let on = on.or(self.again.remove(l).unwrap_or_default());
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

    fn goes(&mut self, last: Last, to: impl Fn(&mut Tree) -> &mut Last) -> Last {
        let to = to(self);
        *to = std::mem::take(to).or(last);
        Last::default()
    }

    /// A loop, with what it asks first each time round. What it goes round
    /// again with stays in `again`.
    fn round(&mut self, l: usize, c: Option<&X>, a: &[S], from: Last) -> Last {
        self.again.remove(&l);
        let asks = |t: &mut Tree, last: Last| match c {
            Some(c) => t.test(c, last),
            None => (last, Last::default()),
        };
        let (mut on, mut out) = asks(self, from);
        loop {
            let end = self.inside(a, on.clone());
            self.goes(end, |t| t.again.entry(l).or_default());
            let (yes, no) = asks(self, self.again[&l].clone());
            out = out.or(no);
            let all = on.clone().or(yes);
            if all == on {
                return out.or(self.left.remove(&l).unwrap_or_default());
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
            K::Var(v) => self.known.get(v).copied(),
            _ => None,
        }
    }

    fn x(&mut self, x: &X, last: Last) -> Last {
        match &x.k {
            K::Int(_) | K::Unset | K::Func(_) | K::Var(_) => last,
            K::Read(p) => self.place(p, last),
            K::Addr(p) => self.at(p, last),
            K::Not(a) | K::Neg(a) | K::Cast(a) => self.x(a, last),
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
                    Some(e) => self.order.then(last, e, Kind::Call),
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
        match p.load.of {
            Some(e) if p.load.asks => self.order.then(last, e, Kind::Ask),
            Some(e) => self.order.then(last, e, Kind::Load),
            None => last,
        }
    }
}
