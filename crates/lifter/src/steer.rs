//! Inputs for the code that made-up ones don't get to.
//!
//! A run is followed with what every value was made from: the arguments, the
//! words memory held, what the calls gave. That is done over the values, and
//! over the decoded blocks before any rule has been at them
//! ([`crate::build`]): a condition the values lost they would never ask for. Where a condition
//! has only ever gone one way, those are changed, one or two at a time, to
//! make it go the other ([`Path::turn`]). What comes of it is an input like
//! any other: nothing here is believed, it is only run.

use crate::arm::Turn;
use crate::check::{BIOS, Bad, Checker, Env, SP, STEPS};
use crate::inputs::{Input, Rng, slot};
use crate::mem::{Mem, Quick};
use crate::value::{Bin, Fun, Op, Rel, Term, To, V, W};
use crate::word::pointer;
use crate::word::{eval_bin, eval_rel, mask};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A value of the run, by its place in [`Path::nodes`].
type N = usize;

/// Something a run is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Leaf {
    Param(usize),
    /// A word of memory as this call left it, or as the run began.
    Mem(u32, W, Option<usize>),
    /// What this call gave, and of which function.
    Gave(usize, u32),
}

#[derive(Clone, Debug)]
enum Made {
    /// Of nothing that could be changed.
    Known,
    /// What a real callee gave, or bytes that came to memory one by one.
    Given,
    /// Which, and how many calls there had been.
    Leaf(Leaf, usize),
    /// Of other nodes: the operands are theirs.
    Op(Op),
}

struct Node {
    val: u32,
    made: Made,
}

/// What is asked of a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ask {
    /// What it is: a condition, or which case of a switch.
    Is,
    /// Whether the two it compares are one: there `<` isn't `<=`.
    Equal,
    /// Whether their top bits differ, or its own is set: there signed isn't
    /// unsigned.
    Sign,
}

/// Which way a condition goes, or what else is seen of a value.
pub type Way = (V, Ask, u32);

/// A condition on the way.
struct Cond {
    way: (V, Ask),
    node: N,
    /// Of a switch, its cases.
    cases: Option<Vec<u32>>,
    /// The calls made before it, and the addresses used.
    calls: usize,
    addrs: usize,
    /// Whether the run turned by it, and it isn't only looked at.
    turned: bool,
}

/// What is in memory: a byte of a value stored, or of a word loaded.
#[derive(Clone, Copy)]
enum Byte {
    Stored(N, u8),
    Found(Leaf, u8),
}

/// A run and what its conditions were made from.
pub struct Path {
    nodes: Vec<Node>,
    conds: Vec<Cond>,
    /// The addresses used, and how many calls had been made.
    addrs: Vec<(N, W, usize)>,
    /// Those of them that C has on their alignment whatever it does: half a
    /// word's, and of a whole struct.
    even: BTreeSet<N>,
    /// How many calls the run was compared for: nothing after the last
    /// was, if it was cut short there.
    calls: usize,
}

/// New values: what, from how many calls on, and which.
type Change = Vec<(Leaf, usize, u32)>;

struct Walk<'a> {
    c: &'a Checker<'a>,
    f: &'a Fun,
    i: &'a Input,
    env: Env<N>,
    shadow: HashMap<u32, Byte, Quick>,
    wrote: HashMap<u32, usize, Quick>,
    calls: usize,
    p: Path,
}

impl Path {
    /// `f`, one or the other, run on `i`, which has been run before. Leaves the memory
    /// as it was.
    pub fn of(c: &Checker, f: &Fun, mem: &mut Mem, i: &Input) -> Path {
        let mut w = Walk {
            c,
            f,
            i,
            env: Env::new(f),
            shadow: HashMap::default(),
            wrote: HashMap::default(),
            calls: 0,
            p: Path {
                nodes: vec![],
                conds: vec![],
                addrs: vec![],
                even: BTreeSet::new(),
                calls: i.calls,
            },
        };
        // However it ends, what came before is a path.
        let _ = w.run(mem);
        mem.reset();
        mem.work += w.p.nodes.len() as u64;
        w.p
    }

    /// The ways its conditions went; `met`: only those before the last call
    /// that was compared.
    pub fn ways(&self, met: bool) -> impl Iterator<Item = Way> + '_ {
        let of = |c: &Cond| (c.way.0, c.way.1, self.nodes[c.node].val);
        let some = self.conds.iter();
        some.filter(move |c| !met || c.calls < self.calls).map(of)
    }

    /// The ways its conditions could have gone and `seen` hasn't, each where
    /// it first and where it last came up. `all`: what else is asked of
    /// them, too.
    pub fn turns(&self, seen: &BTreeSet<Way>, all: bool) -> Vec<(Way, usize)> {
        let mut at: BTreeMap<Way, (usize, usize)> = BTreeMap::new();
        for (n, c) in self.conds.iter().enumerate() {
            if matches!(self.nodes[c.node].made, Made::Known | Made::Given) {
                continue;
            }
            let other = [1 - self.nodes[c.node].val.min(1)];
            for &to in c.cases.as_deref().unwrap_or(&other) {
                let way = (c.way.0, c.way.1, to);
                // That two differ, or a sign isn't there, tells nothing.
                let tells = c.way.1 == Ask::Is || all && to == 1;
                if tells && !seen.contains(&way) {
                    at.entry(way).or_insert((n, n)).1 = n;
                }
            }
        }
        let mut out: Vec<(Way, usize)> = vec![];
        for (w, (a, b)) in at {
            out.push((w, a));
            if a != b {
                out.push((w, b));
            }
        }
        // The last first: what led there stays as it was.
        out.sort_by_key(|x| std::cmp::Reverse(x.1));
        out
    }

    /// What `n` is made from, in order, up to a limit.
    fn slice(&self, n: N) -> Vec<N> {
        let mut seen = BTreeSet::from([n]);
        let mut todo = vec![n];
        while let Some(n) = todo.pop() {
            if let Made::Op(o) = &self.nodes[n].made {
                for u in o.uses() {
                    if seen.len() < 120 && seen.insert(u) {
                        todo.push(u);
                    }
                }
            }
        }
        seen.into_iter().collect()
    }

    fn leaves(&self, slice: &[N]) -> BTreeSet<Leaf> {
        let of = |&n: &N| match self.nodes[n].made {
            Made::Leaf(l, _) => Some(l),
            _ => None,
        };
        slice.iter().filter_map(of).collect()
    }

    /// The last of `slice` with `change` made.
    fn eval(&self, mem: &mut Mem, slice: &[N], change: &Change) -> Option<u32> {
        mem.work += 1 + slice.len() as u64 / 4;
        let mut vals: Vec<u32> = Vec::with_capacity(slice.len());
        for &n in slice {
            let node = &self.nodes[n];
            let of = |v: V| match slice.binary_search(&v) {
                Ok(k) => vals[k],
                // Past the limit.
                Err(_) => self.nodes[v].val,
            };
            let v = match &node.made {
                Made::Known | Made::Given => node.val,
                Made::Leaf(l, at) => {
                    let new = change.iter().find(|c| c.0 == *l && *at >= c.1);
                    new.map_or(node.val, |c| c.2)
                }
                Made::Op(Op::Load(w, a)) => {
                    let a = of(*a);
                    if a >> 24 != 8 && a >> 24 != 9 {
                        return None;
                    }
                    mem.load(*w, a)
                }
                Made::Op(o) => pure(o, of)?,
            };
            vals.push(v);
        }
        vals.last().copied()
    }

    /// Numbers that may turn a condition made from `l`: near what it is
    /// compared with, here and on the way.
    fn tries(&self, c: &Checker, l: Leaf, now: u32, slices: &[Vec<N>]) -> Vec<u32> {
        let w = match l {
            Leaf::Mem(_, w, _) => w,
            _ => W::W,
        };
        let mut out: Vec<u32> = vec![];
        let mut near = |x: u32| out.extend([x, x.wrapping_add(1), x.wrapping_sub(1)]);
        let mut shifts = BTreeSet::from([0u32]);
        let mut fields = vec![];
        let mut consts = BTreeSet::new();
        let mut gaps = vec![];
        for &n in slices.iter().flatten() {
            let Made::Op(o) = &self.nodes[n].made else {
                continue;
            };
            let val = |v: V| self.nodes[v].val;
            let known = |v: V| matches!(self.nodes[v].made, Made::Known);
            for u in o.uses().into_iter().filter(|&u| known(u)) {
                consts.insert(val(u));
            }
            match o {
                Op::Bits { lo, n, .. } => {
                    shifts.insert(*lo as u32);
                    fields.push((*lo as u32, mask(*n)));
                }
                Op::Bin(Bin::And, a, b) => {
                    for m in [*a, *b].into_iter().filter(|&v| known(v)).map(val) {
                        if m != 0 {
                            let lo = m.trailing_zeros();
                            fields.push((lo, m >> lo));
                        }
                    }
                }
                Op::Bin(Bin::Shl | Bin::Shr, _, b) | Op::Bin(Bin::Sar, _, b) if known(*b) => {
                    shifts.insert(val(*b) & 31);
                }
                Op::Rel(_, a, b) => gaps.push(val(*b).wrapping_sub(val(*a))),
                Op::Carry(a, b, _) | Op::Over(a, b, _) => {
                    gaps.push((!val(*b)).wrapping_sub(val(*a)));
                }
                _ => {}
            }
        }
        // Up and down again is a field.
        for &up in &shifts {
            for &down in shifts.iter().filter(|&&d| d > up) {
                fields.push((down - up, !0 >> down));
            }
        }
        // What is taken from a number is added to it turned round.
        let turned: Vec<u32> = consts.iter().map(|k| k.wrapping_neg()).collect();
        consts.extend(turned);
        for &k in &consts {
            near(k);
            for &s in &shifts {
                near(k << s);
                near(k >> s);
            }
            for &(lo, m) in &fields {
                for k in [k, k.wrapping_add(1), k.wrapping_sub(1), k >> lo] {
                    near(now & !(m << lo) | (k & m) << lo);
                }
            }
        }
        for d in gaps {
            for &s in &shifts {
                for d in [d >> s, ((d as i32) >> s) as u32, d << s] {
                    near(now.wrapping_add(d));
                    near(now.wrapping_sub(d));
                }
            }
        }
        near(now);
        out.extend(0..if w == W::B { 256 } else { 130 });
        out.extend((0..32).flat_map(|k| [1 << k, now ^ 1 << k, (1u32 << k).wrapping_neg()]));
        for (lo, m) in fields {
            out.extend((0..=m.min(31)).map(|k| now & !(m << lo) | k << lo));
        }
        if w == W::W {
            out.extend((0..8).map(|k| slot(&mut Rng(k))));
        }
        let mut seen = BTreeSet::new();
        out.retain(|&x| x & w.mask() == x && x != now && c.may_be(l, x) && seen.insert(x));
        out
    }

    /// Changes that make condition `k` go `to`, the likeliest first: those
    /// that leave the way there as it was.
    fn turn(&self, c: &Checker, mem: &mut Mem, k: usize, to: u32, r: &mut Rng) -> Vec<Change> {
        let cond = &self.conds[k];
        let slice = self.slice(cond.node);
        let before = Before::of(self, k);
        let mut out: Vec<(usize, Change)> = vec![];
        let leaves = self.leaves(&slice);
        for &l in leaves.iter().take(8) {
            let (now, last) = self.now(l, &slice);
            let way = before.of_leaf(l);
            let mut all: Vec<Vec<N>> = vec![slice.clone()];
            all.extend(way.iter().take(30).map(|w| w.1.clone()));
            let tries = self.tries(c, l, now, &all);
            let mut best = usize::MAX;
            // From the start on, or only from the last call before.
            for from in BTreeSet::from([0, last]) {
                if from > 0 && !matches!(l, Leaf::Mem(..)) {
                    continue;
                }
                let mut good = 0;
                for &x in &tries {
                    let ch = vec![(l, from, x)];
                    if self.eval(mem, &slice, &ch) != Some(to) {
                        continue;
                    }
                    let (bad, first) = before.broken(self, mem, way, &ch);
                    if bad > 0 && bad < best {
                        // The first it breaks may be mended by another.
                        best = bad;
                        if let Some(more) = self.mend(c, mem, &before, first, &ch, &slice, to) {
                            out.push((0, more));
                        }
                    }
                    if bad == 0 || out.len() < 2 {
                        out.push((bad, ch));
                        good += (bad == 0) as usize;
                    }
                    if good == 3 {
                        break;
                    }
                }
                if good > 0 {
                    break;
                }
            }
        }
        if out.is_empty() && leaves.len() > 1 {
            // Two at once, by luck.
            let ls: Vec<Leaf> = leaves.into_iter().take(8).collect();
            let all = [slice.clone()];
            let tries: Vec<_> = (ls.iter())
                .map(|&l| self.tries(c, l, self.now(l, &slice).0, &all))
                .collect();
            for _ in 0..300 {
                let (a, b) = (r.below(ls.len()), r.below(ls.len()));
                if a == b || tries[a].is_empty() || tries[b].is_empty() {
                    continue;
                }
                let ch = vec![(ls[a], 0, r.one(&tries[a])), (ls[b], 0, r.one(&tries[b]))];
                if self.eval(mem, &slice, &ch) == Some(to) {
                    out.push((1, ch));
                    if out.len() == 2 {
                        break;
                    }
                }
            }
        }
        out.sort_by_key(|x| x.0);
        out.into_iter().map(|x| x.1).take(4).collect()
    }

    /// `ch`, and something else changed so that condition `k`, which it
    /// breaks, goes as it went.
    #[allow(clippy::too_many_arguments)]
    fn mend(
        &self,
        c: &Checker,
        mem: &mut Mem,
        before: &Before,
        k: Option<usize>,
        ch: &Change,
        goal: &[N],
        to: u32,
    ) -> Option<Change> {
        let node = self.conds[k?].node;
        let slice = self.slice(node);
        let was = self.nodes[node].val;
        for &l in self.leaves(&slice).iter().take(6) {
            if l == ch[0].0 {
                continue;
            }
            let way = before.of_leaf(l);
            let (now, _) = self.now(l, &slice);
            for x in self.tries(c, l, now, std::slice::from_ref(&slice)) {
                let mut ch = ch.clone();
                ch.push((l, 0, x));
                if self.eval(mem, &slice, &ch) == Some(was)
                    && self.eval(mem, goal, &ch) == Some(to)
                    && before.broken(self, mem, way, &ch).0 == 0
                {
                    return Some(ch);
                }
            }
        }
        None
    }

    /// What `l` is in `slice`, and how many calls there had been where it
    /// was last loaded.
    fn now(&self, l: Leaf, slice: &[N]) -> (u32, usize) {
        let of = |&n: &N| match self.nodes[n].made {
            Made::Leaf(x, at) if x == l => Some((self.nodes[n].val, at)),
            _ => None,
        };
        slice.iter().filter_map(of).max_by_key(|x| x.1).unwrap()
    }

    /// Inputs like `i`, whose path this is, that make condition `k` go `to`.
    pub fn inputs(
        &self,
        c: &Checker,
        mem: &mut Mem,
        i: &Input,
        (k, to): (usize, u32),
        r: &mut Rng,
    ) -> Vec<Input> {
        let changes = self.turn(c, mem, k, to, r);
        let calls = self.conds[k].calls;
        let one = |ch: Change| changed(i, calls, ch).map(|i| c.fitted(i));
        changes.into_iter().filter_map(one).collect()
    }

    /// `i`, whose path this is, with a number it was given on its alignment
    /// where the first access is off for that.
    pub fn straight(&self, i: &Input) -> Straight {
        let mut own = false;
        for &(n, w, calls) in &self.addrs {
            if self.nodes[n].val.is_multiple_of(w.bytes()) {
                continue;
            }
            own = true;
            match self.start(n, w) {
                From::Leaf(l, x) => {
                    let new = changed(i, calls, vec![(l, 0, x & !(w.bytes() - 1))]);
                    return new.map_or(Straight::Lost, Straight::To);
                }
                From::Wild => return Straight::Lost,
                From::Steps => {}
            }
        }
        if own { Straight::Own } else { Straight::Lost }
    }

    /// Where it comes from that address `n` is off `w`'s alignment.
    fn start(&self, n: N, w: W) -> From {
        let off = |x: u32| !x.is_multiple_of(w.bytes());
        let address = |x: u32| pointer(x) || crate::mem::stack(x);
        let (mut fixed, mut wild, mut all) = (false, false, vec![]);
        let mut todo = vec![n];
        while let Some(n) = todo.pop() {
            let val = self.nodes[n].val;
            match &self.nodes[n].made {
                Made::Known => fixed |= address(val),
                Made::Leaf(l, _) => all.push((*l, val)),
                Made::Op(Op::Bin(Bin::Add, a, b)) => todo.extend([*a, *b]),
                Made::Op(Op::Bin(Bin::Sub, a, _) | Op::Copy(a)) => todo.push(*a),
                Made::Op(Op::Bits { v, lo: 0, .. }) => todo.push(*v),
                Made::Op(Op::Sel(c, a, b)) => {
                    todo.push(if self.nodes[*c].val != 0 { *a } else { *b });
                }
                // Steps as long as it was told, an odd number of them: what
                // has an odd size itself is read a byte at a time.
                Made::Op(Op::Bin(Bin::Mul, a, b))
                    if [*a, *b]
                        .iter()
                        .any(|n| !self.nodes[*n].val.is_multiple_of(2)) =>
                {
                    todo.extend([*a, *b]);
                }
                // So many times a number, or a part of one.
                Made::Op(Op::Bin(Bin::Mul | Bin::Shl | Bin::And, ..)) => {}
                // Put together, or out of a table by a number that may be
                // past its end.
                Made::Given | Made::Op(_) => wild |= off(val),
            }
        }
        // A number added to an address may be off it for a word: the code
        // has to go by what it is.
        let based = fixed || all.iter().any(|x| address(x.1));
        let any = !based || w == W::H || self.even.contains(&n);
        let given = |x: &(Leaf, u32)| off(x.1) && (any || address(x.1));
        match all.into_iter().find(given) {
            Some((l, x)) => From::Leaf(l, x),
            None if wild => From::Wild,
            None => From::Steps,
        }
    }
}

/// Where an address off its alignment comes from.
enum From {
    /// Something the run was given, and what that is.
    Leaf(Leaf, u32),
    /// Something that nothing can be done about.
    Wild,
    /// What the function adds.
    Steps,
}

/// What can be done about an access off its alignment.
pub enum Straight {
    /// This input has the pointer it came from on it.
    To(Input),
    /// Nothing: every pointer is, and the function goes off it.
    Own,
    /// It isn't known where it came from.
    Lost,
}

/// `i` with other values, which goes as it did for `calls` calls.
fn changed(i: &Input, calls: usize, ch: Change) -> Option<Input> {
    let mut i = i.clone();
    i.calls = crate::inputs::CALLS;
    i.gave.truncate(calls);
    for (l, from, x) in ch {
        match l {
            Leaf::Param(n) => i.params[n] = x,
            Leaf::Gave(n, _) => *i.gave.get_mut(n)?.gives.first_mut()? = x,
            Leaf::Mem(a, w, by) => {
                i.held.insert(a);
                match by.max(from.checked_sub(1)) {
                    None => i.pokes.push((a, w, x)),
                    // Real callees do as they do.
                    Some(_) if i.real => return None,
                    Some(n) => {
                        let bytes = x.to_le_bytes();
                        let at = (0..w.bytes()).map(|k| (a + k, bytes[k as usize]));
                        i.gave.get_mut(n)?.puts.extend(at);
                    }
                }
            }
        }
    }
    Some(i)
}

/// What a path to some condition takes: the conditions before it, and the
/// addresses, by what they are made from.
struct Before {
    by: BTreeMap<Leaf, Vec<(What, Vec<N>)>>,
}

#[derive(Clone, Copy)]
enum What {
    Cond(usize),
    Addr(W),
}

impl Before {
    fn of(p: &Path, k: usize) -> Before {
        let mut by: BTreeMap<Leaf, Vec<(What, Vec<N>)>> = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut add = |what: What, n: N| {
            if matches!(p.nodes[n].made, Made::Known | Made::Given) || !seen.insert(n) {
                return;
            }
            let s = p.slice(n);
            for l in p.leaves(&s) {
                by.entry(l).or_default().push((what, s.clone()));
            }
        };
        let conds = p.conds[..k].iter().enumerate().filter(|c| c.1.turned);
        for (n, c) in conds.rev().take(150) {
            add(What::Cond(n), c.node);
        }
        for &(n, w, _) in p.addrs[..p.conds[k].addrs].iter().rev().take(150) {
            add(What::Addr(w), n);
        }
        Before { by }
    }

    fn of_leaf(&self, l: Leaf) -> &[(What, Vec<N>)] {
        self.by.get(&l).map_or(&[], |v| v)
    }

    /// How many of `way` go elsewhere with `ch`, and the first condition
    /// that does.
    fn broken(
        &self,
        p: &Path,
        mem: &mut Mem,
        way: &[(What, Vec<N>)],
        ch: &Change,
    ) -> (usize, Option<usize>) {
        let (mut bad, mut first) = (0, None);
        for (what, s) in way {
            let v = p.eval(mem, s, ch);
            match what {
                What::Cond(k) if v != Some(p.nodes[p.conds[*k].node].val) => {
                    bad += 1;
                    first = Some(*k);
                }
                What::Addr(w)
                    if v.is_none_or(|a| {
                        !a.is_multiple_of(w.bytes()) || !(0x0100_0000..0x0a00_0000).contains(&a)
                    }) =>
                {
                    bad += 10;
                }
                _ => {}
            }
        }
        (bad, first)
    }
}

/// An operation with no effect.
fn pure(o: &Op, g: impl Fn(V) -> u32) -> Option<u32> {
    use armv4t::decode::ShiftType;
    use armv4t::sem::prim::{add_with_carry, shift};
    Some(match *o {
        Op::Copy(a) => g(a),
        Op::Not(a) => !g(a),
        Op::Neg(a) => g(a).wrapping_neg(),
        Op::LNot(a) => (g(a) == 0) as u32,
        Op::Bin(o, a, b) => eval_bin(o, g(a), g(b))?,
        Op::Rel(o, a, b) => eval_rel(o, g(a), g(b)) as u32,
        Op::Sel(c, a, b) => g(if g(c) != 0 { a } else { b }),
        Op::Bits { v, lo, n, signed } => {
            let x = g(v) >> lo & mask(n);
            if signed && x >> (n - 1) & 1 != 0 {
                x | !mask(n)
            } else {
                x
            }
        }
        Op::Carry(a, b, c) => add_with_carry(g(a), g(b), g(c) != 0).1 as u32,
        Op::Over(a, b, c) => add_with_carry(g(a), g(b), g(c) != 0).2 as u32,
        Op::ShCarry { kind, v, amt, cin } => {
            let kind = [
                ShiftType::Lsl,
                ShiftType::Lsr,
                ShiftType::Asr,
                ShiftType::Ror,
            ][kind as usize & 3];
            shift(kind, g(v), g(amt), g(cin) != 0).1 as u32
        }
        _ => return None,
    })
}

impl Walk<'_> {
    fn node(&mut self, val: u32, made: Made) -> N {
        self.p.nodes.push(Node { val, made });
        self.p.nodes.len() - 1
    }

    fn known(&mut self, val: u32) -> N {
        self.node(val, Made::Known)
    }

    /// What else is asked of `op`, whose operands are nodes.
    fn asks(&mut self, v: V, op: &Op, n: N) {
        if matches!(self.p.nodes[n].made, Made::Known | Made::Given) {
            return;
        }
        let top = |v: N, lo: u8| Op::Bits {
            v,
            lo,
            n: 1,
            signed: false,
        };
        let mut add = |op: Op| {
            let val = pure(&op, |n| self.p.nodes[n].val).unwrap();
            self.node(val, Made::Op(op))
        };
        match *op {
            Op::Rel(r, a, b) if !matches!(r, Rel::Eq | Rel::Ne) => {
                let same = add(Op::Rel(Rel::Eq, a, b));
                let differ = add(Op::Bin(Bin::Xor, a, b));
                let sign = add(top(differ, 31));
                self.cond((v, Ask::Equal), same, None, false);
                self.cond((v, Ask::Sign), sign, None, false);
            }
            // A comparison is a sum with the other's bits turned round.
            Op::Carry(a, b, _) | Op::Over(a, b, _) => {
                let b = add(Op::Not(b));
                let same = add(Op::Rel(Rel::Eq, a, b));
                let differ = add(Op::Bin(Bin::Xor, a, b));
                let sign = add(top(differ, 31));
                self.cond((v, Ask::Equal), same, None, false);
                self.cond((v, Ask::Sign), sign, None, false);
            }
            Op::Bits { v: x, lo, n, .. } if n == 8 || n == 16 => {
                let sign = add(top(x, lo + n - 1));
                self.cond((v, Ask::Sign), sign, None, false);
            }
            _ => {}
        }
    }

    fn cond(&mut self, way: (V, Ask), node: N, cases: Option<Vec<u32>>, turned: bool) {
        self.p.conds.push(Cond {
            way,
            node,
            cases,
            calls: self.calls,
            addrs: self.p.addrs.len(),
            turned,
        });
    }

    fn get(&mut self, v: V) -> Option<N> {
        if let Some(n) = self.env.get(v) {
            return Some(n);
        }
        let n = match &self.f.ops[v] {
            Op::Const(c) => self.known(*c),
            Op::Param(n) => {
                let x = self.i.params.get(*n).copied()?;
                self.node(x, Made::Leaf(Leaf::Param(*n), 0))
            }
            Op::Sp(o) => self.known(SP.wrapping_add(*o as u32)),
            Op::Undef(_) | Op::Entry(_) => self.known(0xbad0_bad0),
            op => {
                let mut op = op.clone();
                for u in op.uses_mut() {
                    *u = self.get(*u)?;
                }
                let nodes = &self.p.nodes;
                let val = pure(&op, |n| nodes[n].val)?;
                let known = |&u: &N| matches!(nodes[u].made, Made::Known);
                let made = match op.uses().iter().all(known) {
                    true => Made::Known,
                    false => Made::Op(op.clone()),
                };
                let n = self.node(val, made);
                match op {
                    Op::Sel(c, ..) => self.cond((v, Ask::Is), c, None, false),
                    Op::Rel(..) => self.cond((v, Ask::Is), n, None, false),
                    _ => {}
                }
                self.asks(v, &op, n);
                n
            }
        };
        self.env.now(v, n);
        Some(n)
    }

    /// What the CPU makes of `n`, loaded at `a`, if that is off.
    fn turned(&mut self, n: N, w: W, a: N, how: Turn) -> N {
        let off = self.p.nodes[a].val % w.bytes();
        let by = self.known(8 * off);
        let op = match how {
            _ if off == 0 => return n,
            Turn::Below => return n,
            Turn::Turned => Op::Bin(Bin::Ror, n, by),
            Turn::Byte => Op::Bits {
                v: n,
                lo: 8,
                n: 8,
                signed: true,
            },
        };
        let val = pure(&op, |n| self.p.nodes[n].val).unwrap();
        self.node(val, Made::Op(op))
    }

    fn load(&mut self, mem: &mut Mem, w: W, a: N) -> N {
        self.p.addrs.push((a, w, self.calls));
        let at = self.p.nodes[a].val & !(w.bytes() - 1);
        let val = mem.load(w, at);
        if mem.fresh != 0 && crate::mem::device(at, w) {
            return self.node(val, Made::Given);
        }
        if at >> 24 == 8 || at >> 24 == 9 {
            let known = matches!(self.p.nodes[a].made, Made::Known);
            return self.node(
                val,
                if known {
                    Made::Known
                } else {
                    Made::Op(Op::Load(w, a))
                },
            );
        }
        let bytes: Vec<Option<Byte>> = (0..w.bytes())
            .map(|k| self.shadow.get(&(at + k)).copied())
            .collect();
        let whole = |s: u8| {
            bytes.iter().enumerate().all(|(k, b)| match (bytes[0], b) {
                (Some(Byte::Stored(n, _)), Some(Byte::Stored(m, j))) => {
                    n == *m && *j == s + k as u8
                }
                (Some(Byte::Found(l, _)), Some(Byte::Found(m, j))) => l == *m && *j == s + k as u8,
                _ => false,
            })
        };
        let bits = |v: N, s: u8| Op::Bits {
            v,
            lo: 8 * s,
            n: 8 * w.bytes() as u8,
            signed: false,
        };
        match bytes[0] {
            Some(Byte::Stored(n, s)) if whole(s) => {
                let known = matches!(self.p.nodes[n].made, Made::Known);
                if s == 0 && self.p.nodes[n].val == val {
                    // A number the code put there is no address off its
                    // alignment: two things were given one place.
                    return match known && !val.is_multiple_of(4) && !crate::mem::stack(at) {
                        true => self.node(val, Made::Given),
                        false => n,
                    };
                }
                match self.p.nodes[n].made {
                    Made::Known => self.known(val),
                    _ => self.node(val, Made::Op(bits(n, s))),
                }
            }
            Some(Byte::Found(l, s)) if whole(s) => {
                let Leaf::Mem(a, of, _) = l else {
                    unreachable!()
                };
                if of == w {
                    return self.node(val, Made::Leaf(l, self.calls));
                }
                let all = mem.load(of, a);
                let n = self.node(all, Made::Leaf(l, self.calls));
                self.node(val, Made::Op(bits(n, s)))
            }
            None if bytes.iter().all(Option::is_none) && !crate::mem::stack(at) => {
                let by = (0..w.bytes()).filter_map(|k| self.wrote.get(&(at + k)));
                let l = Leaf::Mem(at, w, by.max().copied());
                for k in 0..w.bytes() {
                    self.shadow.insert(at + k, Byte::Found(l, k as u8));
                }
                self.node(val, Made::Leaf(l, self.calls))
            }
            _ => self.node(val, Made::Given),
        }
    }

    fn run(&mut self, mem: &mut Mem) -> Result<(), Bad> {
        let lost = Bad::Other("lost");
        let c = self.c;
        let f = self.f;
        let mut t = c.enter(mem, self.i);
        let (mut b, mut from) = (0, usize::MAX);
        for _ in 0..STEPS / 4 {
            let bl = &f.blocks[b];
            let mut next = vec![];
            for &p in &bl.phis {
                let Op::Phi(a) = &f.ops[p] else { continue };
                let v = a.iter().find(|x| x.0 == from).ok_or(lost.clone())?.1;
                self.env.next();
                let n = self.get(v).ok_or(lost.clone())?;
                next.push((p, n));
            }
            for (p, n) in next {
                self.env.stays(p, n);
            }
            for &e in &bl.effs {
                self.env.next();
                let mut get = |v: V| self.get(v).ok_or(lost.clone());
                let n = match &f.ops[e] {
                    Op::Load(w, a) => {
                        let a = get(*a)?;
                        let n = self.load(mem, *w, a);
                        let how = c.arm.turn(f.at.get(&e));
                        if how == Turn::Below {
                            self.p.even.insert(a);
                        }
                        let n = self.turned(n, *w, a, how);
                        if *w != W::W {
                            let all = Op::Bits {
                                v: n,
                                lo: 0,
                                n: 8 * w.bytes() as u8,
                                signed: false,
                            };
                            self.asks(e, &all, n);
                        }
                        n
                    }
                    Op::Store(w, a, v) => {
                        let (a, v) = (get(*a)?, get(*v)?);
                        self.p.addrs.push((a, *w, self.calls));
                        let at = self.p.nodes[a].val & !(w.bytes() - 1);
                        mem.store(*w, at, self.p.nodes[v].val);
                        for k in 0..w.bytes() {
                            self.shadow.insert(at + k, Byte::Stored(v, k as u8));
                        }
                        continue;
                    }
                    Op::Call(to, args) => {
                        let args = args
                            .iter()
                            .map(|&a| get(a))
                            .collect::<Result<Vec<_>, _>>()?;
                        let to = match to {
                            To::Fn(k) => *k,
                            To::Ptr(p) => {
                                let p = get(*p)?;
                                crate::value::pointed(self.p.nodes[p].val)
                            }
                            To::Swi(n) => BIOS | *n as u32,
                            To::Wait(w, at) => w.id(*at),
                            To::Cpu(c) => c.id(),
                        };
                        let vals = args.iter().map(|&a| self.p.nodes[a].val).collect();
                        let before = mem.undo.len();
                        let had = t.events.len();
                        let all = c.answer(&mut t, mem, self.i, to, vals)?;
                        let x = all.first().copied().unwrap_or(0);
                        if let Some(d) = c.w.division(to)
                            && let [a, b] = args[..]
                        {
                            self.node(x, Made::Op(Op::Bin(d, a, b)))
                        } else if t.events.len() > had {
                            for u in &mem.undo[before..] {
                                self.shadow.remove(&u.0);
                                self.wrote.insert(u.0, had);
                            }
                            self.calls = had + 1;
                            let made = match to >> 24 == BIOS >> 24 {
                                true => Made::Known,
                                false if self.i.real => Made::Given,
                                false => Made::Leaf(Leaf::Gave(had, to), 0),
                            };
                            let first = self.node(x, made);
                            for &(n, v) in c.parts.get(&e).into_iter().flatten() {
                                let n = match n {
                                    0 => first,
                                    _ => self.known(all.get(n).copied().unwrap_or(0)),
                                };
                                self.env.stays(v, n);
                            }
                            first
                        } else {
                            self.known(x)
                        }
                    }
                    _ => continue,
                };
                self.env.stays(e, n);
            }
            self.env.next();
            let to = match &bl.term {
                Term::Jump(t) => *t,
                Term::Br(v, x, y) => {
                    let n = self.get(*v).ok_or(lost.clone())?;
                    self.cond((*v, Ask::Is), n, None, true);
                    if self.p.nodes[n].val != 0 { *x } else { *y }
                }
                Term::Switch(v, cases, d) => {
                    let n = self.get(*v).ok_or(lost.clone())?;
                    let mut all: Vec<u32> = cases.iter().map(|c| c.0).collect();
                    if d.is_some() {
                        // One that is none of them, if there is one near.
                        let top = all.iter().max().map_or(0, |m| m.wrapping_add(1));
                        all.push(top);
                    }
                    self.cond((*v, Ask::Is), n, Some(all), true);
                    let v = self.p.nodes[n].val;
                    let to = cases.iter().find(|c| c.0 == v).map(|c| c.1).or(*d);
                    to.ok_or(lost.clone())?
                }
                _ => return Ok(()),
            };
            (from, b) = (b, to);
        }
        Ok(())
    }
}
