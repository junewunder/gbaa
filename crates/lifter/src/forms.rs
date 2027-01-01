//! Which functions a build takes from here and which stay in today's form,
//! for as long as there are two lifters. Only what the check holds right is
//! taken, leaning on no more than what the decompilation or a person says.

use crate::check::{Level, Said, all, by_pointer};
use crate::game::Game;
use crate::mem::Mem;
use crate::value::{Bin, Fun, Op, To, V};
use analysis::ir::Op as Code;
use armv4t::decode::Cond;
use armv4t::idle::regs;
use codegen::func::{ExitInfo, Func, GBlock, Plan, exits};
use codegen::saves::Summary;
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
    let (gives, reads) = gives_more(g);
    let one = |(k, s): &(u32, Said)| {
        let why = if hands.contains(k) {
            Some("is between a register and who reads it as it came")
        } else if gives.contains(k) {
            Some("is called for more than a result in r0")
        } else if reads.contains(k) {
            Some("reads more of what a call leaves than a result in r0")
        } else if holes.open.iter().any(|&a| holds(&g.blocks[k], a)) {
            Some("loads from where nothing is")
        } else {
            None
        };
        form(g, *k, s, why)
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
            return out;
        }
    }
}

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
    args.retain(|x, of| of.is_some() && !gone.contains(x) && !g.held.contains(&x.0));
    loop {
        let out: BTreeSet<Param> = args.keys().copied().collect();
        let is = |x: &Param| out.contains(x) || g.values[&x.0].is_err();
        args.retain(|_, of| of.as_ref().is_some_and(|of| of.iter().all(is)));
        if args.len() == out.len() {
            return out.into_iter().map(|x| x.0).collect();
        }
    }
}

/// Whether the instruction at `a` is the function's.
fn holds(f: &Func, a: u32) -> bool {
    f.blocks.values().any(|b| b.insns.iter().any(|i| i.0 == a))
}

/// The exits of a block, a call through a register that it sets to a
/// function's address as one of that function.
fn ends(g: &Game, gb: &GBlock) -> Vec<ExitInfo> {
    let mut out = exits(g.ctx, gb);
    for e in &mut out {
        let Plan::CallVia { reg, ret, .. } = e.plan else {
            continue;
        };
        let insts = &gb.block.insts;
        let set = insts[..e.index].iter().rev().find_map(|x| match x.op {
            Code::SetReg(r, v) if r == reg => Some(v),
            _ => None,
        });
        if let Some(Code::Const(c) | Code::Pool(c)) = set.map(|v| insts[v.index()].op)
            && g.blocks.contains_key(&c)
        {
            e.plan = Plan::Call { target: c, ret };
        }
    }
    out
}

/// Whom each function calls or goes on in, by its code: what isn't converted
/// calls too.
fn callees(g: &Game) -> BTreeMap<u32, BTreeSet<u32>> {
    let of = |(&k, f): (&u32, &Func)| {
        let ends = f.blocks.values().flat_map(|b| ends(g, b));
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
    // Code in RAM that it jumps into has its callers' registers.
    let in_ram = |s: &Summary| s.foreign.iter().any(|(t, r)| t >> 24 < 8 && *r != 0);
    let reads = |k: u32| {
        let sum = g.sums.get(k);
        sum.is_none_or(|s| s.takes != 0 || s.ip.is_some() || in_ram(s))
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

/// The registers of [`MORE`] that each function gives for someone to read:
/// it sets one, or calls who does, doesn't look at it again, and returns.
/// One that isn't converted gives all it sets.
fn gives(g: &Game) -> BTreeMap<u32, u16> {
    let all: Vec<(u32, u16, BTreeMap<u32, u16>)> = (g.blocks.par_iter())
        .map(|(&k, f)| {
            let (sets, calls) = sets(g, k, f);
            (k, sets, calls)
        })
        .collect();
    let mut out: BTreeMap<u32, u16> = all.iter().map(|x| (x.0, x.1)).collect();
    loop {
        let was = out.clone();
        for (k, _, calls) in &all {
            let from = calls.iter().map(|(t, r)| r & was.get(t).unwrap_or(&0));
            *out.get_mut(k).expect("each has an entry") |= from.fold(0, |a, b| a | b);
        }
        if out == was {
            return out;
        }
    }
}

/// What `k` sets itself for [`gives`], and what comes back from it as each
/// of those it calls left it.
fn sets(g: &Game, k: u32, f: &Func) -> (u16, BTreeMap<u32, u16>) {
    let mut back = Ends::new(g, f, Reads::default(), MORE);
    let reads = Reads {
        own: MORE,
        passes: MORE,
        blind: 0,
    };
    let mut read = Ends::new(g, f, reads, 0);
    let hand = crate::lift::values(g, k).is_err();
    let all: Vec<_> = f
        .blocks
        .iter()
        .map(|(b, gb)| (b, gb, ends(g, gb)))
        .collect();
    loop {
        let was = (back.live.clone(), read.live.clone());
        let mut sets = 0;
        for (b, gb, outs) in all.iter().rev() {
            let (mut now, mut then) = (0, 0);
            for (at, i) in gb.insns.iter().rev() {
                for e in outs.iter().rev().filter(|e| e.at == *at) {
                    let may = gb.block.insts[e.index].guard.is_some();
                    let or = |x: u16| if may { x } else { 0 };
                    now = back.before(e) | or(now);
                    then = read.before(e) | or(then);
                }
                let (uses, defs) = regs(i);
                sets |= defs & now & if hand { !0 } else { !then };
                if i.cond() == Cond::Al {
                    (now, then) = (now & !defs, then & !defs);
                }
                then |= uses & MORE;
            }
            back.live.insert(**b, now);
            read.live.insert(**b, then);
        }
        if was == (back.live.clone(), read.live.clone()) {
            return (sets, back.left);
        }
    }
}

/// The functions that are called for what they leave in other registers
/// than r0, which is all that one made here gives: those that a caller reads
/// one from, or passes one on from that was meant to be read, and whom they
/// have it from in turn. And those who read one: here it would be a value
/// that nothing sets.
fn gives_more(g: &Game) -> (BTreeSet<u32>, BTreeSet<u32>) {
    // Each function's registers that are read after it returns, and those
    // that are only passed on.
    let mut read: BTreeMap<u32, u16> = BTreeMap::new();
    let mut passed: BTreeMap<u32, u16> = BTreeMap::new();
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
    // What is passed on may be what the other never looks at: only what was
    // left to be read counts.
    let gives = gives(g);
    let meant = |t: u32, r: u16| r & gives.get(&t).unwrap_or(&MORE);
    let own = |k: u32| {
        let reads = |own, passes, blind| Reads { own, passes, blind };
        let read = left(g, k, 0, reads(MORE, 0, 0)).into_iter();
        let passed = left(g, k, 0, reads(0, MORE, MORE)).into_iter();
        let some = |x: &(u32, u16)| x.1 != 0;
        let read: Vec<_> = read.filter(some).collect();
        let passed: Vec<_> = passed.map(|(t, r)| (t, meant(t, r))).filter(some).collect();
        (k, read, passed)
    };
    let own: Vec<_> = g.blocks.par_iter().map(|(&k, _)| own(k)).collect();
    let mut who = BTreeSet::new();
    for (k, r, p) in own {
        if !r.is_empty() || !p.is_empty() {
            who.insert(k);
        }
        for (t, r) in r {
            *read.entry(t).or_default() |= r;
        }
        for (t, r) in p {
            *passed.entry(t).or_default() |= r;
        }
    }
    comes_from(g, &mut read, &|_, r| r);
    comes_from(g, &mut passed, &meant);
    let of = read.into_iter().chain(passed);
    (of.filter(|x| x.1 != 0).map(|x| x.0).collect(), who)
}

/// Adds whom each has the registers from that are wanted of it, as far as
/// `counts`.
fn comes_from(g: &Game, of: &mut BTreeMap<u32, u16>, counts: &dyn Fn(u32, u16) -> u16) {
    let mut todo: Vec<u32> = of.keys().copied().collect();
    while let Some(k) = todo.pop() {
        let after = of[&k];
        if after == 0 || !g.blocks.contains_key(&k) {
            continue;
        }
        for (t, r) in left(g, k, after, Reads::default()) {
            let was = of.entry(t).or_default();
            let r = counts(t, r);
            if r & !*was != 0 {
                *was |= r;
                todo.push(t);
            }
        }
    }
}

/// Whom `k` calls or goes on in, and the registers it has from each that
/// are read after: by its callers, who read `after`, and as `reads` says.
fn left(g: &Game, k: u32, after: u16, reads: Reads) -> BTreeMap<u32, u16> {
    let f = &g.blocks[&k];
    let mut of = Ends::new(g, f, reads, after);
    let all = f.blocks.iter().rev();
    let all: Vec<_> = all.map(|(&b, gb)| (b, gb, ends(g, gb))).collect();
    loop {
        let was = of.live.clone();
        for (b, gb, out) in &all {
            let (mut now, mut out) = (0, out.iter().rev());
            for x in gb.block.insts.iter().rev() {
                match x.op {
                    Code::SetReg(r, _) if x.guard.is_none() => now &= !(1 << r.index()),
                    Code::GetReg(r) => now |= 1 << r.index() & reads.own,
                    Code::Exit(_) => {
                        let then = of.before(out.next().expect("as many exits"));
                        now = then | if x.guard.is_some() { now } else { 0 };
                    }
                    _ => {}
                }
            }
            of.live.insert(*b, now);
        }
        if of.live == was {
            return of.left;
        }
    }
}

/// Which registers count as read, of those that a call left.
#[derive(Clone, Copy, Default)]
struct Reads {
    /// By its own code.
    own: u16,
    /// By a function that it then calls.
    passes: u16,
    /// Where it goes on in what isn't known.
    blind: u16,
}

/// What [`left`] finds.
struct Ends<'a> {
    g: &'a Game,
    f: &'a Func,
    reads: Reads,
    /// What is read after it returns.
    after: u16,
    /// What is read from each block on.
    live: BTreeMap<u32, u16>,
    left: BTreeMap<u32, u16>,
}

impl<'a> Ends<'a> {
    fn new(g: &'a Game, f: &'a Func, reads: Reads, after: u16) -> Self {
        let (live, left) = Default::default();
        Ends {
            g,
            f,
            reads,
            after,
            live,
            left,
        }
    }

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
                    false => self.after | self.reads.blind,
                }
            }
            (Plan::Swi { next }, _) => self.on(next) | self.reads.blind & 0b1110,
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
        // What it leaves as it came was there before.
        let kept = sum.map_or(self.reads.blind, |s| {
            let kept = |i: usize| s.exit[i].entry as u16;
            kept(1) << 1 | kept(2) << 2 | kept(3) << 3 | kept(4) << 12
        });
        then & (!(MORE | 1) | kept) | self.takes(to)
    }

    /// What it may pass on to `to`.
    fn takes(&self, to: Option<u32>) -> u16 {
        let sum = to.and_then(|t| self.g.sums.get(t));
        sum.map_or(self.reads.blind, |s| {
            let ip = if s.ip.is_some() { 1 << 12 } else { 0 };
            (s.params as u16 | ip) & self.reads.passes
        })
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
    let void = g.sigs[&k].ret == 0 && g.sums.get(k).is_some_and(|s| s.read_after & 1 != 0);
    let unseen = [
        (!v.unreached.is_empty(), "code no run reached"),
        (v.runs == 0 && v.ends, "no run to its end"),
        (v.spent, "stopped early"),
        (void, "a caller reads r0 of one said to return nothing"),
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
