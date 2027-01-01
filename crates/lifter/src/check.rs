//! Checking a level against the ARM interpreter: the same inputs, the same
//! calls with the same arguments and memory, the same end.
//!
//! A run of the ARM code ([`crate::arm`]) also says what a comparison of
//! the two traces alone would miss: which words nothing had set, and which
//! words it put on the stack for somebody else to read.
//!
//! What the lift believes of other functions isn't believed here because
//! the lift does. What a callee looks at and gives ([`Callee`]) is what
//! `codegen`'s summaries say of its code; for one the lift converted it is
//! what its values show, and *its own* check tries that on its ARM code,
//! with other words in place of what it isn't said to look at
//! ([`Checker::unsaid`]). One that isn't converted only for a variable
//! nobody set is tried the same way ([`shown`]). Nobody's word is taken first. Where a function
//! only agrees if something written in the facts is right ([`Trust`]), the
//! verdict says so.
//!
//! On trust:
//!
//! - the decoded blocks, which both sides run, and the interpreter;
//! - that the runs reach what matters: a path no input takes isn't checked
//!   ([`Verdict::unreached`] has the code none was in);
//! - which argument registers a call through a pointer passes. What is on
//!   the stack for it is seen, but a register may hold a leftover;
//! - what the summaries say of functions that weren't converted;
//! - a made-up callee does only what its parameters' types let it, and keeps
//!   r4-r11; one in four runs calls the real ones.

use crate::facts::{By, Func, Spot, Type};
use crate::game::Game;
use crate::inputs::{Gave, Input, Maker, Rng, slot};
use crate::mem::{Mem, STACK, Touch, device};
use crate::steer::{Leaf, Path, Straight, Way};
use crate::tree::Prog;
use crate::value::{Fun, Op, Term, To, V, W, Wait};
use crate::word::pointer;
use codegen::types::Ty;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A call one side made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Event {
    /// The function's key, or [`BIOS`] and the number of a BIOS call.
    pub to: u32,
    pub args: Vec<u32>,
    /// What changed since the call before.
    pub mem: BTreeMap<u32, u8>,
    /// What it did with devices since.
    pub regs: Vec<Reg>,
    /// What only the ARM code's run says.
    pub arm: Seen,
}

/// An access to a device, which has to be the same, as often and as early or
/// late as the code makes it: a register may change what it is by being
/// read, and a store to one may set off what looks at memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reg {
    pub touch: Touch,
    /// What changed since the access or call before.
    pub mem: BTreeMap<u32, u8>,
    /// Of the ARM code's run: that nothing set what it stores, and which of
    /// those bytes nothing set.
    pub junk: bool,
    pub junk_mem: BTreeSet<u32>,
}

/// What a call of the ARM code shows beyond its arguments and memory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// Arguments and bytes that are what was there before: nothing set them.
    pub junk_args: BTreeSet<usize>,
    pub junk_mem: BTreeSet<u32>,
    /// Arguments we don't pass and the callee does the same without.
    pub idle: BTreeSet<usize>,
    /// The call's instruction.
    pub at: u32,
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
    /// It came back, and did not stay in a loop that does nothing more.
    pub back: bool,
    pub ret: Vec<u32>,
    pub mem: BTreeMap<u32, u8>,
    /// What it did with devices since its last call.
    pub regs: Vec<Reg>,
}

/// A run: its calls, and its end if it got there.
pub type Ran = (Trace, Option<End>);

/// Why a run stopped short.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bad {
    Steps,
    /// At a call that doesn't come back, or after as many as were asked for.
    Stopped,
    /// The print refers to what is at this address, which isn't a multiple
    /// of its alignment.
    Misaligned(u32),
    Other(&'static str),
}

pub const BIOS: u32 = 0x1000_0000;
pub const SP: u32 = STACK.0 + 0x7000;
/// How far above it a run's stack goes: what its caller passed there.
pub const UP: u32 = STACK.1 - (SP - STACK.0);
/// Where callees run for real have theirs: below any frame.
pub const LOW: u32 = STACK.0 + 0x4000;
pub const STEPS: usize = 60_000;
/// How much work ([`Mem::work`]) the runs of a function may be, and those
/// again that try which facts it can do without. Some seconds: a wrong fact
/// about one function can make the runs of many others long.
const WORK: u64 = 40_000_000;
/// A run ends here if the function's whole check has cost too much.
pub const SPENT: Bad = Bad::Other("too much work");
/// How many steps all the real callees of a run take at most.
const REAL_STEPS: usize = 2 * STEPS;
/// How many steps the steered runs of a function take in all: what ends them
/// must not go by the clock, or no two checks would say the same.
const STEERED: usize = 3_000_000;

pub struct Checker<'a> {
    pub w: &'a Game,
    pub f: &'a Fun,
    pub make: Maker<'a>,
    /// Its blocks before any rule has been at them.
    pub raw: Fun,
    /// The frame's objects, by address.
    objs: Vec<std::ops::Range<u32>>,
    pub arm: crate::arm::Code,
    callees: BTreeMap<u32, Callee>,
    /// How many arguments the values pass at each call through a pointer.
    passes: BTreeMap<u32, usize>,
    /// How many they pass where the callee's summary has it read more.
    pub short: BTreeMap<u32, BTreeSet<usize>>,
    /// The words it gives back, by its code or by us, whichever is more.
    pub ret: u8,
    trust: BTreeSet<Trust>,
    /// Where its frame is ([`SP`], but for [`crate::text`]) and how far down
    /// that stack goes.
    frame: std::cell::Cell<(u32, u32)>,
}

/// What a function called by name looks at and gives.
#[derive(Clone, Debug)]
pub struct Callee {
    /// The bits of each argument.
    pub bits: Vec<u32>,
    /// Those taken to be a narrow type with a sign.
    signed: Vec<bool>,
    /// How many words it gives, and the bits of the first.
    pub ret: u8,
    gives: u32,
}

/// Something written in the facts that changes what the lift does, where
/// the code says otherwise or nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Trust {
    /// An argument is only ever what its type can be.
    Param(Func, usize),
    /// So is a result, or there is none.
    Returns(Func),
    /// It gives nothing, though its code leaves something in r0 and not
    /// everyone who calls it is known.
    Nothing(Func),
    /// It takes no more than this.
    Takes(Func),
    /// Nor does the call through a pointer here.
    Passes(u32),
}

/// The bits a value of this type has of its word.
fn bits_of(t: &Type) -> u32 {
    match t.ty {
        _ if t.c.contains('*') => !0,
        Some(Ty::U8 | Ty::I8) => 0xff,
        Some(Ty::U16 | Ty::I16) => 0xffff,
        _ => !0,
    }
}

impl Trust {
    pub(crate) fn say(self, w: &Game) -> String {
        let is = |s: Spot| {
            let t = w.facts.ty(&s).map_or("?", |t| &t.c);
            format!("{s} is {t}")
        };
        match self {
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
    pub(crate) fn by(self, w: &Game) -> By {
        let said = |s: Spot| w.facts.said(&s).map_or(By::Rule, |t| t.by);
        match self {
            Trust::Param(k, n) => said(Spot::Param(k, n)),
            Trust::Returns(k) => said(Spot::Returns(k)),
            Trust::Nothing(_) => By::Rule,
            Trust::Takes(k) => w.facts.takes_by(k).unwrap_or(By::Rule),
            Trust::Passes(at) => w.facts.passes_by(at).unwrap_or(By::Rule),
        }
    }

    /// What is written that bears on `f`.
    pub(crate) fn all(w: &Game, f: &Fun) -> BTreeSet<Trust> {
        let mut out = BTreeSet::new();
        let written = |s: &Spot| w.facts.said(s).is_some_and(|t| t.by.written());
        for k in named(f).chain([f.key]) {
            let Some(sig) = w.sigs.get(&k) else { continue };
            let a = k & !1;
            for n in 0..sig.params.len() {
                let at = Spot::Param(a, n);
                let borne = k == f.key && w.borne.contains(&(k, n));
                if !borne && written(&at) && w.param(k, n).is_some_and(|t| bits_of(t) != !0) {
                    out.insert(Trust::Param(a, n));
                }
            }
            let t = w.returns(k).filter(|_| written(&Spot::Returns(a)));
            if t.is_some_and(|t| t.is_void() || bits_of(t) != !0) {
                out.insert(Trust::Returns(a));
            }
            if k == f.key && sig.ret == 0 && !t.is_some_and(Type::is_void) {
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
}

pub(crate) fn named(f: &Fun) -> impl Iterator<Item = u32> {
    let to = |o: &Op| match o {
        Op::Call(To::Fn(k), _) => Some(*k),
        _ => None,
    };
    let all: BTreeSet<u32> = f.ops.iter().filter_map(to).collect();
    all.into_iter()
}

/// The calls through a pointer, and how many arguments each has.
pub(crate) fn by_pointer(f: &Fun) -> impl Iterator<Item = (u32, usize)> {
    (f.ops.iter().enumerate()).filter_map(|(v, o)| match o {
        Op::Call(To::Ptr(_), a) => Some((*f.at.get(&v)?, a.len())),
        _ => None,
    })
}

/// One side's calls so far.
pub struct Trace {
    pub events: Vec<Event>,
    /// Where time passed unseen, each after so many events and accesses to
    /// devices since the last.
    pub waits: Vec<(usize, usize, u32)>,
    /// Memory's writes up to the last call.
    pub from: usize,
    /// What the calls gave, where this run made it up.
    pub gave: Vec<Gave>,
    /// What nothing had set at the end, of the ARM code's run.
    pub loose: Loose,
    /// How many steps its own code took.
    pub ran: usize,
    /// How many steps its real callees have left.
    pub steps: usize,
    /// The stretches of code that run was in, and how many calls it had made
    /// when it first was.
    pub reached: BTreeMap<u32, usize>,
    /// The instructions of that run that accessed something off its
    /// alignment, and whether that is the function's own doing: no pointer it
    /// was given was off.
    pub off: Vec<u32>,
    pub own: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Loose {
    pub ret: bool,
    pub mem: BTreeSet<u32>,
}

impl Callee {
    /// `from`: memory to try in what the values of `k` show of it, if it
    /// has no check of its own.
    fn of(w: &Game, k: u32, trust: &BTreeSet<Trust>, from: Option<&Mem>) -> Option<Callee> {
        let (sig, code) = (w.sigs.get(&k)?, w.code.get(&k)?);
        let a = k & !1;
        let ours: Vec<u32> = sig.params.iter().map(|p| p.bits).collect();
        let converted = crate::lift::values(w, k).is_ok() || from.is_some_and(|m| shown(w, k, m));
        let mut bits = if converted || trust.contains(&Trust::Takes(a)) {
            ours
        } else {
            let mut b: Vec<u32> = code.params.iter().map(|p| p.bits).collect();
            b.resize(b.len().max(ours.len()), 0);
            b
        };
        let mut signed = vec![false; bits.len()];
        for (n, b) in bits.iter_mut().enumerate() {
            if let Some(t) = w.param(k, n)
                && trust.contains(&Trust::Param(a, n))
            {
                *b &= bits_of(t);
                signed[n] = matches!(t.ty, Some(Ty::I8 | Ty::I16));
            }
        }
        let void = trust.contains(&Trust::Returns(a)) && w.returns(k).is_some_and(Type::is_void);
        Some(Callee {
            bits,
            signed,
            ret: if void { 0 } else { sig.ret.max(code.ret) },
            gives: match w.bits.get(&k) {
                Some(&b) if converted => b,
                _ => !0,
            },
        })
    }
}

/// Whether the ARM code of a function that isn't converted bears out what
/// its values show of its arguments and result.
fn shown(w: &Game, k: u32, from: &Mem) -> bool {
    let Some(Ok(f)) = w.values.get(&k) else {
        return false;
    };
    if crate::frame::missing(w, f).is_some() {
        return false;
    }
    let mut mem = from.clone();
    let mut c = Checker::new(w, f, &BTreeSet::new(), None);
    let mut r = Rng(k as u64);
    let mut runs = 0;
    for n in 0..24 {
        let me = (k, f.sig.params.len());
        let mut i = c.make.input(me, &|_| false, &mut r, &mut mem, n % 4 == 3);
        let Ok(a) = c.reference(&mut mem, &mut i) else {
            continue;
        };
        if c.unsaid(&mut mem, &i, &a).is_some() || c.more(&a).is_some() {
            return false;
        }
        runs += 1;
    }
    runs > 0
}

impl Callee {
    /// The arguments with only what it looks at: 0 for one it is said not
    /// to, passed or not.
    pub fn fit(&self, args: &[u32]) -> Vec<u32> {
        let of = |(k, (&bits, &signed)): (usize, (&u32, &bool))| {
            let (a, above) = (args.get(k).copied().unwrap_or(0), bits.leading_zeros());
            match signed {
                true => (((a & bits) << above) as i32 >> above) as u32,
                false => a & bits,
            }
        };
        self.bits
            .iter()
            .zip(&self.signed)
            .enumerate()
            .map(of)
            .collect()
    }
}

impl<'a> Checker<'a> {
    pub(crate) fn new(
        w: &'a Game,
        f: &'a Fun,
        trust: &BTreeSet<Trust>,
        from: Option<&Mem>,
    ) -> Checker<'a> {
        let at = |o: i32| SP.wrapping_add_signed(o);
        let code = w.code.get(&f.key).map_or(0, |s| s.ret);
        let void = f.sig.ret == 0
            && (w.unread(f.key)
                || trust.contains(&Trust::Returns(f.key & !1))
                || trust.contains(&Trust::Nothing(f.key & !1)));
        let callees: BTreeMap<u32, Callee> = named(f)
            .filter_map(|k| Some((k, Callee::of(w, k, trust, from)?)))
            .collect();
        // What was converted could be built.
        let raw = crate::build::build(w, f.key, f.by_hand).unwrap_or_else(|_| f.clone());
        let unset = crate::frame::unset(f);
        let short = (f.ops.iter().enumerate()).filter_map(|(v, o)| {
            let Op::Call(To::Fn(k), a) = o else {
                return None;
            };
            let not = |n: &usize| a.get(*n).is_none_or(|x| unset[*x]);
            let not: BTreeSet<usize> = (0..callees.get(k)?.bits.len().min(4)).filter(not).collect();
            (!not.is_empty()).then_some((*f.at.get(&v)?, not))
        });
        Checker {
            w,
            f,
            make: Maker::new(w, f),
            objs: (f.objs.iter())
                .map(|o| at(o.off)..at(o.off) + o.size)
                .collect(),
            arm: crate::arm::Code::new(w, f, &raw),
            raw,
            short: short.collect(),
            callees,
            passes: by_pointer(f).collect(),
            ret: if void || f.sig.ret > 0 {
                f.sig.ret
            } else {
                code
            },
            trust: trust.clone(),
            frame: std::cell::Cell::new((SP, SP - STACK.0)),
        }
    }

    /// All that is worked out of the function before it runs, but for `f`
    /// itself and what it takes on trust: part of what a kept verdict goes by
    /// ([`crate::verdicts`]).
    pub(crate) fn made(&self, out: &mut dyn std::fmt::Write) -> std::fmt::Result {
        let Checker {
            w: _,
            f: _,
            make,
            raw,
            objs,
            arm,
            callees,
            passes,
            short,
            ret,
            trust: _,
            frame: _,
        } = self;
        let Maker {
            w: _,
            roles,
            own: _,
            dict,
            seen: _,
            memory: _,
        } = make;
        crate::verdicts::values(raw, out)?;
        write!(
            out,
            "{roles:?}{dict:?}{objs:?}{arm:?}{callees:?}{passes:?}{short:?}{ret}"
        )
    }

    /// Has the runs of ours from now on have their stack at `sp`, `down`
    /// bytes of it.
    pub fn put(&self, sp: u32, down: u32) {
        self.frame.set((sp, down));
    }
    pub fn sp(&self) -> u32 {
        self.frame.get().0
    }
    /// Whether `a` is on the stack of such a run.
    pub fn stack(&self, a: u32) -> bool {
        let (sp, down) = self.frame.get();
        a.wrapping_sub(sp - down) < down + UP
    }
    /// Where `a` would be if its stack were at [`SP`].
    fn home(&self, a: u32) -> u32 {
        a.wrapping_sub(self.sp()).wrapping_add(SP)
    }

    /// The function at `to`, if `f` calls it by name.
    pub fn callee(&self, to: u32) -> Option<&Callee> {
        self.callees.get(&to)
    }

    /// Whether an argument or a callee's result can be `x`, as far as it is
    /// known here.
    pub fn may_be(&self, l: Leaf, x: u32) -> bool {
        let fits = |t: Option<&Type>, trust| {
            let t = t.filter(|_| self.trusts(trust));
            t.is_none_or(|t| self.make.of_type(&mut Rng(0), t, x) == x)
        };
        match l {
            Leaf::Param(n) => {
                let k = self.f.key;
                fits(self.w.param(k, n), Trust::Param(k & !1, n))
            }
            Leaf::Gave(_, to) => {
                self.callee(to).is_none_or(|c| x & !c.gives == 0)
                    && fits(self.w.returns(to), Trust::Returns(to & !1))
            }
            Leaf::Mem(..) => true,
        }
    }

    fn trusts(&self, t: Trust) -> bool {
        let k = self.f.key;
        // Nobody has to be trusted for what every caller shows.
        let shown = |n| self.w.borne.contains(&(k, n));
        self.trust.contains(&t) || matches!(t, Trust::Param(a, n) if a == k & !1 && shown(n))
    }

    /// The arguments as the ARM code finds them.
    pub fn params(&self, i: &Input) -> Vec<u32> {
        let mut r = Rng(i.unsaid);
        let sig = &self.w.sigs[&self.f.key].params;
        let ps = i.params.iter().enumerate();
        ps.map(|(n, &p)| match i.unsaid {
            0 => p,
            _ => p ^ r.word() & !sig.get(n).map_or(0, |s| s.bits),
        })
        .collect()
    }

    pub fn in_obj(&self, a: u32) -> bool {
        self.objs.iter().any(|o| o.contains(&self.home(a)))
    }

    /// The start state in `mem`, and no calls yet.
    pub fn enter(&self, mem: &mut Mem, i: &Input) -> Trace {
        mem.salt = i.seed as u32;
        let mut r = Rng(i.junk);
        for k in 1..=self.arm.deep.div_ceil(4) {
            mem.store(W::W, self.sp() - 4 * k, i.unset(&mut r));
        }
        for &(a, w, v) in &i.pokes {
            mem.store(w, a, v);
        }
        let above = |n: usize| self.sp() + 4 * (n as u32 - 4);
        let params = self.params(i);
        for (n, &p) in params.iter().enumerate().skip(4) {
            mem.store(W::W, above(n), p);
        }
        if i.unsaid != 0 {
            for n in params.len().max(4)..16 {
                mem.store(W::W, above(n), r.word());
            }
        }
        mem.touches.clear();
        mem.fresh = i.fresh;
        mem.reads.clear();
        Trace {
            events: vec![],
            waits: vec![],
            from: mem.undo.len(),
            gave: vec![],
            loose: Loose::default(),
            ran: 0,
            steps: REAL_STEPS,
            reached: BTreeMap::new(),
            off: vec![],
            own: false,
        }
    }

    /// How a run of ours ended: with these results, or not.
    pub fn ended(
        &self,
        mem: &mut Mem,
        i: &Input,
        t: Trace,
        ret: Result<Vec<u32>, Bad>,
    ) -> Result<Ran, Bad> {
        let end = match ret {
            Ok(ret) => Some(self.end(mem, &t, true, ret)),
            // It may be in a loop that does nothing more. If it isn't, it
            // is compared with a run that isn't either.
            Err(Bad::Steps) => Some(self.end(mem, &t, false, vec![])),
            Err(Bad::Stopped) => None,
            // Past where the ARM code was stopped: it would come to it too.
            Err(Bad::Misaligned(_)) if t.events.len() >= i.calls => None,
            Err(e) => return Err(e),
        };
        Ok((t, end))
    }

    /// The end of a run, here: the frame is nobody's any more.
    pub fn end(&self, mem: &mut Mem, t: &Trace, back: bool, ret: Vec<u32>) -> End {
        let regs = self.regs(mem, t.from);
        let mem = mem.written(t.from, |a| !self.stack(a));
        End {
            back,
            ret,
            mem,
            regs,
        }
    }

    /// What was done with devices since there were `from` writes.
    fn regs(&self, mem: &mut Mem, from: usize) -> Vec<Reg> {
        let touches = std::mem::take(&mut mem.touches);
        // What was later written over, going back.
        let mut was = HashMap::new();
        let mut end = mem.undo.len();
        let starts: Vec<usize> = (std::iter::once(from))
            .chain(touches.iter().map(|t| t.undo))
            .collect();
        let of = touches.into_iter().zip(starts).rev().map(|(touch, start)| {
            was.extend(mem.undo[touch.undo..end].iter().rev().copied());
            end = touch.undo;
            let at = mem.undo[start..end].iter().map(|u| u.0);
            let at = at.filter(|&a| !device(a, W::B) && (!self.stack(a) || self.in_obj(a)));
            let now = |a: u32| was.get(&a).copied().unwrap_or_else(|| mem.get(a));
            Reg {
                mem: at.map(|a| (a, now(a))).collect(),
                touch,
                junk: false,
                junk_mem: BTreeSet::new(),
            }
        });
        let mut all: Vec<Reg> = of.collect();
        all.reverse();
        all
    }

    /// A call: noted, then answered. The `n`th call of the first run makes
    /// its answer up, and every other run gets the same.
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
            return match crate::word::eval_bin(d, by(0), by(1)) {
                Some(x) => Ok((x, 0)),
                None => Err(Bad::Other("divides by zero")),
            };
        }
        // In a loop that only looks, what it looks at is what changes; the
        // others just have to be where the code has them.
        if [Wait::Left, Wait::Spin]
            .iter()
            .any(|w| w.id(0) == to >> 28 << 28)
        {
            t.waits.push((n, mem.touches.len(), to));
            return Ok((0, 0));
        }
        if n >= i.calls {
            return Err(Bad::Stopped);
        }
        // Where the first run stopped, `calls` stops the others.
        if i.gave.len() <= n && mem.undo.len() > 400_000 {
            return Err(Bad::Steps);
        }
        t.events.push(Event {
            to,
            args: args.clone(),
            regs: self.regs(mem, t.from),
            mem: mem.written(t.from, |a| !self.stack(a) || self.in_obj(a)),
            arm: Seen::default(),
        });
        t.from = mem.undo.len();
        mem.aside(|mem| self.given(t, mem, i, to, &args))
    }

    /// What a call gives, and does.
    fn given(
        &self,
        t: &mut Trace,
        mem: &mut Mem,
        i: &Input,
        to: u32,
        args: &[u32],
    ) -> Result<(u32, u32), Bad> {
        let n = t.events.len() - 1;
        if n >= i.until {
            let gave = Gave {
                to,
                ..Gave::default()
            };
            t.gave.push(gave);
            return Ok((0, 0));
        }
        if i.real && self.w.blocks.contains_key(&to) {
            t.gave.push(Gave::default());
            let args = self
                .callee(to)
                .map_or(args[..4.min(args.len())].to_vec(), |c| c.fit(args));
            let r = crate::arm::callee(mem, to, &args, self.w.result(to), &mut t.steps);
            if std::mem::take(&mut mem.touched) {
                return Err(Bad::Other("a real callee goes past a local"));
            }
            let (r0, r1) = r?;
            let ty = self.w.returns(to);
            let ty = ty.filter(|_| self.trusts(Trust::Returns(to & !1)));
            let r0 = ty.map_or(r0, |t| self.make.of_type(&mut Rng(0), t, r0));
            return Ok((r0, r1));
        }
        if let Some(g) = i.gave.get(n).filter(|g| g.to == to) {
            for &(a, v) in &g.puts {
                mem.put(a, v);
            }
            let r = (g.r0, g.r1);
            t.gave.push(g.clone());
            return Ok(r);
        }
        let (r0, r1) = self.make_up(mem, i, i.seed ^ (n as u64) << 32 ^ to as u64, to, args)?;
        let puts: BTreeSet<u32> = mem.undo[t.from..].iter().map(|u| u.0).collect();
        let puts = puts.into_iter().map(|a| (a, mem.get(a))).collect();
        t.gave.push(Gave { to, r0, r1, puts });
        Ok((r0, r1))
    }

    /// What the call gives, and does to memory.
    fn make_up(
        &self,
        mem: &mut Mem,
        i: &Input,
        seed: u64,
        to: u32,
        args: &[u32],
    ) -> Result<(u32, u32), Bad> {
        let mut r = Rng(seed);
        if to >> 24 == BIOS >> 24 {
            let known = bios(mem, to as u8, args)?;
            return Ok(known.unwrap_or_else(|| (r.word(), r.word())));
        }
        self.fill(mem, seed, to, args);
        // It may change what the function reads again: one call in three
        // what was just read, one in three anything that runs have read.
        let how = if i.calm { 2 } else { r.below(3) };
        let (among, odds) = match how {
            0 => (just_read(mem), 2),
            1 => (self.make.seen.hot.iter().copied().collect(), 4),
            _ => (self.make.seen.hot.iter().copied().collect(), 16),
        };
        for (a, w) in among {
            if r.below(odds) != 0 {
                continue;
            }
            let (old, v) = (mem.load(w, a), r.one(&self.make.dict));
            match self.make.seen.roles.get(&a) {
                Some(_) if old == 0 && how > 0 => {}
                Some(&(_, role)) => {
                    let v = self.make.play(&mut r, role, v);
                    mem.store(w, a, v);
                }
                None if pointer(old) && how > 0 => {}
                None if pointer(old) => mem.store(w, a, slot(&mut r)),
                None => mem.store(w, a, v),
            }
        }
        let mut v = self.make.any(&mut r);
        let ty = self.w.returns(to).filter(|_| self.callee(to).is_some());
        if let Some(p) = self.make.maybe_pointer(&mut r, ty) {
            v = p;
        } else if let Some(t) = ty.filter(|_| self.trusts(Trust::Returns(to & !1))) {
            v = self.make.of_type(&mut r, t, v);
        }
        if let Some(role) = self.make.roles.result(to)
            && r.below(10) != 0
        {
            v = self.make.play(&mut r, role, v);
        }
        v &= self.callee(to).map_or(!0, |c| c.gives);
        Ok((v, r.word()))
    }

    /// What callee `to` writes through the pointers it is given.
    fn fill(&self, mem: &mut Mem, seed: u64, to: u32, args: &[u32]) {
        let Some(c) = self.callee(to) else {
            return;
        };
        for (k, (&bits, &a)) in c.bits.iter().zip(args).enumerate() {
            let mut r = Rng(seed ^ (k as u64 + 1) << 40);
            let ram = self.stack(a) || (0x0200_0000..0x0400_0000).contains(&a);
            if bits == 0 || !ram || r.word() & 1 == 0 {
                continue;
            }
            let n = match self.w.param(to, k).and_then(Type::to) {
                Some(t) => self.w.size(t).min(64),
                // What is at a local's address is the callee's to change.
                None => match self.objs.iter().find(|o| o.contains(&self.home(a))) {
                    Some(o) => o.end - self.home(a),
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
        self.ended(mem, i, t, ret)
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

/// The last words of RAM the run loaded, nothing of the stack's. Only the
/// run that makes callees' answers up knows them.
fn just_read(mem: &Mem) -> Vec<(u32, W)> {
    let mut out: Vec<(u32, W)> = vec![];
    for &l in mem.loads.iter().flatten().rev().take(1000) {
        if (0x0200_0000..0x0800_0000).contains(&l.0) && !out.contains(&l) {
            out.push(l);
            if out.len() == 12 {
                break;
            }
        }
    }
    out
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
            Op::Sp(o) => self.c.sp().wrapping_add(*o as u32),
            Op::Undef(_) => JUNK,
            Op::Copy(a) => g(*a)?,
            Op::Not(a) => !g(*a)?,
            Op::Neg(a) => g(*a)?.wrapping_neg(),
            Op::LNot(a) => (g(*a)? == 0) as u32,
            Op::Bin(o, a, b) => {
                crate::word::eval_bin(*o, g(*a)?, g(*b)?).ok_or(Bad::Other("divides by zero"))?
            }
            Op::Rel(o, a, b) => crate::word::eval_rel(*o, g(*a)?, g(*b)?) as u32,
            Op::Sel(c, a, b) => {
                if g(*c)? != 0 {
                    g(*a)?
                } else {
                    g(*b)?
                }
            }
            Op::Bits { v, lo, n, signed } => {
                let x = g(*v)? >> lo & crate::word::mask(*n);
                if *signed && x >> (n - 1) & 1 != 0 {
                    x | !crate::word::mask(*n)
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
            mem.work += bl.effs.len() as u64;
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
                        self.c.arm.turn(self.c.f.at.get(&e)).load(mem, *w, a)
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
                            To::Wait(w, at) => w.id(*at),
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

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Verdict {
    /// Runs compared to their end, and runs compared up to where the ARM
    /// code stopped (a call that doesn't come back) or was stopped (a loop
    /// that never ends).
    pub runs: usize,
    pub parts: usize,
    /// Why others couldn't be.
    pub skips: BTreeMap<String, usize>,
    pub wrong: Option<String>,
    /// What has to be right for it to agree, where the code doesn't show it.
    pub trusts: Vec<String>,
    /// Whether all that is the decompilation's or a person's word.
    pub sure: bool,
    /// The stretches of code its branches make of the function, start and
    /// end, and those no run that was compared was in: of them it says
    /// nothing.
    pub stretches: BTreeMap<u32, u32>,
    pub unreached: BTreeSet<u32>,
    /// The runs left out because they differ and something in them is off its
    /// alignment, nobody knows by whose doing: by the first instruction that
    /// accesses something so.
    pub off: BTreeMap<u32, usize>,
    /// Whether the runs ended because they had cost too much.
    pub spent: bool,
    /// Whether there was no work left to try it without some of `trusts`.
    pub untried: bool,
    /// Whether it has an end for a run to get to.
    pub ends: bool,
    /// The functions it calls that don't agree themselves, and what is the
    /// matter with each: what a made-up callee does is right only if the
    /// lift is about the callee. Theirs aren't among them.
    #[serde(skip)]
    pub rests: Vec<(u32, &'static str)>,
    /// The same of those that call it, where what they pass is taken for all
    /// it can be given.
    #[serde(skip)]
    pub given: Vec<(u32, &'static str)>,
}

impl Checker<'_> {
    /// How run `c` differs from the ARM code's, `r`. `again`: it is another
    /// run of that code, and has all that it has.
    pub fn differ(&self, r: &Ran, c: &Ran, again: bool) -> Option<String> {
        let back = |e: &Option<End>| e.as_ref().is_some_and(|e| e.back);
        for (n, (x, y)) in r.0.events.iter().zip(&c.0.events).enumerate() {
            if x.to != y.to {
                return Some(format!("call {n} goes to {:#x}, not {:#x}", y.to, x.to));
            }
            let to = x.to;
            let callee = self.callee(to);
            // The bits of an argument that matter: those the function looks
            // at, where the code says which function that is.
            let bits = |k: usize| match callee {
                _ if x.arm.junk_args.contains(&k) || x.arm.idle.contains(&k) => 0,
                Some(c) => c.bits.get(k).copied().unwrap_or(0),
                None if again => 0,
                None => !0,
            };
            for (k, (p, q)) in x.args.iter().zip(&y.args).enumerate() {
                if (p ^ q) & bits(k) != 0 {
                    return Some(format!(
                        "call {n} ({to:#x}) argument {k} is {q:#x}, not {p:#x}"
                    ));
                }
            }
            if !again {
                // What we don't pass at all.
                let takes = match callee {
                    Some(c) => c.bits.len(),
                    None if to >> 24 == BIOS >> 24 => 0,
                    None if self.trusts(Trust::Passes(x.arm.at)) => 0,
                    None if x.arm.passed > 0 => 4 + x.arm.passed,
                    None => self.passes.get(&x.arm.at).copied().unwrap_or(0),
                };
                if let Some(k) = (y.args.len()..takes).find(|&k| bits(k) != 0) {
                    return Some(format!("call {n} ({to:#x}) argument {k} isn't passed"));
                }
                if let Some(o) = x.arm.lost.first() {
                    return Some(format!(
                        "the word put at stack[{o}], which call {n} ({to:#x}) can read, is nowhere"
                    ));
                }
            }
            if let Some(d) = memdiff(&x.mem, &y.mem, &x.arm.junk_mem) {
                return Some(format!("memory at call {n} ({to:#x}): {d}"));
            }
            if let Some(d) = touched(&x.regs, &y.regs, true) {
                return Some(format!("before call {n} ({to:#x}), {d}"));
            }
        }
        // Those after the last call that is compared aren't.
        let code = r.0.waits.iter().filter(|w| w.0 <= r.0.events.len());
        let (mut a, mut b) = (c.0.waits.iter(), code);
        loop {
            match (a.next(), b.next()) {
                (Some(x), Some(y)) if x == y => {}
                (None, None) => break,
                // The code was stopped, or is in a loop with no end: ours
                // went on for longer.
                (_, None) if !back(&r.1) => break,
                (x, y) => return Some(format!("waits at {x:x?}, not {y:x?}")),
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
        if end.back != ours.back {
            let how = |b| if b { "comes back" } else { "stays in a loop" };
            return Some(format!(
                "{}, and the code {}",
                how(ours.back),
                how(end.back)
            ));
        }
        if !end.back {
            return memdiff(&end.mem, &ours.mem, &r.0.loose.mem)
                .map(|d| format!("memory in its last loop: {d}"))
                .or_else(|| touched(&end.regs, &ours.regs, false));
        }
        let d = memdiff(&end.mem, &ours.mem, &r.0.loose.mem);
        if let Some(d) = d {
            return Some(format!("memory at the end: {d}"));
        }
        if let Some(d) = touched(&end.regs, &ours.regs, true) {
            return Some(format!("after its last call, {d}"));
        }
        if r.0.loose.ret {
            return None;
        }
        let k = self.f.key;
        if !again && self.ret > 0 && ours.ret.is_empty() {
            return Some(format!("returns nothing, not {:x?}", end.ret));
        }
        let mut bits = !0;
        if self.trusts(Trust::Returns(k & !1)) {
            bits = self.w.returns(k).map_or(!0, bits_of);
        }
        let same = |(n, (a, b)): (usize, (&u32, &u32))| {
            let bits = if n == 0 { bits } else { !0 };
            (a ^ b) & bits == 0
        };
        if !end.ret.iter().zip(&ours.ret).enumerate().all(same) {
            return Some(format!("returns {:x?}, not {:x?}", ours.ret, end.ret));
        }
        self.more(r)
    }

    /// Whether only one of these runs loads from some place of a device, and
    /// from none that the code names itself: a pointer it was given is to
    /// one.
    fn strays(&self, arm: &Ran, ours: &Ran) -> bool {
        let loads = |r: &Ran| -> BTreeSet<u32> {
            let events = r.0.events.iter().map(|e| &e.regs);
            let all = events.chain(r.1.iter().map(|e| &e.regs)).flatten();
            let all = all.filter(|r| r.touch.put.is_none());
            all.map(|r| r.touch.at).collect()
        };
        let named = |at: &u32| {
            let near = |o: &Op| matches!(o, Op::Const(c) if c >> 10 == at >> 10);
            self.f.ops.iter().any(near)
        };
        let (a, b) = (loads(arm), loads(ours));
        a.symmetric_difference(&b).any(|at| !named(at))
    }

    /// Whether a run of the ARM code gives bits that we say it doesn't.
    fn more(&self, r: &Ran) -> Option<String> {
        let bits = *self.w.bits.get(&self.f.key)?;
        let x = *r.1.as_ref()?.ret.first()?;
        (x & !bits != 0 && !r.0.loose.ret).then(|| format!("returns {x:#x}, more bits than we say"))
    }
}

impl Verdict {
    /// Whether no run that was compared was at `at`.
    fn missed(&self, at: u32) -> bool {
        let part = self.stretches.range(..=at).next_back();
        part.is_some_and(|(b, e)| at < *e && self.unreached.contains(b))
    }
}

/// How `ours` did something else with devices than the code. `all`: neither
/// was stopped on the way; else ours went on for longer, and did at least
/// as much.
fn touched(code: &[Reg], ours: &[Reg], all: bool) -> Option<String> {
    let say = |r: Option<&Reg>| match r.map(|r| &r.touch) {
        None => "none".to_string(),
        Some(t) => match t.put {
            Some(x) => format!("a store of {x:#x} ({:?}) at {:#x}", t.w, t.at),
            None => format!("a load ({:?}) from {:#x}", t.w, t.at),
        },
    };
    for n in 0..code.len().max(ours.len()) {
        let (x, y) = (code.get(n), ours.get(n));
        if let (Some(x), Some(y)) = (x, y) {
            let (a, b) = (&x.touch, &y.touch);
            let same = a.put == b.put || x.junk && b.put.is_some();
            if (a.at, a.w) == (b.at, b.w) && same {
                if let Some(d) = memdiff(&x.mem, &y.mem, &x.junk_mem) {
                    return Some(format!("memory at {}: {d}", say(Some(x))));
                }
                continue;
            }
        } else if !all && x.is_none() {
            return None;
        }
        return Some(format!(
            "access {n} to a device is {}, not {}",
            say(y),
            say(x)
        ));
    }
    None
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

/// How many pointers of an input are put on their alignment, one by one.
const STRAIGHT: usize = 12;
/// How many inputs are tried to get one run that can be compared.
const TRIES: usize = 6;

/// Compare `side` with the ARM code on `runs` inputs. Where they differ,
/// again with what is written in the facts taken as so.
pub fn check(w: &Game, f: &Fun, base: &mut Mem, runs: usize, seed: u64, side: Side) -> Verdict {
    compared(w, f, base, runs, seed, false, side)
}

/// The same for what is made from the tree `p`. That it loads in another
/// order than the code is not left for a run to find: the verdict says what
/// has to be so for it to do the same, and the runs take it as so.
pub fn check_tree(
    w: &Game,
    (f, p): (&Fun, &Prog),
    base: &mut Mem,
    runs: usize,
    seed: u64,
    side: Side,
) -> Verdict {
    let m = &p.moved;
    let mut v = compared(w, f, base, runs, seed, m.any(), side);
    if v.wrong.is_some() {
        return v;
    }
    if m.calls {
        v.wrong = Some("it calls in another order than the code, or not as often".into());
        return v;
    }
    let mut rests = vec![];
    if m.past {
        rests.push("no call changes what is loaded before or after it there".to_string());
    }
    if m.loads {
        rests.push("no pointer it loads through is to a device".into());
    }
    v.sure = rests.is_empty() && (v.sure || v.trusts.is_empty());
    for s in &m.unless {
        let (sure, what) = in_memory(w, s);
        v.sure &= sure;
        rests.push(what);
    }
    v.trusts.extend(rests);
    v
}

/// That what is at `s` is in memory, in words, and whether that is the
/// decompilation's or a person's.
pub(crate) fn in_memory(w: &Game, s: &Spot) -> (bool, String) {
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

fn compared(
    w: &Game,
    f: &Fun,
    base: &mut Mem,
    runs: usize,
    seed: u64,
    moved: bool,
    side: Side,
) -> Verdict {
    let mut with = |base: &mut Mem, trust: &BTreeSet<Trust>| {
        compare(w, f, base, (runs, seed), moved, trust, side)
    };
    let most = |base: &mut Mem| base.most = base.work.saturating_add(WORK);
    most(base);
    let strict = with(base, &BTreeSet::new());
    if strict.wrong.is_none() {
        return strict;
    }
    let mut trust = Trust::all(w, f);
    most(base);
    let mut v = with(base, &trust);
    if let Some(wrong) = &mut v.wrong {
        // Whoever said one of these wants to know that it may be why.
        let ours = trust.iter().filter(|t| t.by(w).of_ours());
        let ours: Vec<String> = ours.map(|t| t.say(w)).collect();
        if !ours.is_empty() {
            *wrong += &format!("; it is taken that {}", ours.join(" and "));
        }
        return v;
    }
    // Only what it can't do without.
    most(base);
    for t in trust.clone() {
        trust.remove(&t);
        let less = with(base, &trust);
        if less.wrong.is_none() && !less.spent {
            v = less;
        } else {
            v.untried |= less.wrong.is_none();
            trust.insert(t);
        }
    }
    v.trusts = trust.iter().map(|t| t.say(w)).collect();
    v.sure = trust.iter().all(|t| t.by(w) >= By::Decompilation);
    v
}

/// What came of one input.
enum Tried {
    Wrong,
    /// It was compared, and whether it was the first in some code.
    Fine(bool),
    /// There was no more work to be had for it.
    Spent,
}

/// The ARM code on `i`, if that is a run to compare with.
fn arm(c: &mut Checker, base: &mut Mem, i: &mut Input) -> Result<Ran, String> {
    let on = || Err("runs on without a call".into());
    let mut left = STRAIGHT;
    let arm = loop {
        let mut a = match c.reference(base, i) {
            Ok(a) if a.1.is_none() && a.0.events.is_empty() => return on(),
            Ok(a) => a,
            Err(Bad::Other(e)) => return Err(e.to_string()),
            Err(_) => return on(),
        };
        if a.0.off.is_empty() || left == 0 {
            break a;
        }
        left -= 1;
        // By the code as decoded: the values may be what is wrong.
        match Path::of(c, &c.raw, base, i).straight(i) {
            Straight::To(new) => *i = new,
            Straight::Own => {
                a.0.own = true;
                break a;
            }
            // What a real callee gives can't be changed.
            Straight::Lost if i.real => {
                i.real = false;
                i.gave.clear();
            }
            Straight::Lost => break a,
        }
    };
    if arm.1.is_none() {
        i.calls = arm.0.events.len();
    }
    i.stays = arm.1.as_ref().is_some_and(|e| !e.back);
    Ok(arm)
}

/// The stretches of code of which a run of the ARM code shows something to
/// compare: of one that was cut short, those before its last call.
fn shows((t, end): &Ran) -> impl Iterator<Item = u32> + '_ {
    let n = t.events.len();
    let shown = move |x: &(&u32, &usize)| end.is_some() || *x.1 < n;
    t.reached.iter().filter(shown).map(|x| *x.0)
}

/// Where the code goes off its alignment after the call that the run `arm` of
/// it was cut short at, if not by its own doing: then the input is none that
/// it is ever given. That call and those after it give 0 and do nothing, so
/// that it is by none of them.
fn off_later(c: &Checker, base: &mut Mem, i: &Input, arm: &Ran) -> Option<u32> {
    let on = Input {
        until: arm.0.events.len().checked_sub(1)?,
        calls: crate::inputs::CALLS,
        ..i.clone()
    };
    let later = c.arm(base, &on, None);
    base.reset();
    let at = *later.ok()?.0.off.first()?;
    let own = matches!(Path::of(c, &c.raw, base, &on).straight(&on), Straight::Own);
    (!own).then_some(at)
}

/// Compares `side` with the ARM code's run on `i`, `run`'s.
fn meet(
    c: &Checker,
    base: &mut Mem,
    i: &Input,
    arm: &Ran,
    run: &str,
    v: &mut Verdict,
    side: &mut Side,
) -> Tried {
    let ours = side(c, base, i);
    base.reset();
    let wrong = match &ours {
        Ok(o) => c.differ(arm, o, false),
        Err(Bad::Misaligned(a)) => Some(format!("refers to {a:#x}, off its alignment")),
        Err(e) => Some(format!("{e:?} where the code goes on")),
    };
    let takes = Trust::Takes(c.f.key & !1);
    let wrong = wrong.or_else(|| match c.trusts(takes) {
        true => None,
        false => c.unsaid(base, i, arm),
    });
    if base.spent() {
        return Tried::Spent;
    }
    if wrong.is_some()
        && c.make.memory
        && let Ok(o) = &ours
        && c.strays(arm, o)
    {
        let why = "it is given a pointer to a device, where one to memory is taken for it";
        *v.skips.entry(why.into()).or_default() += 1;
        return Tried::Spent;
    }
    let mut off = || {
        let at = arm.0.off.first().copied();
        at.or_else(|| match arm.1 {
            Some(_) => None,
            None => off_later(c, base, i, arm),
        })
    };
    if wrong.is_some()
        && !arm.0.own
        && let Some(at) = off()
    {
        // Whether the function or what it was given is at fault isn't known.
        *v.off.entry(at).or_default() += 1;
        return Tried::Spent;
    }
    if let Some(d) = wrong {
        let how = if i.real { "real" } else { "made-up" };
        v.wrong = Some(format!("{run} ({how} callees): {d}"));
        return Tried::Wrong;
    }
    let had = v.unreached.len();
    for b in shows(arm) {
        v.unreached.remove(&b);
    }
    match arm.1 {
        Some(_) => v.runs += 1,
        None => v.parts += 1,
    }
    Tried::Fine(v.unreached.len() < had)
}

fn compare(
    w: &Game,
    f: &Fun,
    base: &mut Mem,
    (runs, seed): (usize, u64),
    moved: bool,
    trust: &BTreeSet<Trust>,
    mut side: Side,
) -> Verdict {
    let mut c = Checker::new(w, f, trust, Some(base));
    c.make.memory = moved;
    let mut v = Verdict {
        stretches: c.arm.parts.clone(),
        unreached: c.arm.parts.keys().copied().collect(),
        ends: (f.live_blocks()).any(|b| matches!(f.blocks[b].term, Term::Ret(_))),
        ..Verdict::default()
    };
    let mut r = Rng(seed ^ f.key as u64);
    let typed =
        |n: usize| w.borne.contains(&(f.key, n)) || trust.contains(&Trust::Param(f.key & !1, n));
    let me = (f.key, f.sig.params.len());
    // Those that got somewhere new.
    let mut far = vec![];
    // One that went astray, to turn from if none did better.
    let mut astray = None;
    'runs: for n in 0..runs {
        // Every fourth run calls the real callees.
        let real = n % 4 == 3;
        for t in 0..TRIES {
            // Most go astray here: turning them does more than luck.
            if t > 0 && v.skips.values().sum::<usize>() > 4 * TRIES {
                break;
            }
            if base.spent() {
                break 'runs;
            }
            let mut i = c.make.input(me, &typed, &mut r, base, real);
            // Not where that had it run on: a loop may end by what is there.
            if n % 2 == 1 && t == 0 {
                i.fresh = i.seed | 1;
            }
            if t >= TRIES / 2 {
                c.make.calm(&mut i, &mut r, base);
            }
            let a = match arm(&mut c, base, &mut i) {
                Ok(a) => a,
                Err(e) => {
                    *v.skips.entry(e).or_default() += 1;
                    astray = Some(i);
                    continue;
                }
            };
            match meet(&c, base, &i, &a, &format!("run {n}"), &mut v, &mut side) {
                Tried::Wrong => return v,
                Tried::Fine(true) => far.push(i),
                _ => {}
            }
            break;
        }
    }
    if far.is_empty() {
        far.extend(astray);
    }
    steer(&mut c, base, far, &mut r, &mut v, &mut side);
    v.spent = base.spent();
    v
}

/// Runs on inputs made for the code no run was in yet, and then for the
/// conditions that only went one way, or went it without showing which
/// condition they are.
fn steer(
    c: &mut Checker,
    base: &mut Mem,
    mut far: Vec<Input>,
    r: &mut Rng,
    v: &mut Verdict,
    side: &mut Side,
) {
    let raw = c.raw.clone();
    // First whatever a run went by is done with, then only what was compared.
    for (all, met, f) in [
        (false, false, c.f),
        (false, false, &raw),
        (false, true, c.f),
        (true, false, c.f),
        (true, false, &raw),
    ] {
        if all || !v.unreached.is_empty() {
            let left = if all { STEERED / 3 } else { STEERED };
            if !turn(c, f, (all, met), left, base, &mut far, r, v, side) {
                return;
            }
        }
    }
}

/// Turns the conditions of `f` on the paths of `far`, which gets the inputs
/// that came of it, for `left` steps. `all`: those that only went one way,
/// too, wherever they lead; `met`: those that only went where nothing was
/// compared, too. Whether the code still agrees.
#[allow(clippy::too_many_arguments)]
fn turn(
    c: &mut Checker,
    f: &Fun,
    (all, met): (bool, bool),
    mut left: usize,
    base: &mut Mem,
    far: &mut Vec<Input>,
    r: &mut Rng,
    v: &mut Verdict,
    side: &mut Side,
) -> bool {
    // A call costs more than a step: what it does is made up and compared.
    // Following it is as much again.
    let each = if all { 2 } else { 1 };
    let cost = |t: &Trace| each * (t.ran + 200 * t.events.len() + 1000) + (REAL_STEPS - t.steps);
    let mut seen = BTreeSet::new();
    let mut tries: BTreeMap<Way, usize> = BTreeMap::new();
    let mut paths: Vec<(Input, Path)> = vec![];
    for i in far.iter() {
        let p = Path::of(c, f, base, i);
        seen.extend(p.ways(met));
        paths.push((i.clone(), p));
    }
    while let Some((i, p)) = paths.pop() {
        let had = paths.len();
        'way: for (way, k) in p.turns(&seen, all) {
            let n = tries.entry(way).or_default();
            if *n >= if all { 8 } else { 6 } || seen.contains(&way) {
                continue;
            }
            *n += 1;
            for mut i in p.inputs(c, base, &i, (k, way.2), r) {
                if left == 0 || base.spent() || !all && v.unreached.is_empty() {
                    return true;
                }
                let a = match arm(c, base, &mut i) {
                    Ok(a) => a,
                    Err(e) => {
                        *v.skips.entry(e).or_default() += 1;
                        left = left.saturating_sub(STEERED / 200);
                        continue;
                    }
                };
                left = left.saturating_sub(cost(&a.0));
                let new = shows(&a).any(|b| v.unreached.contains(&b));
                if !all && !new {
                    continue;
                }
                if let Tried::Wrong = meet(c, base, &i, &a, "a steered run", v, side) {
                    return false;
                }
                let p = Path::of(c, f, base, &i);
                let before = seen.len();
                seen.extend(p.ways(met));
                if seen.len() > before || new {
                    far.push(i.clone());
                    paths.push((i, p));
                }
                if !all || seen.contains(&way) {
                    continue 'way;
                }
            }
        }
        // Those it led to come next, and this one again after them.
        if paths.len() > had && !all {
            paths.insert(had, (i, p));
        }
    }
    true
}

/// What a level reads where nothing was set: never 0, which would look
/// like an answer.
pub const JUNK: u32 = 0xbad0_bad0;

/// Which level to check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Values,
    Tree,
}

/// What came of checking a function.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Said {
    /// It did what the ARM code did, in every run that could be compared.
    Agrees(Verdict),
    /// So it does if these facts are right, which its code doesn't show.
    AgreesIf(Verdict),
    Differs(String),
    /// No run could be compared, and why not.
    NoRun(String),
    NotConverted(String),
}

/// Why runs were left out, and how many, the most frequent first.
pub fn reasons(all: &BTreeMap<String, usize>) -> String {
    let mut why: Vec<_> = all.iter().collect();
    why.sort_by_key(|w| std::cmp::Reverse(w.1));
    let why: Vec<String> = why.iter().map(|(w, n)| format!("{w} ({n})")).collect();
    why.join(", ")
}

/// How many addresses a line of text lists at most.
const LISTED: usize = 8;

impl Said {
    /// The verdict in one line, `name` naming functions. It never says more
    /// than was seen: how many runs there were, and where none was.
    pub fn line(&self, name: &dyn Fn(u32) -> String) -> String {
        let (v, if_) = match self {
            Said::Agrees(v) => (v, String::new()),
            Said::AgreesIf(v) => (v, format!(" if {}", v.trusts.join(" and "))),
            Said::Differs(d) => return format!("differs: {d}"),
            Said::NoRun(w) => return format!("not checked, no run could be compared: {w}"),
            Said::NotConverted(w) => return format!("not converted: {w}"),
        };
        let n = v.runs + v.parts;
        let mut s = match v.unreached.len() {
            0 => format!("agrees{if_}: {n} runs, in all its code"),
            m => {
                let at = v.unreached.iter().take(LISTED);
                let at: Vec<String> = at.map(|b| format!("{b:#010x}")).collect();
                let more = match m.saturating_sub(LISTED) {
                    0 => String::new(),
                    more => format!(" and {more} more"),
                };
                let (of, at) = (v.stretches.len(), at.join(" "));
                format!(
                    "agrees where it ran{if_}: {n} runs, none in {m} of its {of} stretches of code: {at}{more}"
                )
            }
        };
        if v.runs == 0 && v.ends {
            s += "; no run got to its end";
        }
        if v.spent {
            s += "; stopped early, at the most work one function may be";
        }
        if let Some(at) = v.off.keys().next() {
            let n: usize = v.off.values().sum();
            s += &format!(
                "; {n} runs left out, that differ where something given is off its alignment at {at:#010x}"
            );
        }
        if !v.skips.is_empty() {
            let n: usize = v.skips.values().sum();
            s += &format!("; {n} more runs can't be compared: {}", reasons(&v.skips));
        }
        if v.untried {
            s += "; perhaps not all of these facts are needed";
        }
        for (k, why) in &v.rests {
            s += &format!("; calls {}, which {why}", name(*k));
        }
        for (k, why) in v.given.iter().take(LISTED) {
            s += &format!("; takes what {} passes, which {why}", name(*k));
        }
        if v.given.len() > LISTED {
            s += &format!(", and so {} more", v.given.len() - LISTED);
        }
        s
    }

    /// What is the matter with it for those who call it.
    fn matter(&self) -> Option<&'static str> {
        match self {
            Said::Agrees(_) => None,
            Said::AgreesIf(_) => Some("only agrees if a fact is right"),
            Said::Differs(_) => Some("differs"),
            Said::NoRun(_) => Some("isn't checked"),
            Said::NotConverted(_) => Some("isn't converted"),
        }
    }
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

/// Whose verdicts one is told with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Others {
    /// Those it calls.
    pub calls: Vec<u32>,
    /// Those it is called by, and where, if what they pass is taken for all
    /// it can be given.
    pub from: Vec<(u32, u32)>,
}

impl Others {
    pub fn all(&self) -> impl Iterator<Item = u32> + '_ {
        let calls = self.calls.iter().copied();
        calls.chain(self.from.iter().map(|c| c.0))
    }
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
pub fn all(g: &Game, ks: &[u32], level: Level, runs: usize, base: &Mem) -> Vec<(u32, Said)> {
    let others = others(g, ks);
    let mut todo: BTreeSet<u32> = ks.iter().copied().collect();
    todo.extend(others.values().flat_map(Others::all));
    let todo: Vec<u32> = todo.into_iter().collect();
    let said = alone(g, &todo, level, runs, base);
    let said = todo.into_iter().zip(said).collect();
    (ks.iter().map(|&k| (k, told(k, &others[&k], &said)))).collect()
}

/// The verdict on `k`, with what is the matter with the `others`.
pub fn told(k: u32, others: &Others, said: &BTreeMap<u32, Said>) -> Said {
    let mut s = said[&k].clone();
    if let Said::Agrees(v) | Said::AgreesIf(v) = &mut s {
        let of = |c: &u32| Some((*c, said[c].matter()?));
        v.rests = others.calls.iter().filter_map(of).collect();
        let given = |&(c, at): &(u32, u32)| match &said[&c] {
            Said::Agrees(v) | Said::AgreesIf(v) if v.missed(at) => {
                Some((c, "no compared run got to"))
            }
            s => Some((c, s.matter()?)),
        };
        v.given = others.from.iter().filter_map(given).collect();
        v.given.dedup();
    }
    s
}

/// Checks each of `ks`, whatever those it calls are worth.
pub fn alone(g: &Game, ks: &[u32], level: Level, runs: usize, base: &Mem) -> Vec<Said> {
    let base = std::sync::Mutex::new(base.clone());
    (ks.par_iter())
        .map_init(
            || base.lock().unwrap().clone(),
            |m, &k| {
                m.begin();
                one(g, k, level, runs, m)
            },
        )
        .collect()
}

/// Checks one function, whatever those it calls are worth.
fn one(g: &Game, k: u32, level: Level, runs: usize, m: &mut Mem) -> Said {
    let l = match level {
        Level::Values => crate::lift::values(g, k).map(|f| (f, None)),
        Level::Tree => crate::lift::lift(g, k).map(|l| (l.values, Some(l.tree))),
    };
    let (f, tree) = match l {
        Ok(l) => l,
        Err(e) => return Said::NotConverted(e),
    };
    let v = match &tree {
        None => check(g, f, m, runs, 1, &mut |c, m, i| c.values(m, i)),
        Some(p) => check_tree(g, (f, p), m, runs, 1, &mut |c, m, i| c.tree(m, i, p)),
    };
    match v {
        Verdict { wrong: Some(d), .. } => Said::Differs(d),
        v if v.runs + v.parts == 0 => Said::NoRun(reasons(&v.skips)),
        // Each was stopped before anything that could differ.
        v if v.unreached.len() == v.stretches.len() => {
            Said::NoRun("every run stops before it shows anything".into())
        }
        v if !v.trusts.is_empty() => Said::AgreesIf(v),
        v => Said::Agrees(v),
    }
}

#[cfg(test)]
pub(crate) mod tests;
