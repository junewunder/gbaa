//! Facts that were read but are about nothing: a tenth argument, a local no
//! instruction makes, a call that isn't one. Nobody would see them in the
//! print, so whoever wrote them is told.

use crate::facts::{Func, Spot, Thing};
use crate::game::Game;
use crate::value::{Fun, Op, To};
use std::collections::BTreeSet;

/// Each such fact, and why, once the game has settled.
pub fn astray(g: &Game) -> Vec<String> {
    let mut out = BTreeSet::new();
    let types = (g.facts.types()).filter_map(|(s, t)| t.by.written().then_some(s));
    let named = g.facts.names().map(|n| n.0).chain(g.facts.abouts());
    for s in types {
        if let Some(why) = spot(g, s) {
            out.insert(format!("{s}: {why}"));
        }
        if let Spot::Returns(f) = s
            && let Some(k) = key(g, *f)
            && g.sigs[&k].ret == 0
            && g.returns(k).is_some_and(|t| !t.is_void())
        {
            out.insert(format!("{s}: the code returns nothing"));
        }
    }
    for t in named {
        let why = match t {
            Thing::Func(f) | Thing::Module(f) => func(g, *f),
            Thing::Spot(s) => spot(g, s),
            Thing::Type(_) | Thing::Value(..) => None,
        };
        if let Some(why) = why {
            out.insert(format!("{t}: {why}"));
        }
    }
    for f in g.facts.counted() {
        if let Some(why) = func(g, f) {
            out.insert(format!("function 0x{f:08x} takes: {why}"));
        }
    }
    let calls = (g.values.values().flatten())
        .flat_map(|f| f.at.iter().map(move |(v, at)| (f, *v, *at)))
        .filter(|(f, v, _)| matches!(f.ops[*v], Op::Call(To::Ptr(_), _)));
    let calls: BTreeSet<u32> = calls.map(|c| c.2).collect();
    for c in g.facts.calls() {
        if !calls.contains(&c) && !calls.contains(&(c + 2)) {
            out.insert(format!("call.0x{c:08x}: no call through a pointer there"));
        }
    }
    out.into_iter().collect()
}

fn key(g: &Game, f: Func) -> Option<u32> {
    [f | 1, f].into_iter().find(|k| g.sigs.contains_key(k))
}

fn func(g: &Game, f: Func) -> Option<String> {
    // A name given to code nobody calls is a name all the same.
    let known = key(g, f).is_some() || g.map.functions.contains_key(&(f | 1));
    (!known && !g.map.functions.contains_key(&f)).then(|| "no function starts there".into())
}

/// Why there is no such thing in a function. Of one that isn't converted
/// nobody can tell.
fn spot(g: &Game, s: &Spot) -> Option<String> {
    let f = match s {
        Spot::Param(f, _) | Spot::Returns(f) | Spot::Case(f, ..) => *f,
        Spot::Local(f, _) | Spot::Stack(f, _) => *f,
        _ => return None,
    };
    if let Some(why) = func(g, f) {
        return Some(why);
    }
    let k = key(g, f)?;
    let values: Option<&Fun> = g.values.get(&k).and_then(|f| f.as_ref().ok());
    match s {
        Spot::Param(_, n) | Spot::Case(_, n, _) => {
            let takes = g.sigs[&k].params.len();
            (*n >= takes).then(|| format!("it takes {takes}, as far as the code shows"))
        }
        Spot::Local(_, o) => {
            let none = !values?.origin.contains_key(o);
            none.then(|| "no variable is made there".into())
        }
        Spot::Stack(_, o) => {
            let objs = &values?.objs;
            let none = objs.iter().all(|b| b.off != -(*o as i32));
            none.then(|| {
                let at = objs.iter().map(|b| format!(" {:#x}", -b.off));
                format!("none starts there; these do:{}", at.collect::<String>())
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lift::tests::settled;

    #[test]
    fn a_fact_about_nothing_is_told() {
        let of = |t: &str| {
            let t = t.replace("BY", r#"by = "agents", sure = 80, why = "w""#);
            astray(&settled(&t))
        };
        let get = "[function.0x08000024]\n";
        for t in [
            "[function.0x08000020]\nname = { is = \"x\", BY }",
            "[function.0x08000020]\nmodule = { is = \"x.c\", BY }",
            "[function.0x08000020]\nabout = { is = \"Waits.\", BY }",
            "[function.0x08000020]\ntakes = { is = 1, BY }",
            &format!("{get}param.9.type = {{ is = \"u8\", BY }}"),
            &format!("{get}param.9.name = {{ is = \"x\", BY }}"),
            &format!("{get}local.0x08000099-r4.name = {{ is = \"x\", BY }}"),
            &format!("{get}stack.0x8.type = {{ is = \"u8[8]\", BY }}"),
            &format!("{get}call.0x08000026.passes = {{ is = 1, BY }}"),
            "[function.0x0800000c]\nreturns = { is = \"u32\", BY }",
        ] {
            assert_eq!(of(t).len(), 1, "{t}: {:?}", of(t));
        }
        let fine = format!(
            "{get}name = {{ is = \"get\", BY }}\nparam.1.type = {{ is = \"u32\", BY }}\n\
             returns = {{ is = \"u32\", BY }}\nlocal.0x08000024-r2.name = {{ is = \"x\", BY }}"
        );
        assert_eq!(of(&fine), Vec::<String>::new());
    }
}
