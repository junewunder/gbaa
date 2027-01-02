//! The printer: Rust from a program tree. It chooses names and
//! punctuation, nothing that changes what the program does.
//!
//! `g` is the console, handed to whoever needs it. `g[who].health` is a field
//! of what `who` points at, `g[D_03001000]` a global; a table in the cartridge
//! needs no console (`sTable[i]`). What may be a device's register is loaded
//! and stored: `REG_DISPCNT.load(g)`, `p.store(5, g)`. Memory nobody has
//! described is so many bytes past something: `p.u16(0x3c)` points to the u16
//! 0x3c bytes past `p`, a number or a pointer, `p.nth(i, 0x24)` is `i` times
//! 0x24 bytes further, and `at(0x08001000)` an address by its number.
//! `crates/guest` has these and the rest of the words as Rust, and compiles
//! and runs a few printed functions as its tests.

use crate::consts;
use crate::facts::{Spot, Thing};
use crate::game::Game;
use crate::reach::{Way, hands, may_stop, takes_time};
use crate::shape::{walk, walk_all, walk_place};
use crate::tree::{Callee, K, Place, Prog, Root, S, Step, T, Var, X};
use crate::value::{At, Bin, Cpu, Fun, Rel, Wait};
use codegen::io_regs;
use codegen::types::Ty;
use std::cell::{Cell, RefCell};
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
    /// The values each variable takes, where they have names.
    kinds: Vec<Option<Kind<'a>>>,
    /// Remarks for the line being printed.
    notes: RefCell<BTreeSet<String>>,
    /// What each name printed so far stands for. Types (`true`) are apart:
    /// where one can stand, nothing else can.
    words: RefCell<BTreeMap<(bool, String), String>>,
    /// What reads as another program than the tree.
    faults: RefCell<BTreeSet<String>>,
    /// What someone called a variable whose name here is another.
    given: BTreeMap<String, String>,
    /// What the things the function uses are for.
    uses: RefCell<BTreeSet<String>>,
    /// The globals it names, in a remark or as what they are called.
    globals: RefCell<BTreeSet<u32>>,
    /// Whether each number says its type: nothing around it does.
    bare: Cell<bool>,
}

/// Where the names of a value come from.
#[derive(Clone, Debug, PartialEq)]
enum Kind<'a> {
    /// The names files'.
    Family(&'a BTreeMap<u32, String>),
    /// An enum of the facts'.
    Enum(String),
}

impl Kind<'_> {
    /// The type of its name for `c`, which another family may have too.
    fn t(&self, w: &Game, c: u32) -> Option<T> {
        Some(match self {
            Kind::Family(m) => w.consts.of_family(consts::family(w, m.get(&c)?)?),
            Kind::Enum(e) => w.consts.of_family(e),
        })
    }
}

/// The words of the print that are functions or types.
const OWN: [&str; 25] = [
    "at", "bios", "bool", "call", "div", "g", "i16", "i32", "i8", "mul_hi", "rem", "shl", "shr",
    "u16", "u32", "u8", "uninit", "Arr", "Data", "Err", "Exit", "Ok", "Ptr", "Result", "str",
];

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

/// Whether someone named it: a name that ends in its address says nothing.
fn named(n: &str) -> bool {
    let end = n.trim_end_matches(|c: char| c.is_ascii_hexdigit());
    n.len() - end.len() < 6
}

/// What a value would be called by where it comes from.
fn called(w: &Game, x: &X) -> Option<String> {
    match &x.k {
        K::Cast(y) => called(w, y),
        K::Call(Callee::Fn(k), args, _) => {
            let n = w.name(*k).filter(|n| named(n))?;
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
                Root::Global(a) => Some(single(&w.global_name(*a).filter(|n| named(n))?)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// A function's name, or its address without the Thumb bit.
pub fn func_name(w: &Game, k: u32) -> String {
    w.name(k).unwrap_or(format!("f_{:08x}", k & !1))
}
pub fn global_name(w: &Game, a: u32) -> String {
    w.global_name(a).unwrap_or(format!("D_{a:08x}"))
}
/// A struct's name: what it was found to be, else what its uses say.
pub fn struct_name(w: &Game, n: &str) -> String {
    let old = || w.map.typed.marker(n).unwrap_or("Unknown");
    w.type_name(n).unwrap_or_else(old).to_string()
}
/// A type as Rust has it.
pub fn spell(w: &Game, t: &Ty) -> String {
    spelled(w, t, &|n| struct_name(w, n))
}
pub fn spell_t(w: &Game, t: &T) -> String {
    match t {
        T::Bool => "bool".into(),
        T::Words(n) => words(*n),
        t => spell(w, &t.ty()),
    }
}
fn words(n: u8) -> String {
    format!("({})", vec!["u32"; n as usize].join(", "))
}
fn spelled(w: &Game, t: &Ty, name: &dyn Fn(&str) -> String) -> String {
    match t {
        Ty::U8 => "u8".into(),
        Ty::U16 => "u16".into(),
        Ty::U32 => "u32".into(),
        Ty::I8 => "i8".into(),
        Ty::I16 => "i16".into(),
        Ty::I32 => "i32".into(),
        Ty::Ptr(t) if w.size(t) == 0 => "u32".into(),
        Ty::Ptr(t) => format!("Ptr<{}>", spelled(w, t, name)),
        Ty::Array(t, n) => format!("Arr<{}, {n}>", spelled(w, t, name)),
        Ty::Named(n) => name(n),
        Ty::Bytes(n) => format!("Arr<u8, {n}>"),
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
            kinds: vec![None; p.vars.len()],
            notes: RefCell::default(),
            uses: RefCell::default(),
            globals: RefCell::default(),
            bare: Cell::new(false),
            words: RefCell::default(),
            faults: RefCell::default(),
            given: BTreeMap::new(),
        };
        r.find_muts();
        r.find_kinds();
        r.find_labels();
        // What isn't a variable has its name whatever happens here: printed
        // once to see what those are, and variables give way.
        r.body();
        let taken = r.words.take().into_keys().map(|k| k.1);
        let taken = taken.chain(OWN.map(String::from)).collect();
        r.name(f, taken);
        r.forget();
        r
    }

    /// Nothing so far was printed for anyone to read.
    fn forget(&self) {
        self.notes.take();
        self.uses.take();
        self.globals.take();
        self.words.take();
        self.faults.take();
    }

    /// Says what a name stands for, and gives it back.
    fn word(&self, name: String, of: impl FnOnce() -> String) -> String {
        self.word_in(false, name, of)
    }
    fn word_in(&self, types: bool, name: String, of: impl FnOnce() -> String) -> String {
        if name.is_empty() {
            return name;
        }
        let of = of();
        let mut words = self.words.borrow_mut();
        let old = words
            .entry((types, name.clone()))
            .or_insert_with(|| of.clone());
        if *old != of {
            let two = format!("two of one name, {name}: {old} and {of}");
            self.faults.borrow_mut().insert(two);
        }
        name
    }

    /// Chooses the variables' names, none of them one of `used`.
    fn name(&mut self, f: &Fun, mut used: HashSet<String>) {
        let p = self.p;
        for (n, v) in p.vars.iter().enumerate() {
            if let Some(k) = v.param {
                self.vars[n] = self.fresh(f.sig.params[k].name.clone(), true, &mut used);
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
            if let K::Call(Callee::Fn(k), args, _) = &x.k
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
                            && let Some(n) = self.w.global_name(*a).filter(|n| named(n))
                        {
                            ids.entry(*v).or_insert(format!("{}_id", single(&n)));
                        }
                    }
                }
            }
        });
        // `v1`, `v2`: a name that says nothing has a number.
        let mut idx = ["i", "j", "k", "n", "m"].iter();
        // In the order they are met.
        let mut order = vec![];
        declared(&p.body, &mut order);
        for n in order {
            let v = &p.vars[n];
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
            let told = given.is_some();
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
                    T::Ptr(Ty::Named(s)) => snake(&self.type_name(s)),
                    T::Ptr(_) => "p".into(),
                    _ => "v".into(),
                });
            self.vars[n] = self.fresh(want, told, &mut used);
        }
        for i in 0..p.objs.len() {
            let at = Spot::Stack(p.key & !1, p.objs[i].1.unsigned_abs());
            let given = self.w.facts.name(&Thing::Spot(at)).map(String::from);
            let told = given.is_some();
            let want = given
                .or_else(|| obj_passed.get(&i).cloned())
                .unwrap_or_else(|| match &p.objs[i].2 {
                    Ty::Named(s) => snake(&self.type_name(s)),
                    Ty::Array(..) => "buf".into(),
                    _ => "local".into(),
                });
            self.objs[i] = self.fresh(want, told, &mut used);
        }
    }

    /// `want`, or where something else has that name, one like it. `told`:
    /// someone gave it that name, and is told of another.
    fn fresh(&mut self, want: String, told: bool, used: &mut HashSet<String>) -> String {
        let name = safe(&want);
        // `v1`, `v2`: a name that says nothing has a number.
        let bare = !told && matches!(&want[..], "v" | "p");
        if !bare && used.insert(name.clone()) {
            return name;
        }
        let gap = if name.ends_with(|c: char| c.is_ascii_digit()) {
            "_"
        } else {
            ""
        };
        let mut all = (if bare { 1 } else { 2 }..).map(|n| format!("{name}{gap}{n}"));
        let new = all.find(|s| used.insert(s.clone())).unwrap();
        if told {
            self.given.insert(new.clone(), want);
        }
        new
    }

    /// The remark on a variable that couldn't have the name it was given.
    fn remark_given(&self, name: &str) {
        if let Some(g) = self.given.get(name) {
            self.notes.borrow_mut().insert(format!("{name}: {g}"));
        }
    }

    /// Variables that need `mut`: those set again.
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
        self.muts = m;
    }

    pub fn ty(&self, t: &Ty) -> String {
        spelled(self.w, t, &|n| self.type_name(n))
    }
    pub fn t(&self, t: &T) -> String {
        match t {
            T::Bool => "bool".into(),
            T::Words(n) => words(*n),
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
        if let (K::Unset, 1..) = (&x.k, min) {
            // In the middle of something nothing else says what it is.
            return format!("uninit::<{}>()", self.t(&x.t));
        }
        let (s, p) = self.prec(x);
        if p < min { format!("({s})") } else { s }
    }

    /// `x`, its constants by the names `kind` has for them.
    fn valued(&self, kind: Option<&Kind>, x: &X) -> Option<String> {
        let kind = kind?;
        match &x.k {
            K::Int(c) => self.value(kind, *c, &x.t),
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

    /// `c` by its name, as a `t`.
    fn value(&self, kind: &Kind, c: u32, t: &T) -> Option<String> {
        let own = kind.t(self.w, c)?;
        let cast = match t {
            T::Bool | T::Ptr(_) => return None,
            t if *t == own => String::new(),
            t => format!(" as {}", self.t(t)),
        };
        let name = match kind {
            Kind::Family(m) => Some(self.word(m.get(&c)?.clone(), || format!("the value {c}"))),
            Kind::Enum(e) => {
                let at = Thing::Value(e.clone(), c);
                self.remark(&at, &format!("{c}"));
                let n = self.w.value_name(e, c)?.to_string();
                Some(self.word(n, || at.to_string()))
            }
        };
        Some(name? + &cast)
    }

    /// 12 atom, 11 unary, 10 `as`, 9 `*`, 8 `+`, 7 `<<`, 6 `&`, 5 `^`, 4
    /// `|`, 3 compare, 2 `&&`, 1 `||`, 0 anything else.
    fn prec(&self, x: &X) -> (String, u8) {
        match &x.k {
            K::Int(c) => {
                let mut s = self.int(*c, &x.t, false);
                if self.bare.get() && !matches!(x.t, T::Bool | T::Ptr(_)) {
                    s += &self.t(&x.t);
                }
                if x.t.bits() == 32 && !self.p.numbers.contains(c) {
                    self.remark_at(*c, &format!("{c:#x}"));
                }
                let p = if s.starts_with('-') { 11 } else { 12 };
                (s, p)
            }
            K::Unset => ("uninit()".into(), 12),
            K::Func(k) => (format!("func!({})", self.func(*k)), 12),
            K::Var(v) => (self.var(*v), 12),
            K::Read(p) => self.read(p),
            K::Addr(p) => match &p.root {
                Root::Raw(b) => {
                    let s = self.raw(p);
                    match b.t {
                        // `nth` gives a number.
                        T::Ptr(_) if p.steps.is_empty() => (format!("{s}.addr()"), 12),
                        _ => (s, 12),
                    }
                }
                _ => (self.addr(p), 12),
            },
            K::Not(a) => (format!("!{}", self.x(a, 11)), 11),
            K::Neg(a) => (format!("-{}", self.x(a, 11)), 11),
            // Sides that can't change: each does something.
            K::LNot(a) if let K::Rel(Rel::Ult | Rel::Slt, x, y) = &a.k => self.rel(">=", x, y),
            K::LNot(a) if let K::Rel(Rel::Ule | Rel::Sle, x, y) = &a.k => self.rel(">", x, y),
            K::LNot(a) => (format!("!{}", self.x(a, 11)), 11),
            K::Cast(a) => match (&a.t, &x.t) {
                (T::Ptr(_), T::Ptr(_)) => (format!("{}.cast()", self.x(a, 12)), 12),
                (T::Ptr(_), T::U32) => (format!("{}.addr()", self.x(a, 12)), 12),
                (T::Ptr(_), t) => (format!("{}.addr() as {}", self.x(a, 12), self.t(t)), 10),
                (T::U32, T::Ptr(_)) => (format!("Ptr::at({})", self.x(a, 0)), 12),
                (_, T::Ptr(_)) => (format!("Ptr::at({})", self.cast(a, &T::U32)), 12),
                (_, to) => (self.cast(a, to), 10),
            },
            K::Bin(o, a, b) => {
                let word = match o {
                    Bin::Shl if !below(b, a.t.bits()) => "shl",
                    Bin::Shr | Bin::Sar if !below(b, a.t.bits()) => "shr",
                    Bin::SDiv | Bin::UDiv if !divides(b) => "div",
                    Bin::SRem | Bin::URem if !divides(b) => "rem",
                    Bin::MulHiU | Bin::MulHiS => "mul_hi",
                    _ => "",
                };
                if !word.is_empty() {
                    return (format!("{word}({}, {})", self.told(a), self.told(b)), 12);
                }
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
                    Bin::MulHiU | Bin::MulHiS => unreachable!(),
                };
                let bits = matches!(o, Bin::And | Bin::Or | Bin::Xor);
                let side = |y: &X, min: u8| match y.k {
                    // No address, whatever is there.
                    K::Int(c) if !matches!(o, Bin::Add | Bin::Sub) && !self.bare.get() => {
                        self.int(c, &y.t, bits)
                    }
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
                self.rel(s, a, b)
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
            K::Many(all) => {
                let all: Vec<String> = all.iter().map(|x| self.val(x)).collect();
                (format!("({})", all.join(", ")), 12)
            }
            K::Nth(x, n) => (format!("{}.{n}", self.x(x, 12)), 12),
            K::Call(c, args, _) => {
                let k = if let Callee::Fn(k) = c {
                    Some(*k)
                } else {
                    None
                };
                let mut a = vec![];
                for (i, x) in args.iter().enumerate() {
                    if let (Callee::Cpu(_), K::Int(n)) = (c, &x.k) {
                        a.push(format!("{n:#x}"));
                        continue;
                    }
                    let named = k.and_then(|k| {
                        let old = self.w.map.typed.values_of_arg(k, i).map(Kind::Family);
                        let kind = old.or_else(|| self.an_enum(&Spot::Param(k & !1, i)));
                        self.valued(kind.as_ref(), x)
                    });
                    a.push(named.unwrap_or_else(|| self.val(x)));
                }
                let mut s = match c {
                    Callee::Fn(k) => {
                        // What the callee takes and nothing set.
                        let takes = self.w.sigs.get(k).map_or(&[][..], |s| &s.params);
                        a.resize(takes.len().max(a.len()), "uninit()".into());
                        for (i, p) in takes.iter().enumerate() {
                            // C's own four may lack; any other is read by
                            // who counts on it.
                            let c = matches!(p.at, At::Reg(0..4));
                            let none = args.get(i).is_none_or(|x| x.k == K::Unset);
                            if let (true, false, Some(r)) = (none, c, crate::whole::reg(p.at)) {
                                a[i] = format!("unpassed({:#010x}, {r})", k & !1);
                            }
                        }
                        if hands(self.w, c) {
                            a.push("g".into());
                        }
                        format!("{}({})", self.func(*k), a.join(", "))
                    }
                    Callee::Ptr(p) => format!("call({}, &[{}], g)", self.x(p, 0), a.join(", ")),
                    Callee::Bios(n) => {
                        let f = match (takes_time(*n), matches!(x.t, T::Words(_))) {
                            (false, false) => "bios",
                            (true, false) => "long_bios",
                            (false, true) => "bios_left",
                            (true, true) => "long_bios_left",
                        };
                        format!("{f}({n:#x}, &[{}], g)", a.join(", "))
                    }
                    Callee::Wait(w, at) => match w {
                        Wait::Idle => "g.idle()".into(),
                        Wait::Left => "g.waited()".into(),
                        Wait::Spin => format!("g.spin({at:#x})"),
                    },
                    Callee::Cpu(c) => match c {
                        Cpu::Cpsr => "cpsr(g)".into(),
                        Cpu::SetCpsr => format!("set_cpsr({}, g)", a[0]),
                        Cpu::Spsr => "spsr(g)".into(),
                        Cpu::SetSpsr => format!("set_spsr({}, g)", a[0]),
                        Cpu::Sp => "g.sp".into(),
                        Cpu::SetSp => format!("g.sp = {}", a[0]),
                    },
                };
                if may_stop(self.w, c) {
                    s.push('?');
                }
                (s, 12)
            }
        }
    }

    /// `a s b`.
    fn rel(&self, s: &str, a: &X, b: &X) -> (String, u8) {
        // A number on the right.
        let (a, b, s) = if matches!(a.k, K::Int(_)) && !matches!(b.k, K::Int(_)) {
            (
                b,
                a,
                match s {
                    "<" => ">",
                    "<=" => ">=",
                    ">" => "<",
                    ">=" => "<=",
                    s => s,
                },
            )
        } else {
            (a, b, s)
        };
        // Pointers are compared where they are: one in memory would be
        // held while the other is made.
        let held =
            matches!((&a.k, &a.t), (K::Read(_), T::Ptr(_))) && self.p.use_of(self.w, b).holds;
        let one = |y: &X| match held {
            true => format!("{}.addr()", self.x(y, 12)),
            false => self.x(y, 4),
        };
        let mut l = one(a);
        if s == "<" && tail_cast(&l) {
            l = format!("({l})");
        }
        let r = self
            .valued(self.kind(a).as_ref(), b)
            .unwrap_or_else(|| one(b));
        (format!("{l} {s} {r}"), 3)
    }

    /// The enum that `at` is given as, or is an array of.
    fn an_enum(&self, at: &Spot) -> Option<Kind<'a>> {
        Some(Kind::Enum(consts::an_enum(self.w, at)?.to_string()))
    }

    /// The names of the values `x` takes.
    fn kind(&self, x: &X) -> Option<Kind<'a>> {
        match &x.k {
            K::Cast(y) => self.kind(y),
            K::Var(v) => self.kinds[*v].clone(),
            K::Call(Callee::Fn(k), ..) => self.kind_of_ret(*k),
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
                // `p[i]`, where `p` points at an array's first.
                (Step::Idx(..), t) if out.len() == 1 => t.clone(),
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
        let fields = (p.steps.iter()).filter_map(|s| match s {
            Step::Field(_, o) => Some(*o as i32),
            Step::Off(o) => Some(*o),
            _ => None,
        });
        for ((called, at), off) in self.spots(p).1.into_iter().skip(1).zip(fields) {
            let bits = p
                .bits
                .as_ref()
                .filter(|b| called.ends_with(&format!(".{}", b.0)));
            self.word(called.clone(), || match bits {
                // The same bits are read from a word or from one of its bytes.
                Some((_, lo, n)) => format!("{n} bits from bit {}", 8 * off + *lo as i32),
                None => format!("the field at {}", bytes(off)),
            });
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
        self.forget();
    }

    /// `a as to`, its numbers with their types where that would give them
    /// another: `-1i32 as u32`.
    fn cast(&self, a: &X, to: &T) -> String {
        let was = self.bare.replace(self.bare.get() || misread(a, to));
        let s = self.x(a, 10);
        self.bare.set(was);
        format!("{s} as {}", self.t(to))
    }

    /// A number with its type, where nothing else gives it.
    fn told(&self, x: &X) -> String {
        match (&x.k, &x.t) {
            (K::Int(c), T::U8 | T::U16 | T::U32 | T::I8 | T::I16 | T::I32) => {
                let s = self.int(*c, &x.t, false) + &self.t(&x.t);
                if s.starts_with('-') {
                    format!("({s})")
                } else {
                    s
                }
            }
            (K::Unset, _) => self.x(x, 1),
            _ => self.x(x, 0),
        }
    }

    /// What is in a place, and how tight that binds.
    fn read(&self, p: &Place) -> (String, u8) {
        let s = match (self.p.way(self.w, p), &p.bits) {
            (Way::Any, None) => format!("{}.load(g)", self.pointer(p)),
            (_, None) => self.place(p),
            (Way::Any, Some((_, lo, n))) if self.p.strays(self.w, p) => {
                let got = format!("bits({}.load(g), {lo}, {n})", self.unit(p));
                match n {
                    1 => format!("({got} != 0)"),
                    2..=8 => format!("({got} as u8)"),
                    9..=16 => format!("({got} as u16)"),
                    _ => got,
                }
            }
            (_, Some(_)) => format!("{}()", self.place(p)),
        };
        let u = if s.starts_with('*') { 11 } else { 12 };
        (s, u)
    }

    /// The pointer to the number that a bitfield is in, where no struct is.
    fn unit(&self, p: &Place) -> String {
        let (Root::Ptr(x), [Step::Field(_, o)]) = (&p.root, &p.steps[..]) else {
            let what = "a bitfield further in than a pointer that strays";
            self.faults.borrow_mut().insert(what.into());
            return self.place(p);
        };
        format!(
            "{}.{}({})",
            self.base(p, x),
            self.ty(&p.ty),
            bytes(*o as i32)
        )
    }

    /// Sets a place to `x`.
    fn store(&self, p: &Place, x: &X) -> String {
        let named = || {
            let named = self.valued(self.kind_at(p).as_ref(), x);
            named.unwrap_or_else(|| self.val(x))
        };
        if matches!(self.p.way(self.w, p), Way::Any | Way::Rom) && p.bits.is_none() {
            return format!("{}.store({}, g);", self.pointer(p), named());
        }
        if let Some((_, lo, n)) = &p.bits
            && self.p.strays(self.w, p)
        {
            if self.p.use_of(self.w, x).holds {
                let what = "a bitfield off its alignment is set to what a call gives";
                self.faults.borrow_mut().insert(what.into());
            }
            let (to, t) = (self.unit(p), self.ty(&p.ty));
            let all = format!("with_bits({to}.load(g), {lo}, {n}, {})", named());
            return format!("{to}.store({all} as {t}, g);");
        }
        let l = self.place(p);
        match &p.bits {
            Some((n, ..)) => {
                let way = self.p.way(self.w, p);
                if way == Way::Any || way != Way::Own && self.busy(p) {
                    let what = "a bitfield is set in a copy of what it is in";
                    self.faults.borrow_mut().insert(what.into());
                }
                let head = l.rsplit_once('.').map_or(&l[..], |x| x.0);
                format!("{head}.set_{n}({});", named())
            }
            None => match self.compound(&K::Read(Box::new(p.clone())), x) {
                Some(s) => format!("{l} {s};"),
                None => format!("{l} = {};", named()),
            },
        }
    }

    /// A place's address: of an array's first element, or of it all.
    fn addr(&self, p: &Place) -> String {
        let s = self.pointer(p);
        match p.ty {
            // `ptr!(*x.half)`, a part, is looked through by an index.
            Ty::Array(..) if s.starts_with("ptr!(") => {
                let s = s.strip_suffix(')').unwrap().replacen("ptr!(*", "ptr!(", 1);
                s + "[0])"
            }
            // A table has its first's too.
            Ty::Array(..) => s.trim_end_matches(".ptr()").to_string() + ".first()",
            _ => s,
        }
    }

    /// What the facts say of `at` besides a name for it: one nobody is sure
    /// of, beside the line, and what it is for, above the function.
    fn remark(&self, at: &Thing, called: &str) {
        if let Some(n) = self.w.facts.maybe(at) {
            self.notes.borrow_mut().insert(format!("{called}: {n}?"));
        }
        // A function says it over its own head.
        if !matches!(at, Thing::Func(_)) {
            self.remark_about(at, called);
        }
    }

    fn remark_about(&self, at: &Thing, called: &str) {
        if let Some(a) = self.w.facts.about(at) {
            let field = matches!(
                at,
                Thing::Spot(Spot::Field(..) | Spot::Bits(..) | Spot::Member(..))
            );
            let name = self.w.facts.name(at).filter(|_| !field);
            let called = name.unwrap_or(called);
            self.uses
                .borrow_mut()
                .insert(format!("{called}: {}", a.replace('\n', " ")));
        }
    }

    fn func(&self, k: u32) -> String {
        let n = func_name(self.w, k);
        self.remark(&Thing::Func(k & !1), &n);
        self.word(n, || Thing::Func(k & !1).to_string())
    }

    fn type_name(&self, n: &str) -> String {
        let at = Thing::Type(n.to_string());
        let old = self.w.map.typed.marker(n).unwrap_or("Unknown");
        self.remark(&at, old);
        let n = struct_name(self.w, n);
        self.word_in(true, n, || at.to_string())
    }

    fn var(&self, v: Var) -> String {
        self.word(self.vars[v].clone(), || format!("variable {v}"))
    }
    fn obj(&self, i: usize) -> String {
        self.word(self.objs[i].clone(), || format!("stack object {i}"))
    }

    /// What is at the address `c`, which the line has as the number `n`: a
    /// name for it is a remark, since no type says how far it goes or what
    /// is so far into it.
    fn remark_at(&self, c: u32, n: &str) {
        let Some(a) = self.w.global_at(c) else {
            return;
        };
        let at = Thing::Spot(Spot::Global(c));
        let name = if a == c {
            self.remark(&at, n);
            let typed = || self.w.datum(c).map(|_| global_name(self.w, c));
            self.w.facts.name(&at).map(String::from).or_else(typed)
        } else {
            Some(format!("{} + {:#x}", global_name(self.w, a), c - a))
        };
        self.globals.borrow_mut().insert(a);
        if let Some(name) = name {
            self.notes.borrow_mut().insert(format!("{n}: {name}"));
        }
    }

    fn global(&self, a: u32) -> String {
        let n = global_name(self.w, a);
        let at = Thing::Spot(Spot::Global(a));
        self.globals.borrow_mut().insert(a);
        self.remark(&at, &n);
        self.word(n, || at.to_string())
    }

    fn index(&self, x: &X) -> String {
        match x.k {
            K::Int(c) => format!("{}", c as i32),
            _ => self.x(x, 0),
        }
    }

    /// A device's register, where all of `p` is one.
    fn register(&self, p: &Place) -> Option<String> {
        let (Root::Raw(x), [Step::Off(o)]) = (&p.root, &p.steps[..]) else {
            return None;
        };
        let K::Int(c) = x.k else { return None };
        let a = c.wrapping_add_signed(*o);
        let (n, None) = io_regs::at(a, self.w.size(&p.ty))? else {
            return None;
        };
        let signed = matches!(p.ty, Ty::I8 | Ty::I16 | Ty::I32);
        let n = self.word(io_regs::ident(n), || format!("the register {a:#010x}"));
        Some(match signed {
            true => format!("{n}.cast::<{}>()", self.ty(&p.ty)),
            false => n,
        })
    }

    /// So far off something nobody has described: a pointer, or without a
    /// last [`Step::Off`] a number.
    fn raw(&self, p: &Place) -> String {
        let Root::Raw(x) = &p.root else {
            unreachable!("only what nobody has described");
        };
        if let Some(r) = self.register(p) {
            return r;
        }
        let mut s = match &x.k {
            K::Int(c) => {
                let n = format!("{c:#010x}");
                self.remark_at(*c, &n);
                format!("at({n})")
            }
            K::Addr(g) if g.steps.is_empty() && matches!(g.root, Root::Global(_)) => {
                self.pointer(g)
            }
            // So many bytes on from a number or any pointer.
            K::Cast(y) if !p.steps.is_empty() && matches!(x.t, T::Ptr(_)) => match y.t {
                T::Ptr(_) | T::U32 | T::I32 => self.x(y, 12),
                _ => self.x(&num(y), 12),
            },
            _ => self.x(x, 12),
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

    /// The pointer to a place.
    fn pointer(&self, p: &Place) -> String {
        self.remark_fields(p);
        match &p.root {
            Root::Raw(_) => self.raw(p),
            _ => match self.under(p) {
                Some(under) => self.up_to(p, p.steps.len(), &under),
                None => self.astray(p),
            },
        }
    }

    /// The pointer to a place's first `n` steps.
    fn up_to(&self, p: &Place, n: usize, under: &[Ty]) -> String {
        let mut s = match &p.root {
            Root::Global(a) => self.global(*a),
            Root::Ptr(x) => self.base(p, x),
            Root::Local(i) => self.obj(*i),
            Root::Raw(_) => unreachable!("raw"),
        };
        let first = hops(p, under);
        if first == 1
            && let Some(Step::Idx(x, _) | Step::At(x, _)) = p.steps.first()
        {
            let _ = write!(s, ".add({})", self.index(x));
        }
        if n == first {
            return match self.p.way(self.w, p) {
                Way::Rom if n == 0 => s + ".ptr()",
                _ => s,
            };
        }
        if s.contains(|c: char| !c.is_alphanumeric() && c != '_') {
            s = format!("({s})");
        }
        let star = if self.in_part(p, n, under) { "*" } else { "" };
        format!("ptr!({star}{s}{})", self.path(p, first, n))
    }

    /// A place's steps from one to another, as Rust has them.
    fn path(&self, p: &Place, from: usize, to: usize) -> String {
        let mut s = String::new();
        for t in &p.steps[from..to] {
            let _ = match t {
                Step::Field(f, _) if f.is_empty() => match &p.bits {
                    Some((b, ..)) => write!(s, ".{}", safe(b)),
                    None => Ok(()),
                },
                Step::Field(f, _) => write!(s, ".{f}"),
                Step::Idx(x, _) => write!(s, "[{}]", self.index(x)),
                Step::Off(_) | Step::At(..) => Ok(()),
            };
        }
        s
    }

    fn astray(&self, p: &Place) -> String {
        let s = format!("{}{}", self.ty(&p.ty), self.path(p, 0, p.steps.len()));
        let what = format!("{s} isn't the place the tree has");
        self.faults.borrow_mut().insert(what);
        s
    }

    /// Whether finding a place takes the console for itself, so that it can't
    /// be borrowed for what is there.
    fn busy(&self, p: &Place) -> bool {
        let mut busy = false;
        walk_place(p, &mut |x| busy |= self.p.use_of(self.w, x).holds);
        busy
    }

    /// A place as Rust has one.
    fn place(&self, p: &Place) -> String {
        self.remark_fields(p);
        let way = self.p.way(self.w, p);
        if let Root::Raw(_) = p.root {
            return match self.busy(p) {
                true => format!("{}.load(g)", self.raw(p)),
                false => format!("g[{}]", self.raw(p)),
            };
        }
        let Some(under) = self.under(p) else {
            return self.astray(p);
        };
        let all = p.steps.len();
        let (s, done) = match (way, &p.root) {
            (Way::Own, Root::Local(i)) => (self.obj(*i), 0),
            (Way::Rom, Root::Global(a)) => {
                let star = if all == 0 { "*" } else { "" };
                (format!("{star}{}", self.global(*a)), 0)
            }
            _ => {
                let first = hops(p, &under);
                match way == Way::Any || self.busy(p) {
                    // No more than is asked for: the pointer goes all the
                    // way, but that bits are asked of what they are in.
                    true => {
                        let upto = (all - p.bits.is_some() as usize).max(first);
                        (format!("{}.load(g)", self.up_to(p, upto, &under)), upto)
                    }
                    false => (format!("g[{}]", self.up_to(p, first, &under)), first),
                }
            }
        };
        let star = match self.in_part(p, all, &under) && done < all {
            true => "*",
            false => "",
        };
        format!("{star}{s}{}", self.path(p, done, all))
    }

    /// The pointer a place starts from, as one to what its first step is
    /// counted in.
    fn base(&self, p: &Place, x: &X) -> String {
        let to = |t: &T| match t {
            T::Ptr(t) => self.ty(t),
            _ => "_".into(),
        };
        // Nothing after it says what it points at.
        let s = match &x.k {
            K::Cast(y) if matches!(y.t, T::Ptr(_)) => {
                format!("{}.cast::<{}>()", self.x(y, 12), to(&x.t))
            }
            K::Cast(y) => format!("Ptr::<{}>::at({})", to(&x.t), self.x(&num(y), 0)),
            K::Int(c) => {
                self.remark_at(*c, &format!("{c:#x}"));
                format!("Ptr::<{}>::at({c:#x})", to(&x.t))
            }
            _ => self.x(x, 12),
        };
        match (&x.t, p.steps.first()) {
            // A pointer to an array's first, counted in whole arrays.
            (T::Ptr(t), Some(Step::At(_, n))) if self.w.size(t) != *n => {
                let of = counted(t, self.w.size(t), *n, &p.ty);
                format!("{s}.cast::<{}>()", self.ty(&of))
            }
            _ => s,
        }
    }

    /// What there is before each of a place's steps and after the last, by
    /// the types its names are declared with. `None` if that isn't where the
    /// tree has it: it would compile, and be another place.
    fn under(&self, p: &Place) -> Option<Vec<Ty>> {
        let size = |t: &Ty| self.w.size(t);
        let mut t = match &p.root {
            Root::Global(a) => self.w.datum(*a).filter(|d| d.0 == *a)?.1,
            Root::Local(i) => self.p.objs[*i].2.clone(),
            Root::Ptr(x) | Root::Raw(x) => match (&x.t, p.steps.first()) {
                (T::Ptr(t), Some(Step::At(_, n))) if size(t) != *n => {
                    let of = counted(t, size(t), *n, &p.ty);
                    (size(&of) == *n).then_some(of)?
                }
                (T::Ptr(t), _) => t.clone(),
                _ => return None,
            },
        };
        let mut out = vec![t.clone()];
        for (i, s) in p.steps.iter().enumerate() {
            let first = i == 0 && matches!(p.root, Root::Ptr(_));
            t = match (s, t) {
                (Step::Idx(_, n), Ty::Array(e, _)) if size(&e) == *n => *e,
                (Step::Idx(_, n) | Step::At(_, n), t) if first && size(&t) == *n => t,
                (Step::Field(f, _), Ty::Named(_)) if f.is_empty() => return Some(out),
                (Step::Field(f, o), Ty::Named(n)) => {
                    let (_, all) = self.w.map.typed.fields_of(&n)?;
                    let of = all.iter().find(|x| x.0 == f && x.1 == *o)?.2;
                    self.w.field(&n, *o, of)
                }
                _ => return None,
            };
            out.push(t.clone());
        }
        (size(&t) == size(&p.ty)).then_some(out)
    }

    /// Whether the last of a place's first `n` steps is to a field that shares
    /// its bytes: a `Part`.
    fn in_part(&self, p: &Place, n: usize, under: &[Ty]) -> bool {
        (p.bits.is_none() || n < p.steps.len())
            && n > 0
            && matches!(p.steps[n - 1], Step::Field(..))
            && matches!(under.get(n - 1), Some(Ty::Named(n)) if self.w.parts.contains(n))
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

    /// The function, from `pub fn` to its last brace.
    fn body(&self) -> String {
        let p = self.p;
        let me = p.key & !1;
        let mut s = String::new();
        let param = |n: usize| {
            self.remark(&Thing::Spot(Spot::Param(me, n)), &self.vars[n]);
            self.remark_given(&self.vars[n]);
            let m = if self.muts.contains(&n) { "mut " } else { "" };
            format!("{m}{}: {}", self.var(n), self.t(&p.vars[n].t))
        };
        let mut ps: Vec<String> = (0..p.nparams).map(param).collect();
        if !self.w.quiet.contains(&p.key) {
            ps.push("g: &mut Game".into());
        }
        if p.framed(self.w) {
            let _ = writeln!(s, "#[stack({:#x})]", p.frame);
        }
        let ret = (p.ret.as_ref()).map(|t| self.t(t));
        let ret = match self.stops() {
            true => Some(format!("Result<{}, Exit>", ret.unwrap_or("()".into()))),
            false => ret,
        };
        let ret = ret.map(|t| format!(" -> {t}"));
        let head = format!(
            "pub fn {}({}){} {{",
            self.func(p.key),
            ps.join(", "),
            ret.unwrap_or_default()
        );
        self.line(&mut s, 0, &head, None);
        for (i, o) in p.objs.iter().enumerate() {
            let (n, t) = (self.obj(i), self.ty(&o.2));
            let at = o.1.unsigned_abs();
            self.remark(&Thing::Spot(Spot::Stack(me, at)), &n);
            self.remark_given(&n);
            self.notes.borrow_mut().insert(format!("stack.{at:#x}"));
            let t = match p.lent.contains(&i) {
                true => format!(
                    "let {n}: Ptr<{t}> = g.local({});",
                    bytes((p.frame - at) as i32)
                ),
                false => format!("let mut {n}: {t} = uninit();"),
            };
            self.line(&mut s, 1, &t, None);
        }
        self.list(&p.body, 1, None, &mut s);
        let over = matches!(p.body.last(), Some(S::Return(_) | S::Stop));
        if self.stops() && p.ret.is_none() && !over {
            self.line(&mut s, 1, "Ok(())", None);
        }
        s.push_str("}\n");
        s
    }

    /// Whether a statement is the function's very last.
    fn last(&self, s: &S) -> bool {
        self.p.body.last().is_some_and(|l| std::ptr::eq(l, s))
    }

    /// Whether the function may not come back.
    fn stops(&self) -> bool {
        self.w.stops.contains(&self.p.key)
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
            self.remark_given(&self.vars[*v]);
            for o in &self.p.vars[*v].origins {
                let at = Thing::Spot(Spot::Local(self.p.key & !1, *o));
                self.remark_about(&at, &self.vars[*v]);
            }
            format!("let {m}{}: {}", self.var(*v), self.t(&self.p.vars[*v].t))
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
                    Some(s) => format!("{} {s};", self.var(*v)),
                    None => {
                        let named = self.valued(self.kinds[*v].as_ref(), x);
                        let x = named.unwrap_or_else(|| self.val(x));
                        format!("{} = {x};", self.var(*v))
                    }
                };
                self.line(out, d, &t, None);
            }
            S::Store(p, x) => self.line(out, d, &self.store(p, x), None),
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
                self.remark_given(&self.vars[*v]);
                let t = format!("{}for {} in {a}..{b} {{", label(l), self.var(*v));
                self.line(out, d, &t, Some(*v));
                self.list(s, d + 1, Some(*l), out);
                self.line(out, d, "}", None);
            }
            S::Match(x, c, e) => {
                // Names are of one type: where theirs holds all of `x`, `x` is
                // looked at as that, and elsewhere they can't stand.
                let holds = |t: &T| *t == x.t || t.bits() > x.t.bits() && !x.t.signed();
                let kind = self.kind(x);
                let named = |c: &u32| kind.as_ref()?.t(self.w, *c);
                let t = (c.iter().flat_map(|c| &c.0)).find_map(named);
                let t = t.filter(holds).unwrap_or(x.t.clone());
                let on = match t == x.t {
                    true => self.x(x, 0),
                    false => self.cast(x, &t),
                };
                self.line(out, d, &format!("match {on} {{"), None);
                for (k, a) in c {
                    let one = |k: &u32| {
                        // No cast in a pattern.
                        let own = named(k).is_some_and(|own| own == t);
                        let kind = kind.as_ref().filter(|_| own);
                        let named = kind.and_then(|n| self.value(n, *k, &t));
                        named.unwrap_or_else(|| self.int(*k, &t, false))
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
            S::Return(None) if self.last(s) => {
                if self.stops() {
                    self.line(out, d, "Ok(())", None);
                }
            }
            S::Return(None) if self.stops() => self.line(out, d, "return Ok(());", None),
            S::Return(None) => self.line(out, d, "return;", None),
            S::Return(Some(call)) => {
                let named = self.valued(self.kind_of_ret(self.p.key).as_ref(), call);
                let mut x = named.unwrap_or_else(|| self.val(call));
                if self.stops() {
                    // A call's own.
                    let own = x
                        .strip_suffix('?')
                        .filter(|_| matches!(call.k, K::Call(..)));
                    x = own.map_or(format!("Ok({x})"), String::from);
                }
                // At the very end it is the function's value.
                let t = if self.last(s) {
                    x
                } else {
                    format!("return {x};")
                };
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
        // Its place must be the same twice, and what is there the same when
        // `y` is made: no call in either.
        let mut calls = false;
        if let K::Read(p) = at {
            walk_place(p, &mut |x| calls |= matches!(x.k, K::Call(..)));
            walk(b, &mut |x| calls |= matches!(x.k, K::Call(..)));
        }
        if calls || matches!(o, Bin::Shl | Bin::Shr | Bin::Sar) && !below(b, x.t.bits()) {
            return None;
        }
        if matches!(o, Bin::SDiv | Bin::UDiv | Bin::SRem | Bin::URem) && !divides(b) {
            return None;
        }
        let b = match b.k {
            K::Int(c) if !matches!(o, Bin::Add | Bin::Sub) => {
                let bits = matches!(o, Bin::And | Bin::Or | Bin::Xor);
                self.int(c, &b.t, bits)
            }
            _ => self.val(b),
        };
        Some(format!("{s} {b}"))
    }
}

/// How many of a place's first steps are further along what its pointer is
/// in, not into what is there: one or none.
fn hops(p: &Place, under: &[Ty]) -> usize {
    match (&p.root, p.steps.first()) {
        (_, Some(Step::At(..))) => 1,
        (Root::Ptr(_), Some(Step::Idx(..))) if !matches!(under[0], Ty::Array(..)) => 1,
        _ => 0,
    }
}

/// What a pointer to `t`s goes `n` bytes at a time in: rows of them, or
/// smaller things of its own.
fn counted(t: &Ty, size: u32, n: u32, there: &Ty) -> Ty {
    match n / size.max(1) {
        0 => there.clone(),
        k => Ty::Array(Box::new(t.clone()), k),
    }
}

/// Whether a cast to `to` would be read as the type of the numbers in `x`,
/// which alone say none, and make them others.
fn misread(x: &X, to: &T) -> bool {
    fn untyped(x: &X) -> bool {
        match &x.k {
            K::Int(_) => true,
            K::Not(a) | K::Neg(a) => untyped(a),
            K::Bin(Bin::Shl | Bin::Shr | Bin::Sar | Bin::Ror, a, _) => untyped(a),
            K::Bin(_, a, b) | K::If(_, a, b) => untyped(a) && untyped(b),
            _ => false,
        }
    }
    match x.k {
        K::Int(c) => {
            let c = x.t.wrap(c);
            x.t.signed() && !to.signed() && (c as i32) < 0 || to.wrap(c) != c
        }
        _ => untyped(x),
    }
}

/// Whether a shift by `x` is sure to be one of fewer than `n` bits.
fn below(x: &X, n: u8) -> bool {
    let n = n as u32;
    match &x.k {
        K::Int(c) => *c < n,
        K::Cast(y) => below(y, n as u8),
        K::Bin(Bin::And, a, b) => below(a, n as u8) || below(b, n as u8),
        K::Bin(Bin::URem, _, b) => matches!(b.k, K::Int(c) if (1..=n).contains(&c)),
        _ => false,
    }
}
/// Whether Rust's own `/` by `x` is the ARM's.
fn divides(x: &X) -> bool {
    matches!(x.k, K::Int(c) if c != 0 && c != !0)
}

/// A number as the word it is.
fn num(x: &X) -> X {
    crate::expr::to(x.clone(), &T::U32)
}

/// The variables, in the order of their `let`s.
pub(crate) fn declared(s: &[S], out: &mut Vec<Var>) {
    for s in s {
        match s {
            S::Let(v, _) | S::Decl(v) => out.push(*v),
            S::For(_, v, _, _, a) => {
                out.push(*v);
                declared(a, out);
            }
            S::If(_, a, b) => {
                declared(a, out);
                declared(b, out);
            }
            S::Loop(_, a) | S::While(_, _, a) | S::Block(_, a) => declared(a, out),
            S::Match(_, c, d) => {
                c.iter().for_each(|c| declared(&c.1, out));
                declared(d, out);
            }
            _ => {}
        }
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

/// A function's text.
pub struct Text {
    pub text: String,
    /// What the things it uses are for, a line each. Many functions use the
    /// same things: whoever shows several says it once.
    pub uses: BTreeSet<String>,
    /// The globals it names.
    pub globals: BTreeSet<u32>,
    /// Where it reads as another program than the tree: a name for two
    /// things, a place that is elsewhere. There should be none.
    pub faults: BTreeSet<String>,
}

pub fn rust(w: &Game, f: &Fun, p: &Prog) -> Text {
    let r = Printer::new(w, f, p);
    let me = p.key & !1;
    let s = r.body();
    // What is known of it, on top.
    let mut top = String::new();
    let module = Thing::Module(me);
    if let Some(m) = w.facts.name(&module) {
        let _ = writeln!(top, "// in {m}");
    } else if let Some(m) = w.facts.maybe(&module) {
        let _ = writeln!(top, "// in {m}?");
    }
    for l in w.facts.about(&Thing::Func(me)).unwrap_or("").lines() {
        let _ = writeln!(top, "/// {l}");
    }
    if let Some(l) = w.sigs.get(&p.key).and_then(crate::odd::line) {
        let _ = writeln!(top, "{l}");
    }
    Text {
        text: top + &s,
        uses: r.uses.take(),
        globals: r.globals.take(),
        faults: r.faults.take(),
    }
}
