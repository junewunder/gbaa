//! Where the print is stuck, by what would clear it: the one thing whose
//! type nobody knows, and everything done through it. What a facts file
//! needs next is at the top.

use crate::facts::{Origin, Spot};
use crate::game::Game;
use crate::simp::maybe_bits;
use crate::tree::{Maker, Prog, S};
use crate::value::{Fun, Op, To, V, W};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// What someone could say that would clear something.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ask {
    /// The type of this.
    Type(Spot),
    /// The type of a field of a thing that has no type itself: first that.
    Under(Box<Ask>, u32),
    /// What lies at this address, which code indexes.
    Table(u32),
    /// How many arguments the call at this address passes.
    Passes(u32),
    /// How big the stack object this far below the frame's top is.
    Size(u32, u32),
    /// Nothing a fact can name.
    Nothing,
}

impl fmt::Display for Ask {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Ask::Type(s) => write!(f, "{s}"),
            Ask::Under(a, o) => write!(f, "{a} -> field {o:#x}"),
            Ask::Table(a) => write!(f, "global 0x{a:08x} (indexed)"),
            Ask::Passes(a) => write!(f, "call.0x{a:08x}.passes"),
            Ask::Size(k, o) => write!(f, "function 0x{k:08x} stack.{o:#x}"),
            Ask::Nothing => f.write_str("no one thing"),
        }
    }
}

/// What is done through something with no type: where in it, how wide.
#[derive(Clone, Debug, Default)]
pub struct Uses {
    pub count: usize,
    pub functions: BTreeSet<u32>,
    /// By offset: the widths it is read and written at, in bytes.
    pub at: BTreeMap<i64, BTreeSet<u32>>,
    /// The size of its elements, where an index scales.
    pub strides: BTreeSet<u32>,
}

impl Uses {
    pub fn add(&mut self, other: Uses) {
        self.count += other.count;
        self.functions.extend(other.functions);
        for (o, w) in other.at {
            self.at.entry(o).or_default().extend(w);
        }
        self.strides.extend(other.strides);
    }
}

struct Look<'a> {
    w: &'a Game,
    f: &'a Fun,
    m: Maker<'a>,
    origin: BTreeMap<V, Origin>,
}

impl Look<'_> {
    /// Who would have to say what `v` points at.
    fn of(&self, v: V, depth: u32) -> Ask {
        let f = self.f;
        let me = f.key & !1;
        let local = || match self.origin.get(&v) {
            Some(&o) => Ask::Type(Spot::Local(me, o)),
            None => Ask::Nothing,
        };
        match &f.ops[v] {
            Op::Param(n) => Ask::Type(Spot::Param(me, *n)),
            Op::Call(To::Fn(k), args) => {
                let case = (args.iter().enumerate())
                    .find_map(|(i, &a)| Some(Spot::Case(k & !1, i, f.konst(a)?)));
                let many = self.w.returns(*k).is_some_and(|t| t.ty.is_none());
                match case {
                    Some(c) if many => Ask::Type(c),
                    _ => Ask::Type(Spot::Returns(k & !1)),
                }
            }
            Op::Load(W::W, a) => {
                if let Some(c) = f.konst(*a) {
                    return Ask::Type(Spot::Global(c));
                }
                if let Some((s, o)) = self.m.word_field(*a) {
                    return Ask::Type(Spot::Field(s, o));
                }
                let (terms, c, sp) = self.m.parts(*a);
                match terms[..] {
                    [(p, 1)] if sp.is_none() && (0..0x1_0000).contains(&c) && depth < 4 => {
                        match self.of(p, depth + 1) {
                            Ask::Nothing => local(),
                            a => Ask::Under(Box::new(a), c as u32),
                        }
                    }
                    _ => local(),
                }
            }
            // One thing all ways in, but for the value itself.
            Op::Phi(a) if depth < 4 => {
                let all: BTreeSet<Ask> = (a.iter().map(|x| x.1))
                    .filter(|&x| x != v && f.konst(x) != Some(0))
                    .map(|x| match f.ops[x] {
                        Op::Phi(_) => Ask::Nothing,
                        _ => self.of(x, depth + 1),
                    })
                    .collect();
                match all.len() {
                    1 if !all.contains(&Ask::Nothing) => all.into_iter().next().unwrap(),
                    _ => local(),
                }
            }
            _ => local(),
        }
    }
}

/// What in one function a fact would clear.
pub fn of(w: &Game, f: &Fun) -> BTreeMap<Ask, Uses> {
    let maybe = maybe_bits(f, &|f, v| w.narrow(f, v));
    let l = Look {
        w,
        f,
        m: Maker::new(w, f, maybe),
        origin: f.origins(),
    };
    let live = f.live();
    let mut out: BTreeMap<Ask, Uses> = BTreeMap::new();
    let mut note = |a: Ask, at: Option<(i64, W)>, stride: Option<u32>| {
        let u = out.entry(a).or_default();
        u.count += 1;
        u.functions.insert(f.key);
        if let Some((o, wd)) = at {
            u.at.entry(o).or_default().insert(wd.bytes());
        }
        u.strides.extend(stride);
    };
    for &e in f.live_blocks().flat_map(|b| &f.blocks[b].effs) {
        let (wd, a) = match f.ops[e] {
            Op::Load(wd, a) | Op::Store(wd, a, _) => (wd, a),
            Op::Call(To::Ptr(t), ref args) => {
                if l.m.arity(e, t).is_none()
                    && !args.is_empty()
                    && let Some(&at) = f.at.get(&e)
                {
                    note(Ask::Passes(at), None, None);
                }
                continue;
            }
            _ => continue,
        };
        // The hardware's registers have names everywhere.
        let hard = f.konst(a).is_some_and(|c| matches!(c >> 24, 4 | 5 | 7));
        if hard || l.m.typed_access(e, wd, a, &live) {
            continue;
        }
        let (terms, c, sp) = l.m.parts(a);
        let base = terms.iter().filter(|t| t.1 == 1 && maybe_address(&l, t.0));
        let base: Vec<V> = base.map(|t| t.0).collect();
        let scale = terms.iter().map(|t| t.1).find(|&k| k > 1);
        match (&base[..], sp) {
            (_, Some(_)) => note(Ask::Nothing, None, None),
            ([], _) if (0x0200_0000..0x0a00_0000).contains(&c) => {
                note(Ask::Table(c as u32), None, scale)
            }
            ([p], _) => note(l.of(*p, 0), Some((c, wd)), scale),
            // Two that could be: the one that isn't a narrow number.
            _ => note(Ask::Nothing, None, None),
        }
    }
    for o in f.objs.iter().filter(|o| o.guess) {
        note(Ask::Size(f.key & !1, o.off.unsigned_abs()), None, None);
    }
    // Somebody looked, and the code doesn't show it.
    let settled = |s: Spot| {
        w.facts
            .said(&s)
            .is_some_and(|t| t.is.is_none() && t.by.given())
    };
    fn of(a: &Ask) -> Option<Spot> {
        Some(match a {
            Ask::Type(s) => s.clone(),
            Ask::Under(a, _) => return of(a),
            Ask::Table(a) => Spot::Global(*a),
            Ask::Size(k, o) => Spot::Stack(*k, *o),
            Ask::Passes(_) | Ask::Nothing => return None,
        })
    }
    out.retain(|a, _| !of(a).is_some_and(settled));
    out
}

/// Whether a value may be wide enough for an address.
fn maybe_address(l: &Look, v: V) -> bool {
    l.m.maybe[v] >= 0x0200_0000
}

/// The labelled blocks of a program: code several ways jump to.
pub fn labels(p: &Prog) -> usize {
    fn list(s: &[S]) -> usize {
        let one = |s: &S| match s {
            S::Block(_, a) => 1 + list(a),
            S::If(_, a, b) => list(a) + list(b),
            S::Loop(_, a) | S::While(_, _, a) | S::For(_, _, _, _, a) => list(a),
            S::Match(_, c, d) => c.iter().map(|c| list(&c.1)).sum::<usize>() + list(d),
            _ => 0,
        };
        s.iter().map(one).sum()
    }
    list(&p.body)
}
