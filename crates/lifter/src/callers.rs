//! What the callers of a function show of it, where they are all known: it
//! is called by name, and its address is stored nowhere.

use crate::facts::Type;
use crate::game::Game;
use crate::mem::device;
use crate::simp::{mask, maybe_bits};
use crate::value::{Bin, Fun, Op, Term, To, V, W};
use codegen::func::{Func, Plan, exits};
use codegen::types::Ty;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;

/// Those of `blocks` whose address is somewhere in the cartridge, at any
/// byte: scripts pack theirs. Packed pictures and the like have bytes that
/// look like one; but what only could be packed may be a struct, so a whole
/// word that looks like one is.
pub fn held(rom: &[u8], blocks: &BTreeMap<u32, Func>) -> BTreeSet<u32> {
    let keys: HashSet<u32> = blocks.keys().copied().collect();
    let packed = packed(rom);
    let inside = |at: usize| {
        let before = packed.range(..=at).next_back();
        before.is_some_and(|(_, &end)| at + 4 <= end)
    };
    let word = |at: usize| u32::from_le_bytes(rom[at..at + 4].try_into().unwrap());
    (0..rom.len().saturating_sub(3))
        .into_par_iter()
        .map(|at| (at, word(at)))
        .filter(|&(at, w)| w >> 24 == 8 && keys.contains(&w) && (at % 4 == 0 || !inside(at)))
        .map(|x| x.1)
        .collect()
}

/// What the BIOS can unpack (LZ77) and a word of the cartridge points to:
/// where each starts and ends.
fn packed(rom: &[u8]) -> BTreeMap<usize, usize> {
    let words = rom.par_chunks_exact(4);
    let words = words.map(|w| u32::from_le_bytes(w.try_into().unwrap()));
    let at: BTreeSet<usize> = words
        .filter(|w| w >> 25 == 4 && w % 4 == 0)
        .map(|w| w as usize - 0x0800_0000)
        .collect();
    let of = |&at: &usize| Some((at, unpacks(rom, at)?.end));
    at.par_iter().filter_map(of).collect()
}

/// What is unpacked from `at`, if all of it can be.
fn unpacks(rom: &[u8], at: usize) -> Option<Range<usize>> {
    let head = rom.get(at..at + 4)?;
    let size = u32::from_le_bytes(head.try_into().unwrap()) as usize >> 8;
    // Less could be anything, and more fits no memory.
    if head[0] != 0x10 || !(0x20..=0x4_0000).contains(&size) {
        return None;
    }
    let (mut from, mut made) = (at + 4, 0);
    while made < size {
        let flags = *rom.get(from)?;
        from += 1;
        for bit in (0..8).rev() {
            if made >= size {
                break;
            }
            if flags >> bit & 1 == 0 {
                (from, made) = (from + 1, made + 1);
                continue;
            }
            let (a, b) = (*rom.get(from)? as usize, *rom.get(from + 1)? as usize);
            if (a & 15) << 8 | b >= made {
                return None;
            }
            (from, made) = (from + 2, made + (a >> 4) + 3);
        }
    }
    (from <= rom.len()).then_some(at..from)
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
    params: BTreeSet<(u32, usize)>,
    results: BTreeSet<u32>,
}

impl Memory {
    pub fn of(g: &Game) -> Memory {
        let fs: Vec<&Fun> = g.values.values().flatten().collect();
        let silent = (g.blocks.par_iter()).filter(|(k, _)| !matches!(g.values.get(k), Some(Ok(_))));
        let to: BTreeSet<u32> = silent.flat_map_iter(|(_, f)| goes(g, f)).collect();
        let seen = |k: &u32| g.called.contains(k) && !g.held.contains(k) && !to.contains(k);
        let sigs = g.sigs.iter().filter(|s| seen(s.0));
        let params = sigs.flat_map(|(&k, s)| (0..s.params.len()).map(move |n| (k, n)));
        let mut m = Memory {
            params: params.collect(),
            results: fs.iter().map(|f| f.key).collect(),
        };
        loop {
            let not = |f: &&Fun| -> (Vec<(u32, usize)>, bool) {
                let mut out = vec![];
                for &e in f.live_blocks().flat_map(|b| &f.blocks[b].effs) {
                    if let Op::Call(To::Fn(k), args) = &f.ops[e] {
                        let all = m.params.range((*k, 0)..=(*k, usize::MAX));
                        let sure = |n: usize| args.get(n).is_some_and(|&a| m.has(f, a));
                        out.extend(all.copied().filter(|p| !sure(p.1)));
                    }
                }
                let gives = f.live_blocks().all(|b| match &f.blocks[b].term {
                    Term::Ret(v) => v.first().is_some_and(|&v| m.has(f, v)),
                    _ => true,
                });
                (out, gives)
            };
            let all: Vec<_> = fs.par_iter().map(not).collect();
            let had = (m.params.len(), m.results.len());
            for (f, (params, gives)) in fs.iter().zip(all) {
                m.params.retain(|p| !params.contains(p));
                if !gives {
                    m.results.remove(&f.key);
                }
            }
            if had == (m.params.len(), m.results.len()) {
                return m;
            }
        }
    }

    /// Whether `v` is one.
    pub fn has(&self, f: &Fun, v: V) -> bool {
        f.konst(v) == Some(0) || f.in_memory(v, &|o| self.made(f, o), &mut BTreeSet::new())
    }

    /// Whether argument `n` of `k` is.
    pub fn given(&self, k: u32, n: usize) -> bool {
        self.params.contains(&(k, n))
    }

    fn made(&self, f: &Fun, o: &Op) -> bool {
        match o {
            Op::Param(n) => self.given(f.key, *n),
            Op::Call(To::Fn(k), _) => self.results.contains(k),
            _ => false,
        }
    }
}

/// The devices whose addresses the game's code passes, by function and
/// argument, and puts in the words of RAM that it knows the address of.
#[derive(Default)]
pub struct Devices {
    pub params: BTreeMap<(u32, usize), BTreeSet<u32>>,
    pub words: BTreeMap<u32, BTreeSet<u32>>,
}

/// An argument of a function, or a word of RAM.
type Spot = Result<(u32, usize), u32>;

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
                                .map(|(n, &a)| (Ok((*k, n)), d.at(f, a, &mut BTreeSet::new()))),
                        ),
                        Op::Store(W::W, a, x) if let Some(a) = f.konst(*a) => {
                            out.push((Err(a), d.at(f, *x, &mut BTreeSet::new())));
                        }
                        _ => {}
                    }
                }
                out.retain(|x| !x.1.is_empty());
                out
            };
            let all: Vec<_> = fs.par_iter().flat_map_iter(found).collect();
            let mut new = false;
            for (to, which) in all {
                let has = match to {
                    Ok(p) => d.params.entry(p).or_default(),
                    Err(a) => d.words.entry(a).or_default(),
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
    fn at(&self, f: &Fun, v: V, seen: &mut BTreeSet<V>) -> BTreeSet<u32> {
        let mut all = BTreeSet::new();
        if !seen.insert(v) {
            return all;
        }
        match &f.ops[v] {
            Op::Const(c) if device(*c, W::B) => {
                all.insert(*c);
            }
            Op::Param(n) => all.extend(self.params.get(&(f.key, *n)).into_iter().flatten()),
            Op::Load(W::W, a) if let Some(a) = f.konst(*a) => {
                all.extend(self.words.get(&a).into_iter().flatten());
            }
            Op::Copy(a) => return self.at(f, *a, seen),
            Op::Bin(Bin::Add, a, b) => {
                let by = f.konst(*b).unwrap_or(0);
                let from = self.at(f, *a, seen).into_iter().map(|x| x.wrapping_add(by));
                all.extend(from.filter(|&x| device(x, W::B)));
                all.extend(self.at(f, *b, seen));
            }
            Op::Sel(_, a, b) => {
                all = self.at(f, *a, seen);
                all.extend(self.at(f, *b, seen));
            }
            Op::Phi(from) => from.iter().for_each(|x| all.extend(self.at(f, x.1, seen))),
            _ => {}
        }
        all
    }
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
fn goes(g: &Game, f: &Func) -> Vec<u32> {
    let all = f.blocks.values().flat_map(|b| exits(g.ctx, b));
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
