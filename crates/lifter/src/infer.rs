//! Types carried from function to function: what a typed parameter, global,
//! field or result says about whatever flows into it or out of it.
//!
//! A rule only says; [`Facts::say`](crate::facts::Facts::say) decides. So a
//! rule looks at every place, one somebody gave a type too: there what it
//! sees is a contradiction to list, or nothing new.

use crate::facts::{By, Heard, Spot, file::read_type};
use crate::game::{Game, pointer};
use crate::tree::Maker;
use crate::value::{Bin, Fun, Op, Rel, Term, To, V, W};
use codegen::types::Ty;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// A type as C writes it.
pub fn c_type(t: &Ty) -> Option<String> {
    Some(match t {
        Ty::U8 => "u8".into(),
        Ty::U16 => "u16".into(),
        Ty::U32 => "u32".into(),
        Ty::I8 => "s8".into(),
        Ty::I16 => "s16".into(),
        Ty::I32 => "s32".into(),
        Ty::Ptr(t) => format!("{} *", c_type(t)?),
        Ty::Named(n) => n.clone(),
        Ty::Array(..) | Ty::Bytes(_) => return None,
    })
}

/// What one function shows.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Seen {
    /// Something holds a value of this type.
    Is(Spot, String),
    /// It holds a number that is no address.
    Number(Spot),
    /// It is accessed this wide, and nothing else is known but whether that
    /// read its sign.
    Wide(Spot, W, bool),
    /// Code reads the sign of what is at this offset of a struct, where
    /// nobody has said what it is.
    Signed(String, u32, W),
    /// A call through this field or global passes so many.
    Passes(String, usize),
}

struct Eye<'a> {
    w: &'a Game,
    m: Maker<'a>,
    f: &'a Fun,
    out: Vec<Seen>,
}

/// What a pointer to `t` points along: an array's element.
fn elem(t: Ty) -> Option<String> {
    c_type(&match t {
        Ty::Array(e, _) => *e,
        t => t,
    })
}

impl Eye<'_> {
    fn is(&mut self, at: Spot, t: &str) {
        self.out.push(Seen::Is(at, t.to_string()));
    }
    fn unknown(&self, at: &Spot) -> bool {
        self.w.facts.ty(at).is_none()
    }
    /// The value of a call is a `t`: of the function, or where its result
    /// has no one type, of the function with that constant argument.
    fn result(&mut self, k: u32, args: &[V], t: &str) {
        let f = k & !1;
        let any = self.w.returns(k).is_none_or(|t| t.ty.is_none());
        let consts: Vec<(usize, u32)> = (args.iter().enumerate())
            .filter_map(|(i, &a)| Some((i, self.f.konst(a)?)))
            .collect();
        if any && !consts.is_empty() {
            for (i, c) in consts {
                self.is(Spot::Case(f, i, c), t);
            }
        } else {
            self.is(Spot::Returns(f), t);
        }
    }
    /// `v` is a pointer to `t`: what that says of where it came from.
    fn want(&mut self, v: V, t: &str, d: u32) {
        let p = format!("{t} *");
        match self.f.ops[v].clone() {
            Op::Param(n) => self.is(Spot::Param(self.f.key & !1, n), &p),
            Op::Const(c) => {
                if self.w.datum(c).is_none() && pointer(c) && c >> 24 != 4 && !self.code(c) {
                    self.is(Spot::Global(c), t)
                }
            }
            Op::Call(To::Fn(k), args) => self.result(k, &args, &p),
            Op::Load(W::W, a) => self.slot(a, &p),
            Op::Phi(a) if d < 3 => {
                for x in a {
                    self.want(x.1, t, d + 1);
                }
            }
            _ => {}
        }
    }
    /// Whether `v` is a number too small to point anywhere; 0 points
    /// nowhere, and says nothing.
    fn number(&self, v: V) -> bool {
        self.f.konst(v) != Some(0) && self.m.maybe[v] < 0x0200_0000
    }
    fn code(&self, c: u32) -> bool {
        self.w.ctx.is_code(c) || self.w.sigs.contains_key(&c)
    }
    /// The word at address `a` is of type `t`.
    fn slot(&mut self, a: V, t: &str) {
        if let Some(c) = self.f.konst(a)
            && (0x0200_0000..0x0400_0000).contains(&c)
            && (self.w.datum(c).is_none() || self.w.facts.said(&Spot::Global(c)).is_some())
        {
            self.is(Spot::Global(c), t);
        } else if let Some((n, o)) = self.m.word_field(a) {
            self.is(Spot::Field(n, o), t);
        }
    }
}

/// The type of a parameter read only by its low byte or half, always the
/// same.
fn narrow(f: &Fun, v: V, live: &[bool]) -> Option<&'static str> {
    let mut ty: BTreeSet<&str> = BTreeSet::new();
    let ops = (0..f.ops.len()).filter(|&u| live[u]).map(|u| &f.ops[u]);
    for op in ops.filter(|o| o.uses().contains(&v)) {
        ty.insert(match *op {
            Op::Bits {
                lo: 0, n, signed, ..
            } => match (n, signed) {
                (8, false) => "u8",
                (16, false) => "u16",
                (8, true) => "s8",
                (16, true) => "s16",
                _ => return None,
            },
            _ => return None,
        });
    }
    let mut ends = f.live_blocks().map(|b| &f.blocks[b].term);
    if ty.len() != 1 || ends.any(|t| t.uses().contains(&v)) {
        return None;
    }
    ty.first().copied()
}

/// The values whose sign something reads, as so wide.
fn signs(f: &Fun, live: &[bool]) -> BTreeSet<(V, u8)> {
    let mut all = BTreeSet::new();
    for op in (0..f.ops.len()).filter(|&u| live[u]).map(|u| &f.ops[u]) {
        match *op {
            Op::Bits {
                v,
                lo: 0,
                n,
                signed: true,
            } => {
                all.insert((v, n));
            }
            Op::Bin(Bin::Sar, v, _) => {
                all.insert((v, 32));
            }
            Op::Bin(Bin::SDiv | Bin::SRem, a, b) | Op::Rel(Rel::Slt | Rel::Sle, a, b) => {
                all.extend([(a, 32), (b, 32)]);
            }
            _ => {}
        }
    }
    all
}

fn look(w: &Game, f: &Fun) -> Vec<Seen> {
    let mut e = Eye {
        w,
        m: Maker::new(w, f, crate::simp::maybe_bits(f, &|f, v| w.narrow(f, v))),
        f,
        out: vec![],
    };
    let live = f.live();
    let signs = signs(f, &live);
    let me = f.key & !1;
    for v in (0..f.ops.len()).filter(|&v| live[v]) {
        match f.ops[v].clone() {
            Op::Call(To::Fn(k), args) => {
                let n = w.sigs.get(&k).map_or(0, |s| s.params.len());
                for (i, &a) in args.iter().enumerate().take(n) {
                    if e.number(a) {
                        e.out.push(Seen::Number(Spot::Param(k & !1, i)));
                        continue;
                    }
                    if let Some(t) = w.param(k, i).and_then(|t| t.to()) {
                        if let Some(t) = elem(t.clone()) {
                            e.want(a, &t, 0);
                        }
                    } else if let Some(t) = e.m.points(a).and_then(elem) {
                        e.is(Spot::Param(k & !1, i), &format!("{t} *"));
                    }
                }
            }
            Op::Call(To::Ptr(t), _) => {
                if let Some(at) = f.at.get(&v)
                    && let Some(n) = w.facts.passes(*at)
                    && let Some(s) = e.m.slot(t)
                {
                    e.out.push(Seen::Passes(s, n));
                }
            }
            Op::Store(W::W, a, x) => {
                let to = e.m.place(a, Some((W::W, None))).map(|p| p.ty);
                if e.number(x) {
                    if let Some(c) = f.konst(a) {
                        e.out.push(Seen::Number(Spot::Global(c)));
                    } else if let Some((n, o)) = e.m.word_field(a) {
                        e.out.push(Seen::Number(Spot::Field(n, o)));
                    }
                } else if let Some(t) = e.m.points(x).and_then(elem) {
                    e.slot(a, &format!("{t} *"));
                } else if let Some(Ty::Ptr(t)) = to
                    && let Some(t) = elem(*t)
                {
                    e.want(x, &t, 0);
                }
            }
            Op::Param(n) if e.unknown(&Spot::Param(me, n)) => {
                if let Some(t) = narrow(f, v, &live) {
                    e.is(Spot::Param(me, n), t);
                }
            }
            _ => {}
        }
        // A variable at a fixed address, or a field nobody has described.
        let (wd, a, x) = match f.ops[v] {
            Op::Load(wd, a) => (wd, a, v),
            Op::Store(wd, a, x) => (wd, a, x),
            _ => continue,
        };
        let signed = signs.contains(&(x, 8 * wd.bytes() as u8));
        if let Some(c) = f.konst(a) {
            if (0x0200_0000..0x0400_0000).contains(&c) && w.datum(c).is_none() {
                e.out.push(Seen::Wide(Spot::Global(c), wd, signed));
            }
        } else if signed && let Some((s, o)) = e.m.bare_field(a, wd) {
            e.out.push(Seen::Signed(s, o, wd));
        }
    }
    if w.sigs[&f.key].gives.len() == 1 {
        for b in f.live_blocks() {
            if let Term::Ret(r) = &f.blocks[b].term
                && let Some(&v) = r.first()
            {
                if e.number(v) {
                    e.out.push(Seen::Number(Spot::Returns(me)));
                } else if let Some(t) = e.m.points(v).and_then(elem) {
                    e.is(Spot::Returns(me), &format!("{t} *"));
                }
            }
        }
    }
    e.out
}

/// One round: what every function shows, said where they all agree. How
/// many things are new.
pub fn round(w: &mut Game, fs: &[&Fun]) -> usize {
    let all: Vec<Seen> = fs.par_iter().flat_map_iter(|f| look(w, f)).collect();
    let mut is: BTreeMap<Spot, BTreeSet<String>> = BTreeMap::new();
    let mut wide: BTreeMap<Spot, BTreeSet<(W, bool)>> = BTreeMap::new();
    let mut numbers: BTreeSet<Spot> = BTreeSet::new();
    let mut new = 0;
    w.signed.clear();
    for s in all {
        match s {
            Seen::Number(at) => numbers.insert(at),
            Seen::Is(at, t) => is.entry(at).or_default().insert(t),
            Seen::Wide(at, w, s) => wide.entry(at).or_default().insert((w, s)),
            Seen::Signed(s, o, wd) => w.signed.insert((s, o, wd)),
            Seen::Passes(s, n) => {
                new += w.slots.insert(s, n).is_none() as usize;
                true
            }
        };
    }
    let mut say = |at: Spot, c: &str, by, why: &str| {
        if let Ok(t) = read_type(&w.map, c) {
            new += (w.facts.say(at, Some(t), by, why) == Heard::New) as usize;
        }
    };
    for (at, t) in is {
        // A pointer says more than the width of an integer; two things are
        // nobody's.
        let p: Vec<&String> = t.iter().filter(|t| t.ends_with('*')).collect();
        if !p.is_empty() && numbers.contains(&at) {
            continue;
        }
        match (&p[..], t.len()) {
            ([c], _) => say(at, c, By::Rule, "what flows in and out of it"),
            ([], 1) => say(at, t.first().unwrap(), By::Rule, "how it is used"),
            _ => {}
        }
    }
    for (at, t) in wide {
        let (&(w, _), &(w2, signed)) = (t.first().unwrap(), t.last().unwrap());
        if w == w2 {
            let c = [["u8", "u16", "u32"], ["s8", "s16", "s32"]][signed as usize][w as usize];
            say(at, c, By::Width, "accessed this wide");
        }
    }
    new
}
