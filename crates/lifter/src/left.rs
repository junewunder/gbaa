//! What a call leaves besides a result in r0: other registers and the flags.
//! C has no word for it, so no function made here gives or reads any. Code
//! written by hand does both, and who takes part has to stay in today's form
//! ([`crate::forms`]).
//!
//! Not followed: what a call through a pointer leaves, where it is only there
//! still at another such call, or is passed to one whose summary stopped
//! early. Who may have left it would be every function that a pointer is to.
//! Known of today: `SoundMain` and `MPlayMain` of the sound driver `m4a`,
//! where nothing reads one. The junk that a function made here gives for
//! these registers ([`crate::bridge`]) is to show it if something does.

use crate::build::Swi;
use crate::game::Game;
use analysis::ir::{Inst, Op};
use armv4t::decode::{Cond, Instr, Reg};
use armv4t::idle::regs;
use codegen::func::{Func, GBlock, Plan, exits};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// A set of them: bit `n` for register `n`, and from bit 16 the flags.
type Regs = u32;
/// What a call may leave besides its result: r1-r3 and r12.
const MORE: Regs = 1 << 1 | 1 << 2 | 1 << 3 | 1 << 12;
const FLAGS: Regs = 0xf << 16;

/// Who takes part.
pub struct Left {
    /// The functions whose callers read what they leave, or pass it on where
    /// it was left to be read, and whom they have it from in turn.
    pub gives: BTreeSet<u32>,
    /// Who reads it.
    pub reads: BTreeSet<u32>,
    /// Those that leave a register which a caller passes on, but use it
    /// themselves too: scratch, as it looks.
    pub passed: BTreeSet<u32>,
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
    let way = |e: &codegen::func::ExitInfo| match (e.plan, e.ret) {
        (Plan::Call { target, ret }, _) => Way::Call(vec![target], false, ret),
        (Plan::CallVia { reg, ret, .. }, _) => {
            let (to, all) = addresses(&insts[..e.index], reg);
            let to: Vec<u32> = to
                .into_iter()
                .filter(|t| g.blocks.contains_key(t))
                .collect();
            let all = all && !to.is_empty();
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
        ) => Way::On(vec![t]),
        (Plan::Dynamic { .. }, None) => match g.ctx.table_targets(e.at, e.thumb) {
            Some(all) => Way::On(all),
            None if returns(g, f, gb, e.at) => Way::Return,
            None => Way::Away,
        },
        (Plan::Swi { next }, _) => Way::Bios(g.ctx.read_swi(e.at, e.thumb), next),
        (Plan::Undefined { .. } | Plan::Unwind, _) => Way::Nowhere,
    };
    let all = exits(g.ctx, gb);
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

/// What a BIOS call leaves besides its result: its division's rest, and the
/// quotient without a sign.
fn divided(n: u8) -> Regs {
    if matches!(n, 6 | 7) {
        1 << 1 | 1 << 3
    } else {
        0
    }
}

/// What an instruction reads and sets.
fn does(i: &Instr) -> (Regs, Regs) {
    let (uses, sets) = match i {
        // What the BIOS may take; what it sets is its exit's.
        Instr::Swi { .. } => (0b1111, 0),
        i => regs(i),
    };
    (uses as Regs, sets as Regs)
}

/// The registers of [`MORE`] that each function may leave other than they
/// came, by itself or by whom it calls.
struct Sets {
    all: BTreeMap<u32, Regs>,
    /// Those left to be read: set, not looked at again, and back. All, of
    /// one written by hand: ARM code, or what isn't converted.
    meant: BTreeMap<u32, Regs>,
}

impl Sets {
    fn of(g: &Game) -> Sets {
        let one = |(&k, f): (&u32, &Func)| (k, sets(g, f), by_hand(g, k));
        let each: Vec<_> = g.blocks.par_iter().map(one).collect();
        let all = each.iter().map(|(k, s, _)| (*k, s.all)).collect();
        let all = spread(&each, all);
        let meant = |(k, s, hand): &(u32, Own, bool)| (*k, if *hand { all[k] } else { s.meant });
        let meant = each.iter().map(meant).collect();
        let meant = spread(&each, meant);
        Sets { all, meant }
    }
}

/// Adds to what each leaves what it has from those it calls.
fn spread(each: &[(u32, Own, bool)], mut of: BTreeMap<u32, Regs>) -> BTreeMap<u32, Regs> {
    loop {
        let mut more = false;
        for (k, s, _) in each {
            let from = s.from.iter();
            let from = from.fold(0, |n, (t, r)| n | r & of.get(t).unwrap_or(&MORE));
            let own = of.get_mut(k).expect("each has an entry");
            more |= from & !*own != 0;
            *own |= from;
        }
        if !more {
            return of;
        }
    }
}

fn by_hand(g: &Game, k: u32) -> bool {
    k & 1 == 0 || crate::lift::values(g, k).is_err()
}

/// What one function sets itself, and from whom it has the rest.
struct Own {
    all: Regs,
    meant: Regs,
    from: BTreeMap<u32, Regs>,
}

fn sets(g: &Game, f: &Func) -> Own {
    let mut back = Walk::new(g, f, Reads::default(), MORE);
    let reads = Reads {
        own: MORE,
        hand: MORE,
        passes: MORE,
        blind: 0,
    };
    let mut read = Walk::new(g, f, reads, 0);
    let all: Vec<_> = (f.blocks.iter().rev())
        .map(|(&b, gb)| (b, gb, ends(g, f, gb)))
        .collect();
    loop {
        let was = (back.live.clone(), read.live.clone());
        let (mut all_set, mut meant) = (0, 0);
        for (b, gb, ends) in &all {
            let (mut now, mut then) = (0, 0);
            for (at, i) in gb.insns.iter().rev() {
                for e in ends.iter().rev().filter(|e| e.at == *at) {
                    if let Way::Bios(n, next) = e.way {
                        let sets = divided(n) & back.on(next);
                        all_set |= sets;
                        meant |= sets & !read.on(next);
                    }
                    let or = |x: Regs| if e.may { x } else { 0 };
                    now = back.before(&e.way) | or(now);
                    then = read.before(&e.way) | or(then);
                }
                let (uses, sets) = does(i);
                all_set |= sets & now;
                meant |= sets & now & !then;
                if i.cond() == Cond::Al {
                    (now, then) = (now & !sets, then & !sets);
                }
                then |= uses & MORE;
            }
            back.live.insert(*b, now);
            read.live.insert(*b, then);
        }
        if was == (back.live.clone(), read.live.clone()) {
            return Own {
                // Whom a pointer calls may leave any.
                all: all_set | back.unknown & MORE,
                meant,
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
    /// By one that it then calls: written by hand, or not.
    hand: Regs,
    passes: Regs,
    /// Where it goes on in what isn't known.
    blind: Regs,
}

/// A walk back through a function, for what is read from each place on.
struct Walk<'a> {
    g: &'a Game,
    f: &'a Func,
    reads: Reads,
    /// What is read after it returns.
    after: Regs,
    /// What is read from each block on.
    live: BTreeMap<u32, Regs>,
    /// What is read after each function it calls or goes on in, and after
    /// those that aren't known.
    left: BTreeMap<u32, Regs>,
    unknown: Regs,
}

impl<'a> Walk<'a> {
    fn new(g: &'a Game, f: &'a Func, reads: Reads, after: Regs) -> Self {
        let (live, left) = Default::default();
        Walk {
            g,
            f,
            reads,
            after,
            live,
            left,
            unknown: 0,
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
                        now = self.before(&e.way) | if e.may { now } else { 0 };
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
    fn before(&mut self, way: &Way) -> Regs {
        match way {
            Way::Call(to, unknown, ret) => self.call(to, *unknown, *ret),
            Way::On(to) => to.iter().fold(0, |n, &t| n | self.on(t)),
            Way::Bios(n, next) => {
                let takes = match n {
                    0x04 | 0x06 | 0x07 | 0x11..=0x18 => 0b10,
                    0x0b | 0x0c | 0x10 | 0x1f => 0b110,
                    _ => 0b1110,
                };
                self.on(*next) & !divided(*n) | takes & self.reads.hand
            }
            Way::Return => self.after,
            Way::Away => self.after | self.reads.blind,
            Way::Nowhere => 0,
        }
    }

    /// From `t` on, which may be another function.
    fn on(&mut self, t: u32) -> Regs {
        if self.f.blocks.contains_key(&t) {
            return self.live.get(&t).copied().unwrap_or(0);
        }
        *self.left.entry(t).or_default() |= self.after;
        self.takes(t)
    }

    /// From a call on.
    fn call(&mut self, to: &[u32], unknown: bool, ret: u32) -> Regs {
        let then = self.on(ret);
        let (mut kept, mut takes) = (0, 0);
        for &t in to {
            let sum = self.g.sums.get(t);
            let changes = sum.map_or(!0, |s| s.changes as Regs) | MORE | FLAGS;
            *self.left.entry(t).or_default() |= then & changes;
            // What it leaves as it came was there before.
            kept |= sum.filter(|s| !s.stopped).map_or(MORE, |s| {
                let kept = |i: usize| s.exit[i].entry as Regs;
                kept(1) << 1 | kept(2) << 2 | kept(3) << 3 | kept(4) << 12
            });
            takes |= self.takes(t);
        }
        if unknown {
            self.unknown |= then & (MORE | FLAGS);
            kept |= self.reads.blind;
            takes |= self.reads.blind;
        }
        then & (!(MORE | FLAGS | 1) | kept) | takes
    }

    /// What it may pass on to `t`.
    fn takes(&self, t: u32) -> Regs {
        let Some(s) = self.g.sums.get(t) else {
            return self.reads.blind;
        };
        let may = match self.g.blocks.contains_key(&t) && by_hand(self.g, t) {
            true => self.reads.hand,
            false => self.reads.passes,
        };
        let ip = if s.ip.is_some() { 1 << 12 } else { 0 };
        // What it reads past where it isn't followed, a prototype may say.
        let rest = match self.g.sigs.get(&t) {
            _ if !s.stopped => 0,
            Some(sig) if sig.given => (1 << sig.params.len().min(4)) - 1,
            _ => MORE,
        };
        may & (s.params as Regs | ip | rest)
    }
}

pub fn left(g: &Game) -> Left {
    let sets = Sets::of(g);
    let may = |t: u32, r: Regs| r & (sets.all.get(&t).unwrap_or(&MORE) | !MORE);
    let meant = |t: u32, r: Regs| r & sets.meant.get(&t).unwrap_or(&MORE);
    // What is read after each: seen to be; perhaps, by code written by hand;
    // and where it is only passed on, which most often is scratch, and the
    // next one's prototype too wide.
    let [mut read, mut hand, mut passed]: [BTreeMap<u32, Regs>; 3] = Default::default();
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
        .map(|(&k, f)| (k, wants(g, k, f)))
        .collect();
    let (mut reads, mut scratch, mut unknown) = (BTreeSet::new(), BTreeSet::new(), 0);
    for (k, [own, by_hand, rest]) in &each {
        unknown |= own.unknown;
        if own.unknown != 0 {
            reads.insert(*k);
        }
        let mut add = |to: &mut BTreeMap<u32, Regs>, t: u32, r: Regs| {
            if r != 0 {
                *to.entry(t).or_default() |= r;
                reads.insert(*k);
            }
        };
        for (&t, &r) in &own.left {
            add(&mut read, t, may(t, r));
        }
        for (&t, &r) in &by_hand.left {
            add(&mut hand, t, may(t, r));
        }
        for (&t, &r) in &rest.left {
            add(&mut passed, t, meant(t, r));
            if may(t, r) & !meant(t, r) != 0 {
                scratch.insert(t);
            }
        }
    }
    unknown |= comes_from(g, &mut read, &may);
    comes_from(g, &mut hand, &may);
    comes_from(g, &mut passed, &meant);
    let gives = read.into_iter().chain(hand).chain(passed);
    let mut gives: BTreeSet<u32> = gives.filter(|x| x.1 != 0).map(|x| x.0).collect();
    // A pointer may be to any that one is to. Only for what is seen to be
    // read: what may be, after a call through a pointer, would be all.
    let any = |t: &&u32| (sets.all.get(t).unwrap_or(&MORE) | FLAGS) & unknown != 0;
    gives.extend(g.held.iter().filter(any));
    Left {
        gives,
        reads,
        passed: scratch,
    }
}

/// What `k` reads of what its calls leave: by its own code; what it passes
/// on where it or the next one is written by hand; and other than that.
fn wants<'a>(g: &'a Game, k: u32, f: &'a Func) -> [Walk<'a>; 3] {
    let none = Reads::default();
    let own = Reads {
        own: MORE | FLAGS,
        ..none
    };
    let hand = Reads { hand: MORE, ..none };
    let rest = Reads {
        passes: MORE,
        blind: MORE,
        ..none
    };
    let (hand, rest) = match crate::lift::values(g, k) {
        Ok(_) => (hand, rest),
        Err(_) => (Reads { hand: MORE, ..rest }, none),
    };
    [own, hand, rest].map(|r| Walk::new(g, f, r, 0).run())
}

/// Adds whom each has those from that are wanted of it, as far as `counts`;
/// gives what is had from a call of what isn't known.
fn comes_from(g: &Game, of: &mut BTreeMap<u32, Regs>, counts: &dyn Fn(u32, Regs) -> Regs) -> Regs {
    let (mut todo, mut unknown) = (of.keys().copied().collect::<Vec<u32>>(), 0);
    while let Some(k) = todo.pop() {
        let (after, Some(f)) = (of[&k], g.blocks.get(&k)) else {
            continue;
        };
        if after == 0 {
            continue;
        }
        let walk = Walk::new(g, f, Reads::default(), after).run();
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
