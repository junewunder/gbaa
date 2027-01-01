//! Which functions a build takes from here and which stay in today's form,
//! for as long as there are two lifters. Only what the check holds right is
//! taken, leaning on no more than what the decompilation or a person says.

use crate::check::{Level, Said, all, by_pointer};
use crate::game::Game;
use crate::mem::Mem;
use crate::value::{Fun, Op, To};
use analysis::ir::Op as Code;
use codegen::func::{ExitInfo, Func, Plan, exits};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// Why a function stays as it is.
pub type Why = String;

/// What is said of one function.
pub struct Form {
    pub k: u32,
    /// `None` if it is taken.
    pub stays: Option<Why>,
    /// What the check didn't see of one that is taken. Should a build with it
    /// go wrong, these are the first to look at.
    pub unseen: Vec<&'static str>,
}

/// What the holes file of today's lift says of places in the code.
#[derive(Default)]
pub struct Holes {
    /// The calls through a pointer that it gives a register to pass.
    pub passes: BTreeSet<u32>,
    /// The loads it lets read where nothing is, which only today's form can.
    pub open: BTreeSet<u32>,
}

/// Each of `ks`.
pub fn forms(g: &Game, ks: &[u32], runs: usize, holes: &Holes) -> Vec<Form> {
    let said = all(g, ks, Level::Tree, runs, &Mem::new(g.rom));
    let to = callees(g);
    let hands = hands_on(g, &holes.passes, &to);
    let gives = gives_more(g);
    let one = |(k, s): &(u32, Said)| {
        let why = if hands.contains(k) {
            Some("is between a register and who reads it as it came")
        } else if gives.contains(k) {
            Some("is called for more than a result in r0")
        } else if holes.open.iter().any(|&a| holds(&g.blocks[k], a)) {
            Some("loads from where nothing is")
        } else {
            None
        };
        form(g, *k, s, why)
    };
    said.par_iter().map(one).collect()
}

/// Whether the instruction at `a` is the function's.
fn holds(f: &Func, a: u32) -> bool {
    f.blocks.values().any(|b| b.insns.iter().any(|i| i.0 == a))
}

/// Whom each function calls or goes on in, by its code: what isn't converted
/// calls too.
fn callees(g: &Game) -> BTreeMap<u32, BTreeSet<u32>> {
    let of = |(&k, f): (&u32, &Func)| {
        let ends = f.blocks.values().flat_map(|b| exits(g.ctx, b));
        let to = ends.filter_map(|e| match e.plan {
            Plan::Call { target, .. } | Plan::Static(target) | Plan::Rekey(target) => Some(target),
            Plan::Dynamic { target, .. } => target,
            _ => None,
        });
        let to = to.filter(|t| !f.blocks.contains_key(t) || *t == k);
        (k, to.filter(|t| g.blocks.contains_key(t)).collect())
    };
    g.blocks.iter().map(of).collect()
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
fn hands_on(g: &Game, sites: &BTreeSet<u32>, to: &BTreeMap<u32, BTreeSet<u32>>) -> BTreeSet<u32> {
    let mut from: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for (&k, all) in to {
        for &t in all {
            from.entry(t).or_default().insert(k);
        }
    }
    let passes = |at: u32| sites.contains(&at) || sites.contains(&(at + 2));
    let reads = |k: u32| {
        let sum = g.sums.get(k);
        sum.is_none_or(|s| s.takes != 0 || s.ip.is_some())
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

/// r1-r3 and r12, a bit each: what a call may leave besides its result.
const MORE: u16 = 1 << 1 | 1 << 2 | 1 << 3 | 1 << 12;

/// The functions that code written by hand calls for what they leave in
/// other registers than r0, which is all that one made here gives: those
/// that a caller reads one from, and whom they have it from in turn.
fn gives_more(g: &Game) -> BTreeSet<u32> {
    // Each function's registers that are read after it returns.
    let mut read: BTreeMap<u32, u16> = BTreeMap::new();
    for (&k, s) in &g.sums.by_entry {
        *read.entry(k).or_default() |=
            (s.read_after | s.forwarded_after) & MORE | (s.gives as u16) << 4;
        for (&t, &r) in &s.read_foreign {
            *read.entry(t).or_default() |= r as u16 & MORE;
        }
        for (&t, &r) in &s.gives_foreign {
            *read.entry(t).or_default() |= (r as u16) << 4;
        }
    }
    let mut todo: Vec<u32> = g.blocks.keys().copied().collect();
    while let Some(k) = todo.pop() {
        for (t, r) in left(g, k, read.get(&k).copied().unwrap_or(0)) {
            let was = read.entry(t).or_default();
            if r & !*was != 0 {
                *was |= r;
                if g.blocks.contains_key(&t) {
                    todo.push(t);
                }
            }
        }
    }
    read.into_iter().filter(|x| x.1 != 0).map(|x| x.0).collect()
}

/// Whom `k` calls or goes on in, and the registers it has from each that
/// are read after: by its callers, who read `after`, and by itself if it
/// isn't converted. One that is reads nothing a call leaves but its result.
fn left(g: &Game, k: u32, after: u16) -> BTreeMap<u32, u16> {
    let f = &g.blocks[&k];
    let reads = if crate::lift::values(g, k).is_err() {
        MORE
    } else {
        0
    };
    let mut ends = Ends {
        g,
        f,
        reads,
        after,
        live: BTreeMap::new(),
        left: BTreeMap::new(),
    };
    if reads | after == 0 {
        return ends.left;
    }
    let all = f.blocks.iter().rev();
    let all: Vec<_> = all.map(|(&b, gb)| (b, gb, exits(g.ctx, gb))).collect();
    loop {
        let was = ends.live.clone();
        for (b, gb, out) in &all {
            let (mut now, mut out) = (0, out.iter().rev());
            for x in gb.block.insts.iter().rev() {
                match x.op {
                    Code::SetReg(r, _) if x.guard.is_none() => now &= !(1 << r.index()),
                    Code::GetReg(r) => now |= 1 << r.index() & reads,
                    Code::Exit(_) => {
                        let then = ends.before(out.next().expect("as many exits"));
                        now = then | if x.guard.is_some() { now } else { 0 };
                    }
                    _ => {}
                }
            }
            ends.live.insert(*b, now);
        }
        if ends.live == was {
            return ends.left;
        }
    }
}

/// What [`left`] finds.
struct Ends<'a> {
    g: &'a Game,
    f: &'a Func,
    /// What it reads by itself, and its callers after it.
    reads: u16,
    after: u16,
    /// What is read from each block on.
    live: BTreeMap<u32, u16>,
    left: BTreeMap<u32, u16>,
}

impl Ends<'_> {
    /// The registers read from an exit on.
    fn before(&mut self, e: &ExitInfo) -> u16 {
        match (e.plan, e.ret) {
            (Plan::Call { target, ret }, _) => self.call(Some(target), ret),
            (Plan::CallVia { ret, .. }, _) => self.call(None, ret),
            (Plan::Dynamic { target, .. }, Some(ret)) => self.call(target, ret),
            (Plan::Static(t) | Plan::Rekey(t), _)
            | (
                Plan::Dynamic {
                    target: Some(t), ..
                },
                _,
            ) => self.on(t),
            (Plan::Dynamic { .. }, None) => {
                if let Some(all) = self.g.ctx.table_targets(e.at, e.thumb) {
                    return all.iter().fold(0, |n, &t| n | self.on(t));
                }
                let sum = self.g.sums.get(self.f.entry);
                match sum.is_some_and(|s| s.lr_returns.contains(&e.at)) {
                    true => self.after,
                    // Into what isn't known.
                    false => self.after | self.reads,
                }
            }
            (Plan::Swi { next }, _) => self.on(next) | self.reads & 0b1110,
            (Plan::Undefined { .. } | Plan::Unwind, _) => 0,
        }
    }

    /// From `t` on, which may be another function.
    fn on(&mut self, t: u32) -> u16 {
        if self.f.blocks.contains_key(&t) {
            return self.live.get(&t).copied().unwrap_or(0);
        }
        *self.left.entry(t).or_default() |= self.after;
        self.takes(Some(t))
    }

    /// From a call on.
    fn call(&mut self, to: Option<u32>, ret: u32) -> u16 {
        let then = self.on(ret);
        let sum = to.and_then(|t| self.g.sums.get(t));
        if let Some(t) = to {
            let sets = sum.map_or(!0, |s| s.changes) | MORE;
            *self.left.entry(t).or_default() |= then & sets;
        }
        then & !(MORE | 1) | self.takes(to)
    }

    /// What it may pass on to `to`.
    fn takes(&self, to: Option<u32>) -> u16 {
        let sum = to.and_then(|t| self.g.sums.get(t));
        let takes = sum.map_or(MORE, |s| {
            s.params as u16 | if s.ip.is_some() { 1 << 12 } else { 0 }
        });
        takes & self.reads
    }
}

fn form(g: &Game, k: u32, s: &Said, needs: Option<&str>) -> Form {
    let stays = |why: String| Form {
        k,
        stays: Some(why),
        unseen: vec![],
    };
    let v = match s {
        Said::NotConverted(e) => return stays(format!("not converted: {e}")),
        Said::NoRun(_) => return stays("no run to compare".into()),
        Said::Differs(_) => return stays("differs".into()),
        Said::AgreesIf(v) if !v.sure => return stays("agrees only if a guess is right".into()),
        Said::AgreesIf(v) | Said::Agrees(v) => v,
    };
    if v.rests.iter().any(|r| r.1 == "differs") {
        return stays("calls one that differs".into());
    }
    if let Some(why) = needs {
        return stays(why.into());
    }
    if g.values[&k].as_ref().is_ok_and(unpacks) {
        return stays("takes as long as its place in the cartridge says".into());
    }
    let printed = crate::lift::lift(g, k).map(|l| crate::lift::text(g, &l));
    if !printed.is_ok_and(|t| t.faults.is_empty()) {
        return stays("its print isn't what was checked".into());
    }
    let unseen = [
        (!v.unreached.is_empty(), "code no run reached"),
        (v.runs == 0 && v.ends, "no run to its end"),
        (v.spent, "stopped early"),
    ];
    Form {
        k,
        stays: None,
        unseen: unseen.iter().filter(|x| x.0).map(|x| x.1).collect(),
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
