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
//!   ([`Verdict::unreached`] has the code none was in, [`Verdict::untaken`]
//!   the ways out of a branch none took, and the loads and stores on a
//!   condition that none did). Of what else an ARM instruction does only on
//!   a condition nothing is said;
//! - which argument registers a call through a pointer passes. What is on
//!   the stack for it is seen, but a register may hold a leftover;
//! - that no interrupt comes while the function runs, also where a handler
//!   lets others in again. Of those only the status is seen that they leave
//!   in the handler's mode;
//! - that an address a function is given is on its alignment, as C has it: one
//!   that is off it is put right for a run, or the run is left out. Only what
//!   the function loads by an address that is seen to be odd sometimes is
//!   compared there, too;
//! - what the summaries say of functions that weren't converted;
//! - a made-up callee does only what its parameters' types let it, and keeps
//!   r4-r11; one in four runs calls the real ones.

use crate::arm::{DONE, Handed, OUT, PASSED, Status};
use crate::inputs::{Gave, Input, Junk, Maker, Rng, Use, slot};
use crate::mem::{Mem, STACK, Touch, device};
use crate::steer::{Leaf, Path, Straight, Way};
use crate::value::{At, Cpu, Fun, Op, Term, To, V, W, Wait};
use crate::view::{Called, Typed, View, World};
use crate::word::pointer;
use codegen::types::Ty;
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
    /// The CPU's mode and stacks, for who has to do with them.
    pub status: Option<Status>,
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
    pub status: Option<Status>,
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
    /// The print goes from a local of its own to this address, which isn't in
    /// that. On the stack the next one is there, in the print nothing.
    Past(u32),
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
/// Why a run is left out that goes where nothing of the function's is.
pub const OUTSIDE: &str = "runs past an object of its frame";
/// A run ends here if the function's whole check has cost too much.
pub const SPENT: Bad = Bad::Other("too much work");
/// How many steps all the real callees of a run take at most.
const REAL_STEPS: usize = 2 * STEPS;
/// How many steps the steered runs of a function take in all: what ends them
/// must not go by the clock, or no two checks would say the same.
const STEERED: usize = 3_000_000;

pub struct Checker<'a> {
    pub w: &'a World<'a>,
    pub v: &'a View,
    pub f: &'a Fun,
    pub make: Maker<'a>,
    /// Its blocks before any rule has been at them.
    pub raw: &'a Fun,
    /// The frame's objects, by address.
    pub objs: Vec<std::ops::Range<u32>>,
    pub arm: &'a crate::arm::Code,
    callees: BTreeMap<u32, Callee>,
    /// How many arguments the values pass at each call through a pointer.
    pub passes: BTreeMap<u32, usize>,
    /// How many they pass where the callee's summary has it read more.
    pub short: BTreeMap<u32, BTreeSet<usize>>,
    /// What it gives back, by us, or by its code if we say it is nothing.
    pub gives: Vec<At>,
    trust: BTreeSet<Trust>,
    /// How often [`crate::lent`] has looked at each way through it.
    pub looked: std::cell::RefCell<BTreeMap<Ways, usize>>,
    /// Where its frame is ([`SP`], but for [`crate::text`]) and how far down
    /// that stack goes.
    frame: std::cell::Cell<(u32, u32)>,
    /// What the view says of each place of its tree.
    pub places: HashMap<usize, &'a crate::view::Placed>,
    /// The values that are parts of what a call gives, by the call, and which.
    pub parts: HashMap<V, Vec<(usize, V)>>,
}

/// What a function called by name looks at and gives.
#[derive(Clone, Debug)]
pub struct Callee {
    /// The bits of each argument.
    pub bits: Vec<u32>,
    /// Those taken to be a narrow type with a sign.
    signed: Vec<bool>,
    /// Where those are, and what it gives.
    pub to: Handed,
    /// The bits of the first of that.
    first: u32,
}

/// Something written in the facts that changes what the lift does, where
/// the code says otherwise or nothing; functions by their address without the
/// Thumb bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Trust {
    /// An argument is only ever what its type can be.
    Param(u32, usize),
    /// So is a result, or there is none.
    Returns(u32),
    /// It gives nothing, though its code leaves something in r0 and not
    /// everyone who calls it is known.
    Nothing(u32),
    /// It takes no more than this.
    Takes(u32),
    /// Nor does the call through a pointer here.
    Passes(u32),
}

/// The bits a value of this type has of its word.
pub fn bits_of(t: &Typed) -> u32 {
    match t.ty {
        _ if t.c.contains('*') => !0,
        Some(Ty::U8 | Ty::I8) => 0xff,
        Some(Ty::U16 | Ty::I16) => 0xffff,
        _ => !0,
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

/// Ways out of branches, from where to where.
pub type Ways = BTreeSet<(u32, u32)>;

/// One side's calls so far.
pub struct Trace {
    pub events: Vec<Event>,
    /// Where time passed unseen, each after so many events and accesses to
    /// devices since the last.
    pub waits: Vec<(usize, usize, u32)>,
    /// The CPU's mode and stacks now.
    pub status: Option<Status>,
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
    /// The same of the ways out of its branches, from where to where.
    pub went: BTreeMap<(u32, u32), usize>,
    /// How many writes of `mem` are what the run starts from.
    pub start: usize,
    /// Where the code is that makes the call, and those that lend something,
    /// if that was asked for ([`Input::lends`]).
    pub at: u32,
    pub lends: crate::lent::Lends,
    /// The instructions of that run that accessed something off its
    /// alignment, and whether that is the function's own doing: no pointer it
    /// was given was off.
    pub off: Vec<u32>,
    pub own: bool,
    /// What the ARM code left in r0 where it came back, unless nothing set it
    /// or it is where to return to.
    pub left: Option<u32>,
    /// That it went another way, or made other calls or accesses, with other
    /// words where nothing set any.
    pub parted: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Loose {
    /// Which of the results.
    pub ret: BTreeSet<usize>,
    pub mem: BTreeSet<u32>,
}

impl Callee {
    /// `from`: memory to try in what the values of `k` show of it, if it
    /// has no check of its own.
    fn of(
        w: &World,
        v: &View,
        k: u32,
        trust: &BTreeSet<Trust>,
        from: Option<&Mem>,
    ) -> Option<Callee> {
        let face = v.faces.get(&k)?;
        let (sig, code) = (face.sig.as_ref()?, face.code.as_ref()?);
        let a = k & !1;
        let (mut at, mut bits) = (sig.at.clone(), sig.bits.clone());
        let tried = || {
            v.tried
                .get(&k)
                .zip(from)
                .is_some_and(|(v, m)| shown(w, v, m))
        };
        let converted = face.converted || tried();
        if !converted && !trust.contains(&Trust::Takes(a)) {
            for (&to, &b) in code.at.iter().zip(&code.bits) {
                match at.iter().position(|x| *x == to) {
                    Some(n) => bits[n] = b,
                    None => {
                        at.push(to);
                        bits.push(b);
                    }
                }
            }
        }
        let mut signed = vec![false; bits.len()];
        for (n, b) in bits.iter_mut().enumerate() {
            if let Some(t) = v.param(k, n)
                && trust.contains(&Trust::Param(a, n))
            {
                *b &= bits_of(t);
                signed[n] = matches!(t.ty, Some(Ty::I8 | Ty::I16));
            }
        }
        let void = trust.contains(&Trust::Returns(a)) && v.returns(k).is_some_and(Typed::is_void);
        // What its code leaves is there to read, though we say it gives less.
        let gives = match (sig.gives.len() >= code.gives.len(), void) {
            (_, true) => vec![],
            (true, _) => sig.gives.clone(),
            _ => code.gives.clone(),
        };
        Some(Callee {
            bits,
            signed,
            to: Handed { takes: at, gives },
            first: match face.gives {
                Some(b) if converted => b,
                _ => !0,
            },
        })
    }
}

/// Whether the ARM code of a function that isn't converted bears out what
/// its values show of its arguments and result.
fn shown(w: &World, v: &View, from: &Mem) -> bool {
    if v.missing {
        return false;
    }
    let (f, k) = (&v.fun, v.fun.key);
    let mut mem = from.clone();
    let mut c = Checker::new(w, v, &BTreeSet::new(), None);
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
        w: &'a World<'a>,
        v: &'a View,
        trust: &BTreeSet<Trust>,
        from: Option<&Mem>,
    ) -> Checker<'a> {
        let at = |o: i32| SP.wrapping_add_signed(o);
        let f = &v.fun;
        let own = v.own();
        let code = own.and_then(|o| o.code.as_ref());
        let void = f.sig.gives.is_empty()
            && (own.is_some_and(|o| o.unread)
                || trust.contains(&Trust::Returns(f.key & !1))
                || trust.contains(&Trust::Nothing(f.key & !1)));
        let callees: BTreeMap<u32, Callee> = named(f)
            .filter_map(|k| Some((k, Callee::of(w, v, k, trust, from)?)))
            .collect();
        let short = (f.ops.iter().enumerate()).filter_map(|(e, o)| {
            let Op::Call(To::Fn(k), a) = o else {
                return None;
            };
            let not = |n: &usize| a.get(*n).is_none_or(|x| v.unset[*x]);
            let all = callees.get(k)?.to.takes.iter().enumerate();
            let regs = all.filter(|t| !matches!(t.1, At::Stack(_))).map(|t| t.0);
            let not: BTreeSet<usize> = regs.filter(not).collect();
            (!not.is_empty()).then_some((*f.at.get(&e)?, not))
        });
        let mut nth: HashMap<V, Vec<(usize, V)>> = HashMap::new();
        for (v, o) in f.ops.iter().enumerate() {
            if let Op::Nth(c, n) = o {
                nth.entry(*c).or_default().push((*n, v));
            }
        }
        let mut places = HashMap::new();
        if let Some(t) = &v.tree {
            let mut of = t.places.iter();
            crate::prog::places(&t.body, &mut |p| {
                let of = of.next().expect("as many as there are");
                places.insert(crate::run::address(p), of);
            });
        }
        Checker {
            w,
            v,
            f,
            places,
            parts: nth,
            make: Maker::new(w, v),
            objs: (f.objs.iter())
                .map(|o| at(o.off)..at(o.off) + o.size)
                .collect(),
            arm: &v.arm,
            raw: &v.raw,
            short: short.collect(),
            callees,
            passes: by_pointer(f).collect(),
            looked: Default::default(),
            gives: match code {
                Some(c) if !void && f.sig.gives.is_empty() => c.gives.clone(),
                _ => f.sig.gives.clone(),
            },
            trust: trust.clone(),
            frame: std::cell::Cell::new((SP, SP - STACK.0)),
        }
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
    pub fn home(&self, a: u32) -> u32 {
        a.wrapping_sub(self.sp()).wrapping_add(SP)
    }

    /// The function at `to`, if `f` calls it by name.
    pub fn callee(&self, to: u32) -> Option<&Callee> {
        self.callees.get(&to)
    }

    /// Whether an argument or a callee's result can be `x`, as far as it is
    /// known here.
    pub fn may_be(&self, l: Leaf, x: u32) -> bool {
        let fits = |t: Option<&Typed>, trust| {
            let t = t.filter(|_| self.trusts(trust));
            t.is_none_or(|t| self.make.of_type(&mut Rng(0), t, x) == x)
        };
        let m = &self.make;
        let role = match l {
            Leaf::Param(n) => m.roles.params.get(&n).copied(),
            Leaf::Gave(_, to) => m.roles.result(to),
            Leaf::Mem(a, ..) => m.seen.roles.get(&a).map(|r| r.1),
        };
        if role.is_some_and(|r| r.of == Use::Status && !r.fits(x)) {
            return false;
        }
        match l {
            Leaf::Param(n) => {
                let k = self.f.key;
                fits(self.v.param(k, n), Trust::Param(k & !1, n))
            }
            Leaf::Gave(_, to) => {
                self.callee(to).is_none_or(|c| x & !c.first == 0)
                    && fits(self.v.returns(to), Trust::Returns(to & !1))
            }
            Leaf::Mem(..) => true,
        }
    }

    fn trusts(&self, t: Trust) -> bool {
        let k = self.f.key;
        // Nobody has to be trusted for what every caller shows.
        let shown = |n| self.v.borne(n);
        self.trust.contains(&t) || matches!(t, Trust::Param(a, n) if a == k & !1 && shown(n))
    }

    /// The arguments as the ARM code finds them.
    pub fn params(&self, i: &Input) -> Vec<u32> {
        let mut r = Rng(i.unsaid);
        let sig = self.v.own().and_then(|o| o.sig.as_ref());
        let bits = |n: usize| sig.and_then(|s: &Called| s.bits.get(n)).map_or(0, |b| *b);
        let ps = i.params.iter().enumerate();
        ps.map(|(n, &p)| match i.unsaid {
            0 => p,
            _ => p ^ r.word() & !bits(n),
        })
        .collect()
    }

    /// `i` with no more in a flag than there can be.
    pub fn fitted(&self, mut i: Input) -> Input {
        for (x, p) in i.params.iter_mut().zip(&self.f.sig.params) {
            *x &= p.at.mask();
        }
        for g in &mut i.gave {
            for (x, at) in g.gives.iter_mut().zip(self.handed(g.to).gives) {
                *x &= at.mask();
            }
        }
        i
    }

    pub fn in_obj(&self, a: u32) -> bool {
        self.objs.iter().any(|o| o.contains(&self.home(a)))
    }

    /// The start state in `mem`, and no calls yet.
    pub fn enter(&self, mem: &mut Mem, i: &Input) -> Trace {
        mem.salt = i.seed as u32;
        mem.code = 0..0;
        if let Some((at, code)) = &self.arm.copied {
            for (n, &x) in (*at..).zip(*code) {
                mem.store(W::B, n, x as u32);
            }
            mem.code = *at..*at + code.len() as u32;
        }
        let mut r = Rng(i.junk);
        for k in 1..=self.arm.deep.div_ceil(4) {
            let x = mem.given(i.unset_stack(&mut r));
            mem.store(W::W, self.sp() - 4 * k, x);
        }
        for &(a, w, v) in &i.pokes {
            mem.store(w, a, v);
        }
        let above = |n: u32| self.sp() + 4 * n;
        let takes = self.f.sig.params.iter().map(|p| p.at);
        for (at, p) in takes.zip(self.params(i)) {
            if let At::Stack(n) = at {
                mem.store(W::W, above(n), p);
            }
        }
        if i.unsaid != 0 {
            for n in (0..12).filter(|&n| self.f.sig.takes(At::Stack(n)).is_none()) {
                mem.store(W::W, above(n), r.word());
            }
        }
        mem.touches.clear();
        mem.fresh = i.fresh;
        mem.forget_asked();
        Trace {
            events: vec![],
            waits: vec![],
            status: self.arm.status(i.seed),
            from: mem.undo.len(),
            gave: vec![],
            loose: Loose::default(),
            ran: 0,
            steps: REAL_STEPS,
            reached: BTreeMap::new(),
            start: mem.undo.len(),
            at: 0,
            lends: Default::default(),
            went: BTreeMap::new(),
            off: vec![],
            own: false,
            left: None,
            parted: false,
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
            status: t.status.clone(),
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
    ) -> Result<Vec<u32>, Bad> {
        let n = t.events.len();
        if let Some(d) = self.w.division(to) {
            let by = |k: usize| args.get(k).copied().unwrap_or(0);
            return match crate::word::eval_bin(d, by(0), by(1)) {
                Some(x) => Ok(vec![x]),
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
            return Ok(vec![]);
        }
        let cpu = Cpu::ALL.into_iter().find(|c| c.id() == to);
        let ask = |t: &mut Trace, what| {
            let x = args.first().copied().unwrap_or(0);
            let s = t
                .status
                .as_mut()
                .ok_or(Bad::Other("no mode was looked for"))?;
            Ok(vec![s.ask(what, x)])
        };
        // Of these only what has come of them is compared, at the next call.
        if let Some(what) = cpu.filter(|c| *c != Cpu::SetCpsr) {
            return ask(t, what);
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
            status: t.status.clone(),
            mem: mem.written(t.from, |a| !self.stack(a) || self.in_obj(a)),
            arm: Seen::default(),
        });
        t.from = mem.undo.len();
        if let Some(what) = cpu {
            t.gave.push(Gave {
                to,
                ..Gave::default()
            });
            return ask(t, what);
        }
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
    ) -> Result<Vec<u32>, Bad> {
        let n = t.events.len() - 1;
        if n >= i.until {
            let gave = Gave {
                to,
                ..Gave::default()
            };
            t.gave.push(gave);
            return Ok(vec![0; self.handed(to).gives.len()]);
        }
        if i.lends
            && to >> 24 != BIOS >> 24
            && let Some(r) = self.lend(t, mem, i, to, args)
        {
            t.gave.push(Gave::default());
            return Ok(r);
        }
        if i.real && self.w.has_code(to) {
            t.gave.push(Gave::default());
            let args = self
                .callee(to)
                .map_or(args[..4.min(args.len())].to_vec(), |c| c.fit(args));
            mem.over = false;
            let r = crate::arm::callee(mem, to, &args, &self.handed(to), &mut t.steps);
            if std::mem::take(&mut mem.over) {
                return Err(Bad::Other("a real callee writes over the code"));
            }
            if std::mem::take(&mut mem.touched) {
                return Err(Bad::Other("a real callee goes past a local"));
            }
            let mut r = r?;
            let ty = self.v.returns(to);
            let ty = ty.filter(|_| self.trusts(Trust::Returns(to & !1)));
            if let (Some(t), Some(x)) = (ty, r.first_mut()) {
                *x = self.make.of_type(&mut Rng(0), t, *x);
            }
            return Ok(r);
        }
        if let Some(g) = i.gave.get(n).filter(|g| g.to == to) {
            for &(a, v) in &g.puts {
                mem.put(a, v);
            }
            t.gave.push(g.clone());
            return Ok(g.gives.clone());
        }
        let gives = self.make_up(mem, i, i.seed ^ (n as u64) << 32 ^ to as u64, to, args)?;
        let puts: BTreeSet<u32> = mem.undo[t.from..].iter().map(|u| u.0).collect();
        let puts = puts.into_iter().map(|a| (a, mem.get(a))).collect();
        let had = gives.clone();
        t.gave.push(Gave { to, gives, puts });
        Ok(had)
    }

    /// Where the function at `to` finds and leaves things: through a pointer
    /// one result is what the levels take.
    pub fn handed(&self, to: u32) -> Handed {
        match self.callee(to) {
            Some(c) => c.to.clone(),
            None if to >> 24 == BIOS >> 24 => Handed {
                takes: vec![],
                gives: (0..4).map(At::Reg).collect(),
            },
            None => Handed {
                takes: vec![],
                gives: vec![At::Reg(self.w.result(to) as u8)],
            },
        }
    }

    /// What the call gives, and does to memory.
    fn make_up(
        &self,
        mem: &mut Mem,
        i: &Input,
        seed: u64,
        to: u32,
        args: &[u32],
    ) -> Result<Vec<u32>, Bad> {
        let mut r = Rng(seed);
        // What happens while it waits may change what the function reads.
        if to >> 24 == BIOS >> 24 && !matches!(to as u8, 2..=5) {
            return Ok(match bios(mem, to as u8, args)? {
                Some(all) => all.to_vec(),
                None => left(to as u8, args, &mut r),
            });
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
        if to >> 24 == BIOS >> 24 {
            return Ok(left(to as u8, args, &mut r));
        }
        let mut v = self.make.any(&mut r);
        let ty = self.v.returns(to).filter(|_| self.callee(to).is_some());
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
        v &= self.callee(to).map_or(!0, |c| c.first);
        let gives = self.handed(to).gives;
        let mut all: Vec<u32> = gives.iter().map(|_| r.word()).collect();
        match all.first_mut() {
            Some(x) => *x = v,
            None => all.push(v),
        }
        for (x, at) in all.iter_mut().zip(gives) {
            *x &= at.mask();
        }
        Ok(all)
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
            let n = match self.v.param(to, k).filter(|t| t.to().is_some()) {
                Some(t) => t.size.min(64),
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
            env: Env::new(self.f),
            steps: 0,
        }
        .run(mem, &mut t);
        self.ended(mem, i, t, ret)
    }
}

/// The BIOS calls that compute or copy, and what they leave in r0-r3 where
/// those had `a`; the rest (`None`) leave something made up ([`left`]).
pub fn bios(mem: &mut Mem, n: u8, a: &[u32]) -> Result<Option<[u32; 4]>, Bad> {
    let mut r = four(a);
    match n {
        8 => r[0] = (r[0] as f64).sqrt() as u32,
        0x0b | 0x0c if r[0] < 0x0200_0000 => {}
        0x0b | 0x0c => {
            let (mut s, mut d, c) = (r[0], r[1], r[2]);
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
            let mut last = if n == 0x0c { c << 12 } else { 0x170 };
            for i in 0..k {
                let v = mem.load(w, s);
                if n == 0x0c && i % 8 == 0 {
                    last = v;
                }
                mem.store(w, d, v);
                d = d.wrapping_add(w.bytes());
                if !fill {
                    s = s.wrapping_add(w.bytes());
                }
            }
            r[3] = last;
            if word {
                // Only the one that fills by single words goes past that.
                (r[0], r[1]) = (s.wrapping_add(if fill && n == 0x0b { 4 } else { 0 }), d);
            }
        }
        _ => return Ok(None),
    }
    Ok(Some(r))
}

fn four(a: &[u32]) -> [u32; 4] {
    std::array::from_fn(|k| a.get(k).copied().unwrap_or(0))
}

/// What BIOS call `n` leaves in r0-r3 where those had `a`: for what depends on
/// memory or takes work to tell, something made up that it could be.
fn left(n: u8, a: &[u32], r: &mut Rng) -> Vec<u32> {
    let mut all = four(a);
    let [x, y, k, step] = all;
    let (one, two) = (r.word(), r.word());
    let count = (k as i32).max(0) as u32;
    let past = |a: u32, by: u32| a.wrapping_add(by);
    match n {
        // Those of the interrupts it waits for that came.
        4 => {
            all[0] = match one & y & 0xffff {
                0 => y & 0xffff,
                some => some,
            }
        }
        5 => (all[0], all[1]) = (1, 1),
        9 => (all[0], all[1], all[3]) = (one, two, r.word()),
        0x0a => (all[0], all[1], all[3]) = (one, two, 0x170),
        0x0d => (all[0], all[1], all[3]) = (0xbaae_187f, 1, 0x4000),
        0x0e | 0x0f => {
            let (from, to) = match n {
                0x0e => (20, 16),
                _ => (8, step.wrapping_mul(4)),
            };
            all[0] = past(x, count.wrapping_mul(from));
            all[1] = past(y, count.wrapping_mul(to));
            all[2] = ((k as i32).min(0) as u32).wrapping_sub(1);
        }
        0x10..=0x18 => {
            all[0] = past(x, 4 + one % 0x400);
            all[1] = past(y, two % 0x1000);
            if matches!(n, 0x11 | 0x12) {
                all[3] = 0;
            }
        }
        0x2a => (all[0], all[1], all[3]) = (past(x, 4 * 36), 0, 0x1b0),
        0x1f | 0x25 => all[0] = one,
        _ => {}
    }
    all.to_vec()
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

/// What the values of a function are in a run: of a phi or an effect the
/// latest, of any other until the next effect.
pub(crate) struct Env<T>(Vec<(u32, T)>, u32);

impl<T: Copy + Default> Env<T> {
    pub fn new(f: &Fun) -> Env<T> {
        Env(vec![(0, T::default()); f.ops.len()], 1)
    }
    pub fn get(&self, v: V) -> Option<T> {
        let (at, x) = self.0[v];
        (at == u32::MAX || at == self.1).then_some(x)
    }
    /// Until [`Env::next`].
    pub fn now(&mut self, v: V, x: T) {
        self.0[v] = (self.1, x);
    }
    pub fn stays(&mut self, v: V, x: T) {
        self.0[v] = (u32::MAX, x);
    }
    pub fn next(&mut self) {
        self.1 += 1;
    }
}

struct Values<'a> {
    c: &'a Checker<'a>,
    i: &'a Input,
    env: Env<u32>,
    steps: usize,
}

impl Values<'_> {
    fn get(&mut self, v: V) -> Result<u32, Bad> {
        if let Some(x) = self.env.get(v) {
            return Ok(x);
        }
        let (f, c, i) = (self.c.f, self.c, self.i);
        let mut g = |v: V| self.get(v);
        let x = match &f.ops[v] {
            Op::Const(c) => *c,
            Op::Param(n) => i.params.get(*n).copied().unwrap_or(0),
            Op::Sp(o) => c.sp().wrapping_add(*o as u32),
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
            Op::Load(..) | Op::Store(..) | Op::Call(..) | Op::Phi(_) | Op::Nth(..) => {
                return Err(Bad::Other("read before it is made"));
            }
        };
        self.env.now(v, x);
        Ok(x)
    }

    fn run(&mut self, mem: &mut Mem, t: &mut Trace) -> Result<Vec<u32>, Bad> {
        let f = self.c.f;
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
                self.env.next();
                next.push((p, self.get(v)?));
            }
            for (p, x) in next {
                self.env.stays(p, x);
            }
            for &e in &bl.effs {
                self.env.next();
                let x = match &f.ops[e] {
                    Op::Load(w, a) => {
                        let a = self.get(*a)?;
                        self.c.arm.turn(self.c.f.at.get(&e)).load(mem, *w, a)
                    }
                    Op::Store(w, a, v) => {
                        let (a, v) = (self.get(*a)?, self.get(*v)?);
                        mem.store(*w, a, v);
                        continue;
                    }
                    Op::Call(to, args) => {
                        let args = args
                            .iter()
                            .map(|&a| self.get(a))
                            .collect::<Result<Vec<_>, _>>()?;
                        let to = match to {
                            To::Fn(k) => *k,
                            To::Ptr(p) => crate::value::pointed(self.get(*p)?),
                            To::Swi(n) => BIOS | *n as u32,
                            To::Wait(w, at) => w.id(*at),
                            To::Cpu(c) => c.id(),
                        };
                        let all = self.c.answer(t, mem, self.i, to, args)?;
                        for &(n, v) in self.c.parts.get(&e).into_iter().flatten() {
                            self.env.stays(v, all.get(n).copied().unwrap_or(JUNK));
                        }
                        all.first().copied().unwrap_or(JUNK)
                    }
                    _ => continue,
                };
                self.env.stays(e, x);
            }
            self.env.next();
            let to = match &bl.term {
                Term::Jump(t) => *t,
                Term::Br(c, x, y) => {
                    if self.get(*c)? != 0 {
                        *x
                    } else {
                        *y
                    }
                }
                Term::Switch(v, cases, d) => {
                    let v = self.get(*v)?;
                    match cases.iter().find(|c| c.0 == v).map(|c| c.1).or(*d) {
                        Some(t) => t,
                        None => return Err(Bad::Other("past a jump table")),
                    }
                }
                Term::Ret(v) => return v.iter().map(|&v| self.get(v)).collect(),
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
    /// Whether it has a variable that not every way sets, or something else
    /// of its stack that nothing had set got out, and in how many runs that
    /// did.
    pub not_set: Option<usize>,
    /// The calls that lend a part of its stack with something in it that
    /// nothing set, where no code of the game could be run to see what comes of
    /// that, and whether each is through a pointer. `sure` leaves them out.
    pub unfilled: BTreeMap<u32, bool>,
    /// Those by name where it could, in some run.
    #[serde(skip)]
    pub filled: BTreeSet<u32>,
    /// How many of its calls go through a pointer to where nobody knows: that
    /// who is called there takes and keeps what C has it is only taken so.
    #[serde(default)]
    pub blind: usize,
    /// In how many runs that agree an index goes out of the memory it goes
    /// into: the print asks the console for it, which stops where it has no
    /// one answer.
    #[serde(default)]
    pub astray: usize,
    /// Whether looking for that ended because it cost too much.
    #[serde(skip)]
    pub cut: bool,
    /// How many bytes of its stack that nothing had set it carried out in a
    /// run, at most, where that was all it did with any ([`crate::carried`]).
    pub carries: usize,
    /// What it does with what nothing set, place by place: the ROM has what was
    /// left there.
    pub junk: Vec<String>,
    /// In how many runs the code goes by what nothing set, and nothing of ours
    /// says that it does.
    pub unnamed: usize,
    /// In how many it leaves something in r0, where it may be called through a
    /// pointer and is said to give nothing.
    pub leaves: usize,
    /// The stretches of code its branches make of the function, start and
    /// end, and those no run that was compared was in: of them it says
    /// nothing.
    pub stretches: BTreeMap<u32, u32>,
    pub unreached: BTreeSet<u32>,
    /// The ways out of its branches that none of those runs took, from where
    /// to where ([`OUT`]: out of the function). One past an `if` leads to no
    /// code of its own.
    pub untaken: Ways,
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
    /// Whether what nothing had set got out of the function in the run `r` of
    /// its code.
    pub fn leaks(&self, r: &Ran) -> bool {
        let out = |m: &BTreeSet<u32>| m.iter().any(|&a| !crate::mem::stack(a));
        let used = |x: &Event| {
            let bits = self.callee(x.to).map(|c| &c.bits);
            // Through a pointer, those it passes: ours are no more.
            let n = self.passes.get(&x.arm.at).copied();
            let used = |k: &usize| match bits {
                Some(b) => b.get(*k).is_some_and(|b| *b != 0),
                None => x.to >> 24 != BIOS >> 24 && n.is_some_and(|n| *k < n),
            };
            let idle = |k: &&usize| !self.v.idle.contains(&(x.arm.at, **k));
            x.arm.junk_args.iter().filter(idle).any(used)
        };
        let regs = |all: &[Reg]| all.iter().any(|x| x.junk || out(&x.junk_mem));
        let all = &r.0.events;
        all.iter()
            .any(|x| used(x) || out(&x.arm.junk_mem) || regs(&x.regs))
            || out(&r.0.loose.mem)
            || !r.0.loose.ret.is_empty() && !self.f.sig.gives.is_empty()
            || r.1.as_ref().is_some_and(|e| regs(&e.regs))
    }

    /// Whether the code goes by a register that nothing set on `i`, or hands
    /// one on: that the stack is no matter of, which [`crate::lent`] looks at.
    fn by_registers(&self, mem: &mut Mem, i: &Input) -> bool {
        let mut run = |junk_is| {
            let r = self.arm(
                mem,
                &Input {
                    junk_is,
                    ..i.clone()
                },
                None,
            );
            mem.reset();
            r
        };
        let (Ok(mut a), b) = (run(i.junk_is), run(Junk::Registers)) else {
            return false;
        };
        let Ok(b) = b else { return true };
        // Whom a pointer may not be to, as far as the verdict says, was only
        // called here. What the call doesn't pass it is no matter.
        let other = |x: &Event| {
            let has = self.v.tables.get(&x.arm.at);
            self.v.fun.cut.contains_key(&x.arm.at) || has.is_some_and(|t| !t.contains(&x.to))
        };
        // What it does goes by that, and so does all that comes after.
        let mut all = a.0.events.iter().zip(&b.0.events);
        let to = all.position(|(x, y)| other(x) && x.args != y.args);
        let bad = self.nothings(&mut a, &b, false).is_err();
        if let Some(n) = to.filter(|n| *n < a.0.events.len()) {
            a.0.events.truncate(n + 1);
            a.1 = None;
            a.0.loose = Default::default();
        } else if bad || a.0.parted {
            return true;
        }
        // One that goes on with another stack puts what it came with there.
        let stacks = |o: &Op| matches!(o, Op::Call(To::Cpu(Cpu::SetSp), _));
        let stacks = self.v.fun.ops.iter().any(stacks);
        for x in &mut a.0.events {
            if other(x) {
                x.arm.junk_args.clear();
            }
            if stacks {
                x.arm.junk_mem.clear();
            }
        }
        self.leaks(&a)
    }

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
                // Of one that nothing of ours sets it makes nothing.
                _ if self.v.idle.contains(&(x.arm.at, k)) => 0,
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
                    let at = callee.map(|c| c.to.at(k)).filter(|at| *at != At::arg(k));
                    let at = at.map_or(String::new(), |at| format!(", {at},"));
                    return Some(format!("call {n} ({to:#x}) argument {k}{at} isn't passed"));
                }
                if let Some(o) = x.arm.lost.first() {
                    return Some(format!(
                        "the word put at stack[{o}], which call {n} ({to:#x}) can read, is nowhere"
                    ));
                }
            }
            if x.status != y.status {
                let (x, y) = (&x.status, &y.status);
                return Some(format!(
                    "at call {n} ({to:#x}) the CPU has {y:x?}, not {x:x?}"
                ));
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
        if end.status != ours.status {
            let (x, y) = (&end.status, &ours.status);
            return Some(format!("at the end the CPU has {y:x?}, not {x:x?}"));
        }
        let d = memdiff(&end.mem, &ours.mem, &r.0.loose.mem);
        if let Some(d) = d {
            return Some(format!("memory at the end: {d}"));
        }
        if let Some(d) = touched(&end.regs, &ours.regs, true) {
            return Some(format!("after its last call, {d}"));
        }
        let k = self.f.key;
        if !again && !self.gives.is_empty() && ours.ret.is_empty() {
            return Some(format!("returns nothing, not {:x?}", end.ret));
        }
        let mut bits = !0;
        if self.trusts(Trust::Returns(k & !1)) {
            bits = self.v.returns(k).map_or(!0, bits_of);
        }
        let same = |(n, (a, b)): (usize, (&u32, &u32))| {
            let bits = if n == 0 { bits } else { !0 };
            r.0.loose.ret.contains(&n) || (a ^ b) & bits == 0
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
        let bits = self.v.own()?.gives?;
        let x = *r.1.as_ref()?.ret.first()?;
        (x & !bits != 0 && !r.0.loose.ret.contains(&0))
            .then(|| format!("returns {x:#x}, more bits than we say"))
    }
}

impl Verdict {
    /// Whether no run that was compared was at `at`.
    fn missed(&self, at: u32) -> bool {
        let part = self.stretches.range(..=at).next_back();
        part.is_some_and(|(b, e)| at < *e && self.unreached.contains(b))
    }

    /// Whether the runs that were compared were in all its code, and took
    /// every way through it.
    pub fn whole(&self) -> bool {
        self.unreached.is_empty() && self.untaken.is_empty()
    }

    /// The ways not taken between code that was reached: of the others
    /// `unreached` tells.
    pub fn skipped(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        let seen = |at: u32| !self.missed(at);
        let all = self.untaken.iter().copied();
        all.filter(move |&(at, to)| seen(at) && (to == OUT || seen(to)))
    }

    /// Notes what the run `arm` shows; whether any of it is new.
    fn note(&mut self, arm: &Ran) -> bool {
        let had = self.unreached.len() + self.untaken.len();
        let seen = shows(arm);
        arm.0.reached.iter().filter(|x| seen(x.1)).for_each(|x| {
            self.unreached.remove(x.0);
        });
        arm.0.went.iter().filter(|x| seen(x.1)).for_each(|x| {
            self.untaken.remove(x.0);
        });
        self.unreached.len() + self.untaken.len() < had
    }

    /// Whether the run `arm` shows something none has yet.
    fn lacks(&self, arm: &Ran) -> bool {
        let (t, seen) = (&arm.0, shows(arm));
        let mut code = t.reached.iter().filter(|x| seen(x.1));
        let mut ways = t.went.iter().filter(|x| seen(x.1));
        code.any(|x| self.unreached.contains(x.0)) || ways.any(|x| self.untaken.contains(x.0))
    }
}

/// How `ours` did something else with devices than the code. `all`: neither
/// was stopped on the way; else both stay in a loop that does nothing more, of
/// which ours went more rounds.
fn touched(code: &[Reg], ours: &[Reg], all: bool) -> Option<String> {
    let say = |r: Option<&Reg>| match r.map(|r| &r.touch) {
        None => "none".to_string(),
        Some(t) => match t.put {
            Some(x) => format!("a store of {x:#x} ({:?}) at {:#x}", t.w, t.at),
            None => format!("a load ({:?}) from {:#x}", t.w, t.at),
        },
    };
    let same = |x: &Reg, y: &Reg| {
        let (a, b) = (&x.touch, &y.touch);
        (a.at, a.w) == (b.at, b.w) && (a.put == b.put || x.junk && b.put.is_some())
    };
    for n in 0..code.len().max(ours.len()) {
        let (x, y) = (code.get(n), ours.get(n));
        if let (Some(x), Some(y)) = (x, y) {
            if same(x, y) {
                if let Some(d) = memdiff(&x.mem, &y.mem, &x.junk_mem) {
                    return Some(format!("memory at {}: {d}", say(Some(x))));
                }
                continue;
            }
        } else if !all && y.is_some_and(|y| code.iter().any(|x| same(x, y))) {
            // Another round of what the code does in its last loop.
            continue;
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
    if a == b {
        return None;
    }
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
///
/// Of what is made from the view's tree: that it loads in another order than
/// the code is not left for a run to find. The verdict says what has to be so
/// for it to do the same, and the runs take it as so.
pub fn check(
    (w, view): (&World, &View),
    base: &mut Mem,
    runs: usize,
    seed: u64,
    side: Side,
) -> Verdict {
    let v = view;
    let (not_set, cuts, blind) = (&v.not_set, &v.cut, v.blind);
    let Some(t) = &v.tree else {
        let all = &v.junk;
        let mut v = compared((w, v), base, runs, seed, false, side);
        v.blind = blind;
        cut(cuts, &mut v);
        unset(not_set, &mut v);
        leftovers(all, &mut v);
        by_itself(view, &mut v);
        return v;
    };
    let (m, all) = (&t.moved, &v.junk);
    let mut v = compared((w, v), base, runs, seed, m.any, side);
    v.blind = blind;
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
    for (sure, what) in &m.unless {
        v.sure &= sure;
        rests.push(what.clone());
    }
    v.trusts.extend(rests);
    cut(cuts, &mut v);
    unset(not_set, &mut v);
    leftovers(all, &mut v);
    by_itself(view, &mut v);
    v
}

/// Has the verdict say what the ROM's code shows by itself and nothing of ours
/// says: that it goes by a register that nothing set, and that it leaves
/// something in r0 for whoever calls it through a pointer.
fn by_itself(view: &View, v: &mut Verdict) {
    let k = view.fun.key;
    if v.leaves > 0 {
        let said = |t| view.trust.get(&t).filter(|_| v.wrong.is_none());
        match (said(Trust::Nothing(k & !1)), said(Trust::Returns(k & !1))) {
            (None, Some(t)) => cut(&[(t.sure, t.say.clone())], v),
            _ if v.wrong.is_none() && !view.silent => {
                v.wrong = Some(
                    "gives nothing, and leaves something in r0 for who calls it through a pointer"
                        .into(),
                );
            }
            _ => {}
        }
    }
    if v.unnamed > 0 && v.wrong.is_none() {
        let n = v.unnamed;
        v.wrong = Some(format!(
            "goes by a register that nothing set in {n} runs, and nothing says so"
        ));
    }
}

/// Has the verdict say what becomes of what nothing set. Where that is what a
/// callee leaves, no run shows it: what a callee leaves is junk there, and
/// whatever goes by it is left out. The machine has it, and we don't.
fn leftovers(all: &[(bool, String)], v: &mut Verdict) {
    if v.wrong.is_none() {
        v.wrong = all.iter().find(|u| u.0).map(|u| u.1.clone());
    }
    v.junk = all.iter().map(|u| u.1.clone()).collect();
}

/// Has the verdict rest on `all` that is said of how many arguments calls
/// pass.
fn cut(all: &[(bool, String)], v: &mut Verdict) {
    if all.is_empty() || v.wrong.is_some() {
        return;
    }
    v.sure = all.iter().all(|c| c.0) && (v.sure || v.trusts.is_empty());
    for (_, what) in all {
        if !v.trusts.contains(what) {
            v.trusts.push(what.clone());
        }
    }
}

/// Has the verdict rest on that the variables `all`, which not every way
/// sets, are only used where one has; and if something else that nothing set
/// got out in a run, as what is in an array, on that it doesn't matter.
fn unset(all: &BTreeSet<String>, v: &mut Verdict) {
    if v.wrong.is_none() && !v.unfilled.is_empty() {
        v.sure |= v.trusts.is_empty();
        let of = |at: &u32| format!("what the call at {at:#010x} is lent is filled there");
        v.trusts.extend(v.unfilled.keys().map(of));
    }
    if all.is_empty() && v.not_set.is_none() || v.wrong.is_some() {
        return;
    }
    v.sure = false;
    v.not_set.get_or_insert(0);
    let of = |o: &String| format!("{o} is set wherever it is used");
    v.trusts.extend(all.iter().map(of));
    if all.is_empty() {
        v.trusts
            .push("nothing goes by what was on the stack before".into());
    }
}

fn compared(
    (w, view): (&World, &View),
    base: &mut Mem,
    runs: usize,
    seed: u64,
    moved: bool,
    side: Side,
) -> Verdict {
    let mut with = |base: &mut Mem, trust: &BTreeSet<Trust>| {
        compare((w, view), base, (runs, seed), moved, trust, side)
    };
    let most = |base: &mut Mem| base.most = base.work.saturating_add(WORK);
    most(base);
    let strict = with(base, &BTreeSet::new());
    if strict.wrong.is_none() {
        return strict;
    }
    let all = &view.trust;
    let mut trust: BTreeSet<Trust> = all.keys().copied().collect();
    most(base);
    let mut v = with(base, &trust);
    if let Some(wrong) = &mut v.wrong {
        // Whoever said one of these wants to know that it may be why.
        let ours = all.values().filter(|t| t.ours);
        let ours: Vec<&str> = ours.map(|t| &*t.say).collect();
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
    v.trusts = trust.iter().map(|t| all[t].say.clone()).collect();
    v.sure = trust.iter().all(|t| all[t].sure);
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

/// The first instruction that accessed something off its alignment in run `t`
/// where the function takes it to be on it: where it doesn't, it has to do it
/// right ([`crate::value::Seen::odd`]).
fn off(c: &Checker, t: &Trace) -> Option<u32> {
    let mut all = t.off.iter();
    all.find(|at| !c.f.seen.odd.contains(at)).copied()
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
        if off(c, &a.0).is_none() || left == 0 {
            break a;
        }
        left -= 1;
        // By the code as decoded: the values may be what is wrong.
        match Path::of(c, c.raw, base, i).straight(i) {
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

/// Whether a run of the ARM code shows something to compare of what it got to
/// after so many calls: of one that was cut short, what is before its last.
fn shows((t, end): &Ran) -> impl Fn(&usize) -> bool + use<> {
    let (n, all) = (t.events.len(), end.is_some());
    move |calls| all || *calls < n
}

/// Where the code goes off its alignment after the call that the run `arm` of
/// it was cut short at, if not by its own doing, as far as was run: that call
/// and those after it give 0 and do nothing there, and others might have led
/// the code elsewhere.
fn off_later(c: &Checker, base: &mut Mem, i: &Input, arm: &Ran) -> Option<u32> {
    let on = Input {
        until: arm.0.events.len().checked_sub(1)?,
        calls: crate::inputs::CALLS,
        ..i.clone()
    };
    let later = c.arm(base, &on, None);
    base.reset();
    let at = off(c, &later.ok()?.0)?;
    let own = matches!(Path::of(c, c.raw, base, &on).straight(&on), Straight::Own);
    (!own).then_some(at)
}

/// Whether the ARM code itself goes on `i` to `a`, which is nowhere near its
/// frame: where the print goes there from a local too, what was made up for an
/// index is at fault.
fn far(c: &Checker, base: &mut Mem, i: &Input, a: u32) -> bool {
    if c.arm.near(a) {
        return false;
    }
    base.sought = Some(a);
    let ran = c.arm(base, i, None).is_ok();
    let found = base.sought.take().is_none();
    base.reset();
    ran && found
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
    base.astray = false;
    let ours = side(c, base, i);
    let astray = std::mem::take(&mut base.astray);
    base.reset();
    if let Err(Bad::Past(a)) = ours
        && far(c, base, i, a)
    {
        *v.skips.entry(OUTSIDE.into()).or_default() += 1;
        return Tried::Spent;
    }
    let wrong = match &ours {
        Ok(o) => c.differ(arm, o, false),
        Err(Bad::Misaligned(a)) => Some(format!("refers to {a:#x}, off its alignment")),
        Err(Bad::Past(a)) => Some(format!(
            "goes outside a local, to stack[{}]",
            a.wrapping_sub(c.sp()) as i32
        )),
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
        let at = off(c, &arm.0);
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
    v.astray += astray as usize;
    let new = v.note(arm);
    match arm.1 {
        Some(_) => v.runs += 1,
        None => v.parts += 1,
    }
    // The code itself says so, whatever our values do.
    let named = !c.v.not_set.is_empty() || !c.v.junk.is_empty();
    if !named && (arm.0.parted || c.leaks(arm)) && c.by_registers(base, i) {
        v.unnamed += 1;
    }
    if c.v.held && c.f.sig.gives.is_empty() && arm.0.left.is_some() {
        v.leaves += 1;
    }
    match c.v.not_set.is_empty() {
        true => crate::lent::look(c, base, i, arm, v, side),
        false if c.leaks(arm) => *v.not_set.get_or_insert(0) += 1,
        false => {}
    }
    Tried::Fine(new)
}

fn compare(
    (w, view): (&World, &View),
    base: &mut Mem,
    (runs, seed): (usize, u64),
    moved: bool,
    trust: &BTreeSet<Trust>,
    mut side: Side,
) -> Verdict {
    let f = &view.fun;
    let mut c = Checker::new(w, view, trust, Some(base));
    c.make.memory = moved;
    let mut v = Verdict {
        stretches: c.arm.parts.clone(),
        unreached: c.arm.parts.keys().copied().collect(),
        untaken: (c.arm.ways.iter())
            .flat_map(|(&at, to)| to.iter().map(move |&to| (at, to)))
            .collect(),
        ends: (f.live_blocks()).any(|b| matches!(f.blocks[b].term, Term::Ret(_))),
        ..Verdict::default()
    };
    let mut r = Rng(seed ^ f.key as u64);
    let typed = |n: usize| view.borne(n) || trust.contains(&Trust::Param(f.key & !1, n));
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
    v.spent = base.spent() || v.cut;
    let filled = std::mem::take(&mut v.filled);
    v.unfilled.retain(|at, by| *by || !filled.contains(at));
    v
}

/// Runs on inputs made for the code no run was in yet and the ways out of its
/// branches none took, and then for the conditions that only went one way, or
/// went it without showing which condition they are.
fn steer(
    c: &mut Checker,
    base: &mut Mem,
    mut far: Vec<Input>,
    r: &mut Rng,
    v: &mut Verdict,
    side: &mut Side,
) {
    let raw = c.raw;
    // First whatever a run went by is done with, then only what was compared.
    for (all, met, f) in [
        (false, false, c.f),
        (false, false, raw),
        (false, true, c.f),
        (true, false, c.f),
        (true, false, raw),
    ] {
        if all || !v.whole() {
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
                if left == 0 || base.spent() || !all && v.whole() {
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
                let new = v.lacks(&a);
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
        let some = |all: Vec<String>| match all.len().saturating_sub(LISTED) {
            0 => all.join(" "),
            more => format!("{} and {more} more", all[..LISTED].join(" ")),
        };
        let code = v.unreached.iter().map(|b| format!("{b:#010x}"));
        let ways = v.skipped().map(|(at, to)| match to {
            OUT => format!("{at:#010x}-out"),
            DONE => format!("{at:#010x}-done"),
            PASSED => format!("{at:#010x}-passed-over"),
            _ => format!("{at:#010x}-{to:#010x}"),
        });
        let (code, ways): (Vec<_>, Vec<_>) = (code.collect(), ways.collect());
        let at = if v.whole() { "" } else { " where it ran" };
        let mut s = format!("agrees{at}{if_}: {n} runs, ");
        s += &match code.len() {
            0 => "in all its code".into(),
            m => {
                let of = v.stretches.len();
                format!("none in {m} of its {of} stretches of code: {}", some(code))
            }
        };
        if !ways.is_empty() {
            let m = ways.len();
            s += &format!(
                "; none took {m} of the ways out of its branches: {}",
                some(ways)
            );
        }
        if v.runs == 0 && v.ends {
            s += "; no run got to its end";
        }
        if v.spent {
            s += "; stopped early, at the most work one function may be";
        }
        if v.astray > 0 {
            let n = v.astray;
            s += &format!("; in {n} of them an index goes out of the memory it goes into");
        }
        if v.blind > 0 {
            let n = v.blind;
            s += &format!("; {n} of its calls go through a pointer to where isn't known");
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
        if let Some(n) = v.not_set.filter(|n| *n > 0) {
            s += &format!(
                "; in {n} of them it stored, passed or gave back what was there before, where nothing had set it"
            );
        }
        if v.not_set.is_none() && v.carries > 0 {
            let n = v.carries;
            s += &format!("; carries {n} bytes nobody set, as the code does, and goes by none");
        }
        if !v.junk.is_empty() {
            s += &format!("; {}", v.junk.join("; "));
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

/// Memory that one function after another is checked in. Only a check fills
/// it, from the ROM alone, so there is nothing of it that a key could miss.
#[derive(Default)]
pub struct Room(Option<Mem>);

/// Checks one function, whatever those it calls are worth.
pub fn one(w: &World, v: &View, runs: usize, room: &mut Room) -> Said {
    if (room.0.as_ref()).is_some_and(|m| !std::ptr::eq(m.rom, w.rom)) {
        room.0 = None;
    }
    let m = room.0.get_or_insert_with(|| Mem::new(w.rom));
    m.begin();
    let v = match &v.tree {
        None => check((w, v), m, runs, 1, &mut |c, m, i| c.values(m, i)),
        Some(_) => check((w, v), m, runs, 1, &mut |c, m, i| c.tree(m, i)),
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
