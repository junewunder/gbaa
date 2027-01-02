//! What a call leaves besides a result in r0: other registers and the flags.
//! C has no word for it, so no function made here gives or reads any. Code
//! written by hand does both, and who takes part has to stay in today's form
//! ([`crate::forms`]).
//!
//! What a function made from C reads is known: nothing in it uses a value
//! that no one defines ([`crate::frame::holes`]). From a call before it, it
//! has the result, one word or two, and no more; an argument left out in C
//! is scratch, unless who set it did nothing else with it. What code written
//! by hand reads today's summary says.
//!
//! Not followed, but told of ([`Left::hangs`]), unless all that the later call
//! may be is known and none of it reads the register:
//! - what a call through a pointer takes of what one made from C left, but a
//!   result of two words; nor where one made from C only hands it on to such
//!   a call, as it came, who counts all that a call may take (`ClearChain` of
//!   the sound driver `m4a`, called with one argument);
//! - what a call through a pointer left, where it is there still at another.
//!   Who may have left it would be every function that a pointer is to.
//!
//! Nor is what a call through a pointer left where it is passed to one whose
//! summary stopped early.
//!
//! A function with a stand-in is never run: what the stand-in reads is asked
//! instead ([`reads_of`]).
//!
//! The junk that a function made here gives for these registers
//! ([`crate::bridge`]) is to show it if something does.

use crate::build::Swi;
use crate::facts::By;
use crate::game::Game;
use crate::value::{self, Fun, To, V};
use analysis::ir::{Inst, Op};
use analysis::program::ROM_BASE;
use armv4t::decode::{Cond, Instr, Reg};
use armv4t::idle::regs;
use codegen::func::{Func, GBlock, Plan, exits};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// A set of them: bit `n` for register `n`, and from bit 16 the flags.
type Regs = u32;
/// What a call may leave besides its result: r1-r3 and r12.
const MORE: Regs = 1 << 1 | 1 << 2 | 1 << 3 | 1 << 12;
/// What any may change.
const ANY: Regs = MORE | 1;
const FLAGS: Regs = 0xf << 16;

/// The functions with a stand-in, and what each reads ([`reads_of`]).
pub type Standins = BTreeMap<u32, Option<u32>>;

/// Who takes part.
pub struct Left {
    /// The functions whose callers read what they leave, or pass it on where
    /// it was left to be read, and whom they have it from in turn.
    pub gives: BTreeSet<u32>,
    /// Who reads it.
    pub reads: BTreeSet<u32>,
    /// Those that leave a register which is there still where a caller made
    /// from C calls through a pointer, or leaves that argument out.
    pub passed: BTreeSet<u32>,
    /// Where a call through a pointer may leave a register that is there
    /// still at another, by whom both are in.
    pub hangs: BTreeMap<u32, Vec<Hang>>,
    /// What each of those that a pointer is to may leave.
    pub held: BTreeMap<u32, u32>,
}

/// A register that the call at `left` may leave and the one at `to` get, both
/// through a pointer, by themselves or by whom they call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hang {
    pub left: u32,
    pub to: u32,
    /// Which registers, a bit each.
    pub regs: u32,
    /// Who may leave it, where all that the first may be is known.
    pub by: Option<BTreeSet<u32>>,
}

/// Which of r0-r3 a stand-in reads (`code` in the holes file), a bit each:
/// what it gives back as it came it doesn't look at. `None` where it does
/// more with them than name one.
pub fn reads_of(code: &str) -> Option<u32> {
    let lines = code.lines().map(|l| l.split("//").next().unwrap_or(""));
    let code: String = lines.collect::<Vec<_>>().join(" ");
    let mut body = code.split_once('{')?.1.replace("Ok(a)", "");
    if let Some((head, tail)) = body.rsplit_once("Ok([")
        && let Some((given, end)) = tail.split_once("])")
    {
        let same = |(i, x): (usize, &str)| match x.trim() == format!("a[{i}]") {
            true => String::new(),
            false => x.to_string(),
        };
        let given: Vec<String> = given.split(',').enumerate().map(same).collect();
        body = format!("{head}{} {end}", given.join(","));
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let (mut out, mut from) = (0, 0);
    while let Some(at) = body[from..].find(word).map(|n| n + from) {
        let end = body[at..].find(|c| !word(c)).map_or(body.len(), |n| n + at);
        from = end;
        if &body[at..end] != "a" || body[..at].ends_with('.') {
            continue;
        }
        let (i, _) = body[end..].strip_prefix('[')?.split_once(']')?;
        out |= 1 << i.trim().parse::<u32>().ok().filter(|i| *i < 4)?;
    }
    Some(out)
}

/// Where a block goes at one of its exits.
enum Way {
    /// Calls one of these, or something unknown too if so said, and comes
    /// back to the last.
    Call(Vec<u32>, bool, u32),
    /// Goes on at one of these.
    On(Vec<u32>),
    /// The BIOS's call of this number, and on.
    Bios(u8, u32),
    Return,
    /// Into what isn't known.
    Away,
    Nowhere,
}

/// An exit: which of the block's instructions it is, in both forms, and
/// whether the block may go on past it.
struct End {
    index: usize,
    at: u32,
    may: bool,
    way: Way,
}

fn ends(g: &Game, f: &Func, gb: &GBlock) -> Vec<End> {
    let insts = &gb.block.insts;
    // Only of a branch discovery says whether it is ever taken.
    let never = |t: u32, at: u32| {
        let branch =
            |i: &(u32, Instr)| i.0 == at && matches!(i.1, Instr::Branch { link: false, .. });
        t >= ROM_BASE && g.ctx.disc.never(t) && gb.insns.iter().any(branch)
    };
    let way = |e: &codegen::func::ExitInfo| match (e.plan, e.ret) {
        (Plan::Call { target, ret }, _) => Way::Call(vec![target], false, ret),
        (Plan::CallVia { reg, ret, .. }, _) => {
            let (mut to, all) = addresses(&insts[..e.index], reg);
            let found = to.len();
            to.retain(|t| g.blocks.contains_key(t));
            let all = all && found > 0 && to.len() == found;
            Way::Call(to, !all, ret)
        }
        (Plan::Dynamic { target, .. }, Some(ret)) => {
            Way::Call(target.into_iter().collect(), target.is_none(), ret)
        }
        (Plan::Static(t) | Plan::Rekey(t), _)
        | (
            Plan::Dynamic {
                target: Some(t), ..
            },
            _,
        ) => match never(t, e.at) {
            true => Way::Nowhere,
            false => Way::On(vec![t]),
        },
        (Plan::Dynamic { .. }, None) => match g.ctx_at(e.at).table_targets(e.at, e.thumb) {
            Some(all) => Way::On(all),
            None if returns(g, f, gb, e.at) => Way::Return,
            None => Way::Away,
        },
        (Plan::Swi { next }, _) => Way::Bios(g.ctx_at(e.at).read_swi(e.at, e.thumb), next),
        (Plan::Undefined { .. } | Plan::Unwind, _) => Way::Nowhere,
    };
    let all = exits(g.ctx_at(gb.key), gb);
    all.iter()
        .map(|e| End {
            index: e.index,
            at: e.at,
            may: insts[e.index].guard.is_some(),
            way: way(e),
        })
        .collect()
}

/// The addresses a register may hold after `insts`, and whether these are
/// all: back to where it is set for sure.
fn addresses(insts: &[Inst], reg: armv4t::sem::Reg) -> (Vec<u32>, bool) {
    let (mut out, mut all) = (vec![], true);
    for x in insts.iter().rev() {
        let Op::SetReg(r, v) = x.op else { continue };
        if r != reg {
            continue;
        }
        match insts[v.index()].op {
            Op::Const(c) | Op::Pool(c) => out.push(c),
            _ => all = false,
        }
        if x.guard.is_none() {
            return (out, all);
        }
    }
    (out, false)
}

/// Whether the jump at `at` goes back to the caller: to lr, or to a word
/// from the stack.
fn returns(g: &Game, f: &Func, gb: &GBlock, at: u32) -> bool {
    let sum = g.sums.get(f.entry);
    if sum.is_some_and(|s| s.lr_returns.contains(&at)) {
        return true;
    }
    let Some(i) = gb.insns.iter().position(|i| i.0 == at) else {
        return false;
    };
    match gb.insns[i].1 {
        Instr::Bx { rm: Reg::Lr, .. } | Instr::Block { rn: Reg::Sp, .. } => true,
        Instr::Bx { rm, .. } => {
            let mut before = gb.insns[..i].iter().rev();
            let set = before.find(|(_, i)| regs(i).1 >> rm as u8 & 1 != 0);
            matches!(set, Some((_, Instr::Block { rn: Reg::Sp, .. })))
        }
        _ => false,
    }
}

/// Whom each function calls or goes on in, by its code: what isn't converted
/// calls too.
pub fn callees(g: &Game) -> BTreeMap<u32, BTreeSet<u32>> {
    let of = |(&k, f): (&u32, &Func)| {
        let all = f.blocks.values().flat_map(|b| ends(g, f, b));
        let to = all.flat_map(|e| match e.way {
            Way::Call(to, ..) | Way::On(to) => to,
            _ => vec![],
        });
        let to = to.filter(|t| !f.blocks.contains_key(t) || *t == k);
        (k, to.filter(|t| g.blocks.contains_key(t)).collect())
    };
    g.blocks.iter().map(of).collect()
}

/// What a BIOS call leaves to be read besides its result: its division's
/// rest, and the quotient without a sign.
fn divided(n: u8) -> Regs {
    if matches!(n, 6 | 7) {
        1 << 1 | 1 << 3
    } else {
        0
    }
}

/// What a BIOS call may leave changed of r1-r3: its copies and what unpacks
/// use them to work with.
fn clobbers(n: u8) -> Regs {
    match n {
        0x06 | 0x07 | 0x0b | 0x0c | 0x0e..=0x18 => 1 << 1 | 1 << 2 | 1 << 3,
        0x05 => 1 << 1,
        0x0a => 1 << 1 | 1 << 3,
        _ => 0,
    }
}

/// The registers of [`ANY`] that each function may leave other than they
/// came, by itself or by whom it calls.
struct Sets {
    all: BTreeMap<u32, Regs>,
    /// Those left to be read: set and not looked at again, by itself or by
    /// one made from C that it calls; all, of code written by hand.
    meant: BTreeMap<u32, Regs>,
    /// Those that one called through a pointer leaves.
    unknown: BTreeMap<u32, Regs>,
}

impl Sets {
    fn of(g: &Game) -> Sets {
        let one = |(&k, f): (&u32, &Func)| (k, sets(g, f));
        let each: Vec<_> = g.blocks.par_iter().map(one).collect();
        let all = spread(&each, each.iter().map(|(k, s)| (*k, s.all)).collect());
        // What is left of a call of code written by hand C has no use for.
        let own = |(k, s): &(u32, Own)| (*k, if from_c(g, *k) { s.meant } else { 0 });
        let mut meant = spread(&each, each.iter().map(own).collect());
        for (k, r) in &mut meant {
            if !from_c(g, *k) {
                *r = all[k];
            }
        }
        let unknown = spread(&each, each.iter().map(|(k, s)| (*k, s.unknown)).collect());
        Sets {
            all,
            meant,
            unknown,
        }
    }
}

/// What a function leaves changed of r0-r3 and r12: a bit each.
pub fn changed(g: &Game) -> BTreeMap<u32, u32> {
    Sets::of(g).all
}

/// Adds to what each leaves what it has from those it calls.
fn spread(each: &[(u32, Own)], mut of: BTreeMap<u32, Regs>) -> BTreeMap<u32, Regs> {
    loop {
        let mut more = false;
        for (k, s) in each {
            let from = s.from.iter();
            let from = from.fold(0, |n, (t, r)| n | r & of.get(t).unwrap_or(&ANY));
            let own = of.get_mut(k).expect("each has an entry");
            more |= from & !*own != 0;
            *own |= from;
        }
        if !more {
            return of;
        }
    }
}

/// Whether nobody knows what it reads but by today's summary: ARM code, or
/// what isn't converted. What is uses nothing that it or C doesn't name
/// ([`crate::frame::holes`]).
fn by_hand(g: &Game, k: u32) -> bool {
    k & 1 == 0 || crate::lift::values(g, k).is_err()
}

/// Whether it looks to be made from C, where nobody can name what a call left
/// but its result. A BIOS call alone has kept it from being converted.
fn from_c(g: &Game, k: u32) -> bool {
    k & 1 != 0
        && match crate::lift::values(g, k) {
            Ok(_) => true,
            Err(why) => why.starts_with("BIOS "),
        }
}

/// What one function sets itself, and from whom it has the rest.
struct Own {
    all: Regs,
    meant: Regs,
    unknown: Regs,
    from: BTreeMap<u32, Regs>,
}

fn sets(g: &Game, f: &Func) -> Own {
    let none = BTreeMap::new();
    let mut back = Walk::new(g, f, &none, Reads::default(), ANY);
    // The same for what is looked at: by any it calls, for all one knows.
    let any = Reads {
        blind: ANY,
        ..Reads::default()
    };
    let mut read = Walk::new(g, f, &none, any, 0);
    let all: Vec<_> = (f.blocks.iter().rev())
        .map(|(&b, gb)| (b, gb, ends(g, f, gb)))
        .collect();
    loop {
        let was = (back.live.clone(), read.live.clone());
        let (mut set, mut meant) = (0, 0);
        for (b, gb, ends) in &all {
            let (mut now, mut then) = (0, 0);
            for (at, i) in gb.insns.iter().rev() {
                for e in ends.iter().rev().filter(|e| e.at == *at) {
                    if let Way::Bios(n, next) = e.way {
                        let then = back.on(next);
                        set |= (clobbers(n) | 1) & then;
                        meant |= (divided(n) | 1) & then & !read.on(next);
                    }
                    let or = |x: Regs| if e.may { x } else { 0 };
                    now = back.before(e) | or(now);
                    then = read.before(e) | or(then);
                }
                let (uses, sets) = regs(i);
                let (uses, sets) = (uses as Regs, sets as Regs);
                set |= sets & now;
                meant |= sets & now & !then;
                if i.cond() == Cond::Al {
                    (now, then) = (now & !sets, then & !sets);
                }
                then |= uses & ANY;
            }
            back.live.insert(*b, now);
            read.live.insert(*b, then);
        }
        if was == (back.live.clone(), read.live.clone()) {
            return Own {
                // Whom a pointer calls may leave any.
                all: set | back.unknown & ANY,
                meant,
                unknown: back.unknown & ANY,
                from: back.left,
            };
        }
    }
}

/// Which count as read, of those that a call left.
#[derive(Clone, Copy, Default)]
struct Reads {
    /// By the function's own code.
    own: Regs,
    /// By code written by hand that it then calls.
    hand: Regs,
    /// Or by such code perhaps, as nobody knows all that reads.
    guess: Regs,
    /// As an argument of any other.
    args: Regs,
    /// Where it goes on in what isn't known, or calls it.
    blind: Regs,
    /// The same, but not of what it calls.
    on: Regs,
    /// By the exit at this address.
    at: Option<(u32, Regs)>,
}

/// What a function reads of r1-r3 and r12 as they come to it.
#[derive(Clone, Copy, Default, PartialEq)]
struct Takes {
    /// By code written by hand: its own, or what it calls with one as it
    /// came.
    hand: Regs,
    /// The same of what such code may read where it isn't followed.
    guess: Regs,
    /// As an argument that it looks at.
    args: Regs,
    /// As one that it has no use for but a call through a pointer, where it
    /// came.
    on: Regs,
}

/// What of r1-r3 and r12 is still as it came where a function goes on in code
/// that isn't followed, as in RAM.
fn goes_on(g: &Game, k: u32) -> Regs {
    let reads = Reads {
        on: MORE,
        ..Reads::default()
    };
    let nobody = BTreeMap::new();
    let walk = Walk::new(g, &g.blocks[&k], &nobody, reads, 0).run();
    walk.live.get(&k).copied().unwrap_or(0)
}

/// The arguments each function made from C only hands on, where they came, to
/// a call through a pointer, itself or by others that do no more.
fn handed_on(g: &Game) -> BTreeMap<u32, Regs> {
    // Of each too which it hands to whom it knows.
    let one = |(&k, f): (&u32, &Result<Fun, String>)| {
        let f = f.as_ref().ok().filter(|_| !by_hand(g, k))?;
        let live = f.live();
        let (mut on, mut looked, mut to) = (0, 0, vec![]);
        let param = |v: V| match f.ops[v] {
            value::Op::Param(i @ 0..4) => Some(i),
            _ => None,
        };
        let bits = |all: &[V]| {
            all.iter()
                .filter_map(|&v| param(v))
                .fold(0, |n, i| n | 1 << i)
        };
        for b in f.live_blocks() {
            looked |= bits(&f.blocks[b].term.uses());
        }
        for (op, _) in f.ops.iter().zip(&live).filter(|x| *x.1) {
            let value::Op::Call(callee, args) = op else {
                looked |= bits(&op.uses());
                continue;
            };
            if let To::Ptr(p) = callee {
                looked |= bits(&[*p]);
            }
            for (i, &a) in args.iter().enumerate() {
                match (param(a), callee) {
                    (Some(j), To::Ptr(_)) if i == j => on |= 1 << i,
                    (Some(j), To::Fn(t)) if i == j => {
                        on |= 1 << i;
                        to.push((*t, 1 << i));
                    }
                    (Some(j), _) => looked |= 1 << j,
                    (None, _) => {}
                }
            }
        }
        Some((k, (on & !looked, to)))
    };
    let mut all: BTreeMap<u32, (Regs, Vec<(u32, Regs)>)> =
        g.values.par_iter().filter_map(one).collect();
    loop {
        let on: BTreeMap<u32, Regs> = all.iter().map(|(&k, x)| (k, x.0)).collect();
        let mut less = false;
        for (on_here, to) in all.values_mut() {
            for (t, r) in to.iter() {
                let read = g.sigs[t].params.get(r.trailing_zeros() as usize);
                let ends = on.get(t).unwrap_or(&0) & r != 0 || !read.is_none_or(|p| p.read());
                if !ends && *on_here & r != 0 {
                    *on_here &= !r;
                    less = true;
                }
            }
        }
        if !less {
            return on;
        }
    }
}

/// Those of each function.
fn takes(g: &Game, standins: &Standins) -> BTreeMap<u32, Takes> {
    let handed = handed_on(g);
    let one = |&k: &u32| {
        if let Some(Some(r)) = standins.get(&k).filter(|_| by_hand(g, k)) {
            let hand = *r as Regs;
            return (
                k,
                Takes {
                    hand,
                    ..Takes::default()
                },
            );
        }
        let Some(s) = g.sums.get(k).filter(|_| by_hand(g, k)) else {
            let all = g.sigs[&k].params.iter().take(4).enumerate();
            let args = all
                .filter(|(_, p)| p.read())
                .fold(0, |n, (i, _)| n | 1 << i);
            let stopped = g.sums.get(k).is_none_or(|s| s.stopped);
            let guess = match by_hand(g, k) {
                true => MORE,
                false if stopped => goes_on(g, k),
                false => 0,
            };
            let on = handed.get(&k).unwrap_or(&0) & args;
            let (hand, args) = (0, args & !on);
            return (
                k,
                Takes {
                    hand,
                    guess,
                    args,
                    on,
                },
            );
        };
        let ip = if s.ip.is_some() { 1 << 12 } else { 0 };
        // What it reads past where it isn't followed, a prototype may say, or
        // a person.
        let who = g.facts.takes_by(k & !1);
        let guess = match &g.sigs[&k] {
            _ if !s.stopped => 0,
            sig if who >= Some(By::Decompilation) => (1 << sig.params.len().min(4)) - 1,
            _ => MORE,
        };
        let hand = s.params as Regs | ip;
        let (args, on) = (0, 0);
        (
            k,
            Takes {
                hand,
                guess,
                args,
                on,
            },
        )
    };
    let ks: Vec<u32> = g.blocks.keys().copied().collect();
    let mut out: BTreeMap<u32, Takes> = ks.par_iter().map(one).collect();
    let mut from: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for (k, to) in callees(g) {
        to.into_iter().for_each(|t| {
            from.entry(t).or_default().insert(k);
        });
    }
    let first = |(k, t): (&u32, &Takes)| (by_hand(g, *k) || t.guess != 0).then_some(*k);
    let mut new: BTreeSet<u32> = out.iter().filter_map(first).collect();
    while !new.is_empty() {
        let all: BTreeSet<u32> = (new.iter().filter_map(|t| from.get(t)).flatten())
            .copied()
            .filter(|&k| !by_hand(g, k))
            .collect();
        let all: Vec<u32> = all.into_iter().collect();
        let through = |&k: &u32| {
            let none = Reads::default();
            let of = |reads| {
                let w = Walk::new(g, &g.blocks[&k], &out, reads, 0).run();
                w.live.get(&k).copied().unwrap_or(0)
            };
            let (hand, guess) = (
                Reads { hand: MORE, ..none },
                Reads {
                    guess: MORE,
                    ..none
                },
            );
            (k, of(hand), of(guess))
        };
        let all: Vec<(u32, Regs, Regs)> = all.par_iter().map(through).collect();
        new.clear();
        for (k, hand, guess) in all {
            let t = out.get_mut(&k).expect("each has an entry");
            let was = *t;
            (t.hand, t.guess) = (t.hand | hand, t.guess | guess);
            if *t != was {
                new.insert(k);
            }
        }
    }
    out
}

/// A walk back through a function, for what is read from each place on.
struct Walk<'a> {
    g: &'a Game,
    f: &'a Func,
    takes: &'a BTreeMap<u32, Takes>,
    reads: Reads,
    /// What is read after it returns.
    after: Regs,
    /// What is read from each block on.
    live: BTreeMap<u32, Regs>,
    /// What is read after each function it calls or goes on in, and after
    /// those that aren't known.
    left: BTreeMap<u32, Regs>,
    unknown: Regs,
    /// What is read after each call, by where it is and whom it calls: 0 is
    /// who isn't known.
    after_call: BTreeMap<(u32, u32), Regs>,
}

impl<'a> Walk<'a> {
    fn new(
        g: &'a Game,
        f: &'a Func,
        takes: &'a BTreeMap<u32, Takes>,
        reads: Reads,
        after: Regs,
    ) -> Self {
        let (live, left, after_call) = Default::default();
        Walk {
            g,
            f,
            takes,
            reads,
            after,
            live,
            left,
            unknown: 0,
            after_call,
        }
    }

    /// The whole walk.
    fn run(mut self) -> Self {
        let all: Vec<_> = (self.f.blocks.iter().rev())
            .map(|(&b, gb)| (b, gb, ends(self.g, self.f, gb)))
            .collect();
        loop {
            let was = self.live.clone();
            for (b, gb, ends) in &all {
                let (mut now, mut ends) = (0, ends.iter().rev().peekable());
                let insts = &gb.block.insts;
                // What something comes of: a flag that only another is made
                // from, which nobody reads, isn't read.
                let mut used = vec![false; insts.len()];
                for (i, x) in insts.iter().enumerate().rev() {
                    if let Some(e) = ends.next_if(|e| e.index == i) {
                        now = self.before(e) | if e.may { now } else { 0 };
                    }
                    let uses = match x.op {
                        Op::SetFlag(l, _) => now >> 16 >> l.index() & 1 != 0,
                        Op::YieldFlag(..) => false,
                        op => used[i] || op.is_root(),
                    };
                    if uses {
                        let all = x.op.operands().into_iter().chain(x.guard);
                        all.for_each(|v| used[v.index()] = true);
                    }
                    let sure = |r: Regs| if x.guard.is_none() { r } else { 0 };
                    match x.op {
                        Op::SetReg(r, _) => now &= !sure(1 << r.index()),
                        Op::SetFlag(l, _) => now &= !sure(1 << 16 << l.index()),
                        Op::GetReg(r) if used[i] => now |= 1 << r.index() & self.reads.own,
                        Op::GetFlag(l) if used[i] => now |= 1 << 16 << l.index() & self.reads.own,
                        _ => {}
                    }
                }
                self.live.insert(*b, now);
            }
            if self.live == was {
                return self;
            }
        }
    }

    /// What is read from an exit on.
    fn before(&mut self, e: &End) -> Regs {
        let here = self.reads.at.filter(|x| x.0 == e.at).map_or(0, |x| x.1);
        here | match &e.way {
            Way::Call(to, unknown, ret) => self.call(e.at, to, *unknown, *ret),
            Way::On(to) => to.iter().fold(0, |n, &t| n | self.on(t)),
            Way::Bios(n, next) => {
                let takes = match n {
                    0x04 | 0x06 | 0x07 | 0x11..=0x18 => 0b10,
                    0x0b | 0x0c | 0x10 | 0x1f => 0b110,
                    _ => 0b1110,
                };
                self.on(*next) & !divided(*n) | takes & (self.reads.hand | self.reads.blind)
            }
            Way::Return => self.after,
            Way::Away => {
                self.unknown |= self.after;
                self.after | self.reads.blind | self.reads.on
            }
            Way::Nowhere => 0,
        }
    }

    /// From `t` on, which may be another function.
    fn on(&mut self, t: u32) -> Regs {
        if self.f.blocks.contains_key(&t) {
            return self.live.get(&t).copied().unwrap_or(0);
        }
        *self.left.entry(t).or_default() |= self.after;
        let known = self.g.blocks.contains_key(&t);
        self.takes(t) | if known { 0 } else { self.reads.on }
    }

    /// From a call on.
    fn call(&mut self, at: u32, to: &[u32], unknown: bool, ret: u32) -> Regs {
        let then = self.on(ret);
        let (mut kept, mut takes) = (0, 0);
        for &t in to {
            let sum = self.g.sums.get(t);
            let changes = sum.map_or(!0, |s| s.changes as Regs) | ANY | FLAGS;
            *self.left.entry(t).or_default() |= then & changes;
            *self.after_call.entry((at, t)).or_default() |= then & changes;
            // What it leaves as it came was there before.
            // Of the flags nobody says.
            kept |= sum.filter(|s| !s.stopped).map_or(ANY, |s| {
                let kept = |i: usize| s.exit[i].entry as Regs;
                kept(0) | kept(1) << 1 | kept(2) << 2 | kept(3) << 3 | kept(4) << 12
            }) | FLAGS;
            takes |= self.takes(t);
        }
        if unknown {
            self.unknown |= then & (ANY | FLAGS);
            *self.after_call.entry((at, 0)).or_default() |= then & (ANY | FLAGS);
            kept |= self.reads.blind | self.reads.at.map_or(0, |x| x.1);
            takes |= self.reads.blind;
        }
        then & (!(ANY | FLAGS) | kept) | takes
    }

    /// What it may pass on to `t`.
    fn takes(&self, t: u32) -> Regs {
        match self.takes.get(&t) {
            Some(t) => {
                let by_code = self.reads.hand & t.hand | self.reads.guess & t.guess;
                by_code | self.reads.args & t.args | self.reads.blind & t.on
            }
            None => self.reads.blind,
        }
    }
}

pub fn left(g: &Game, standins: &Standins) -> Left {
    let (sets, takes) = (Sets::of(g), takes(g, standins));
    let may = |t: u32, r: Regs| r & (sets.all.get(&t).unwrap_or(&MORE) | !ANY);
    let meant = |t: u32, r: Regs| r & MORE & sets.meant.get(&t).unwrap_or(&MORE);
    // What is read after each: seen to be, and perhaps.
    let [mut read, mut guessed]: [BTreeMap<u32, Regs>; 2] = Default::default();
    for (&k, s) in &g.sums.by_entry {
        let of = (s.read_after | s.forwarded_after) as Regs & MORE | (s.gives as Regs) << 4;
        *read.entry(k).or_default() |= of;
        for (&t, &r) in &s.read_foreign {
            *read.entry(t).or_default() |= r as Regs & MORE;
        }
        for (&t, &r) in &s.gives_foreign {
            *read.entry(t).or_default() |= (r as Regs) << 4;
        }
    }
    let each: Vec<_> = (g.blocks.par_iter())
        .map(|(&k, f)| (k, wants(g, f, &takes)))
        .collect();
    let (mut reads, mut scratch, mut unknown) = (BTreeSet::new(), BTreeSet::new(), 0);
    for (k, [own, hand, guess, args, blind]) in &each {
        let asked = match args.unknown {
            _ if by_hand(g, *k) => args.unknown & MORE,
            r if r & 0b11 == 0b11 => 0b10,
            _ => 0,
        };
        let any = own.unknown | hand.unknown | asked;
        unknown |= any;
        if any != 0 {
            reads.insert(*k);
        }
        let mut add = |to: &mut BTreeMap<u32, Regs>, t: u32, r: Regs| {
            if r != 0 {
                *to.entry(t).or_default() |= r;
                reads.insert(*k);
            }
        };
        for (&t, &r) in own.left.iter().chain(&hand.left) {
            add(&mut read, t, may(t, r));
        }
        for (&t, &r) in &guess.left {
            add(&mut guessed, t, may(t, r));
        }
        for (w, is_args) in [(args, true), (blind, false)] {
            for (&t, &r) in &w.left {
                // C means two words of one result, or nothing. That what
                // isn't converted is C is good enough for what nobody knows.
                let c = !by_hand(g, *k) || !is_args && from_c(g, *k);
                let sure = match c {
                    false => may(t, r & MORE),
                    true => {
                        let pair = r & 0b11 == 0b11 && may_be_two(g, t);
                        let pair = if pair { may(t, 0b10) } else { 0 };
                        pair | if is_args { meant(t, r) } else { 0 }
                    }
                };
                add(&mut guessed, t, sure);
                if may(t, r & MORE) & !sure != 0 {
                    scratch.insert(t);
                }
            }
        }
    }
    unknown |= comes_from(g, &mut read, &may);
    comes_from(g, &mut guessed, &may);
    let gives = read.into_iter().chain(guessed);
    let mut gives: BTreeSet<u32> = gives.filter(|x| x.1 != 0).map(|x| x.0).collect();
    // A pointer may be to any that one is to. Only for what is seen to be
    // read: what may be, after a call through a pointer, would be all.
    let any = |t: &&u32| (sets.all.get(t).unwrap_or(&MORE) | FLAGS) & unknown != 0;
    gives.extend(g.held.iter().filter(any));
    Left {
        gives,
        reads,
        passed: scratch,
        hangs: (g.blocks.par_iter())
            .filter(|(k, _)| !standins.contains_key(k))
            .map(|(&k, f)| (k, hangs(g, f, &sets, &takes)))
            .filter(|x| !x.1.is_empty())
            .collect(),
        held: (g.held.iter())
            .map(|&k| (k, sets.all.get(&k).unwrap_or(&MORE) & MORE))
            .collect(),
    }
}

/// Where a call of `f` through a pointer may leave what another gets.
fn hangs(g: &Game, f: &Func, sets: &Sets, takes: &BTreeMap<u32, Takes>) -> Vec<Hang> {
    let none = Reads::default();
    let blind = Reads {
        blind: MORE,
        ..none
    };
    let by_pointer = |((at, t), r): (&(u32, u32), &Regs)| {
        let r = r
            & MORE
            & if *t == 0 {
                MORE
            } else {
                *sets.unknown.get(t).unwrap_or(&MORE)
            };
        (r != 0).then_some((*at, *t, r))
    };
    let any = Walk::new(g, f, takes, blind, 0).run();
    if !any.after_call.iter().any(|x| by_pointer(x).is_some()) {
        return vec![];
    }
    let fun = g.values[&f.entry].as_ref().ok();
    // All that the call through a pointer at `at` may be.
    let may_be = |at: u32| {
        let fun = fun?;
        let mut calls = (fun.ops.iter().enumerate())
            .filter(|(v, _)| (fun.at.get(v)).is_some_and(|a| a & !1 == at & !1));
        let p = calls.find_map(|(_, o)| match o {
            value::Op::Call(To::Ptr(p), _) => Some(*p),
            _ => None,
        })?;
        crate::callers::targets(g, fun, p)
    };
    let mut out = vec![];
    for e in f.blocks.values().flat_map(|b| ends(g, f, b)) {
        let (to, unknown): (&[u32], bool) = match &e.way {
            Way::Call(to, unknown, _) => (to, *unknown),
            Way::On(to) => (to, false),
            Way::Away => (&[], true),
            _ => continue,
        };
        // What one that is known only hands on goes to a pointer too.
        let to = to.iter().filter(|t| !f.blocks.contains_key(t));
        let on = to.map(|t| takes.get(t).map_or(MORE, |t| t.on));
        let on = on.fold(0, |n, r| n | r);
        let reads = |t: &u32| {
            let t = takes.get(t).copied().unwrap_or_default();
            t.hand | t.guess | t.args | t.on
        };
        let here = match unknown {
            false => 0,
            true => may_be(e.at).map_or(MORE, |all| all.iter().fold(0, |n, t| n | reads(t))),
        };
        let wants = (on | here) & MORE;
        if wants == 0 {
            continue;
        }
        let only = Reads {
            at: Some((e.at, wants)),
            ..none
        };
        let walk = Walk::new(g, f, takes, only, 0).run();
        for (left, t, r) in walk.after_call.iter().filter_map(by_pointer) {
            let sets = |t: &u32| sets.all.get(t).unwrap_or(&MORE) & r != 0;
            let by = may_be(left).filter(|_| t == 0);
            let by = by.map(|all| all.into_iter().filter(sets).collect::<BTreeSet<_>>());
            if by.as_ref().is_none_or(|by| !by.is_empty()) {
                out.push(Hang {
                    left,
                    to: e.at,
                    regs: r,
                    by,
                });
            }
        }
    }
    out
}

/// Whether what `t` returns may be two words, for all that is said of it.
fn may_be_two(g: &Game, t: u32) -> bool {
    g.words(t).is_none_or(|n| n > 1)
}

/// What a function reads of what its calls leave: by its own code; by code
/// written by hand that it then calls, or perhaps; as an argument of another
/// that it didn't set; and by whom nobody knows.
fn wants<'a>(g: &'a Game, f: &'a Func, takes: &'a BTreeMap<u32, Takes>) -> [Walk<'a>; 5] {
    let none = Reads::default();
    let all = [
        Reads {
            own: MORE | FLAGS,
            ..none
        },
        Reads { hand: MORE, ..none },
        Reads {
            guess: MORE,
            ..none
        },
        Reads { args: ANY, ..none },
        Reads { blind: ANY, ..none },
    ];
    all.map(|r| Walk::new(g, f, takes, r, 0).run())
}

/// Adds whom each has those from that are wanted of it, as far as `counts`;
/// gives what is had from a call of what isn't known.
fn comes_from(g: &Game, of: &mut BTreeMap<u32, Regs>, counts: &dyn Fn(u32, Regs) -> Regs) -> Regs {
    let (mut todo, mut unknown) = (of.keys().copied().collect::<Vec<u32>>(), 0);
    let nobody = BTreeMap::new();
    while let Some(k) = todo.pop() {
        let (after, Some(f)) = (of[&k], g.blocks.get(&k)) else {
            continue;
        };
        if after == 0 {
            continue;
        }
        let walk = Walk::new(g, f, &nobody, Reads::default(), after).run();
        unknown |= walk.unknown;
        for (t, r) in walk.left {
            let was = of.entry(t).or_default();
            let r = counts(t, r);
            if r & !*was != 0 {
                *was |= r;
                todo.push(t);
            }
        }
    }
    unknown
}
