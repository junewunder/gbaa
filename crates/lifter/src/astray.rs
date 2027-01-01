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
    let types = (g.facts.types()).filter_map(|(s, t)| t.by.of_ours().then_some(s));
    let named = g.facts.names().map(|n| n.0).chain(g.facts.abouts());
    for s in types {
        if let Some(why) = spot(g, s) {
            out.insert(format!("{s}: {why}"));
        }
        if let Spot::Returns(f) = s
            && let Some(k) = key(g, *f)
            && g.code[&k].ret == 0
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
    unused(g, &mut out);
    // Types of locals that their code can't have.
    let locals = (g.facts.types()).filter(|t| t.1.by.of_ours());
    let fs: BTreeSet<Func> = (locals.filter_map(|(s, _)| match s {
        Spot::Local(f, _) => Some(*f),
        _ => None,
    }))
    .collect();
    for f in fs {
        let Some(l) = key(g, f).and_then(|k| crate::lift::lift(g, k).ok()) else {
            continue;
        };
        for (o, why) in crate::tree::unused(g, &l) {
            out.insert(format!("{} type: {why}", Spot::Local(f, o)));
        }
    }
    out.into_iter().collect()
}

/// Globals the game never mentions, constant arguments no call passes, and
/// structs nothing is said to be.
fn unused(g: &Game, out: &mut BTreeSet<String>) {
    let mut consts: BTreeSet<u32> = BTreeSet::new();
    let mut passed: BTreeSet<(Func, usize, u32)> = BTreeSet::new();
    for f in g.values.values().flatten() {
        for op in &f.ops {
            match op {
                Op::Const(c) => {
                    consts.insert(*c);
                }
                Op::Call(To::Fn(k), args) => {
                    let args = args.iter().enumerate();
                    passed.extend(args.filter_map(|(i, &a)| Some((k & !1, i, f.konst(a)?))));
                }
                _ => {}
            }
        }
    }
    // Tables in the ROM mention some, and so does code not converted.
    let words = g.rom.as_chunks::<4>().0.iter();
    consts.extend(words.map(|w| u32::from_le_bytes(*w)));
    let mut globals: BTreeSet<u32> = BTreeSet::new();
    let mut text = String::new();
    for (s, t) in g.facts.types().filter(|t| t.1.by.of_ours()) {
        match s {
            Spot::Global(a) => {
                globals.insert(*a);
            }
            Spot::Case(f, n, c) if spot(g, s).is_none() && !passed.contains(&(*f, *n, *c)) => {
                out.insert(format!("{s}: no call passes that"));
            }
            _ => {}
        }
        text += t.is.as_ref().map_or("", |t| &t.c);
        text.push(';');
    }
    for (t, n) in g.facts.names() {
        if let (Thing::Spot(Spot::Global(a)), true) = (t, n.by.of_ours()) {
            globals.insert(*a);
        }
    }
    for a in globals {
        let size = g
            .datum(a)
            .map_or(1, |(at, t)| (at + g.size(&t)).saturating_sub(a));
        if consts.range(a..a + size.max(1)).next().is_none() {
            out.insert(format!("global 0x{a:08x}: nothing mentions that address"));
        }
    }
    let word = |c: char| c == '_' || c.is_ascii_alphanumeric();
    for s in g.facts.sized() {
        let mut at = text.match_indices(s);
        if !at.any(|(i, _)| !text[i + s.len()..].starts_with(word)) {
            out.insert(format!("{s}: nothing is said to be one"));
        }
    }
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
            &format!("{get}local.0x08000024-r2.type = {{ is = \"u8\", BY }}"),
            "[global.0x03001000]\nname = { is = \"x\", BY }",
            "[struct.A]\nsize = { is = 8, BY }",
            &format!("{get}case.1.6.returns = {{ is = \"u32\", BY }}"),
        ] {
            assert_eq!(of(t).len(), 1, "{t}: {:?}", of(t));
        }
        let fine = format!(
            "{get}name = {{ is = \"get\", BY }}\nparam.1.type = {{ is = \"u32\", BY }}\n\
             returns = {{ is = \"u32\", BY }}\nlocal.0x08000024-r2.name = {{ is = \"x\", BY }}\n\
             case.1.5.returns = {{ is = \"u32\", BY }}\n[global.0x02000000]\n\
             type = {{ is = \"struct A *\", BY }}\n[struct.A]\nsize = {{ is = 8, BY }}"
        );
        assert_eq!(of(&fine), Vec::<String>::new());
    }
}
