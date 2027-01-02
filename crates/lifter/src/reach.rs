//! How a printed function gets at memory, and which are handed the console
//! for it. A program's own structs and globals are in its work RAM, where
//! the print has references to them; a bare address may be a device's
//! register, which only loads and stores reach; the cartridge never changes,
//! so what is known to be there needs no console.
//!
//! Rust lets go of the console before it changes anything in it. What a
//! store's place reads on the way is therefore a variable ([`apart`]).

use crate::game::Game;
use crate::shape::{change, stores, walk, walk_all, walk_place};
use crate::tree::{Callee, K, Local, Place, Prog, Root, S, Step, T, Var, X};
use crate::value::{Bin, Op, To};
use crate::whole::align;
use codegen::types::Ty;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// Where a place is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// A local of the function's own.
    Own,
    /// A table in the cartridge.
    Rom,
    /// Work RAM, or wherever else a program keeps its structs.
    Ram,
    /// Anywhere.
    Any,
}

/// What making a value does with the console.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Use {
    pub reads: bool,
    /// Calls, or loads from what may be a device.
    pub holds: bool,
}

impl Use {
    pub fn any(self) -> bool {
        self.reads || self.holds
    }
}

fn ram(a: u32) -> bool {
    matches!(a >> 24, 2 | 3)
}

/// Whether an address is in the cartridge.
pub fn rom(a: u32) -> bool {
    (8..0xe).contains(&(a >> 24))
}

/// Whether an address is in RAM: C keeps to the object it starts from.
fn in_ram(x: &X) -> bool {
    let named = |t: &Ty| {
        let mut t = t;
        while let Ty::Array(e, _) = t {
            t = e;
        }
        matches!(t, Ty::Named(_))
    };
    match &x.k {
        K::Int(a) => ram(*a),
        K::Addr(p) => match &p.root {
            Root::Global(a) => ram(*a),
            Root::Local(_) => true,
            Root::Ptr(x) | Root::Raw(x) => in_ram(x),
        },
        K::Cast(y) if in_ram(y) => true,
        _ => matches!(&x.t, T::Ptr(t) if named(t)),
    }
}

/// A power of two that a number is a multiple of: no more than 4.
fn even(n: u32) -> u32 {
    1 << n.trailing_zeros().min(2)
}

impl Prog {
    /// What the address of a place is surely a multiple of: as its type says,
    /// or where none does, as its steps in bytes do.
    fn sure(&self, g: &Game, p: &Place) -> u32 {
        match &p.root {
            Root::Raw(x) => self.along(p, self.sure_at(g, x)),
            Root::Ptr(x) => align(g, &p.ty).min(self.along(p, self.stepped(x))),
            Root::Global(a) if p.steps.is_empty() => even(*a),
            // The stack is a whole number of words.
            Root::Local(i) if p.steps.is_empty() => even(self.objs[*i].1 as u32),
            _ => align(g, &p.ty),
        }
    }

    fn sure_at(&self, g: &Game, x: &X) -> u32 {
        match (&x.k, &x.t) {
            (K::Int(a), _) => even(*a),
            (K::Addr(p), _) => self.sure(g, p),
            (K::Cast(x), _) => self.sure_at(g, x),
            (_, T::Ptr(t)) => align(g, t).min(self.stepped(x)),
            _ => 1,
        }
    }

    /// Whether a place is in what a pointer that is stepped along in parts
    /// of it points at.
    pub fn strays(&self, g: &Game, p: &Place) -> bool {
        let Root::Ptr(x) = &p.root else { return false };
        matches!(&x.t, T::Ptr(t) if self.stepped(x) < align(g, t))
    }

    pub fn way(&self, g: &Game, p: &Place) -> Way {
        match &p.root {
            Root::Local(i) if self.lent.contains(i) => Way::Ram,
            Root::Local(_) => Way::Own,
            Root::Global(a) if ram(*a) => Way::Ram,
            Root::Global(a) if rom(*a) => Way::Rom,
            Root::Global(_) => Way::Any,
            // Off its alignment it is as the CPU has it, which no reference is.
            Root::Raw(_) if self.sure(g, p) < align(g, &p.ty) => Way::Any,
            Root::Ptr(_) if self.strays(g, p) => Way::Any,
            Root::Ptr(x) | Root::Raw(x) if in_ram(x) => Way::Ram,
            Root::Ptr(_) | Root::Raw(_) => Way::Any,
        }
    }

    fn note(&self, g: &Game, x: &X, u: &mut Use) {
        match &x.k {
            K::Read(p) => match self.way(g, p) {
                Way::Own | Way::Rom => {}
                Way::Ram => u.reads = true,
                Way::Any => u.holds = true,
            },
            K::Call(c, ..) => u.holds |= hands(g, c),
            _ => {}
        }
    }

    /// What making `x` does with the console.
    pub fn use_of(&self, g: &Game, x: &X) -> Use {
        let mut u = Use::default();
        walk(x, &mut |x| self.note(g, x, &mut u));
        u
    }

    /// Whether it has anything to do with the console.
    pub fn takes(&self, g: &Game) -> bool {
        let mut any = !self.lent.is_empty();
        stores(&self.body, &mut |p| any |= self.way(g, p) != Way::Own);
        let mut u = Use::default();
        walk_all(&self.body, &mut |x| self.note(g, x, &mut u));
        any || u.any()
    }

    /// Whether its stack matters to anyone: it has locals there for others,
    /// or calls what may.
    pub fn framed(&self, g: &Game) -> bool {
        let mut any = !self.lent.is_empty();
        walk_all(&self.body, &mut |x| {
            any |= matches!(&x.k, K::Call(c, ..) if hands(g, c));
        });
        self.frame > 0 && any
    }
}

impl Prog {
    /// What a number is surely a multiple of, or a pointer by the steps taken
    /// along it: that it starts where its type says is the program's word.
    fn stepped(&self, x: &X) -> u32 {
        let of = |x: &X| self.stepped(x);
        // A truth value is a number too: 0 or 1.
        let plain = if matches!(x.t, T::Ptr(_)) { 4 } else { 1 };
        match &x.k {
            K::Int(c) => even(*c),
            K::Var(v) => self.even.get(*v).copied().unwrap_or(plain),
            K::Addr(p) => {
                let from = match &p.root {
                    Root::Raw(b) | Root::Ptr(b) => of(b),
                    Root::Global(a) => even(*a),
                    Root::Local(i) => even(self.objs[*i].1 as u32),
                };
                self.along(p, from)
            }
            K::Cast(y) if !x.t.is_int() && matches!(y.k, K::Read(_) | K::Call(..)) => plain,
            K::Cast(y) => of(y),
            K::Bin(Bin::Add | Bin::Sub, a, b) => of(a).min(of(b)),
            K::Bin(Bin::Mul, a, b) => (of(a) * of(b)).min(4),
            K::Bin(Bin::Shl, a, b) => match b.k {
                K::Int(n) => (of(a) << n.min(2)).min(4),
                _ => of(a),
            },
            K::If(_, a, b) => of(a).min(of(b)),
            _ => plain,
        }
    }

    /// The same of a place, `from` being that of what it starts from.
    fn along(&self, p: &Place, from: u32) -> u32 {
        let steps = p.steps.iter().map(|s| match s {
            Step::Field(_, o) => even(*o),
            Step::Off(o) => even(*o as u32),
            Step::Idx(x, n) | Step::At(x, n) => (self.stepped(x) * even(*n)).min(4),
        });
        steps.fold(from, u32::min)
    }
}

/// Finds [`Prog::even`].
pub fn evens(p: &mut Prog) {
    fn sets(s: &[S], f: &mut dyn FnMut(Var, Option<&X>)) {
        for s in s {
            match s {
                S::Let(v, x) | S::Set(v, x) => f(*v, Some(x)),
                S::If(_, a, b) => {
                    sets(a, f);
                    sets(b, f);
                }
                S::For(_, v, _, _, a) => {
                    f(*v, None);
                    sets(a, f);
                }
                S::Loop(_, a) | S::Block(_, a) | S::While(_, _, a) => sets(a, f),
                S::Match(_, c, d) => {
                    c.iter().for_each(|c| sets(&c.1, f));
                    sets(d, f);
                }
                _ => {}
            }
        }
    }
    let first = |l: &Local| match l.param.is_some() && !matches!(l.t, T::Ptr(_)) {
        true => 1,
        false => 4,
    };
    p.even = p.vars.iter().map(first).collect();
    loop {
        let mut next = p.even.clone();
        sets(&p.body, &mut |v, x| {
            next[v] = next[v].min(x.map_or(1, |x| p.stepped(x)));
        });
        if std::mem::replace(&mut p.even, next.clone()) == next {
            return;
        }
    }
}

/// Whether a call hands the console on.
pub fn hands(g: &Game, c: &Callee) -> bool {
    !matches!(c, Callee::Fn(k) if g.quiet.contains(k))
}

/// Which of a function's `n` locals are on the game's stack: all of them if
/// the address of one goes somewhere. Whoever has it may reach the next.
pub fn lent(body: &[S], n: usize) -> BTreeSet<usize> {
    let mut any = false;
    walk_all(body, &mut |x| {
        any |= matches!(&x.k, K::Addr(p) if matches!(p.root, Root::Local(_)));
    });
    if any {
        (0..n).collect()
    } else {
        BTreeSet::new()
    }
}

/// The functions in which time can pass: in a loop that waits, through a
/// pointer, in one that isn't converted, or in one they call.
fn stops(g: &Game) -> BTreeSet<u32> {
    let mut of: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut todo = vec![];
    for (&k, f) in &g.values {
        let Ok(f) = f else {
            todo.push(k);
            continue;
        };
        for e in f.live_blocks().flat_map(|b| &f.blocks[b].effs) {
            match &f.ops[*e] {
                Op::Call(To::Fn(c), _) if g.division(*c).is_some() => {}
                Op::Call(To::Fn(c), _) => of.entry(*c).or_default().push(k),
                Op::Call(To::Ptr(_) | To::Wait(..), _) => todo.push(k),
                Op::Call(To::Swi(n), _) if takes_time(*n) => todo.push(k),
                _ => {}
            }
        }
    }
    let mut out = BTreeSet::new();
    while let Some(k) = todo.pop() {
        if out.insert(k) {
            todo.extend(of.get(&k).into_iter().flatten());
        }
    }
    out
}

/// Whether a call may not come back.
pub fn may_stop(g: &Game, c: &Callee) -> bool {
    match c {
        Callee::Fn(k) => g.stops.contains(k) || !g.values.contains_key(k),
        Callee::Ptr(_) | Callee::Wait(..) => true,
        Callee::Bios(n) => takes_time(*n),
        Callee::Cpu(_) => false,
    }
}

/// Whether time passes in a BIOS function, or the program starts again:
/// resets, waits, copies and what unpacks.
pub fn takes_time(n: u8) -> bool {
    matches!(n, 0 | 2..=5 | 0xb | 0xc | 0x11 | 0x12 | 0x25..=0x27)
}

/// Finds who is handed the console and who may not come back.
pub fn faces(g: &mut Game) {
    g.stops = stops(g);
    quiet(g);
}

/// Hands the console to `ks`, which are made elsewhere, and to all who call
/// them.
pub fn hand(g: &mut Game, ks: &[u32]) {
    let had = g.quiet.len();
    g.quiet.retain(|k| !ks.contains(k));
    if g.quiet.len() < had {
        only_quiet(g);
    }
}

/// The functions that have nothing to do with the console, nor call one
/// that has.
fn quiet(g: &mut Game) {
    let table = |f: &crate::value::Fun, a| {
        let mut todo = vec![a];
        let mut any = false;
        while let Some(v) = todo.pop() {
            match f.ops[v] {
                Op::Const(c) => any |= rom(c),
                Op::Bin(_, a, b) => todo.extend([a, b]),
                _ => {}
            }
        }
        any
    };
    // What can't be by its values is most of them.
    let may = |f: &crate::value::Fun| {
        f.live_blocks()
            .flat_map(|b| &f.blocks[b].effs)
            .all(|&e| match &f.ops[e] {
                Op::Load(_, a) => table(f, *a) || matches!(f.ops[*a], Op::Sp(_)),
                Op::Store(_, a, _) => matches!(f.ops[*a], Op::Sp(_)),
                Op::Call(To::Fn(_), _) => true,
                _ => false,
            })
    };
    g.quiet = (g.values.par_iter())
        .filter(|(_, f)| f.as_ref().is_ok_and(may))
        .map(|(&k, _)| k)
        .collect();
    only_quiet(g);
}

/// Takes out those that call one that isn't quiet.
fn only_quiet(g: &mut Game) {
    loop {
        let gone: Vec<u32> = (g.quiet.par_iter().copied())
            .filter(|&k| crate::lift::lift(g, k).map_or(true, |l| l.tree.takes(g)))
            .collect();
        if gone.is_empty() {
            return;
        }
        gone.iter().for_each(|k| assert!(g.quiet.remove(k)));
    }
}

/// Gives a variable to what a store's place reads on the way, and to a new
/// value that Rust would make too late.
pub fn apart(g: &Game, p: &mut Prog) {
    let mut body = std::mem::take(&mut p.body);
    let mut made = vec![];
    list(g, p, &mut body, &mut made);
    p.body = body;
}

fn list(g: &Game, p: &mut Prog, s: &mut Vec<S>, made: &mut Vec<(X, Var)>) {
    for mut s1 in std::mem::take(s) {
        match &mut s1 {
            S::If(_, a, b) => {
                list(g, p, a, made);
                list(g, p, b, made);
            }
            S::Loop(_, a) | S::Block(_, a) | S::While(_, _, a) | S::For(.., a) => {
                list(g, p, a, made)
            }
            S::Match(_, c, d) => {
                c.iter_mut().for_each(|c| list(g, p, &mut c.1, made));
                list(g, p, d, made);
            }
            S::Store(at, x) => s.extend(store(g, p, at, x, made)),
            _ => {}
        }
        s.push(s1);
    }
}

/// What goes before a store.
fn store(g: &Game, p: &mut Prog, at: &mut Place, x: &mut X, made: &mut Vec<(X, Var)>) -> Vec<S> {
    let way = p.way(g, at);
    let mut on_way = Use::default();
    let mut own = false;
    walk_place(at, &mut |x| {
        let u = p.use_of(g, x);
        on_way.reads |= u.reads;
        on_way.holds |= u.holds;
        own |= matches!(&x.k, K::Read(q) if q.root == at.root);
    });
    let new = p.use_of(g, x);
    // Its place is found before its value is made where it is a method's
    // argument; the tree has it after.
    let late = way == Way::Any || at.bits.is_some();
    let split = match way {
        Way::Ram | Way::Rom => on_way.any(),
        Way::Own => own,
        Way::Any => false,
    };
    let crossed = new.holds && on_way.any() || on_way.holds && new.any();
    let first = crossed && (split || late) || at.bits.is_some() && new.any() && way == Way::Ram;
    let mut out = vec![];
    let old = at.clone();
    let mut name = |p: &mut Prog, x: &mut X| {
        let v = match made.iter().find(|m| m.0 == *x) {
            Some(m) => m.1,
            None => {
                p.vars.push(Local {
                    name: String::new(),
                    t: x.t.clone(),
                    param: None,
                    from: vec![],
                    origins: vec![],
                });
                made.push((x.clone(), p.vars.len() - 1));
                p.vars.len() - 1
            }
        };
        let t = x.t.clone();
        let whole = std::mem::replace(x, X { k: K::Var(v), t });
        out.push(S::Let(v, whole));
    };
    if first {
        name(p, x);
    }
    if !split {
        return out;
    }
    let busy = |p: &Prog, x: &X| {
        let mut own = false;
        walk(x, &mut |x| {
            own |= matches!(&x.k, K::Read(q) if q.root == old.root)
        });
        p.use_of(g, x).any() || way == Way::Own && own
    };
    if let Root::Ptr(x) | Root::Raw(x) = &mut at.root
        && busy(p, x)
    {
        name(p, x);
    }
    for s in &mut at.steps {
        if let Step::Idx(x, _) | Step::At(x, _) = s
            && busy(p, x)
        {
            name(p, x);
        }
    }
    // `a[i] += 1` is still that.
    let mut s = [S::Do(std::mem::replace(x, crate::tree::int(0)))];
    change(&mut s, &mut |x| swap(x, &old, at));
    let [S::Do(new)] = s else { unreachable!() };
    *x = new;
    out
}

fn swap(x: &mut X, old: &Place, new: &Place) {
    if let K::Read(p) = &mut x.k
        && **p == *old
    {
        **p = new.clone();
        return;
    }
    crate::shape::each_mut(x, &mut |x| swap(x, old, new));
}
