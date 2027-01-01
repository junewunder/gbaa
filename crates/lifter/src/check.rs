//! Checking a level against the ARM interpreter: the same inputs, the same
//! calls with the same arguments and memory, the same end.
//!
//! A run of the ARM code ([`crate::arm`]) also says what a comparison of
//! the two traces alone would miss: which words nothing had set, and which
//! words it put on the stack for somebody else to read.

use crate::facts::Type;
use crate::game::{Game, pointer};
use crate::inputs::{Input, Maker, Rng};
use crate::mem::{Mem, STACK, stack};
use crate::value::{Fun, Op, Term, To, V, W};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A call one side made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Event {
    /// The function's key, or [`BIOS`] and the number of a BIOS call.
    pub to: u32,
    pub args: Vec<u32>,
    /// What changed since the call before.
    pub mem: BTreeMap<u32, u8>,
    /// What only the ARM code's run says.
    pub arm: Seen,
}

/// What a call of the ARM code shows beyond its arguments and memory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// Arguments and bytes that are what was there before: nothing set them.
    pub junk_args: BTreeSet<usize>,
    pub junk_mem: BTreeSet<u32>,
    /// It goes where a register says.
    pub by_pointer: bool,
    /// Words put where a call through a pointer finds its arguments past
    /// the fourth.
    pub passed: usize,
    /// Words of the frame this call can read and the function itself
    /// doesn't, that none of our objects holds.
    pub lost: Vec<i32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct End {
    pub ret: Vec<u32>,
    pub mem: BTreeMap<u32, u8>,
}

/// A run: its calls, and its end if it got there.
pub type Ran = (Trace, Option<End>);

/// Why a run stopped short.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bad {
    Steps,
    /// At a call that doesn't come back, or after as many as were asked for.
    Stopped,
    /// An access its width doesn't divide, which C never makes and the
    /// levels assume away: by the ARM instruction here, where known.
    Misaligned(u32),
    Other(&'static str),
}

pub const BIOS: u32 = 0x1000_0000;
pub const SP: u32 = STACK.0 + 0x7000;
/// Where callees run for real have theirs: below any frame.
pub const LOW: u32 = STACK.0 + 0x4000;
pub const STEPS: usize = 60_000;

pub struct Checker<'a> {
    pub w: &'a Game,
    pub f: &'a Fun,
    pub make: Maker<'a>,
    /// The frame's objects, by address.
    objs: Vec<std::ops::Range<u32>>,
    pub arm: crate::arm::Code,
}

/// One side's calls so far.
pub struct Trace {
    pub events: Vec<Event>,
    /// Memory's writes up to the last call.
    pub from: usize,
    /// What nothing had set at the end, of the ARM code's run.
    pub loose: Loose,
}

#[derive(Clone, Debug, Default)]
pub struct Loose {
    pub ret: bool,
    pub mem: BTreeSet<u32>,
}

/// A run that ended or was stopped; `Err` if it broke.
pub fn ran(t: Trace, end: Result<End, Bad>) -> Result<Ran, Bad> {
    match end {
        Ok(e) => Ok((t, Some(e))),
        Err(Bad::Steps | Bad::Stopped) => Ok((t, None)),
        Err(e) => Err(e),
    }
}

impl<'a> Checker<'a> {
    pub fn new(w: &'a Game, f: &'a Fun) -> Checker<'a> {
        let at = |o: i32| SP.wrapping_add_signed(o);
        Checker {
            w,
            f,
            make: Maker::new(w, f),
            objs: (f.objs.iter())
                .map(|o| at(o.off)..at(o.off) + o.size)
                .collect(),
            arm: crate::arm::Code::new(w, f),
        }
    }

    pub fn in_obj(&self, a: u32) -> bool {
        self.objs.iter().any(|o| o.contains(&a))
    }

    /// The start state in `mem`, and no calls yet.
    pub fn enter(&self, mem: &mut Mem, i: &Input) -> Trace {
        mem.salt = i.seed as u32;
        let mut r = Rng(i.junk);
        for k in 1..=self.arm.deep.div_ceil(4) {
            mem.store(W::W, SP - 4 * k, r.word());
        }
        for &(a, w, v) in &i.pokes {
            mem.store(w, a, v);
        }
        for (n, &p) in i.params.iter().enumerate().skip(4) {
            mem.store(W::W, SP + 4 * (n as u32 - 4), p);
        }
        Trace {
            events: vec![],
            from: mem.undo.len(),
            loose: Loose::default(),
        }
    }

    /// How it ended: the frame is gone by then.
    pub fn end(&self, mem: &Mem, t: &Trace, ret: Vec<u32>) -> End {
        let mem = mem.changed(t.from, |a| !stack(a));
        End { ret, mem }
    }

    /// A call: noted, then answered. Both sides come here, so the `n`th
    /// call gets the same answer on both.
    pub fn answer(
        &self,
        t: &mut Trace,
        mem: &mut Mem,
        i: &Input,
        to: u32,
        args: Vec<u32>,
    ) -> Result<(u32, u32), Bad> {
        let n = t.events.len();
        if let Some(d) = self.w.division(to) {
            let by = |k: usize| args.get(k).copied().unwrap_or(0);
            return match crate::simp::eval_bin(d, by(0), by(1)) {
                Some(x) => Ok((x, 0)),
                None => Err(Bad::Other("divides by zero")),
            };
        }
        if n >= i.calls {
            return Err(Bad::Stopped);
        }
        if mem.undo.len() > 400_000 {
            return Err(Bad::Steps);
        }
        t.events.push(Event {
            to,
            args: args.clone(),
            mem: mem.changed(t.from, |a| !stack(a) || self.in_obj(a)),
            arm: Seen::default(),
        });
        t.from = mem.undo.len();
        let mut r = Rng(i.seed ^ (n as u64) << 32 ^ to as u64);
        if to >> 24 == BIOS >> 24 {
            return Ok(bios(mem, to as u8, &args)?.unwrap_or_else(|| (r.word(), r.word())));
        }
        if i.real && self.w.blocks.contains_key(&to) {
            return crate::arm::callee(self.w, mem, to, &args);
        }
        self.fill(mem, i.seed ^ (n as u64) << 32 ^ to as u64, to, &args);
        // It may change what the function reads again.
        for &(a, w) in &self.make.seen.hot {
            if r.word() & 15 != 0 {
                continue;
            }
            let (old, v) = (mem.load(w, a), r.one(&self.make.dict));
            match self.make.seen.roles.get(&a) {
                Some(_) if old == 0 => {}
                Some(&(_, role)) => {
                    let v = self.make.play(&mut r, role, v);
                    mem.store(w, a, v);
                }
                None if pointer(old) => {}
                None => mem.store(w, a, v),
            }
        }
        let mut v = match r.below(4) {
            0 => r.word(),
            _ => r.one(&self.make.dict),
        };
        if let Some(t) = self.w.returns(to) {
            v = self.make.of_type(&mut r, t, v);
        }
        if let Some(role) = self.make.roles.result(to)
            && r.below(10) != 0
        {
            v = self.make.play(&mut r, role, v);
        }
        // What the analysis of that function proved.
        v &= self.w.bits.get(&to).copied().unwrap_or(!0);
        Ok((v, r.word()))
    }

    /// What callee `to` writes through the pointers it is given.
    fn fill(&self, mem: &mut Mem, seed: u64, to: u32, args: &[u32]) {
        let Some(s) = self.w.sigs.get(&to) else {
            return;
        };
        for (k, (p, &a)) in s.params.iter().zip(args).enumerate() {
            let mut r = Rng(seed ^ (k as u64 + 1) << 40);
            let ram = stack(a) || (0x0200_0000..0x0400_0000).contains(&a);
            if !p.read || !ram || r.word() & 1 == 0 {
                continue;
            }
            let n = match self.w.param(to, k).and_then(Type::to) {
                Some(t) => self.w.size(t).min(64),
                // What is at a local's address is the callee's to change.
                None => match self.objs.iter().find(|o| o.contains(&a)) {
                    Some(o) => o.end - a,
                    None => continue,
                },
            };
            for o in 0..n {
                let v = if r.word() & 3 == 0 {
                    r.word() as u8
                } else {
                    r.one(&self.make.dict) as u8
                };
                mem.put(a + o, v);
            }
            for (&at, &(w, role)) in self.make.seen.roles.range(a..a + n) {
                let v = r.one(&self.make.dict);
                let v = self.make.play(&mut r, role, v);
                mem.store(w, at, v);
            }
        }
    }

    /// The value level.
    pub fn values(&self, mem: &mut Mem, i: &Input) -> Result<Ran, Bad> {
        let mut t = self.enter(mem, i);
        let ret = Values {
            c: self,
            i,
            env: HashMap::new(),
            steps: 0,
        }
        .run(mem, &mut t);
        let end = ret.map(|r| self.end(mem, &t, r));
        ran(t, end)
    }
}

/// The BIOS calls that compute or copy; the rest (`None`) give something
/// made up.
pub fn bios(mem: &mut Mem, n: u8, a: &[u32]) -> Result<Option<(u32, u32)>, Bad> {
    let a = &[a, &[0; 4]].concat();
    match n {
        8 => Ok(Some(((a[0] as f64).sqrt() as u32, 0))),
        0x0b | 0x0c => {
            let (mut s, mut d, c) = (a[0], a[1], a[2]);
            let word = n == 0x0c || c >> 26 & 1 != 0;
            let w = if word { W::W } else { W::H };
            let mut k = c & 0x1f_ffff;
            if n == 0x0c {
                k = k.div_ceil(8) * 8;
            }
            if k > 0x4000 {
                return Err(Bad::Steps);
            }
            let fill = c >> 24 & 1 != 0;
            for _ in 0..k {
                let v = mem.load(w, s);
                mem.store(w, d, v);
                d = d.wrapping_add(w.bytes());
                if !fill {
                    s = s.wrapping_add(w.bytes());
                }
            }
            Ok(Some((0, 0)))
        }
        _ => Ok(None),
    }
}

struct Values<'a> {
    c: &'a Checker<'a>,
    i: &'a Input,
    /// The latest value of each phi and effect.
    env: HashMap<V, u32>,
    steps: usize,
}

impl Values<'_> {
    fn get(&self, v: V, memo: &mut HashMap<V, u32>) -> Result<u32, Bad> {
        if let Some(&x) = self.env.get(&v).or_else(|| memo.get(&v)) {
            return Ok(x);
        }
        let f = self.c.f;
        let mut g = |v: V| self.get(v, memo);
        let x = match &f.ops[v] {
            Op::Const(c) => *c,
            Op::Param(n) => self.i.params.get(*n).copied().unwrap_or(0),
            Op::Sp(o) => SP.wrapping_add(*o as u32),
            Op::Undef(_) => 0xbad0_bad0,
            Op::Copy(a) => g(*a)?,
            Op::Not(a) => !g(*a)?,
            Op::Neg(a) => g(*a)?.wrapping_neg(),
            Op::LNot(a) => (g(*a)? == 0) as u32,
            Op::Bin(o, a, b) => {
                crate::simp::eval_bin(*o, g(*a)?, g(*b)?).ok_or(Bad::Other("divides by zero"))?
            }
            Op::Rel(o, a, b) => crate::simp::eval_rel(*o, g(*a)?, g(*b)?) as u32,
            Op::Sel(c, a, b) => {
                if g(*c)? != 0 {
                    g(*a)?
                } else {
                    g(*b)?
                }
            }
            Op::Bits { v, lo, n, signed } => {
                let x = g(*v)? >> lo & crate::simp::mask(*n);
                if *signed && x >> (n - 1) & 1 != 0 {
                    x | !crate::simp::mask(*n)
                } else {
                    x
                }
            }
            Op::Carry(a, b, c) => {
                armv4t::sem::prim::add_with_carry(g(*a)?, g(*b)?, g(*c)? != 0).1 as u32
            }
            Op::Over(a, b, c) => {
                armv4t::sem::prim::add_with_carry(g(*a)?, g(*b)?, g(*c)? != 0).2 as u32
            }
            Op::Entry(_) | Op::ShCarry { .. } => return Err(Bad::Other("not a value")),
            Op::Load(..) | Op::Store(..) | Op::Call(..) | Op::Phi(_) | Op::Hi(_) => {
                return Err(Bad::Other("read before it is made"));
            }
        };
        memo.insert(v, x);
        Ok(x)
    }

    fn run(&mut self, mem: &mut Mem, t: &mut Trace) -> Result<Vec<u32>, Bad> {
        let f = self.c.f;
        // Each effect's r1, by the call.
        let his: HashMap<V, V> = f
            .ops
            .iter()
            .enumerate()
            .filter_map(|(v, o)| {
                if let Op::Hi(c) = o {
                    Some((*c, v))
                } else {
                    None
                }
            })
            .collect();
        let (mut b, mut from) = (0, usize::MAX);
        loop {
            self.steps += 1;
            if self.steps > STEPS {
                return Err(Bad::Steps);
            }
            let bl = &f.blocks[b];
            let mut next = vec![];
            for &p in &bl.phis {
                let Op::Phi(a) = &f.ops[p] else { continue };
                let v = a
                    .iter()
                    .find(|x| x.0 == from)
                    .ok_or(Bad::Other("a phi with no way in"))?
                    .1;
                next.push((p, self.get(v, &mut HashMap::new())?));
            }
            self.env.extend(next);
            for &e in &bl.effs {
                let mut memo = HashMap::new();
                let x = match &f.ops[e] {
                    Op::Load(w, a) => {
                        let a = self.get(*a, &mut memo)?;
                        mem.load(*w, a)
                    }
                    Op::Store(w, a, v) => {
                        let (a, v) = (self.get(*a, &mut memo)?, self.get(*v, &mut memo)?);
                        mem.store(*w, a, v);
                        continue;
                    }
                    Op::Call(to, args) => {
                        let args = args
                            .iter()
                            .map(|&a| self.get(a, &mut memo))
                            .collect::<Result<Vec<_>, _>>()?;
                        let to = match to {
                            To::Fn(k) => *k,
                            To::Ptr(p) => self.get(*p, &mut memo)?,
                            To::Swi(n) => BIOS | *n as u32,
                        };
                        let (x, y) = self.c.answer(t, mem, self.i, to, args)?;
                        if let Some(&h) = his.get(&e) {
                            self.env.insert(h, y);
                        }
                        x
                    }
                    _ => continue,
                };
                self.env.insert(e, x);
            }
            let mut memo = HashMap::new();
            let to = match &bl.term {
                Term::Jump(t) => *t,
                Term::Br(c, x, y) => {
                    if self.get(*c, &mut memo)? != 0 {
                        *x
                    } else {
                        *y
                    }
                }
                Term::Switch(v, cases, d) => {
                    let v = self.get(*v, &mut memo)?;
                    match cases.iter().find(|c| c.0 == v).map(|c| c.1).or(*d) {
                        Some(t) => t,
                        None => return Err(Bad::Other("past a jump table")),
                    }
                }
                Term::Ret(v) => return v.iter().map(|&v| self.get(v, &mut memo)).collect(),
                Term::Stop => return Err(Bad::Stopped),
                Term::Leave(..) => return Err(Bad::Other("leaves")),
            };
            (from, b) = (b, to);
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Verdict {
    /// Runs compared to their end, and runs compared up to where the ARM
    /// code stopped (a call that doesn't come back) or was stopped (a loop
    /// that never ends).
    pub runs: usize,
    pub parts: usize,
    /// Why others couldn't be.
    pub skips: BTreeMap<String, usize>,
    pub wrong: Option<String>,
}

/// How our run differs from the ARM code's, `r`.
pub fn differ(w: &Game, r: &Ran, c: &Ran) -> Option<String> {
    for (n, (x, y)) in r.0.events.iter().zip(&c.0.events).enumerate() {
        if x.to != y.to {
            return Some(format!("call {n} goes to {:#x}, not {:#x}", y.to, x.to));
        }
        let to = x.to;
        let sig = w.sigs.get(&to);
        let counts = |k: usize| {
            let read = sig.is_none_or(|s| s.params.get(k).is_none_or(|p| p.read));
            read && !x.arm.junk_args.contains(&k)
        };
        for (k, (p, q)) in x.args.iter().zip(&y.args).enumerate() {
            if p != q && counts(k) {
                return Some(format!(
                    "call {n} ({to:#x}) argument {k} is {q:#x}, not {p:#x}"
                ));
            }
        }
        // What we don't pass at all.
        let have = y.args.len();
        let takes = match sig {
            _ if x.arm.passed > 0 => 4 + x.arm.passed,
            Some(s) if !x.arm.by_pointer => s.params.len(),
            _ => 0,
        };
        if let Some(k) = (have..takes).find(|&k| counts(k)) {
            return Some(format!("call {n} ({to:#x}) argument {k} isn't passed"));
        }
        if let Some(o) = x.arm.lost.first() {
            return Some(format!(
                "the word put at stack[{o}], which call {n} ({to:#x}) can read, is nowhere"
            ));
        }
        if let Some(d) = memdiff(&x.mem, &y.mem, &x.arm.junk_mem) {
            return Some(format!("memory at call {n} ({to:#x}): {d}"));
        }
    }
    let (have, want) = (c.0.events.len(), r.0.events.len());
    let Some(end) = &r.1 else {
        // Stopped there: ours may have gone on.
        return (have < want).then(|| format!("{have} calls, not {want} or more"));
    };
    if have != want {
        return Some(format!("{have} calls, not {want}"));
    }
    let Some(ours) = &c.1 else {
        return Some("doesn't end".into());
    };
    if end.ret != ours.ret && !r.0.loose.ret {
        return Some(format!("returns {:x?}, not {:x?}", ours.ret, end.ret));
    }
    let d = memdiff(&end.mem, &ours.mem, &r.0.loose.mem)?;
    Some(format!("memory at the end: {d}"))
}

fn memdiff(a: &BTreeMap<u32, u8>, b: &BTreeMap<u32, u8>, junk: &BTreeSet<u32>) -> Option<String> {
    let keys: BTreeSet<u32> = a.keys().chain(b.keys()).copied().collect();
    let d: Vec<String> = (keys.into_iter())
        .filter(|k| a.get(k) != b.get(k) && !junk.contains(k))
        .take(3)
        .map(|k| format!("{k:#x} is {:x?}, not {:x?}", b.get(&k), a.get(&k)))
        .collect();
    (!d.is_empty()).then(|| d.join("; "))
}

pub type Side<'x> = &'x mut dyn FnMut(&Checker, &mut Mem, &Input) -> Result<Ran, Bad>;

/// How many inputs are tried to get one run that can be compared.
const TRIES: usize = 6;

/// Compare `side` with the ARM code on `runs` inputs.
pub fn check(w: &Game, f: &Fun, base: &mut Mem, runs: usize, seed: u64, side: Side) -> Verdict {
    let mut c = Checker::new(w, f);
    let mut v = Verdict::default();
    let mut r = Rng(seed ^ f.key as u64);
    for n in 0..runs {
        // Every fourth run calls the real callees.
        let real = n % 4 == 3;
        for _ in 0..TRIES {
            let mut i = c.make.input(f.key, f.sig.params.len(), &mut r, base, real);
            let arm = match c.reference(base, &mut i) {
                Ok(a) if a.1.is_none() && a.0.events.is_empty() => {
                    Err("runs on without a call".into())
                }
                Ok(a) => Ok(a),
                Err(Bad::Other(e)) => Err(e.to_string()),
                Err(Bad::Misaligned(at)) => Err(format!("a misaligned access at {at:#x}")),
                Err(_) => Err("runs on without a call".into()),
            };
            let arm = match arm {
                Ok(a) => a,
                Err(e) => {
                    *v.skips.entry(e).or_default() += 1;
                    continue;
                }
            };
            if arm.1.is_none() {
                i.calls = arm.0.events.len();
            }
            let ours = side(&c, base, &i);
            base.reset();
            let wrong = match &ours {
                Ok(o) => differ(w, &arm, o),
                Err(e) => Some(format!("{e:?} where the code goes on")),
            };
            if let Some(d) = wrong {
                let how = if real { "real" } else { "made-up" };
                v.wrong = Some(format!("run {n} ({how} callees): {d}"));
                return v;
            }
            match arm.1 {
                Some(_) => v.runs += 1,
                None => v.parts += 1,
            }
            break;
        }
    }
    v
}

/// Which level to check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Values,
    Tree,
}

/// What came of checking a function.
#[derive(Clone, Debug)]
pub enum Said {
    /// It did what the ARM code did, in every run that could be compared.
    Agrees(Verdict),
    Differs(String),
    /// No run could be compared, and why not.
    NoRun(String),
    NotConverted(String),
}

/// Checks functions beside the interpreter, `runs` inputs each, from the
/// memory in `base`.
pub fn all(g: &Game, ks: &[u32], level: Level, runs: usize, base: &Mem) -> Vec<(u32, Said)> {
    let base = std::sync::Mutex::new(base.clone());
    let one = |m: &mut Mem, k: u32| -> Result<Verdict, String> {
        let l = match level {
            Level::Values => (crate::lift::values(g, k)?, None),
            Level::Tree => {
                let l = crate::lift::lift(g, k)?;
                (l.values, Some(l.tree))
            }
        };
        Ok(check(g, &l.0, m, runs, 1, &mut |c, m, i| match &l.1 {
            None => c.values(m, i),
            Some(p) => c.tree(m, i, p),
        }))
    };
    ks.par_iter()
        .map_init(
            || base.lock().unwrap().clone(),
            |m, &k| {
                let said = match one(m, k) {
                    Err(e) => Said::NotConverted(e),
                    Ok(Verdict { wrong: Some(d), .. }) => Said::Differs(d),
                    Ok(v) if v.runs + v.parts == 0 => {
                        let mut why: Vec<_> = v.skips.into_iter().collect();
                        why.sort_by_key(|w| std::cmp::Reverse(w.1));
                        let why: Vec<String> =
                            why.iter().map(|(w, n)| format!("{w} ({n})")).collect();
                        Said::NoRun(why.join(", "))
                    }
                    Ok(v) => Said::Agrees(v),
                };
                (k, said)
            },
        )
        .collect()
}
