//! The types of numbers with names. A name is one constant wherever it is
//! used, and Rust gives a constant one type: the one most of what takes the
//! name's family has. Elsewhere it is printed with a cast.

use crate::facts::{Spot, Thing, Type};
use crate::game::Game;
use crate::tree::T;
use codegen::types::Ty;
use std::collections::BTreeMap;

/// Each family's type: the names files' by name, the facts' as `enum E`.
#[derive(Debug, Default)]
pub struct Consts(BTreeMap<String, T>);

impl Consts {
    /// By what is said to take each family. What the rules find doesn't
    /// count, so that this never changes as they go.
    pub fn of(g: &Game) -> Consts {
        let mut votes: BTreeMap<String, Vec<T>> = BTreeMap::new();
        let mut vote = |f: &str, t: Option<&Ty>| {
            let t = t.and_then(T::of).filter(T::is_int);
            votes.entry(f.into()).or_default().extend(t);
        };
        let map = &g.map;
        let part = |t: &Ty| {
            let mut t = t.clone();
            while let Ty::Array(e, _) = t {
                t = *e;
            }
            t
        };
        for (family, v) in &map.values {
            vote(family, None);
            for (s, f) in &v.fields {
                let all = map.typed.fields_of(s).map(|s| s.1).unwrap_or_default();
                let it = all.iter().find(|x| x.0 == f && !x.3);
                vote(family, it.map(|x| part(x.2)).as_ref());
            }
            for (k, i) in v.args.iter().filter_map(|(n, i)| Some((g.find(n)?, *i))) {
                let t = g.param(k, i).and_then(|t| t.ty.clone());
                vote(family, Some(&t.unwrap_or(Ty::U32)));
            }
        }
        for (_, t) in g.facts.types() {
            let Some(t) = &t.is else { continue };
            if let Some(c) = enum_of(t) {
                vote(c, t.ty.as_ref().map(part).as_ref());
            }
        }
        let most = |f: String, all: Vec<T>| {
            let count = |t: &T| all.iter().filter(|x| *x == t).count();
            let order = [T::U32, T::U8, T::U16, T::I32, T::I16, T::I8];
            // Of those that hold every value of it.
            let holds = |t: &&T| values(g, &f).iter().all(|&(_, c)| t.wrap(c) == c);
            let best = (order.iter().filter(holds).rev())
                .max_by_key(|t| count(t))
                .unwrap_or(&T::U32);
            (f, best.clone())
        };
        Consts(votes.into_iter().map(|(f, v)| most(f, v)).collect())
    }

    /// A family's.
    pub fn of_family(&self, f: &str) -> T {
        self.0.get(f).cloned().unwrap_or(T::U32)
    }

    /// Every named number: its name, its type and itself.
    pub fn all(&self, g: &Game) -> BTreeMap<String, (T, u32)> {
        let each = |(f, t): (&String, &T)| {
            let named = values(g, f).into_iter();
            named.map(|(n, c)| (n, (t.clone(), c))).collect::<Vec<_>>()
        };
        self.0.iter().flat_map(each).collect()
    }
}

/// A family's names, and what each stands for.
fn values(g: &Game, f: &str) -> Vec<(String, u32)> {
    if f.starts_with("enum ") {
        let all = g.facts.names().filter_map(|(t, _)| match t {
            Thing::Value(e, c) if e == f => Some((g.facts.name(t)?.to_string(), *c)),
            _ => None,
        });
        return all.collect();
    }
    let all = g
        .map
        .values
        .get(f)
        .map(|v| &v.names[..])
        .unwrap_or_default();
    (all.iter())
        .filter(|(n, c)| {
            g.map
                .typed
                .value_of(n)
                .is_some_and(|v| (v.0, v.1) == (*c, f))
        })
        .cloned()
        .collect()
}

/// The names files' family that has this name.
pub fn family<'a>(g: &'a Game, name: &str) -> Option<&'a str> {
    Some(g.map.typed.value_of(name)?.1)
}

/// What takes a family by a fact.
pub fn an_enum<'a>(g: &'a Game, at: &Spot) -> Option<&'a str> {
    enum_of(g.facts.ty(at)?)
}

fn enum_of(t: &Type) -> Option<&str> {
    let c = t.c.split('[').next()?.trim();
    (c.starts_with("enum ") && !c.contains('*')).then_some(c)
}
