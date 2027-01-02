//! Values as expressions, and the type of each variable.
//!
//! Rust says every change of width or sign, so the same value can read well
//! or badly. An expression is made at the type its reader wants
//! ([`Maker::at`]), each operation at the type that needs the fewest casts,
//! and a variable has the type that needs the fewest over all its uses
//! ([`Maker::settle_types`]). One whose high bits nothing looks at may be
//! narrower than the register it was in.

use crate::facts::{Spot, Type};
use crate::game::Game;
use crate::shape::walk_all;
use crate::simp::{fits_signed, mask};
use crate::tree::{
    Callee, Did, K, Maker, Place, Root, S, Step, T, Var, X, address, int, not, read,
};
use crate::value::{B, Bin, Op, Rel, Term, To, V, W};
use codegen::types::Ty;
use std::collections::{BTreeMap, BTreeSet};

const INTS: [T; 6] = [T::U32, T::I32, T::U16, T::I16, T::U8, T::I8];

/// Something of the function that is printed by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Piece {
    /// An effect or a value with a variable, as a statement.
    Of(V),
    /// What a block ends with.
    End(B),
    /// What is set on the way from one block to another.
    Way(B, B),
}

/// How much there is to read past in an expression: its casts first.
fn cost(x: &X) -> usize {
    let mut n = 0;
    crate::shape::walk(x, &mut |x| {
        n += match &x.k {
            K::Cast(_) => 4,
            // A mask reads in hex, without a sign.
            K::Bin(Bin::And | Bin::Or | Bin::Xor, _, b) => match b.k {
                K::Int(c) if b.t.signed() && (c as i32) < 0 => 4,
                K::Int(_) => 1,
                _ => 0,
            },
            _ => 0,
        }
    });
    n
}

/// The first of the cheapest.
fn cheapest(v: impl IntoIterator<Item = X>) -> Option<X> {
    v.into_iter().min_by_key(cost)
}

fn op(o: Bin, a: X, b: X, t: T) -> X {
    X {
        k: K::Bin(o, Box::new(a), Box::new(b)),
        t,
    }
}

/// The low bits of a sum, a product, .. are those of its operands' low bits.
pub(crate) fn ring(o: Bin) -> bool {
    matches!(
        o,
        Bin::Add | Bin::Sub | Bin::Mul | Bin::And | Bin::Or | Bin::Xor
    )
}

fn bytes(w: W, signed: bool) -> T {
    T::int(8 * w.bytes() as u8, signed)
}

impl T {
    pub fn is_int(&self) -> bool {
        !matches!(self, T::Bool | T::Ptr(_))
    }
    fn key(&self) -> Option<u8> {
        INTS.iter().position(|t| t == self).map(|n| n as u8)
    }
}

/// `x` as a `t`: its low bits.
pub(crate) fn to(x: X, t: &T) -> X {
    if x.t == *t {
        return x;
    }
    if x.k == K::Unset {
        return X {
            k: K::Unset,
            t: t.clone(),
        };
    }
    if let K::Int(c) = x.k {
        return X {
            k: K::Int(t.wrap(c)),
            t: t.clone(),
        };
    }
    // A number as a pointer and back is the number.
    if let K::Cast(y) = &x.k
        && matches!((&x.t, t), (T::Ptr(_), t) if t.is_int())
    {
        return to(to((**y).clone(), &T::U32), t);
    }
    // A pointer as another is that of what the first was made from.
    if let K::Cast(y) = &x.k
        && matches!((&x.t, t), (T::Ptr(_), T::Ptr(_)))
    {
        return to((**y).clone(), t);
    }
    // A widening then a narrowing is the narrowing.
    if let K::Cast(y) = &x.k
        && y.t.bits() >= t.bits()
        && x.t.bits() >= t.bits()
        && *t != T::Bool
    {
        return to((**y).clone(), t);
    }
    X {
        k: K::Cast(Box::new(x)),
        t: t.clone(),
    }
}

/// Whether something read by its low bytes can be read whole. What a bare
/// pointer points at may be at any address; a struct and a global are where
/// their type may be.
fn as_wide(p: &Place) -> bool {
    !matches!(p.root, Root::Ptr(_)) || p.steps.iter().any(|s| matches!(s, Step::Field(..)))
}

/// A truth value or a pointer as a number.
fn num(x: X) -> X {
    match x.t {
        T::Bool | T::Ptr(_) => to(x, &T::U32),
        _ => x,
    }
}

/// `x`, or what it isn't, against a number.
fn against(r: Rel, x: X, c: u32) -> X {
    if x.t == T::Bool {
        match (r, c) {
            (Rel::Ne, 0) | (Rel::Eq, 1) => return x,
            (Rel::Eq, 0) | (Rel::Ne, 1) => return not(x),
            _ => {}
        }
    }
    let x = match x.t {
        T::Ptr(_) if c == 0 => x,
        _ => num(x),
    };
    let x = if x.t.wrap(c) == c { x } else { to(x, &T::U32) };
    let c = X {
        k: K::Int(c),
        t: x.t.clone(),
    };
    X {
        k: K::Rel(r, Box::new(x), Box::new(c)),
        t: T::Bool,
    }
}

impl Maker<'_> {
    /// The place an access at `v` is: typed, or so far off something nobody
    /// has described. `signed`: for the latter, how it is read, if it isn't
    /// in a struct: a field is one thing to the whole game.
    pub fn access(&self, v: V, w: W, signed: bool) -> Place {
        if let Some(p) = self.place(v, Some((w, None))) {
            return p;
        }
        let (base, mut steps, off) = match self.near(v) {
            Some((p, off)) => (address(p), vec![], off),
            None => self.parts_of(v),
        };
        steps.push(Step::Off(off));
        let signed = match self.bare_field(v, w) {
            Some((s, o)) => self.w.signed.contains(&(s, o, w)),
            None => signed,
        };
        Place {
            root: Root::Raw(Box::new(base)),
            steps,
            ty: bytes(w, signed).ty(),
            bits: None,
            load: Did::default(),
        }
    }

    /// Something wider at `v`, whose low part is what the load `e` reads.
    fn part(&self, e: V, v: V, w: W) -> Option<X> {
        self.wider(e, v, w).map(|p| self.read(e, p))
    }

    /// The place of that.
    pub(crate) fn wider(&self, e: V, v: V, w: W) -> Option<Place> {
        if self.place(v, Some((w, None))).is_some() {
            return None;
        }
        let wide = [W::H, W::W].into_iter().filter(|x| x.bytes() > w.bytes());
        let mut all = wide.filter_map(|x| self.place(v, Some((x, None))));
        let p = all.find(|p| !matches!(p.ty, Ty::Ptr(_)))?;
        (as_wide(&p) && self.even(e, v, self.w.size(&p.ty))).then_some(p)
    }

    /// Whether so much at once can be read at `v` where the load `e` is: the
    /// code reads or writes as much at what is that far off, too, on every
    /// way to there or on every way on from there.
    fn even(&self, e: V, v: V, size: u32) -> bool {
        let f = self.f;
        // What puts an address on a multiple of `size`, or off one.
        let rest = |v: V| {
            let s = self.sum(v);
            let mut of: Vec<(V, u32)> = (s
                .terms
                .iter()
                .map(|t| (t.0, t.1 % size))
                .filter(|t| t.1 > 0))
            .collect();
            of.sort_unstable();
            (of, (s.c + s.sp.unwrap_or(0) as i64).rem_euclid(size as i64))
        };
        let want = rest(v);
        if want.0.is_empty() {
            return want.1 == 0;
        }
        // Where it becomes another: what was done before is of the last one.
        let (mut made, mut work) = (BTreeSet::new(), vec![]);
        work.extend(want.0.iter().map(|t| t.0));
        let mut seen = BTreeSet::new();
        while let Some(v) = work.pop() {
            if f.ops[v].is_effect() || matches!(f.ops[v], Op::Phi(_)) {
                made.insert(v);
            } else if seen.insert(v) {
                work.extend(f.ops[v].uses());
            }
        }
        let live = self.live.get_or_init(|| f.live());
        // Whether what is done there ends the search, and with what.
        let met = |x: V| match f.ops[x] {
            _ if made.contains(&x) => Some(false),
            Op::Load(w, a) | Op::Store(w, a, _)
                if w.bytes() >= size && (live[x] || matches!(f.ops[x], Op::Store(..))) =>
            {
                (rest(a) == want).then_some(true)
            }
            _ => None,
        };
        let at = |b: B| f.blocks[b].effs.iter().position(|&x| x == e);
        let Some((here, i)) = f.live_blocks().find_map(|b| Some((b, at(b)?))) else {
            return false;
        };
        let effs = |b: B| &f.blocks[b].effs;
        let back = || {
            let preds = f.preds();
            let first = effs(here)[..i].iter().rev().find_map(|&x| met(x));
            self.always(
                here,
                first,
                &|b| match b == 0 || f.blocks[b].phis.iter().any(|p| made.contains(p)) {
                    true => vec![],
                    false => preds[b].clone(),
                },
                &|b| effs(b).iter().rev().find_map(|&x| met(x)),
                // It came in somewhere.
                true,
            )
        };
        let on = || {
            let first = effs(here)[i + 1..].iter().find_map(|&x| met(x));
            self.always(
                here,
                first,
                &|b| f.blocks[b].term.succs(),
                &|b| match f.blocks[b].phis.iter().any(|p| made.contains(p)) {
                    true => Some(false),
                    false => effs(b).iter().find_map(|&x| met(x)),
                },
                // It may stay there.
                false,
            )
        };
        back() || on()
    }

    /// Whether every way from `here` along `next` meets what is looked for;
    /// `first`: what the rest of `here` has; `has`: what a block has. A way
    /// that has no next ends without. `round`: whether one that goes round
    /// without end is as good as one that meets it.
    fn always(
        &self,
        here: B,
        first: Option<bool>,
        next: &dyn Fn(B) -> Vec<B>,
        has: &dyn Fn(B) -> Option<bool>,
        round: bool,
    ) -> bool {
        if let Some(met) = first {
            return met;
        }
        // Each block that has nothing, and where it leads.
        let (mut open, mut met) = (BTreeMap::new(), BTreeMap::new());
        let mut work = next(here);
        while let Some(b) = work.pop() {
            if open.contains_key(&b) || met.contains_key(&b) {
                continue;
            }
            match has(b) {
                Some(m) => {
                    met.insert(b, m);
                }
                None => {
                    let to = next(b);
                    work.extend(&to);
                    open.insert(b, to);
                }
            }
        }
        met.extend(open.keys().map(|&b| (b, round)));
        let all = |met: &BTreeMap<B, bool>, to: &[B]| !to.is_empty() && to.iter().all(|b| met[b]);
        loop {
            let turned = open.iter().filter(|(b, to)| all(&met, to) != met[*b]);
            let turned: Vec<B> = turned.map(|(&b, _)| b).collect();
            if turned.is_empty() {
                return all(&met, &next(here));
            }
            for b in turned {
                met.insert(b, !round);
            }
        }
    }

    /// The struct that `v` is in, and how far, where it is found by an index:
    /// what scales each has to be the size of an array's elements.
    fn near(&self, v: V) -> Option<(Place, i32)> {
        let s = self.sum(v);
        if s.sp.is_some() || s.terms.is_empty() {
            return None;
        }
        for (i, &(p, k)) in s.terms.iter().enumerate() {
            if k != 1 || p == v {
                continue;
            }
            let Some(t) = self.points(p).filter(|t| self.w.size(t) > 0) else {
                continue;
            };
            let mut terms = s.terms.clone();
            terms.remove(i);
            if terms.is_empty() {
                return None;
            }
            let size = self.w.size(&t);
            let root = Root::Ptr(Box::new(self.pointing(p, &t)));
            return match terms.iter().any(|t| t.1 % size == 0) {
                true => {
                    let all = Ty::Array(Box::new(t), crate::tree::DEEP);
                    let (mut p, off) = self.nearest(root, all, s.c, terms)?;
                    if let Some(Step::Idx(x, n)) = p.steps.first().cloned() {
                        p.steps[0] = Step::At(x, n);
                    }
                    Some((p, off))
                }
                false => self.nearest(root, t, s.c, terms),
            };
        }
        let c = u32::try_from(s.c).ok()?;
        let (a, t) = self.datum(v, c)?;
        self.nearest(Root::Global(a), t, (c - a) as i64, s.terms)
    }

    /// The struct that is so far into a `t`, by the last of the indexes.
    fn nearest(
        &self,
        root: Root,
        mut t: Ty,
        mut off: i64,
        mut terms: Vec<(V, u32)>,
    ) -> Option<(Place, i32)> {
        let types = &self.w.map.typed;
        let mut steps = vec![];
        loop {
            match &t {
                Ty::Named(_) if terms.is_empty() => {
                    let (ty, bits) = (t, None);
                    let p = Place {
                        root,
                        steps,
                        ty,
                        bits,
                        load: Did::default(),
                    };
                    return Some((p, off as i32));
                }
                Ty::Named(n) => {
                    let (_, all) = types.fields_of(n)?;
                    let mut at = all.iter().filter(|f| {
                        let size = types.size(&self.w.field(n, f.1, f.2)) as i64;
                        !f.3 && (f.1 as i64..f.1 as i64 + size).contains(&off)
                    });
                    // Of a union's nobody knows which.
                    let (f, None) = (at.next()?, at.next()) else {
                        return None;
                    };
                    steps.push(Step::Field(f.0.to_string(), f.1));
                    off -= f.1 as i64;
                    t = self.w.field(n, f.1, f.2);
                }
                Ty::Array(e, n) => {
                    let size = types.size(e);
                    let by = |x: &(V, u32)| size > 0 && x.1.is_multiple_of(size);
                    let (here, rest): (Vec<_>, Vec<_>) = terms.into_iter().partition(by);
                    let c = off.checked_div_euclid(size as i64)?;
                    if here.is_empty() && !(0..*n as i64).contains(&c) {
                        return None;
                    }
                    let here: Vec<_> = here.iter().map(|&(v, k)| (v, k / size)).collect();
                    steps.push(Step::Idx(self.total(&here, c as u32), size));
                    off = off.rem_euclid(size as i64);
                    terms = rest;
                    t = (**e).clone();
                }
                _ => return None,
            }
        }
    }

    /// What the load `e` of `p` gives.
    fn read(&self, e: V, mut p: Place) -> X {
        p.load = self.did(e);
        read(p)
    }

    /// The struct and the offset of what is at `v`, where the struct is known
    /// and the field isn't.
    pub(crate) fn bare_field(&self, v: V, w: W) -> Option<(String, u32)> {
        let s = self.sum(v);
        let ([(p, 1)], None, 0..0x1_0000) = (&s.terms[..], s.sp, s.c) else {
            return None;
        };
        match self.points(*p)? {
            Ty::Named(n) if self.place(v, Some((w, None))).is_none() => Some((n, s.c as u32)),
            _ => None,
        }
    }

    /// An address nobody has described: a start, what is scaled, a number.
    fn parts_of(&self, v: V) -> (X, Vec<Step>, i32) {
        let mut s = self.sum(v);
        let (base, mut off) = self.base(v, &mut s);
        let mut steps = vec![];
        for (t, k) in s.terms {
            // `p[i + 2]`, with the 2 in the offset.
            let mut x = self.x(t);
            if let K::Bin(o @ (Bin::Add | Bin::Sub), a, b) = &x.k
                && let K::Int(c) = b.k
                && x.t.bits() == 32
            {
                let c = if *o == Bin::Add { c } else { c.wrapping_neg() };
                off = off.wrapping_add(c.wrapping_mul(k) as i32);
                x = (**a).clone();
            }
            steps.push(Step::At(num(x), k));
        }
        (base, steps, off)
    }

    /// An element of a table at a known address, as a number.
    fn element(&self, v: V) -> Option<X> {
        let s = self.sum(v);
        if s.sp.is_some()
            || s.terms.is_empty()
            || !crate::game::pointer(s.c as u32)
            || self.number(v)
        {
            return None;
        }
        let (base, steps, off) = self.parts_of(v);
        let x = X {
            k: K::Addr(Box::new(Place {
                root: Root::Raw(Box::new(base)),
                steps,
                ty: Ty::U8,
                bits: None,
                load: Did::default(),
            })),
            t: T::U32,
        };
        Some(if off == 0 {
            x
        } else {
            plus(x, off as u32, &T::U32)
        })
    }

    /// What an address nobody has described starts from, taken out of its
    /// sum, and the constant part.
    fn base(&self, v: V, s: &mut crate::tree::Sum) -> (X, i32) {
        let c = s.c as u32;
        if let Some(o) = s.sp {
            let at = o.wrapping_add(c as i32);
            let objs = &self.f.objs;
            let within = |o: i32| objs.iter().position(|b| b.contains(o));
            let Some(i) = within(at).or(within(o)).or_else(|| self.f.past(o)) else {
                self.unsaid.replace(Some("a stack address".into()));
                return (int(0), 0);
            };
            let whole = Place {
                root: Root::Local(i),
                steps: vec![],
                ty: self.obj_ty[i].clone(),
                bits: None,
                load: Did::default(),
            };
            return (address(whole), at - objs[i].off);
        }
        if let Some((a, t)) = self.datum(v, c) {
            let p = self.path(Root::Global(a), &t, 0, vec![], None);
            if let Some(p) = p {
                return (address(p), (c - a) as i32);
            }
        }
        if crate::game::pointer(c) {
            return (int(c), 0);
        }
        // The likeliest pointer of those not scaled.
        let rank = |v: V| match self.f.ops[v] {
            _ if self.points(v).is_some() => 0,
            _ if self.maybe[v] >> 24 == 0 => 3,
            Op::Load(W::W, _) | Op::Call(..) => 1,
            _ => 2,
        };
        let one = (0..s.terms.len())
            .filter(|&i| s.terms[i].1 == 1)
            .min_by_key(|&i| rank(s.terms[i].0));
        match one {
            Some(i) => {
                let v = s.terms.remove(i).0;
                let x = self.x(v);
                let x = if x.t == T::Bool { num(x) } else { x };
                // 32 bits wide: an address is.
                let wide = if x.t.signed() { T::I32 } else { T::U32 };
                let x = if x.t.bits() < 32 { to(x, &wide) } else { x };
                (x, c as i32)
            }
            None => (int(c), 0),
        }
    }

    /// The sum of what is scaled, and a number.
    pub(crate) fn total(&self, terms: &[(V, u32)], c: u32) -> X {
        if let [(v, 1)] = terms {
            let x = num(self.x(*v));
            if c == 0 {
                return x;
            }
            // In its own type where that holds the sum.
            let top = self.maybe[*v] as u64 + c as u64;
            if !x.t.signed() && top >> x.t.bits() == 0 {
                let n = to(int(c), &x.t);
                let t = x.t.clone();
                return op(Bin::Add, x, n, t);
            }
        }
        let sum = |t: &T| {
            let mut s: Option<X> = None;
            for &(v, k) in terms {
                let mut y = self.at(v, t);
                if k != 1 {
                    y = op(Bin::Mul, y, to(int(k), t), t.clone());
                }
                s = Some(match s {
                    None => y,
                    Some(s) => op(Bin::Add, s, y, t.clone()),
                });
            }
            match s {
                None => to(int(c), t),
                Some(s) if c == 0 => s,
                Some(s) => plus(s, c, t),
            }
        };
        if terms.is_empty() {
            return int(c);
        }
        cheapest([T::U32, T::I32].iter().map(sum)).unwrap()
    }

    /// Whether `v`'s word is that of some `t`.
    fn holds(&self, v: V, t: &T) -> bool {
        let n = t.bits();
        match t {
            T::Ptr(_) => false,
            _ if n == 32 => true,
            _ if t.signed() => fits_signed(self.f, &self.maybe, v, n, &mut vec![]),
            _ => self.maybe[v] >> n == 0 && !matches!(self.f.ops[v], Op::Undef(_)),
        }
    }

    /// `v` in the type it has by itself.
    pub fn x(&self, v: V) -> X {
        if let Some(&n) = self.var.get(&v) {
            return X {
                k: K::Var(n),
                t: self.vars[n].t.clone(),
            };
        }
        if let Some(x) = self.made.borrow().get(&(v, u8::MAX)) {
            return x.clone();
        }
        let x = self.whole(v);
        self.made.borrow_mut().insert((v, u8::MAX), x.clone());
        x
    }

    /// The same, made afresh even where `v` has a variable.
    pub(crate) fn whole(&self, v: V) -> X {
        let old = self.making.replace(Some(v));
        let x = self.natural(v);
        self.making.set(old);
        x
    }

    /// `v` as a `t`: all of it if that holds it, else its low bits.
    pub fn at(&self, v: V, t: &T) -> X {
        if let Some(&n) = self.var.get(&v) {
            let x = X {
                k: K::Var(n),
                t: self.vars[n].t.clone(),
            };
            return if *t == T::Bool {
                self.truth(v)
            } else {
                to(x, t)
            };
        }
        let Some(key) = t.key() else {
            return self.fresh_at(v, t);
        };
        if let Some(x) = self.made.borrow().get(&(v, key)) {
            return x.clone();
        }
        let x = self.fresh_at(v, t);
        self.made.borrow_mut().insert((v, key), x.clone());
        x
    }

    /// The same, made afresh even where `v` has a variable.
    fn fresh_at(&self, v: V, t: &T) -> X {
        let x = self.whole(v);
        match t {
            T::Bool if x.t == T::Bool => x,
            T::Bool if self.f.konst(v).is_some() => self.truth(v),
            T::Bool => against(Rel::Ne, x, 0),
            T::Ptr(_) => to(x, t),
            _ => {
                let old = self.making.replace(Some(v));
                let low = self.low(v, t);
                self.making.set(old);
                cheapest([Some(to(x, t)), low].into_iter().flatten()).unwrap()
            }
        }
    }

    /// `v`'s low bits by what it is made of, each part cut down already.
    fn low(&self, v: V, t: &T) -> Option<X> {
        let f = self.f;
        let n = t.bits();
        Some(match f.ops[v] {
            Op::Copy(a) => self.at(a, t),
            Op::Bin(o, a, b) if ring(o) && !self.truths(a, b) => self.ring(o, a, b, t),
            Op::Bin(Bin::Shl, a, b) if f.konst(b).is_some_and(|k| k < n as u32) => {
                op(Bin::Shl, self.at(a, t), self.x(b), t.clone())
            }
            Op::Not(a) => X {
                k: K::Not(Box::new(self.at(a, t))),
                t: t.clone(),
            },
            Op::Neg(a) => {
                let s = T::int(n, true);
                let x = X {
                    k: K::Neg(Box::new(self.at(a, &s))),
                    t: s,
                };
                to(x, t)
            }
            Op::Load(w, a) if 8 * w.bytes() as u8 == n => {
                if let Some(x) = self.part(v, a, w) {
                    return Some(to(x, t));
                }
                to(self.read(v, self.access(a, w, t.signed())), t)
            }
            Op::Bits {
                v: x, lo: 0, n: k, ..
            } if k >= n => self.at(x, t),
            Op::Bits { v: x, lo, n: k, .. } if k >= n => {
                let x = self.at(x, &T::U32);
                to(op(Bin::Shr, x, int(lo as u32), T::U32), t)
            }
            Op::Sel(c, a, b) => X {
                k: K::If(
                    Box::new(self.truth(c)),
                    Box::new(self.at(a, t)),
                    Box::new(self.at(b, t)),
                ),
                t: t.clone(),
            },
            _ => return None,
        })
    }

    /// A sum, product, .. worked out in `t`.
    fn ring(&self, o: Bin, a: V, b: V, t: &T) -> X {
        if o == Bin::Add
            && let Some(c) = self.f.konst(b)
            && self.datum(b, c).is_none()
        {
            // How far it is from where a global is.
            let from = c.wrapping_neg();
            if t.bits() == 32 && self.w.global_at(from).is_some() {
                return op(Bin::Sub, self.at(a, t), to(self.konst(from), t), t.clone());
            }
            return plus(self.at(a, t), c, t);
        }
        // A number is that here, whatever else has the same.
        let side = |v: V| match self.f.konst(v) {
            Some(c) if o != Bin::Add && o != Bin::Sub => to(self.digits(c), t),
            _ => self.at(v, t),
        };
        op(o, side(a), side(b), t.clone())
    }

    /// Whether two values are both truth values.
    fn truths(&self, a: V, b: V) -> bool {
        self.x(a).t == T::Bool && self.x(b).t == T::Bool
    }

    /// The types `ok` allows, those of 32 bits first, and of them the one
    /// with the sign that `near` has.
    fn types(&self, near: &[V], ok: impl Fn(&T) -> bool) -> Vec<T> {
        let signed = near.iter().any(|&v| self.x(v).t.signed());
        let mut all = INTS.to_vec();
        if signed {
            all.swap(0, 1);
        }
        all.retain(|t| ok(t));
        all
    }

    fn natural(&self, v: V) -> X {
        let f = self.f;
        match &f.ops[v] {
            Op::Const(c) if self.number(v) => self.digits(*c),
            Op::Const(c) => self.konst(*c),
            Op::Undef(_) => X {
                k: K::Unset,
                t: T::U32,
            },
            Op::Copy(a) => self.x(*a),
            Op::Not(a) => cheapest(self.types(&[*a], |t| t.bits() == 32).iter().map(|t| X {
                k: K::Not(Box::new(self.at(*a, t))),
                t: t.clone(),
            }))
            .unwrap(),
            Op::Neg(a) => X {
                k: K::Neg(Box::new(self.at(*a, &T::I32))),
                t: T::I32,
            },
            Op::LNot(a) => against(Rel::Eq, self.x(*a), 0),
            Op::Sp(_) => self.pointer(v).unwrap_or_else(|| {
                // Nothing of its object is there: the object, and so far on.
                let mut s = self.sum(v);
                let (base, off) = self.base(v, &mut s);
                plus(to(base, &T::U32), off as u32, &T::U32)
            }),
            Op::Bin(Bin::Add, a, b) => match self.points(v).and_then(|_| self.pointer(v)) {
                Some(x) => x,
                None => {
                    let sum = self.arith(v, Bin::Add, *a, *b);
                    cheapest(self.element(v).into_iter().chain([sum])).unwrap()
                }
            },
            Op::Bin(o, a, b) => self.arith(v, *o, *a, *b),
            Op::Rel(r, a, b) => self.compare(*r, *a, *b),
            Op::Sel(c, a, b) => self.choose(*c, *a, *b),
            Op::Bits {
                v: x,
                lo,
                n,
                signed,
            } => self.bits(*x, *lo, *n, *signed),
            Op::Load(w, a) => {
                if let Some(x) = self.part(v, *a, *w) {
                    return to(x, &bytes(*w, false));
                }
                let r = self.read(v, self.access(*a, *w, false));
                // A signed field read without its sign.
                if r.t.signed() && r.t != T::I32 {
                    to(r.clone(), &T::int(r.t.bits(), false))
                } else {
                    r
                }
            }
            Op::Call(to, args) => self.call(v, to, args),
            Op::Nth(c, n) => X {
                k: K::Nth(Box::new(self.x(*c)), *n),
                t: T::U32,
            },
            op @ (Op::Carry(..)
            | Op::Over(..)
            | Op::ShCarry { .. }
            | Op::Entry(_)
            | Op::Phi(_)
            | Op::Param(_)
            | Op::Store(..)) => {
                let what = format!("{op:?}").split('(').next().unwrap().to_string();
                self.unsaid.replace(Some(what));
                int(0xbad)
            }
        }
    }

    /// An address that types explain.
    fn pointer(&self, v: V) -> Option<X> {
        self.place(v, None).map(address)
    }

    fn arith(&self, v: V, o: Bin, a: V, b: V) -> X {
        let logic = |k: fn(Box<X>, Box<X>) -> K| X {
            k: k(Box::new(self.x(a)), Box::new(self.x(b))),
            t: T::Bool,
        };
        let shift = self.f.konst(b);
        let short = |t: &T| t.bits() == 32 || shift.is_some_and(|k| k < t.bits() as u32);
        match o {
            Bin::And if self.truths(a, b) => logic(K::And),
            Bin::Or if self.truths(a, b) => logic(K::Or),
            Bin::Xor if self.truths(a, b) => logic(|a, b| K::Rel(Rel::Ne, a, b)),
            _ if ring(o) => {
                let ts = self.types(&[a, b], |t| self.holds(v, t));
                cheapest(ts.iter().map(|t| self.ring(o, a, b, t))).unwrap()
            }
            Bin::Shl => {
                let ts = self.types(&[a], |t| self.holds(v, t) && short(t));
                let one = |t: &T| op(o, self.at(a, t), num(self.x(b)), t.clone());
                cheapest(ts.iter().map(one)).unwrap()
            }
            Bin::Shr | Bin::Sar => {
                let ok = |t: &T| t.signed() == (o == Bin::Sar) && self.holds(a, t) && short(t);
                let one = |t: &T| op(o, self.at(a, t), num(self.x(b)), t.clone());
                cheapest(self.types(&[a], ok).iter().map(one)).unwrap()
            }
            Bin::UDiv | Bin::URem => {
                let ok = |t: &T| !t.signed() && self.holds(a, t) && self.holds(b, t);
                let one = |t: &T| op(o, self.at(a, t), self.at(b, t), t.clone());
                cheapest(self.types(&[], ok).iter().map(one)).unwrap()
            }
            _ => {
                let t = match o {
                    Bin::SDiv | Bin::SRem | Bin::MulHiS => T::I32,
                    _ => T::U32,
                };
                op(o, self.at(a, &t), self.at(b, &t), t)
            }
        }
    }

    fn compare(&self, r: Rel, a: V, b: V) -> X {
        let f = self.f;
        // A bit or a few of a word that a struct says are a field.
        if let (Op::Bin(Bin::And, l, m), Some(c)) = (&f.ops[a], f.konst(b))
            && !self.var.contains_key(&a)
            && !self.var.contains_key(l)
            && let (Some(m), Op::Load(w, addr)) = (f.konst(*m), &f.ops[*l])
            && matches!(r, Rel::Eq | Rel::Ne)
            && m != 0
        {
            let (lo, n) = (m.trailing_zeros() as u8, m.count_ones() as u8);
            if m >> lo == mask(n)
                && c & !m == 0
                && let Some(p) = self.place(*addr, Some((*w, Some((lo, n)))))
            {
                return against(r, self.read(*l, p), c >> lo);
            }
        }
        let (x, y) = (self.x(a), self.x(b));
        let same = matches!(r, Rel::Eq | Rel::Ne);
        if x.t == T::Bool && f.konst(b).is_some_and(|c| c < 2) && same {
            return against(r, x, f.konst(b).unwrap());
        }
        let rel = |r: Rel, x: X, y: X| X {
            k: K::Rel(r, Box::new(x), Box::new(y)),
            t: T::Bool,
        };
        if same && matches!(x.t, T::Ptr(_)) && f.konst(b) == Some(0) {
            return against(r, x, 0);
        }
        if same && x.t == y.t && !x.t.is_int() {
            return rel(r, x, y);
        }
        let high = self.maybe[a].max(self.maybe[b]) >> 31 == 0;
        let low = |t: &T| self.maybe[a].max(self.maybe[b]) as u64 >> t.bits() == 0;
        let ok = |t: &T| {
            let both = self.holds(a, t) && self.holds(b, t);
            match r {
                Rel::Eq | Rel::Ne => both || low(t),
                // With no sign bit set, either way of comparing says the same.
                Rel::Slt | Rel::Sle => both && (t.signed() || high),
                Rel::Ult | Rel::Ule => both && (!t.signed() || high),
            }
        };
        // Its operands' own types first.
        let mut ts = self.types(&[a, b], ok);
        ts.sort_by_key(|t| if *t == x.t { 0 } else { 1 + (*t != y.t) as u8 });
        let one = |t: &T| {
            let r = match (r, t.signed()) {
                (Rel::Ult | Rel::Slt, s) => [Rel::Ult, Rel::Slt][s as usize],
                (Rel::Ule | Rel::Sle, s) => [Rel::Ule, Rel::Sle][s as usize],
                (r, _) => r,
            };
            rel(r, self.at(a, t), self.at(b, t))
        };
        cheapest(ts.iter().map(one)).unwrap()
    }

    fn choose(&self, c: V, a: V, b: V) -> X {
        let c = self.truth(c);
        let pick = |t: &T| X {
            k: K::If(
                Box::new(c.clone()),
                Box::new(self.at(a, t)),
                Box::new(self.at(b, t)),
            ),
            t: t.clone(),
        };
        let (x, y) = (self.x(a).t, self.x(b).t);
        let none = |v: V| self.f.konst(v) == Some(0);
        if matches!(x, T::Ptr(_)) && (x == y || none(b)) || x == T::Bool && y == T::Bool {
            return pick(&x);
        }
        if matches!(y, T::Ptr(_)) && none(a) {
            return pick(&y);
        }
        let ts = self.types(&[a, b], |t| self.holds(a, t) && self.holds(b, t));
        cheapest(ts.iter().map(pick)).unwrap()
    }

    /// Bits `lo..lo + n` of `x`.
    fn bits(&self, x: V, lo: u8, n: u8, signed: bool) -> X {
        // A field of a loaded word.
        if !self.var.contains_key(&x)
            && let Op::Load(w, a) = &self.f.ops[x]
        {
            if lo == 0 && n == 8 * w.bytes() as u8 {
                if let Some(x) = self.part(x, *a, *w) {
                    return to(x, &T::int(n, signed));
                }
                return to(
                    self.read(x, self.access(*a, *w, signed)),
                    &T::int(n, signed),
                );
            }
            if !signed && let Some(p) = self.place(*a, Some((*w, Some((lo, n))))) {
                return self.read(x, p);
            }
        }
        if lo == 0 && matches!(n, 8 | 16) {
            return self.at(x, &T::int(n, signed));
        }
        let down = |t: &T| {
            let o = if t.signed() { Bin::Sar } else { Bin::Shr };
            match lo {
                0 => self.at(x, t),
                _ => op(o, self.at(x, t), int(lo as u32), t.clone()),
            }
        };
        let top = lo + n;
        // Up to a type's own top bit: a shift does it.
        let whole = T::int(top, signed);
        if whole.bits() == top {
            return down(&whole);
        }
        if signed {
            let up = op(Bin::Shl, self.at(x, &T::I32), int(32 - top as u32), T::I32);
            return op(Bin::Sar, up, int(32 - n as u32), T::I32);
        }
        let ts = self.types(&[], |t| !t.signed() && t.bits() > top);
        let one = |t: &T| op(Bin::And, down(t), to(int(mask(n)), t), t.clone());
        cheapest(ts.iter().map(one)).unwrap()
    }

    fn call(&self, v: V, f: &To, args: &[V]) -> X {
        let (c, t) = match f {
            To::Fn(k) => (Callee::Fn(*k), self.ret_t(*k)),
            To::Ptr(p) => (Callee::Ptr(Box::new(self.at(*p, &T::U32))), T::U32),
            To::Swi(n) => {
                let all = (self.f.at.get(&v)).is_some_and(|at| self.f.seen.bios.contains_key(at));
                (Callee::Bios(*n), if all { T::Words(4) } else { T::U32 })
            }
            To::Wait(w, at) => (Callee::Wait(*w, *at), T::U32),
            To::Cpu(c) => (Callee::Cpu(*c), T::U32),
        };
        let real = match f {
            To::Ptr(p) => self.arity(v, *p).unwrap_or(args.len()),
            _ => args.len(),
        };
        let want = |i: usize| match f {
            To::Fn(k) => self.param_t(*k, i),
            _ => T::U32,
        };
        let args = (args.iter().take(real).enumerate())
            .map(|(i, &a)| self.at(a, &want(i)))
            .collect();
        X {
            k: K::Call(
                c,
                args,
                Did {
                    of: Some(v),
                    asks: false,
                },
            ),
            t,
        }
    }

    /// A number, or the function that it is the address of: hardly a number
    /// is that, and C hides it well, in two halves or behind a `^`.
    fn digits(&self, c: u32) -> X {
        if c & 1 == 1 && (0x0800_0000..0x0a00_0000).contains(&c) && self.w.sigs.contains_key(&c) {
            return X {
                k: K::Func(c),
                t: T::U32,
            };
        }
        int(c)
    }

    fn konst(&self, c: u32) -> X {
        let n = self.digits(c);
        if !matches!(n.k, K::Func(_))
            && let Some((a, t)) = self.w.datum(c)
            && let Some(p) = self.path(Root::Global(a), &t, (c - a) as i64, vec![], None)
        {
            return address(p);
        }
        n
    }

    pub fn truth(&self, v: V) -> X {
        if let Some(c) = self.f.konst(v) {
            return X {
                k: K::Int((c != 0) as u32),
                t: T::Bool,
            };
        }
        against(Rel::Ne, self.x(v), 0)
    }

    /// A function's result as its callers see it. Truth values only where
    /// the C type says so *and* the body was seen to give 0 or 1; the
    /// caller can't tell here, so `bool8` and `bool32` stay integers.
    pub fn ret_t(&self, k: u32) -> T {
        Maker::ret_of(self.w, k)
    }
    pub fn param_t(&self, k: u32, n: usize) -> T {
        Maker::param_of(self.w, k, n)
    }
    pub fn ret_of(w: &Game, k: u32) -> T {
        let many = w.sigs.get(&k).map_or(0, |s| s.gives.len());
        if many > 1 {
            return T::Words(many as u8);
        }
        // One that gives something all the same.
        let t = w.returns(k).filter(|t| !t.is_void());
        if w.bits.get(&k) == Some(&1) && t.is_none_or(|t| t.c.starts_with("bool")) {
            return T::Bool;
        }
        t.map_or(T::U32, |t| t_of(w, t))
    }
    pub fn param_of(w: &Game, k: u32, n: usize) -> T {
        w.param(k, n).map_or(T::U32, |t| t_of(w, t))
    }

    // ---- the types of variables ----

    /// How many low bits of each value anything looks at.
    pub(crate) fn needed(&self) -> Vec<u8> {
        let f = self.f;
        let live = f.live();
        let mut n = vec![0u8; f.ops.len()];
        let mut ends = vec![];
        for b in f.live_blocks() {
            let bits = match &f.blocks[b].term {
                Term::Ret(_) => match self.ret_t(f.key) {
                    T::Bool => 32,
                    t => t.bits(),
                },
                _ => 32,
            };
            ends.extend(f.blocks[b].term.uses().into_iter().map(|v| (v, bits)));
        }
        let mut changed = true;
        let up = |n: &mut Vec<u8>, v: V, b: u8| {
            let more = n[v] < b;
            n[v] = n[v].max(b);
            more
        };
        for (v, b) in ends {
            up(&mut n, v, b);
        }
        while changed {
            changed = false;
            for u in (0..f.ops.len()).rev().filter(|&u| live[u]) {
                let own = n[u];
                let all: Vec<(V, u8)> = match &f.ops[u] {
                    Op::Copy(a) | Op::Not(a) | Op::Neg(a) => vec![(*a, own)],
                    Op::Phi(a) => a.iter().map(|x| (x.1, own)).collect(),
                    Op::Bin(Bin::And, a, b) if f.konst(*b).is_some() => {
                        let top = 32 - f.konst(*b).unwrap().leading_zeros() as u8;
                        vec![(*a, own.min(top))]
                    }
                    Op::Bin(o, a, b) if ring(*o) => vec![(*a, own), (*b, own)],
                    Op::Bin(Bin::Shl, a, b) if f.konst(*b).is_some_and(|k| k < 32) => {
                        vec![(*a, own.saturating_sub(f.konst(*b).unwrap() as u8))]
                    }
                    Op::Sel(c, a, b) => vec![(*c, 32), (*a, own), (*b, own)],
                    Op::Bits { v, lo: 0, n, .. } => vec![(*v, own.min(*n))],
                    Op::Store(w, a, x) => vec![(*a, 32), (*x, 8 * w.bytes() as u8)],
                    Op::Call(To::Fn(k), args) => {
                        let want = |i: usize| match self.param_t(*k, i) {
                            T::Bool => 32,
                            t => t.bits(),
                        };
                        args.iter()
                            .enumerate()
                            .map(|(i, &a)| (a, want(i)))
                            .collect()
                    }
                    o => o.uses().into_iter().map(|a| (a, 32)).collect(),
                };
                for (v, b) in all {
                    changed |= up(&mut n, v, b);
                }
            }
        }
        n
    }

    /// `v`, known to point at a `t`: a call whose result's type hangs on an
    /// argument gives a number.
    pub(crate) fn pointing(&self, v: V, t: &Ty) -> X {
        let x = self.x(v);
        let to_ = match t {
            Ty::Array(e, _) => T::Ptr((**e).clone()),
            t => T::Ptr(t.clone()),
        };
        match x.t {
            T::Ptr(_) => x,
            _ => to(x, &to_),
        }
    }

    /// The type a variable for `v` starts with: what is known, else one
    /// that holds it.
    pub(crate) fn var_t(&self, v: V) -> T {
        if let Op::Call(To::Fn(k), _) = self.f.ops[v]
            && let t @ T::Words(_) = self.ret_t(k)
        {
            return t;
        }
        if let Some(t) = self.points(v) {
            return match t {
                Ty::Array(e, _) if !matches!(self.f.ops[v], Op::Load(..)) => T::Ptr(*e),
                t => T::Ptr(t),
            };
        }
        if let Some(t) = self.given_t(v) {
            return t;
        }
        match &self.f.ops[v] {
            Op::Phi(_) => {
                let small = |t: &&T| t.bits() < 32 && self.holds(v, t);
                let order = [T::U8, T::I8, T::U16, T::I16];
                let signed = T::int(32, self.signed_use(v));
                order.iter().find(small).cloned().unwrap_or(signed)
            }
            _ => match self.whole(v).t {
                T::Ptr(_) if self.plain.contains(&v) => T::U32,
                t => t,
            },
        }
    }

    /// The width and sign someone gave `v`, where it fits them.
    fn given_t(&self, v: V) -> Option<T> {
        let t = self.given.get(&v).and_then(|t| T::of(t.ty.as_ref()?))?;
        (t.is_int() && self.can_be(v, &t)).then_some(t)
    }

    /// Whether a `t` keeps all of `v` that anything looks at.
    fn can_be(&self, v: V, t: &T) -> bool {
        match t {
            T::Bool => self.is_truth(v, &mut BTreeSet::new()),
            T::Ptr(_) => false,
            _ => self.need[v] <= t.bits() || self.holds(v, t),
        }
    }

    fn is_truth(&self, v: V, seen: &mut BTreeSet<V>) -> bool {
        if !seen.insert(v) {
            return true;
        }
        match &self.f.ops[v] {
            Op::Const(c) => *c < 2,
            Op::Rel(..) | Op::LNot(_) => true,
            Op::Bin(Bin::And | Bin::Or | Bin::Xor, a, b) | Op::Sel(_, a, b) => {
                self.is_truth(*a, seen) && self.is_truth(*b, seen)
            }
            Op::Phi(a) => a.iter().all(|x| self.is_truth(x.1, seen)),
            Op::Call(To::Fn(k), _) => self.ret_t(*k) == T::Bool,
            _ => false,
        }
    }

    /// Whether something compares or shifts `v` as signed.
    fn signed_use(&self, v: V) -> bool {
        self.f.ops.iter().any(|o| match o {
            Op::Rel(Rel::Slt | Rel::Sle, a, b) => {
                let near =
                    |x: V| x == v || matches!(self.f.ops[x], Op::Bin(Bin::Add, y, _) if y == v);
                near(*a) || near(*b)
            }
            Op::Bin(Bin::Sar | Bin::SDiv | Bin::SRem, a, _) => *a == v,
            _ => false,
        })
    }

    /// Whether the type of a variable with these values isn't ours to pick.
    fn fixed(&self, n: Var, of: &[V]) -> bool {
        self.vars[n].param.is_some()
            || matches!(self.vars[n].t, T::Ptr(_) | T::Words(_))
            || of.iter().any(|&v| self.given_t(v).is_some())
    }

    /// The type one variable for the values of two would have.
    pub(crate) fn one_type(&self, a: Var, va: &[V], b: Var, vb: &[V]) -> Option<T> {
        let (x, y) = (&self.vars[a].t, &self.vars[b].t);
        if x == y {
            return Some(x.clone());
        }
        let all = |t: &T| va.iter().chain(vb).all(|&v| self.can_be(v, t));
        match (self.fixed(a, va), self.fixed(b, vb)) {
            (true, true) => None,
            (true, _) => all(x).then(|| x.clone()),
            (_, true) => all(y).then(|| y.clone()),
            _ => Some(T::int(32, x.signed() || y.signed())),
        }
    }

    /// Gives each variable the type that leaves the fewest casts where it
    /// is set and read.
    pub(crate) fn settle_types(&mut self, named: &BTreeSet<V>) {
        self.forget();
        let f = self.f;
        let mut pieces: Vec<Piece> = named
            .iter()
            .filter(|&&v| !matches!(f.ops[v], Op::Phi(_)))
            .map(|&v| Piece::Of(v))
            .collect();
        for b in f.live_blocks() {
            let bl = &f.blocks[b];
            let bare = |e: &&V| !named.contains(e) && !matches!(f.ops[**e], Op::Load(..));
            pieces.extend(bl.effs.iter().filter(bare).map(|&e| Piece::Of(e)));
            pieces.push(Piece::End(b));
            pieces.extend(bl.term.succs().into_iter().map(|t| Piece::Way(b, t)));
        }
        pieces.sort();
        pieces.dedup();
        let mut of: BTreeMap<Var, Vec<Piece>> = BTreeMap::new();
        for &p in &pieces {
            let s = self.piece(p);
            let mut vs: BTreeSet<Var> = BTreeSet::new();
            for s in &s {
                if let S::Set(v, _) = s {
                    vs.insert(*v);
                }
            }
            walk_all(&s, &mut |x| {
                if let K::Var(v) = x.k {
                    vs.insert(v);
                }
            });
            for v in vs {
                of.entry(v).or_default().push(p);
            }
        }
        let mut all: Vec<Vec<V>> = vec![vec![]; self.vars.len()];
        for (&v, &n) in &self.var {
            all[n].push(v);
        }
        for _ in 0..2 {
            let mut changed = false;
            for (&n, ps) in &of {
                if self.fixed(n, &all[n]) {
                    continue;
                }
                let now = self.vars[n].t.clone();
                let mut best = (self.price(ps), now.clone());
                for t in INTS.iter().chain([&T::Bool]) {
                    if *t == now || !all[n].iter().all(|&v| self.can_be(v, t)) {
                        continue;
                    }
                    self.vars[n].t = t.clone();
                    self.forget();
                    let p = self.price(ps);
                    if p < best.0 {
                        best = (p, t.clone());
                    }
                }
                changed |= best.1 != now;
                self.vars[n].t = best.1;
                self.forget();
            }
            if !changed {
                break;
            }
        }
    }

    fn price(&self, ps: &[Piece]) -> usize {
        let mut n = 0;
        for &p in ps {
            for s in self.piece(p) {
                match &s {
                    S::Store(p, x) => {
                        let at = X {
                            k: K::Read(Box::new(p.clone())),
                            t: T::U32,
                        };
                        n += cost(&at) + cost(x);
                    }
                    S::Set(_, x) | S::Do(x) => n += cost(x),
                    _ => {}
                }
            }
        }
        n
    }

    fn piece(&self, p: Piece) -> Vec<S> {
        let f = self.f;
        match p {
            Piece::Of(v) => vec![match f.ops[v] {
                Op::Store(w, a, x) => self.store(w, a, x),
                _ if self.var.contains_key(&v) => self.set(v),
                _ => S::Do(self.whole(v)),
            }],
            Piece::End(b) => match &f.blocks[b].term {
                Term::Br(c, ..) => vec![S::Do(self.truth(*c))],
                Term::Switch(v, ..) => vec![S::Do(num(self.x(*v)))],
                Term::Ret(v) => v
                    .iter()
                    .take(1)
                    .map(|&v| S::Do(self.at(v, &self.ret_t(f.key))))
                    .collect(),
                _ => vec![],
            },
            Piece::Way(b, t) => {
                let sets = self.copies(b, t).into_iter();
                sets.map(|(v, x)| S::Set(v, x)).collect()
            }
        }
    }

    // ---- statements ----

    /// What the variables of `t`'s joins get on the way from `b`.
    pub(crate) fn copies(&self, b: B, t: B) -> Vec<(Var, X)> {
        let mut set = vec![];
        for &p in &self.f.blocks[t].phis {
            let Op::Phi(a) = &self.f.ops[p] else { continue };
            let v = a.iter().find(|x| x.0 == b).map_or(p, |x| x.1);
            if matches!(self.f.ops[v], Op::Undef(_)) && !self.unset.contains(&(b, t, p)) {
                continue;
            }
            let n = self.var[&p];
            let x = self.at(v, &self.vars[n].t);
            if x.k != K::Var(n) {
                set.push((n, x));
            }
        }
        set
    }

    pub(crate) fn set(&self, v: V) -> S {
        let n = self.var[&v];
        S::Set(n, self.fresh_at(v, &self.vars[n].t))
    }

    /// What a switch is on.
    pub(crate) fn subject(&self, v: V) -> X {
        num(self.x(v))
    }

    pub(crate) fn store(&self, w: W, a: V, v: V) -> S {
        // A bitfield's update.
        if let Some((p, x)) = self.bit_store(w, a, v) {
            return S::Store(p, x);
        }
        let put = |signed: bool| {
            let p = self.access(a, w, signed);
            let t = T::of(&p.ty).unwrap_or(bytes(w, false));
            let x = self.at(v, &t);
            (p, x)
        };
        let (p, x) = put(false);
        if matches!(p.root, Root::Raw(_)) {
            let (q, y) = put(true);
            if cost(&y) < cost(&x) {
                return S::Store(q, y);
            }
        }
        S::Store(p, x)
    }

    /// What `word = word & !mask | value << lo` loads, its bits' mask, and
    /// what it puts there, in place: a value, or that number.
    pub(crate) fn update(&self, w: W, a: V, v: V) -> Option<(V, u32, Result<V, u32>)> {
        let f = self.f;
        let same = |l: V| matches!(f.ops[l], Op::Load(w2, b) if w2 == w && b == a);
        let v = match f.ops[v] {
            Op::Bits { v, lo: 0, n, .. } if n as u32 >= 8 * w.bytes() => v,
            _ => v,
        };
        // What is left of the loaded word.
        let kept = |x: V| match f.ops[x] {
            Op::Bin(Bin::And, l, k) if same(l) => Some((l, f.konst(k)?)),
            Op::Bits {
                v: l,
                lo: 0,
                n,
                signed: false,
            } if same(l) => Some((l, mask(n))),
            _ => None,
        };
        if let Some((l, k)) = kept(v) {
            return Some((l, !k, Err(0)));
        }
        let Op::Bin(Bin::Or, x, y) = f.ops[v] else {
            return None;
        };
        if same(x)
            && let Some(k) = f.konst(y)
        {
            return Some((x, k, Err(!0)));
        }
        let ((l, k), y) = match kept(x) {
            Some(k) => (k, y),
            None => (kept(y)?, x),
        };
        let m = !k & w.mask();
        let inside = self.maybe.get(y).copied().unwrap_or(!0) & !m & w.mask() == 0;
        inside.then_some((l, m, f.konst(y).map_or(Ok(y), Err)))
    }

    /// The field that these bits at `a` are.
    pub(crate) fn bits_at(&self, w: W, a: V, bits: u32) -> Option<Place> {
        let m = bits & w.mask();
        let (lo, n) = (m.trailing_zeros() as u8, m.count_ones() as u8);
        if m == 0 || m >> lo != mask(n) {
            return None;
        }
        self.place(a, Some((w, Some((lo, n)))))
    }

    /// An [`Self::update`] of a field's bits.
    pub(crate) fn bit_store(&self, w: W, a: V, v: V) -> Option<(Place, X)> {
        let f = self.f;
        let (l, bits, put) = self.update(w, a, v)?;
        if self.var.contains_key(&l) {
            return None;
        }
        let p = self.bits_at(w, a, bits)?;
        let &(_, lo, n) = p.bits.as_ref()?;
        let val = match put {
            Err(c) => int(c >> lo),
            // One with a variable: what is in it was read then.
            Ok(y) => match f.ops[y] {
                Op::Bin(Bin::Shl, z, k)
                    if f.konst(k) == Some(lo as u32) && !self.var.contains_key(&y) =>
                {
                    let x = self.x(z);
                    if x.t == T::Bool {
                        to(x, &T::U32)
                    } else {
                        self.at(z, &T::U32)
                    }
                }
                _ if lo == 0 => self.at(y, &T::U32),
                _ => op(Bin::Shr, self.at(y, &T::U32), int(lo as u32), T::U32),
            },
        };
        let val = match val.k {
            K::Int(c) if n == 1 => X {
                k: K::Int(c & 1),
                t: T::Bool,
            },
            K::Int(c) => int(c & mask(n)),
            // One bit of what is known to be 0 or 1.
            K::Cast(ref x) if n == 1 && x.t == T::Bool => (**x).clone(),
            _ => val,
        };
        let load = self.did(l);
        Some((Place { load, ..p }, val))
    }

    /// The type someone gave a stack object.
    pub(crate) fn object_t(&self, i: usize) -> Option<Ty> {
        let at = Spot::Stack(self.f.key & !1, self.f.objs[i].off.unsigned_abs());
        self.w.ty(at)?.ty.clone()
    }
}

/// `a + c` in `t`, or `a - c` where that is the smaller number.
fn plus(a: X, c: u32, t: &T) -> X {
    let s = T::int(t.bits(), true).wrap(c) as i32;
    let (o, c) = if (-0xffff..0).contains(&s) {
        (Bin::Sub, s.unsigned_abs())
    } else {
        (Bin::Add, c)
    };
    op(o, a, to(int(c), t), t.clone())
}

fn t_of(w: &Game, t: &Type) -> T {
    match &t.ty {
        Some(Ty::Ptr(t)) if w.size(t) == 0 => T::U32,
        Some(t) => T::of(t).unwrap_or(T::U32),
        None => T::U32,
    }
}
