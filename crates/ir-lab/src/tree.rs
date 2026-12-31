//! The program level: variables, types, fields, conditions and loops as a
//! tree, made from the value level. Everything the printer needs is decided
//! here; the tree can be run, so it is checked before any Rust exists.

use crate::value::{B, Bin, Fun, Op, Rel, Term, To, V, W};
use crate::world::World;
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
    Call(Callee, Vec<X>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Callee {
    Fn(u32),
    Ptr(Box<X>),
    Bios(u8),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Root {
    Global(u32),
    Ptr(Box<X>),
    /// A stack object.
    Local(usize),
    /// An address no type explains.
    Raw(Box<X>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Field(String, u32),
    Idx(X, u32),
    /// Element `n` of what a pointer points at.
    At(X, u32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub root: Root,
    pub steps: Vec<Step>,
    /// What is there.
    pub ty: Ty,
    /// A bitfield of it: name, lowest bit, width.
    pub bits: Option<(String, u8, u8)>,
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
}

pub struct Prog {
    pub key: u32,
    pub name: String,
    pub vars: Vec<Local>,
    pub objs: Vec<(String, i32, Ty)>,
    pub ret: Option<T>,
    pub body: Vec<S>,
    pub nparams: usize,
}

/// What the types say, from the names file and from facts.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// A function's parameter's C type, by function and index.
    pub params: BTreeMap<(u32, usize), String>,
    /// A function's result's C type.
    pub rets: BTreeMap<u32, String>,
    /// A value's C type in one function.
    pub values: BTreeMap<(u32, V), String>,
    /// A global's C type.
    pub globals: BTreeMap<u32, String>,
    /// A stack object's size and C type, by its offset.
    pub objs: BTreeMap<(u32, i32), (u32, String)>,
    /// How many arguments a call through a pointer passes, by its address.
    pub arity: BTreeMap<(u32, u32), usize>,
    pub names: BTreeMap<(u32, V), String>,
    /// The bits a function's result can have, where that is known.
    pub bits: BTreeMap<u32, u32>,
    /// Blocks to copy to each place that jumps to them.
    pub splits: BTreeMap<u32, Vec<usize>>,
    /// What a value is instead.
    pub rewrites: BTreeMap<(u32, V), String>,
    /// How many arguments a call through this field or global passes.
    pub slot_args: BTreeMap<String, usize>,
    /// A function's result's C type where an argument is this constant.
    pub cases: BTreeMap<(u32, usize, u32), String>,
}

impl Facts {
    /// The stack objects of `k` whose size is given.
    pub fn sizes(&self, k: u32) -> BTreeMap<i32, u32> {
        self.objs
            .range((k, i32::MIN)..=(k, i32::MAX))
            .map(|(k, v)| (k.1, v.0))
            .collect()
    }
    pub fn narrow(&self, f: &Fun, v: V) -> u32 {
        match &f.ops[v] {
            Op::Call(To::Fn(k), _) => self.bits.get(k).copied().unwrap_or(!0),
            _ => !0,
        }
    }
}

/// An address in parts: what it starts from, a constant, and scaled values.
#[derive(Clone, Debug)]
struct Sum {
    terms: Vec<(V, u32)>,
    c: i64,
    sp: Option<i32>,
}

pub struct Maker<'a> {
    pub w: &'a World,
    pub f: &'a Fun,
    pub facts: &'a Facts,
    pub maybe: Vec<u32>,
    memo: std::cell::RefCell<HashMap<V, Option<Ty>>>,
    /// Values with a variable of their own.
    var: HashMap<V, Var>,
    pub vars: Vec<Local>,
    obj_ty: Vec<Ty>,
    pub raw: std::cell::Cell<usize>,
    /// The value being made: its own variable doesn't hold it yet.
    making: std::cell::Cell<Option<V>>,
    /// A value the tree has no form for.
    unsaid: std::cell::RefCell<Option<String>>,
}

const DEEP: u32 = 1 << 20;

impl<'a> Maker<'a> {
    pub fn new(w: &'a World, f: &'a Fun, facts: &'a Facts, maybe: Vec<u32>) -> Maker<'a> {
        let mut m = Maker {
            w,
            f,
            facts,
            maybe,
            memo: Default::default(),
            var: HashMap::new(),
            vars: vec![],
            obj_ty: vec![],
            raw: Default::default(),
            making: Default::default(),
            unsaid: Default::default(),
        };
        m.obj_ty = (0..f.objs.len()).map(|i| m.object(i)).collect();
        m
    }

    /// What a C pointer type points at: an array too (`u16 (*)[8]`).
    fn pointee(&self, c: &str) -> Option<Ty> {
        let types = &self.w.names.typed;
        if let Some((e, n)) = c.split_once("(*)[") {
            let n = n.strip_suffix(']')?.parse().ok()?;
            return Some(Ty::Array(Box::new(types.of_c(e.trim())?), n));
        }
        types.pointee(c)
    }

    pub fn param_ty(&self, k: u32, n: usize) -> String {
        if let Some(t) = self.facts.params.get(&(k, n)) {
            return t.clone();
        }
        self.w
            .sigs
            .get(&k)
            .and_then(|s| s.params.get(n))
            .map(|p| p.ty.clone())
            .unwrap_or_default()
    }

    pub fn ret_ty(&self, k: u32) -> String {
        if let Some(t) = self.facts.rets.get(&k) {
            return t.clone();
        }
        self.w
            .sigs
            .get(&k)
            .map(|s| s.ret_ty.clone())
            .unwrap_or_default()
    }

    /// The type of a stack object: what the calls it is passed to take, or
    /// how it is read and written.
    fn object(&self, i: usize) -> Ty {
        let o = &self.f.objs[i];
        let types = &self.w.names.typed;
        if let Some((_, t)) = self.facts.objs.get(&(self.f.key, o.off))
            && let Some(t) = types.of_c(t)
        {
            return t;
        }
        let esc = crate::frame::escapes(self.f);
        let mut best = None;
        for e in esc.get(&o.off).into_iter().flatten() {
            if let crate::frame::Escape::Arg(To::Fn(k), n) = e
                && let Some(t) = self.pointee(&self.param_ty(*k, *n))
            {
                let s = types.size(&t);
                if s > 0 && o.size % s == 0 {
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

    fn sum(&self, v: V) -> Sum {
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
        let types = &self.w.names.typed;
        let known = |t: Ty| (types.size(&t) > 0).then_some(t);
        if let Some(t) = self.facts.values.get(&(self.f.key, v)) {
            return self.pointee(t).and_then(known);
        }
        match &self.f.ops[v] {
            Op::Param(n) => self.pointee(&self.param_ty(self.f.key, *n)).and_then(known),
            Op::Call(To::Fn(k), args) => {
                let case = args
                    .iter()
                    .enumerate()
                    .find_map(|(i, &a)| self.facts.cases.get(&(*k, i, self.f.konst(a)?)));
                case.and_then(|t| self.pointee(t))
                    .or_else(|| self.pointee(&self.ret_ty(*k)))
                    .and_then(known)
            }
            Op::Load(W::W, a) => match self.place(*a, Some((W::W, None))) {
                Some(Place { ty: Ty::Ptr(t), .. }) => known(*t),
                _ => None,
            },
            Op::Const(c) => {
                let (a, t) = self.global_at(*c)?;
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

    /// Whether a function's result has no type but its width.
    pub fn plain_ret(&self, k: u32) -> bool {
        !self.facts.rets.contains_key(&k) && self.ret_ty(k) == "u32"
    }

    /// The struct and offset of a plain word at address `a`.
    pub fn word_field(&self, a: V) -> Option<(String, u32)> {
        let p = self.place(a, Some((W::W, None)))?;
        if p.ty != Ty::U32 {
            return None;
        }
        let Some(Step::Field(_, o)) = p.steps.last() else {
            return None;
        };
        // The struct that has it: the path without its last step.
        let mut t = match &p.root {
            Root::Global(c) => self.global_at(*c)?.1,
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
                    .names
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
        if self.place(a, Some((w, None))).is_some()
            || self.in_unit(a, w, matches!(self.f.ops[e], Op::Store(..)))
        {
            return true;
        }
        match self.f.ops[e] {
            Op::Store(_, _, x) => self.bit_store(w, a, x).is_some(),
            _ => {
                let wide = [W::H, W::W].iter().any(|&x| {
                    x.bytes() > w.bytes()
                        && self
                            .place(a, Some((x, None)))
                            .is_some_and(|p| !matches!(p.ty, Ty::Ptr(_)))
                });
                wide || {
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
        if let Some(n) = self.facts.arity.get(&(self.f.key, e as u32)) {
            return Some(*n);
        }
        self.facts.slot_args.get(&self.slot(target)?).copied()
    }

    pub fn datum(&self, c: u32) -> Option<(u32, Ty)> {
        self.global_at(c)
    }

    fn global_at(&self, c: u32) -> Option<(u32, Ty)> {
        let types = &self.w.names.typed;
        if let Some((&a, t)) = self.facts.globals.range(..=c).next_back()
            && let Some(t) = types.of_c(t)
            && c - a < types.size(&t)
        {
            return Some((a, t));
        }
        if !self.w.typed || !crate::check::pointer(c) {
            return None;
        }
        let (a, t) = types.global_at(c)?;
        // `extern const u8 x[]`: its size isn't the datum's.
        Some((a, t.clone()))
    }

    /// Where address `v` is, in typed terms: for an access of a width and
    /// some of its bits, or (`None`) for the address itself.
    pub fn place(&self, v: V, want: Option<(W, Option<(u8, u8)>)>) -> Option<Place> {
        let s = self.sum(v);
        let types = &self.w.names.typed;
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
                let root = Root::Ptr(Box::new(self.x(p)));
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
            if let Some((a, t)) = self.global_at(c) {
                if let Some(p) =
                    self.path(Root::Global(a), &t, (c - a) as i64, s.terms.clone(), want)
                {
                    return Some(p);
                }
            }
            // `gTable[i - 1]`: the constant is before the table.
            if !s.terms.is_empty() {
                for back in 1..=4u32 {
                    let k = s.terms.iter().map(|t| t.1).min().unwrap();
                    if let Some((a, t)) = self.global_at(c.wrapping_add(k.wrapping_mul(back)))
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

    fn path(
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
        let types = &self.w.names.typed;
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
                let mut x: Option<X> = None;
                for (v, k) in here {
                    let k = k as i64 / es;
                    let mut y = self.x(v);
                    if k != 1 {
                        y = self.bin(Bin::Mul, y, int(k as u32));
                    }
                    x = Some(match x {
                        None => y,
                        Some(x) => self.bin(Bin::Add, x, y),
                    });
                }
                let x = match x {
                    None => int(c as u32),
                    Some(x) if c != 0 => self.bin(Bin::Add, x, int(c as u32)),
                    Some(x) => x,
                };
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
                    .map(|f| (f.0.to_string(), f.1, f.2.clone()))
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
                matches!(want, Some((_, Some(crate::learned::PART))))
                    && terms.is_empty()
                    && crate::learned::storage(self.w, p, n, off, want.unwrap().0)
            }
            t => {
                let Some((w, bits)) = want else {
                    return off == 0 && terms.is_empty();
                };
                if bits == Some(crate::learned::PART) {
                    return terms.is_empty() && crate::learned::part(p, t, off, w);
                }
                bits.is_none()
                    && off == 0
                    && terms.is_empty()
                    && t.scalar()
                    && types.size(t) == w.bytes()
            }
        }
    }

    /// The place an access at `v` is, typed or raw.
    pub fn access(&self, v: V, w: W) -> Place {
        self.place(v, Some((w, None)))
            .or_else(|| self.unit(v, w).filter(|p| p.bits.is_none()))
            .unwrap_or_else(|| {
                self.raw.set(self.raw.get() + 1);
                Place {
                    root: Root::Raw(Box::new(self.to(self.x(v), &T::U32))),
                    steps: vec![],
                    ty: T::int(8 * w.bytes() as u8, false).ty(),
                    bits: None,
                }
            })
    }

    // ---- expressions ----

    pub fn to(&self, x: X, t: &T) -> X {
        if x.t == *t {
            return x;
        }
        if let K::Int(c) = x.k {
            return X {
                k: K::Int(t.wrap(c)),
                t: t.clone(),
            };
        }
        // A widening then a narrowing is the narrowing.
        if let K::Cast(y) = &x.k
            && y.t.bits() >= t.bits()
            && x.t.bits() >= t.bits()
            && *t != T::Bool
        {
            return self.to((**y).clone(), t);
        }
        X {
            k: K::Cast(Box::new(x)),
            t: t.clone(),
        }
    }

    /// Both sides at one type that holds either.
    fn common(&self, a: X, b: X) -> (X, X) {
        if a.t == b.t {
            return (a, b);
        }
        let fits = |c: u32, t: &T| t.wrap(c) == c && *t != T::Bool;
        if let K::Int(c) = b.k
            && fits(c, &a.t)
        {
            let b = self.to(b, &a.t);
            return (a, b);
        }
        if let K::Int(c) = a.k
            && fits(c, &b.t)
        {
            let a = self.to(a, &b.t);
            return (a, b);
        }
        let t = if a.t.signed() || b.t.signed() {
            T::I32
        } else {
            T::U32
        };
        (self.to(a, &t), self.to(b, &t))
    }

    pub fn bin(&self, o: Bin, a: X, b: X) -> X {
        let mk = |a: X, b: X, t: T| X {
            k: K::Bin(o, Box::new(a), Box::new(b)),
            t,
        };
        match o {
            Bin::And | Bin::Or | Bin::Xor => {
                if a.t == T::Bool && b.t == T::Bool {
                    return match o {
                        Bin::And => X {
                            k: K::And(Box::new(a), Box::new(b)),
                            t: T::Bool,
                        },
                        Bin::Or => X {
                            k: K::Or(Box::new(a), Box::new(b)),
                            t: T::Bool,
                        },
                        _ => X {
                            k: K::Rel(Rel::Ne, Box::new(a), Box::new(b)),
                            t: T::Bool,
                        },
                    };
                }
                let (a, b) = self.common(self.num(a), self.num(b));
                let t = a.t.clone();
                mk(a, b, t)
            }
            Bin::Add | Bin::Sub | Bin::Mul => {
                let t = if self.num(a.clone()).t.signed() || self.num(b.clone()).t.signed() {
                    T::I32
                } else {
                    T::U32
                };
                mk(self.to(a, &t), self.to(b, &t), t)
            }
            Bin::Shl => {
                let t = if a.t.signed() { T::I32 } else { T::U32 };
                mk(self.to(a, &t), self.to(b, &T::U32), t)
            }
            Bin::Sar => mk(self.to(a, &T::I32), self.to(b, &T::U32), T::I32),
            Bin::SDiv | Bin::SRem | Bin::MulHiS => {
                mk(self.to(a, &T::I32), self.to(b, &T::I32), T::I32)
            }
            _ => mk(self.to(a, &T::U32), self.to(b, &T::U32), T::U32),
        }
    }

    /// A truth value or a pointer as a number.
    fn num(&self, x: X) -> X {
        match x.t {
            T::Bool | T::Ptr(_) => self.to(x, &T::U32),
            _ => x,
        }
    }

    pub fn rel(&self, r: Rel, a: X, b: X) -> X {
        // A comparison with 0 or 1 of a truth value is the value.
        if a.t == T::Bool
            && let K::Int(c) = b.k
        {
            match (r, c) {
                (Rel::Ne, 0) | (Rel::Eq, 1) => return a,
                (Rel::Eq, 0) | (Rel::Ne, 1) => return not(a),
                _ => {}
            }
        }
        let (a, b) = match r {
            Rel::Eq | Rel::Ne => match (&a.t, &b.k) {
                (T::Ptr(_), K::Int(0)) => {
                    let b = X {
                        k: K::Int(0),
                        t: a.t.clone(),
                    };
                    (a, b)
                }
                (T::Ptr(_), _) if a.t == b.t => (a, b),
                _ => self.common(self.num(a), self.num(b)),
            },
            Rel::Slt | Rel::Sle => {
                // Unsigned narrow values compare the same either way.
                let small = |x: &X| {
                    matches!(x.t, T::U8 | T::U16) || matches!(x.k, K::Int(c) if c as i32 >= 0)
                };
                if small(&a) && small(&b) {
                    self.common(a, b)
                } else {
                    self.common_as(a, b, true)
                }
            }
            Rel::Ult | Rel::Ule => self.common_as(a, b, false),
        };
        X {
            k: K::Rel(r, Box::new(a), Box::new(b)),
            t: T::Bool,
        }
    }

    fn common_as(&self, a: X, b: X, signed: bool) -> (X, X) {
        let (a, b) = (self.num(a), self.num(b));
        let ok = |t: &T| t.signed() == signed;
        let fits = |c: u32, t: &T| t.wrap(c) == c;
        match (&a.k, &b.k) {
            (_, K::Int(c)) if ok(&a.t) && fits(*c, &a.t) => {
                let b = self.to(b.clone(), &a.t);
                return (a, b);
            }
            (K::Int(c), _) if ok(&b.t) && fits(*c, &b.t) => {
                let a = self.to(a.clone(), &b.t);
                return (a, b);
            }
            _ if a.t == b.t && ok(&a.t) => return (a, b),
            _ => {}
        }
        let t = T::int(32, signed);
        (self.to(a, &t), self.to(b, &t))
    }

    /// `v`'s low bits as type `t`: the arithmetic itself at that type where
    /// its operands are that narrow already.
    fn narrow(&self, v: V, t: &T) -> X {
        if !self.var.contains_key(&v)
            && let Op::Bin(
                o @ (Bin::Add | Bin::Sub | Bin::Mul | Bin::And | Bin::Or | Bin::Xor),
                a,
                b,
            ) = self.f.ops[v]
        {
            let (x, y) = (self.leaf(a, t), self.leaf(b, t));
            if let (Some(x), Some(y)) = (x, y) {
                if !(matches!(x.k, K::Int(_)) && matches!(y.k, K::Int(_))) {
                    return X {
                        k: K::Bin(o, Box::new(x), Box::new(y)),
                        t: t.clone(),
                    };
                }
            }
        }
        if !self.var.contains_key(&v)
            && let Op::Neg(a) = self.f.ops[v]
            && let Some(x) = self.leaf(a, &T::int(t.bits(), true))
        {
            let s = T::int(t.bits(), true);
            return self.to(
                X {
                    k: K::Neg(Box::new(x)),
                    t: s,
                },
                t,
            );
        }
        self.to(self.num(self.x(v)), t)
    }

    /// `v` at type `t` with no arithmetic wider than it, if it is one.
    fn leaf(&self, v: V, t: &T) -> Option<X> {
        if let Some(c) = self.f.konst(v) {
            return Some(X {
                k: K::Int(t.wrap(c)),
                t: t.clone(),
            });
        }
        let x = self.x(v);
        if x.t == *t {
            return Some(x);
        }
        if x.t.bits() <= t.bits() && x.t != T::Bool && !matches!(x.t, T::Ptr(_)) {
            return Some(self.to(x, t));
        }
        if let K::Cast(y) = &x.k
            && y.t.bits() >= t.bits()
        {
            return Some(self.to((**y).clone(), t));
        }
        // An operation on such values.
        if !self.var.contains_key(&v)
            && let Op::Bin(Bin::Add | Bin::Sub | Bin::Mul | Bin::And | Bin::Or | Bin::Xor, a, b) =
                self.f.ops[v]
            && self.leaf(a, t).is_some()
            && self.leaf(b, t).is_some()
        {
            return Some(self.narrow(v, t));
        }
        matches!(self.f.ops[v], Op::Param(_) | Op::Phi(_)).then(|| self.to(x, t))
    }

    /// The value as an expression whose word is the value's.
    pub fn x(&self, v: V) -> X {
        if let Some(&n) = self.var.get(&v) {
            return X {
                k: K::Var(n),
                t: self.vars[n].t.clone(),
            };
        }
        self.whole(v)
    }

    /// A stack address no type explains: its object's, plus a number.
    fn stack_raw(&self, v: V) -> X {
        let Op::Sp(o) = self.f.ops[v] else {
            return int(0);
        };
        self.raw.set(self.raw.get() + 1);
        let i = self
            .f
            .objs
            .iter()
            .position(|b| (b.off..b.off + b.size as i32).contains(&o))
            .unwrap_or(0);
        let Some(b) = self.f.objs.get(i) else {
            return int(0);
        };
        let a = address(Place {
            root: Root::Local(i),
            steps: vec![],
            ty: self.obj_ty[i].clone(),
            bits: None,
        });
        self.bin(Bin::Add, self.to(a, &T::U32), int((o - b.off) as u32))
    }

    /// The same, made afresh even where `v` has a variable.
    fn whole(&self, v: V) -> X {
        let old = self.making.replace(Some(v));
        let x = self.whole_of(v);
        self.making.set(old);
        x
    }

    fn whole_of(&self, v: V) -> X {
        let f = self.f;
        match &f.ops[v] {
            Op::Const(c) => self.konst(*c),
            Op::Undef(_) => int(0),
            Op::Copy(a) => self.x(*a),
            Op::Not(a) => {
                let x = self.num(self.x(*a));
                let t = if x.t.signed() { T::I32 } else { T::U32 };
                X {
                    k: K::Not(Box::new(self.to(x, &t))),
                    t,
                }
            }
            Op::Neg(a) => X {
                k: K::Neg(Box::new(self.to(self.x(*a), &T::I32))),
                t: T::I32,
            },
            Op::LNot(a) => {
                let x = self.x(*a);
                if x.t == T::Bool {
                    not(x)
                } else {
                    self.rel(Rel::Eq, x, int(0))
                }
            }
            Op::Bin(Bin::Add, ..) | Op::Sp(_)
                if self.points(v).is_some() || matches!(f.ops[v], Op::Sp(_)) =>
            {
                match self.place(v, None) {
                    Some(p) => address(p),
                    None => match f.ops[v] {
                        Op::Bin(o, a, b) => self.bin(o, self.x(a), self.x(b)),
                        _ => self.stack_raw(v),
                    },
                }
            }
            Op::Bin(Bin::Add, a, b)
                if f.konst(*b)
                    .is_some_and(|c| c as i32 > -0x10000 && (c as i32) < 0) =>
            {
                self.bin(
                    Bin::Sub,
                    self.x(*a),
                    int(f.konst(*b).unwrap().wrapping_neg()),
                )
            }
            Op::Sp(_) => int(0),
            Op::Bin(o, a, b) => self.bin(*o, self.x(*a), self.x(*b)),
            Op::Rel(r, a, b) => {
                if let (Op::Bin(Bin::And, l, m), Some(c)) = (&f.ops[*a], f.konst(*b))
                    && !self.var.contains_key(a)
                    && !self.var.contains_key(l)
                    && let (Some(m), Op::Load(w, addr)) = (f.konst(*m), &f.ops[*l])
                    && matches!(r, Rel::Eq | Rel::Ne)
                    && m != 0
                {
                    let (lo, n) = (m.trailing_zeros() as u8, m.count_ones() as u8);
                    if m >> lo == crate::simp::mask(n)
                        && let Some(p) = self.place(*addr, Some((*w, Some((lo, n)))))
                    {
                        return self.rel(*r, read(p), int(c >> lo));
                    }
                }
                self.rel(*r, self.x(*a), self.x(*b))
            }
            Op::Sel(c, a, b) => {
                let c = self.truth(*c);
                let (a, b) = self.common(self.x(*a), self.x(*b));
                let t = a.t.clone();
                X {
                    k: K::If(Box::new(c), Box::new(a), Box::new(b)),
                    t,
                }
            }
            Op::Bits {
                v: x,
                lo,
                n,
                signed,
            } => {
                // A field of a loaded word.
                if !self.var.contains_key(x)
                    && let Op::Load(w, a) = &f.ops[*x]
                {
                    let whole = *lo == 0 && *n == 8 * w.bytes() as u8;
                    if whole {
                        return self.to(self.load(*a, *w), &T::int(*n, *signed));
                    }
                    if let Some(p) = self.place(*a, Some((*w, Some((*lo, *n))))) {
                        let mut r = read(p);
                        if *signed {
                            r.t = T::I32;
                        }
                        if !*signed {
                            return r;
                        }
                    }
                }
                if *lo == 0 && matches!(n, 8 | 16) {
                    return self.narrow(*x, &T::int(*n, *signed));
                }
                let x = self.num(self.x(*x));
                if matches!(n, 8 | 16) {
                    let y = self.bin(
                        if x.t.signed() { Bin::Sar } else { Bin::Shr },
                        x,
                        int(*lo as u32),
                    );
                    return self.to(y, &T::int(*n, *signed));
                }
                if *signed {
                    let up = 32 - lo - n;
                    let y = self.bin(Bin::Shl, self.to(x, &T::I32), int(up as u32));
                    return self.bin(Bin::Sar, y, int((32 - n) as u32));
                }
                let y = if *lo == 0 {
                    x
                } else {
                    self.bin(Bin::Shr, x, int(*lo as u32))
                };
                if lo + n == 32 {
                    y
                } else {
                    self.bin(Bin::And, y, int(crate::simp::mask(*n)))
                }
            }
            Op::Load(w, a) => {
                // The low part of something wider.
                if self.place(*a, Some((*w, None))).is_none() {
                    for wide in [W::H, W::W] {
                        if wide.bytes() > w.bytes()
                            && let Some(p) = self.place(*a, Some((wide, None)))
                            && !matches!(p.ty, Ty::Ptr(_))
                        {
                            return self.to(read(p), &T::int(8 * w.bytes() as u8, false));
                        }
                    }
                }
                let r = self.load(*a, *w);
                // A signed field read without its sign.
                if r.t.signed() && r.t != T::I32 {
                    self.to(r.clone(), &T::int(r.t.bits(), false))
                } else {
                    r
                }
            }
            Op::Call(to, args) => {
                let (c, t) = match to {
                    To::Fn(k) => (Callee::Fn(*k), self.ret_t(*k)),
                    To::Ptr(p) => (Callee::Ptr(Box::new(self.x(*p))), T::U32),
                    To::Swi(n) => (Callee::Bios(*n), T::U32),
                };
                let real = match to {
                    To::Ptr(p) => self.arity(v, *p).unwrap_or(args.len()),
                    _ => args.len(),
                };
                let args = args
                    .iter()
                    .take(real)
                    .enumerate()
                    .map(|(i, &a)| {
                        let want = match to {
                            To::Fn(k) => self.param_t(*k, i),
                            _ => T::U32,
                        };
                        let x = self.x(a);
                        match (&want, &x.t) {
                            (T::Ptr(_), _) => self.to(x, &want),
                            _ => {
                                let x = if want.bits() < 32 { x } else { self.num(x) };
                                self.to(x, &want)
                            }
                        }
                    })
                    .collect();
                X {
                    k: K::Call(c, args),
                    t,
                }
            }
            op @ (Op::Carry(..)
            | Op::Over(..)
            | Op::ShCarry { .. }
            | Op::Entry(_)
            | Op::Hi(_)
            | Op::Phi(_)
            | Op::Param(_)
            | Op::Store(..)) => {
                self.unsaid.replace(Some(
                    format!("{op:?}").split('(').next().unwrap().to_string(),
                ));
                X {
                    k: K::Int(0xbad),
                    t: T::U32,
                }
            }
        }
    }

    fn konst(&self, c: u32) -> X {
        if self.w.typed
            && c & 1 == 1
            && (0x0800_0000..0x0a00_0000).contains(&c)
            && self.w.sigs.contains_key(&c)
        {
            return X {
                k: K::Func(c),
                t: T::U32,
            };
        }
        if let Some((a, t)) = self.global_at(c)
            && let Some(p) = self.path(Root::Global(a), &t, (c - a) as i64, vec![], None)
        {
            return address(p);
        }
        int(c)
    }

    pub fn truth(&self, v: V) -> X {
        if let Some(c) = self.f.konst(v) {
            return X {
                k: K::Int((c != 0) as u32),
                t: T::Bool,
            };
        }
        let x = self.x(v);
        if x.t == T::Bool {
            x
        } else {
            self.rel(Rel::Ne, x, int(0))
        }
    }

    /// A function's result as its callers see it. Truth values only where
    /// the C type says so *and* the body was seen to give 0 or 1; the
    /// caller can't tell here, so `bool8` and `bool32` stay integers.
    pub fn ret_t(&self, k: u32) -> T {
        let c = self.ret_ty(k);
        if self.facts.bits.get(&k) == Some(&1)
            && (c.starts_with("bool")
                || c == "u32" && self.w.sigs.get(&k).is_some_and(|s| !s.proto))
        {
            return T::Bool;
        }
        self.t_of(&self.ret_ty(k))
    }
    pub fn param_t(&self, k: u32, n: usize) -> T {
        self.t_of(&self.param_ty(k, n))
    }
    fn t_of(&self, c: &str) -> T {
        let types = &self.w.names.typed;
        if c.is_empty() || c == "..." || c.contains("(*)(") {
            return T::U32;
        }
        if c.contains('*') {
            return match self.pointee(c) {
                Some(t) if types.size(&t) > 0 => T::Ptr(t),
                _ => T::U32,
            };
        }
        types.of_c(c).as_ref().and_then(T::of).unwrap_or(T::U32)
    }

    /// The narrowest type a variable for `v` can have.
    fn var_t(&self, v: V) -> T {
        if let Some(t) = self.points(v) {
            return match t {
                Ty::Array(e, _) if !matches!(self.f.ops[v], Op::Load(..)) => T::Ptr(*e),
                t => T::Ptr(t),
            };
        }
        let t = match &self.f.ops[v] {
            Op::Phi(_) => {
                let m = self.maybe[v];
                let mut seen = vec![];
                if m >> 8 == 0 {
                    T::U8
                } else if crate::simp::fits_signed(self.f, &self.maybe, v, 8, &mut seen) {
                    T::I8
                } else if m >> 16 == 0 {
                    T::U16
                } else if crate::simp::fits_signed(self.f, &self.maybe, v, 16, &mut vec![]) {
                    T::I16
                } else if self.signed_use(v) {
                    T::I32
                } else {
                    T::U32
                }
            }
            _ => self.whole(v).t,
        };
        t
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
fn address(p: Place) -> X {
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
        let mut named: BTreeSet<V> = BTreeSet::new();
        for v in (0..f.ops.len()).filter(|&v| live[v]) {
            if matches!(f.ops[v], Op::Phi(_)) {
                named.insert(v);
            }
            if f.ops[v].is_effect() {
                if uses[v].len() > 1 {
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
                go: &dyn Fn(V, &mut HashMap<V, (B, usize)>) -> (B, usize),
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
        let rom = |e: V| match f.ops[e] {
            Op::Load(_, a) => self.sum(a).c >= 0x0800_0000 && self.sum(a).c < 0x0a00_0000,
            _ => false,
        };
        let io = |e: V| f.io_load(e);
        let quiet = |e: V| matches!(f.ops[e], Op::Load(..)) && !io(e);
        let swap = |a: V, b: V| rom(a) || rom(b) || quiet(a) && quiet(b);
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
                    // Up to the statement that has it.
                    let mut u = uses[e][0];
                    let shy = matches!(f.ops[e], Op::Call(..)) || io(e);
                    let (rb, ri) = loop {
                        // Not where it might not run.
                        if let U::Val(p) = u
                            && shy
                            && (matches!(f.ops[p], Op::Sel(..))
                                || matches!(f.ops[p], Op::Bin(Bin::And | Bin::Or, ..))
                                    && self.maybe[p] <= 1)
                        {
                            break (usize::MAX, 0);
                        }
                        match u {
                            U::At(b, END)
                                if shy
                                    && f.blocks[b].term.succs().len() > 1
                                    && !tested[b].contains(&e) =>
                            {
                                break (usize::MAX, 0);
                            }
                            U::At(b, i)
                                if i != END
                                    && !named.contains(&f.blocks[b].effs[i])
                                    && !uses[f.blocks[b].effs[i]].is_empty() =>
                            {
                                u = uses[f.blocks[b].effs[i]][0];
                            }
                            U::At(b, i) => break (b, i),
                            U::Val(p) if named.contains(&p) => break at[&p],
                            U::Val(p) => {
                                if uses[p].len() != 1 {
                                    // Written twice: it would run twice.
                                    break (usize::MAX, 0);
                                }
                                u = uses[p][0]
                            }
                        }
                    };
                    if rb != b {
                        bad = Some(e);
                        break;
                    }
                    let end = ri.min(effs.len());
                    // Those in between that stay statements, or that are
                    // written into the same one, before or after it.
                    for (j, &g) in effs[i + 1..end].iter().enumerate() {
                        let j = i + 1 + j;
                        if swap(e, g) {
                            continue;
                        }
                        let inner = !named.contains(&g)
                            && !uses[g].is_empty()
                            && !matches!(f.ops[g], Op::Store(..));
                        if !inner {
                            bad = Some(e);
                            break;
                        }
                        // Both inline: in order only if printed in order.
                        if !self.before(&uses_map(f), e, g) {
                            bad = Some(e);
                            break;
                        }
                        let _ = j;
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
        let nparams = f.sig.params.len();
        for n in 0..nparams {
            self.vars.push(Local {
                name: String::new(),
                t: self.param_t(f.key, n),
                param: Some(n),
                from: vec![],
            });
        }
        for v in (0..f.ops.len()).filter(|&v| live[v]) {
            if let Op::Param(n) = f.ops[v] {
                self.var.insert(v, n);
            }
        }
        let order: Vec<V> = {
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
            for &v in &order {
                if matches!(f.ops[v], Op::Phi(_)) == (pass == 0) {
                    let t = self.var_t(v);
                    self.memo.borrow_mut().clear();
                    self.vars.push(Local {
                        name: String::new(),
                        t,
                        param: None,
                        from: vec![v],
                    });
                    self.var.insert(v, self.vars.len() - 1);
                }
            }
        }
        self.memo.borrow_mut().clear();

        // One variable for a phi and what flows into it, where both are
        // never needed at once.
        self.merge(&named, &at, &uses_map(f));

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
            let mut pure: Vec<(usize, V)> = at
                .iter()
                .filter(|(_, x)| x.0 == b)
                .map(|(&v, x)| (x.1, v))
                .collect();
            // A value another needs comes first.
            pure.sort();
            let depth = |v: V| -> usize {
                fn go(f: &Fun, v: V, d: usize) -> usize {
                    if f.ops[v].is_effect() || matches!(f.ops[v], Op::Phi(_)) || d > 40 {
                        0
                    } else {
                        1 + f.ops[v]
                            .uses()
                            .iter()
                            .map(|&u| go(f, u, d + 1))
                            .max()
                            .unwrap_or(0)
                    }
                }
                go(f, v, 0)
            };
            pure.sort_by_key(|&(i, v)| (i, depth(v), v));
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
            let edge = |me: &Maker, t: B| -> Edge {
                let mut set = vec![];
                for &p in &f.blocks[t].phis {
                    if let Op::Phi(a) = &f.ops[p] {
                        let v = a.iter().find(|x| x.0 == b).map(|x| x.1).unwrap_or(p);
                        if matches!(f.ops[v], Op::Undef(_)) {
                            continue;
                        }
                        let n = me.var[&p];
                        let t = me.vars[n].t.clone();
                        let x = me.fit(v, &t);
                        if x.k != K::Var(n) {
                            set.push((n, x));
                        }
                    }
                }
                Edge { to: t, set }
            };
            let to = match &bl.term {
                Term::Jump(t) => Go::To(edge(self, *t)),
                Term::Br(c, x, y) => Go::If(self.truth(*c), edge(self, *x), edge(self, *y)),
                Term::Switch(v, c, d) => {
                    let x = self.num(self.x(*v));
                    Go::Switch(
                        x,
                        c.iter().map(|&(k, t)| (k, edge(self, t))).collect(),
                        d.map(|d| edge(self, d)),
                    )
                }
                Term::Ret(v) => Go::Ret(v.first().map(|&v| {
                    let t = self.ret_t(f.key);
                    if t == T::Bool {
                        return self.truth(v);
                    }
                    self.fit(v, &t)
                })),
                Term::Stop | Term::Leave(..) => Go::Stop,
            };
            if f.sig.ret == 2 {
                return Err("returns 64 bits".into());
            }
            nodes.push(Node { s, to });
        }
        Ok(nodes)
    }

    /// `v` for a place of type `t`: its word if that fits, else its low bits
    /// (all such a place keeps).
    fn fit(&self, v: V, t: &T) -> X {
        if let Some(c) = self.f.konst(v)
            && !matches!(t, T::Ptr(_))
        {
            let x = self.konst(c);
            if matches!(x.k, K::Int(_)) {
                return X {
                    k: K::Int(t.wrap(c)),
                    t: t.clone(),
                };
            }
        }
        match t {
            T::U8 | T::I8 | T::U16 | T::I16 => {
                let x = self.x(v);
                if x.t == *t {
                    x
                } else if x.t == T::Bool {
                    self.to(x, t)
                } else {
                    self.narrow(v, t)
                }
            }
            _ => self.to(self.x(v), t),
        }
    }

    fn set(&self, v: V) -> S {
        let n = self.var[&v];
        let t = self.vars[n].t.clone();
        let x = self.whole(v);
        // Merged with a phi: an assignment.
        let x = self.to(x, &t);
        S::Set(n, x)
    }

    fn store(&self, w: W, a: V, v: V) -> S {
        let f = self.f;
        // A bitfield's update.
        if let Some((p, x)) = self.bit_store(w, a, v) {
            return S::Store(p, x);
        }
        if let Some(s) = self.part_store(a, w, &|t| self.fit(v, t)) {
            return s;
        }
        let p = self.access(a, w);
        let t = T::of(&p.ty).unwrap_or(T::int(8 * w.bytes() as u8, false));
        let _ = f;
        S::Store(p, self.fit(v, &t))
    }

    /// `word = word & !mask | value << lo`, where the bits are a field's.
    fn bit_store(&self, w: W, a: V, v: V) -> Option<(Place, X)> {
        let f = self.f;
        let same = |l: V| {
            !self.var.contains_key(&l) && matches!(f.ops[l], Op::Load(w2, b) if w2 == w && b == a)
        };
        let v = match f.ops[v] {
            Op::Bits { v, lo: 0, n, .. } if n as u32 >= 8 * w.bytes() => v,
            _ => v,
        };
        let top = w.mask();
        let field = |m: u32| -> Option<(u8, u8)> {
            let m = m & top;
            let (lo, n) = (m.trailing_zeros() as u8, m.count_ones() as u8);
            (m != 0 && m >> lo == crate::simp::mask(n)).then_some((lo, n))
        };
        let (mask, val): (u32, X) = match f.ops[v] {
            Op::Bin(Bin::And, l, k) if same(l) => (!f.konst(k)?, int(0)),
            Op::Bin(Bin::Or, l, k) if same(l) && f.konst(k).is_some() => {
                let k = f.konst(k)?;
                (k, int(!0))
            }
            Op::Bin(Bin::Or, x, y) => {
                let (x, y) = if matches!(f.ops[x], Op::Bin(Bin::And, l, k) if same(l) && f.konst(k).is_some())
                {
                    (x, y)
                } else {
                    (y, x)
                };
                let Op::Bin(Bin::And, l, k) = f.ops[x] else {
                    return None;
                };
                if !same(l) {
                    return None;
                }
                let m = !f.konst(k)? & top;
                let (lo, n) = field(m)?;
                // The value, in place.
                if self.maybe.get(y).copied().unwrap_or(!0) & !m & top != 0 {
                    return None;
                }
                let val = match f.ops[y] {
                    Op::Const(c) => int(c >> lo),
                    // One with a variable: what is in it was read then.
                    _ if lo > 0 && self.var.contains_key(&y) => {
                        self.bin(Bin::Shr, self.x(y), int(lo as u32))
                    }
                    Op::Bin(Bin::Shl, z, k) if f.konst(k) == Some(lo as u32) => self.num(self.x(z)),
                    _ if lo == 0 => self.num(self.x(y)),
                    _ => self.bin(Bin::Shr, self.x(y), int(lo as u32)),
                };
                let _ = n;
                (m, val)
            }
            _ => return None,
        };
        let (lo, n) = field(mask)?;
        let p = self.place(a, Some((w, Some((lo, n)))))?;
        let val = match val.k {
            K::Int(c) if n == 1 => X {
                k: K::Int(c & 1),
                t: T::Bool,
            },
            K::Int(c) => int(c & crate::simp::mask(n)),
            // One bit of what is known to be 0 or 1.
            K::Cast(ref x) if n == 1 && x.t == T::Bool => (**x).clone(),
            _ => self.to(val, &T::U32),
        };
        Some((p, val))
    }

    /// Whether, written into one statement, `a` runs before `b`.
    fn before(&self, users: &HashMap<V, Vec<V>>, a: V, b: V) -> bool {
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
        let ia = ua[ua.iter().position(|&x| x == c).unwrap() - 1];
        let ib = ub[ub.iter().position(|&x| x == c).unwrap() - 1];
        match &self.f.ops[c] {
            Op::Call(To::Fn(_), args) => {
                args.iter().position(|&x| x == ia) < args.iter().position(|&x| x == ib)
            }
            // A store's place, an operand's order: left to the checker's
            // simplest answer, no.
            _ => false,
        }
    }

    /// Join variables that are one in C: a phi and its arguments.
    fn merge(
        &mut self,
        named: &BTreeSet<V>,
        at: &HashMap<V, (B, usize)>,
        _users: &HashMap<V, Vec<V>>,
    ) {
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
            let mut pure: Vec<(usize, V)> = at
                .iter()
                .filter(|(_, x)| x.0 == b)
                .map(|(&v, x)| (x.1, v))
                .collect();
            pure.sort();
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
                    if x == y || self.vars[x].t != self.vars[y].t {
                        continue;
                    }
                    let (cx, cy) = (class[&x].clone(), class[&y].clone());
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

/// The program of a function's values.
pub fn program(w: &World, f: &Fun, facts: &Facts) -> Result<(Prog, usize), String> {
    let maybe = crate::simp::maybe_bits(f, &|f, v| facts.narrow(f, v));
    let mut m = Maker::new(w, f, facts, maybe);
    let mut g = m.graph()?;
    if let Some(u) = m.unsaid.take() {
        return Err(format!("no form for {u}"));
    }
    crate::shape::simplify(&mut g, &m.vars);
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
        ret: (f.sig.ret > 0).then(|| m.ret_t(f.key)),
        nparams: f.sig.params.len(),
        vars: std::mem::take(&mut m.vars),
        body,
    };
    crate::shape::finish(&mut p);
    Ok((p, m.raw.get()))
}
