//! Which functions a build takes from here and which stay in today's form,
//! for as long as there are two lifters. Only what the check holds right is
//! taken, leaning on no more than what the decompilation or a person says.

use crate::check::{Level, Said, by_pointer};
use crate::game::Game;
pub use crate::left::reads_of;
use crate::left::{Left, Standins, callees, left};
use crate::lift::lift;
use crate::value::{Bin, Fun, Op, To, V};
use crate::views::view;
use crate::{verdicts, waits};
use codegen::func::Func;
use codegen::saves::Summary;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Why a function stays as it is.
pub type Why = String;

/// What is said of one function.
pub struct Form {
    pub k: u32,
    /// `None` if it is taken.
    pub stays: Option<Why>,
    /// Which print of it was run ([`print_of`]), or [`UNRUN`].
    pub print: String,
    /// What the check didn't see of one that is taken. Should a build with it
    /// go wrong, these are the first to look at.
    pub unseen: Vec<String>,
}

/// What is known of a game from elsewhere.
#[derive(Default)]
pub struct Told {
    /// The calls through a pointer that the holes file of today's lift gives
    /// a register to pass.
    pub passes: BTreeSet<u32>,
    /// The loads it lets read where nothing is, which only today's form can.
    pub open: BTreeSet<u32>,
    /// The functions it has code written by hand for, and those of them that
    /// read where their caller goes on.
    pub standins: Standins,
    pub lr: BTreeSet<u32>,
    /// What [`crate::text`] said of each function's print, by its address, if
    /// it was asked, and of which print ([`print_of`]).
    pub text: Option<BTreeMap<u32, (String, String)>>,
}

impl Told {
    /// Adds what the file of [`crate::text`] says.
    pub fn read_text(&mut self, said: &str) -> Result<(), String> {
        let text = self.text.get_or_insert_default();
        for l in said.lines() {
            let line = l.split_once(' ').and_then(|(at, rest)| {
                let k = u32::from_str_radix(at.strip_prefix("0x")?, 16).ok()?;
                let (print, v) = rest.split_once(' ')?;
                is_print(print).then(|| (k & !1, (print.to_string(), v.to_string())))
            });
            let (k, said) = line.ok_or_else(|| format!("not `0xADDRESS PRINT said`: {l:?}"))?;
            text.insert(k, said);
        }
        Ok(())
    }
}

/// How long [`print_of`] is.
const PRINT: usize = 16;

fn is_print(p: &str) -> bool {
    p.len() == PRINT && p.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Which print of a function one is: a digest of its text, and of the tree
/// that the text is run beside, which has where each of its names is.
pub fn print_of(g: &Game, k: u32) -> Option<String> {
    let l = lift(g, k).ok()?;
    let text = crate::lift::text(g, &l).text;
    let id = verdicts::of(&(text, view(g, l.values, Some(&l.tree))));
    Some(verdicts::name(&id)[..PRINT].to_string())
}

/// What a list has for a print that nobody ran.
pub const UNRUN: &str = "unrun";

/// Which facts a folder has: a digest of its files, or [`NO_FACTS`].
pub fn facts_of(dir: Option<&Path>) -> std::io::Result<String> {
    let mut files = vec![];
    for f in dir.map_or(Ok(vec![]), |d| std::fs::read_dir(d)?.collect())? {
        if f.path().extension().is_some_and(|e| e == "toml") {
            files.push((f.file_name(), std::fs::read(f.path())?));
        }
    }
    files.sort();
    Ok(match files[..] {
        [] => NO_FACTS.into(),
        _ => verdicts::name(&verdicts::of(&files))[..PRINT].into(),
    })
}

/// What [`facts_of`] says where there are none.
pub const NO_FACTS: &str = "none";

/// What a list starts with: the facts it was made with.
pub const FACTS: &str = "facts: ";

/// Each of `ks`.
pub fn forms(g: &Game, ks: &[u32], runs: usize, told: &Told) -> Vec<Form> {
    held(g, ks, runs, told, None)
}

/// The same, where all that isn't on `list` stays, and what is another print
/// now than the one it has there.
fn held(g: &Game, ks: &[u32], runs: usize, told: &Told, list: Option<&List>) -> Vec<Form> {
    let said = verdicts::all(g, ks, Level::Tree, runs);
    let to = callees(g);
    let hands = hands_on(g, told, &to);
    let left = left(g, &told.standins);
    let spoiled = spoiled(g, &told.standins, &to);
    let is = |k: u32, print: &str| print_of(g, k).is_some_and(|p| p == print);
    // What was said of another print than this is nothing said.
    let text = |k: u32| {
        let said = told.text.as_ref()?.get(&(k & !1));
        let said = said.filter(|(print, _)| is(k, print));
        Some(said.map_or(("", ""), |(print, said)| (print, said)))
    };
    let one = |(k, s): &(u32, Said)| {
        let ran = text(*k);
        let on = list.map(|l| l.get(&(k & !1)));
        let why = if told.standins.contains_key(k) {
            Some("has a stand-in")
        } else if hands.contains(k) {
            Some("is between a register and who reads it as it came")
        } else if left.gives.contains(k) {
            Some("is called for more than a result in r0")
        } else if left.reads.contains(k) {
            Some("reads more of what a call leaves than a result in r0")
        } else if spoiled.contains(k) {
            Some("calls one that doesn't give a register back")
        } else if to[k].iter().any(|t| passes_less(g, told, *t)) {
            Some("passes a stand-in fewer than it reads")
        } else if !to[k].is_disjoint(&told.lr) && crate::bridge::goes_on(g, *k, &told.lr).is_err() {
            Some("goes on in one that reads where it was called, and no call says")
        } else if told.open.iter().any(|&a| holds(&g.blocks[k], a)) {
            Some("loads from where nothing is")
        } else if ran.is_some_and(|t| t.1.starts_with("differs")) {
            Some("its text does otherwise than what was checked")
        } else if ran.is_some_and(|t| !t.1.starts_with("same")) {
            Some("nobody ran its text")
        } else if on == Some(None) {
            Some("isn't listed")
        } else if ran.is_none() && on.flatten().is_some_and(|p| p == UNRUN) {
            Some("nobody ran its text")
        } else if on.flatten().is_some_and(|p| p != UNRUN && !is(*k, p)) {
            Some("its text was never run: it is another than when it was listed")
        } else {
            None
        };
        let mut form = form(g, *k, s, why);
        if form.stays.is_none() && left.passed.contains(k) {
            form.unseen
                .push("leaves a register that is passed on".into());
        }
        match ran {
            Some((print, _)) => form.print = print.into(),
            None if form.stays.is_none() => form.unseen.push("nobody ran its text".into()),
            None => {}
        }
        form
    };
    let mut out: Vec<Form> = said.par_iter().map(one).collect();
    // Today's form borrows a caller's local where it can, which no address
    // stands in for.
    let lent = lent(g);
    loop {
        let stay = out.iter().filter(|f| f.stays.is_some());
        let stay: BTreeSet<u32> = stay.map(|f| f.k).filter(|k| lent.contains(k)).collect();
        let mut more = false;
        for f in out.iter_mut().filter(|f| f.stays.is_none()) {
            if to[&f.k].iter().any(|t| stay.contains(t)) {
                f.stays = Some("calls one that borrows its caller's local".into());
                f.unseen.clear();
                more = true;
            }
        }
        if !more {
            hung(&mut out, &left);
            return out;
        }
    }
}

/// Whether today's form has a stand-in for `t` that reads an argument which
/// no call in print has.
fn passes_less(g: &Game, told: &Told, t: u32) -> bool {
    let reads = told.standins.get(&t).copied().flatten();
    reads.is_some_and(|r| 32 - r.leading_zeros() as usize > g.sigs[&t].params.len())
}

/// Notes each two calls where it may matter what one leaves: of the function
/// that both are in, or if that stays, which goes on as the machine does, of
/// those the first may call.
fn hung(all: &mut [Form], left: &Left) {
    let new: BTreeSet<u32> = all
        .iter()
        .filter(|f| f.stays.is_none())
        .map(|f| f.k)
        .collect();
    let mut at: BTreeMap<u32, BTreeSet<(u32, u32)>> = BTreeMap::new();
    for (k, hangs) in &left.hangs {
        for h in hangs {
            let who: Vec<u32> = match &h.by {
                _ if new.contains(k) => vec![*k],
                Some(by) => by.iter().copied().collect(),
                None => {
                    let any = left.held.iter().filter(|x| x.1 & h.regs != 0);
                    any.map(|x| *x.0).collect()
                }
            };
            for k in who {
                at.entry(k).or_default().insert((h.left, h.to));
            }
        }
    }
    for f in all.iter_mut().filter(|f| f.stays.is_none()) {
        let Some(at) = at.get(&f.k) else { continue };
        let (from, to) = at.first().unwrap();
        let more = match at.len() {
            1 => String::new(),
            n => format!(" and {} more", n - 1),
        };
        f.unseen.push(format!(
            "what the call at {from:#010x} leaves in r1 to r3 is there at the one at {to:#010x}{more}"
        ));
    }
}

/// How many runs a list of them is made with, and held to.
pub const RUNS: usize = 16;

/// The functions a list takes, and which print of each was run
/// ([`print_of`]), or [`UNRUN`].
pub type List = BTreeMap<u32, String>;

/// How a list has one that is taken.
pub fn how(f: &Form) -> String {
    match &f.stays {
        Some(why) => why.clone(),
        None if f.unseen.is_empty() => format!("new {}", f.print),
        None => format!("new {} ({})", f.print, f.unseen.join(", ")),
    }
}

/// The facts that a list, one that `gbaa-read forms` wrote, was made with
/// ([`facts_of`]), and what it takes.
pub fn listed(list: &str) -> Result<(&str, List), String> {
    let mut lines = list.lines();
    let facts = lines.next().and_then(|l| l.strip_prefix(FACTS));
    let facts = facts.ok_or(format!("it doesn't start with `{FACTS}`"))?;
    let mut new = List::new();
    for l in lines {
        let at = l.split_once(": ").and_then(|(f, how)| {
            let (at, name) = f.split_once(' ')?;
            let at = at.strip_prefix("0x").filter(|a| a.len() == 8)?;
            let at = u32::from_str_radix(at, 16).ok()?;
            (!name.is_empty() && !how.is_empty()).then_some((at, how))
        });
        let (at, how) = at.ok_or_else(|| format!("not `0xADDRESS NAME: how`: {l:?}"))?;
        if how == "new" || how.starts_with("new ") {
            let print = how[3..].trim_start().split(' ').next();
            let print = print.filter(|p| *p == UNRUN || is_print(p));
            let print = print.ok_or_else(|| {
                format!("it doesn't say which print was run: make it anew with `forms`: {l:?}")
            })?;
            new.insert(at, print.into());
        }
    }
    match new.is_empty() {
        true => Err("it takes no function".into()),
        false => Ok((facts, new)),
    }
}

/// Those of a list that this lifter would still take, and why not the others:
/// a list is older than the lifter that reads it.
pub fn still(g: &Game, list: &List, told: &Told) -> (Vec<u32>, Vec<(u32, Why)>) {
    // One that isn't listed can keep another from being taken.
    let ks: Vec<u32> = g.blocks.keys().copied().collect();
    let mut left: BTreeSet<u32> = list.keys().copied().collect();
    let (mut take, mut not) = (vec![], vec![]);
    for f in held(g, &ks, RUNS, told, Some(list)) {
        if left.remove(&(f.k & !1)) {
            match f.stays {
                None => take.push(f.k),
                Some(why) => not.push((f.k, why)),
            }
        }
    }
    not.extend(left.into_iter().map(|k| (k, "no function is there".into())));
    (take, not)
}

/// How a loop of [`waits::endless`] is told of.
pub const ENDLESS: &str = "on what only time changes, with no wait";

/// A function and which of its parameters.
type Param = (u32, usize);

/// The functions that may borrow a caller's local in today's form: every
/// call gives one the address of a local, or what was borrowed so itself,
/// no pointer is to it, and it gives that on to none that it knows no name
/// of. Who isn't converted may lend anything.
fn lent(g: &Game) -> BTreeSet<u32> {
    // Each argument, and the parameters that have to be borrowed for it to
    // be: `None` where it is something else.
    let mut args: BTreeMap<Param, Option<Vec<Param>>> = BTreeMap::new();
    let mut gone: BTreeSet<Param> = BTreeSet::new();
    for (&k, f) in &g.values {
        let Ok(f) = f else { continue };
        let from = |a: V| {
            let (mut todo, mut seen, mut params) = (vec![a], BTreeSet::new(), vec![]);
            let mut own = false;
            while let Some(v) = todo.pop() {
                if !seen.insert(v) {
                    continue;
                }
                match &f.ops[v] {
                    Op::Sp(_) => own = true,
                    Op::Param(j) => params.push((k, *j)),
                    op @ (Op::Copy(_) | Op::Phi(_) | Op::Bin(Bin::Add, ..)) => {
                        todo.extend(op.uses())
                    }
                    _ => {}
                }
            }
            (own, params)
        };
        for &e in f.live_blocks().flat_map(|b| &f.blocks[b].effs) {
            match &f.ops[e] {
                Op::Call(To::Fn(t), all) => {
                    for (i, &a) in all.iter().enumerate() {
                        let (own, params) = from(a);
                        let of = args.entry((*t, i)).or_insert_with(|| Some(vec![]));
                        match of {
                            _ if !own && params.is_empty() => *of = None,
                            Some(of) => of.extend(params),
                            None => {}
                        }
                    }
                }
                Op::Call(_, all) => gone.extend(all.iter().flat_map(|&a| from(a).1)),
                _ => {}
            }
        }
    }
    let called: BTreeSet<Param> = args.keys().copied().collect();
    args.retain(|x, of| of.is_some() && !gone.contains(x) && !g.held.contains(&x.0));
    loop {
        let out: BTreeSet<Param> = args.keys().copied().collect();
        let is = |x: &Param| {
            out.contains(x)
                || !called.contains(x) && !gone.contains(x) && !g.held.contains(&x.0)
                || g.values[&x.0].is_err()
        };
        args.retain(|_, of| of.as_ref().is_some_and(|of| of.iter().all(is)));
        if args.len() == out.len() {
            return out.into_iter().map(|x| x.0).collect();
        }
    }
}

/// Who calls one that may not give r4-r11 or sp back. What is made here counts
/// on them. One that isn't converted gives them back if today's summary says
/// so and saw all of it; one that is, unless it has called such a one and
/// may pass that on. One with a stand-in gives them back whatever its code
/// does: a build runs the stand-in, which is given r0-r3 and a copy of sp and
/// has no more than r0-r3 to give, so its caller's others are out of its
/// reach. That is the machine's way too where it switches stacks: a task has
/// them back when it is resumed, from its own stack, and who resumed it when
/// the task yields or ends. A task that ends never comes back to ask.
fn spoiled(g: &Game, standins: &Standins, to: &BTreeMap<u32, BTreeSet<u32>>) -> BTreeSet<u32> {
    let seen = |k: u32| g.sums.get(k).is_some_and(|s| s.keeps && !s.stopped);
    let keeps = |k: u32| standins.contains_key(&k) || seen(k);
    let all = |(&k, to): (&u32, &BTreeSet<u32>)| (k, to | &calls(g, k));
    let to: Vec<(u32, BTreeSet<u32>)> = to.par_iter().map(all).collect();
    let of = g.values.iter().filter(|(k, f)| f.is_err() && !keeps(**k));
    let mut spoil: BTreeSet<u32> = of.map(|f| *f.0).collect();
    loop {
        let own = |to: &BTreeSet<u32>| !to.is_disjoint(&spoil);
        let out: BTreeSet<u32> = to.iter().filter(|(_, to)| own(to)).map(|x| x.0).collect();
        let was = spoil.len();
        spoil.extend(out.iter().filter(|k| !keeps(**k)));
        if spoil.len() == was {
            return out;
        }
    }
}

/// Whom `k` calls as it is converted: by name, or by one of several addresses.
fn calls(g: &Game, k: u32) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    let Ok(f) = &g.values[&k] else { return out };
    let (mut todo, mut seen) = (vec![], BTreeSet::new());
    for &e in f.live_blocks().flat_map(|b| &f.blocks[b].effs) {
        match &f.ops[e] {
            Op::Call(To::Fn(t), _) => _ = out.insert(*t),
            Op::Call(To::Ptr(p), _) => todo.push(*p),
            _ => {}
        }
    }
    while let Some(v) = todo.pop() {
        if !seen.insert(v) {
            continue;
        }
        match &f.ops[v] {
            Op::Const(c) => _ = out.insert(*c),
            op @ (Op::Copy(_) | Op::Phi(_)) => todo.extend(op.uses()),
            _ => {}
        }
    }
    out
}

/// Whether the instruction at `a` is the function's.
fn holds(f: &Func, a: u32) -> bool {
    f.blocks.values().any(|b| b.insns.iter().any(|i| i.0 == a))
}

/// `of` and all that `to` leads to from there.
fn reached(mut of: Vec<u32>, to: &BTreeMap<u32, BTreeSet<u32>>) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    while let Some(k) = of.pop() {
        if out.insert(k) {
            of.extend(to.get(&k).into_iter().flatten());
        }
    }
    out
}

/// The functions that may call one which reads r4-r12 as its caller left
/// them, or call one of these. Today's form passes the register all the way
/// down; what is made here passes arguments only.
fn hands_on(g: &Game, told: &Told, to: &BTreeMap<u32, BTreeSet<u32>>) -> BTreeSet<u32> {
    let mut from: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for (&k, all) in to {
        for &t in all {
            from.entry(t).or_default().insert(k);
        }
    }
    let passes = |at: u32| told.passes.contains(&at) || told.passes.contains(&(at + 2));
    // Code in RAM that it jumps into has its callers' registers.
    let in_ram = |s: &Summary| s.foreign.iter().any(|(t, r)| t >> 24 < 8 && *r != 0);
    let reads = |k: u32| {
        let sum = g.sums.get(k);
        // A stand-in is passed none either.
        let takes = |s: &Summary| s.takes != 0 || s.ip.is_some() || in_ram(s);
        let takes = !told.standins.contains_key(&k) && sum.is_none_or(takes);
        takes
            || g.values[&k].as_ref().is_ok_and(|f| {
                let live = f.live();
                let mut ops = f.ops.iter().zip(&live);
                ops.any(|(o, &live)| live && matches!(o, Op::Entry(4..=12)))
                    || by_pointer(f).any(|c| passes(c.0))
            })
    };
    let all = g.blocks.keys().copied();
    reached(all.filter(|&k| reads(k)).collect(), &from)
}

fn form(g: &Game, k: u32, s: &Said, needs: Option<&str>) -> Form {
    let stays = |why: String| Form {
        k,
        stays: Some(why),
        print: UNRUN.into(),
        unseen: vec![],
    };
    let v = match s {
        Said::NotConverted(e) => return stays(format!("not converted: {e}")),
        Said::NoRun(_) => return stays("no run to compare".into()),
        Said::Differs(_) => return stays("differs".into()),
        Said::AgreesIf(v) if v.not_set.is_some() => {
            return stays("uses what not every way sets".into());
        }
        Said::AgreesIf(v) if !v.sure => return stays("agrees only if a guess is right".into()),
        Said::AgreesIf(v) if v.unfilled.values().any(|by| !by) => {
            return stays("lends a callee that no run got through what not every way fills".into());
        }
        Said::AgreesIf(v) if !v.unfilled.is_empty() => {
            return stays("lends through a pointer what not every way fills".into());
        }
        Said::AgreesIf(v) | Said::Agrees(v) => v,
    };
    if v.rests.iter().any(|r| r.1 == "differs") {
        return stays("calls one that differs".into());
    }
    if let Some(why) = needs {
        return stays(why.into());
    }
    let odd = |k: u32| g.sigs.get(&k).is_some_and(|s| !crate::odd::plain(s));
    let calls = |o: &Op| matches!(o, Op::Call(To::Fn(k), _) if odd(*k));
    if odd(k) || (g.values[&k].as_ref()).is_ok_and(|f| f.ops.iter().any(calls)) {
        return stays("takes or gives what today's form has no place for".into());
    }
    if v.runs == 0 && v.ends {
        return stays("no run to its end".into());
    }
    if g.values[&k].as_ref().is_ok_and(unpacks) {
        return stays("takes as long as its place in the cartridge says".into());
    }
    let printed = crate::lift::lift(g, k).map(|l| crate::lift::text(g, &l));
    if !printed.is_ok_and(|t| t.faults.is_empty()) {
        return stays("its print isn't what was checked".into());
    }
    // Through a pointer today's form passes 0 in a register that it doesn't
    // see read.
    let sum = (g.sums.get(k)).filter(|s| !s.stopped && g.held.contains(&k));
    let mut params = g.sigs[&k].params.iter().take(4).enumerate();
    if params.any(|(i, p)| p.read() && sum.is_some_and(|s| s.params >> i & 1 == 0)) {
        return stays("reads an argument that today's form doesn't pass".into());
    }
    let void = g.sigs[&k].gives.is_empty() && g.sums.get(k).is_some_and(|s| s.read_after & 1 != 0);
    let assumed = g.values[&k].as_ref().map(|f| f.assumed.clone());
    let unseen = [
        (!v.unreached.is_empty(), "code no run reached"),
        (
            v.skipped().next().is_some(),
            "a way out of a branch no run took",
        ),
        (v.spent, "stopped early"),
        (!v.ends, "never comes back"),
        (v.carries > 0, "carries bytes nobody set"),
        (void, "a caller reads r0 of one said to return nothing"),
    ];
    let endless = g.values[&k].as_ref().map_or(vec![], waits::endless);
    let endless = (endless.iter()).map(|at| format!("loops at {at:#010x} {ENDLESS}"));
    Form {
        k,
        stays: None,
        print: UNRUN.into(),
        unseen: (unseen.iter().filter(|x| x.0).map(|x| x.1))
            .chain(assumed.unwrap_or_default())
            .map(String::from)
            .chain(endless)
            .collect(),
    }
}

/// Whether how long it takes goes by where it is: the BIOS unpacks from a
/// cartridge at the pace its caller's place sets.
fn unpacks(f: &Fun) -> bool {
    let mut all = f.live_blocks().flat_map(|b| &f.blocks[b].effs);
    all.any(|&e| matches!(f.ops[e], Op::Call(To::Swi(0x11 | 0x12), _)))
}

/// How many stay for each reason, the most first. What a reason says of one
/// function alone (a register, an address) is left out.
pub fn counts<'a>(all: impl Iterator<Item = &'a Why>) -> Vec<(String, usize)> {
    let mut n = BTreeMap::new();
    for w in all {
        let word = |w: &str| match w.contains(|c: char| c.is_ascii_digit()) {
            true => "..".to_string(),
            false => w.to_string(),
        };
        let kind: Vec<String> = w.split(' ').map(word).collect();
        *n.entry(kind.join(" ")).or_default() += 1;
    }
    let mut n: Vec<_> = n.into_iter().collect();
    n.sort_by_key(|x| std::cmp::Reverse(x.1));
    n
}
