//! The printer for the real build: `g: &mut Game` goes last to every
//! function, memory is `g[pointer]`, hardware is `load` and `store`, a
//! loop that can wait counts its passes, and a call that can stop the
//! program has a `?`. Everything else is as `crate::print` prints it.

use super::Sig;
use crate::print::{Printer, safe};
use crate::shape::{walk, walk_place};
use crate::tree::{Callee, Facts, K, Place, Prog, Root, S, Step, T, X};
use crate::value::{Bin, Fun, Rel};
use crate::world::World;
use codegen::types::Ty;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

/// How a place is reached.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Form {
    /// `g[p].field[i]`
    Index,
    /// `g[p.part::<u16>(0x24)]`: in RAM, by a path Rust has no form for.
    At,
    /// `load(p, g)`, `store(p, v, g)`: it may be the hardware.
    Load,
}

pub struct Real<'a> {
    pub r: Printer<'a>,
    w: &'a World,
    p: &'a Prog,
    sigs: &'a BTreeMap<u32, Sig>,
    name: &'a dyn Fn(u32) -> String,
    /// The type of the datum at an address.
    datum: Box<dyn Fn(u32) -> Option<(u32, Ty)> + 'a>,
    /// The wait each loop counts, by its label.
    spins: &'a BTreeMap<usize, u32>,
    /// The most each `for` loop's variable can be.
    ranges: HashMap<usize, u32>,
    can_stop: bool,
    /// Rust's own bounds checks on arrays, or C's freedom.
    bounds: bool,
    /// The bytes of stack its machine code takes.
    frame: u32,
    held: RefCell<HashMap<*const X, String>>,
    n: Cell<usize>,
    /// The functions and data it names.
    pub calls: RefCell<BTreeSet<u32>>,
    pub data: RefCell<BTreeSet<u32>>,
    pub why: RefCell<Option<String>>,
    /// A call leaves out an argument its callee has a parameter for.
    pub short: Cell<bool>,
}

const RAM: std::ops::Range<u32> = 0x0200_0000..0x0400_0000;
const CART: std::ops::Range<u32> = 0x0800_0000..0x0e00_0000;

/// What `conv` made binds as `as` does.
const AS: u8 = 10;

impl<'a> Real<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        w: &'a World,
        facts: &'a Facts,
        f: &'a Fun,
        p: &'a Prog,
        sigs: &'a BTreeMap<u32, Sig>,
        name: &'a dyn Fn(u32) -> String,
        spins: &'a BTreeMap<usize, u32>,
        bounds: bool,
        frame: u32,
        taken: &BTreeSet<String>,
    ) -> Real<'a> {
        let mut r = Printer::new(w, facts, f, p);
        r.find_labels();
        // A local can't have a constant's name, nor the machine's.
        let mut seen = BTreeSet::new();
        for (i, n) in r.vars.iter_mut().chain(r.objs.iter_mut()).enumerate() {
            *n = n.replace('.', "_");
            if !n.chars().all(|c| c.is_alphanumeric() || c == '_') || n.is_empty() {
                *n = format!("arg{i}");
            }
            while n == "g" || taken.contains(n) || !seen.insert(n.clone()) {
                n.push('_');
            }
        }
        let m = crate::tree::Maker::new(w, f, facts, vec![]);
        Real {
            r,
            w,
            p,
            sigs,
            name,
            datum: Box::new(move |a| m.datum(a)),
            spins,
            ranges: {
                let mut m = HashMap::new();
                ranges(&p.body, &mut m);
                m
            },
            can_stop: sigs[&p.key].stops,
            bounds,
            frame,
            held: RefCell::default(),
            n: Cell::new(0),
            calls: RefCell::default(),
            data: RefCell::default(),
            why: RefCell::default(),
            short: Cell::new(false),
        }
    }

    fn no(&self, s: &str) {
        self.why.borrow_mut().get_or_insert(s.to_string());
    }
    fn fresh(&self, s: &str) -> String {
        self.n.set(self.n.get() + 1);
        format!("{s}{}", self.n.get())
    }
    fn ty(&self, t: &Ty) -> String {
        self.r.ty(t)
    }

    // ---- places ----

    fn root_ty(&self, p: &Place) -> Option<Ty> {
        match &p.root {
            Root::Global(a) => (self.datum)(*a).filter(|d| d.0 == *a).map(|d| d.1),
            Root::Ptr(x) => match &x.t {
                T::Ptr(t) => Some(t.clone()),
                _ => None,
            },
            Root::Local(i) => Some(self.p.objs[*i].2.clone()),
            Root::Raw(_) => None,
        }
    }

    /// Whether Rust can say this path: structs whose fields don't share
    /// bytes, and arrays of a size C gave.
    fn sayable(&self, p: &Place) -> bool {
        let types = &self.w.names.typed;
        let Some(mut t) = self.root_ty(p) else {
            return false;
        };
        for (i, s) in p.steps.iter().enumerate() {
            let last = i + 1 == p.steps.len();
            t = match (s, &t) {
                (Step::At(_, n), _) if i == 0 && types.size(&t) == *n => t.clone(),
                (Step::Idx(x, n), Ty::Array(e, len)) if types.size(e) == *n && *len > 1 => {
                    // C may run past an array's end: into the next field, or
                    // over a table of a size it doesn't say.
                    let ok = self.most(x) < *len
                        || self.bounds && !matches!(x.k, K::Int(_))
                        || self.steps_first(p) && i == 0;
                    if !ok {
                        return false;
                    }
                    (**e).clone()
                }
                (Step::Field(f, off), Ty::Named(n)) => {
                    let Some(l) = types.layout(n) else {
                        return false;
                    };
                    if last && let Some((b, lo, w)) = &p.bits {
                        return l
                            .bits
                            .iter()
                            .any(|x| x.ident == b && x.lo == *lo as u32 && x.n == *w as u32);
                    }
                    match l.fields.iter().find(|x| x.0 == f.as_str() && x.1 == *off) {
                        Some(x) => x.2.clone(),
                        None => return false,
                    }
                }
                _ => return false,
            };
        }
        p.bits.is_none() && types.size(&t) == types.size(&p.ty)
    }

    /// Whether a place's first step is an element of a global or a local,
    /// which `Ptr::el` can take without a bound.
    fn steps_first(&self, p: &Place) -> bool {
        !self.bounds
            && matches!(p.root, Root::Global(_) | Root::Local(_))
            && matches!((&p.steps[..], self.root_ty(p)), ([Step::Idx(x, _), ..], Some(Ty::Array(_, n))) if self.most(x) >= n)
    }

    /// The most `x` can be, as an unsigned word.
    fn most(&self, x: &X) -> u32 {
        let t = match x.t {
            T::Bool => 1,
            T::U8 => 0xff,
            T::U16 => 0xffff,
            _ => !0,
        };
        let v = match &x.k {
            K::Int(c) => *c,
            K::Var(v) => self.ranges.get(v).copied().unwrap_or(!0),
            K::Cast(y) => {
                let m = self.most(y);
                let top = 1u64 << (x.t.bits() - x.t.signed() as u8);
                if (m as u64) < top { m } else { !0 }
            }
            K::Bin(Bin::And, a, b) => self.most(a).min(self.most(b)),
            K::Bin(Bin::URem | Bin::SRem, _, b) if !x.t.signed() => match b.k {
                K::Int(c) if c > 0 => c - 1,
                _ => !0,
            },
            K::Bin(Bin::Shr | Bin::Sar, a, b) => match b.k {
                K::Int(c) if c < 32 && (!a.t.signed() || self.most(a) >> 31 == 0) => {
                    self.most(a) >> c
                }
                _ => !0,
            },
            K::Read(p) if !x.t.signed() => match p.bits {
                Some((_, _, n)) if n < 32 => (1 << n) - 1,
                _ => !0,
            },
            K::If(_, a, b) => self.most(a).max(self.most(b)),
            K::Rel(..) | K::And(..) | K::Or(..) | K::LNot(_) => 1,
            _ => !0,
        };
        v.min(t)
    }

    fn form(&self, p: &Place, store: bool) -> Form {
        let ram = match &p.root {
            Root::Local(_) => true,
            Root::Global(a) => RAM.contains(a) || !store && CART.contains(a),
            // A pointer to a plain number may be the screen's or the
            // sound's; C's structs are the game's own.
            Root::Ptr(x) => matches!(&x.t, T::Ptr(Ty::Named(_))) && !self.hardware(x),
            Root::Raw(_) => false,
        };
        if !ram {
            Form::Load
        } else if self.sayable(p) {
            Form::Index
        } else {
            Form::At
        }
    }
    /// A constant address in the hardware's memory.
    fn hardware(&self, x: &X) -> bool {
        match &x.k {
            K::Int(a) => !(RAM.contains(a) || CART.contains(a)),
            K::Addr(p) => {
                matches!(&p.root, Root::Global(a) if !(RAM.contains(a) || CART.contains(a)))
                    || matches!(&p.root, Root::Raw(_))
                    || matches!(&p.root, Root::Ptr(x) if self.hardware(x))
            }
            K::Cast(y) => self.hardware(y) || !matches!(y.t, T::Ptr(_)),
            K::Bin(_, a, b) => self.hardware(a) || self.hardware(b),
            _ => false,
        }
    }

    /// Whether `x` reads the game's memory, and whether it needs all of `g`.
    fn uses(&self, x: &X) -> (bool, bool) {
        let (mut g, mut m) = (false, false);
        walk(x, &mut |x| match &x.k {
            _ if self.held.borrow().contains_key(&(x as *const X)) => {}
            K::Read(p) => {
                g = true;
                m |= self.form(p, false) == Form::Load;
            }
            K::Call(..) => (g, m) = (true, true),
            _ => {}
        });
        (g, m)
    }

    fn parts<'x>(&self, p: &'x Place) -> Vec<&'x X> {
        let mut v: Vec<&X> = vec![];
        if let Root::Ptr(x) | Root::Raw(x) = &p.root {
            v.push(x);
        }
        for s in &p.steps {
            if let Step::Idx(x, _) | Step::At(x, _) = s {
                v.push(x);
            }
        }
        v
    }

    /// Lines naming the parts of `p` that can't stand inside `g[…]`.
    fn hold(&self, p: &Place, write: bool) -> Vec<String> {
        let mut out = vec![];
        for x in self.parts(p) {
            let (g, m) = self.uses(x);
            if m || write && g {
                let n = self.fresh("at");
                out.push(format!("let {n}: {} = {};", self.r.t(&x.t), self.x(x, 0)));
                self.held.borrow_mut().insert(x, n);
            }
        }
        out
    }

    fn global(&self, a: u32) -> String {
        self.data.borrow_mut().insert(a);
        (self.name)(a)
    }

    /// What a place starts from, as a pointer.
    fn root(&self, p: &Place) -> String {
        match &p.root {
            Root::Global(a) => self.global(*a),
            Root::Ptr(x) => self.x(x, 12),
            Root::Local(i) => self.r.objs[*i].clone(),
            Root::Raw(x) => format!("Ptr::<u8>::at({})", self.x(x, 0)),
        }
    }

    fn offset(&self, x: &X) -> String {
        match x.k {
            K::Int(c) => format!("{}", c as i32),
            _ => format!("{} as isize", self.number(x)),
        }
    }
    fn index(&self, x: &X) -> String {
        match x.k {
            K::Int(c) => format!("{}", c as i32),
            _ => format!("{} as usize", self.number(x)),
        }
    }
    /// `x`, a pointer as its address: it is scaled or cast next.
    fn number(&self, x: &X) -> String {
        match x.t {
            T::Ptr(_) => format!("{}.addr()", self.x(x, 12)),
            _ => self.x(x, AS),
        }
    }

    /// The address of a place, as a pointer to `to`.
    fn address(&self, p: &Place, to: &Ty) -> String {
        let types = &self.w.names.typed;
        let to = self.ty(to);
        let root = self.root(p);
        match &p.steps[..] {
            [Step::At(i, _)] => return format!("{root}.add({})", self.offset(i)),
            [Step::Idx(i, n)]
                if p.bits.is_none()
                    && matches!(self.root_ty(p), Some(Ty::Array(e, _)) if types.size(&e) == *n && self.ty(&e) == to) =>
            {
                return format!("{root}.el({})", self.index(i));
            }
            _ => {}
        }
        // C's own names, where the path is all fields.
        if let Some(Ty::Named(n)) = self.root_ty(p)
            && p.steps
                .iter()
                .all(|s| matches!(s, Step::Field(f, _) if !f.is_empty()))
            && !p.steps.is_empty()
            && self.sayable(p)
        {
            let f: Vec<&str> = p
                .steps
                .iter()
                .map(|s| match s {
                    Step::Field(f, _) => f.as_str(),
                    _ => unreachable!(),
                })
                .collect();
            return format!(
                "{root}.part::<{to}>(offset_of!({}, {}))",
                types.marker(&n).unwrap(),
                f.join(".")
            );
        }
        let (mut c, mut dynamic) = (0u32, vec![]);
        for s in &p.steps {
            match s {
                Step::Field(_, o) => c = c.wrapping_add(*o),
                Step::Idx(x, n) | Step::At(x, n) => match x.k {
                    K::Int(i) => c = c.wrapping_add(i.wrapping_mul(*n)),
                    _ => dynamic.push(match n {
                        1 => format!("{} as usize", self.number(x)),
                        _ => format!("{} as usize * {n:#x}", self.number(x)),
                    }),
                },
            }
        }
        if c != 0 || dynamic.is_empty() {
            dynamic.insert(0, format!("{c:#x}"));
        }
        format!("{root}.part::<{to}>({})", dynamic.join(" + "))
    }

    /// A place Rust can say.
    fn place(&self, p: &Place) -> String {
        let mut s = match &p.root {
            Root::Ptr(x) => self.x(x, 0),
            _ => self.root(p),
        };
        let mut steps = &p.steps[..];
        if let [Step::At(x, _), rest @ ..] = steps {
            if let Root::Ptr(y) = &p.root {
                s = self.x(y, 12);
            }
            s = format!("{s}.add({})", self.offset(x));
            steps = rest;
        }
        if self.steps_first(p)
            && let [Step::Idx(x, _), rest @ ..] = steps
        {
            s = format!("{s}.el({})", self.index(x));
            steps = rest;
        }
        let mut s = format!("g[{s}]");
        for t in steps {
            match t {
                Step::Field(f, _)
                    if f.is_empty()
                        || p.bits.is_some() && std::ptr::eq(t, steps.last().unwrap()) =>
                {
                    if let Some((b, ..)) = &p.bits {
                        let _ = write!(s, ".{}", safe(b));
                    }
                }
                Step::Field(f, _) => {
                    let _ = write!(s, ".{f}");
                }
                Step::Idx(x, _) => {
                    let _ = write!(s, "[{}]", self.index(x));
                }
                Step::At(..) => unreachable!(),
            }
        }
        s
    }

    fn read(&self, p: &Place, t: &T) -> (String, u8) {
        // A signed bitfield's getter would lose its sign.
        let form = match self.form(p, false) {
            Form::Index if p.bits.is_some() && t.signed() => Form::At,
            f => f,
        };
        let hold = match form {
            Form::Load => vec![],
            _ => self.hold(p, false),
        };
        let unit = match form {
            Form::Index => match p.bits {
                Some(_) => format!("{}()", self.place(p)),
                None => self.place(p),
            },
            Form::At => format!("g[{}]", self.address(p, &p.ty)),
            Form::Load => format!("load({}, g)", self.address(p, &p.ty)),
        };
        let (mut s, mut u) = (unit, 12);
        if form != Form::Index
            && let Some((_, lo, n)) = &p.bits
        {
            let f = if t.signed() { "sbits" } else { "bits" };
            s = format!("{f}({s} as u32, {lo}, {n})");
            (s, u) = self.conv(s, 12, &if t.signed() { T::I32 } else { T::U32 }, t);
        }
        if !hold.is_empty() {
            s = format!("({{ {} {s} }})", hold.join(" "));
            u = 12;
        }
        (s, u)
    }

    // ---- expressions ----

    /// `s`, of type `from`, as `to`: the same word, cut to `to`.
    fn conv(&self, s: String, p: u8, from: &T, to: &T) -> (String, u8) {
        if from == to {
            return (s, p);
        }
        let at = |min: u8| if p < min { format!("({s})") } else { s.clone() };
        match (from, to) {
            (T::Ptr(a), T::Ptr(b)) if self.ty(a) == self.ty(b) => (s, p),
            (T::Ptr(_), T::Ptr(b)) => (format!("{}.cast::<{}>()", at(12), self.ty(b)), 12),
            (T::Ptr(_), T::U32) => (format!("{}.addr()", at(12)), 12),
            (T::Ptr(_), T::Bool) => (format!("{}.addr() != 0", at(12)), 3),
            (T::Ptr(_), t) => (format!("{}.addr() as {}", at(12), self.r.t(t)), AS),
            (T::U32, T::Ptr(b)) => (format!("Ptr::<{}>::at({s})", self.ty(b)), 12),
            (_, T::Ptr(b)) => (format!("Ptr::<{}>::at({} as u32)", self.ty(b), at(AS)), 12),
            (_, T::Bool) => (format!("{} != 0", at(4)), 3),
            (_, t) => (format!("{} as {}", at(AS), self.r.t(t)), AS),
        }
    }

    /// `x` as a value of type `t`.
    fn to(&self, x: &X, t: &T) -> String {
        if x.t == *t {
            return self.x(x, 0);
        }
        if let K::Int(c) = x.k {
            return self.r.int(t.wrap(c), t, false);
        }
        let (s, p) = self.prec(x);
        self.conv(s, p, &x.t, t).0
    }

    fn x(&self, x: &X, min: u8) -> String {
        let (s, p) = self.prec(x);
        if p < min { format!("({s})") } else { s }
    }

    /// A number with its type written, where nothing else gives it.
    fn told(&self, x: &X) -> String {
        match (&x.k, &x.t) {
            (K::Int(c), T::Ptr(_) | T::Bool) => self.r.int(*c, &x.t, false),
            (K::Int(c), t) => {
                let s = format!("{}{}", self.r.int(*c, t, false), self.r.t(t));
                if s.starts_with('-') {
                    format!("({s})")
                } else {
                    s
                }
            }
            _ => self.x(x, 0),
        }
    }

    fn prec(&self, x: &X) -> (String, u8) {
        if let Some(n) = self.held.borrow().get(&(x as *const X)) {
            return (n.clone(), 12);
        }
        match &x.k {
            K::Int(0) if matches!(x.t, T::Ptr(_)) => ("Ptr::NULL".into(), 12),
            K::Int(c) => match &x.t {
                T::Ptr(t) => (format!("Ptr::<{}>::at({c:#x})", self.ty(t)), 12),
                _ => {
                    let s = self.r.int(*c, &x.t, false);
                    let p = if s.starts_with('-') { 11 } else { 12 };
                    (s, p)
                }
            },
            K::Func(k) => {
                self.calls.borrow_mut().insert(*k);
                self.conv(format!("func!({})", (self.name)(*k)), 12, &T::U32, &x.t)
            }
            K::Var(v) => (self.r.vars[*v].clone(), 12),
            K::Read(p) => self.read(p, &x.t),
            K::Addr(p) => match &p.ty {
                _ if p.steps.is_empty() => {
                    let n = self.root(p);
                    match (&p.ty, self.root_ty(p)) {
                        (Ty::Array(..), Some(Ty::Array(..))) => (format!("{n}.first()"), 12),
                        (t, Some(r)) if self.ty(t) == self.ty(&r) => (n, 12),
                        (Ty::Array(e, _), _) => (format!("{n}.cast::<{}>()", self.ty(e)), 12),
                        (t, _) => (format!("{n}.cast::<{}>()", self.ty(t)), 12),
                    }
                }
                Ty::Array(e, _) => (self.address(p, e), 12),
                t => (self.address(p, t), 12),
            },
            K::Not(a) => (format!("!{}", self.x(a, 11)), 11),
            K::LNot(a) => {
                let s = self.x(a, 11);
                (format!("!{s}"), 11)
            }
            K::Neg(a) if a.t.signed() => (format!("-{}", self.x(a, 12)), 11),
            K::Neg(a) => (format!("{}.wrapping_neg()", self.x(a, 12)), 12),
            K::Cast(a) => {
                if x.t == T::Bool {
                    self.no("a cast to bool");
                }
                let (s, p) = match a.k {
                    K::Int(_) if !matches!(a.t, T::Ptr(_)) => (self.told(a), 12),
                    _ => self.prec(a),
                };
                self.conv(s, p, &a.t, &x.t)
            }
            K::Bin(o, a, b) => self.bin(*o, a, b, &x.t),
            K::Rel(r, a, b) => self.rel(*r, a, b),
            K::And(a, b) => (format!("{} && {}", self.x(a, 2), self.x(b, 3)), 2),
            K::Or(a, b) => {
                let one = |y: &X, min| {
                    if matches!(y.k, K::And(..)) {
                        format!("({})", self.x(y, 0))
                    } else {
                        self.x(y, min)
                    }
                };
                (format!("{} || {}", one(a, 1), one(b, 2)), 1)
            }
            K::If(c, a, b) => (
                format!(
                    "if {} {{ {} }} else {{ {} }}",
                    self.x(c, 0),
                    self.to(a, &x.t),
                    self.to(b, &x.t)
                ),
                0,
            ),
            K::Call(c, args) => self.call(c, args, &x.t),
        }
    }

    fn bin(&self, o: Bin, a: &X, b: &X, t: &T) -> (String, u8) {
        if matches!(a.t, T::Ptr(_)) || matches!(b.t, T::Ptr(_)) || matches!(t, T::Ptr(_)) {
            self.no("arithmetic on a pointer");
        }
        let small = |b: &X| matches!(b.k, K::Int(c) if c < a.t.bits() as u32);
        // `x + 255` in a byte is `x - 1`.
        if o == Bin::Add
            && let K::Int(c) = b.k
            && t.bits() < 32
            && (T::int(t.bits(), true).wrap(c) as i32) < 0
        {
            let c = (T::int(t.bits(), true).wrap(c) as i32).unsigned_abs();
            return (format!("{} - {c}", self.x(a, 8)), 8);
        }
        let named = |f: &str| (format!("{f}({}, {})", self.told(a), self.told(b)), 12);
        let (s, p) = match o {
            Bin::Mul => ("*", 9),
            // Not by 0, which stops Rust, nor `MIN / -1`.
            Bin::SDiv | Bin::UDiv if !matches!(b.k, K::Int(c) if c as i32 > 0) => {
                return named("div");
            }
            Bin::SRem | Bin::URem if !matches!(b.k, K::Int(c) if c as i32 > 0) => {
                return named("rem");
            }
            Bin::SDiv | Bin::UDiv => ("/", 9),
            Bin::SRem | Bin::URem => ("%", 9),
            Bin::Add => ("+", 8),
            Bin::Sub => ("-", 8),
            // ARM shifts by 32 and more; Rust by less than the width.
            Bin::Shl if !small(b) => return named("shl"),
            Bin::Shr | Bin::Sar if !small(b) => return named("shr"),
            Bin::Shl => ("<<", 7),
            Bin::Shr | Bin::Sar => (">>", 7),
            Bin::And => ("&", 6),
            Bin::Xor => ("^", 5),
            Bin::Or => ("|", 4),
            Bin::Ror => {
                return (
                    format!("{}.rotate_right({})", self.told(a), self.to(b, &T::U32)),
                    12,
                );
            }
            Bin::MulHiU | Bin::MulHiS => return named("mul_hi"),
        };
        let bits = matches!(o, Bin::And | Bin::Or | Bin::Xor);
        let side = |y: &X, min: u8| match y.k {
            K::Int(c) if bits => self.r.int(c, &y.t, true),
            _ => self.x(y, min),
        };
        let l = match a.k {
            K::Int(_) if p == 7 || matches!(b.k, K::Int(_)) => self.told(a),
            _ => side(a, p),
        };
        // `a as u32 << 2` doesn't parse.
        let l = if p == 7 && tail(&l) {
            format!("({l})")
        } else {
            l
        };
        (format!("{l} {s} {}", side(b, p + 1)), p)
    }

    fn rel(&self, r: Rel, a: &X, b: &X) -> (String, u8) {
        let s = match r {
            Rel::Eq => "==",
            Rel::Ne => "!=",
            Rel::Ult | Rel::Slt => "<",
            Rel::Ule | Rel::Sle => "<=",
        };
        let (a, b, s) = if matches!(a.k, K::Int(_)) && !matches!(b.k, K::Int(_)) {
            let s = match s {
                "<" => ">",
                "<=" => ">=",
                s => s,
            };
            (b, a, s)
        } else {
            (a, b, s)
        };
        if matches!(a.t, T::Ptr(_)) || matches!(b.t, T::Ptr(_)) {
            let not = if s == "!=" { "!" } else { "" };
            if matches!(b.k, K::Int(0)) && matches!(s, "==" | "!=") {
                return (format!("{not}{}.is_null()", self.x(a, 12)), 11);
            }
            let w = |x: &X| match x.t {
                T::Ptr(_) => format!("{}.addr()", self.x(x, 12)),
                _ => self.to(x, &T::U32),
            };
            return (format!("{} {s} ({})", w(a), w(b)), 3);
        }
        let mut l = self.x(a, 4);
        if s.starts_with('<') && tail(&l) {
            l = format!("({l})");
        }
        let r = match b.k {
            K::Int(c) => self.r.int(c, &a.t, false),
            _ => self.x(b, 4),
        };
        (format!("{l} {s} {r}"), 3)
    }

    fn call(&self, c: &Callee, args: &[X], t: &T) -> (String, u8) {
        match c {
            Callee::Fn(k) => {
                let Some(s) = self.sigs.get(k) else {
                    self.no("a callee with no way to call it");
                    return ("0".into(), 12);
                };
                if args.len() > s.params.len()
                    && args[s.params.len()..].iter().any(|a| self.uses(a).1)
                {
                    self.no("an argument no parameter takes makes a call");
                }
                self.calls.borrow_mut().insert(*k);
                let mut a: Vec<String> = args
                    .iter()
                    .zip(&s.params)
                    .map(|(a, t)| self.to(a, t))
                    .collect();
                // C leaves it out, and the callee what was in the register.
                for t in s.params.iter().skip(args.len()) {
                    self.short.set(true);
                    a.push(match t {
                        T::Ptr(_) => "Ptr::NULL".into(),
                        t => self.r.int(0, t, false),
                    });
                }
                a.push("g".into());
                let q = if s.stops { "?" } else { "" };
                let text = format!("{}({}){q}", (self.name)(*k), a.join(", "));
                match &s.ret {
                    Some(r) => self.conv(text, 12, r, t),
                    None => (text, 12),
                }
            }
            Callee::Ptr(p) => {
                let mut a = vec![self.to(p, &T::U32)];
                a.extend(args.iter().map(|x| self.told(x)));
                self.conv(format!("call!(g, {})?", a.join(", ")), 12, &T::U32, t)
            }
            Callee::Bios(_) => {
                self.no("a BIOS call of its own");
                ("0".into(), 12)
            }
        }
    }

    // ---- statements ----

    fn list(&self, s: &[S], d: usize, out: &mut String) {
        for s in s {
            self.stmt(s, d, out);
        }
    }

    fn spin(&self, l: usize, d: usize, out: &mut String) {
        if let Some(at) = self.spins.get(&l) {
            let _ = writeln!(out, "{}g.spin({at:#x})?;", "    ".repeat(d));
        }
    }

    fn body(&self, l: usize, a: &[S], d: usize, out: &mut String) {
        self.list(a, d + 1, out);
        if !matches!(
            a.last(),
            Some(S::Break(_) | S::Continue(_) | S::Return(_) | S::Stop)
        ) {
            self.spin(l, d + 1, out);
        }
        let _ = writeln!(out, "{}}}", "    ".repeat(d));
    }

    fn store(&self, p: &Place, x: &X, pad: &str, out: &mut String) {
        let form = self.form(p, true);
        let t = match p.bits {
            Some(_) => x.t.clone(),
            None => T::of(&p.ty).unwrap_or(T::U32),
        };
        let (vg, vm) = self.uses(x);
        let place_uses = self.parts(p).iter().any(|x| self.uses(x).0);
        // The value first, then where it goes.
        let mut v = None;
        if vm && place_uses || vg && p.bits.is_some() {
            let n = self.fresh("v");
            let _ = writeln!(out, "{pad}let {n}: {} = {};", self.r.t(&t), self.to(x, &t));
            v = Some(n);
        }
        if form != Form::Load {
            for l in self.hold(p, true) {
                let _ = writeln!(out, "{pad}{l}");
            }
        }
        let val = || v.clone().unwrap_or_else(|| self.to(x, &t));
        if let Some((n, lo, w)) = &p.bits {
            if form == Form::Index {
                let l = self.place(p);
                let head = l.rsplit_once('.').unwrap().0;
                let val = v.clone().unwrap_or_else(|| self.told(x));
                let _ = writeln!(out, "{pad}{head}.set_{n}({val});");
                return;
            }
            let a = self.fresh("unit");
            let ty = self.ty(&p.ty);
            let val = v.clone().unwrap_or_else(|| self.told(x));
            let _ = writeln!(out, "{pad}let {a}: Ptr<{ty}> = {};", self.address(p, &p.ty));
            let _ = writeln!(
                out,
                "{pad}store({a}, set_bits(load({a}, g) as u32, ({val}).u(), {lo}, {w}) as {ty}, g);"
            );
            return;
        }
        match form {
            Form::Load => {
                let _ = writeln!(out, "{pad}store({}, {}, g);", self.address(p, &p.ty), val());
            }
            _ => {
                let l = match form {
                    Form::Index => self.place(p),
                    _ => format!("g[{}]", self.address(p, &p.ty)),
                };
                let same = v.is_none() && !vm;
                match same
                    .then(|| self.compound(&K::Read(Box::new(p.clone())), x, &t))
                    .flatten()
                {
                    Some(s) => writeln!(out, "{pad}{l} {s};"),
                    None => writeln!(out, "{pad}{l} = {};", val()),
                }
                .unwrap();
            }
        }
    }

    fn compound(&self, at: &K, x: &X, t: &T) -> Option<String> {
        let K::Bin(o, a, b) = &x.k else { return None };
        if a.k != *at || a.t != x.t || x.t != *t || matches!(x.t, T::Ptr(_)) {
            return None;
        }
        if *o == Bin::Add
            && let K::Int(c) = b.k
        {
            let c = T::int(x.t.bits(), true).wrap(c) as i32;
            if c < 0 {
                return Some(format!("-= {}", c.unsigned_abs()));
            }
        }
        let small = matches!(b.k, K::Int(c) if c < x.t.bits() as u32);
        let positive = matches!(b.k, K::Int(c) if c as i32 > 0);
        let s = match o {
            Bin::Add => "+=",
            Bin::Sub => "-=",
            Bin::Mul => "*=",
            Bin::And => "&=",
            Bin::Or => "|=",
            Bin::Xor => "^=",
            Bin::Shl if small => "<<=",
            Bin::Shr | Bin::Sar if small => ">>=",
            Bin::SDiv | Bin::UDiv if positive => "/=",
            Bin::SRem | Bin::URem if positive => "%=",
            _ => return None,
        };
        let b = match b.k {
            K::Int(c) if matches!(o, Bin::And | Bin::Or | Bin::Xor) => self.r.int(c, &b.t, true),
            _ => self.x(b, 0),
        };
        Some(format!("{s} {b}"))
    }

    fn stmt(&self, s: &S, d: usize, out: &mut String) {
        let pad = "    ".repeat(d);
        let m = |v: &usize| if self.r.muts.contains(v) { "mut " } else { "" };
        let label = |l: &usize| {
            self.r
                .labels
                .get(l)
                .map(|n| format!("{n}: "))
                .unwrap_or_default()
        };
        let jump = |l: &usize| {
            self.r
                .labels
                .get(l)
                .map(|l| format!(" {l}"))
                .unwrap_or_default()
        };
        match s {
            S::Let(v, x) => {
                let t = &self.p.vars[*v].t;
                let _ = writeln!(
                    out,
                    "{pad}let {}{}: {} = {};",
                    m(v),
                    self.r.vars[*v],
                    self.r.t(t),
                    self.to(x, t)
                );
            }
            S::Decl(v) => {
                let _ = writeln!(
                    out,
                    "{pad}let {}{}: {};",
                    m(v),
                    self.r.vars[*v],
                    self.r.t(&self.p.vars[*v].t)
                );
            }
            S::Set(v, x) => {
                let t = &self.p.vars[*v].t;
                let n = &self.r.vars[*v];
                let _ = match self.compound(&K::Var(*v), x, t) {
                    Some(s) => writeln!(out, "{pad}{n} {s};"),
                    None => writeln!(out, "{pad}{n} = {};", self.to(x, t)),
                };
            }
            S::Store(p, x) => self.store(p, x, &pad, out),
            S::Do(x) => {
                let mut y = x;
                while let K::Cast(z) = &y.k {
                    y = z;
                }
                let s = match &y.k {
                    // Its value isn't wanted, nor its conversion.
                    K::Call(c, a) => {
                        let t = match c {
                            Callee::Fn(k) => self
                                .sigs
                                .get(k)
                                .and_then(|s| s.ret.clone())
                                .unwrap_or(T::U32),
                            _ => T::U32,
                        };
                        self.call(c, a, &t).0
                    }
                    _ => self.x(x, 0),
                };
                let _ = writeln!(out, "{pad}{s};");
            }
            S::If(c, a, b) => {
                let _ = writeln!(out, "{pad}if {} {{", self.x(c, 0));
                self.list(a, d + 1, out);
                let mut b = b;
                while let [S::If(c, x, y)] = &b[..] {
                    let _ = writeln!(out, "{pad}}} else if {} {{", self.x(c, 0));
                    self.list(x, d + 1, out);
                    b = y;
                }
                if !b.is_empty() {
                    let _ = writeln!(out, "{pad}}} else {{");
                    self.list(b, d + 1, out);
                }
                let _ = writeln!(out, "{pad}}}");
            }
            S::Loop(l, a) => {
                let _ = writeln!(out, "{pad}{}loop {{", label(l));
                self.body(*l, a, d, out);
            }
            S::While(l, c, a) => {
                let _ = writeln!(out, "{pad}{}while {} {{", label(l), self.x(c, 0));
                self.body(*l, a, d, out);
            }
            S::For(l, v, a, b, s) => {
                let t = &self.p.vars[*v].t;
                let _ = writeln!(
                    out,
                    "{pad}{}for {} in {}..{} {{",
                    label(l),
                    self.r.vars[*v],
                    match a.k {
                        K::Int(c) => {
                            let s = self.r.int(c, t, false);
                            if s.starts_with('-') {
                                format!("({s})")
                            } else {
                                s
                            }
                        }
                        _ => self.x(a, 4),
                    },
                    self.x(b, 4)
                );
                self.body(*l, s, d, out);
            }
            S::Match(x, c, e) => {
                let ptr = matches!(x.t, T::Ptr(_));
                let t = if ptr { T::U32 } else { x.t.clone() };
                let _ = writeln!(
                    out,
                    "{pad}match {} {{",
                    if ptr {
                        format!("{}.addr()", self.x(x, 12))
                    } else {
                        self.x(x, 0)
                    }
                );
                for (k, a) in c {
                    let k: Vec<String> = k.iter().map(|k| self.r.int(*k, &t, false)).collect();
                    let _ = writeln!(out, "{pad}    {} => {{", k.join(" | "));
                    self.list(a, d + 2, out);
                    let _ = writeln!(out, "{pad}    }}");
                }
                if e.is_empty() {
                    let _ = writeln!(out, "{pad}    _ => {{}}");
                } else {
                    let _ = writeln!(out, "{pad}    _ => {{");
                    self.list(e, d + 2, out);
                    let _ = writeln!(out, "{pad}    }}");
                }
                let _ = writeln!(out, "{pad}}}");
            }
            S::Block(l, a) => {
                let _ = writeln!(out, "{pad}{}{{", label(l));
                self.list(a, d + 1, out);
                let _ = writeln!(out, "{pad}}}");
            }
            S::Break(l) => {
                let _ = writeln!(out, "{pad}break{};", jump(l));
            }
            S::Continue(l) => {
                self.spin(*l, d, out);
                let _ = writeln!(out, "{pad}continue{};", jump(l));
            }
            S::Return(x) => {
                let v = match (x, &self.p.ret) {
                    (Some(x), Some(t)) => self.to(x, t),
                    _ => String::new(),
                };
                let _ = match (self.can_stop, v.is_empty()) {
                    (true, true) => writeln!(out, "{pad}return Ok(());"),
                    (true, false) => writeln!(out, "{pad}return Ok({v});"),
                    (false, true) => writeln!(out, "{pad}return;"),
                    (false, false) => writeln!(out, "{pad}return {v};"),
                };
            }
            S::Stop => {
                let _ = writeln!(out, "{pad}unreachable!();");
            }
        }
    }

    /// The whole function, called `name`.
    pub fn function(&self, name: &str, first: &str) -> String {
        let p = self.p;
        let mut ps: Vec<String> = (0..p.nparams)
            .map(|n| {
                format!(
                    "{}{}: {}",
                    if self.r.muts.contains(&n) { "mut " } else { "" },
                    self.r.vars[n],
                    self.r.t(&p.vars[n].t)
                )
            })
            .collect();
        ps.push("g: &mut Game".into());
        let t = p.ret.as_ref().map(|t| self.r.t(t));
        let ret = match (self.can_stop, t) {
            (true, t) => format!(" -> Result<{}, Exit>", t.unwrap_or("()".into())),
            (false, Some(t)) => format!(" -> {t}"),
            (false, None) => String::new(),
        };
        let mut s = String::new();
        let _ = writeln!(s, "pub fn {name}({}){ret} {{", ps.join(", "));
        s.push_str(first);
        let mut b = String::new();
        let low = p.objs.iter().map(|o| -o.1).max().unwrap_or(0).max(0) as u32;
        let n = self.frame.max((low + 3) & !3);
        if n > 0 {
            let _ = writeln!(s, "    let g = &mut g.stack({n:#x});");
        }
        for (i, o) in p.objs.iter().enumerate() {
            let _ = writeln!(
                b,
                "    let {}: Ptr<{}> = g.local({:#x});",
                self.r.objs[i],
                self.ty(&o.2),
                n as i32 + o.1
            );
        }
        let d = 1;
        self.list(&p.body, d, &mut b);
        let pad = "    ".repeat(d);
        match p.body.last() {
            Some(S::Return(Some(_))) => {
                let i = b.rfind("return ").unwrap();
                let v = b[i + 7..].trim_end().trim_end_matches(';').to_string();
                b.replace_range(i.., &format!("{v}\n"));
            }
            Some(S::Return(None)) if self.can_stop => {}
            _ if p.ret.is_none() && self.can_stop => {
                let _ = writeln!(b, "{pad}Ok(())");
            }
            _ => {}
        }
        s.push_str(&b);
        s.push_str("}\n");
        s
    }
}

/// Whether text ends in `as u32`, which a `<` can't follow.
fn tail(s: &str) -> bool {
    s.rsplit_once(" as ")
        .is_some_and(|x| x.1.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// Each `for i in a..b` of constants, and no other loop of that variable.
fn ranges(s: &[S], out: &mut HashMap<usize, u32>) {
    for s in s {
        match s {
            S::For(_, v, a, b, s) => {
                let m = match (&a.k, &b.k) {
                    (K::Int(a), K::Int(b)) if a <= b && *b < 0x8000_0000 => b.saturating_sub(1),
                    _ => !0,
                };
                let e = out.entry(*v).or_insert(0);
                *e = (*e).max(m);
                ranges(s, out);
            }
            S::Loop(_, a) | S::Block(_, a) | S::While(_, _, a) => ranges(a, out),
            S::If(_, a, b) => {
                ranges(a, out);
                ranges(b, out);
            }
            S::Match(_, c, d) => {
                c.iter().for_each(|c| ranges(&c.1, out));
                ranges(d, out);
            }
            _ => {}
        }
    }
}

/// Every place a program stores to or reads.
pub fn places(s: &[S], f: &mut dyn FnMut(&Place)) {
    for s in s {
        match s {
            S::Store(p, _) => {
                f(p);
                walk_place(p, &mut |_| ());
            }
            S::If(_, a, b) => {
                places(a, f);
                places(b, f);
            }
            S::Loop(_, a) | S::Block(_, a) | S::While(_, _, a) | S::For(_, _, _, _, a) => {
                places(a, f)
            }
            S::Match(_, c, d) => {
                c.iter().for_each(|c| places(&c.1, f));
                places(d, f);
            }
            _ => {}
        }
    }
}
