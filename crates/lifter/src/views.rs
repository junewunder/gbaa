//! What the check is given of a game ([`crate::view`]), looked up in it.
//! Nothing here has to be right for a kept verdict to be good: what a check
//! sees is what comes out of here, and that is its key.

use crate::arm::{Code, DONE, OUT, PASSED, Turn};
use crate::check::{
    self, LOW, Level, Others, Room, SP, Said, Side, Trust, Verdict, bits_of, by_pointer, named,
    told,
};
use crate::facts::{By, Spot, Type};
use crate::frame;
use crate::game::Game;
use crate::mem::Mem;
use crate::prog::{K, S, Step, X};
use crate::reach::Way;
use crate::shape::{change, each_mut};
use crate::tree::{Place, Prog, Root, T};
use crate::value::{At, Fun, Op, Sig, To, Wait, Why};
use crate::view::{
    Any, Called, Face, Given, Moves, Placed, Told, Tree, Typed, View, Whole, Words, World,
};
use armv4t::decode::{Cond, Instr, MemSize};
use codegen::func::{ExitInfo, Plan, exits};
use codegen::types::Ty;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// What every check is given.
pub fn whole(g: &Game) -> Whole {
    let of = |&k: &u32| Any {
        called: g.sigs.contains_key(&k),
        code: g.blocks.contains_key(&k),
        result: g.result(k),
        kept: g.kept(k),
        divides: g.division(k),
    };
    let all = g.sigs.keys().chain(g.blocks.keys()).chain(g.divides.keys());
    Whole {
        rom: g.rom,
        functions: all.map(|k| (*k, of(k))).collect(),
    }
}

/// What the check of `f` is given, and of the tree `p` of it if that is what
/// is checked.
pub fn view(g: &Game, f: &Fun, p: Option<&Prog>) -> View {
    let mut v = alone(g, f);
    v.tree = p.map(|p| tree(g, p));
    for k in named(f) {
        if crate::lift::values(g, k).is_err()
            && let Some(Ok(f)) = g.values.get(&k)
        {
            v.tried.insert(k, alone(g, f));
        }
    }
    v
}

/// The same of a function that is only tried, or before any is.
fn alone(g: &Game, f: &Fun) -> View {
    // What was converted could be built.
    let raw = crate::build::build(g, f.key, f.by_hand, &f.seen).unwrap_or_else(|_| f.clone());
    let given = |n: usize| Given {
        borne: g.borne.contains(&(f.key, n)),
        memory: g.memory.given(f.key, n),
        devices: g
            .devices
            .params
            .get(&(f.key, n))
            .cloned()
            .unwrap_or_default(),
    };
    let told = |t: Trust| Told {
        say: say(t, g),
        sure: by(t, g) >= By::Decompilation,
        ours: by(t, g).of_ours(),
    };
    let of = named(f).chain([f.key]);
    let junk = crate::unset::junk(g, f);
    let came = |u: &crate::unset::Use| match u.why {
        Why::Came(At::Reg(r @ 0..=3)) => Some(r),
        _ => None,
    };
    View {
        arm: code(g, f, &raw),
        unset: frame::unset(f),
        not_set: crate::unset::not_set(g, f),
        junk: (junk.iter())
            .map(|u| (u.of().is_some(), u.to_string()))
            .collect(),
        came: junk.iter().filter_map(came).collect(),
        idle: crate::unset::idle(g, f).into_keys().collect(),
        held: g.held.contains(&f.key),
        silent: g.silent(f.key),
        cut: cut(g, f),
        tables: tables(g, f),
        blind: blind(g, f),
        lent: frame::lent(g, f),
        faces: of.map(|k| (k, face(g, k, f.sig.params.len()))).collect(),
        given: (0..f.sig.params.len()).map(given).collect(),
        trust: bearing(g, f).into_iter().map(|t| (t, told(t))).collect(),
        tree: None,
        tried: BTreeMap::new(),
        missing: frame::missing(g, f).is_some(),
        fun: bare(f.clone()),
        raw: bare(raw),
    }
}

/// What has to be so for the calls whose last arguments `f` leaves out, and
/// for those by a table with a function in it that takes what no call through
/// a pointer passes; and for those whose result it reads though who is called
/// may be said to give none.
fn cut(g: &Game, f: &Fun) -> Vec<(bool, String)> {
    // By the first half of a Thumb `bl`, as in the facts.
    let half = |at: u32| {
        let half = |a: u32| g.rom.get((a & 0x1ff_ffff) as usize + 1).map(|b| b >> 3);
        let bl = (half(at - 2), half(at)) == (Some(0x1e), Some(0x1f));
        if bl { at - 2 } else { at }
    };
    let some = by_pointer(f).filter(|c| f.cut.contains_key(&c.0));
    let one = |(at, n): (u32, usize)| match g.facts.passes(at) {
        Some(said) if said <= n => {
            let t = Trust::Passes(at);
            (by(t, g) >= By::Decompilation, say(t, g))
        }
        _ => (
            false,
            format!("call.0x{:08x} passes no more than {n}", half(at)),
        ),
    };
    let odd = f.live_blocks().flat_map(|b| &f.blocks[b].effs);
    let odd = odd.filter_map(|e| {
        let Op::Call(To::Ptr(p), _) = f.ops[*e] else {
            return None;
        };
        let (k, does, at) = crate::callers::table(g, f, p)?.odd?;
        let call = half(*f.at.get(e)?);
        let what = format!("call.0x{call:08x} isn't to 0x{k:08x}, which {does} {at}");
        Some((false, what))
    });
    let mute = g.mute();
    let silent = f.live_blocks().flat_map(|b| &f.blocks[b].effs);
    let silent = silent.filter_map(|&e| {
        let Op::Call(To::Ptr(p), _) = f.ops[e] else {
            return None;
        };
        let call = half(*f.at.get(&e)?);
        let who = crate::callers::table(g, f, p).map(|t| t.all);
        let gives = |k: &&u32| g.sigs.get(*k).is_some_and(|s| !s.gives.is_empty());
        let what = match &who {
            Some(all) => {
                let k = all
                    .iter()
                    .find(|k| !gives(k) && g.sums.get(**k).is_some_and(|s| s.returns))?;
                format!(
                    "call.0x{call:08x} isn't to 0x{:08x}, which gives nothing",
                    k & !1
                )
            }
            None => {
                let (k, n) = mute?;
                let k = k & !1;
                let more = match n {
                    1 => String::new(),
                    n => format!(" and {} more", n - 1),
                };
                let of = "said to give nothing though something is left in r0";
                format!("call.0x{call:08x} isn't to 0x{k:08x}{more}, {of}")
            }
        };
        reads(f, e).then_some((false, what))
    });
    let given = crate::mode::of(g, f.key).ok().flatten();
    let given = given.filter(|m| m.given).map(|_| {
        let what = "what it is given to put back in the CPU's status has the mode it is in";
        (false, what.to_string())
    });
    // What a callee looks at and is said to pass on to nobody.
    let told: BTreeSet<u32> = crate::unset::idle(g, f).into_values().flatten().collect();
    let told = told.into_iter().map(|at| {
        let t = Trust::Passes(at);
        (by(t, g) >= By::Decompilation, say(t, g))
    });
    // Who calls it by name knows what it does to r4-r11.
    let saved = f.sig.gives.iter().filter(|at| at.saved());
    let saved: Vec<String> = saved.map(|at| at.to_string()).collect();
    let spoils = (g.held.contains(&f.key) && !saved.is_empty()).then(|| {
        let what = format!(
            "nobody who calls it through a pointer keeps anything in {}",
            saved.join(", ")
        );
        (false, what)
    });
    let taken = [crate::tables::INDEX, frame::ROOM].into_iter();
    let taken = taken.filter(|what| f.assumed.contains(what));
    let taken = taken.map(|what| (false, what.to_string()));
    let all = some.map(one).chain(odd).chain(silent).chain(given);
    all.chain(taken).chain(told).chain(spoils).collect()
}

/// Of each call by a table in the cartridge, whom that has.
fn tables(g: &Game, f: &Fun) -> BTreeMap<u32, BTreeSet<u32>> {
    let calls = f.live_blocks().flat_map(|b| &f.blocks[b].effs);
    let calls = calls.filter_map(|e| {
        let Op::Call(To::Ptr(p), _) = f.ops[*e] else {
            return None;
        };
        let all = crate::callers::table(g, f, p)?.all;
        Some((*f.at.get(e)?, all.into_iter().collect()))
    });
    calls.collect()
}

/// Whether `f` makes something of what the call `e` gives.
fn reads(f: &Fun, e: usize) -> bool {
    let live = f.live();
    (0..f.ops.len()).any(|v| live[v] && f.ops[v].any_use(|u| u == e))
        || (f.live_blocks()).any(|b| f.blocks[b].term.uses().contains(&e))
}

/// How many of its calls go through a pointer that isn't from a table whose
/// functions are all known.
fn blind(g: &Game, f: &Fun) -> usize {
    let all = f.live_blocks().flat_map(|b| &f.blocks[b].effs);
    all.filter(|&&e| match f.ops[e] {
        Op::Call(To::Ptr(p), _) => crate::callers::table(g, f, p).is_none(),
        _ => false,
    })
    .count()
}

/// Without what is only for the reader, and how it came to be.
fn bare(mut f: Fun) -> Fun {
    f.sig.name.clear();
    f.sig.params.iter_mut().for_each(|p| p.name.clear());
    f.origin.clear();
    f.fired.clear();
    f.small.clear();
    f.cut.clear();
    f.assumed.clear();
    f
}

/// `n`: how many arguments it has at least.
fn face(g: &Game, k: u32, n: usize) -> Face {
    let called = |s: &Sig| Called {
        at: s.params.iter().map(|p| p.at).collect(),
        bits: s.params.iter().map(|p| p.bits).collect(),
        gives: s.gives.clone(),
    };
    let (sig, code) = (g.sigs.get(&k).map(called), g.code.get(&k).map(called));
    let all = [&sig, &code].into_iter().flatten().map(|s| s.bits.len());
    let n = all.chain([n]).max().unwrap_or(0);
    Face {
        params: (0..n).map(|n| typed(g, g.param(k, n))).collect(),
        sig,
        code,
        returns: typed(g, g.returns(k)),
        gives: g.bits.get(&k).copied(),
        unread: g.unread(k),
        converted: crate::lift::values(g, k).is_ok(),
    }
}

fn typed(g: &Game, t: Option<&Type>) -> Option<Typed> {
    let t = t?;
    let to = t.to();
    Some(Typed {
        c: t.c.clone(),
        ty: t.ty.clone(),
        size: to.map_or(0, |t| g.size(t)),
        have: to.map_or(vec![], |t| g.objects(t).to_vec()),
    })
}

fn tree(g: &Game, p: &Prog) -> Tree {
    let mut places = vec![];
    crate::prog::places(&p.body, &mut |at| {
        places.push(Placed {
            size: size(g, p, at),
            referred: p.way(g, at) != Way::Any,
            arrays: arrays(g, p, at),
        });
    });
    let m = &p.moved;
    Tree {
        vars: p.vars.iter().map(|v| (v.t.clone(), v.param)).collect(),
        objs: p.objs.iter().map(|o| o.1).collect(),
        lent: p.lent.clone(),
        ret: p.ret.is_some(),
        body: {
            let mut body = p.body.clone();
            unnamed(&mut body);
            body
        },
        places,
        moved: Moves {
            any: m.any(),
            calls: m.calls,
            past: m.past,
            loads: m.loads,
            unless: m.unless.iter().map(|s| in_memory(g, s)).collect(),
        },
    }
}

/// [`Placed::arrays`].
fn arrays(g: &Game, p: &Prog, at: &Place) -> Vec<Option<u32>> {
    let Root::Local(i) = at.root else {
        return vec![];
    };
    if p.lent.contains(&i) {
        return vec![];
    }
    let mut t = Some(p.objs[i].2.clone());
    let mut step = |s: &Step| {
        let (n, to) = match (s, t.take()) {
            (Step::Idx(..), Some(Ty::Array(e, n))) => (Some(n), Some(*e)),
            (Step::Field(name, _), Some(Ty::Named(s))) => {
                let of = g.map.typed.fields_of(&s);
                let f = of.and_then(|of| of.1.into_iter().find(|f| f.0 == *name));
                (None, f.map(|f| g.field(&s, f.1, f.2)))
            }
            _ => (None, None),
        };
        t = to;
        n
    };
    at.steps.iter().map(&mut step).collect()
}

/// Takes the names of fields out of a tree: a run goes by where they are, and
/// a new name is the commonest thing anyone says.
fn unnamed(body: &mut [S]) {
    each_place(body, &mut |p| {
        for s in &mut p.steps {
            if let Step::Field(name, _) = s {
                name.clear();
            }
        }
        if let Some((name, ..)) = &mut p.bits {
            name.clear();
        }
    });
}

/// Every place of a tree, to change it.
pub(crate) fn each_place(body: &mut [S], f: &mut dyn FnMut(&mut Place)) {
    fn inside(x: &mut X, f: &mut dyn FnMut(&mut Place)) {
        if let K::Read(p) | K::Addr(p) = &mut x.k {
            f(p);
        }
        each_mut(x, &mut |x| inside(x, f));
    }
    fn stored(s: &mut [S], f: &mut dyn FnMut(&mut Place)) {
        for s in s {
            match s {
                S::Store(p, _) => f(p),
                S::If(_, a, b) => {
                    stored(a, f);
                    stored(b, f);
                }
                S::Loop(_, a) | S::Block(_, a) | S::While(_, _, a) | S::For(_, _, _, _, a) => {
                    stored(a, f);
                }
                S::Match(_, c, d) => {
                    c.iter_mut().for_each(|c| stored(&mut c.1, f));
                    stored(d, f);
                }
                _ => {}
            }
        }
    }
    change(body, &mut |x| inside(x, f));
    stored(body, f);
}

/// The bytes of what place `at` is in.
fn size(w: &Game, p: &Prog, at: &Place) -> u32 {
    match &at.root {
        Root::Global(a) => w.datum(*a).map_or(4, |d| w.size(&d.1)),
        Root::Local(i) => w.size(&p.objs[*i].2),
        Root::Ptr(x) if let T::Ptr(t) = &x.t => w.size(t),
        Root::Ptr(_) | Root::Raw(_) => 4,
    }
}

/// Whether the decompilation or a person says what is at `s`, and that it is in
/// memory, in words.
fn in_memory(w: &Game, s: &Spot) -> (bool, String) {
    let c = match (w.facts.ty(s), s) {
        (Some(t), _) => t.c.clone(),
        (None, Spot::Global(a)) => w
            .datum(*a)
            .map_or("?".into(), |d| crate::print::spell(w, &d.1)),
        _ => "?".into(),
    };
    let sure = w.who(s) >= By::Decompilation;
    (sure, format!("{s} is {c}, in memory"))
}

/// What is known of its own code, of which `raw` are the values before any
/// rule was at them.
fn code(w: &Game, f: &Fun, raw: &Fun) -> Code {
    let blocks = w.blocks[&f.key].blocks.values();
    let real = real(w, f.key);
    let u = crate::frame::uses(w, raw);
    let word = |o: &i32| SP.wrapping_add_signed(*o) & !3;
    let loads: BTreeSet<u32> = u.loads.iter().map(word).collect();
    Code {
        own: blocks.map(|b| (b.key & !1, b.end)).collect(),
        deep: u.deep.min(SP - LOW - 0x100),
        words: u.stores.iter().map(word).chain(loads.clone()).collect(),
        loads,
        direct: u.at,
        parts: parts(w, f.key, &real),
        ways: ways(w, f.key, &real),
        turns: turns(w, f.key),
        copied: w.copied(f.key),
        mode: (crate::mode::of(w, f.key).ok().flatten()).map(|m| (m.came, m.own)),
        // As decoded: one a rule loses is missed.
        waits: (crate::waits::all(raw))
            .filter(|w| w.0 != Wait::Left)
            .map(|(w, at)| (at, w))
            .collect(),
    }
}

/// The blocks of `k` that can go on to code, or leave.
fn real(w: &Game, k: u32) -> BTreeSet<u32> {
    let blocks = &w.blocks[&k].blocks;
    let mut next: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (&b, gb) in blocks {
        let all = exits(w.ctx_at(gb.key), gb);
        let on = |e: &ExitInfo| match e.plan {
            Plan::Static(t) | Plan::Rekey(t) => Some(t),
            _ => None,
        };
        // Where a block does more than go on, it is real by that alone.
        if let Some(ts) = all.iter().map(on).collect::<Option<Vec<u32>>>() {
            next.insert(b, ts);
        }
    }
    let mut real: BTreeSet<u32> = blocks.keys().copied().collect();
    loop {
        let n = real.len();
        let known = |t: &u32| real.contains(t) || !blocks.contains_key(t) && w.sigs.contains_key(t);
        let dead = next.iter().filter(|(_, ts)| !ts.iter().any(known));
        let dead: Vec<u32> = dead.map(|(&b, _)| b).collect();
        real.retain(|b| !dead.contains(b));
        if real.len() == n {
            return real;
        }
    }
}

/// The code of `k` from one branch to the next, in its `real` blocks.
fn parts(w: &Game, k: u32, real: &BTreeSet<u32>) -> BTreeMap<u32, u32> {
    let blocks = &w.blocks[&k].blocks;
    let mut parts = BTreeMap::new();
    for &b in real {
        let (gb, size) = (&blocks[&b], if b & 1 != 0 { 2 } else { 4 });
        let (mut from, end) = (b & !1, gb.end);
        for to in exits(w.ctx_at(gb.key), gb).iter().map(|e| e.at + size) {
            if (from + 1..end).contains(&to) {
                parts.insert(from, to);
                from = to;
            }
        }
        parts.insert(from, end);
    }
    parts
}

/// Where the branches in the `real` blocks of `k` go that have more than one
/// way out: on a condition, or by a table. None that leads to no code. And the
/// loads and stores on a condition.
fn ways(w: &Game, k: u32, real: &BTreeSet<u32>) -> BTreeMap<u32, BTreeSet<u32>> {
    let blocks = &w.blocks[&k].blocks;
    let mut ways: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    let to = |t: u32| match blocks.contains_key(&t) {
        true => real.contains(&t).then_some(t & !1),
        false => w.sigs.contains_key(&t).then_some(OUT),
    };
    for gb in real.iter().map(|b| &blocks[b]) {
        let (thumb, size) = (gb.key & 1, if gb.key & 1 != 0 { 2 } else { 4 });
        for e in exits(w.ctx_at(gb.key), gb) {
            let on: Vec<Option<u32>> = match e.plan {
                Plan::Static(t) | Plan::Rekey(t) => vec![to(t)],
                Plan::Dynamic {
                    ret: None,
                    target: Some(t),
                    ..
                } => vec![to(t)],
                Plan::Dynamic { ret: None, .. } => {
                    match w.ctx_at(e.at).table_targets(e.at, e.thumb) {
                        Some(all) => all.into_iter().map(to).collect(),
                        None => vec![Some(OUT)],
                    }
                }
                Plan::Call { .. } | Plan::CallVia { .. } | Plan::Dynamic { .. } => {
                    vec![Some(OUT)]
                }
                Plan::Swi { .. } | Plan::Undefined { .. } | Plan::Unwind => vec![],
            };
            let next = e.at + size;
            let past = match gb.block.insts[e.index].guard {
                Some(_) if next < gb.end => Some(next),
                Some(_) => to(next | thumb),
                None => None,
            };
            let all = ways.entry(e.at).or_default();
            all.extend(on.into_iter().flatten().chain(past));
        }
        for (at, i) in gb.insns.iter().filter(|(_, i)| touches(i)) {
            let may = !matches!(i.cond(), Cond::Al | Cond::Nv);
            if may && !ways.contains_key(&(at & !1)) {
                ways.insert(at & !1, BTreeSet::from([DONE, PASSED]));
            }
        }
    }
    ways.retain(|_, to| to.len() > 1);
    ways
}

/// Whether an instruction loads or stores.
fn touches(i: &Instr) -> bool {
    use Instr::{Block, Load, Store, Swap};
    matches!(i, Load { .. } | Store { .. } | Block { .. } | Swap { .. })
}

fn turns(w: &Game, k: u32) -> BTreeMap<u32, Turn> {
    let all = w.blocks[&k].blocks.values().flat_map(|b| &b.insns);
    all.filter_map(|(at, i)| match i {
        Instr::Block { load: true, .. } => Some((at & !1, Turn::Below)),
        Instr::Load { size, .. } if *size == MemSize::SignedHalf => Some((at & !1, Turn::Byte)),
        _ => None,
    })
    .collect()
}

fn say(t: Trust, w: &Game) -> String {
    let is = |s: Spot| {
        let t = w.facts.ty(&s).map_or("?", |t| &t.c);
        format!("{s} is {t}")
    };
    match t {
        Trust::Param(k, n) => is(Spot::Param(k, n)),
        Trust::Returns(k) => is(Spot::Returns(k)),
        Trust::Nothing(k) => match w.returns(k) {
            Some(_) => format!("{}, which is no number in r0", is(Spot::Returns(k))),
            None => format!("function 0x{k:08x} returns nothing"),
        },
        Trust::Takes(k) => {
            let n = [k, k | 1].iter().find_map(|k| w.sigs.get(k));
            let n = n.map_or(0, |s| s.params.len());
            format!("function 0x{k:08x} takes {n}")
        }
        Trust::Passes(at) => match w.facts.passes(at) {
            Some(n) => {
                // As it is written: by the first half of a Thumb `bl`.
                let at = w.facts.calls().find(|&a| a == at || a == at - 2);
                format!("call.0x{:08x} passes {n}", at.unwrap_or(0))
            }
            None => format!("the call at 0x{at:08x} passes what others to its field do"),
        },
    }
}

/// Who says so.
fn by(t: Trust, w: &Game) -> By {
    let said = |s: Spot| w.facts.said(&s).map_or(By::Rule, |t| t.by);
    match t {
        Trust::Param(k, n) => said(Spot::Param(k, n)),
        Trust::Returns(k) => said(Spot::Returns(k)),
        Trust::Nothing(_) => By::Rule,
        Trust::Takes(k) => w.facts.takes_by(k).unwrap_or(By::Rule),
        Trust::Passes(at) => w.facts.passes_by(at).unwrap_or(By::Rule),
    }
}

/// What is written that bears on `f`.
fn bearing(w: &Game, f: &Fun) -> BTreeSet<Trust> {
    let mut out = BTreeSet::new();
    let written = |s: &Spot| w.facts.said(s).is_some_and(|t| t.by.written());
    for k in named(f).chain([f.key]) {
        let Some(sig) = w.sigs.get(&k) else { continue };
        let a = k & !1;
        for n in 0..sig.params.len() {
            let at = Spot::Param(a, n);
            let borne = k == f.key && w.borne.contains(&(k, n));
            if !borne && written(&at) && typed(w, w.param(k, n)).is_some_and(|t| bits_of(&t) != !0)
            {
                out.insert(Trust::Param(a, n));
            }
        }
        let t = typed(w, w.returns(k)).filter(|_| written(&Spot::Returns(a)));
        let t = t.as_ref();
        if t.is_some_and(|t| t.is_void() || bits_of(t) != !0) {
            out.insert(Trust::Returns(a));
        }
        if k == f.key && sig.gives.is_empty() && !t.is_some_and(Typed::is_void) {
            out.insert(Trust::Nothing(a));
        }
        if sig.given {
            out.insert(Trust::Takes(a));
        }
    }
    for (at, _) in by_pointer(f) {
        if w.facts.passes(at).is_some() || !w.slots.is_empty() {
            out.insert(Trust::Passes(at));
        }
    }
    out
}

/// Who calls those of `ks` whose arguments are taken to be what all callers
/// pass ([`Game::borne`]), and where.
pub fn givers(g: &Game, ks: &[u32]) -> BTreeMap<u32, Vec<(u32, u32)>> {
    let of: BTreeSet<u32> = g.borne.iter().map(|b| b.0).collect();
    let of: BTreeSet<u32> = ks.iter().copied().filter(|k| of.contains(k)).collect();
    let mut out: BTreeMap<u32, Vec<(u32, u32)>> = BTreeMap::new();
    for f in g.values.values().flatten().filter(|_| !of.is_empty()) {
        for &e in f.live_blocks().flat_map(|b| &f.blocks[b].effs) {
            if let (Op::Call(To::Fn(k), _), Some(&at)) = (&f.ops[e], f.at.get(&e))
                && of.contains(k)
                && f.key != *k
            {
                out.entry(*k).or_default().push((f.key, at));
            }
        }
    }
    out
}

/// Those of each of `ks`.
pub fn others(g: &Game, ks: &[u32]) -> BTreeMap<u32, Others> {
    let mut from = givers(g, ks);
    let of = |&k: &u32| {
        let f = crate::lift::values(g, k);
        let calls = f.map_or(vec![], |f| named(f).filter(|c| *c != k).collect());
        let from = from.remove(&k).unwrap_or_default();
        (k, Others { calls, from })
    };
    ks.iter().map(of).collect()
}

/// Checks functions beside the interpreter, `runs` inputs each, from the
/// memory in `base`. Those they call are checked too, if `ks` hasn't them,
/// for [`Verdict::rests`]: all of a game's functions cost no more for it.
/// It computes all of it; [`crate::verdicts::all`] keeps what it can.
pub fn all(g: &Game, ks: &[u32], level: Level, runs: usize) -> Vec<(u32, Said)> {
    let others = others(g, ks);
    let mut todo: BTreeSet<u32> = ks.iter().copied().collect();
    todo.extend(others.values().flat_map(Others::all));
    let todo: Vec<u32> = todo.into_iter().collect();
    let said = each(g, &todo, level, runs);
    let said = said.into_iter().map(|s| s.said);
    let said = todo.into_iter().zip(said).collect();
    (ks.iter().map(|&k| (k, told(k, &others[&k], &said)))).collect()
}

/// A function's own verdict, and the words that it goes by
/// ([`crate::view::holds`]).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Kept {
    pub said: Said,
    pub asked: Words,
}

/// Checks each of `ks`, whatever those it calls are worth.
pub fn each(g: &Game, ks: &[u32], level: Level, runs: usize) -> Vec<Kept> {
    let w = whole(g);
    let one = |room: &mut Room, &k: &u32| match at(g, k, level) {
        Ok(v) => {
            let w = World::new(&w, &g.devices.words);
            let said = check::one(&w, &v, runs, room);
            let asked = w.asked();
            Kept { said, asked }
        }
        Err(e) => Kept {
            said: Said::NotConverted(e),
            asked: Words::new(),
        },
    };
    (ks.par_iter()).map_init(Room::default, one).collect()
}

/// What the check of `k` is given at `level`, or why it isn't converted.
pub fn at(g: &Game, k: u32, level: Level) -> Result<View, String> {
    Ok(match level {
        Level::Values => view(g, crate::lift::values(g, k)?, None),
        Level::Tree => {
            let l = crate::lift::lift(g, k)?;
            view(g, l.values, Some(&l.tree))
        }
    })
}

/// [`check::check`] of one function alone.
pub fn check(g: &Game, f: &Fun, base: &mut Mem, runs: usize, seed: u64, side: Side) -> Verdict {
    let w = whole(g);
    let w = World::new(&w, &g.devices.words);
    check::check((&w, &view(g, f, None)), base, runs, seed, side)
}

/// The same of its tree.
pub fn check_tree(
    g: &Game,
    (f, p): (&Fun, &Prog),
    base: &mut Mem,
    runs: usize,
    seed: u64,
    side: Side,
) -> Verdict {
    let w = whole(g);
    let w = World::new(&w, &g.devices.words);
    check::check((&w, &view(g, f, Some(p))), base, runs, seed, side)
}
