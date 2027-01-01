//! The printer: Rust from a program tree. It chooses names and
//! punctuation, nothing that changes what the program does.
//!
//! Memory nobody has described reads `*p.u16(0x3c)`: the u16 0x3c bytes past
//! `p`, a number or a pointer. It can be set (`*p.u16(0x3c) += 1`), and a
//! word there can be followed: `*p.u32(0x88).u8(4)`. `p.nth(i, 0x24)` is `i`
//! times 0x24 bytes further, and `at(0x08001000)` an address in the ROM. In
//! Rust these are a trait's methods on numbers and `Ptr` whose result
//! derefs to what is there. They, a table (`Arr<u8, 4>`) and `Ptr::add`
//! take an index of any integer type.

use crate::facts::{Spot, Thing};
use crate::game::Game;
use crate::shape::{stores, walk, walk_all, walk_place};
use crate::tree::{Callee, K, Place, Prog, Root, S, Step, T, Var, X};
use crate::value::{Bin, Fun, Rel};
use codegen::types::Ty;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write;

pub struct Printer<'a> {
    pub w: &'a Game,
    p: &'a Prog,
    pub vars: Vec<String>,
    pub objs: Vec<String>,
    pub muts: HashSet<Var>,
    /// Labels something jumps to by name.
    pub labels: BTreeMap<usize, String>,
    /// To be compiled: numbers for C's named values (whose type goes by
    /// where they are), and each callee's form by its argument count.
    compile: Option<&'a BTreeMap<u32, usize>>,
    /// The values each variable takes, where they have names.
    kinds: Vec<Option<Kind<'a>>>,
    /// Remarks for the line being printed.
    notes: RefCell<BTreeSet<String>>,
    /// What the things the function uses are for.
    uses: RefCell<BTreeSet<String>>,
}

/// Where the names of a value come from.
#[derive(Clone, Debug, PartialEq)]
enum Kind<'a> {
    /// The names files'.
    Family(&'a BTreeMap<u32, String>),
    /// An enum of the facts'.
    Enum(String),
}

const KEYWORDS: [&str; 40] = [
    "as", "box", "break", "const", "continue", "crate", "do", "dyn", "else", "enum", "extern",
    "false", "final", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "macro", "match",
    "mod", "move", "mut", "priv", "pub", "ref", "return", "self", "static", "struct", "super",
    "trait", "true", "type", "unsafe", "use", "where",
];

pub fn safe(s: &str) -> String {
    if KEYWORDS.contains(&s)
        || matches!(
            s,
            "while"
                | "yield"
                | "try"
                | "override"
                | "virtual"
                | "async"
                | "await"
                | "abstract"
                | "become"
                | "typeof"
                | "unsized"
        )
    {
        format!("{s}_")
    } else {
        s.to_string()
    }
}

pub fn snake(s: &str) -> String {
    let mut o = String::new();
    let c: Vec<char> = s.chars().collect();
    for (i, &x) in c.iter().enumerate() {
        if x.is_ascii_uppercase() {
            let start = i > 0
                && c[i - 1] != '_'
                && (!c[i - 1].is_ascii_uppercase()
                    || c.get(i + 1).is_some_and(|n| n.is_ascii_lowercase()));
            if start {
                o.push('_');
            }
            o.push(x.to_ascii_lowercase());
        } else {
            o.push(x);
        }
    }
    o.trim_matches('_').to_string()
}

/// A global's or a field's name, for one thing of it.
fn single(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let s = if c.len() > 2 && matches!(c[0], 'g' | 's') && c[1].is_ascii_uppercase() {
        &s[1..]
    } else {
        s
    };
    let s = snake(s);
    let s = s.strip_suffix("_ptr").map(String::from).unwrap_or(s);
    if s.ends_with("ss") || s.ends_with("us") || s.ends_with("is") || s.len() < 4 {
        return s;
    }
    match s.strip_suffix('s') {
        Some(x) => x.to_string(),
        None => s,
    }
}

/// A number of bytes, as struct offsets are written.
fn bytes(n: i32) -> String {
    let sign = if n < 0 { "-" } else { "" };
    match n.unsigned_abs() {
        n @ 0..10 => format!("{sign}{n}"),
        n => format!("{sign}{n:#x}"),
    }
}

/// Whether text ends in `as u32`, which a `<` can't follow.
fn tail_cast(s: &str) -> bool {
    s.rsplit_once(" as ")
        .is_some_and(|x| x.1.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// What a value would be called by where it comes from.
fn called(w: &Game, x: &X) -> Option<String> {
    match &x.k {
        K::Cast(y) => called(w, y),
        K::Call(Callee::Fn(k), args) => {
            let n = w.name(*k)?;
            // `GetMonData(mon, MON_DATA_HP)` is its hp.
            for (i, a) in args.iter().enumerate() {
                if let K::Int(c) = a.k
                    && let Some(all) = w.map.typed.values_of_arg(*k, i)
                    && let Some(s) = all.get(&c)
                    && all.len() > 4
                {
                    // Less what every one of them starts with.
                    let first = all.values().next().unwrap();
                    let mut cut = 0;
                    for (j, x) in first.char_indices() {
                        if x == '_'
                            && all.values().filter(|v| v.starts_with(&first[..=j])).count() * 10
                                > all.len() * 8
                        {
                            cut = j + 1;
                        }
                    }
                    if let Some(s) = s.get(cut..)
                        && !s.is_empty()
                        && !s.as_bytes()[0].is_ascii_digit()
                    {
                        return Some(s.to_lowercase());
                    }
                }
            }
            let n = n
                .trim_start_matches("Get")
                .trim_end_matches(|c: char| c.is_ascii_digit());
            let n = snake(n);
            let n = n.rsplit("_get_").next().unwrap_or(&n).to_string();
            Some(if n.is_empty() { "result".into() } else { n })
        }
        K::Read(p) | K::Addr(p) => {
            if let Some((n, ..)) = &p.bits {
                return Some(snake(n));
            }
            for s in p.steps.iter().rev() {
                if let Step::Field(n, _) = s {
                    // A storage unit's name lists all it holds.
                    if n.len() > 24 {
                        return Some("unit".into());
                    }
                    return Some(if matches!(p.steps.last(), Some(Step::Idx(..))) {
                        single(n)
                    } else {
                        snake(n)
                    });
                }
            }
            match &p.root {
                Root::Global(a) => Some(single(&w.name(*a)?)),
                _ => None,
            }
        }
        _ => None,
    }
}

impl<'a> Printer<'a> {
    pub fn new(w: &'a Game, f: &Fun, p: &'a Prog) -> Printer<'a> {
        let mut r = Printer {
            w,
            p,
            vars: vec![String::new(); p.vars.len()],
            objs: vec![String::new(); p.objs.len()],
            muts: HashSet::new(),
            labels: BTreeMap::new(),
            compile: None,
            kinds: vec![None; p.vars.len()],
            notes: RefCell::default(),
            uses: RefCell::default(),
        };
        r.name(f);
        r.find_muts();
        r.find_kinds();
        r
    }

    fn name(&mut self, f: &Fun) {
        let p = self.p;
        // A variable named as a global or a function it is used beside would
        // hide it.
        let mut used: HashSet<String> = HashSet::new();
        let place = |p: &Place, used: &mut HashSet<String>| {
            if let Root::Global(a) = p.root {
                used.insert(self.global(a));
            }
        };
        stores(&p.body, &mut |p| place(p, &mut used));
        walk_all(&p.body, &mut |x| match &x.k {
            K::Read(p) | K::Addr(p) => place(p, &mut used),
            K::Call(Callee::Fn(k), _) => {
                used.insert(self.func(*k));
            }
            _ => {}
        });
        for (n, v) in p.vars.iter().enumerate() {
            if let Some(k) = v.param {
                let s = safe(&f.sig.params[k].name);
                used.insert(s.clone());
                self.vars[n] = s;
            }
        }
        // What each is made from, and what it is passed or stored as.
        let mut made: BTreeMap<Var, Vec<&X>> = BTreeMap::new();
        let mut stored: BTreeMap<Var, String> = BTreeMap::new();
        let mut counters: BTreeSet<Var> = BTreeSet::new();
        fn list<'x>(
            s: &'x [S],
            made: &mut BTreeMap<Var, Vec<&'x X>>,
            stored: &mut BTreeMap<Var, String>,
            counters: &mut BTreeSet<Var>,
        ) {
            for s in s {
                match s {
                    S::Let(v, x) | S::Set(v, x) => {
                        if let K::Bin(Bin::Add | Bin::Sub, a, b) = &x.k
                            && a.k == K::Var(*v)
                            && matches!(b.k, K::Int(1))
                            && !matches!(x.t, T::Ptr(_))
                        {
                            counters.insert(*v);
                        }
                        made.entry(*v).or_default().push(x)
                    }
                    S::Store(p, x) => {
                        let mut y = x;
                        while let K::Cast(z) = &y.k {
                            y = z;
                        }
                        if let K::Var(v) = y.k
                            && let Some(Step::Field(n, _)) = p
                                .steps
                                .iter()
                                .rev()
                                .find(|s| matches!(s, Step::Field(n, _) if !n.is_empty()))
                        {
                            stored.entry(v).or_insert(snake(n));
                        }
                    }
                    S::For(_, v, a, _, s) => {
                        counters.insert(*v);
                        made.entry(*v).or_default().push(a);
                        list(s, made, stored, counters);
                    }
                    S::If(_, a, b) => {
                        list(a, made, stored, counters);
                        list(b, made, stored, counters);
                    }
                    S::Loop(_, a) | S::While(_, _, a) | S::Block(_, a) => {
                        list(a, made, stored, counters)
                    }
                    S::Match(_, c, d) => {
                        c.iter().for_each(|c| list(&c.1, made, stored, counters));
                        list(d, made, stored, counters);
                    }
                    _ => {}
                }
            }
        }
        list(&p.body, &mut made, &mut stored, &mut counters);
        let mut passed: BTreeMap<Var, String> = BTreeMap::new();
        let mut obj_passed: BTreeMap<usize, String> = BTreeMap::new();
        let mut index: BTreeSet<Var> = BTreeSet::new();
        // `gSprites[x]`: x is a sprite's id.
        let mut ids: BTreeMap<Var, String> = BTreeMap::new();
        walk_all(&p.body, &mut |x| {
            if let K::Call(Callee::Fn(k), args) = &x.k
                && let Some(s) = self.w.sigs.get(k)
                && s.given
            {
                for (a, q) in args.iter().zip(&s.params) {
                    let mut y = a;
                    while let K::Cast(z) = &y.k {
                        y = z;
                    }
                    if q.name.starts_with("arg") || q.name.starts_with("va") {
                        continue;
                    }
                    match &y.k {
                        K::Var(v) => {
                            passed.entry(*v).or_insert(snake(&q.name));
                        }
                        K::Addr(p) => {
                            if let Root::Local(i) = p.root {
                                obj_passed.entry(i).or_insert(snake(&q.name));
                            }
                        }
                        _ => {}
                    }
                }
            }
            if let K::Read(p) | K::Addr(p) = &x.k {
                for s in &p.steps {
                    if let Step::Idx(X { k: K::Var(v), .. }, _) = s {
                        index.insert(*v);
                        if let (Root::Global(a), true) = (&p.root, std::ptr::eq(s, &p.steps[0]))
                            && let Some(n) = self.w.name(*a)
                        {
                            ids.entry(*v).or_insert(format!("{}_id", single(&n)));
                        }
                    }
                }
            }
        });
        let fresh = |want: String, used: &mut HashSet<String>| -> String {
            let want = safe(&want);
            if used.insert(want.clone()) {
                return want;
            }
            for n in 2.. {
                let s = format!("{want}{n}");
                if used.insert(s.clone()) {
                    return s;
                }
            }
            want
        };
        let mut idx = ["i", "j", "k", "n", "m"].iter();
        for (n, v) in p.vars.iter().enumerate() {
            if v.param.is_some() {
                continue;
            }
            let given = v.origins.iter().find_map(|o| {
                let at = Spot::Local(p.key & !1, *o);
                self.w.facts.name(&Thing::Spot(at)).map(String::from)
            });
            let from: Vec<String> = made
                .get(&n)
                .into_iter()
                .flatten()
                .filter_map(|x| called(self.w, x))
                .collect();
            // A result called for what the call does isn't named for it.
            let from: Vec<String> = from
                .into_iter()
                .map(|s| {
                    let verb = [
                        "create_", "find_", "add_", "load_", "is_", "try_", "check_", "do_",
                        "alloc", "start_",
                    ]
                    .iter()
                    .any(|v| s.starts_with(v));
                    match ids.get(&n) {
                        Some(id) if verb => id.clone(),
                        _ => s,
                    }
                })
                .collect();
            let want = given
                .or_else(|| {
                    counters.contains(&n).then(|| {
                        if index.contains(&n) || from.is_empty() {
                            idx.next().unwrap_or(&"n").to_string()
                        } else {
                            from[0].clone()
                        }
                    })
                })
                .or_else(|| from.first().cloned())
                .or_else(|| stored.get(&n).cloned())
                .or_else(|| passed.get(&n).cloned())
                .unwrap_or_else(|| match &v.t {
                    T::Bool => "flag".into(),
                    T::Ptr(Ty::Named(s)) => snake(&self.type_name(s)),
                    T::Ptr(_) => "p".into(),
                    _ => "value".into(),
                });
            self.vars[n] = fresh(want, &mut used);
        }
        for i in 0..p.objs.len() {
            let at = Spot::Stack(p.key & !1, p.objs[i].1.unsigned_abs());
            let given = self.w.facts.name(&Thing::Spot(at)).map(String::from);
            let want = given
                .or_else(|| obj_passed.get(&i).cloned())
                .unwrap_or_else(|| match &p.objs[i].2 {
                    Ty::Named(s) => snake(&self.type_name(s)),
                    Ty::Array(..) => "buf".into(),
                    _ => "local".into(),
                });
            self.objs[i] = fresh(want, &mut used);
        }
    }

    /// Variables that need `mut`: set again, or written through.
    fn find_muts(&mut self) {
        fn list(
            s: &[S],
            seen: &mut HashSet<Var>,
            m: &mut HashSet<Var>,
            depth: usize,
            at: &mut BTreeMap<Var, usize>,
        ) {
            for s in s {
                match s {
                    S::Let(v, _) => {
                        seen.insert(*v);
                        at.insert(*v, depth);
                    }
                    S::Decl(v) => {
                        at.insert(*v, depth);
                    }
                    S::Set(v, _) => {
                        if !seen.insert(*v) || at.get(v).is_none_or(|d| *d != depth) {
                            m.insert(*v);
                        }
                    }
                    S::Store(p, _) => {
                        if let Root::Ptr(x) = &p.root
                            && let K::Var(v) = x.k
                        {
                            m.insert(v);
                        }
                    }
                    S::If(_, a, b) => {
                        let mut t = seen.clone();
                        list(a, seen, m, depth, at);
                        list(b, &mut t, m, depth, at);
                        seen.extend(t);
                    }
                    S::Loop(_, a) | S::While(_, _, a) | S::For(_, _, _, _, a) => {
                        list(a, seen, m, depth + 1, at)
                    }
                    S::Block(_, a) => list(a, seen, m, depth, at),
                    S::Match(_, c, d) => {
                        let s0 = seen.clone();
                        for c in c.iter().map(|c| &c.1).chain([d]) {
                            let mut t = s0.clone();
                            list(c, &mut t, m, depth, at);
                            seen.extend(t);
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut seen: HashSet<Var> = (0..self.p.vars.len())
            .filter(|&v| self.p.vars[v].param.is_some())
            .collect();
        let mut at = seen.iter().map(|&v| (v, 0)).collect();
        let mut m = HashSet::new();
        list(&self.p.body, &mut seen, &mut m, 0, &mut at);
        // `&mut p.x`, through a pointer.
        let mut deref = |x: &X| {
            if let K::Addr(p) = &x.k
                && let Root::Ptr(y) = &p.root
                && let K::Var(v) = y.k
                && !matches!(p.steps[..], [Step::At(..)])
            {
                m.insert(v);
            }
        };
        walk_all(&self.p.body, &mut deref);
        self.muts = m;
    }

    pub fn ty(&self, t: &Ty) -> String {
        match t {
            Ty::U8 => "u8".into(),
            Ty::U16 => "u16".into(),
            Ty::U32 => "u32".into(),
            Ty::I8 => "i8".into(),
            Ty::I16 => "i16".into(),
            Ty::I32 => "i32".into(),
            Ty::Ptr(t) if self.w.map.typed.size(t) == 0 => "u32".into(),
            Ty::Ptr(t) => format!("Ptr<{}>", self.ty(t)),
            Ty::Array(t, n) => format!("Arr<{}, {n}>", self.ty(t)),
            Ty::Named(n) => self.type_name(n),
            Ty::Bytes(n) => format!("Arr<u8, {n}>"),
        }
    }
    pub fn t(&self, t: &T) -> String {
        match t {
            T::Bool => "bool".into(),
            T::Ptr(t) => format!("Ptr<{}>", self.ty(t)),
            t => self.ty(&t.ty()),
        }
    }

    pub fn int(&self, c: u32, t: &T, hex: bool) -> String {
        if *t == T::Bool {
            return if c != 0 {
                "true".into()
            } else {
                "false".into()
            };
        }
        if let T::Ptr(_) = t {
            return if c == 0 {
                "Ptr::NULL".into()
            } else {
                format!("Ptr::at({c:#x})")
            };
        }
        let c = if t.bits() < 32 && t.signed() {
            t.wrap(c)
        } else {
            c
        };
        if t.signed() && (c as i32) < 0 {
            return format!("{}", c as i32);
        }
        if c < 10 || !hex && c < 100_000 {
            format!("{c}")
        } else {
            format!("{c:#x}")
        }
    }

    /// An expression, in parentheses if it binds weaker than `min`.
    fn x(&self, x: &X, min: u8) -> String {
        let (s, p) = self.prec(x);
        if p < min { format!("({s})") } else { s }
    }

    /// `x`, its constants by the names `kind` has for them.
    fn valued(&self, kind: Option<&Kind>, x: &X) -> Option<String> {
        let kind = kind.filter(|_| self.compile.is_none())?;
        match &x.k {
            K::Int(c) => self.value(kind, *c),
            K::If(c, a, b) => {
                let (p, q) = (self.valued(Some(kind), a), self.valued(Some(kind), b));
                if p.is_none() && q.is_none() {
                    return None;
                }
                let (a, b) = (p.unwrap_or(self.val(a)), q.unwrap_or(self.val(b)));
                Some(format!("if {} {{ {a} }} else {{ {b} }}", self.x(c, 0)))
            }
            _ => None,
        }
    }

    fn value(&self, kind: &Kind, c: u32) -> Option<String> {
        match kind {
            Kind::Family(m) => m.get(&c).cloned(),
            Kind::Enum(e) => {
                let at = Thing::Value(e.clone(), c);
                self.remark(&at, &format!("{c}"));
                self.w.facts.name(&at).map(String::from)
            }
        }
    }

    /// 12 atom, 11 unary, 10 `as`, 9 `*`, 8 `+`, 7 `<<`, 6 `&`, 5 `^`, 4
    /// `|`, 3 compare, 2 `&&`, 1 `||`, 0 anything else.
    fn prec(&self, x: &X) -> (String, u8) {
        match &x.k {
            K::Int(c) => {
                let s = self.int(*c, &x.t, false);
                let p = if s.starts_with('-') { 11 } else { 12 };
                (s, p)
            }
            K::Func(k) => (format!("func!({})", self.func(*k)), 12),
            K::Var(v) => (self.vars[*v].clone(), 12),
            K::Read(p) => match p.root {
                _ if p.bits.is_some() => {
                    let s = format!("{}()", self.place(p));
                    if x.t.signed() {
                        (format!("{s} as i32"), 10)
                    } else {
                        (s, 12)
                    }
                }
                _ => {
                    let s = self.place(p);
                    let u = if s.starts_with('*') { 11 } else { 12 };
                    (s, u)
                }
            },
            K::Addr(p) => match &p.root {
                Root::Raw(b) => {
                    let s = self.raw(p);
                    match b.t {
                        T::Ptr(_) => (format!("{s}.addr()"), 12),
                        _ => (s, 12),
                    }
                }
                _ => (self.addr(p, false), 11),
            },
            K::Not(a) => (format!("!{}", self.x(a, 11)), 11),
            K::Neg(a) => (format!("-{}", self.x(a, 11)), 11),
            K::LNot(a) => (format!("!{}", self.x(a, 11)), 11),
            K::Cast(a) => match (&a.t, &x.t) {
                (T::Ptr(_), T::Ptr(_)) => (format!("{}.cast()", self.ptr(a, 12)), 12),
                (T::Ptr(_), T::U32) => (format!("{}.addr()", self.ptr(a, 12)), 12),
                (T::Ptr(_), t) => (format!("{}.addr() as {}", self.ptr(a, 12), self.t(t)), 10),
                (T::U32, T::Ptr(_)) => (format!("Ptr::at({})", self.x(a, 0)), 12),
                (_, T::Ptr(_)) => (format!("Ptr::at({} as u32)", self.x(a, 10)), 12),
                _ => (format!("{} as {}", self.x(a, 10), self.t(&x.t)), 10),
            },
            K::Bin(o, a, b) => {
                let (s, p) = match o {
                    Bin::Mul => ("*", 9),
                    Bin::SDiv | Bin::UDiv => ("/", 9),
                    Bin::SRem | Bin::URem => ("%", 9),
                    Bin::Add => ("+", 8),
                    Bin::Sub => ("-", 8),
                    Bin::Shl => ("<<", 7),
                    Bin::Shr | Bin::Sar => (">>", 7),
                    Bin::And => ("&", 6),
                    Bin::Xor => ("^", 5),
                    Bin::Or => ("|", 4),
                    Bin::Ror => {
                        return (
                            format!("{}.rotate_right({})", self.x(a, 12), self.x(b, 0)),
                            12,
                        );
                    }
                    Bin::MulHiU | Bin::MulHiS => {
                        return (format!("mul_hi({}, {})", self.x(a, 0), self.x(b, 0)), 12);
                    }
                };
                let bits = matches!(o, Bin::And | Bin::Or | Bin::Xor);
                let side = |y: &X, min: u8| match y.k {
                    K::Int(c) if bits => self.int(c, &y.t, true),
                    _ => self.x(y, min),
                };
                // `a as u32 << 2` doesn't parse, and `a + b << 2` misleads.
                let l = side(a, if p == 7 { 11 } else { p });
                (format!("{l} {s} {}", side(b, p + 1)), p)
            }
            K::Rel(r, a, b) => {
                let s = match r {
                    Rel::Eq => "==",
                    Rel::Ne => "!=",
                    Rel::Ult | Rel::Slt => "<",
                    Rel::Ule | Rel::Sle => "<=",
                };
                // A number on the right.
                let (a, b, s) = if matches!(a.k, K::Int(_)) && !matches!(b.k, K::Int(_)) {
                    (
                        b,
                        a,
                        match s {
                            "<" => ">",
                            "<=" => ">=",
                            s => s,
                        },
                    )
                } else {
                    (a, b, s)
                };
                let ptr = |y: &X| {
                    if matches!(y.t, T::Ptr(_)) {
                        self.ptr(y, 4)
                    } else {
                        self.x(y, 4)
                    }
                };
                let mut l = ptr(a);
                if s == "<" && tail_cast(&l) {
                    l = format!("({l})");
                }
                let r = self.valued(self.kind(a).as_ref(), b).unwrap_or_else(|| {
                    if matches!((&b.k, &b.t), (K::Int(0), T::Ptr(_))) {
                        "NULL".into()
                    } else {
                        ptr(b)
                    }
                });
                (format!("{l} {s} {r}"), 3)
            }
            K::And(a, b) => (format!("{} && {}", self.x(a, 2), self.x(b, 3)), 2),
            K::Or(a, b) => {
                // `&&` inside `||`, bracketed for the reader.
                let one = |y: &X| {
                    if matches!(y.k, K::And(..)) {
                        format!("({})", self.x(y, 0))
                    } else {
                        self.x(y, 1)
                    }
                };
                (format!("{} || {}", one(a), one(b)), 1)
            }
            K::If(c, a, b) => (
                format!(
                    "if {} {{ {} }} else {{ {} }}",
                    self.x(c, 0),
                    self.val(a),
                    self.val(b)
                ),
                0,
            ),
            K::Call(c, args) => {
                let k = if let Callee::Fn(k) = c {
                    Some(*k)
                } else {
                    None
                };
                let mut a = vec![];
                // Two borrows of one thing in a call: as pointers.
                let mut roots: BTreeMap<String, usize> = BTreeMap::new();
                for x in args {
                    let mut own = BTreeSet::new();
                    walk(x, &mut |x| match &x.k {
                        K::Read(p) | K::Addr(p) => {
                            if let Root::Local(i) = p.root {
                                own.insert(self.objs[i].clone());
                            }
                        }
                        K::Var(v) if matches!(x.t, T::Ptr(_)) => {
                            own.insert(self.vars[*v].clone());
                        }
                        _ => {}
                    });
                    for o in own {
                        *roots.entry(o).or_default() += 1;
                    }
                }
                let shared = roots.values().any(|n| *n > 1);
                for (i, x) in args.iter().enumerate() {
                    let named = k.and_then(|k| {
                        let old = self.w.map.typed.values_of_arg(k, i).map(Kind::Family);
                        let kind = old.or_else(|| self.an_enum(&Spot::Param(k & !1, i)));
                        self.valued(kind.as_ref(), x)
                    });
                    a.push(named.unwrap_or_else(|| match (&x.k, &x.t) {
                        (K::Addr(p), T::Ptr(_)) => self.addr(p, !shared),
                        (K::Int(0), T::Ptr(_)) => "NULL".into(),
                        _ => self.x(x, 0),
                    }));
                }
                match c {
                    Callee::Fn(k) => {
                        let mut n = self.func(*k);
                        if let Some(c) = self.compile {
                            if *k == self.p.key {
                                n = "again".into();
                            }
                            if c.get(k).is_some_and(|c| *c != a.len()) {
                                n = format!("{n}_{}", a.len());
                            }
                        }
                        (format!("{n}({})", a.join(", ")), 12)
                    }
                    Callee::Ptr(p) => {
                        a.insert(0, self.x(p, 0));
                        (format!("call!({})", a.join(", ")), 12)
                    }
                    Callee::Bios(n) => {
                        a.insert(0, format!("{n:#x}"));
                        (format!("bios!({})", a.join(", ")), 12)
                    }
                }
            }
        }
    }

    /// The enum that `at` is given as, or is an array of.
    fn an_enum(&self, at: &Spot) -> Option<Kind<'a>> {
        let c = self.w.facts.ty(at)?.c.split('[').next()?.trim();
        (c.starts_with("enum ") && !c.contains('*')).then(|| Kind::Enum(c.to_string()))
    }

    /// The names of the values `x` takes.
    fn kind(&self, x: &X) -> Option<Kind<'a>> {
        match &x.k {
            K::Cast(y) => self.kind(y),
            K::Var(v) => self.kinds[*v].clone(),
            K::Call(Callee::Fn(k), _) => self.kind_of_ret(*k),
            K::Read(p) => self.kind_at(p),
            K::If(_, a, b) => self.kind(a).or_else(|| self.kind(b)),
            _ => None,
        }
    }
    fn kind_of_ret(&self, k: u32) -> Option<Kind<'a>> {
        let old = self.w.map.typed.values_of_ret(k).map(Kind::Family);
        old.or_else(|| self.an_enum(&Spot::Returns(k & !1)))
    }
    fn kind_at(&self, p: &Place) -> Option<Kind<'a>> {
        let (root, spots) = self.spots(p);
        let types = &self.w.map.typed;
        let steps: Option<Vec<codegen::types::Step>> = (p.steps.iter())
            .filter_map(|s| match s {
                Step::Field(n, _) if n.is_empty() => {
                    (p.bits.as_ref()).map(|b| Some(codegen::types::Step::Field(b.0.clone())))
                }
                Step::Field(n, _) => Some(Some(codegen::types::Step::Field(n.clone()))),
                Step::Idx(..) => Some(Some(codegen::types::Step::Idx(0))),
                Step::At(..) => None,
                Step::Off(_) => Some(None),
            })
            .collect();
        if let (Some(t), Some(s)) = (root, steps)
            && let Some(m) = types.values_of(&t, &s)
        {
            return Some(Kind::Family(m));
        }
        match p.steps.last() {
            Some(Step::Off(_)) => None,
            _ => self.an_enum(spots.last()?.1.as_ref()?),
        }
    }

    /// What a place goes through, by what a fact knows each by: the field or
    /// global after each step, and how it is called. Also its root's type.
    fn spots(&self, p: &Place) -> (Option<Ty>, Vec<(String, Option<Spot>)>) {
        let types = &self.w.map.typed;
        let facts = &self.w.facts;
        let me = self.p.key & !1;
        let (base, mut at) = match &p.root {
            Root::Global(a) => (self.w.datum(*a).map(|d| d.1), Some(Spot::Global(*a))),
            Root::Local(i) => {
                let o = &self.p.objs[*i];
                (Some(o.2.clone()), Some(Spot::Stack(me, o.1.unsigned_abs())))
            }
            Root::Ptr(x) | Root::Raw(x) => match &x.t {
                T::Ptr(t) => (Some(t.clone()), None),
                _ => (None, None),
            },
        };
        let mut t = base.clone();
        let mut out = vec![(String::new(), at.clone())];
        for s in &p.steps {
            let next = match (s, &t) {
                (Step::Idx(..), Some(Ty::Array(e, _))) => Some((**e).clone()),
                (Step::At(..), t) => t.clone(),
                (Step::Field(n, off), Some(Ty::Named(c))) if n.is_empty() => {
                    // A fact counts a field's bits from whichever integer
                    // holds them.
                    at = p.bits.as_ref().and_then(|(_, lo, n)| {
                        let bit = 8 * off + *lo as u32;
                        [off & !3, off & !1, *off].into_iter().find_map(|o| {
                            let s = Spot::Bits(c.clone(), o, bit - 8 * o, *n as u32);
                            facts.said(&s).is_some().then_some(s)
                        })
                    });
                    None
                }
                (Step::Field(n, o), Some(Ty::Named(c))) => {
                    let member = Spot::Member(c.clone(), n.clone());
                    at = Some(match facts.said(&member) {
                        Some(_) => member,
                        None => Spot::Field(c.clone(), *o),
                    });
                    let of = types.fields_of(c);
                    of.and_then(|f| Some(f.1.iter().find(|f| f.0 == n)?.2.clone()))
                }
                (Step::Off(o), Some(Ty::Named(c))) if *o >= 0 && p.steps.len() == 1 => {
                    at = Some(Spot::Field(c.clone(), *o as u32));
                    None
                }
                _ => {
                    at = None;
                    None
                }
            };
            if let Step::Field(..) | Step::Off(_) = s {
                let whose = match &t {
                    Some(Ty::Named(c)) => self.type_name(c),
                    _ => String::new(),
                };
                let n = match s {
                    Step::Field(n, _) if !n.is_empty() => n.clone(),
                    Step::Off(o) => bytes(*o),
                    _ => p.bits.as_ref().map_or(String::new(), |b| b.0.clone()),
                };
                out.push((format!("{whose}.{n}"), at.clone()));
            }
            t = next;
        }
        (base, out)
    }

    /// The remarks on the fields a place goes through.
    fn remark_fields(&self, p: &Place) {
        for (called, at) in self.spots(p).1.into_iter().skip(1) {
            let Some(at) = at else { continue };
            let at = Thing::Spot(at);
            self.remark(&at, &called);
            // A field with a name and no type is printed by its offset.
            if let Some(Step::Off(_)) = p.steps.last()
                && let Some(n) = self.w.facts.name(&at)
            {
                self.notes.borrow_mut().insert(format!("{called}: {n}"));
            }
        }
    }

    /// The names a variable's values have: as a fact says of it, else as all
    /// it is set to has.
    fn find_kinds(&mut self) {
        let me = self.p.key & !1;
        let mut made: BTreeMap<Var, Vec<&X>> = BTreeMap::new();
        sets(&self.p.body, &mut |v, x| made.entry(v).or_default().push(x));
        for _ in 0..2 {
            for (n, v) in self.p.vars.iter().enumerate() {
                let given = match v.param {
                    Some(k) => self.an_enum(&Spot::Param(me, k)),
                    None => (v.origins.iter()).find_map(|o| self.an_enum(&Spot::Local(me, *o))),
                };
                let all = made.get(&n).into_iter().flatten();
                let mut all = all
                    .filter(|x| !matches!(x.k, K::Int(_)))
                    .map(|x| self.kind(x));
                self.kinds[n] = given.or_else(|| {
                    let first = all.next()??;
                    all.all(|k| k.as_ref() == Some(&first)).then_some(first)
                });
            }
        }
        // Nothing of this was printed.
        self.notes.take();
        self.uses.take();
    }

    /// A pointer where its methods or operators are used.
    fn ptr(&self, x: &X, min: u8) -> String {
        match &x.k {
            K::Addr(p) => self.addr(p, false),
            _ => self.x(x, min),
        }
    }

    /// `&mut place`, or as a `Ptr`.
    fn addr(&self, p: &Place, arg: bool) -> String {
        if let [Step::At(i, _)] = &p.steps[..]
            && let Root::Ptr(b) = &p.root
        {
            return format!("{}.add({})", self.x(b, 12), self.offset(i));
        }
        if p.steps.is_empty()
            && let Root::Global(a) = p.root
        {
            // A whole table: its name.
            let n = self.global(a);
            return if matches!(p.ty, Ty::Array(..)) {
                format!("{n}.first()")
            } else {
                n
            };
        }
        // An array's address.
        let s = self.place(p);
        let s = s.strip_prefix('*').map(String::from).unwrap_or(s);
        let s = match p.ty {
            Ty::Array(..) => format!("{s}[0]"),
            _ => s,
        };
        if arg {
            format!("&mut {s}")
        } else {
            format!("Ptr::to(&mut {s})")
        }
    }

    /// What the facts say of `at` besides a name for it: one nobody is sure
    /// of, beside the line, and what it is for, above the function.
    fn remark(&self, at: &Thing, called: &str) {
        if let Some(n) = self.w.facts.maybe(at) {
            self.notes.borrow_mut().insert(format!("{called}: {n}?"));
        }
        // A function says it over its own head.
        if !matches!(at, Thing::Func(_))
            && let Some(a) = self.w.facts.about(at)
        {
            let field = matches!(
                at,
                Thing::Spot(Spot::Field(..) | Spot::Bits(..) | Spot::Member(..))
            );
            let name = self.w.facts.name(at).filter(|_| !field);
            let called = name.unwrap_or(called);
            self.uses.borrow_mut().insert(format!("{called}: {a}"));
        }
    }

    /// A function's name, or its address without the Thumb bit.
    fn func(&self, k: u32) -> String {
        let n = self.w.name(k).unwrap_or(format!("f_{:08x}", k & !1));
        self.remark(&Thing::Func(k & !1), &n);
        n
    }

    /// A struct's name: what it was found to be, else what its uses say.
    fn type_name(&self, n: &str) -> String {
        let at = Thing::Type(n.to_string());
        let old = self.w.map.typed.marker(n).unwrap_or("Unknown");
        self.remark(&at, old);
        self.w.facts.name(&at).unwrap_or(old).to_string()
    }

    fn global(&self, a: u32) -> String {
        let n = self.w.name(a).unwrap_or(format!("D_{a:08x}"));
        self.remark(&Thing::Spot(Spot::Global(a)), &n);
        n
    }

    fn offset(&self, x: &X) -> String {
        match x.k {
            K::Int(c) => format!("{}", c as i32),
            _ => self.x(x, 0),
        }
    }

    fn index(&self, x: &X) -> String {
        match x.k {
            K::Int(c) => format!("{}", c as i32),
            _ => self.x(x, 0),
        }
    }

    /// So far off something nobody has described.
    fn raw(&self, p: &Place) -> String {
        let Root::Raw(x) = &p.root else {
            return self.place(p);
        };
        let mut s = match &x.k {
            K::Int(c) => {
                // A name for it is a remark: no type says how far it goes.
                let (at, n) = (Thing::Spot(Spot::Global(*c)), format!("{c:#010x}"));
                self.remark(&at, &n);
                if let Some(name) = self.w.facts.name(&at) {
                    self.notes.borrow_mut().insert(format!("{n}: {name}"));
                }
                format!("at({n})")
            }
            K::Addr(g) if g.steps.is_empty() && matches!(g.root, Root::Global(_)) => {
                format!("{}.ptr()", self.place(g).trim_start_matches('*'))
            }
            K::Addr(_) => self.ptr(x, 12),
            _ => self.held(x),
        };
        for t in &p.steps {
            let _ = match t {
                Step::At(x, n) => write!(s, ".nth({}, {})", self.x(x, 0), bytes(*n as i32)),
                Step::Off(o) => write!(s, ".{}({})", self.ty(&p.ty), bytes(*o)),
                _ => Ok(()),
            };
        }
        s
    }

    pub fn place(&self, p: &Place) -> String {
        self.remark_fields(p);
        let mut s = match &p.root {
            Root::Global(a) => self.global(*a),
            Root::Ptr(x) => match &x.k {
                K::Addr(_) => format!("({})", self.ptr(x, 12)),
                _ if matches!(p.steps.first(), Some(Step::Field(..))) => self.held(x),
                _ => self.x(x, 12),
            },
            Root::Local(i) => self.objs[*i].clone(),
            Root::Raw(_) => return format!("*{}", self.raw(p)),
        };
        // What a pointer or a global is itself.
        if p.steps.is_empty() && !matches!(p.root, Root::Local(_)) {
            return format!("*{s}");
        }
        let n = p.steps.len();
        for (i, t) in p.steps.iter().enumerate() {
            match t {
                Step::Field(f, _) if f.is_empty() => {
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
                Step::Off(_) => {}
                Step::At(x, _) => {
                    let _ = write!(s, ".add({})", self.offset(x));
                    if i + 1 == n {
                        s = format!("*{s}");
                    }
                }
            }
        }
        s
    }

    /// A pointer or a number in front of a `.`: what is read from memory
    /// needs no `*` there.
    fn held(&self, x: &X) -> String {
        let s = self.x(x, 11);
        match &x.k {
            K::Read(p)
                if matches!(p.root, Root::Raw(_))
                    || p.steps.is_empty() && matches!(p.root, Root::Global(_)) =>
            {
                s.trim_start_matches('*').to_string()
            }
            _ => self.x(x, 12),
        }
    }

    fn val(&self, x: &X) -> String {
        self.x(x, 0)
    }

    pub fn find_labels(&mut self) {
        // A jump out of the innermost loop needs no label.
        fn list(s: &[S], inner: Option<usize>, out: &mut BTreeSet<usize>) {
            for s in s {
                match s {
                    S::Break(l) | S::Continue(l) if inner != Some(*l) => {
                        out.insert(*l);
                    }
                    S::If(_, a, b) => {
                        list(a, inner, out);
                        list(b, inner, out);
                    }
                    S::Loop(l, a) | S::While(l, _, a) | S::For(l, _, _, _, a) => {
                        list(a, Some(*l), out)
                    }
                    // Nor out of a labelled block inside it.
                    S::Block(_, a) => list(a, None, out),
                    S::Match(_, c, d) => {
                        c.iter().for_each(|c| list(&c.1, inner, out));
                        list(d, inner, out);
                    }
                    _ => {}
                }
            }
        }
        let mut l = BTreeSet::new();
        list(&self.p.body, None, &mut l);
        self.labels = l
            .into_iter()
            .enumerate()
            .map(|(i, l)| (l, format!("'l{}", i + 1)))
            .collect();
    }

    fn list(&self, s: &[S], d: usize, inner: Option<usize>, out: &mut String) {
        for s in s {
            self.stmt(s, d, inner, out);
        }
    }

    /// A line, with where a fact finds the variable it declares and what
    /// there is to remark on it.
    fn line(&self, out: &mut String, d: usize, text: &str, new: Option<Var>) {
        let place = new.and_then(|v| {
            let at = &self.p.vars[v].origins;
            let maybe = at.iter().find_map(|o| {
                let at = Thing::Spot(Spot::Local(self.p.key & !1, *o));
                Some(format!(", {}?", self.w.facts.maybe(&at)?))
            });
            Some(format!("{}{}", at.first()?, maybe.unwrap_or_default()))
        });
        let notes: Vec<String> = place.into_iter().chain(self.notes.take()).collect();
        let _ = match notes.is_empty() {
            true => writeln!(out, "{}{text}", "    ".repeat(d)),
            false => writeln!(out, "{}{text} // {}", "    ".repeat(d), notes.join("; ")),
        };
    }

    fn stmt(&self, s: &S, d: usize, inner: Option<usize>, out: &mut String) {
        let declare = |v: &Var| {
            let m = if self.muts.contains(v) { "mut " } else { "" };
            format!("let {m}{}: {}", self.vars[*v], self.t(&self.p.vars[*v].t))
        };
        let label = |l: &usize| {
            let n = self.labels.get(l);
            n.map(|n| format!("{n}: ")).unwrap_or_default()
        };
        let jump = |word: &str, l: &usize| match self.labels.get(l) {
            Some(n) => format!("{word} {n};"),
            None => format!("{word};"),
        };
        match s {
            S::Let(v, x) => {
                let named = self.valued(self.kinds[*v].as_ref(), x);
                let x = named.unwrap_or_else(|| self.val(x));
                self.line(out, d, &format!("{} = {x};", declare(v)), Some(*v));
            }
            S::Decl(v) => self.line(out, d, &format!("{};", declare(v)), Some(*v)),
            S::Set(v, x) => {
                let t = match self.compound(&K::Var(*v), x) {
                    Some(s) => format!("{} {s};", self.vars[*v]),
                    None => {
                        let named = self.valued(self.kinds[*v].as_ref(), x);
                        let x = named.unwrap_or_else(|| self.val(x));
                        format!("{} = {x};", self.vars[*v])
                    }
                };
                self.line(out, d, &t, None);
            }
            S::Store(p, x) => {
                let l = self.place(p);
                let named = || {
                    let named = self.valued(self.kind_at(p).as_ref(), x);
                    named.unwrap_or_else(|| self.val(x))
                };
                let t = match &p.bits {
                    Some((n, ..)) => {
                        let head = l.rsplit_once('.').map_or(&l[..], |x| x.0);
                        format!("{head}.set_{n}({});", named())
                    }
                    None => match self.compound(&K::Read(Box::new(p.clone())), x) {
                        Some(s) => format!("{l} {s};"),
                        None => format!("{l} = {};", named()),
                    },
                };
                self.line(out, d, &t, None);
            }
            S::Do(x) => self.line(out, d, &format!("{};", self.val(x)), None),
            S::If(c, a, b) => {
                self.line(out, d, &format!("if {} {{", self.x(c, 0)), None);
                self.list(a, d + 1, inner, out);
                let mut b = b;
                while let [S::If(c, x, y)] = &b[..] {
                    self.line(out, d, &format!("}} else if {} {{", self.x(c, 0)), None);
                    self.list(x, d + 1, inner, out);
                    b = y;
                }
                if !b.is_empty() {
                    self.line(out, d, "} else {", None);
                    self.list(b, d + 1, inner, out);
                }
                self.line(out, d, "}", None);
            }
            S::Loop(l, a) => {
                self.line(out, d, &format!("{}loop {{", label(l)), None);
                self.list(a, d + 1, Some(*l), out);
                self.line(out, d, "}", None);
            }
            S::While(l, c, a) => {
                let t = format!("{}while {} {{", label(l), self.x(c, 0));
                self.line(out, d, &t, None);
                self.list(a, d + 1, Some(*l), out);
                self.line(out, d, "}", None);
            }
            S::For(l, v, a, b, s) => {
                let (a, b) = (self.x(a, 4), self.x(b, 4));
                let t = format!("{}for {} in {a}..{b} {{", label(l), self.vars[*v]);
                self.line(out, d, &t, Some(*v));
                self.list(s, d + 1, Some(*l), out);
                self.line(out, d, "}", None);
            }
            S::Match(x, c, e) => {
                self.line(out, d, &format!("match {} {{", self.x(x, 0)), None);
                let kind = self.kind(x).filter(|_| self.compile.is_none());
                for (k, a) in c {
                    let one = |k: &u32| {
                        let named = kind.as_ref().and_then(|n| self.value(n, *k));
                        named.unwrap_or_else(|| self.int(*k, &x.t, false))
                    };
                    let k: Vec<String> = k.iter().map(one).collect();
                    self.line(out, d + 1, &format!("{} => {{", k.join(" | ")), None);
                    self.list(a, d + 2, inner, out);
                    self.line(out, d + 1, "}", None);
                }
                if e.is_empty() {
                    self.line(out, d + 1, "_ => {}", None);
                } else {
                    self.line(out, d + 1, "_ => {", None);
                    self.list(e, d + 2, inner, out);
                    self.line(out, d + 1, "}", None);
                }
                self.line(out, d, "}", None);
            }
            S::Block(l, a) => {
                self.line(out, d, &format!("{}{{", label(l)), None);
                self.list(a, d + 1, inner, out);
                self.line(out, d, "}", None);
            }
            S::Break(l) => self.line(out, d, &jump("break", l), None),
            S::Continue(l) => self.line(out, d, &jump("continue", l), None),
            S::Return(None) => self.line(out, d, "return;", None),
            S::Return(Some(x)) => {
                let named = self.valued(self.kind_of_ret(self.p.key).as_ref(), x);
                let x = named.unwrap_or_else(|| self.val(x));
                // At the very end it is the function's value.
                let last = self.p.body.last().is_some_and(|l| std::ptr::eq(l, s));
                let t = if last { x } else { format!("return {x};") };
                self.line(out, d, &t, None);
            }
            S::Stop => self.line(out, d, "unreachable!();", None),
        }
    }

    /// `x += y`, where `x`'s new value is `x + y`.
    fn compound(&self, at: &K, x: &X) -> Option<String> {
        let K::Bin(o, a, b) = &x.k else { return None };
        if a.k != *at || a.t != x.t {
            return None;
        }
        let s = match o {
            Bin::Add => "+=",
            Bin::Sub => "-=",
            Bin::Mul => "*=",
            Bin::And => "&=",
            Bin::Or => "|=",
            Bin::Xor => "^=",
            Bin::Shl => "<<=",
            Bin::Shr | Bin::Sar => ">>=",
            Bin::SDiv | Bin::UDiv => "/=",
            Bin::SRem | Bin::URem => "%=",
            _ => return None,
        };
        // Its place must be the same twice: no call in it.
        let mut calls = false;
        if let K::Read(p) = at {
            walk_place(p, &mut |x| calls |= matches!(x.k, K::Call(..)));
        }
        walk(b, &mut |_| ());
        if calls {
            return None;
        }
        let b = match b.k {
            K::Int(c) if matches!(o, Bin::And | Bin::Or | Bin::Xor) => self.int(c, &b.t, true),
            _ => self.val(b),
        };
        Some(format!("{s} {b}"))
    }
}

/// Each time a variable is set.
fn sets<'x>(s: &'x [S], f: &mut dyn FnMut(Var, &'x X)) {
    for s in s {
        match s {
            S::Let(v, x) | S::Set(v, x) => f(*v, x),
            S::For(_, v, x, _, a) => {
                f(*v, x);
                sets(a, f);
            }
            S::If(_, a, b) => {
                sets(a, f);
                sets(b, f);
            }
            S::Loop(_, a) | S::While(_, _, a) | S::Block(_, a) => sets(a, f),
            S::Match(_, c, d) => {
                c.iter().for_each(|c| sets(&c.1, f));
                sets(d, f);
            }
            _ => {}
        }
    }
}

pub fn rust(w: &Game, f: &Fun, p: &Prog, compile: Option<&BTreeMap<u32, usize>>) -> String {
    let mut r = Printer::new(w, f, p);
    r.compile = compile;
    r.find_labels();
    let me = p.key & !1;
    let mut s = String::new();
    let ps: Vec<String> = (0..p.nparams)
        .map(|n| {
            r.remark(&Thing::Spot(Spot::Param(me, n)), &r.vars[n]);
            format!(
                "{}{}: {}",
                if r.muts.contains(&n) { "mut " } else { "" },
                r.vars[n],
                r.t(&p.vars[n].t)
            )
        })
        .collect();
    let ret = p
        .ret
        .as_ref()
        .map(|t| format!(" -> {}", r.t(t)))
        .unwrap_or_default();
    r.remark(&Thing::Func(me), &p.name);
    let head = format!("pub fn {}({}){ret} {{", p.name, ps.join(", "));
    r.line(&mut s, 0, &head, None);
    for (i, o) in p.objs.iter().enumerate() {
        let (n, t) = (&r.objs[i], r.ty(&o.2));
        let at = Spot::Stack(me, o.1.unsigned_abs());
        r.remark(&Thing::Spot(at), n);
        // What was on the stack before, which the ARM code may read.
        let sp = crate::check::SP.wrapping_add(o.1 as u32);
        let (made, at) = match compile {
            Some(_) => (format!("stale({sp:#x})"), String::new()),
            None => (
                "uninit()".into(),
                format!("stack.{:#x}", o.1.unsigned_abs()),
            ),
        };
        let t = format!("let mut {n}: {t} = {made};");
        if !at.is_empty() {
            r.notes.borrow_mut().insert(at);
        }
        r.line(&mut s, 1, &t, None);
    }
    r.list(&p.body, 1, None, &mut s);
    s.push_str("}\n");
    // What is known of it and of what it uses, on top.
    let mut top = String::new();
    let module = Thing::Module(me);
    if let Some(m) = w.facts.name(&module) {
        let _ = writeln!(top, "// in {m}");
    } else if let Some(m) = w.facts.maybe(&module) {
        let _ = writeln!(top, "// in {m}?");
    }
    for u in r.uses.take() {
        let _ = writeln!(top, "// {}", u.replace('\n', " "));
    }
    for l in w.facts.about(&Thing::Func(me)).unwrap_or("").lines() {
        let _ = writeln!(top, "/// {l}");
    }
    top + &s
}
