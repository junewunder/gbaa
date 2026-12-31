//! Types carried from function to function: what a typed parameter, global,
//! field or result says about whatever flows into it or out of it, to a
//! fixed point over the whole game.

use crate::tree::{Facts, Maker, T};
use crate::value::{Fun, Op, Term, To, V, W};
use crate::world::World;
use codegen::types::Ty;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum What {
    Param(u32, usize),
    Ret(u32),
    Global(u32),
    /// A word of a struct no one gave a pointer's type.
    Field(String, u32),
    /// The arguments of a call through a field or global.
    Slot(String),
    /// What a function returns, where an argument is this constant: an
    /// allocator by its size, a table of objects by its index.
    Case(u32, usize, u32),
}

/// A type as C writes it.
pub fn c_type(t: &Ty) -> Option<String> {
    Some(match t {
        Ty::U8 => "u8".into(),
        Ty::U16 => "u16".into(),
        Ty::U32 => "u32".into(),
        Ty::I8 => "s8".into(),
        Ty::I16 => "s16".into(),
        Ty::I32 => "s32".into(),
        Ty::Ptr(t) => format!("{} *", c_type(t)?),
        Ty::Named(n) => n.clone(),
        Ty::Array(..) | Ty::Bytes(_) => return None,
    })
}

struct Eye<'a> {
    w: &'a World,
    m: Maker<'a>,
    f: &'a Fun,
    out: Vec<(What, String)>,
}

impl Eye<'_> {
    fn untyped(&self, k: u32, n: usize) -> bool {
        self.m.param_ty(k, n).is_empty()
    }
    /// Whether a function's result is a pointer to no one says what.
    fn opaque(&self, k: u32) -> bool {
        let t = self.m.ret_ty(k);
        t.starts_with("void *")
            || self.w.sigs.get(&k).is_some_and(|s| !s.proto && s.ret == 1) && self.m.plain_ret(k)
    }
    fn case(&mut self, k: u32, args: &[V], t: &str) {
        for (i, &a) in args.iter().enumerate() {
            if let Some(c) = self.f.konst(a) {
                self.out.push((What::Case(k, i, c), t.to_string()));
            }
        }
    }
    /// `v` is a pointer to `t`: what that says of where it came from.
    fn want(&mut self, v: V, t: &str, d: u32) {
        match self.f.ops[v].clone() {
            Op::Param(n) if self.untyped(self.f.key, n) => self
                .out
                .push((What::Param(self.f.key, n), format!("{t} *"))),
            Op::Const(c)
                if self.m.datum(c).is_none() && crate::check::pointer(c) && c >> 24 != 4 =>
            {
                if self.w.sigs.contains_key(&c) {
                    return;
                }
                self.out.push((What::Global(c), t.to_string()))
            }
            Op::Call(To::Fn(k), args)
                if self.opaque(k) && args.iter().any(|&a| self.f.konst(a).is_some()) =>
            {
                self.case(k, &args, &format!("{t} *"))
            }
            Op::Call(To::Fn(k), _)
                if self.w.sigs.get(&k).is_some_and(|s| !s.proto && s.ret == 1)
                    && self.m.plain_ret(k) =>
            {
                self.out.push((What::Ret(k), format!("{t} *")))
            }
            Op::Load(W::W, a) => self.slot(a, &format!("{t} *")),
            Op::Phi(a) if d < 3 => {
                for x in a {
                    self.want(x.1, t, d + 1);
                }
            }
            _ => {}
        }
    }
    /// The word at address `a` is of type `t`.
    fn slot(&mut self, a: V, t: &str) {
        if let Some(c) = self.f.konst(a)
            && self.m.datum(c).is_none()
            && (0x0200_0000..0x0400_0000).contains(&c)
        {
            self.out.push((What::Global(c), t.to_string()));
        } else if let Some((n, o)) = self.m.word_field(a) {
            self.out.push((What::Field(n, o), t.to_string()));
        }
    }
}

fn look(w: &World, facts: &Facts, f: &Fun) -> Vec<(What, String)> {
    let mut e = Eye {
        w,
        m: Maker::new(w, f, facts, vec![]),
        f,
        out: vec![],
    };
    let live = f.live();
    let text = |t: Ty| {
        let t = match t {
            Ty::Array(e, _) => *e,
            t => t,
        };
        c_type(&t)
    };
    for v in (0..f.ops.len()).filter(|&v| live[v]) {
        match f.ops[v].clone() {
            Op::Call(To::Fn(k), args) => {
                if let Some(t) = facts.values.get(&(f.key, v))
                    && e.opaque(k)
                {
                    e.case(k, &args, t);
                }
                for (i, &a) in args.iter().enumerate() {
                    if e.untyped(k, i) {
                        if let Some(t) = e.m.points(a).and_then(text)
                            && w.sigs.get(&k).is_some_and(|s| i < s.params.len())
                        {
                            e.out.push((What::Param(k, i), format!("{t} *")));
                        }
                    } else if let T::Ptr(t) = e.m.param_t(k, i)
                        && let Some(t) = text(t)
                    {
                        e.want(a, &t, 0);
                    }
                }
            }
            Op::Call(To::Ptr(t), _) => {
                if let Some(&n) = facts.arity.get(&(f.key, v as u32))
                    && let Some(s) = e.m.slot(t)
                {
                    e.out.push((What::Slot(s), n.to_string()));
                }
            }
            Op::Store(W::W, a, x) => {
                if let Some(t) = e.m.points(x).and_then(text) {
                    e.slot(a, &format!("{t} *"));
                } else if let Some(p) = e.m.place(a, Some((W::W, None)))
                    && let Ty::Ptr(t) = p.ty
                    && let Some(t) = text(*t)
                {
                    e.want(x, &t, 0);
                }
            }
            _ => {}
        }
    }
    // A variable at a fixed address, always as wide.
    for v in (0..f.ops.len()).filter(|&v| live[v]) {
        let (wd, a) = match f.ops[v] {
            Op::Load(wd, a) | Op::Store(wd, a, _) => (wd, a),
            _ => continue,
        };
        if let Some(c) = f.konst(a)
            && (0x0200_0000..0x0400_0000).contains(&c)
            && e.m.datum(c).is_none()
        {
            e.out.push((
                What::Global(c),
                ["u8", "u16", "u32"][wd as usize].to_string(),
            ));
        }
    }
    // A parameter read only by its low byte or half is that wide.
    for v in (0..f.ops.len()).filter(|&v| live[v]) {
        let Op::Param(n) = f.ops[v] else { continue };
        if !e.untyped(f.key, n) {
            continue;
        }
        let mut ty: BTreeSet<&str> = BTreeSet::new();
        for u in (0..f.ops.len()).filter(|&u| live[u] && f.ops[u].uses().contains(&v)) {
            ty.insert(match f.ops[u] {
                Op::Bits {
                    lo: 0,
                    n: 8,
                    signed: false,
                    ..
                } => "u8",
                Op::Bits {
                    lo: 0,
                    n: 16,
                    signed: false,
                    ..
                } => "u16",
                Op::Bits {
                    lo: 0,
                    n: 8,
                    signed: true,
                    ..
                } => "s8",
                Op::Bits {
                    lo: 0,
                    n: 16,
                    signed: true,
                    ..
                } => "s16",
                _ => "",
            });
        }
        let ends = f
            .live_blocks()
            .any(|b| f.blocks[b].term.uses().contains(&v));
        if ty.len() == 1 && !ends && !ty.contains("") {
            e.out
                .push((What::Param(f.key, n), ty.first().unwrap().to_string()));
        }
    }
    if w.sigs[&f.key].ret == 1 && !w.sigs[&f.key].proto && e.m.plain_ret(f.key) {
        for b in f.live_blocks() {
            if let Term::Ret(r) = &f.blocks[b].term
                && let Some(&v) = r.first()
                && let Some(t) = e.m.points(v).and_then(text)
            {
                e.out.push((What::Ret(f.key), format!("{t} *")));
            }
        }
    }
    e.out
}

/// One round: what every function says, where they all agree.
pub fn round(w: &World, facts: &Facts, fs: &[Fun]) -> BTreeMap<What, String> {
    let all: Vec<(What, String)> = fs.par_iter().flat_map_iter(|f| look(w, facts, f)).collect();
    let mut by: BTreeMap<What, BTreeSet<String>> = BTreeMap::new();
    for (k, t) in all {
        by.entry(k).or_default().insert(t);
    }
    by.into_iter()
        .filter_map(|(k, t)| {
            // A pointer beats the width of an integer; two pointers are nobody's.
            if let What::Global(_) = k {
                let s: Vec<&String> = t
                    .iter()
                    .filter(|t| {
                        !t.ends_with('*')
                            && !matches!(t.as_str(), "u8" | "u16" | "u32" | "s8" | "s16" | "s32")
                    })
                    .collect();
                if s.len() == 1 {
                    return Some((k, s[0].clone()));
                }
            }
            let p: Vec<&String> = t.iter().filter(|t| t.ends_with('*')).collect();
            match (p.len(), t.len()) {
                (1, _) => Some((k, p[0].clone())),
                (0, 1) => Some((k, t.first().unwrap().clone())),
                _ => None,
            }
        })
        .collect()
}
