//! The program level: variables, types, fields, conditions and loops as a
//! tree, made from the value level. Everything the printer needs is decided
//! here; the tree can be run, so it is checked before any Rust exists.

use crate::facts::{By, Origin, Spot, Thing, Type};
use crate::game::Game;
use crate::order::{Asks, Moved, Order};
use crate::shape::either_first;
use crate::value::{B, Bin, Fun, Op, Rel, Term, To, V, W, Wait};
use codegen::types::Ty;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A value's Rust type. A value's *word* is its extension to 32 bits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum T {
    Bool,
    U8,
    U16,
    U32,
    I8,
    I16,
    I32,
    Ptr(Ty),
}

impl T {
    pub fn bits(&self) -> u8 {
        match self {
            T::Bool => 1,
            T::U8 | T::I8 => 8,
            T::U16 | T::I16 => 16,
            _ => 32,
        }
    }
    pub fn signed(&self) -> bool {
        matches!(self, T::I8 | T::I16 | T::I32)
    }
    pub fn of(t: &Ty) -> Option<T> {
        Some(match t {
            Ty::U8 => T::U8,
            Ty::U16 => T::U16,
            Ty::U32 => T::U32,
            Ty::I8 => T::I8,
            Ty::I16 => T::I16,
            Ty::I32 => T::I32,
            Ty::Ptr(t) => T::Ptr((**t).clone()),
            _ => return None,
        })
    }
    pub fn int(bits: u8, signed: bool) -> T {
        match (bits, signed) {
            (8, false) => T::U8,
            (8, true) => T::I8,
            (16, false) => T::U16,
            (16, true) => T::I16,
            (_, false) => T::U32,
            (_, true) => T::I32,
        }
    }
    /// The word of this type's value whose low bits are `x`'s.
    pub fn wrap(&self, x: u32) -> u32 {
        match self {
            T::Bool => (x != 0) as u32,
            T::U8 => x as u8 as u32,
            T::U16 => x as u16 as u32,
            T::I8 => x as i8 as i32 as u32,
            T::I16 => x as i16 as i32 as u32,
            _ => x,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct X {
    pub k: K,
    pub t: T,
}

pub type Var = usize;

#[derive(Clone, Debug, PartialEq)]
pub enum K {
    Int(u32),
    /// What nothing has set: junk, whatever was there.
    Unset,
    /// A function's address.
    Func(u32),
    Var(Var),
    Read(Box<Place>),
    Addr(Box<Place>),
    Not(Box<X>),
    Neg(Box<X>),
    Bin(Bin, Box<X>, Box<X>),
    Rel(Rel, Box<X>, Box<X>),
    And(Box<X>, Box<X>),
    Or(Box<X>, Box<X>),
    LNot(Box<X>),
    Cast(Box<X>),
    If(Box<X>, Box<X>, Box<X>),
    Call(Callee, Vec<X>, Did),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Callee {
    Fn(u32),
    Ptr(Box<X>),
    Bios(u8),
    Wait(Wait, u32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Root {
    Global(u32),
    Ptr(Box<X>),
    /// A stack object.
    Local(usize),
    /// An address no type explains, as a number or a pointer: the last
    /// step is an [`Step::Off`].
    Raw(Box<X>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Field(String, u32),
    Idx(X, u32),
    /// Element `n` of what a pointer points at.
    At(X, u32),
    /// So many bytes on.
    Off(i32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub root: Root,
    pub steps: Vec<Step>,
    /// What is there.
    pub ty: Ty,
    /// A bitfield of it: name, lowest bit, width.
    pub bits: Option<(String, u8, u8)>,
    /// The load it is read by, or that a store of some of its bits makes.
    pub load: Did,
}

/// Which call or load this is, for [`crate::order`]. It makes no two things
/// differ.
#[derive(Clone, Copy, Debug, Default)]
pub struct Did {
    pub of: Option<V>,
    /// Whether a device may see it.
    pub asks: bool,
}

impl PartialEq for Did {
    fn eq(&self, _: &Did) -> bool {
        true
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum S {
    Let(Var, X),
    /// Declared here, set later on every way to a read.
    Decl(Var),
    Set(Var, X),
    Store(Place, X),
    Do(X),
    If(X, Vec<S>, Vec<S>),
    Loop(usize, Vec<S>),
    While(usize, X, Vec<S>),
    /// `for var in from..to`.
    For(usize, Var, X, X, Vec<S>),
    Match(X, Vec<(Vec<u32>, Vec<S>)>, Vec<S>),
    Block(usize, Vec<S>),
    Break(usize),
    Continue(usize),
    Return(Option<X>),
    Stop,
}

#[derive(Clone, Debug)]
pub struct Local {
    pub name: String,
    pub t: T,
    pub param: Option<usize>,
    /// Values it holds, in order.
    pub from: Vec<V>,
    /// What a fact can name it by, the one to show first.
    pub origins: Vec<Origin>,
}

#[derive(Clone)]
pub struct Prog {
    pub key: u32,
    pub name: String,
    pub vars: Vec<Local>,
    pub objs: Vec<(String, i32, Ty)>,
    /// Those whose address goes somewhere: they are on the game's stack.
    pub lent: BTreeSet<usize>,
    /// What each variable is surely a multiple of, as far as it is stepped
    /// along here ([`crate::reach::evens`]).
    pub even: Vec<u32>,
    /// How many bytes of that stack it takes.
    pub frame: u32,
    pub ret: Option<T>,
    pub body: Vec<S>,
    pub nparams: usize,
    /// What it does in another order than the code, or not as often, for all
    /// that is known.
    pub moved: Moved,
}

/// An address in parts: what it starts from, a constant, and scaled values.
#[derive(Clone, Debug)]
pub(crate) struct Sum {
    pub terms: Vec<(V, u32)>,
    pub c: i64,
    pub sp: Option<i32>,
}

pub struct Maker<'a> {
    pub w: &'a Game,
    pub f: &'a Fun,
    pub maybe: Vec<u32>,
    /// Types someone gave its locals.
    pub(crate) given: HashMap<V, &'a Type>,
    /// Those someone says nobody knows the type of.
    pub(crate) plain: BTreeSet<V>,
    memo: std::cell::RefCell<HashMap<V, Option<Ty>>>,
    /// Values with a variable of their own.
    pub(crate) var: HashMap<V, Var>,
    pub vars: Vec<Local>,
    pub(crate) obj_ty: Vec<Ty>,
    /// The value being made: its own variable doesn't hold it yet.
    pub(crate) making: std::cell::Cell<Option<V>>,
    /// The loads that a device may see, for all that is known.
    asked: BTreeSet<V>,
    /// Calls and loads that have to have one: written where they are used,
    /// they come in another order than the code's.
    apart: BTreeSet<V>,
    /// What is needed of the values ([`Fun::live`]).
    pub(crate) live: std::cell::OnceCell<Vec<bool>>,
    /// A value the tree has no form for.
    pub(crate) unsaid: std::cell::RefCell<Option<String>>,
    /// How many of each value's low bits anything looks at.
    pub(crate) need: Vec<u8>,
    /// The expressions made so far, by value and wanted type.
    pub(crate) made: std::cell::RefCell<HashMap<(V, u8), X>>,
}

pub(crate) const DEEP: u32 = 1 << 20;

/// Where a value is made: its block, and before which effect there.
type Site = (B, usize);
type Find<'a> = dyn Fn(V, &mut HashMap<V, Site>) -> Site + 'a;

impl<'a> Maker<'a> {
    pub fn new(w: &'a Game, f: &'a Fun, maybe: Vec<u32>) -> Maker<'a> {
        let mut m = Maker {
            w,
            f,
            given: HashMap::new(),
            plain: BTreeSet::new(),
            maybe,
            memo: Default::default(),
            var: HashMap::new(),
            vars: vec![],
            obj_ty: vec![],
            making: Default::default(),
            asked: BTreeSet::new(),
            apart: BTreeSet::new(),
            live: Default::default(),
            unsaid: Default::default(),
            need: vec![32; f.ops.len()],
            made: Default::default(),
        };
        let plain: BTreeSet<Origin> = w.facts.unknown_locals(f.key & !1).collect();
        if !plain.is_empty() {
            let here = f.known().into_iter().filter(|(o, _)| plain.contains(o));
            m.plain = here.flat_map(|(_, vs)| vs).collect();
        }
        let given: BTreeMap<Origin, &Type> = w.facts.locals(f.key & !1).collect();
        if !given.is_empty() {
            let mut near = vec![];
            for (o, vs) in f.known() {
                if let Some(t) = given.get(&o) {
                    near.extend(vs.into_iter().enumerate().map(|(n, v)| (n, v, *t)));
                }
            }
            near.sort_by_key(|x| x.0);
            for (_, v, t) in near {
                m.given.entry(v).or_insert(t);
            }
        }
        m.obj_ty = (0..f.objs.len()).map(|i| m.object(i)).collect();
        m
    }

    /// The type of a stack object: what the calls it is passed to take, or
    /// how it is read and written.
    fn object(&self, i: usize) -> Ty {
        let o = &self.f.objs[i];
        let types = &self.w.map.typed;
        if let Some(t) = self.object_t(i).filter(|t| types.size(t) == o.size) {
            return t;
        }
        let esc = crate::frame::escapes(self.f);
        let mut best = None;
        for e in esc.get(&o.off).into_iter().flatten() {
            if let crate::frame::Escape::Arg(To::Fn(k), n) = e
                && let Some(t) = self.w.param(*k, *n).and_then(Type::to)
            {
                let s = types.size(t);
                let t = t.clone();
                if s > 0 && o.size.is_multiple_of(s) {
                    best = Some(if o.size == s {
                        t
                    } else {
                        Ty::Array(Box::new(t), o.size / s)
                    });
                }
            }
        }
        if let Some(t) = best {
            return t;
        }
        // The one width it is used at.
        let mut ws = BTreeSet::new();
        let mut inner = false;
        let mut signed = false;
        for op in &self.f.ops {
            let (w, a) = match op {
                Op::Load(w, a) | Op::Store(w, a, _) => (*w, *a),
                _ => continue,
            };
            let at = self.sum(a);
            if at
                .sp
                .is_some_and(|s| (o.off..o.off + o.size as i32).contains(&s))
            {
                ws.insert(w);
                inner |= at.sp != Some(o.off) || at.c != 0 || !at.terms.is_empty();
            }
        }
        // One thing, read and written at its start: the widest use.
        if !inner
            && let Some(w) = ws.iter().next_back()
            && w.bytes() == o.size.min(4)
        {
            ws = BTreeSet::from([*w]);
        }
        for op in &self.f.ops {
            if let Op::Bits {
                v,
                lo: 0,
                signed: true,
                ..
            } = op
                && let Op::Load(_, a) = self.f.ops[*v]
                && self
                    .sum(a)
                    .sp
                    .is_some_and(|s| (o.off..o.off + o.size as i32).contains(&s))
            {
                signed = true;
            }
        }
        let e = match ws.into_iter().next() {
            Some(W::B) => {
                if signed {
                    Ty::I8
                } else {
                    Ty::U8
                }
            }
            Some(W::H) => {
                if signed {
                    Ty::I16
                } else {
                    Ty::U16
                }
            }
            Some(W::W) => Ty::U32,
            None => Ty::U8,
        };
        let s = types.size(&e);
        if o.size == s {
            e
        } else {
            Ty::Array(Box::new(e), o.size.div_ceil(s))
        }
    }

    pub(crate) fn sum(&self, v: V) -> Sum {
        let mut s = Sum {
            terms: vec![],
            c: 0,
            sp: None,
        };
        self.sum_into(v, 1, &mut s, 0);
        s
    }
    fn sum_into(&self, v: V, k: u32, s: &mut Sum, depth: u32) {
        let f = self.f;
        // A pointer with a type of its own stays whole.
        if k == 1 && self.var.contains_key(&v) && self.making.get() != Some(v) {
            s.terms.push((v, 1));
            return;
        }
        match f.ops[v] {
            Op::Const(c) => s.c += (c as i32 as i64) * k as i64,
            Op::Sp(o) if k == 1 && s.sp.is_none() => s.sp = Some(o),
            Op::Bin(Bin::Add, a, b) if depth < 16 => {
                self.sum_into(a, k, s, depth + 1);
                self.sum_into(b, k, s, depth + 1);
            }
            Op::Bin(Bin::Shl, a, b)
                if f.konst(b).is_some_and(|b| b < 16) && !self.var.contains_key(&v) =>
            {
                self.sum_into(a, k.wrapping_mul(1 << f.konst(b).unwrap()), s, depth + 1)
            }
            Op::Bin(Bin::Mul, a, b)
                if f.konst(b).is_some_and(|b| b < 1 << 20) && !self.var.contains_key(&v) =>
            {
                self.sum_into(a, k.wrapping_mul(f.konst(b).unwrap()), s, depth + 1)
            }
            _ => match s.terms.iter_mut().find(|t| t.0 == v) {
                Some(t) => t.1 = t.1.wrapping_add(k),
                None => s.terms.push((v, k)),
            },
        }
    }

    /// Drops what was worked out from the variables there were, and with it
    /// what that had no form for.
    pub(crate) fn forget(&self) {
        self.unsaid.take();
        self.memo.borrow_mut().clear();
        self.made.borrow_mut().clear();
    }

    /// Whether a device may see the load `e`, for all that is known. What is
    /// part of a struct that a pointer is said to be to is in memory if that
    /// is right, where no device's address is known to get there.
    pub fn asks(&self, e: V) -> Asks {
        let Op::Load(_, a) = self.f.ops[e] else {
            return Asks::No;
        };
        if self.f.io_load(e) {
            return Asks::Yes;
        }
        if self.w.memory.has(self.f, a) {
            return Asks::No;
        }
        let of = self.sum(a).terms.into_iter().filter(|t| t.1 == 1);
        let to_struct = |p: &V| matches!(self.points(*p), Some(Ty::Named(_)));
        match of.map(|t| t.0).find(to_struct) {
            Some(p) if self.w.devices.of_value(self.w, self.f, p).is_empty() => {
                let mut by = BTreeSet::new();
                let all = self.said(p, &mut by, &mut BTreeSet::new());
                // A guess at a type is none that nothing moves for, and nor
                // is one nobody can be named for.
                let sure = |s: &Spot| self.w.who(s) >= By::Decompilation;
                match all && !by.is_empty() && by.iter().all(sure) {
                    true => Asks::Unless(by),
                    false => Asks::Yes,
                }
            }
            _ => Asks::Yes,
        }
    }

    /// What says what `v` points at, added to `by`; false where it may be
    /// what nobody says that of.
    fn said(&self, v: V, by: &mut BTreeSet<Spot>, seen: &mut BTreeSet<V>) -> bool {
        let me = self.f.key & !1;
        if !seen.insert(v) {
            return true;
        }
        if self.given.contains_key(&v) {
            let locals = self.w.facts.locals(me).map(|l| l.0);
            let known: BTreeSet<Origin> = locals.collect();
            let here = self.f.known().into_iter().filter(|(_, vs)| vs.contains(&v));
            let here = here.filter_map(|(o, _)| known.contains(&o).then_some(Spot::Local(me, o)));
            let had = by.len();
            by.extend(here);
            if by.len() > had {
                return true;
            }
        }
        match &self.f.ops[v] {
            // Nowhere, or an address that is seen to be no device's.
            Op::Const(c) => return *c == 0 || (0x0200_0000..0x0400_0000).contains(c),
            Op::Sp(_) => return true,
            Op::Phi(_) | Op::Sel(..) => {
                let ways = match &self.f.ops[v] {
                    Op::Sel(_, a, b) => vec![*a, *b],
                    op => op.uses(),
                };
                return ways.into_iter().all(|u| self.said(u, by, seen));
            }
            Op::Bin(Bin::Add, ..) => return self.said_base(v, by, seen),
            _ if self.points(v).is_none() => return false,
            Op::Param(n) => _ = by.insert(Spot::Param(me, *n)),
            Op::Call(To::Fn(k), args) => {
                let case = |(i, &a): (usize, &V)| Some(Spot::Case(*k & !1, i, self.f.konst(a)?));
                let mut cases = args.iter().enumerate().filter_map(case);
                let case = cases.find(|s| self.w.ty(s.clone()).is_some());
                by.insert(case.unwrap_or(Spot::Returns(*k & !1)));
            }
            Op::Load(W::W, a) => {
                let Some(p) = self.place(*a, Some((W::W, None))) else {
                    return false;
                };
                by.extend(self.fields_on(&p));
                match p.root {
                    Root::Global(at) => _ = by.insert(Spot::Global(at)),
                    Root::Local(i) => {
                        by.insert(Spot::Stack(me, self.f.objs[i].off.unsigned_abs()));
                    }
                    // What it is loaded from is said by someone too.
                    _ => return self.said_base(*a, by, seen),
                }
            }
            _ => return false,
        }
        true
    }

    /// The same of the pointer that the address `a` goes on from: what else
    /// is added says how far.
    fn said_base(&self, a: V, by: &mut BTreeSet<Spot>, seen: &mut BTreeSet<V>) -> bool {
        let old = self.making.replace(Some(a));
        let s = self.sum(a);
        self.making.set(old);
        let sum = matches!(self.f.ops[a], Op::Bin(Bin::Add, ..));
        let whole = |t: &(V, u32)| t.1 == 1 && !(sum && t.0 == a);
        let to = |v: &V| self.points(*v).is_some() || seen.contains(v);
        let from: Vec<V> = s
            .terms
            .iter()
            .filter(|t| whole(t))
            .map(|t| t.0)
            .filter(to)
            .collect();
        let fixed = s.sp.is_some() || (0x0200_0000..0x0400_0000).contains(&s.c);
        (fixed || !from.is_empty()) && from.into_iter().all(|u| self.said(u, by, seen))
    }

    /// Whether the load `e` is of the cartridge, which stays as it is.
    fn in_rom(&self, e: V) -> bool {
        match self.f.ops[e] {
            Op::Load(_, a) => (0x0800_0000..0x0a00_0000).contains(&self.sum(a).c),
            _ => false,
        }
    }

    /// What reading what the load `e` is of is.
    pub(crate) fn did(&self, e: V) -> Did {
        let asks = self.asked.contains(&e);
        Did {
            of: (asks || !self.in_rom(e)).then_some(e),
            asks,
        }
    }

    /// What `v` points at, if it is a pointer.
    pub fn points(&self, v: V) -> Option<Ty> {
        if let Some(t) = self.memo.borrow().get(&v) {
            return t.clone();
        }
        self.memo.borrow_mut().insert(v, None);
        let t = self.points_new(v);
        self.memo.borrow_mut().insert(v, t.clone());
        t
    }

    fn points_new(&self, v: V) -> Option<Ty> {
        let types = &self.w.map.typed;
        let known = |t: Ty| (types.size(&t) > 0).then_some(t);
        if let Some(t) = self.given.get(&v) {
            return t.to().cloned().and_then(known);
        }
        if self.plain.contains(&v) {
            return None;
        }
        match &self.f.ops[v] {
            Op::Param(n) => {
                let t = self.w.param(self.f.key, *n)?;
                t.to().cloned().and_then(known)
            }
            Op::Call(To::Fn(k), args) => {
                let case = args
                    .iter()
                    .enumerate()
                    .find_map(|(i, &a)| self.w.ty(Spot::Case(*k & !1, i, self.f.konst(a)?)));
                case.and_then(Type::to)
                    .or_else(|| self.w.returns(*k)?.to())
                    .cloned()
                    .and_then(known)
            }
            Op::Load(W::W, a) => match self.place(*a, Some((W::W, None))) {
                Some(Place { ty: Ty::Ptr(t), .. }) => known(*t),
                _ => None,
            },
            Op::Const(c) => {
                let (a, t) = self.w.datum(*c)?;
                (a == *c).then_some(t)
            }
            Op::Phi(a) => {
                let mut t = None;
                for x in a {
                    if x.1 == v
                        || self.f.konst(x.1) == Some(0)
                        || matches!(self.f.ops[x.1], Op::Undef(_))
                    {
                        continue;
                    }
                    if let Some(u) = self.points(x.1) {
                        // `gPlayerParty` starts what `p + 1` goes along.
                        let u = match u {
                            Ty::Array(e, _) => *e,
                            u => u,
                        };
                        match &t {
                            None => t = Some(u),
                            Some(t) if *t == u => {}
                            _ => return None,
                        }
                    }
                }
                t
            }
            Op::Sel(_, a, b) => self.points(*a).or_else(|| self.points(*b)),
            Op::Bin(Bin::Add, ..) => {
                let old = self.making.replace(Some(v));
                let p = self.place(v, None);
                self.making.set(old);
                p.map(|p| p.ty).and_then(known)
            }
            Op::Sp(o) => {
                let i = self.f.objs.iter().position(|b| b.off == *o)?;
                Some(self.obj_ty[i].clone())
            }
            _ => None,
        }
    }

    /// The fields on the way to `p`.
    fn fields_on(&self, p: &Place) -> Vec<Spot> {
        let mut t = match &p.root {
            Root::Global(c) => self.w.datum(*c).map(|d| d.1),
            Root::Ptr(x) => match &x.t {
                T::Ptr(t) => Some(t.clone()),
                _ => None,
            },
            Root::Local(i) => Some(self.obj_ty[*i].clone()),
            Root::Raw(_) => None,
        };
        let mut out = vec![];
        for s in &p.steps {
            t = match (s, t) {
                (Step::Idx(..), Some(Ty::Array(e, _))) => Some(*e),
                (Step::At(..), t) => t,
                (Step::Field(n, _), Some(Ty::Named(s))) => {
                    let of = self.w.map.typed.fields_of(&s);
                    let f = of.and_then(|of| of.1.into_iter().find(|f| f.0 == n));
                    out.extend(f.as_ref().map(|f| match s.starts_with("union ") {
                        true => Spot::Member(s.clone(), n.clone()),
                        false => Spot::Field(s.clone(), f.1),
                    }));
                    f.map(|f| self.w.field(&s, f.1, f.2))
                }
                _ => None,
            };
        }
        out
    }

    /// The struct and offset of a plain word at address `a`.
    pub fn word_field(&self, a: V) -> Option<(String, u32)> {
        let p = self.place(a, Some((W::W, None)))?;
        if !matches!(p.ty, Ty::U32 | Ty::Ptr(_)) {
            return None;
        }
        let Some(Step::Field(_, o)) = p.steps.last() else {
            return None;
        };
        // The struct that has it: the path without its last step.
        let mut t = match &p.root {
            Root::Global(c) => self.w.datum(*c)?.1,
            Root::Ptr(x) => match &x.t {
                T::Ptr(t) => t.clone(),
                _ => return None,
            },
            Root::Local(i) => self.obj_ty[*i].clone(),
            Root::Raw(_) => return None,
        };
        for s in &p.steps[..p.steps.len() - 1] {
            t = match (s, t) {
                (Step::Idx(..), Ty::Array(e, _)) => *e,
                (Step::At(..), t) => t,
                (Step::Field(n, _), Ty::Named(s)) => self
                    .w
                    .map
                    .typed
                    .fields_of(&s)?
                    .1
                    .iter()
                    .find(|f| f.0 == n)?
                    .2
                    .clone(),
                _ => return None,
            };
        }
        match t {
            Ty::Named(n) => Some((n, *o)),
            _ => None,
        }
    }

    /// Whether an access prints as a field, an element or a variable.
    pub fn typed_access(&self, e: V, w: W, a: V, live: &[bool]) -> bool {
        if self.place(a, Some((w, None))).is_some() {
            return true;
        }
        match self.f.ops[e] {
            Op::Store(_, _, x) => self.bit_store(w, a, x).is_some(),
            _ => {
                self.wider(e, a, w).is_some() || {
                    let mut users = (0..self.f.ops.len())
                        .filter(|&u| live[u] && self.f.ops[u].uses().contains(&e))
                        .peekable();
                    users.peek().is_some()
                        && users.all(|u| match self.f.ops[u] {
                            Op::Bits { lo, n, .. } => {
                                self.place(a, Some((w, Some((lo, n))))).is_some()
                            }
                            // The old bits of a field's update.
                            Op::Bin(Bin::And | Bin::Or, _, k) => self.f.konst(k).is_some_and(|k| {
                                let field = |m: u32| {
                                    m != 0 && {
                                        let (lo, n) =
                                            (m.trailing_zeros() as u8, m.count_ones() as u8);
                                        m >> lo == crate::simp::mask(n)
                                            && self.place(a, Some((w, Some((lo, n))))).is_some()
                                    }
                                };
                                field(k & w.mask()) || field(!k & w.mask())
                            }),
                            _ => false,
                        })
                }
            }
        }
    }

    pub fn parts(&self, a: V) -> (Vec<(V, u32)>, i64, Option<i32>) {
        let s = self.sum(a);
        (s.terms, s.c, s.sp)
    }

    /// Where a called pointer comes from: the field or global it is read
    /// from, by name.
    pub fn slot(&self, target: V) -> Option<String> {
        let Op::Load(W::W, a) = self.f.ops[target] else {
            return None;
        };
        let p = self.place(a, Some((W::W, None)))?;
        let mut s = match &p.root {
            Root::Global(c) => format!("{c:x}"),
            Root::Ptr(x) => match &x.t {
                T::Ptr(t) => format!("{t:?}"),
                _ => return None,
            },
            _ => return None,
        };
        for x in &p.steps {
            if let Step::Field(n, _) = x {
                s = format!("{s}.{n}");
            }
        }
        Some(s)
    }

    /// How many arguments the call `e` through `target` really passes, if
    /// something says.
    pub fn arity(&self, e: V, target: V) -> Option<usize> {
        if let Some(n) = self.w.facts.passes(*self.f.at.get(&e)?) {
            return Some(n);
        }
        self.w.slots.get(&self.slot(target)?).copied()
    }

    /// The struct `v` points into, as far as its own fields go, and how far.
    pub fn field_of(&self, v: V) -> Option<(String, u32)> {
        let s = self.sum(v);
        let [(p, 1)] = s.terms[..] else { return None };
        match self.points(p)? {
            Ty::Named(n) => Some((n, u32::try_from(s.c).ok()?)),
            _ => None,
        }
    }

    /// Where address `v` is, in typed terms: for an access of a width and
    /// some of its bits, or (`None`) for the address itself.
    pub fn place(&self, v: V, want: Option<(W, Option<(u8, u8)>)>) -> Option<Place> {
        let s = self.sum(v);
        let types = &self.w.map.typed;
        if let Some(o) = s.sp {
            let i = self.f.objs.iter().position(|b| {
                (b.off..b.off + b.size as i32).contains(&(o + s.c as i32)) || b.off == o
            })?;
            let off = o as i64 + s.c - self.f.objs[i].off as i64;
            return self.path(Root::Local(i), &self.obj_ty[i], off, s.terms, want);
        }
        // A pointer, and an offset from it.
        for (i, &(p, k)) in s.terms.iter().enumerate() {
            if k != 1 {
                continue;
            }
            if p == v && self.making.get() == Some(v)
                || !self.var.contains_key(&v) && p == v && want.is_none()
            {
                break;
            }
            if let Some(t) = self.points(p) {
                let mut terms = s.terms.clone();
                terms.remove(i);
                let root = Root::Ptr(Box::new(self.pointing(p, &t)));
                let size = types.size(&t) as i64;
                if size == 0 {
                    continue;
                }
                // `p[n]`: along what it points at.
                let whole = (0..size).contains(&s.c)
                    && terms.iter().all(|t| t.1 as i64 % size != 0 || t.1 == 0);
                let r = if whole {
                    self.path(root, &t, s.c, terms, want)
                } else {
                    self.path(root, &Ty::Array(Box::new(t), DEEP), s.c, terms, want)
                        .map(|mut p| {
                            if let Some(Step::Idx(x, n)) = p.steps.first().cloned() {
                                p.steps[0] = Step::At(x, n);
                            }
                            p
                        })
                };
                if r.is_some() {
                    return r;
                }
            }
        }
        if s.c > 0 && s.c < 1 << 32 {
            let c = s.c as u32;
            if let Some((a, t)) = self.w.datum(c)
                && let Some(p) =
                    self.path(Root::Global(a), &t, (c - a) as i64, s.terms.clone(), want)
            {
                return Some(p);
            }
            // `gTable[i - 1]`: the constant is before the table.
            if !s.terms.is_empty() {
                for back in 1..=4u32 {
                    let k = s.terms.iter().map(|t| t.1).min().unwrap();
                    if let Some((a, t)) = self.w.datum(c.wrapping_add(k.wrapping_mul(back)))
                        && matches!(t, Ty::Array(..))
                        && a > c
                        && let Some(p) = self.path(
                            Root::Global(a),
                            &t,
                            c as i64 - a as i64,
                            s.terms.clone(),
                            want,
                        )
                    {
                        return Some(p);
                    }
                }
            }
        }
        None
    }

    pub(crate) fn path(
        &self,
        root: Root,
        t: &Ty,
        off: i64,
        terms: Vec<(V, u32)>,
        want: Option<(W, Option<(u8, u8)>)>,
    ) -> Option<Place> {
        let mut p = Place {
            root,
            steps: vec![],
            ty: t.clone(),
            bits: None,
            load: Did::default(),
        };
        self.walk(&mut p, t, off, terms, want).then_some(p)
    }

    fn walk(
        &self,
        p: &mut Place,
        t: &Ty,
        off: i64,
        terms: Vec<(V, u32)>,
        want: Option<(W, Option<(u8, u8)>)>,
    ) -> bool {
        let types = &self.w.map.typed;
        p.ty = t.clone();
        if want.is_none() && off == 0 && terms.is_empty() {
            return true;
        }
        match t {
            Ty::Array(e, n) => {
                let es = types.size(e) as i64;
                if es == 0 {
                    return false;
                }
                let (here, rest): (Vec<_>, Vec<_>) =
                    terms.into_iter().partition(|t| t.1 as i64 % es == 0);
                let c = off.div_euclid(es);
                if here.is_empty() && (c < 0 || c >= (*n).max(1) as i64) {
                    return false;
                }
                let here: Vec<(V, u32)> = (here.iter())
                    .map(|&(v, k)| (v, (k as i64 / es) as u32))
                    .collect();
                let x = self.total(&here, c as u32);
                p.steps.push(Step::Idx(x, es as u32));
                self.walk(p, e, off.rem_euclid(es), rest, want)
            }
            Ty::Named(n) => {
                if off < 0 {
                    return false;
                }
                let Some((_, fields)) = types.fields_of(n) else {
                    return false;
                };
                let mut fields: Vec<(String, u32, Ty)> = fields
                    .iter()
                    .filter(|f| !f.3)
                    .map(|f| (f.0.to_string(), f.1, self.w.field(n, f.1, f.2)))
                    .collect();
                // A field of the access's own width before others at the
                // same place (a union's).
                fields.sort_by_key(|f| {
                    std::cmp::Reverse(
                        want.is_some_and(|(w, _)| f.2.scalar() && types.size(&f.2) == w.bytes())
                            as u8,
                    )
                });
                if let Some((w, Some((lo, n2)))) = want
                    && terms.is_empty()
                    && let Some(l) = types.layout(n)
                {
                    let at = off as u32 * 8 + lo as u32;
                    for b in &l.bits {
                        let Some(st) = l.fields.iter().find(|f| f.0 == b.storage) else {
                            continue;
                        };
                        if st.1 * 8 + b.lo == at && b.n == n2 as u32 && b.n < 8 * w.bytes() {
                            p.ty = T::int(8 * w.bytes() as u8, false).ty();
                            p.bits = Some((b.ident.to_string(), lo, n2));
                            // The access's own offset, for whoever runs it.
                            p.steps.push(Step::Field(String::new(), off as u32));
                            return true;
                        }
                    }
                }
                for (name, o, ft) in fields {
                    let size = types.size(&ft) as i64;
                    let inside = (o as i64..o as i64 + size.max(1)).contains(&off);
                    if !inside {
                        continue;
                    }
                    let keep = p.steps.len();
                    p.steps.push(Step::Field(name, o));
                    if self.walk(p, &ft, off - o as i64, terms.clone(), want) {
                        return true;
                    }
                    p.steps.truncate(keep);
                }
                false
            }
            t => {
                let Some((w, bits)) = want else {
                    return off == 0 && terms.is_empty();
                };
                bits.is_none()
                    && off == 0
                    && terms.is_empty()
                    && t.scalar()
                    && types.size(t) == w.bytes()
            }
        }
    }
}

impl T {
    pub fn ty(&self) -> Ty {
        match self {
            T::Bool | T::U8 => Ty::U8,
            T::U16 => Ty::U16,
            T::U32 => Ty::U32,
            T::I8 => Ty::I8,
            T::I16 => Ty::I16,
            T::I32 => Ty::I32,
            T::Ptr(t) => Ty::Ptr(Box::new(t.clone())),
        }
    }
}

pub fn int(c: u32) -> X {
    X {
        k: K::Int(c),
        t: T::U32,
    }
}
pub fn not(x: X) -> X {
    match x.k {
        K::LNot(y) => *y,
        // To say the opposite of an order is to change sides.
        K::Rel(r, a, b) if !matches!(r, Rel::Eq | Rel::Ne) && !either_first(&a, &b) => X {
            k: K::LNot(Box::new(X {
                k: K::Rel(r, a, b),
                t: T::Bool,
            })),
            t: T::Bool,
        },
        K::Rel(r, a, b) => {
            let (r, a, b) = match r {
                Rel::Eq => (Rel::Ne, a, b),
                Rel::Ne => (Rel::Eq, a, b),
                Rel::Ult => (Rel::Ule, b, a),
                Rel::Ule => (Rel::Ult, b, a),
                Rel::Slt => (Rel::Sle, b, a),
                Rel::Sle => (Rel::Slt, b, a),
            };
            X {
                k: K::Rel(r, a, b),
                t: T::Bool,
            }
        }
        K::And(a, b) => X {
            k: K::Or(Box::new(not(*a)), Box::new(not(*b))),
            t: T::Bool,
        },
        K::Or(a, b) => X {
            k: K::And(Box::new(not(*a)), Box::new(not(*b))),
            t: T::Bool,
        },
        k => X {
            k: K::LNot(Box::new(X { k, t: T::Bool })),
            t: T::Bool,
        },
    }
}
pub fn read(p: Place) -> X {
    let t = match p.bits {
        Some((_, _, 1)) => T::Bool,
        Some((_, _, n)) if n <= 8 => T::U8,
        Some((_, _, n)) if n <= 16 => T::U16,
        Some(_) => T::U32,
        None => T::of(&p.ty).unwrap_or(T::U32),
    };
    X {
        k: K::Read(Box::new(p)),
        t,
    }
}
pub fn address(p: Place) -> X {
    // The address of what a pointer points at is the pointer.
    if p.steps.is_empty()
        && let Root::Ptr(x) = &p.root
    {
        return (**x).clone();
    }
    // An array's address is its first element's, as in C.
    let t = match &p.ty {
        Ty::Array(e, _) => T::Ptr((**e).clone()),
        t => T::Ptr(t.clone()),
    };
    X {
        k: K::Addr(Box::new(p)),
        t,
    }
}

// ---- from blocks to statements ----

/// A block of the program graph: statements, then where to.
#[derive(Clone, Debug)]
pub struct Node {
    pub s: Vec<S>,
    pub to: Go,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub to: usize,
    /// Variables set on the way.
    pub set: Vec<(Var, X)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Go {
    To(Edge),
    If(X, Edge, Edge),
    Switch(X, Vec<(u32, Edge)>, Option<Edge>),
    Ret(Option<X>),
    Stop,
}

impl Go {
    pub fn edges(&self) -> Vec<&Edge> {
        match self {
            Go::To(e) => vec![e],
            Go::If(_, a, b) => vec![a, b],
            Go::Switch(_, c, d) => c.iter().map(|c| &c.1).chain(d.as_ref()).collect(),
            _ => vec![],
        }
    }
    pub fn edges_mut(&mut self) -> Vec<&mut Edge> {
        match self {
            Go::To(e) => vec![e],
            Go::If(_, a, b) => vec![a, b],
            Go::Switch(_, c, d) => c.iter_mut().map(|c| &mut c.1).chain(d.as_mut()).collect(),
            _ => vec![],
        }
    }
}

/// Immediate dominators, by the usual iteration.
pub fn dominators(n: usize, succ: &dyn Fn(usize) -> Vec<usize>) -> (Vec<usize>, Vec<usize>) {
    let mut order = vec![];
    let mut seen = vec![false; n];
    let mut stack = vec![(0usize, 0usize)];
    seen[0] = true;
    let succs: Vec<Vec<usize>> = (0..n).map(succ).collect();
    while let Some((b, i)) = stack.pop() {
        if let Some(&s) = succs[b].get(i) {
            stack.push((b, i + 1));
            if !seen[s] {
                seen[s] = true;
                stack.push((s, 0));
            }
        } else {
            order.push(b);
        }
    }
    order.reverse();
    let mut num = vec![usize::MAX; n];
    for (i, &b) in order.iter().enumerate() {
        num[b] = i;
    }
    let mut preds = vec![vec![]; n];
    for &b in &order {
        for &s in &succs[b] {
            preds[s].push(b);
        }
    }
    let mut idom = vec![usize::MAX; n];
    idom[0] = 0;
    loop {
        let mut changed = false;
        for &b in &order[1..] {
            let mut d = usize::MAX;
            for &p in &preds[b] {
                if idom[p] == usize::MAX {
                    continue;
                }
                if d == usize::MAX {
                    d = p;
                    continue;
                }
                let (mut x, mut y) = (p, d);
                while x != y {
                    while num[x] > num[y] {
                        x = idom[x];
                    }
                    while num[y] > num[x] {
                        y = idom[y];
                    }
                }
                d = x;
            }
            if idom[b] != d {
                idom[b] = d;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    (idom, num)
}

/// Where in a block something happens: an effect's index, or its end.
const END: usize = usize::MAX;

impl Maker<'_> {
    /// The whole function as a program graph.
    pub fn graph(&mut self) -> Result<Vec<Node>, String> {
        let f = self.f;
        let live = f.live();
        let home = f.home();
        let nb = f.blocks.len();
        let (idom, num) = dominators(nb, &|b| f.blocks[b].term.succs());
        let dom = |mut a: usize, mut b: usize| {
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
        // Who uses each value: another value, or a place in a block.
        #[derive(Clone, Copy, PartialEq)]
        enum U {
            Val(V),
            At(B, usize),
        }
        let mut uses: Vec<Vec<U>> = vec![vec![]; f.ops.len()];
        let mut pos: HashMap<V, (B, usize)> = HashMap::new();
        for b in f.live_blocks() {
            for (i, &e) in f.blocks[b].effs.iter().enumerate() {
                pos.insert(e, (b, i));
                for u in f.ops[e].uses() {
                    uses[u].push(U::At(b, i));
                }
            }
            for u in f.blocks[b].term.uses() {
                uses[u].push(U::At(b, END));
            }
            for &p in &f.blocks[b].phis {
                if let Op::Phi(a) = &f.ops[p] {
                    for &(from, v) in a {
                        uses[v].push(U::At(from, END));
                    }
                }
            }
        }
        for v in (0..f.ops.len()).filter(|&v| live[v]) {
            if !f.ops[v].is_effect() && !matches!(f.ops[v], Op::Phi(_)) {
                for u in f.ops[v].uses() {
                    uses[u].push(U::Val(v));
                }
            }
        }
        let leaf = |v: V| {
            matches!(
                f.ops[v],
                Op::Const(_) | Op::Param(_) | Op::Sp(_) | Op::Undef(_) | Op::Phi(_) | Op::Entry(_)
            )
        };
        // Pure values with more than one user get a name, unless they are
        // small or only an address's arithmetic.
        let cost = |v: V| -> usize {
            fn go(f: &Fun, v: V, d: usize) -> usize {
                match &f.ops[v] {
                    Op::Const(_) | Op::Param(_) | Op::Sp(_) | Op::Phi(_) | Op::Undef(_) => 0,
                    o if o.is_effect() => 0,
                    _ if d > 8 => 9,
                    o => 1 + o.uses().iter().map(|&u| go(f, u, d + 1)).sum::<usize>(),
                }
            }
            go(f, v, 0)
        };
        // A load written again at each use, where nothing could have changed
        // it since: a global that is only followed, and the pointer in
        // `p.x += 1`.
        // Nor one that a device may be behind, for all that is known.
        let io = |e: V| self.asked.contains(&e);
        // Or the word that a field of its own is set in by what it was.
        let updated = |e: V, w: W, a: V| {
            let (mut work, mut store) = (vec![e], None);
            for i in 0.. {
                let Some(&v) = work.get(i) else { break };
                for u in &uses[v] {
                    match *u {
                        U::At(b, i) if i != END => {
                            let s = f.blocks[b].effs[i];
                            if store.is_some_and(|x| x != (s, v)) {
                                return false;
                            }
                            store = Some((s, v));
                        }
                        U::Val(p) if work.contains(&p) => {}
                        U::Val(p) if work.len() < 12 && !matches!(f.ops[p], Op::Phi(_)) => {
                            work.push(p)
                        }
                        _ => return false,
                    }
                }
            }
            let Some((Op::Store(to, at, x), v)) = store.map(|(s, v)| (&f.ops[s], v)) else {
                return false;
            };
            let set = self.update(w, a, v).filter(|u| u.0 == e);
            (*to, *at, *x) == (w, a, v)
                && set.is_some_and(|(_, m, _)| self.bits_at(w, a, m).is_some())
        };
        let again = |e: V| -> bool {
            let Op::Load(w, a) = f.ops[e] else {
                return false;
            };
            if !io(e) && uses[e].len() == 2 && updated(e, w, a) {
                return true;
            }
            let mut at = BTreeSet::new();
            let mut work = vec![e];
            while let Some(v) = work.pop() {
                for u in &uses[v] {
                    match *u {
                        U::At(b, i) if i != END => match f.ops[f.blocks[b].effs[i]] {
                            Op::Load(_, a) => drop(at.insert(a)),
                            Op::Store(_, a, x) if x != v => drop(at.insert(a)),
                            _ => return false,
                        },
                        U::Val(p) if matches!(f.ops[p], Op::Bin(Bin::Add, ..)) => work.push(p),
                        _ => return false,
                    }
                }
            }
            !io(e) && (f.konst(a).is_some() || at.len() == 1 && uses[e].len() <= 2)
        };
        let apart = self.apart.iter().filter(|&&v| !uses[v].is_empty());
        let mut named: BTreeSet<V> = apart.copied().collect();
        for v in (0..f.ops.len()).filter(|&v| live[v]) {
            if matches!(f.ops[v], Op::Phi(_)) {
                named.insert(v);
            }
            if f.ops[v].is_effect() {
                if uses[v].len() > 1 && !again(v) {
                    named.insert(v);
                }
                continue;
            }
            if leaf(v) || uses[v].len() < 2 {
                continue;
            }
            // An address used only to load and store prints as its path
            // each time, as C writes it.
            let addressy = uses[v].iter().all(|u| match u {
                U::At(b, i) if *i != END => match &f.ops[f.blocks[*b].effs[*i]] {
                    Op::Load(_, a) => *a == v,
                    Op::Store(_, a, x) => *a == v && *x != v,
                    _ => false,
                },
                U::Val(p) => matches!(f.ops[*p], Op::Bin(Bin::Add | Bin::Mul | Bin::Shl, ..)),
                _ => false,
            });
            let small = match f.ops[v] {
                Op::Bits { v: x, .. } => leaf(x),
                Op::Rel(_, a, b) => cost(a) + cost(b) == 0,
                _ => false,
            };
            if !(addressy && cost(v) < 5) && !small && cost(v) > 0 {
                named.insert(v);
            }
        }
        // Where each named pure value is made: the block every use is
        // under, before the first use there.
        let place = |named: &BTreeSet<V>| -> HashMap<V, (B, usize)> {
            let mut at: HashMap<V, (B, usize)> = HashMap::new();
            fn sites(
                v: V,
                uses: &[Vec<U>],
                named: &BTreeSet<V>,
                at: &mut HashMap<V, (B, usize)>,
                out: &mut Vec<(B, usize)>,
                go: &Find,
            ) {
                for u in &uses[v] {
                    match u {
                        U::At(b, i) => out.push((*b, *i)),
                        U::Val(p) if named.contains(p) => out.push(go(*p, at)),
                        U::Val(p) => sites(*p, uses, named, at, out, go),
                    }
                }
            }
            fn site(
                v: V,
                uses: &[Vec<U>],
                named: &BTreeSet<V>,
                at: &mut HashMap<V, (B, usize)>,
                dom: &dyn Fn(usize, usize) -> usize,
                after: &dyn Fn(V) -> Option<(B, usize)>,
            ) -> (B, usize) {
                if let Some(&x) = at.get(&v) {
                    return x;
                }
                let mut out = vec![];
                sites(v, uses, named, at, &mut out, &|p, at| {
                    site(p, uses, named, at, dom, after)
                });
                let b = out.iter().map(|x| x.0).reduce(dom).unwrap_or(0);
                let mut i = out
                    .iter()
                    .filter(|x| x.0 == b)
                    .map(|x| x.1)
                    .min()
                    .unwrap_or(END);
                // As soon as the call or load it reads is made, so that this
                // stays where it was.
                if let Some(e) = after(v).filter(|e| e.0 == b) {
                    i = i.min(e.1 + 1);
                }
                at.insert(v, (b, i));
                (b, i)
            }
            // The last effect a value reads directly, if all it reads is
            // made by then.
            let after = |v: V| -> Option<(B, usize)> {
                fn go(
                    f: &Fun,
                    pos: &HashMap<V, (B, usize)>,
                    v: V,
                    out: &mut Vec<Option<(B, usize)>>,
                    d: usize,
                ) {
                    for u in f.ops[v].uses() {
                        if f.ops[u].is_effect() {
                            out.push(pos.get(&u).copied());
                        } else if d < 12 && !matches!(f.ops[u], Op::Phi(_)) {
                            go(f, pos, u, out, d + 1);
                        }
                    }
                }
                let mut r = vec![];
                go(f, &pos, v, &mut r, 0);
                let b = r.first().copied()??.0;
                r.iter()
                    .all(|x| x.is_some_and(|x| x.0 == b))
                    .then(|| r.iter().map(|x| x.unwrap()).max().unwrap())
            };
            for &v in named {
                if !f.ops[v].is_effect() && !matches!(f.ops[v], Op::Phi(_)) {
                    site(v, &uses, named, &mut at, &dom, &after);
                }
            }
            at
        };
        // A call or load used once is written where it is used, unless
        // that would move it past something it may not pass.
        let rom = |e: V| self.in_rom(e);
        let loads = |e: V| matches!(f.ops[e], Op::Load(..)) && !f.io_load(e);
        let swap = |a: V, b: V| rom(a) || rom(b) || loads(a) && loads(b) && !(io(a) && io(b));
        // What each block's own test reads.
        let mut tested: Vec<BTreeSet<V>> = vec![BTreeSet::new(); nb];
        for b in f.live_blocks() {
            let mut work = f.blocks[b].term.uses();
            while let Some(v) = work.pop() {
                if tested[b].insert(v) && !matches!(f.ops[v], Op::Phi(_)) {
                    work.extend(f.ops[v].uses());
                }
            }
        }
        let users = uses_map(f);
        let mut at;
        loop {
            at = place(&named);
            let mut bad: Option<V> = None;
            for b in f.live_blocks() {
                let effs = &f.blocks[b].effs;
                for (i, &e) in effs.iter().enumerate() {
                    if named.contains(&e) || uses[e].is_empty() || matches!(f.ops[e], Op::Store(..))
                    {
                        continue;
                    }
                    let shy = matches!(f.ops[e], Op::Call(..)) || io(e);
                    let mut sites: Vec<(B, usize)> = vec![];
                    // Each value it is written in, and whether that may be
                    // written more than once.
                    let mut work = vec![(e, again(e))];
                    let mut ok = true;
                    while let Some((v, often)) = work.pop() {
                        ok &= uses[v].len() == 1 || often;
                        for u in &uses[v] {
                            match *u {
                                U::At(b, END) => {
                                    // Not where it might not run.
                                    let forks = f.blocks[b].term.succs().len() > 1;
                                    ok &= !(shy && forks) || tested[b].contains(&e);
                                    sites.push((b, END));
                                }
                                U::At(b, i) => {
                                    let g = f.blocks[b].effs[i];
                                    if named.contains(&g)
                                        || uses[g].is_empty()
                                        || matches!(f.ops[g], Op::Store(..))
                                    {
                                        sites.push((b, i));
                                    } else {
                                        work.push((g, often || !shy && again(g)));
                                    }
                                }
                                U::Val(p) => {
                                    let choice = match f.ops[p] {
                                        Op::Sel(..) => true,
                                        Op::Bin(Bin::And | Bin::Or, ..) => self.maybe[p] <= 1,
                                        _ => false,
                                    };
                                    ok &= !(shy && choice);
                                    match named.contains(&p) {
                                        true => sites.push(at[&p]),
                                        false => work.push((p, often)),
                                    }
                                }
                            }
                        }
                    }
                    let end = sites.iter().map(|s| s.1).max().unwrap_or(0);
                    ok &= sites.iter().all(|s| s.0 == b);
                    // What is done before all of it is printed: statements,
                    // or written into the same one and in order.
                    ok = ok
                        && effs[i + 1..end.min(effs.len())].iter().all(|&g| {
                            swap(e, g)
                                || sites.len() == 1
                                    && !named.contains(&g)
                                    && !uses[g].is_empty()
                                    && !matches!(f.ops[g], Op::Store(..))
                                    && self.before(&users, &named, e, g)
                        });
                    if !ok {
                        bad = Some(e);
                    }
                    if bad.is_some() {
                        break;
                    }
                }
                if bad.is_some() {
                    break;
                }
            }
            match bad {
                Some(e) => {
                    named.insert(e);
                }
                None => break,
            }
        }
        // Variables: parameters, then the named values.
        self.need = self.needed();
        let nparams = f.sig.params.len();
        for n in 0..nparams {
            self.vars.push(Local {
                name: String::new(),
                t: self.param_t(f.key, n),
                param: Some(n),
                from: vec![],
                origins: vec![],
            });
        }
        for v in (0..f.ops.len()).filter(|&v| live[v]) {
            if let Op::Param(n) = f.ops[v] {
                self.var.insert(v, n);
            }
        }
        let firsts: Vec<V> = {
            let mut o: Vec<V> = named.iter().copied().collect();
            let key = |v: V| -> (usize, usize) {
                let (b, i) = pos
                    .get(&v)
                    .or_else(|| at.get(&v))
                    .copied()
                    .unwrap_or_else(|| (home[&v], 0));
                (
                    num[b],
                    if matches!(f.ops[v], Op::Phi(_)) {
                        0
                    } else {
                        i.saturating_add(1)
                    },
                )
            };
            o.sort_by_key(|&v| (key(v), v));
            o
        };
        // Phis first, so that what reads them knows their types.
        for pass in 0..2 {
            for &v in &firsts {
                if matches!(f.ops[v], Op::Phi(_)) == (pass == 0) {
                    self.forget();
                    let t = self.var_t(v);
                    self.vars.push(Local {
                        name: String::new(),
                        t,
                        param: None,
                        from: vec![v],
                        origins: vec![],
                    });
                    self.var.insert(v, self.vars.len() - 1);
                }
            }
        }
        self.forget();

        // One variable for a phi and what flows into it, where both are
        // never needed at once.
        let order = self.order(&at);
        self.merge(&named, &order);
        self.settle_types(&named);

        // Each block's statements.
        let mut nodes = Vec::new();
        for b in 0..nb {
            if f.blocks[b].dead {
                nodes.push(Node {
                    s: vec![],
                    to: Go::Stop,
                });
                continue;
            }
            let bl = &f.blocks[b];
            let mut s = vec![];
            let pure = &order[b];
            let mut pi = 0;
            let mut flush = |upto: usize, s: &mut Vec<S>, me: &Maker| {
                while pi < pure.len() && pure[pi].0 <= upto {
                    let v = pure[pi].1;
                    s.push(me.set(v));
                    pi += 1;
                }
            };
            for (i, &e) in bl.effs.iter().enumerate() {
                flush(i, &mut s, self);
                match &f.ops[e] {
                    Op::Store(w, a, x) => s.push(self.store(*w, *a, *x)),
                    _ if named.contains(&e) => s.push(self.set(e)),
                    _ if uses[e].is_empty() => s.push(S::Do(self.whole(e))),
                    _ => {}
                }
            }
            flush(END, &mut s, self);
            let edge = |me: &Maker, t: B| Edge {
                to: t,
                set: me.copies(b, t),
            };
            let to = match &bl.term {
                Term::Jump(t) => Go::To(edge(self, *t)),
                Term::Br(c, x, y) => Go::If(self.truth(*c), edge(self, *x), edge(self, *y)),
                Term::Switch(v, c, d) => {
                    let x = self.subject(*v);
                    Go::Switch(
                        x,
                        c.iter().map(|&(k, t)| (k, edge(self, t))).collect(),
                        d.map(|d| edge(self, d)),
                    )
                }
                Term::Ret(v) => Go::Ret(v.first().map(|&v| self.at(v, &self.ret_t(f.key)))),
                Term::Stop | Term::Leave(..) => Go::Stop,
            };
            if f.sig.ret == 2 {
                return Err("returns 64 bits".into());
            }
            nodes.push(Node { s, to });
        }
        Ok(nodes)
    }

    /// Whether, written into one statement, `a` runs before `b`.
    fn before(&self, users: &HashMap<V, Vec<V>>, named: &BTreeSet<V>, a: V, b: V) -> bool {
        // `b` contains `a`: an argument runs first.
        let ups = |mut v: V| {
            let mut r = vec![v];
            while let Some(u) = users.get(&v).and_then(|u| u.first()) {
                r.push(*u);
                v = *u;
                if r.len() > 60 {
                    break;
                }
            }
            r
        };
        let (ua, ub) = (ups(a), ups(b));
        if ua.contains(&b) {
            return true;
        }
        if ub.contains(&a) {
            return false;
        }
        // Their first common user: the one printed further left is first.
        let Some(&c) = ua.iter().find(|x| ub.contains(x)) else {
            return false;
        };
        let (na, nb) = (
            ua.iter().position(|&x| x == c).unwrap(),
            ub.iter().position(|&x| x == c).unwrap(),
        );
        // What has a name on the way is a statement before.
        if ua[..na].iter().chain(&ub[..nb]).any(|v| named.contains(v)) {
            return false;
        }
        let (ia, ib) = (ua[na - 1], ub[nb - 1]);
        match &self.f.ops[c] {
            Op::Call(To::Fn(_), args) => {
                args.iter().position(|&x| x == ia) < args.iter().position(|&x| x == ib)
            }
            // Most are printed in this order: what comes out otherwise is
            // found ([`crate::order`]).
            Op::Bin(_, x, _) | Op::Rel(_, x, _) => ia == *x && ia != ib,
            // A store's place: no.
            _ => false,
        }
    }

    /// Each block's pure values with a name, in the order they are made, each
    /// with the effect it is in front of.
    fn order(&self, at: &HashMap<V, (B, usize)>) -> Vec<Vec<(usize, V)>> {
        let f = self.f;
        let mut left: Vec<Vec<(usize, V)>> = vec![vec![]; f.blocks.len()];
        for (&v, &(b, i)) in at {
            left[b].push((i, v));
        }
        // A join's next value (`i + 1`): what reads the join's old value
        // goes first, so that the two can be one variable.
        let next: BTreeSet<V> = (0..f.ops.len())
            .filter_map(|p| match &f.ops[p] {
                Op::Phi(a) => Some(a.iter().map(move |x| (p, x.1))),
                _ => None,
            })
            .flatten()
            .filter(|&(p, v)| f.ops[v].uses().contains(&p))
            .map(|x| x.1)
            .collect();
        // Whether `v` is made from `u` in the same place.
        fn from(f: &Fun, v: V, u: V, d: usize) -> bool {
            let own = |v: V| f.ops[v].is_effect() || matches!(f.ops[v], Op::Phi(_));
            let uses = if own(v) || d > 40 {
                vec![]
            } else {
                f.ops[v].uses()
            };
            uses.iter().any(|&x| x == u || from(f, x, u, d + 1))
        }
        for l in &mut left {
            l.sort_by_key(|&(i, v)| (i, next.contains(&v), v));
            let mut out: Vec<(usize, V)> = vec![];
            while !l.is_empty() {
                // The first that needs none of the others.
                let ready = |&k: &usize| {
                    let (i, v) = l[k];
                    !l.iter().any(|&(j, u)| j <= i && u != v && from(f, v, u, 0))
                };
                let k = (0..l.len()).find(ready).unwrap_or(0);
                out.push(l.remove(k));
            }
            *l = out;
        }
        left
    }

    /// Join variables that are one in C: a phi and its arguments.
    fn merge(&mut self, named: &BTreeSet<V>, order: &[Vec<(usize, V)>]) {
        let f = self.f;
        // What each value reads, down to variables.
        fn reads(f: &Fun, named: &HashMap<V, Var>, v: V, out: &mut BTreeSet<V>, top: bool) {
            if !top && named.contains_key(&v) {
                out.insert(v);
                return;
            }
            if matches!(f.ops[v], Op::Phi(_)) {
                return;
            }
            for u in f.ops[v].uses() {
                reads(f, named, u, out, false);
            }
        }
        // One value for each parameter.
        let nb = f.blocks.len();
        // Each block's steps, in order: (made, read).
        let mut steps: Vec<Vec<(Option<V>, BTreeSet<V>)>> = vec![vec![]; nb];
        for b in f.live_blocks() {
            let bl = &f.blocks[b];
            let pure = &order[b];
            let mut pi = 0;
            for (i, &e) in bl.effs.iter().enumerate() {
                while pi < pure.len() && pure[pi].0 <= i {
                    let mut r = BTreeSet::new();
                    reads(f, &self.var, pure[pi].1, &mut r, true);
                    steps[b].push((Some(pure[pi].1), r));
                    pi += 1;
                }
                let mut r = BTreeSet::new();
                reads(f, &self.var, e, &mut r, true);
                steps[b].push((named.contains(&e).then_some(e), r));
            }
            while pi < pure.len() {
                let mut r = BTreeSet::new();
                reads(f, &self.var, pure[pi].1, &mut r, true);
                steps[b].push((Some(pure[pi].1), r));
                pi += 1;
            }
            let mut r = BTreeSet::new();
            for u in bl.term.uses() {
                reads(f, &self.var, u, &mut r, false);
            }
            steps[b].push((None, r));
        }
        // Liveness. What an edge's copies read is read at the block's end.
        let mut live_in: Vec<BTreeSet<V>> = vec![BTreeSet::new(); nb];
        let edge_reads = |b: B, me: &Maker| {
            let mut r = BTreeSet::new();
            for t in f.blocks[b].term.succs() {
                for &p in &f.blocks[t].phis {
                    if let Op::Phi(a) = &f.ops[p] {
                        for x in a.iter().filter(|x| x.0 == b) {
                            reads(f, &me.var, x.1, &mut r, false);
                        }
                    }
                }
            }
            r
        };
        loop {
            let mut changed = false;
            for b in (0..nb).rev().filter(|&b| !f.blocks[b].dead) {
                let mut l: BTreeSet<V> = edge_reads(b, self);
                for t in f.blocks[b].term.succs() {
                    l.extend(live_in[t].iter().filter(|v| !f.blocks[t].phis.contains(v)));
                }
                for (made, read) in steps[b].iter().rev() {
                    if let Some(m) = made {
                        l.remove(m);
                    }
                    l.extend(read);
                }
                if l != live_in[b] {
                    live_in[b] = l;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        // Two values clash if one is made while the other is needed later.
        let mut clash: BTreeSet<(V, V)> = BTreeSet::new();
        let mut hit = |a: V, b: V| {
            clash.insert((a.min(b), a.max(b)));
        };
        for b in f.live_blocks() {
            let mut l: BTreeSet<V> = edge_reads(b, self);
            let mut out = BTreeSet::new();
            for t in f.blocks[b].term.succs() {
                out.extend(
                    live_in[t]
                        .iter()
                        .copied()
                        .filter(|v| !f.blocks[t].phis.contains(v)),
                );
                // A phi set on this edge while others live past it.
                for &p in &f.blocks[t].phis {
                    for &o in live_in[t].iter().filter(|&&o| o != p) {
                        hit(p, o);
                    }
                    // And past the other ways out.
                    for t2 in f.blocks[b].term.succs() {
                        if t2 != t {
                            for &o in &live_in[t2] {
                                if o == p || !f.blocks[t2].phis.contains(&o) {
                                    // Set only on this edge: no clash.
                                    let _ = o;
                                }
                            }
                        }
                    }
                }
            }
            l.extend(out);
            for (made, read) in steps[b].iter().rev() {
                if let Some(m) = made {
                    l.remove(m);
                    for &o in &l {
                        hit(*m, o);
                    }
                }
                l.extend(read);
            }
            // Phis of one block are all made at once.
            for &p in &f.blocks[b].phis {
                for &q in f.blocks[b].phis.iter().chain(&live_in[b]) {
                    if p != q {
                        hit(p, q);
                    }
                }
            }
        }
        // Copies on one edge that read what another of them sets need the
        // old value: those stay apart.
        let mut class: HashMap<Var, Vec<V>> = HashMap::new();
        for (&v, &n) in &self.var {
            class.entry(n).or_default().push(v);
        }
        for b in f.live_blocks().collect::<Vec<_>>() {
            for &p in &f.blocks[b].phis {
                let Op::Phi(a) = &f.ops[p] else { continue };
                for &(_, v) in a {
                    let (Some(&x), Some(&y)) = (self.var.get(&p), self.var.get(&v)) else {
                        continue;
                    };
                    if x == y {
                        continue;
                    }
                    let (cx, cy) = (class[&x].clone(), class[&y].clone());
                    let Some(both) = self.one_type(x, &cx, y, &cy) else {
                        continue;
                    };
                    if cx
                        .iter()
                        .any(|a| cy.iter().any(|b| clash.contains(&(*a.min(b), *a.max(b)))))
                    {
                        continue;
                    }
                    // The parameter's variable stays.
                    let (keep, gone) = if self.vars[y].param.is_some() {
                        (y, x)
                    } else {
                        (x, y)
                    };
                    if self.vars[gone].param.is_some() {
                        continue;
                    }
                    let mv = class.remove(&gone).unwrap();
                    for v in &mv {
                        self.var.insert(*v, keep);
                    }
                    self.vars[keep].from.extend(mv.iter().copied());
                    self.vars[keep].t = both;
                    class.get_mut(&keep).unwrap().extend(mv);
                }
            }
        }
    }
    pub fn var_of(&self) -> &HashMap<V, Var> {
        &self.var
    }
    pub fn obj_types(&self) -> &[Ty] {
        &self.obj_ty
    }
}

fn uses_map(f: &Fun) -> HashMap<V, Vec<V>> {
    let live = f.live();
    let mut m: HashMap<V, Vec<V>> = HashMap::new();
    for v in (0..f.ops.len()).filter(|&v| live[v]) {
        if !matches!(f.ops[v], Op::Phi(_)) {
            for u in f.ops[v].uses() {
                m.entry(u).or_default().push(v);
            }
        }
    }
    m
}

/// The program of `f`, which does all that a device could see as often as the
/// code and in its order, where it can be written so.
pub fn program(w: &Game, f: &Fun) -> Result<Prog, String> {
    let code = Order::of(w, f);
    let mut apart = BTreeSet::new();
    loop {
        let mut p = written(w, f, &code, &apart)?;
        let late = code.late(&p, &apart).unwrap_or_default();
        if late.is_empty() {
            p.moved = code.moved(&p);
            return Ok(p);
        }
        apart.extend(late);
    }
}

/// The same with these of its calls and loads each in a variable.
fn written(w: &Game, f: &Fun, code: &Order, apart: &BTreeSet<V>) -> Result<Prog, String> {
    let maybe = crate::simp::maybe_bits(f, &|f, v| w.narrow(f, v));
    let mut m = Maker::new(w, f, maybe);
    m.asked = code.asked.clone();
    m.apart = apart.clone();
    let mut g = m.graph()?;
    if let Some(u) = m.unsaid.take() {
        return Err(format!("no form for {u}"));
    }
    crate::shape::simplify(&mut g, &m.vars);
    crate::shape::untangle(&mut g, &m.vars)?;
    let body = crate::shape::nest(&g)?;
    let mut p = Prog {
        key: f.key,
        name: f.sig.name.clone(),
        objs: f
            .objs
            .iter()
            .zip(m.obj_types())
            .map(|(o, t)| (String::new(), o.off, t.clone()))
            .collect(),
        lent: BTreeSet::new(),
        even: vec![],
        frame: f.frame.unwrap_or(0),
        ret: (f.sig.ret > 0).then(|| m.ret_t(f.key)),
        nparams: f.sig.params.len(),
        moved: Moved::default(),
        vars: std::mem::take(&mut m.vars),
        body,
    };
    let of: HashMap<V, Var> = (p.vars.iter().enumerate())
        .flat_map(|(n, l)| l.from.iter().map(move |&v| (v, n)))
        .collect();
    for (o, vs) in f.known() {
        if let Some(&n) = vs.iter().find_map(|v| of.get(v)) {
            p.vars[n].origins.push(o);
        }
    }
    for l in &mut p.vars {
        // Where it is made before where it is joined.
        l.origins.sort_by_key(|o| (o.join, *o));
    }
    crate::shape::finish(&mut p);
    crate::reach::evens(&mut p);
    p.lent = crate::reach::lent(&p.body, p.objs.len());
    for &i in &p.lent {
        p.frame = p.frame.max(p.objs[i].1.unsigned_abs());
    }
    if f.frame.is_none() && p.framed(w) {
        return Err("calls from more than one depth of its stack".into());
    }
    crate::reach::apart(w, &mut p);
    Ok(p)
}

/// Whether `v` is used as an address may be, and not only for its bits.
fn followed(f: &Fun, v: V) -> bool {
    let live = f.live();
    let ends = f.live_blocks().flat_map(|b| f.blocks[b].term.uses());
    let by = |o: &Op| {
        let on = matches!(o, Op::Bin(Bin::Add | Bin::Sub, ..) | Op::Phi(_));
        on || matches!(
            o,
            Op::Sel(..) | Op::Copy(_) | Op::Load(..) | Op::Store(..) | Op::Call(..)
        )
    };
    let mut ops = (0..f.ops.len()).filter(|&u| live[u] && by(&f.ops[u]));
    ops.any(|u| f.ops[u].uses().contains(&v)) || ends.into_iter().any(|u| u == v)
}

/// Why the print doesn't have what someone says of a function's locals: each
/// with the place and the kind of the fact.
pub fn unused(w: &Game, l: &crate::lift::Lifted) -> Vec<String> {
    let mut out = vec![];
    let me = l.tree.key & !1;
    let mut shown: Vec<Var> = (0..l.tree.nparams).collect();
    crate::print::declared(&l.tree.body, &mut shown);
    let var = |o: &Origin| {
        let of = l.values.origin.get(o);
        let mut all = shown.iter().map(|&v| &l.tree.vars[v]);
        all.find(|v| v.origins.contains(o) || v.from.iter().any(|v| Some(v) == of))
    };
    // One that isn't made at all is another fault.
    let made = |o: &Origin| l.values.origin.contains_key(o);
    for (o, t) in w.facts.locals(me).filter(|t| made(&t.0)) {
        let want = t.ty.as_ref().and_then(T::of);
        let why = match (var(&o), want) {
            (_, None) => "no variable can have that type".to_string(),
            (Some(v), Some(t)) if v.t == t => continue,
            (Some(v), Some(_)) => match &v.t {
                T::Bool => "the code holds a truth value there".into(),
                T::Ptr(_) => "the code holds a pointer there".into(),
                t => format!("the code holds {t:?} there").to_lowercase(),
            },
            // What a pointer points to shows where it is followed.
            (None, Some(T::Ptr(_))) if followed(l.values, l.values.origin[&o]) => continue,
            (None, Some(_)) => "it has no variable of its own in the print".into(),
        };
        out.push(format!("{} type: {why}", Spot::Local(me, o)));
    }
    let name = |o: &Origin| w.facts.name(&Thing::Spot(Spot::Local(me, *o)));
    let names = w.facts.names().filter(|n| n.1.by.of_ours());
    let names = names.map(|n| (n.0, "name"));
    for (at, kind) in names.chain(w.facts.abouts().map(|a| (a, "about"))) {
        let Thing::Spot(Spot::Local(f, o)) = at else {
            continue;
        };
        if *f != me || !made(o) {
            continue;
        }
        let why = match var(o) {
            None => "it has no variable of its own in the print".to_string(),
            Some(v) => match (v.param, v.origins.iter().find_map(name)) {
                (Some(n), _) => format!("it is one variable with param.{n} in the print"),
                (_, Some(n)) if kind == "name" && name(o).is_some_and(|me| me != n) => {
                    format!("it is one variable with {n} in the print")
                }
                _ => continue,
            },
        };
        out.push(format!("{at} {kind}: {why}"));
    }
    out
}
