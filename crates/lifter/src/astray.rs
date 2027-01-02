//! Facts that were read but are about nothing: a tenth argument, a local no
//! instruction makes, a call that isn't one; or that the code is at odds
//! with, or that leave the print as it is. Nobody would see them in the
//! print, so whoever wrote them is told.

use crate::facts::{By, Func, Said, Spot, Thing, Type};
use crate::game::Game;
use crate::tree::{Step, T};
use crate::value::{Bin, Fun, Op, To, V, W, Why};
use codegen::types::Ty;
use rayon::prelude::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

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
            && g.returns(k).is_some_and(|t| !t.is_void())
        {
            if g.code[&k].gives.is_empty() {
                out.insert(format!("{s}: the code returns nothing"));
            } else if g.sigs[&k].gives.is_empty() && !g.facts.settled(s) {
                // A rule took it back, which a guess gives way to.
                let why = "nothing uses what is left in r0, which was there for another use";
                out.insert(format!("{s}: {why}"));
            }
        }
    }
    for (s, t) in g.facts.types().filter(|t| t.1.by.of_ours()) {
        let why = t.is.as_ref().and_then(|t| empty(g, s, t));
        if let Some(why) = why {
            out.insert(format!("{s}: {why}"));
        }
    }
    out.extend(against(g, &By::of_ours));
    for t in named {
        let why = match t {
            Thing::Func(f) | Thing::Module(f) => func(g, *f),
            Thing::Spot(s) => spot(g, s),
            Thing::Type(t) => nameless(g, t),
            Thing::Value(e, v) => {
                let named = g.facts.said_name(t).is_some_and(|n| n.is.is_some());
                (!named).then(|| format!("nobody says what {v} of {e} is called"))
            }
        };
        if let Some(why) = why {
            out.insert(format!("{t}: {why}"));
        }
    }
    for f in g.facts.counted() {
        if let Some(why) = func(g, f) {
            out.insert(format!("function 0x{f:08x} takes: {why}"));
        }
        let past_four = g.facts.takes(f).is_some_and(|n| n > 4);
        for k in g.values.keys().filter(|_| past_four) {
            let Err(e) = crate::lift::values(g, *k) else {
                continue;
            };
            if (4..12).any(|i| e.ends_with(&crate::frame::handed(i, f))) {
                let k = k & !1;
                let why = format!("function 0x{k:08x} has no such argument for it");
                out.insert(format!("function 0x{f:08x} takes: {why}"));
            }
        }
    }
    let calls = (g.values.values().flatten())
        .flat_map(|f| f.at.iter().map(move |(v, at)| (f, *v, *at)))
        .filter(|(f, v, _)| matches!(f.ops[*v], Op::Call(To::Ptr(_), _)));
    let calls: BTreeMap<u32, usize> = calls
        .map(|(f, v, at)| (at, f.ops[v].uses().len() - 1))
        .collect();
    for c in g.facts.calls() {
        let Some(shown) = calls.get(&c).or_else(|| calls.get(&(c + 2))) else {
            out.insert(format!("call.0x{c:08x}: no call through a pointer there"));
            continue;
        };
        if g.facts.passes(c).is_some_and(|n| n > *shown) {
            out.insert(format!("call.0x{c:08x} passes: the code shows {shown}"));
        }
    }
    unused(g, &mut out);
    unseen(g, &mut out);
    out.into_iter().collect()
}

/// What is said of something inside a function that its print doesn't have,
/// or that has no print: of one that isn't converted there is its name.
/// How far from an address in a register a load or store can be.
const NEAR: u32 = 0x1000;

fn unseen(g: &Game, out: &mut BTreeSet<String>) {
    let inside = |t: &Thing| match t {
        Thing::Module(f) | Thing::Spot(Spot::Param(f, _)) => Some((*f, false)),
        Thing::Spot(Spot::Local(f, _) | Spot::Stack(f, _)) => Some((*f, true)),
        _ => None,
    };
    let mut of: BTreeMap<Func, (bool, BTreeSet<String>)> = BTreeMap::new();
    let mut add = |f: Func, local: bool, what: String| {
        let of = of.entry(f).or_default();
        of.0 |= local;
        of.1.insert(what);
    };
    for (s, _) in g.facts.types().filter(|t| t.1.by.of_ours()) {
        // What an argument is its callers' print goes by, too.
        if let Spot::Returns(f) = s
            && g.returns(*f | 1).is_some_and(|t| crate::proto::wide(&t.c))
        {
            add(*f, false, format!("{s}"));
        }
        if let Some((f, true)) = inside(&Thing::Spot(s.clone())) {
            add(f, true, format!("{s}"));
        }
    }
    for (t, _) in g.facts.names().filter(|n| n.1.by.of_ours()) {
        if let Some((f, local)) = inside(t) {
            add(f, local, format!("{t}"));
        }
    }
    for t in g.facts.abouts() {
        match t {
            Thing::Func(f) => add(*f, false, format!("{t} about")),
            t => _ = inside(t).map(|(f, local)| add(f, local, format!("{t}"))),
        }
    }
    let one = |(f, (local, all)): (&Func, &(bool, BTreeSet<String>))| -> Vec<String> {
        let Some(k) = key(g, *f) else {
            return vec![];
        };
        match crate::lift::lift(g, k) {
            Ok(l) if *local => crate::tree::unused(g, &l),
            Ok(_) => vec![],
            Err(_) => (all.iter())
                .map(|t| format!("{t}: the function isn't converted, and only its name is printed"))
                .collect(),
        }
    };
    out.extend(of.par_iter().flat_map_iter(one).collect::<Vec<_>>());
}

/// What the code does otherwise than the decompilation says, which nobody
/// here can mend.
pub fn theirs(g: &Game) -> BTreeSet<String> {
    against(g, &|by| by == By::Decompilation)
}

/// Why what is said of `t` itself is in no print: an enum is only seen
/// where a value of it is named.
fn nameless(g: &Game, t: &str) -> Option<String> {
    let of = |x: (&Thing, &Said<String>)| matches!(x.0, Thing::Value(e, _) if e == t);
    (t.starts_with("enum ") && !g.facts.names().any(of))
        .then(|| "none of its values has a name, and only those are printed".into())
}

/// Why the print has nothing of the type `t` of `s`.
fn empty(g: &Game, s: &Spot, t: &Type) -> Option<String> {
    let c = &t.c;
    let known = match &t.ty {
        Some(Ty::Ptr(t)) => g.size(t) > 0,
        Some(t) => g.size(t) > 0,
        None => false,
    };
    // A field is one whatever it is.
    let field = matches!(s, Spot::Field(..) | Spot::Member(..));
    Some(match s {
        _ if t.is_void() && matches!(s, Spot::Returns(_)) => return None,
        Spot::Case(..) if !known || t.to().is_none() => {
            format!("{c} says nothing there, only a pointer to what is described does")
        }
        Spot::Returns(_) if known && t.to().is_none() && g.size(t.ty.as_ref()?) > 8 => {
            format!("{c} is given in memory, whose address the function takes: param.0")
        }
        // Two words of one are given back, and nothing else is more than one.
        Spot::Param(..) | Spot::Returns(_)
            if t.ty.as_ref().is_some_and(|t| T::of(t).is_none())
                && !(matches!(s, Spot::Returns(_)) && crate::proto::wide(c)) =>
        {
            format!("{c} is no one word, and that is what is passed and given back")
        }
        _ if !field && c.contains("(*)(") => {
            "the print has a number, and call.ADDR.passes says what calls through it pass".into()
        }
        _ if known => return None,
        _ if c.contains('*') => format!("the print has a number, for nobody says what {c} is to"),
        _ => format!("nobody says what {c} is"),
    })
}

/// Types that what the code does is at odds with, and why, where the lift
/// goes by them or leaves them be.
fn against(g: &Game, who: &(dyn Fn(By) -> bool + Sync)) -> BTreeSet<String> {
    let ours = |s: &Spot| g.facts.said(s).is_some_and(|t| who(t.by));
    let narrow = |t: &Type| t.to().is_none() && t.ty.as_ref().is_some_and(|t| g.size(t) < 4);
    let fields = (g.facts.types()).any(|(s, t)| matches!(s, Spot::Field(..)) && who(t.by));
    let sized = g.facts.sized().filter(|s| who(s.1));
    let sized: BTreeSet<&str> = sized.map(|s| s.0).collect();
    let one = |f: &Fun| -> Vec<String> {
        let mut out = vec![];
        let me = f.key & !1;
        let live = f.live();
        let mut mute: BTreeSet<u32> = BTreeSet::new();
        // What it needs it takes, whatever is said.
        let more = g
            .facts
            .takes(me)
            .is_some_and(|n| g.sigs[&f.key].params.len() > n);
        let ends = f.live_blocks().flat_map(|b| f.blocks[b].term.uses());
        let all = (0..f.ops.len()).filter(|&v| live[v] && !matches!(f.ops[v], Op::Phi(_)));
        for u in all.flat_map(|v| f.ops[v].uses()).chain(ends) {
            if let Op::Undef(Why::Mute(k)) = f.ops[u] {
                mute.insert(k);
            }
        }
        if more && g.facts.takes_by(me).is_some_and(who) {
            out.push(format!(
                "function 0x{me:08x} takes: the code uses more registers as they came"
            ));
        }
        for k in mute {
            let at = Spot::Returns(k & !1);
            if ours(&at) {
                out.push(format!("{at}: function 0x{me:08x} uses what it gives"));
            }
        }
        let used: Vec<(W, V)> = (f.live_blocks().flat_map(|b| &f.blocks[b].effs))
            .filter_map(|&e| match f.ops[e] {
                Op::Load(w, a) | Op::Store(w, a, _) => Some((w, a)),
                _ => None,
            })
            .collect();
        for &(_, a) in &used {
            let p = match f.ops[a] {
                Op::Bin(Bin::Add, p, c) if f.konst(c).is_some() => p,
                _ => a,
            };
            if let Op::Param(n) = f.ops[p] {
                let at = Spot::Param(me, n);
                if ours(&at) && g.param(f.key, n).is_some_and(narrow) {
                    out.push(format!("{at}: the code uses it as an address"));
                }
            }
        }
        if fields || !sized.is_empty() {
            let maybe = crate::simp::maybe_bits(f, &|f, v| g.narrow(f, v));
            let m = crate::tree::Maker::new(g, f, maybe);
            for (w, a) in used {
                let Some((s, o)) = m.field_of(a) else {
                    continue;
                };
                let n = w.bytes();
                if sized.contains(s.as_str()) && o >= g.size(&Ty::Named(s.clone())) {
                    // Of the next one in a row that is so long, perhaps.
                    let place = m.place(a, Some((w, None)));
                    if place.is_none_or(|p| p.steps.iter().any(|s| matches!(s, Step::Off(_)))) {
                        let why = format!("function 0x{me:08x} uses {n} bytes at {o:#x}");
                        out.push(format!("{s} size: {why}"));
                    }
                }
                let at = Spot::Field(s, o);
                let t = g.facts.ty(&at).filter(|_| ours(&at));
                let size = t.and_then(|t| t.ty.as_ref()).map_or(0, |t| g.size(t));
                if matches!(size, 1 | 2) && size < n {
                    out.push(format!("{at}: function 0x{me:08x} uses {n} bytes there"));
                }
            }
        }
        out
    };
    let fs: Vec<&Fun> = g.values.values().flatten().collect();
    fs.par_iter().flat_map_iter(|f| one(f)).collect()
}

/// Globals the game never mentions, constant arguments no call passes, and
/// structs nothing is said to be.
fn unused(g: &Game, out: &mut BTreeSet<String>) {
    // By whom, of what the print could have of a function: what nothing goes
    // by isn't in it, nor is all of one that it has no form for.
    let mut consts: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    let mut passed: BTreeMap<(Func, usize, u32), BTreeSet<u32>> = BTreeMap::new();
    for f in g.values.values().flatten() {
        let live = f.live();
        for (op, _) in f.ops.iter().zip(live).filter(|o| o.1) {
            match op {
                // How far something is from there.
                Op::Bin(Bin::Add, _, c) if let Some(c) = f.konst(*c) => {
                    consts.entry(c.wrapping_neg()).or_default().insert(f.key);
                }
                Op::Const(c) => {
                    consts.entry(*c).or_default().insert(f.key);
                }
                Op::Call(To::Fn(k), args) => {
                    for (i, &a) in args.iter().enumerate() {
                        if let Some(c) = f.konst(a) {
                            let of = passed.entry((k & !1, i, c)).or_default();
                            of.insert(f.key);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    // The globals that a function's print names, if it has one.
    let shown: RefCell<BTreeMap<u32, Option<BTreeSet<u32>>>> = RefCell::default();
    let names = |k: &u32, any: &[u32]| {
        let mut shown = shown.borrow_mut();
        let of = (shown.entry(*k)).or_insert_with(|| {
            let l = crate::lift::lift(g, *k).ok()?;
            Some(crate::lift::text(g, &l).globals)
        });
        (of.as_ref()).is_some_and(|of| any.is_empty() || any.iter().any(|a| of.contains(a)))
    };
    let shows = |k: &u32| names(k, &[]);
    // Tables in the ROM mention some, and so does code not converted, which
    // the print has neither of.
    let words = g.rom.as_chunks::<4>().0.iter();
    let words: BTreeSet<u32> = words.map(|w| u32::from_le_bytes(*w)).collect();
    let mut globals: BTreeSet<u32> = BTreeSet::new();
    for (s, _) in g.facts.types().filter(|t| t.1.by.of_ours()) {
        match s {
            Spot::Global(a) => {
                globals.insert(*a);
            }
            Spot::Case(f, n, c) if spot(g, s).is_none() => {
                let why = match passed.get(&(*f, *n, *c)) {
                    None => "no call passes that",
                    Some(by) if by.iter().any(shows) => continue,
                    _ => "only code that isn't converted passes that",
                };
                out.insert(format!("{s}: {why}"));
            }
            _ => {}
        }
    }
    let named = g.facts.names().filter(|n| n.1.by.of_ours()).map(|n| n.0);
    for t in named.chain(g.facts.abouts()) {
        if let Thing::Spot(Spot::Global(a)) = t {
            globals.insert(*a);
            if let Some((at, _)) = g.datum(*a).filter(|d| d.0 != *a) {
                let why = format!("it is inside global 0x{at:08x}, and printed as a part of that");
                out.insert(format!("{t}: {why}"));
            }
        }
    }
    for &a in &globals {
        let size = g
            .datum(a)
            .map_or(1, |(at, t)| (at + g.size(&t)).saturating_sub(a));
        let all = a..a + size.max(1);
        // Of one that only has a type nobody knows that is told already.
        let asked: Vec<u32> = (g.global_at(a).into_iter())
            .chain(g.datum(a).map(|d| d.0))
            .collect();
        let mut by = consts.range(all.clone()).flat_map(|c| c.1);
        let after: Vec<u32> = globals
            .range(a + 1..a.saturating_add(NEAR))
            .copied()
            .collect();
        let why = match () {
            _ if by.clone().any(|k| names(k, &asked)) => continue,
            _ if !after.is_empty() && by.clone().any(|k| names(k, &after)) => {
                "the print only has others after it, found from its address"
            }
            _ if by.any(shows) => "the print has it only as a number, which may be no address",
            _ if consts.range(all.clone()).next().is_some()
                || words.range(all).next().is_some() =>
            {
                "only data, or code that isn't converted, mentions that address"
            }
            _ => "nothing mentions that address",
        };
        out.insert(format!("global 0x{a:08x}: {why}"));
    }
    lone(g, out);
}

/// The struct, union or enum that `s` is a part of.
fn whole(s: &Spot) -> Option<&str> {
    match s {
        Spot::Field(t, _) | Spot::Bits(t, ..) | Spot::Member(t, _) | Spot::Enum(t) => Some(t),
        _ => None,
    }
}

/// Structs, unions and enums nothing is said to be, and parts of others
/// that the print doesn't have.
fn lone(g: &Game, out: &mut BTreeSet<String>) {
    // `struct Actor`, wherever a type has it.
    let mut used: BTreeSet<String> = BTreeSet::new();
    for t in g.facts.types().filter_map(|t| t.1.is.as_ref()) {
        let other = |c: char| c != '_' && !c.is_ascii_alphanumeric();
        let all: Vec<&str> = t.c.split(other).collect();
        used.extend(all.windows(2).map(|w| w.join(" ")));
    }
    let said = g.facts.names().filter(|n| n.1.by.of_ours()).map(|n| n.0);
    let said: BTreeSet<&Thing> = said.chain(g.facts.abouts()).collect();
    let sized: BTreeMap<&str, By> = g.facts.sized().collect();
    let parts = g.facts.types().filter(|t| t.1.by.of_ours());
    let parts = parts.filter_map(|t| whole(t.0));
    let all = said.iter().filter_map(|t| match t {
        Thing::Type(t) | Thing::Value(t, _) => Some(t.as_str()),
        Thing::Spot(s) => whole(s),
        _ => None,
    });
    let ours = sized.iter().filter(|s| s.1.of_ours()).map(|s| *s.0);
    for t in all.chain(parts).chain(ours).collect::<BTreeSet<&str>>() {
        // The decompilation's are used in ways that no type here shows.
        let theirs = sized.get(t) == Some(&By::Decompilation);
        if !theirs && !used.contains(t) {
            out.insert(format!("{t}: nothing is said to be one"));
        }
    }
    // A name for a field nobody knows the type of is still a remark where
    // code goes there.
    let typed = |s: &Spot| g.facts.ty(s).is_some();
    let mut bare: BTreeMap<&Spot, &Thing> = BTreeMap::new();
    for t in said {
        if let Thing::Spot(s @ (Spot::Field(..) | Spot::Bits(..) | Spot::Member(..))) = t
            && !typed(s)
        {
            bare.insert(s, t);
        }
    }
    if bare.keys().any(|s| matches!(s, Spot::Field(..))) {
        let fs: Vec<&Fun> = g.values.values().flatten().collect();
        let gone: BTreeSet<Spot> = fs.par_iter().flat_map_iter(|f| fields(g, f)).collect();
        bare.retain(|s, _| !gone.contains(s));
    }
    out.extend(bare.values().map(|t| {
        format!("{t}: nobody says what type it is, and without one the print has no such thing")
    }));
}

/// The fields that `f` loads or stores.
fn fields(g: &Game, f: &Fun) -> BTreeSet<Spot> {
    let maybe = crate::simp::maybe_bits(f, &|f, v| g.narrow(f, v));
    let m = crate::tree::Maker::new(g, f, maybe);
    let effs = f.live_blocks().flat_map(|b| &f.blocks[b].effs);
    let at = effs.filter_map(|&e| match f.ops[e] {
        Op::Load(_, a) | Op::Store(_, a, _) => m.field_of(a),
        _ => None,
    });
    at.map(|(s, o)| Spot::Field(s, o)).collect()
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
            &format!("{get}case.1.6.returns = {{ is = \"u8 *\", BY }}"),
            // It is written where it is used.
            &format!("{get}local.0x08000024-r2.name = {{ is = \"x\", BY }}"),
        ] {
            assert_eq!(of(t).len(), 1, "{t}: {:?}", of(t));
        }
        let fine = format!(
            "{get}name = {{ is = \"get\", BY }}\nparam.1.type = {{ is = \"u32\", BY }}\n\
             returns = {{ is = \"u32\", BY }}\n\
             case.1.5.returns = {{ is = \"u8 *\", BY }}\n[global.0x02000000]\n\
             type = {{ is = \"struct A *\", BY }}\n[struct.A]\nsize = {{ is = 8, BY }}"
        );
        assert_eq!(of(&fine), Vec::<String>::new());
    }
}
