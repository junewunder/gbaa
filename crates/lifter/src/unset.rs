//! Which variables may be read where nothing has set them: not every way to
//! where a variable is joined sets it, and from one that doesn't, what reads
//! it can be come to, for all that is seen. Of what a branch goes by this is
//! followed: what was so on the way there, and the numbers that variables were
//! given (`if (c) x = 1; .. if (c) f(x);`, or a `found`).

use crate::game::Game;
use crate::value::{At, Bin, Fun, Op, Rel, Term, To, V, Why};
use crate::word::{eval_bin, eval_rel};
use std::collections::{BTreeMap, BTreeSet};

/// Where a walk gives up, and the variable is taken to be read.
const MOST: usize = 2000;

/// What is known at some place on a way.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Known {
    /// Joins that have what nothing set.
    unset: BTreeSet<V>,
    /// What branches went by.
    so: BTreeMap<V, bool>,
    /// Joins that have a number.
    is: BTreeMap<V, u32>,
}

/// Those variables, by where they are joined: a way there leaves what was in
/// the register or the stack word before. And those that no way sets.
pub fn not_set(w: &Game, f: &Fun) -> BTreeSet<String> {
    let origins = f.origins();
    let name = |(_, b, v): (usize, usize, V)| match origins.get(&v) {
        Some(o) => o.to_string(),
        None => format!("what is joined at 0x{:08x}", f.blocks[b].at),
    };
    // What no way at all sets is used as it is.
    let used = crate::frame::lacks(w, f).into_iter();
    let used = used.filter_map(|(why, _)| match why {
        Why::Left(None, at) => Some(format!("{at}, as a call left it,")),
        Why::Said(_) => Some("a variable that nothing sets".to_string()),
        _ => None,
    });
    let all = ways(w, f).into_iter().map(name).chain(used);
    all.chain(unpassed(w, f)).collect()
}

/// The arguments that a function called by name looks at and the call doesn't
/// pass, as nothing here set them: the last ones ([`crate::frame`]). The
/// machine has what was in the register, such as what another call left.
fn unpassed(w: &Game, f: &Fun) -> Vec<String> {
    let live = f.live();
    let calls = (f.ops.iter().enumerate()).filter(|c| live[c.0]);
    let short = calls.filter_map(|(v, o)| {
        let Op::Call(To::Fn(k), args) = o else {
            return None;
        };
        let (k, at) = (*k, *f.at.get(&v)?);
        let takes = w.sigs.get(&k)?.params.len();
        let with = given(f, args);
        let not = (args.len()..takes).filter(move |&i| uses(w, k, i, &with) > Reads::No);
        Some(not.map(move |i| format!("argument {i} of the call at 0x{at:08x}")))
    });
    short.flatten().collect()
}

/// The ways on which nothing set what may be read after: from which block to
/// which, and what is joined there.
pub fn ways(w: &Game, f: &Fun) -> BTreeSet<(usize, usize, V)> {
    let undef = |v: V| matches!(f.ops[v], Op::Undef(_));
    let args = |v: V| match &f.ops[v] {
        Op::Phi(a) => &a[..],
        _ => &[],
    };
    let mut ways = vec![];
    for b in f.live_blocks() {
        for &v in &f.blocks[b].phis {
            let from = args(v).iter().filter(|a| undef(a.1));
            ways.extend(from.map(|a| (a.0, b, v)));
        }
    }
    if ways.is_empty() {
        return BTreeSet::new();
    }
    let walk = Walk::new(w, f);
    let read = ways.into_iter().filter(|&(p, b, v)| walk.read(p, b, v));
    read.collect()
}

/// Numbers that a function is given, by argument.
pub type Given = BTreeMap<usize, u32>;

/// What of `args` is a number.
pub fn given(f: &Fun, args: &[V]) -> Given {
    let all = args.iter().enumerate();
    all.filter_map(|(i, &a)| Some((i, f.konst(a)?))).collect()
}

/// Whether function `k` makes something of its argument `i`, or hands it on to
/// one that does, where it is given `with`: by its values, as they are in the
/// end, and only where it gets to with those numbers. `Maybe`: all it does is
/// pass it on through a pointer, where nobody knows who takes it, or whether it
/// reads it goes by what else it is given, and that isn't known.
pub fn uses(w: &Game, k: u32, i: usize, with: &Given) -> Reads {
    used(w, (k, i, with.clone()), &mut BTreeSet::new())
}

/// Whether something is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reads {
    No,
    Maybe,
    Yes,
}

impl From<bool> for Reads {
    fn from(is: bool) -> Reads {
        if is { Reads::Yes } else { Reads::No }
    }
}

/// The same; `seen`: those that are being looked at.
fn used(w: &Game, it: (u32, usize, Given), seen: &mut BTreeSet<(u32, usize, Given)>) -> Reads {
    let (k, i) = (it.0, it.1);
    if !looks(w, k, i) || !seen.insert(it.clone()) {
        return Reads::No;
    }
    let Some(Ok(f)) = w.values.get(&k) else {
        return Reads::Yes;
    };
    let mut known = BTreeMap::new();
    let mut number = |v: V| number(f, v, &it.2, &mut known);
    // Where it gets to, and where it does whatever else it is given.
    let mut gets = |whatever: bool| {
        let (mut been, mut work) = (BTreeSet::new(), vec![0]);
        while let Some(b) = work.pop() {
            if !been.insert(b) {
                continue;
            }
            match &f.blocks[b].term {
                Term::Br(c, x, y) => match number(*c) {
                    Some(n) => work.push(if n != 0 { *x } else { *y }),
                    None if whatever && chosen(f, *c) => {}
                    None => work.extend([*x, *y]),
                },
                Term::Switch(v, all, rest) => match number(*v) {
                    Some(n) => {
                        let to = all.iter().find(|c| c.0 == n).map(|c| c.1);
                        work.extend(to.or(*rest));
                    }
                    None if whatever && chosen(f, *v) => {}
                    None => work.extend(f.blocks[b].term.succs()),
                },
                t => work.extend(t.succs()),
            }
        }
        been
    };
    let (been, sure) = (gets(false), gets(true));
    // What is worked out from it.
    let mut its: Vec<bool> = (f.ops.iter())
        .map(|o| matches!(o, Op::Param(n) if *n == i))
        .collect();
    loop {
        let mut more = false;
        for (v, op) in f.ops.iter().enumerate().filter(|o| !o.1.is_effect()) {
            let of = match op {
                Op::Phi(a) => a.iter().any(|x| been.contains(&x.0) && its[x.1]),
                op => op.any_use(|u| its[u]),
            };
            more |= of && !std::mem::replace(&mut its[v], true);
        }
        if !more {
            break;
        }
    }
    let live = f.live();
    let mut all = Reads::No;
    for &b in &been {
        let mut reads = Reads::No;
        for &e in f.blocks[b].effs.iter().filter(|&&e| live[e]) {
            reads = reads.max(match &f.ops[e] {
                Op::Call(To::Fn(to), args) => {
                    let all = args.iter().enumerate();
                    let with: Given = all.filter_map(|(n, &a)| Some((n, number(a)?))).collect();
                    let on = (0..args.len()).filter(|&n| its[args[n]]);
                    let on = on.map(|n| used(w, (*to, n, with.clone()), seen));
                    on.max().unwrap_or(Reads::No)
                }
                Op::Call(To::Ptr(p), _) if its[*p] => Reads::Yes,
                // As many as someone says it passes.
                Op::Call(To::Ptr(_), args) => {
                    let n = f.at.get(&e).and_then(|&at| w.facts.passes(at));
                    let mut passed = args.iter().take(n.unwrap_or(args.len()));
                    match passed.any(|&a| its[a]) {
                        true => Reads::Maybe,
                        false => Reads::No,
                    }
                }
                op => op.any_use(|u| its[u]).into(),
            });
        }
        reads = reads.max(f.blocks[b].term.uses().into_iter().any(|u| its[u]).into());
        all = all.max(match sure.contains(&b) {
            true => reads,
            false => reads.min(Reads::Maybe),
        });
    }
    all
}

/// Whether `v` is only worked out from what the function is given.
fn chosen(f: &Fun, v: V) -> bool {
    let (mut todo, mut seen, mut given) = (vec![v], BTreeSet::new(), false);
    while let Some(v) = todo.pop() {
        let op = &f.ops[v];
        given |= matches!(op, Op::Param(_));
        if op.is_effect() || matches!(op, Op::Phi(_) | Op::Undef(_) | Op::Entry(_) | Op::Sp(_)) {
            return false;
        }
        if seen.insert(v) {
            todo.extend(op.uses());
        }
    }
    given
}

/// The number `v` is where the function is given `with`, if it is one.
fn number(f: &Fun, v: V, with: &Given, known: &mut BTreeMap<V, Option<u32>>) -> Option<u32> {
    if let Some(&n) = known.get(&v) {
        return n;
    }
    let op = &f.ops[v];
    let n = match op {
        Op::Const(c) => Some(*c),
        Op::Param(n) => with.get(n).copied(),
        Op::Phi(_) | Op::Undef(_) | Op::Entry(_) | Op::Sp(_) => None,
        op if op.is_effect() => None,
        op => {
            let of = op.uses();
            let of = of.iter().map(|&u| number(f, u, with, known));
            match (op, of.collect::<Option<Vec<u32>>>().as_deref()) {
                (Op::Copy(_), Some([a])) => Some(*a),
                (Op::Not(_), Some([a])) => Some(!a),
                (Op::Neg(_), Some([a])) => Some(a.wrapping_neg()),
                (Op::LNot(_), Some([a])) => Some((*a == 0) as u32),
                (Op::Bin(o, ..), Some([a, b])) => eval_bin(*o, *a, *b),
                (Op::Rel(r, ..), Some([a, b])) => Some(eval_rel(*r, *a, *b) as u32),
                (&Op::Bits { lo, n, signed, .. }, Some([a])) if (1..=32).contains(&n) => {
                    let left = a.wrapping_shl(32 - n as u32 - lo as u32);
                    Some(match signed {
                        true => (left as i32 >> (32 - n)) as u32,
                        false => left >> (32 - n),
                    })
                }
                _ => None,
            }
        }
    };
    known.insert(v, n);
    n
}

/// Whether function `k` looks at its argument `i`, for all that is known.
pub fn looks(w: &Game, k: u32, i: usize) -> bool {
    let s = w.sigs.get(&k).and_then(|s| s.params.get(i));
    s.is_none_or(|p| p.read())
}

/// What becomes of what nothing set, the worst first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum How {
    Branch,
    /// A load, store or call goes where it says.
    Address,
    Device,
    Store,
    /// To this function as this argument, which makes something of it.
    Pass(u32, usize),
    ByPointer(usize),
    Back,
    /// It is put in the function's own stack.
    Own,
}

/// A place where something goes by what nothing set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Use {
    pub how: How,
    /// Its instruction, or the block whose end it is.
    pub at: u32,
    /// Which bits of it nothing set.
    pub bits: u32,
    pub why: Why,
    /// `Maybe`: who is passed it may not read it.
    pub reads: Reads,
}

impl Use {
    /// The register of a function called by name that it is in, where that
    /// function is to give it ([`crate::odd::left`]).
    pub fn of(&self) -> Option<(u32, At)> {
        match self.why {
            _ if self.reads < Reads::Yes => None,
            Why::Left(Some(k), at) => Some((k, at)),
            Why::Mute(k) => Some((k, At::Reg(0))),
            _ => None,
        }
    }
}

impl std::fmt::Display for Use {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self.how {
            How::Branch => write!(f, "branches on")?,
            How::Address => write!(f, "goes to an address made of")?,
            How::Device => write!(f, "gives a device")?,
            How::Store if self.bits != !0 => write!(f, "stores a leftover, {:#x} of", self.bits)?,
            How::Store => write!(f, "stores")?,
            How::Pass(k, i) if self.reads == Reads::Yes => {
                write!(f, "passes 0x{:08x}, as argument {i},", k & !1)?
            }
            How::Pass(k, i) => {
                let k = k & !1;
                write!(
                    f,
                    "passes 0x{k:08x}, as argument {i}, which it may not read,"
                )?
            }
            How::ByPointer(i) => write!(f, "passes through a pointer, as argument {i},")?,
            How::Back => write!(f, "gives back")?,
            How::Own => write!(f, "keeps on its stack")?,
        }
        write!(f, " {} at 0x{:08x}", self.why, self.at)
    }
}

/// All of them in `f`.
pub fn junk(w: &Game, f: &Fun) -> BTreeSet<Use> {
    let walk = Walk::new(w, f);
    let none = (0..f.ops.len()).filter(|&v| matches!(f.ops[v], Op::Undef(_)));
    let mut out = BTreeSet::new();
    for u in none {
        let Op::Undef(why) = f.ops[u] else { continue };
        let it = BTreeSet::from([u]);
        let mut add = |all: Vec<Use>| out.extend(all.into_iter().map(|x| Use { why, ..x }));
        for b in f.live_blocks() {
            add(walk.uses(b, &it));
            for &v in &f.blocks[b].phis {
                let Op::Phi(a) = &f.ops[v] else { continue };
                for &(p, _) in a
                    .iter()
                    .filter(|a| walk.bits(a.1, &it, &mut BTreeMap::new()) != 0)
                {
                    let mut been = BTreeSet::new();
                    let all = walk.each(p, b, v, |b, all| {
                        if been.insert((b, all.clone())) {
                            add(walk.uses(b, all));
                        }
                        true
                    });
                    if !all {
                        let any = walk.spread(v);
                        f.live_blocks().for_each(|b| add(walk.uses(b, &any)));
                    }
                }
            }
        }
    }
    out
}

struct Walk<'a> {
    w: &'a Game,
    f: &'a Fun,
    live: Vec<bool>,
    /// The block each is always come to from, last.
    over: Vec<usize>,
}

impl<'a> Walk<'a> {
    fn new(w: &'a Game, f: &'a Fun) -> Walk<'a> {
        let to = |b: usize| f.blocks[b].term.succs();
        Walk {
            w,
            f,
            live: f.live(),
            over: crate::tree::dominators(f.blocks.len(), &to).0,
        }
    }

    /// Whether `v`, joined at `b`, may be read with what it has from `p`.
    fn read(&self, p: usize, b: usize, v: V) -> bool {
        let mut read = false;
        !self.each(p, b, v, |b, all| {
            read = self.reads(b, all);
            !read
        }) || read
    }

    /// Goes wherever `v`, joined at `b`, may be had with what it has from `p`:
    /// `to` is given each block with those that have it there, and says
    /// whether to go on. Whether it got everywhere, or was told to stop.
    fn each(
        &self,
        p: usize,
        b: usize,
        v: V,
        mut to: impl FnMut(usize, &BTreeSet<V>) -> bool,
    ) -> bool {
        let see = &mut to;
        let mut at = Known::default();
        // What every way to `p` went by, the last time it was there.
        let mut to = p;
        while to != 0 && self.over[to] != usize::MAX {
            let over = self.over[to];
            if let Term::Br(c, x, y) = self.f.blocks[over].term
                && let Some(so) = self.only(over, to, x, y)
            {
                at.so.insert(c, so);
            }
            to = over;
        }
        if let Term::Br(c, x, y) = self.f.blocks[p].term
            && x != y
        {
            at.so.insert(c, x == b);
        }
        let mut first = self.goes(p, b, &at);
        first.unset = BTreeSet::from([v]);
        let (mut work, mut seen) = (vec![(b, first)], BTreeSet::new());
        while let Some((b, at)) = work.pop() {
            if at.unset.is_empty() || !seen.insert((b, at.clone())) {
                continue;
            }
            if seen.len() > MOST {
                return false;
            }
            if !see(b, &at.unset) {
                return true;
            }
            let at = self.done(b, at);
            let to = match &self.f.blocks[b].term {
                Term::Br(c, x, y) => match self.so(*c, &at) {
                    Some(so) => vec![if so { *x } else { *y }],
                    None => vec![*x, *y],
                },
                t => t.succs(),
            };
            work.extend(to.into_iter().map(|t| (t, self.goes(b, t, &at))));
        }
        true
    }

    /// The joins that may have what `v` has, whichever way was taken.
    fn spread(&self, v: V) -> BTreeSet<V> {
        let mut all = BTreeSet::from([v]);
        loop {
            let phis = self.f.live_blocks().flat_map(|b| &self.f.blocks[b].phis);
            let new = phis.copied().filter(|p| !all.contains(p));
            let has = |p: &V| self.f.ops[*p].uses().iter().any(|&x| self.of(x, &all));
            let new: Vec<V> = new.filter(has).collect();
            if new.is_empty() {
                return all;
            }
            all.extend(new);
        }
    }

    /// What block `b` does with one of `all`.
    fn uses(&self, b: usize, all: &BTreeSet<V>) -> Vec<Use> {
        let (f, mut out) = (self.f, vec![]);
        let mut of = |how, at, v: V, with: &Given| {
            let bits = self.bits(v, all, &mut BTreeMap::new());
            let read = |how| match how {
                How::Pass(k, i) => uses(self.w, k, i, with),
                How::ByPointer(_) => Reads::Maybe,
                _ => Reads::Yes,
            };
            let reads = if bits == 0 { Reads::No } else { read(how) };
            if reads > Reads::No {
                out.push(Use {
                    how,
                    at,
                    bits,
                    why: Why::Said(""),
                    reads,
                });
            }
        };
        let (block, none) = (&f.blocks[b], Given::new());
        for &e in block.effs.iter().filter(|&&e| self.live[e]) {
            let at = f.at.get(&e).copied().unwrap_or(block.at);
            match &f.ops[e] {
                Op::Load(_, a) => of(How::Address, at, *a, &none),
                Op::Store(_, a, v) => {
                    of(How::Address, at, *a, &none);
                    let how = match f.konst(*a).map(|a| a >> 24) {
                        Some(4) => How::Device,
                        _ if self.own(*a) => How::Own,
                        _ => How::Store,
                    };
                    of(how, at, *v, &none);
                }
                Op::Call(to, args) => {
                    if let To::Ptr(p) = to {
                        of(How::Address, at, *p, &none);
                    }
                    let with = given(f, args);
                    for (i, &a) in args.iter().enumerate() {
                        match to {
                            To::Fn(k) => of(How::Pass(*k, i), at, a, &with),
                            To::Ptr(_) => of(How::ByPointer(i), at, a, &none),
                            _ => of(How::Device, at, a, &none),
                        }
                    }
                }
                _ => {}
            }
        }
        for v in block.term.uses() {
            match &block.term {
                Term::Ret(_) => of(How::Back, block.at, v, &none),
                _ => of(How::Branch, block.at, v, &none),
            }
        }
        out
    }

    /// Whether `a` is an address in this function's own stack.
    fn own(&self, a: V) -> bool {
        let (mut todo, mut seen) = (vec![a], BTreeSet::new());
        while let Some(a) = todo.pop() {
            match self.f.ops[a] {
                Op::Sp(_) => return true,
                Op::Bin(Bin::Add, x, y) if seen.insert(a) => todo.extend([x, y]),
                _ => {}
            }
        }
        false
    }

    /// The bits of `v` that may be of one of `all`.
    fn bits(&self, v: V, all: &BTreeSet<V>, seen: &mut BTreeMap<V, u32>) -> u32 {
        if all.contains(&v) {
            return !0;
        }
        let op = &self.f.ops[v];
        if op.is_effect() || matches!(op, Op::Phi(_)) {
            return 0;
        }
        if let Some(&n) = seen.get(&v) {
            return n;
        }
        let of: Vec<u32> = (op.uses().iter())
            .map(|&u| self.bits(u, all, seen))
            .collect();
        let konst = |v: V| self.f.konst(v);
        let n = match *op {
            _ if of.iter().all(|n| *n == 0) => 0,
            Op::Not(_) | Op::Copy(_) => of[0],
            Op::Bin(Bin::And, x, y) => {
                let some = |v: V, junk: u32| junk | konst(v).unwrap_or(!0);
                (of[0] | of[1]) & some(x, of[0]) & some(y, of[1])
            }
            Op::Bin(Bin::Or | Bin::Xor, ..) => of[0] | of[1],
            Op::Bin(how @ (Bin::Shl | Bin::Shr | Bin::Sar), _, y) => match konst(y) {
                Some(n @ 0..=31) => match how {
                    Bin::Shl => of[0] << n,
                    Bin::Shr => of[0] >> n,
                    _ => (of[0] as i32 >> n) as u32,
                },
                _ => !0,
            },
            Op::Bits { lo, n, signed, .. } => {
                let mask = 1u32.checked_shl(n as u32).map_or(!0, |b| b - 1);
                let got = of[0] >> lo & mask;
                match signed && n > 0 && got >> (n - 1) & 1 != 0 {
                    true => got | !mask,
                    false => got,
                }
            }
            Op::Sel(..) if of[0] == 0 => of[1] | of[2],
            _ => !0,
        };
        seen.insert(v, n);
        n
    }

    /// Which way the branch at `over` went to come to `to`, if only one
    /// leads there: to `x` if what it goes by is so, or to `y`.
    fn only(&self, over: usize, to: usize, x: usize, y: usize) -> Option<bool> {
        let leads = |first: usize| {
            let (mut work, mut seen) = (vec![first], BTreeSet::from([over]));
            while let Some(b) = work.pop() {
                if b == to {
                    return true;
                }
                if seen.insert(b) {
                    work.extend(self.f.blocks[b].term.succs());
                }
            }
            false
        };
        match (leads(x), leads(y)) {
            (true, false) => Some(true),
            (false, true) => Some(false),
            _ => None,
        }
    }

    /// What is known once it goes from `b` to `to`, whose joins are made anew.
    fn goes(&self, b: usize, to: usize, at: &Known) -> Known {
        let phis = &self.f.blocks[to].phis;
        let mut next = self.without(at, phis);
        for &q in phis {
            let Op::Phi(a) = &self.f.ops[q] else { continue };
            let Some(&(_, x)) = a.iter().find(|a| a.0 == b) else {
                continue;
            };
            if self.of(x, &at.unset) {
                next.unset.insert(q);
            } else if let Some(n) = self.number(x, at) {
                next.is.insert(q, n);
            }
        }
        next
    }

    /// The same after what `b` loads and calls.
    fn done(&self, b: usize, at: Known) -> Known {
        self.without(&at, &self.f.blocks[b].effs)
    }

    /// What is known that isn't of any of `new`.
    fn without(&self, at: &Known, new: &[V]) -> Known {
        let new: BTreeSet<V> = new.iter().copied().collect();
        let mut at = at.clone();
        at.unset.retain(|v| !new.contains(v));
        at.is.retain(|v, _| !new.contains(v));
        at.so.retain(|&v, _| !self.of(v, &new));
        at
    }

    /// Whether `x` is one of `all`, or is worked out from one where it is
    /// used.
    fn of(&self, x: V, all: &BTreeSet<V>) -> bool {
        let (mut todo, mut seen) = (vec![x], BTreeSet::new());
        while let Some(x) = todo.pop() {
            if all.contains(&x) {
                return true;
            }
            let op = &self.f.ops[x];
            if !op.is_effect() && !matches!(op, Op::Phi(_)) && seen.insert(x) {
                todo.extend(op.uses());
            }
        }
        false
    }

    /// Whether block `b` does anything that goes by one of `all`.
    fn reads(&self, b: usize, all: &BTreeSet<V>) -> bool {
        let b = &self.f.blocks[b];
        let effs = b.effs.iter().filter(|&&e| self.live[e]);
        let mut effs = effs.flat_map(|&e| match &self.f.ops[e] {
            Op::Call(To::Fn(k), args) => {
                let args = args.iter().enumerate();
                let args = args.filter(|a| looks(self.w, *k, a.0));
                args.map(|a| *a.1).collect::<Vec<V>>()
            }
            op => op.uses().to_vec(),
        });
        effs.any(|x| self.of(x, all)) || b.term.uses().iter().any(|&x| self.of(x, all))
    }

    fn number(&self, x: V, at: &Known) -> Option<u32> {
        self.f.konst(x).or_else(|| at.is.get(&x).copied())
    }

    /// Whether `c` is so, if that is known.
    fn so(&self, c: V, at: &Known) -> Option<bool> {
        if let Some(n) = self.number(c, at) {
            return Some(n != 0);
        }
        if let Some((_, so)) = at.so.iter().find(|s| self.same(*s.0, c)) {
            return Some(*so);
        }
        match self.f.ops[c] {
            Op::LNot(a) => self.so(a, at).map(|so| !so),
            Op::Rel(r, a, b) => {
                if let (Some(a), Some(b)) = (self.number(a, at), self.number(b, at)) {
                    return Some(eval_rel(r, a, b));
                }
                // The same asked the other way.
                let (r, a, b) = match r {
                    Rel::Eq => (Rel::Ne, a, b),
                    Rel::Ne => (Rel::Eq, a, b),
                    Rel::Ult => (Rel::Ule, b, a),
                    Rel::Ule => (Rel::Ult, b, a),
                    Rel::Slt => (Rel::Sle, b, a),
                    Rel::Sle => (Rel::Slt, b, a),
                };
                let not = |s: &(&V, &bool)| match self.f.ops[*s.0] {
                    Op::Rel(o, x, y) => o == r && self.same(x, a) && self.same(y, b),
                    _ => false,
                };
                at.so.iter().find(not).map(|s| !s.1)
            }
            _ => None,
        }
    }

    /// Whether two are one value, where both are worked out at one place.
    fn same(&self, a: V, b: V) -> bool {
        let (x, y) = (&self.f.ops[a], &self.f.ops[b]);
        a == b
            || !x.is_effect()
                && !matches!(x, Op::Phi(_) | Op::Undef(_))
                && std::mem::discriminant(x) == std::mem::discriminant(y)
                && match (x, y) {
                    (Op::Rel(o, ..), Op::Rel(p, ..)) if o != p => false,
                    (Op::Bin(o, ..), Op::Bin(p, ..)) if o != p => false,
                    (Op::Rel(..) | Op::Bin(..) | Op::Not(_) | Op::Neg(_) | Op::LNot(_), _) => {
                        let (x, y) = (x.uses(), y.uses());
                        x.iter().zip(&y).all(|(a, b)| self.same(*a, *b))
                    }
                    _ => x == y,
                }
    }
}
