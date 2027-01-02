//! What the callers of a function show of it, where they are all known: it
//! is called by name, and its address is stored nowhere.

use crate::facts::Type;
use crate::game::Game;
use crate::mem::device;
use crate::simp::{mask, maybe_bits};
use crate::value::{At, Bin, Fun, Op, Term, To, V, W, Where};
use codegen::func::{Func, Plan, exits};
use codegen::types::Ty;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// Those of `blocks` whose address is somewhere in the cartridge, at any
/// byte: scripts pack theirs. Bytes of a picture can look like one by
/// chance, which costs that function what its callers show and no more:
/// what only looks packed may be a struct or a script.
pub fn held(rom: &[u8], blocks: &BTreeMap<u32, Func>) -> BTreeSet<u32> {
    let keys: HashSet<u32> = blocks.keys().copied().collect();
    (rom.par_windows(4))
        .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
        .filter(|w| w >> 24 == 8 && keys.contains(w))
        .collect()
}

/// The arguments said to be of a narrow type that no caller gives anything
/// else, each by its function and number. What a caller gives is its values'
/// word, which the check of the caller holds to its code, every bit of it.
pub fn borne(g: &Game) -> BTreeSet<(u32, usize)> {
    let narrow = |k: u32, n: usize| g.param(k, n).and_then(bits);
    let known = |k: &u32| g.called.contains(k) && !g.held.contains(k);
    let mut all: BTreeSet<(u32, usize)> = (g.sigs.iter())
        .filter(|(k, _)| known(k))
        .flat_map(|(&k, s)| (0..s.params.len()).map(move |n| (k, n)))
        .filter(|&(k, n)| narrow(k, n).is_some())
        .collect();
    // Who isn't converted shows nothing of what it gives.
    let fs: Vec<&Fun> = g.values.values().flatten().collect();
    let silent = (g.blocks.par_iter()).filter(|(k, _)| !matches!(g.values.get(k), Some(Ok(_))));
    let to: BTreeSet<u32> = silent.flat_map_iter(|(_, f)| goes(g, f)).collect();
    all.retain(|(k, _)| !to.contains(k));
    let maybe: Vec<Vec<u32>> = (fs.par_iter())
        .map(|f| maybe_bits(f, &|f, v| g.narrow(f, v)))
        .collect();
    // An argument handed on is as narrow as it came.
    loop {
        let wide = |(f, maybe): (&&Fun, &Vec<u32>)| -> Vec<(u32, usize)> {
            let live = f.live_blocks().flat_map(|b| &f.blocks[b].effs);
            let mut out = vec![];
            for &e in live {
                let Op::Call(To::Fn(k), args) = &f.ops[e] else {
                    continue;
                };
                for n in (0..g.sigs.get(k).map_or(0, |s| s.params.len()))
                    .filter(|&n| all.contains(&(*k, n)))
                {
                    let fits = |&v: &V| {
                        let of = Fits {
                            f,
                            maybe,
                            came: &|n| {
                                let has = all.contains(&(f.key, n));
                                narrow(f.key, n).filter(|_| has)
                            },
                        };
                        of.all(v, narrow(*k, n).unwrap(), &mut BTreeSet::new())
                    };
                    if !args.get(n).is_some_and(fits) {
                        out.push((*k, n));
                    }
                }
            }
            out
        };
        let not: BTreeSet<(u32, usize)> = (fs.par_iter().zip(&maybe)).flat_map_iter(wide).collect();
        if not.is_empty() {
            return all;
        }
        all.retain(|x| !not.contains(x));
    }
}

/// The arguments and results that are surely addresses in RAM or the
/// cartridge, or none: every caller is seen to give one, every way out to.
#[derive(Default)]
pub struct Memory {
    pub(crate) params: BTreeMap<(u32, usize), Where>,
    results: BTreeMap<u32, Where>,
}

/// An argument of a function, and what a call passes for it.
type Passed = ((u32, usize), Where);

impl Memory {
    pub fn of(g: &Game) -> Memory {
        let fs: Vec<&Fun> = g.values.values().flatten().collect();
        let silent = (g.blocks.par_iter()).filter(|(k, _)| !matches!(g.values.get(k), Some(Ok(_))));
        let to: BTreeSet<u32> = silent.flat_map_iter(|(_, f)| goes(g, f)).collect();
        let seen = |k: &u32| g.called.contains(k) && !g.held.contains(k) && !to.contains(k);
        let sigs = g.sigs.iter().filter(|s| seen(s.0));
        let params = sigs.flat_map(|(&k, s)| (0..s.params.len()).map(move |n| (k, n)));
        let mut m = Memory {
            params: params.map(|p| (p, Where::Memory)).collect(),
            results: fs.iter().map(|f| (f.key, Where::Memory)).collect(),
        };
        loop {
            let one = |f: &&Fun| -> (Vec<Passed>, Where) {
                let mut out = vec![];
                for &e in f.live_blocks().flat_map(|b| &f.blocks[b].effs) {
                    if let Op::Call(To::Fn(k), args) = &f.ops[e] {
                        let all = m.params.range((*k, 0)..=(*k, usize::MAX));
                        let is = |n: usize| args.get(n).map_or(Where::Unknown, |&a| m.at(f, a));
                        out.extend(all.map(|(&p, _)| (p, is(p.1))));
                    }
                }
                let gives = f.live_blocks().filter_map(|b| match &f.blocks[b].term {
                    Term::Ret(v) => Some(v.first().map_or(Where::Unknown, |&v| m.at(f, v))),
                    _ => None,
                });
                (out, gives.min().unwrap_or(Where::Memory))
            };
            let all: Vec<_> = fs.par_iter().map(one).collect();
            let mut new = false;
            let mut less = |had: &mut Where, now: Where| {
                new |= now < *had;
                *had = now.min(*had);
            };
            for (f, (params, gives)) in fs.iter().zip(all) {
                for (p, is) in params {
                    less(m.params.get_mut(&p).unwrap(), is);
                }
                less(m.results.get_mut(&f.key).unwrap(), gives);
            }
            m.params.retain(|_, is| *is > Where::Unknown);
            if !new {
                return m;
            }
        }
    }

    fn at(&self, f: &Fun, v: V) -> Where {
        f.in_memory(v, &|_, o| self.leaf(f, o))
    }

    /// What `o` of `f` is by who calls `f` and what `f` calls.
    pub fn leaf(&self, f: &Fun, o: &Op) -> Where {
        let is = match o {
            Op::Param(n) => self.params.get(&(f.key, *n)),
            Op::Call(To::Fn(k), _) => self.results.get(k),
            _ => None,
        };
        is.copied().unwrap_or(Where::Unknown)
    }

    /// Whether `v` is one.
    pub fn has(&self, f: &Fun, v: V) -> bool {
        self.at(f, v) > Where::Unknown
    }

    /// Whether argument `n` of `k` is.
    pub fn given(&self, k: u32, n: usize) -> bool {
        self.params.contains_key(&(k, n))
    }
}

/// The devices whose addresses the game's code passes, by function and
/// argument, gives back, and puts in the words of RAM that it knows the
/// address of: of a table or a struct, by where that starts.
#[derive(Default)]
pub struct Devices {
    pub params: BTreeMap<(u32, usize), BTreeSet<u32>>,
    pub words: BTreeMap<u32, BTreeSet<u32>>,
    pub results: BTreeMap<u32, BTreeSet<u32>>,
}

/// Where one may be.
enum Spot {
    Param(u32, usize),
    Word(u32),
    Result(u32),
}

impl Devices {
    pub fn of(g: &Game) -> Devices {
        let fs: Vec<&Fun> = g.values.values().flatten().collect();
        let mut d = Devices::default();
        loop {
            let found = |f: &&Fun| -> Vec<(Spot, BTreeSet<u32>)> {
                let mut out = vec![];
                for &e in f.live_blocks().flat_map(|b| &f.blocks[b].effs) {
                    match &f.ops[e] {
                        Op::Call(To::Fn(k), args) => out.extend(
                            (args.iter().enumerate())
                                .map(|(n, &a)| (Spot::Param(*k, n), d.of_value(g, f, a))),
                        ),
                        Op::Store(W::W, a, x) if let Some(whole) = word(g, f, *a) => {
                            let which = d.of_value(g, f, *x);
                            let one = f.konst(*a).filter(|&a| a != whole);
                            out.extend(one.map(|a| (Spot::Word(a), which.clone())));
                            out.push((Spot::Word(whole), which));
                        }
                        _ => {}
                    }
                }
                for b in f.live_blocks() {
                    if let Term::Ret(v) = &f.blocks[b].term
                        && let Some(&v) = v.first()
                    {
                        out.push((Spot::Result(f.key), d.of_value(g, f, v)));
                    }
                }
                out.retain(|x| !x.1.is_empty());
                out
            };
            let all: Vec<_> = fs.par_iter().flat_map_iter(found).collect();
            let mut new = false;
            for (to, which) in all {
                let has = match to {
                    Spot::Param(k, n) => d.params.entry((k, n)).or_default(),
                    Spot::Word(a) => d.words.entry(a).or_default(),
                    Spot::Result(k) => d.results.entry(k).or_default(),
                };
                for x in which {
                    new |= has.len() < MOST && has.insert(x);
                }
            }
            if !new {
                return d;
            }
        }
    }

    /// Those that `v` may be the address of.
    pub fn of_value(&self, g: &Game, f: &Fun, v: V) -> BTreeSet<u32> {
        self.at(g, f, v, &mut BTreeSet::new())
    }

    fn at(&self, g: &Game, f: &Fun, v: V, seen: &mut BTreeSet<V>) -> BTreeSet<u32> {
        let mut all = BTreeSet::new();
        if !seen.insert(v) {
            return all;
        }
        match &f.ops[v] {
            Op::Const(c) if device(*c, W::B) => {
                all.insert(*c);
            }
            Op::Param(n) => all.extend(self.params.get(&(f.key, *n)).into_iter().flatten()),
            Op::Load(W::W, a) if let Some(a) = word(g, f, *a) => {
                all.extend(self.words.get(&a).into_iter().flatten());
            }
            Op::Call(To::Fn(k), _) => all.extend(self.results.get(k).into_iter().flatten()),
            Op::Copy(a) => return self.at(g, f, *a, seen),
            Op::Bin(Bin::Add, a, b) => {
                let by = f.konst(*b).unwrap_or(0);
                let from = self
                    .at(g, f, *a, seen)
                    .into_iter()
                    .map(|x| x.wrapping_add(by));
                all.extend(from.filter(|&x| device(x, W::B)));
                all.extend(self.at(g, f, *b, seen));
            }
            Op::Sel(_, a, b) => {
                all = self.at(g, f, *a, seen);
                all.extend(self.at(g, f, *b, seen));
            }
            Op::Phi(from) => from
                .iter()
                .for_each(|x| all.extend(self.at(g, f, x.1, seen))),
            _ => {}
        }
        all
    }
}

/// The word of RAM at address `a`, or the whole that it is in, if an index
/// says where in it: a table's entries are told apart by nobody here.
pub fn word(g: &Game, f: &Fun, a: V) -> Option<u32> {
    let c = f.konst(a).or_else(|| match f.ops[a] {
        Op::Bin(Bin::Add, x, y) => word(g, f, x).or_else(|| word(g, f, y)),
        Op::Copy(a) => word(g, f, a),
        _ => None,
    });
    let c = c.filter(|c| (0x0200_0000..0x0400_0000).contains(c))?;
    Some(g.datum(c).map_or(c, |d| d.0))
}

/// How many of them one argument or word is tried with.
const MOST: usize = 8;

/// How many bits a narrow type has, and whether the top one is its sign.
type Narrow = (u8, bool);

fn bits(t: &Type) -> Option<Narrow> {
    Some(match t.ty {
        _ if t.c.contains('*') => return None,
        Some(Ty::U8) => (8, false),
        Some(Ty::I8) => (8, true),
        Some(Ty::U16) => (16, false),
        Some(Ty::I16) => (16, true),
        _ => return None,
    })
}

/// Every function `f` goes to by name.
pub fn goes(g: &Game, f: &Func) -> Vec<u32> {
    let all = f.blocks.values().flat_map(|b| exits(g.ctx_at(b.key), b));
    all.filter_map(|e| match e.plan {
        Plan::Static(t) | Plan::Rekey(t) | Plan::Call { target: t, .. } => Some(t),
        Plan::Dynamic { target, .. } => target,
        _ => None,
    })
    .collect()
}

struct Fits<'a> {
    f: &'a Fun,
    maybe: &'a [u32],
    /// What an argument of its own is known to be.
    came: &'a dyn Fn(usize) -> Option<Narrow>,
}

impl Fits<'_> {
    /// Whether `v` is only ever a number of type `to`.
    fn all(&self, v: V, to: Narrow, seen: &mut BTreeSet<V>) -> bool {
        // A number with no sign needs a bit more in a type with one.
        let fits = |(n, signed): Narrow| match (signed, to) {
            (false, (m, false)) => n <= m,
            (false, (m, true)) => n < m,
            (true, (m, s)) => s && n <= m,
        };
        let (n, signed) = to;
        if self.maybe[v] & !mask(n - signed as u8) == 0 || !seen.insert(v) {
            return true;
        }
        match &self.f.ops[v] {
            Op::Const(c) => signed && (*c as i32) >> (n - 1) == -1,
            Op::Bits { n, signed, .. } => fits((*n, *signed)),
            Op::Param(n) => (self.came)(*n).is_some_and(fits),
            Op::Copy(a) => self.all(*a, to, seen),
            Op::Sel(_, a, b) => self.all(*a, to, seen) && self.all(*b, to, seen),
            Op::Phi(a) => a.iter().all(|x| self.all(x.1, to, seen)),
            _ => false,
        }
    }
}

/// What a pointer loaded from a table in the cartridge may call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Table {
    /// How many arguments the one of its functions that takes the most does,
    /// by its own code.
    pub takes: usize,
    /// The same with the functions that come right after its end: where a
    /// table ends nobody says, only what else is known to start there.
    pub near: usize,
    /// The first of its functions that takes something where C passes
    /// nothing, such as r4, and where: nobody passes that through a pointer.
    pub odd: Option<(u32, At)>,
}

/// The table that `p`, which is called, is loaded from by an index: all its
/// entries are functions, up to the next thing that anybody mentions. `None`
/// if that can't be told.
pub fn table(g: &Game, f: &Fun, p: V) -> Option<Table> {
    let Spread {
        start,
        by: None,
        step,
    } = spread(f, p)?
    else {
        return None;
    };
    // Of one whose code goes where nobody sees there is no telling.
    let takes = |k: &u32| {
        g.sums.get(*k).filter(|s| !s.stopped)?;
        let params = g.code.get(k)?.params.iter().enumerate();
        Some(params.filter(|(n, p)| p.at == At::arg(*n)).count())
    };
    let odd = |&k: &u32| {
        let mut params = g.sigs.get(&k)?.params.iter().enumerate();
        Some((k, params.find(|(n, p)| p.at != At::arg(*n))?.1.at))
    };
    let (own, past) = entries(g, start, step)?;
    let all: Option<Vec<usize>> = own.iter().map(takes).collect();
    let odd = own.iter().find_map(odd);
    let own = all?.into_iter().max()?;
    let near = past.iter().map_while(takes).max().unwrap_or(0);
    Some(Table {
        takes: own,
        near: near.max(own),
        odd,
    })
}

/// Every function that `p`, which is called, may be, where it is loaded by an
/// index from a table in the cartridge: one it names, or one that each of its
/// callers does. What comes right after such a table counts too. `None` if an
/// entry is no function, or that can't be told.
pub fn targets(g: &Game, f: &Fun, p: V) -> Option<BTreeSet<u32>> {
    let mut out = BTreeSet::new();
    for (start, step) in tables(g, f, p)? {
        let (own, past) = entries(g, start, step)?;
        let known = |k: &u32| g.blocks.contains_key(k);
        // No entry of a table is no call either.
        if !own.iter().all(|k| *k == 0 || known(k)) {
            return None;
        }
        out.extend(own.into_iter().filter(|k| *k != 0));
        out.extend(past.into_iter().take_while(known));
    }
    Some(out)
}

/// The tables in the cartridge that functions are called from, by an index
/// of each, and their entries that are no function's address: where they
/// are. One without any function in it is not a table of them.
pub fn holes(g: &Game) -> BTreeMap<u32, Vec<u32>> {
    let of = |f: &Fun| {
        let called = |o: &Op| match o {
            Op::Call(To::Ptr(p), _) => tables(g, f, *p),
            _ => None,
        };
        f.ops.iter().filter_map(called).flatten().collect()
    };
    let all: Vec<Vec<(u32, u32)>> = (g.values.par_iter())
        .filter_map(|(_, f)| Some(of(f.as_ref().ok()?)))
        .collect();
    let all: BTreeSet<(u32, u32)> = all.into_iter().flatten().collect();
    let none = |&(start, step): &(u32, u32)| {
        let own = entries(g, start, step)?.0;
        let known = |k: u32| g.blocks.contains_key(&k);
        let at = (start..).step_by(step as usize).zip(&own);
        let none = at.filter(|x| *x.1 != 0 && !known(*x.1)).map(|x| x.0);
        let none: Vec<u32> = none.collect();
        (!none.is_empty() && own.iter().any(|&k| known(k))).then_some((start, none))
    };
    all.iter().filter_map(none).collect()
}

/// A word loaded from `start` and, if said so, what an argument is, and some
/// number of steps.
struct Spread {
    start: u32,
    by: Option<usize>,
    step: u32,
}

fn spread(f: &Fun, p: V) -> Option<Spread> {
    let Op::Load(W::W, at) = f.ops[p] else {
        return None;
    };
    let (mut start, mut by, mut step) = (0u32, None, 0u32);
    let mut work = vec![(at, 1u32, 0)];
    while let Some((v, k, deep)) = work.pop() {
        let times = |x: V, c: u32| (x, k.wrapping_mul(c), deep + 1);
        match f.ops[v] {
            _ if deep > 8 => return None,
            Op::Const(c) => start = start.wrapping_add(c.wrapping_mul(k)),
            Op::Bin(Bin::Add, a, b) => work.extend([times(a, 1), times(b, 1)]),
            Op::Bin(Bin::Mul, a, c) if let Some(c) = f.konst(c) => work.push(times(a, c)),
            Op::Bin(Bin::Shl, a, c) if let Some(c) = f.konst(c).filter(|c| *c < 32) => {
                work.push(times(a, 1 << c))
            }
            Op::Param(n) if k == 1 && by.is_none() => by = Some(n),
            _ => step = gcd(step, k),
        }
    }
    // By no index it is one pointer, and no table.
    let fits = step.is_multiple_of(4) && (4..0x1000).contains(&step);
    fits.then_some(Spread { start, by, step })
}

/// Where the tables start that `p` is loaded from, and the step of each.
fn tables(g: &Game, f: &Fun, p: V) -> Option<Vec<(u32, u32)>> {
    let Spread { start, by, step } = spread(f, p)?;
    let Some(n) = by else {
        return Some(vec![(start, step)]);
    };
    if g.held.contains(&f.key) || !g.called.contains(&f.key) {
        return None;
    }
    // Who isn't converted may call it with anything.
    let mut out = BTreeSet::new();
    for (k, h) in &g.values {
        let Ok(h) = h else {
            if goes(g, &g.blocks[k]).contains(&f.key) {
                return None;
            }
            continue;
        };
        for o in &h.ops {
            if let Op::Call(To::Fn(t), args) = o
                && *t == f.key
            {
                out.insert(start.wrapping_add(h.konst(*args.get(n)?)?));
            }
        }
    }
    Some(out.into_iter().map(|at| (at, step)).collect())
}

/// The words of the table at `start`, up to the next thing that anybody
/// mentions, and those right after it, to the first that is in no code.
fn entries(g: &Game, start: u32, step: u32) -> Option<(Vec<u32>, Vec<u32>)> {
    if !matches!(start >> 24, 8 | 9) || !start.is_multiple_of(4) {
        return None;
    }
    let end = *g.mentioned().range(start + 1..).next()?;
    let own: Option<Vec<u32>> = (start..end)
        .step_by(step as usize)
        .map(|a| g.word(a))
        .collect();
    let next = start + (end - start).next_multiple_of(step);
    let past = (next..).step_by(step as usize).map_while(|a| g.word(a));
    Some((
        own?,
        past.take_while(|k| g.blocks.contains_key(k)).collect(),
    ))
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}
