//! Rules found by reading what the others left stuck.
//!
//! *Units.* A struct's bitfields live in a storage unit, and a scalar field
//! has bytes: an access of a whole unit, or of an aligned part of a unit or
//! field, is typed by the thing it is in, though it is no field by itself
//! (`x.a_b = x.a_b & !0xc | 8`, `t.data[4] = t.data[4] & !0xff | v`).
//!
//! *Layouts.* A datum of known size and no known type is laid out by the
//! accesses the whole game makes at its address: one stride is an array's
//! element, offsets are fields, each as wide as it is read and written.

use crate::facts::Doc;
use crate::tree::{Facts, K, Maker, Place, S, Step, T, X, int, read};
use crate::value::{Bin, Fun, Op, V, W};
use crate::world::World;
use codegen::types::Ty;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// The "bits" of a wanted access that may be any part of what is there.
pub const PART: (u8, u8) = (0xff, 0xff);

fn size(t: &Ty) -> u32 {
    match t {
        Ty::U8 | Ty::I8 => 1,
        Ty::U16 | Ty::I16 => 2,
        Ty::U32 | Ty::I32 => 4,
        // A pointer has no parts, an aggregate is walked into.
        _ => 0,
    }
}

/// An access of width `w`, `off` into the scalar `p` ends at: the whole of
/// it, or some of its bits.
pub fn part(p: &mut Place, t: &Ty, off: i64, w: W) -> bool {
    // Off unless asked for: it types an access by a name no one would
    // write (`x.a_b_c = .. << 8 | ..`), which counts as closed and reads
    // worse.
    if std::env::var("UNITS").is_err() {
        return false;
    }
    let (s, n) = (size(t) as i64, w.bytes() as i64);
    if off < 0 || off % n != 0 || off + n > s {
        return false;
    }
    p.ty = t.clone();
    p.bits = (n < s).then(|| (String::new(), 8 * off as u8, 8 * n as u8));
    true
}

/// The same, in the storage of the bitfields of struct `name`.
pub fn storage(w: &World, p: &mut Place, name: &str, off: i64, wd: W) -> bool {
    let Some(l) = w.names.typed.layout(name) else {
        return false;
    };
    for (f, o, t) in &l.fields {
        let at = off - *o as i64;
        if (0..size(t) as i64).contains(&at) && l.bits.iter().any(|b| b.storage == *f) {
            p.steps.push(Step::Field(f.clone(), *o));
            if part(p, t, at, wd) {
                return true;
            }
            p.steps.pop();
        }
    }
    false
}

impl Maker<'_> {
    /// The unit or field an access that is no field by itself is a part of.
    pub fn unit(&self, a: V, w: W) -> Option<Place> {
        self.place(a, Some((w, Some(PART))))
    }

    /// Whether the store `a` is the address of can be printed as one to a
    /// part: its place is printed twice, so no call may be inside. A call
    /// used twice has a variable in every program.
    fn once(&self, a: V, p: &Place) -> bool {
        let mut calls = false;
        crate::shape::walk_place(p, &mut |x| calls |= matches!(x.k, K::Call(..)));
        if !calls || !self.vars.is_empty() {
            return !calls;
        }
        let live = self.f.live();
        let uses = |v: V| {
            let ops = (0..self.f.ops.len())
                .filter(|&u| live[u])
                .map(|u| self.f.ops[u].uses());
            let ends = self.f.live_blocks().map(|b| self.f.blocks[b].term.uses());
            ops.chain(ends).flatten().filter(|&u| u == v).count()
        };
        let mut todo = vec![a];
        while let Some(v) = todo.pop() {
            match &self.f.ops[v] {
                Op::Call(..) if uses(v) < 2 => return false,
                Op::Call(..) | Op::Phi(_) => {}
                op => todo.extend(op.uses()),
            }
        }
        true
    }

    /// Whether a load or store that is no field by itself is a part of one.
    pub fn in_unit(&self, a: V, w: W, store: bool) -> bool {
        self.unit(a, w)
            .is_some_and(|p| !store || p.bits.is_none() || self.once(a, &p))
    }

    /// The part of a field or unit an access is, if it is one: the whole of
    /// it, and the part's lowest bit.
    fn part(&self, a: V, w: W) -> Option<(Place, u32)> {
        if self.place(a, Some((w, None))).is_some() {
            return None;
        }
        let mut p = self.unit(a, w)?;
        let (_, lo, _) = p.bits.take()?;
        Some((p, lo as u32))
    }

    /// What a load reads: `(unit >> lo) as u8` for a part.
    pub fn load(&self, a: V, w: W) -> X {
        let Some((p, lo)) = self.part(a, w) else {
            return read(self.access(a, w));
        };
        let x = self.to(read(p), &T::U32);
        let x = if lo == 0 {
            x
        } else {
            self.bin(Bin::Shr, x, int(lo))
        };
        self.to(x, &T::int(8 * w.bytes() as u8, false))
    }

    /// A store to a part: `unit = v << lo | unit & !mask`. The value comes
    /// first: a call in it may change the rest of the unit.
    pub fn part_store(&self, a: V, w: W, v: &dyn Fn(&T) -> X) -> Option<S> {
        let (p, lo) = self.part(a, w)?;
        if !self.once(a, &p) {
            return None;
        }
        let t = T::of(&p.ty)?;
        let v = self.to(v(&T::int(8 * w.bytes() as u8, false)), &T::U32);
        let keep = !(w.mask() << lo) & T::int(t.bits(), false).wrap(!0);
        let old = self.bin(Bin::And, self.to(read(p.clone()), &T::U32), int(keep));
        let new = match v.k {
            K::Int(0) => old,
            K::Int(c) => self.bin(Bin::Or, old, int(c << lo)),
            _ if lo == 0 => self.bin(Bin::Or, v, old),
            _ => self.bin(Bin::Or, self.bin(Bin::Shl, v, int(lo)), old),
        };
        Some(S::Store(p, self.to(new, &t)))
    }
}

/// One access of a datum: how far in, how wide, how its index scales.
type Seen = (u32, W, Option<u32>);

/// Types for the data that have a size and nothing else.
pub fn layouts(w: &World, facts: &Facts, fs: &[Fun]) -> Doc {
    let bare = |c: u32| match w.names.typed.global_at(c) {
        Some((a, Ty::Bytes(n))) if *n > 0 && !(4..8).contains(&(c >> 24)) => Some((a, *n)),
        _ => None,
    };
    let all: Vec<(u32, u32, Option<Seen>)> = fs
        .par_iter()
        .flat_map_iter(|f| {
            let m = Maker::new(w, f, facts, vec![]);
            let live = f.live();
            let mut out = vec![];
            for v in (0..f.ops.len()).filter(|&v| live[v]) {
                let (Op::Load(wd, a) | Op::Store(wd, a, _)) = f.ops[v] else {
                    continue;
                };
                let (terms, c, sp) = m.parts(a);
                if sp.is_some() || !(0..1 << 32).contains(&c) {
                    continue;
                }
                let Some((base, n)) = bare(c as u32) else {
                    continue;
                };
                // An index of two scales, or one with a pointer in it, says
                // nothing sure.
                let seen = match terms[..] {
                    [] => Some(None),
                    [(t, k)] if k > 0 && m.points(t).is_none() => Some(Some(k)),
                    _ => None,
                };
                out.push((base, n, seen.map(|k| (c as u32 - base, wd, k))));
            }
            out
        })
        .collect();
    let mut by: BTreeMap<(u32, u32), BTreeSet<Option<Seen>>> = BTreeMap::new();
    for (a, n, s) in all {
        by.entry((a, n)).or_default().insert(s);
    }
    let mut d = Doc::default();
    for ((a, n), s) in by {
        let sure = !s.contains(&None);
        let s: Vec<Seen> = s.into_iter().flatten().collect();
        let strides: BTreeSet<u32> = s.iter().filter_map(|s| s.2).collect();
        // One array, where every access agrees; else a struct of what is at
        // its fixed places.
        let array = match strides.first() {
            Some(&k) if sure && strides.len() == 1 && n % k == 0 => {
                fields(&s, k, true).map(|f| (k, f))
            }
            _ => None,
        };
        let fixed: Vec<Seen> = s.into_iter().filter(|s| s.2.is_none()).collect();
        let one = array.is_none();
        let Some((k, fs)) = array.or_else(|| Some((n, fields(&fixed, n, false)?))) else {
            continue;
        };
        let elem = match &fs[..] {
            [(0, t, _)] if size_of(t) == k => t.clone(),
            _ => {
                let t = format!("struct Data_{a:08x}");
                d.structs.insert(t.clone(), (k, fs));
                t
            }
        };
        let t = if one {
            elem
        } else {
            format!("{elem} [{}]", n / k)
        };
        d.globals
            .insert(a, (w.name(a).unwrap_or(format!("g_{a:08x}")), t));
    }
    d
}

fn size_of(t: &str) -> u32 {
    match t {
        "u8" => 1,
        "u16" => 2,
        _ => 4,
    }
}

/// The fields of a thing of `k` bytes, each as wide as its widest access (a
/// narrower one is a part of that; with `same`, there may be none).
fn fields(s: &[Seen], k: u32, same: bool) -> Option<Vec<(u32, String, String)>> {
    let mut at: BTreeMap<u32, W> = BTreeMap::new();
    for (o, wd, _) in s {
        let e = at.entry(o % k).or_insert(*wd);
        if same && *e != *wd {
            return None;
        }
        *e = (*e).max(*wd);
    }
    let mut out = vec![];
    let mut end = 0;
    for (o, wd) in at {
        if o < end {
            if same {
                return None;
            }
            continue;
        }
        end = o + wd.bytes();
        if o % wd.bytes() != 0 || end > k {
            return None;
        }
        out.push((
            o,
            ["u8", "u16", "u32"][wd as usize].to_string(),
            format!("f{o:x}"),
        ));
    }
    (!out.is_empty()).then_some(out)
}
