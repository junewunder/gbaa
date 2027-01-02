//! The statements and expressions of a program tree, and ways through them.
//! What makes a tree is in [`crate::tree`]; this file is apart because every
//! verdict rests on it ([`crate::view`]).

use crate::value::{Bin, Cpu, Rel, V, Wait};
use crate::word::T;
use codegen::types::Ty;

#[derive(Clone, Debug, PartialEq, Hash)]
pub struct X {
    pub k: K,
    pub t: T,
}

pub type Var = usize;

#[derive(Clone, Debug, PartialEq, Hash)]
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
    /// These words at once, of type [`T::Words`], and the `n`th of such.
    Many(Vec<X>),
    Nth(Box<X>, usize),
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub enum Callee {
    Fn(u32),
    Ptr(Box<X>),
    Bios(u8),
    Wait(Wait, u32),
    Cpu(Cpu),
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub enum Root {
    Global(u32),
    Ptr(Box<X>),
    /// A stack object.
    Local(usize),
    /// An address no type explains, as a number or a pointer: the last
    /// step is an [`Step::Off`].
    Raw(Box<X>),
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub enum Step {
    Field(String, u32),
    Idx(X, u32),
    /// Element `n` of what a pointer points at.
    At(X, u32),
    /// So many bytes on.
    Off(i32),
}

#[derive(Clone, Debug, PartialEq, Hash)]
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
#[derive(Clone, Copy, Debug, Default, Hash)]
#[allow(clippy::derived_hash_with_manual_eq)]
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

#[derive(Clone, Debug, PartialEq, Hash)]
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

/// An expression and those in it.
pub fn walk(x: &X, f: &mut dyn FnMut(&X)) {
    f(x);
    match &x.k {
        K::Int(_) | K::Unset | K::Func(_) | K::Var(_) => {}
        K::Read(p) | K::Addr(p) => walk_place(p, f),
        K::Not(a) | K::Neg(a) | K::LNot(a) | K::Cast(a) | K::Nth(a, _) => walk(a, f),
        K::Many(a) => a.iter().for_each(|a| walk(a, f)),
        K::Bin(_, a, b) | K::Rel(_, a, b) | K::And(a, b) | K::Or(a, b) => {
            walk(a, f);
            walk(b, f);
        }
        K::If(a, b, c) => {
            walk(a, f);
            walk(b, f);
            walk(c, f);
        }
        K::Call(c, a, _) => {
            if let Callee::Ptr(p) = c {
                walk(p, f);
            }
            a.iter().for_each(|a| walk(a, f));
        }
    }
}
pub fn walk_place(p: &Place, f: &mut dyn FnMut(&X)) {
    match &p.root {
        Root::Ptr(x) | Root::Raw(x) => walk(x, f),
        _ => {}
    }
    for s in &p.steps {
        if let Step::Idx(x, _) | Step::At(x, _) = s {
            walk(x, f);
        }
    }
}

/// Every expression in a list of statements.
pub fn walk_all(s: &[S], f: &mut dyn FnMut(&X)) {
    for s in s {
        match s {
            S::Let(_, x) | S::Set(_, x) | S::Do(x) => walk(x, f),
            S::Store(p, x) => {
                walk_place(p, f);
                walk(x, f);
            }
            S::If(c, a, b) => {
                walk(c, f);
                walk_all(a, f);
                walk_all(b, f);
            }
            S::Loop(_, a) | S::Block(_, a) => walk_all(a, f),
            S::While(_, c, a) => {
                walk(c, f);
                walk_all(a, f);
            }
            S::For(_, _, a, b, s) => {
                walk(a, f);
                walk(b, f);
                walk_all(s, f);
            }
            S::Match(x, c, d) => {
                walk(x, f);
                c.iter().for_each(|c| walk_all(&c.1, f));
                walk_all(d, f);
            }
            S::Return(Some(x)) => walk(x, f),
            _ => {}
        }
    }
}

/// Every place a list of statements writes.
pub fn stores(s: &[S], f: &mut dyn FnMut(&Place)) {
    for s in s {
        match s {
            S::Store(p, _) => f(p),
            S::If(_, a, b) => {
                stores(a, f);
                stores(b, f);
            }
            S::Loop(_, a) | S::Block(_, a) | S::While(_, _, a) | S::For(_, _, _, _, a) => {
                stores(a, f)
            }
            S::Match(_, c, d) => {
                c.iter().for_each(|c| stores(&c.1, f));
                stores(d, f);
            }
            _ => {}
        }
    }
}

/// Every place in a list of statements, always in the same order.
pub fn places(s: &[S], f: &mut dyn FnMut(&Place)) {
    stores(s, f);
    walk_all(s, &mut |x| {
        if let K::Read(p) | K::Addr(p) = &x.k {
            f(p);
        }
    });
}
