// Condemned: the new lifter (crates/lifter) replaces this; issue #185 deletes it. Only fix bugs.
//! Stack frames and which of their slots escape (`native/frame-escape`;
//! `docs/native-port-design.md`, section 1).
//!
//! Per function, an abstract run of its IR from its entry, tracking which
//! values are the entry sp plus a constant (sp moves included: a push, a
//! `sub sp`), finds:
//!
//! - its **slots**: the byte ranges its sp-relative loads and stores reach,
//!   overlapping ranges merged (`ldm`/`stm` words are an access each);
//! - for each, whether its **address escapes**, and how ([`Kind`]): passed
//!   to a callee in a register or stack parameter; read by a callee as
//!   a stack argument; stored to memory (or to a slot that escapes
//!   itself); returned; used
//!   in arithmetic the run can't follow to a constant offset (an index
//!   into a local array: where it lands isn't known); or the frame's sp
//!   lost altogether.
//!
//! An address that escapes at offset `k` is the start of an object of
//! unknown size: the slot holding `k` escapes, and so does every slot above
//! it up to the first slot a prologue saved a register in (every store to
//! it a word holding r4-r11 or lr as they came) or the entry sp, whichever
//! comes first. Locals sit below the saved registers in every frame
//! compiled from C or Rust, so that is as far as the object can reach.
//! Where the names files place a C variable at `k` (`[locals]`, `slot =
//! s`; [`Frame::vars`], readable/stack-slot-locals), the object is that
//! variable and reaches its end, no further: C's pointer to `level`
//! (`SetMonData(mon, MON_DATA_LEVEL, &level)`) reaches `level` alone,
//! and the slots above stay locals. Not for an address a callee reaches
//! up from its stack arguments ([`Kind::Args`]), which C doesn't see.
//!
//! A callee may also reach up into its caller's frame from an address at
//! or above its own entry sp that escapes from it (a pointer to a stack
//! argument passed on): at a call to it, that address in the caller's
//! frame escapes too ([`Kind::Args`]), unless the frame is done with after
//! the call (the callee never returns, or it is a tail call), where the
//! lift writes the locals to the frame's bytes before it instead
//! ([`Frame::flush`]). For a call through a register, every function
//! whose address is a word of the ROM may be the callee unless a complete
//! set proves none reaches its caller's frame (frames_with_sets). A tail call made
//! with a local still at or above its sp hands the frame on: the locals go
//! to its bytes before it too, whatever the callee is known to read (one
//! in another context, a RAM copy, isn't known here). So does a call
//! whose return site is another function's entry, which the callee
//! returns into: a tail call after the call.
//!
//! The lift (`native/frame-locals`) prints the slots that don't escape, in
//! the function's own frame, as Rust locals ([`Frame::locals`]), and their
//! loads and stores as the locals'; the rest stay the frame's IWRAM bytes.
//! The report counts slots, escaping slots and locals, and the metrics the
//! sp-relative accesses left in memory: to slots that don't escape (none:
//! the bar is 0), to slots that do, and to the caller's frame.
//!
//! Two gaps, weighed by `native/frame-locals`: an escaping address makes
//! only the slots at and above it escape (a pointer into an object's
//! middle reaching below it, or a loop walking down from an end pointer,
//! isn't followed: walking down too would leave three times the accesses
//! in memory on the agb programs); and what a callee reaches up from is
//! followed one call deep (a tail call's callee's reach isn't the tail
//! caller's). `gbaa-lift --shadow-locals` checks a lift against both at
//! run time.
//!
//! A callee that only loads its stack arguments, called only directly,
//! takes each as a parameter ([`stack_params`], readable/lift-stack-args):
//! at a call to it, the slots its arguments lie in don't escape by
//! [`Kind::Args`], so they can be locals, whose values the call passes.
//! A frame address in such a value still escapes by [`Kind::Call`].
//!
//! Which escaping slots only lend their address to callees that borrow it
//! ([`lend`], `native/lift-stack-arrays`) uses each direct call's exact
//! frame addresses in r0-r3 ([`Frame::lends`]) and every other pass
//! ([`Frame::passed_else`]).
//!
//! The run is on [`FBlock`]s (a block's IR and what each exit does), so
//! the tests build them by hand; [`of_code`] builds them from a lifted
//! context's functions.

use crate::func::{Ctx, ExitInfo, Func, GBlock, Plan, exits, successors};
use crate::saves::{Sets, Summaries, Summary};
use analysis::ir::{BinOp, Exit, Inst, Op, ValueId};
use armv4t::sem::Width;
use std::collections::{BTreeMap, BTreeSet};

/// How a slot's address escapes, a bit each in [`Slot::escapes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// In a register a callee reads or a stack parameter it takes.
    Call = 1,
    /// Read by a callee as a stack argument: the slot is at or above sp at
    /// the call, within the bytes the callee reads above its entry sp.
    Args = 2,
    /// Stored to memory outside the frame, through an address the run
    /// can't place, or to a slot that escapes.
    Stored = 4,
    /// In a register on a return.
    Returned = 8,
    /// Used as an address after arithmetic the run can't follow to a
    /// constant offset.
    Arithmetic = 16,
    /// sp itself lost its offset (a mode change, a join of two different
    /// offsets, sp computed): no slot can be placed for certain.
    Lost = 32,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::Call,
        Kind::Args,
        Kind::Stored,
        Kind::Returned,
        Kind::Arithmetic,
        Kind::Lost,
    ];

    /// The report's words for it.
    pub fn what(self) -> &'static str {
        match self {
            Kind::Call => "passed to a callee",
            Kind::Args => "a callee's stack argument",
            Kind::Stored => "stored",
            Kind::Returned => "returned",
            Kind::Arithmetic => "arithmetic past the slot",
            Kind::Lost => "sp lost",
        }
    }
}

/// One slot: bytes `lo..hi` from the entry sp. A slot no access reaches,
/// only an escaping address (a local only a callee writes), is `lo..lo`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Slot {
    pub lo: i32,
    pub hi: i32,
    /// A prologue's: every store to it is a word holding r4-r11 or lr as
    /// they came.
    pub saved: bool,
    /// The [`Kind`]s it escapes by, a bit each; 0 if it doesn't.
    pub escapes: u8,
}

impl Slot {
    pub fn escapes(&self) -> bool {
        self.escapes != 0
    }

    fn holds(&self, k: i32) -> bool {
        (self.lo <= k && k < self.hi) || (self.lo == k && self.hi == k)
    }
}

/// Where one load or store reaches.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    /// The entry sp plus this, this many bytes.
    Exact(i32, u8),
    /// Somewhere from these offsets on, by arithmetic the run didn't
    /// follow.
    Through(BTreeSet<i32>),
    /// Not into the frame, as far as the run knows.
    Elsewhere,
}

/// One function's frame.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Frame {
    /// By offset.
    pub slots: Vec<Slot>,
    /// sp lost its offset somewhere: every slot escapes ([`Kind::Lost`]).
    pub lost: bool,
    /// The bytes it reads above its entry sp: its stack arguments.
    pub args: u32,
    /// Each load and store the run reached, by (block, inst index).
    pub places: BTreeMap<(u32, usize), Place>,
    /// The calls, by their exit's (block, inst index), before which the
    /// frame's locals go to its bytes: the callee may reach up into the
    /// frame from an address above its own sp (a pointer to a stack
    /// argument), and the frame is done with after it (the callee never
    /// returns, or it is a tail call); and every tail call made with a
    /// slot of the frame at or above its sp, which the callee runs on (a
    /// call returning into another function's entry is one, after it).
    pub flush: BTreeSet<(u32, usize)>,
    /// Its stack switches ([`switches`](Frame::switches)): the
    /// instructions that set sp to a value not made from the frame's.
    pub switches: BTreeSet<u32>,
    /// Its fresh stacks: the instructions that set sp, made from the
    /// frame's until then, to a constant (the SDK's `SoftReset`, `mov sp,
    /// r3` with r3 the stack's top, before a reset). Nothing on the old
    /// stack is reached after one in a function that never returns.
    pub fresh: BTreeSet<u32>,
    /// The exits, by their instruction's address, leaving the function
    /// (a call, a tail call, a BIOS call, a return) with sp a constant: a
    /// stack of its own, which the reset's crt0 sets each mode's sp to
    /// before it calls the game's main. What runs there doesn't run on
    /// the sp the function was entered with.
    pub apart: BTreeSet<u32>,
    /// The exact frame addresses each direct call passes in r0-r3, by its
    /// exit's (block, inst index): (register, offset). What the slots of
    /// `native/lift-stack-arrays` lend ([`lend`]).
    pub lends: BTreeMap<(u32, usize), BTreeSet<(u8, i32)>>,
    /// The frame addresses passed to callees any other way: made by
    /// arithmetic the run didn't follow, in r4-r11 or a stack parameter,
    /// to a pointer call, a tail call or a BIOS call. A slot one of
    /// these reaches isn't lent.
    pub passed_else: BTreeSet<i32>,
    /// Each call, by its exit's (block, inst index): its sp, if known,
    /// its callee, if known, and whether it is a tail call (or a fall, or
    /// a call returning into another function's entry).
    pub calls: BTreeMap<(u32, usize), Call>,
    /// A store reaches the caller's frame: bytes at or above the entry sp.
    pub writes_callers: bool,
    /// The C variables the names files place in the frame (`[locals]`,
    /// `slot = s`, of a type they size; readable/stack-slot-locals):
    /// bytes `lo..hi` from the entry sp. An address escaping inside one
    /// reaches no further than its end ([`Frame::object_end`]).
    pub vars: Vec<(i32, i32)>,
}

impl Frame {
    /// Where the object an address at `k` escaping points into ends, if a
    /// C variable of [`Frame::vars`] holds `k`: that variable's end (the
    /// largest, where scopes share the bytes). C reaches no further from a
    /// pointer to it, so the slots above stay the frame's own.
    pub fn object_end(&self, k: i32) -> Option<i32> {
        object_end(&self.vars, k)
    }

    /// Whether the access at inst `i` of block `b` reaches a slot that
    /// escapes: `None` if the run didn't reach it or it isn't into the
    /// frame.
    pub fn escapes_at(&self, b: u32, i: usize) -> Option<bool> {
        match self.places.get(&(b, i))? {
            Place::Exact(o, n) => Some(
                self.slots
                    .iter()
                    .filter(|s| s.lo < o + *n as i32 && *o < s.hi)
                    .any(Slot::escapes),
            ),
            Place::Through(_) => Some(true),
            Place::Elsewhere => None,
        }
    }

    pub fn escaping(&self) -> usize {
        self.slots.iter().filter(|s| s.escapes()).count()
    }

    /// Whether the access by inst `i` of block `b` is placed exactly
    /// below the entry sp: in the function's own frame, not its caller's
    /// (`native/lift-for-ram-bounds`).
    pub fn own_at(&self, b: u32, i: usize) -> bool {
        matches!(self.places.get(&(b, i)), Some(Place::Exact(o, n)) if o + i32::from(*n) <= 0)
    }

    /// The slot an access placed exactly reaches, with its offset and
    /// width.
    fn slot_at(&self, b: u32, i: usize) -> Option<(&Slot, i32, u8)> {
        match self.places.get(&(b, i))? {
            Place::Exact(o, n) => {
                let s = self.slots.iter().find(|s| s.lo <= *o && *o < s.hi)?;
                Some((s, *o, *n))
            }
            _ => None,
        }
    }

    /// The slots the lift prints as Rust locals (`native/frame-locals`):
    /// those that don't escape, lie below the entry sp (above it is the
    /// caller's frame: the stack arguments, a frame a fall shares), and
    /// that every access reaches at an offset its width divides (an
    /// unaligned one reaches the bytes the hardware's rounding picks);
    /// and the objects `lent` (bytes `lo..hi`, [`lend::Lends::objects`];
    /// `native/lift-lent-print`), each one local of bytes, whose address
    /// its callees borrow.
    pub fn locals(&self, lent: &[(i32, i32)]) -> Vec<Local> {
        let mut odd = BTreeSet::new();
        let mut words = BTreeSet::new();
        for p in self.places.values() {
            if let Place::Exact(o, n) = p {
                if o.rem_euclid(*n as i32) != 0 {
                    odd.insert(*o);
                }
                if *n != 4 {
                    words.insert(*o);
                }
            }
        }
        let mut v: Vec<Local> = self
            .slots
            .iter()
            .filter(|s| !s.escapes() && s.lo < s.hi && s.hi <= 0)
            // A slot inside a lent object is its (a typed one's bytes are
            // its variable's; native/lift-stack-typed-locals).
            .filter(|s| !lent.iter().any(|&(lo, hi)| lo <= s.lo && s.hi <= hi))
            .filter(|s| !odd.iter().any(|&o| s.lo <= o && o < s.hi))
            .map(|s| Local {
                lo: s.lo,
                len: (s.hi - s.lo) as u32,
                word: s.lo % 4 == 0
                    && s.hi - s.lo == 4
                    && !words.iter().any(|&o| s.lo <= o && o < s.hi),
                lent: false,
            })
            .collect();
        v.extend(lent.iter().map(|&(lo, hi)| Local {
            lo,
            len: (hi - lo) as u32,
            word: false,
            lent: true,
        }));
        v.sort_by_key(|l| l.lo);
        v
    }

    /// Where the access at inst `i` of block `b` lands in `locals` (this
    /// frame's [`Frame::locals`]): the local, the offset in it, and the
    /// access's width.
    pub fn local_at(&self, locals: &[Local], b: u32, i: usize) -> Option<(Local, u32, u8)> {
        let (s, o, n) = self.slot_at(b, i)?;
        let l = locals.iter().find(|l| l.holds(s.lo))?;
        (o + n as i32 <= l.lo + l.len as i32).then_some((*l, (o - l.lo) as u32, n))
    }

    /// Whether nothing of the frame is in memory (`native/lift-frame-gone`):
    /// sp keeps its offset, no slot escapes but into a lent object of
    /// `locals` (`native/lift-lent-print`), no call writes the locals to
    /// the frame's bytes, no stack switch or fresh stack, and every access
    /// into the frame lands in one of `locals` (this frame's
    /// [`Frame::locals`]) or in the caller's frame, whole at or above the
    /// entry sp ([`Frame::callers_only`]). Then the lift needs no sp of
    /// its own: it prints no sp arithmetic, reaches the caller's frame from
    /// its entry sp, and its callees run on that sp, below which it keeps
    /// nothing.
    pub fn in_locals(&self, locals: &[Local]) -> bool {
        !self.lost
            && self
                .slots
                .iter()
                .filter(|s| s.escapes())
                .all(|s| locals.iter().any(|l| l.lent && l.holds(s.lo)))
            && self.flush.is_empty()
            && self.switches.is_empty()
            && self.fresh.is_empty()
            && self.places.iter().all(|(&(b, i), p)| match p {
                Place::Elsewhere => true,
                Place::Exact(..) => {
                    self.local_at(locals, b, i).is_some() || self.callers_only(b, i).is_some()
                }
                Place::Through(_) => false,
            })
    }

    /// The offset from the entry sp of the access at inst `i` of block
    /// `b`, if it lands in a slot of the caller's frame, whole at or above
    /// the entry sp, that doesn't escape here (a stack argument).
    pub fn callers_only(&self, b: u32, i: usize) -> Option<i32> {
        let (s, o, _) = self.slot_at(b, i)?;
        (s.lo >= 0 && !s.escapes()).then_some(o)
    }

    /// Whether the access at inst `i` of block `b` is into a slot of the
    /// caller's frame that doesn't escape here: at or above the entry sp.
    pub fn in_callers(&self, b: u32, i: usize) -> bool {
        self.slot_at(b, i)
            .is_some_and(|(s, _, _)| !s.escapes() && s.hi > 0)
    }
}

/// A slot printed as a Rust local: bytes `lo..lo + len` from the entry sp,
/// a `u32` if it is one aligned word only ever accessed whole (`word`),
/// else bytes; or a lent object (`lent`, bytes), whose address callees
/// borrow as a `Lent` (`native/lift-lent-print`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Local {
    pub lo: i32,
    pub len: u32,
    pub word: bool,
    pub lent: bool,
}

impl Local {
    /// Whether frame offset `k` is in it.
    pub fn holds(&self, k: i32) -> bool {
        self.lo <= k && k < self.lo + self.len as i32
    }

    /// Its Rust name: `l<bytes below the entry sp>`.
    pub fn name(&self) -> String {
        format!("l{}", -self.lo)
    }
}

/// What an exit does, for the run.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Edge {
    /// Go on at these blocks of the function.
    Goto(Vec<u32>),
    /// Call `target` (`None`: through a register), then go on at `ret`.
    Call { target: Option<u32>, ret: u32 },
    /// Return to the caller.
    Return,
    /// Go on in another function (a tail call, a fall into its entry),
    /// which gets every register and the frame.
    Tail(Option<u32>),
    /// A jump by value: to these blocks of the function, or into another
    /// function ([`Edge::Tail`] with no target known).
    TailOr(Vec<u32>),
    /// A BIOS call, then go on at `next`.
    Swi(u32),
    /// Nothing the frame cares about follows (an undefined instruction,
    /// an exception return).
    Stop,
}

/// One block, for the run: its IR and what each exit does, by inst index.
#[derive(Clone, Debug)]
pub struct FBlock<'a> {
    pub insts: &'a [Inst],
    pub edges: BTreeMap<usize, Edge>,
}

/// What the run needs to know of the rest of the program.
pub trait Env {
    /// The registers (bit `n` for rN) a call to `target` reads, made by
    /// the instruction at `at`.
    fn params(&self, target: Option<u32>, at: u32) -> u16;

    /// Whether function `f`'s address may be taken: a call through a
    /// register may reach it. Every function, unless told otherwise.
    fn taken(&self, _f: u32) -> bool {
        true
    }

    /// Whether a call to `target` may return. Yes, unless told otherwise.
    fn returns(&self, _target: Option<u32>) -> bool {
        true
    }

    /// Function `f`'s C variables in its frame ([`Frame::vars`]). None,
    /// unless told otherwise.
    fn vars(&self, _f: u32) -> Vec<(i32, i32)> {
        Vec::new()
    }
}

/// Every register r0-r3, for a callee nothing is known of.
pub struct AllFour;

impl Env for AllFour {
    fn params(&self, _: Option<u32>, _: u32) -> u16 {
        0xf
    }
}

/// [`Frame::object_end`] over `vars`.
fn object_end(vars: &[(i32, i32)], k: i32) -> Option<i32> {
    vars.iter()
        .filter(|&&(lo, hi)| lo <= k && k < hi)
        .map(|&(_, hi)| hi)
        .max()
}

/// What a value is, in terms of the function's entry.
#[derive(Clone, Debug, PartialEq, Eq)]
enum V {
    /// The entry sp plus this.
    Sp(i32),
    Const(u32),
    /// Register `n` as it came (r4-r11, lr).
    Entry(u8),
    /// Made from the entry sp plus these offsets, by arithmetic the run
    /// doesn't follow.
    Taint(BTreeSet<i32>),
    Other,
}

impl V {
    fn bases(&self) -> BTreeSet<i32> {
        match self {
            V::Sp(k) => BTreeSet::from([*k]),
            V::Taint(s) => s.clone(),
            _ => BTreeSet::new(),
        }
    }

    fn tainted(bases: BTreeSet<i32>) -> V {
        if bases.is_empty() {
            V::Other
        } else {
            V::Taint(bases)
        }
    }

    fn join(&self, o: &V) -> V {
        if self == o {
            return self.clone();
        }
        let mut b = self.bases();
        b.extend(o.bases());
        V::tainted(b)
    }
}

fn bin(op: BinOp, a: &V, b: &V) -> V {
    use V::*;
    match (op, a, b) {
        (BinOp::Add, Sp(k), Const(c)) | (BinOp::Add, Const(c), Sp(k)) => {
            Sp(k.wrapping_add(*c as i32))
        }
        (BinOp::Sub, Sp(k), Const(c)) => Sp(k.wrapping_sub(*c as i32)),
        // The distance between two addresses in the frame is a number.
        (BinOp::Sub, Sp(a), Sp(b)) => Const(a.wrapping_sub(*b) as u32),
        (op, Const(a), Const(b)) => Const(match op {
            BinOp::Add => a.wrapping_add(*b),
            BinOp::Sub => a.wrapping_sub(*b),
            BinOp::And => a & b,
            BinOp::Or => a | b,
            BinOp::Xor => a ^ b,
            BinOp::Mul => a.wrapping_mul(*b),
        }),
        _ => {
            let mut s = a.bases();
            s.extend(b.bases());
            V::tainted(s)
        }
    }
}

fn width(w: Width) -> u8 {
    match w {
        Width::Byte => 1,
        Width::Half => 2,
        Width::Word => 4,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    regs: Vec<V>,
    /// Words in the frame, by offset: what the run knows they hold.
    words: BTreeMap<i32, V>,
}

impl State {
    fn entry() -> State {
        let mut regs = vec![V::Other; 16];
        for (i, r) in regs.iter_mut().enumerate() {
            if (4..=11).contains(&i) || i == 14 {
                *r = V::Entry(i as u8);
            }
        }
        regs[13] = V::Sp(0);
        State {
            regs,
            words: BTreeMap::new(),
        }
    }

    fn join(&self, o: &State) -> State {
        State {
            regs: self
                .regs
                .iter()
                .zip(&o.regs)
                .map(|(a, b)| a.join(b))
                .collect(),
            words: self
                .words
                .iter()
                .filter_map(|(k, v)| Some((*k, v.join(o.words.get(k)?))))
                .collect(),
        }
    }
}

/// One call: its sp (if known), its callee (if known), and whether it is
/// a tail call or a fall (or a call that returns into another function's
/// entry, which the frame is handed on to).
pub type Call = (Option<i32>, Option<u32>, bool);

/// What one function's run found, before the program's other functions
/// are known.
#[derive(Debug, Default)]
struct Raw {
    places: BTreeMap<(u32, usize), Place>,
    /// Addresses that escape, by offset.
    escapes: BTreeSet<(i32, Kind)>,
    /// Each call, by its exit's (block, inst index).
    calls: BTreeMap<(u32, usize), Call>,
    /// Instruction addresses for looking up complete indirect call sets.
    indirect: BTreeMap<(u32, usize), u32>,
    /// The frame addresses stored in each frame word.
    holds: BTreeMap<i32, BTreeSet<i32>>,
    /// Whether every store to a word is a saved register, by offset.
    saves: BTreeMap<i32, bool>,
    lost: bool,
    /// Stack switches, by instruction: sp, made from the frame's sp until
    /// then, set to a value made from no frame address (`mov sp, r2` with
    /// r2 a parameter, `ldr sp, [r3]` from a global). Not sp set after a
    /// mode change, another mode's: the `msr` is a hole of its own, but
    /// in the reset and the IRQ wrappers, which print it (`PsrFns`).
    switches: BTreeSet<u32>,
    /// Those whose value is a constant ([`Frame::fresh`]), apart.
    fresh: BTreeSet<u32>,
    /// [`Frame::apart`].
    apart: BTreeSet<u32>,
    /// [`Frame::lends`].
    lends: BTreeMap<(u32, usize), BTreeSet<(u8, i32)>>,
    /// [`Frame::passed_else`].
    passed_else: BTreeSet<i32>,
    /// [`Frame::writes_callers`].
    writes_up: bool,
}

struct Run<'a, 'e> {
    blocks: &'a BTreeMap<u32, FBlock<'a>>,
    /// Every function's entry.
    entries: &'a BTreeSet<u32>,
    env: &'e dyn Env,
    params: &'e StackParams,
    ins: BTreeMap<u32, State>,
    work: Vec<u32>,
    raw: Raw,
    /// The previous pass's `holds`: a load of a word whose contents the
    /// run lost yields any frame address ever stored there.
    held: BTreeMap<i32, BTreeSet<i32>>,
}

impl Run<'_, '_> {
    fn flow(&mut self, to: u32, s: &State) {
        if !self.blocks.contains_key(&to) {
            return;
        }
        let next = match self.ins.get(&to) {
            Some(old) => old.join(s),
            None => s.clone(),
        };
        if self.ins.get(&to) != Some(&next) {
            self.ins.insert(to, next);
            self.work.push(to);
        }
    }

    fn escape(&mut self, v: &V, k: Kind) {
        for b in v.bases() {
            self.raw.escapes.insert((b, k));
        }
    }

    /// A word load, including an outgoing stack parameter. If the paths
    /// disagree on whether the word was written, use all its known stores.
    fn word(&self, s: &State, o: i32) -> V {
        s.words
            .get(&o)
            .cloned()
            .unwrap_or_else(|| V::tainted(self.held.get(&o).cloned().unwrap_or_default()))
    }

    /// `lend`: the exit of a direct call, which may borrow an exact frame
    /// address in r0-r3 ([`Frame::lends`]).
    fn pass(&mut self, regs: u16, s: &State, k: Kind, lend: Option<(u32, usize)>) {
        for (r, v) in s.regs[..16].iter().enumerate() {
            if regs & 1 << r != 0 && r != 13 {
                self.escape(v, k);
                if k != Kind::Call {
                    continue;
                }
                match (lend, v) {
                    (Some(at), V::Sp(o)) if r < 4 => {
                        self.raw.lends.entry(at).or_default().insert((r as u8, *o));
                    }
                    _ => self.raw.passed_else.extend(v.bases()),
                }
            }
        }
    }

    fn sp(s: &State) -> Option<i32> {
        match s.regs[13] {
            V::Sp(k) => Some(k),
            _ => None,
        }
    }

    fn block(&mut self, key: u32) {
        let b = &self.blocks[&key];
        let mut s = self.ins[&key].clone();
        if !matches!(s.regs[13], V::Sp(_)) {
            self.raw.lost = true;
        }
        let mut vals: Vec<V> = vec![V::Other; b.insts.len()];
        // The instruction each value was made in.
        let mut born: Vec<u32> = vec![key & !1; b.insts.len()];
        let mut at = key & !1;
        for (i, inst) in b.insts.iter().enumerate() {
            born[i] = at;
            let val = |x: ValueId| vals[x.index()].clone();
            let guarded = inst.guard.is_some();
            let v = match inst.op {
                Op::Insn(a) => {
                    at = a;
                    born[i] = a;
                    V::Other
                }
                Op::Const(c) | Op::Pool(c) => V::Const(c),
                Op::Bit(x) => V::Const(x as u32),
                Op::GetReg(r) => s.regs[r.index()].clone(),
                Op::Bin(op, a, b) => bin(op, &val(a), &val(b)),
                // `sub sp, #4` is `sp + !4 + 1`.
                Op::Adc { a, b, c } => bin(BinOp::Add, &bin(BinOp::Add, &val(a), &val(b)), &val(c)),
                Op::Select { a, b, .. } => val(a).join(&val(b)),
                Op::Shift { v, amount, .. } => match val(amount) {
                    V::Const(0) => val(v),
                    _ => V::tainted(val(v).bases()),
                },
                Op::Not(a) if matches!(val(a), V::Const(_)) => match val(a) {
                    V::Const(c) => V::Const(!c),
                    _ => unreachable!(),
                },
                Op::Not(a) | Op::Sext { v: a, .. } | Op::Rrx { v: a, .. } => {
                    V::tainted(val(a).bases())
                }
                Op::MulLongLo { a, b, .. } | Op::MulLongHi { a, b, .. } => {
                    V::tainted(bin(BinOp::Mul, &val(a), &val(b)).bases())
                }
                Op::Load { width: w, addr } => {
                    let n = width(w);
                    match val(addr) {
                        V::Sp(o) => {
                            self.raw.places.insert((key, i), Place::Exact(o, n));
                            match n {
                                4 => self.word(&s, o),
                                _ => V::Other,
                            }
                        }
                        a @ V::Taint(_) => {
                            self.escape(&a, Kind::Arithmetic);
                            self.raw.places.insert((key, i), Place::Through(a.bases()));
                            V::Other
                        }
                        _ => {
                            self.raw.places.insert((key, i), Place::Elsewhere);
                            V::Other
                        }
                    }
                }
                Op::Store {
                    width: w,
                    addr,
                    value,
                } => {
                    let n = width(w);
                    let x = val(value);
                    match val(addr) {
                        V::Sp(o) => {
                            self.raw.places.insert((key, i), Place::Exact(o, n));
                            self.raw.writes_up |= o + n as i32 > 0;
                            let saved = n == 4 && matches!(x, V::Entry(_));
                            *self.raw.saves.entry(o).or_insert(true) &= saved;
                            let b = x.bases();
                            if !b.is_empty() {
                                self.raw.holds.entry(o).or_default().extend(b);
                            }
                            let old = s.words.get(&o).cloned();
                            s.words.retain(|&k, _| k + 4 <= o || o + n as i32 <= k);
                            let new = match (n, guarded, old) {
                                (4, false, _) => Some(x),
                                (4, true, Some(old)) => Some(old.join(&x)),
                                _ => None,
                            };
                            s.words.extend(new.map(|x| (o, x)));
                        }
                        a @ V::Taint(_) => {
                            self.escape(&a, Kind::Arithmetic);
                            self.escape(&x, Kind::Stored);
                            self.raw.places.insert((key, i), Place::Through(a.bases()));
                        }
                        _ => {
                            self.escape(&x, Kind::Stored);
                            self.raw.places.insert((key, i), Place::Elsewhere);
                        }
                    }
                    V::Other
                }
                Op::SetReg(r, id) => {
                    let r = r.index();
                    let x = val(id);
                    let framed = |v: &V| matches!(v, V::Sp(_)) || !v.bases().is_empty();
                    // Loaded through a frame address: a saved sp restored
                    // (APCS's `ldmdb r11, {r11, sp, lr}`), where the run
                    // lost what the word holds.
                    let root = origin(b.insts, id);
                    let restored = matches!(b.insts[root.index()].op,
                        Op::Load { addr, .. } if framed(&vals[addr.index()]));
                    if r == 13 && framed(&s.regs[13]) && !framed(&x) && !restored {
                        let set = match x {
                            V::Const(_) => &mut self.raw.fresh,
                            _ => &mut self.raw.switches,
                        };
                        set.insert(born[root.index()]);
                    }
                    s.regs[r] = if guarded { s.regs[r].join(&x) } else { x };
                    if r == 13 && !matches!(s.regs[13], V::Sp(_)) {
                        self.raw.lost = true;
                    }
                    V::Other
                }
                // A mode change banks sp: the frame is another one.
                Op::SetCpsr { .. } | Op::SetUserReg(..) => {
                    self.raw.lost = true;
                    s.regs[13] = V::Other;
                    V::Other
                }
                Op::Exit(_) => {
                    self.exit((key, i), at, &b.edges[&i], &s);
                    V::Other
                }
                _ => V::Other,
            };
            vals[i] = v;
        }
    }

    /// `addr`: the address of the instruction the exit belongs to.
    fn exit(&mut self, at: (u32, usize), addr: u32, e: &Edge, s: &State) {
        if matches!(s.regs[13], V::Const(_)) && !matches!(e, Edge::Goto(_)) {
            self.raw.apart.insert(addr);
        }
        match e {
            Edge::Goto(ks) => {
                for &k in ks {
                    self.flow(k, s);
                }
            }
            Edge::Call { target, ret } => {
                let lend = target.map(|_| at);
                self.pass(self.env.params(*target, addr) & 0x1fff, s, Kind::Call, lend);
                // The argument word can stay local, but a pointer it
                // passes must reach the same bytes the caller accesses.
                // Only r0-r3 can be proven borrowers by `lend`.
                if let Some(sp) = Run::sp(s)
                    && let Some(ps) = target.and_then(|t| self.params.get(&t))
                {
                    for &(lo, n) in ps {
                        if n == 4 {
                            let v = self.word(s, sp + lo);
                            self.escape(&v, Kind::Call);
                            self.raw.passed_else.extend(v.bases());
                        }
                    }
                }
                // A return site that is no block of this function, where
                // the callee returns: another function's entry, which the
                // call returns into, as a tail call after it (the lift's
                // `call_then`): it runs on in the frame (agbcc's shared
                // epilogue pops it; native/entry-jump-test-program).
                let into = !self.blocks.contains_key(ret)
                    && self.entries.contains(ret)
                    && self.env.returns(*target);
                self.raw.calls.insert(at, (Run::sp(s), *target, into));
                if target.is_none() && !into {
                    self.raw.indirect.insert(at, addr);
                }
                let mut after = s.clone();
                for r in [0, 1, 2, 3, 12, 14] {
                    after.regs[r] = V::Other;
                }
                // The callee's frame was below sp.
                match Run::sp(s) {
                    Some(sp) => after.words.retain(|&k, _| k >= sp),
                    None => after.words.clear(),
                }
                if into {
                    self.pass(0x5fff, &after, Kind::Call, None);
                }
                self.flow(*ret, &after);
            }
            Edge::Return => self.pass(0xf, s, Kind::Returned, None),
            Edge::Tail(t) => {
                self.pass(0x5fff, s, Kind::Call, None);
                self.raw.calls.insert(at, (Run::sp(s), *t, true));
            }
            Edge::TailOr(ks) => {
                self.exit(at, addr, &Edge::Tail(None), s);
                self.exit(at, addr, &Edge::Goto(ks.clone()), s);
            }
            Edge::Swi(next) => {
                self.pass(0xf, s, Kind::Call, None);
                let mut after = s.clone();
                for r in &mut after.regs[..4] {
                    *r = V::Other;
                }
                self.flow(*next, &after);
            }
            Edge::Stop => {}
        }
    }
}

/// The value a new sp `x` is made from: past adds and subtracts of
/// constants (a `pop` after `mov sp, r2`, which the IR folds into one
/// write of sp), its base, made at the `mov` or the `ldr sp`.
fn origin(insts: &[Inst], mut x: ValueId) -> ValueId {
    let konst = |v: ValueId| matches!(insts[v.index()].op, Op::Const(_) | Op::Pool(_));
    loop {
        match insts[x.index()].op {
            Op::Bin(BinOp::Add | BinOp::Sub, a, c) if konst(c) => x = a,
            Op::Bin(BinOp::Add, c, a) if konst(c) => x = a,
            Op::Adc { a, b, c } if konst(b) && konst(c) => x = a,
            _ => return x,
        }
    }
}

/// One function's run, from `entry` over `blocks`; `entries`, every
/// function's.
fn run(
    entry: u32,
    blocks: &BTreeMap<u32, FBlock>,
    entries: &BTreeSet<u32>,
    env: &dyn Env,
    params: &StackParams,
) -> Raw {
    let mut held = BTreeMap::new();
    let (mut switches, mut fresh) = (BTreeSet::new(), BTreeSet::new());
    // Each pass's `holds` only grows, and feeds the next: rerun until it
    // stops.
    for _ in 0..8 {
        let mut r = Run {
            blocks,
            entries,
            env,
            params,
            ins: BTreeMap::new(),
            work: Vec::new(),
            raw: Raw::default(),
            held,
        };
        if blocks.contains_key(&entry) {
            r.ins.insert(entry, State::entry());
            r.work.push(entry);
        }
        let mut steps = 0;
        while let Some(k) = r.work.pop() {
            steps += 1;
            if steps > 64 * blocks.len() + 64 {
                r.raw.lost = true;
                break;
            }
            r.block(k);
        }
        if r.raw.holds == r.held {
            return r.raw;
        }
        held = std::mem::take(&mut r.raw.holds);
        switches = std::mem::take(&mut r.raw.switches);
        fresh = std::mem::take(&mut r.raw.fresh);
    }
    Raw {
        lost: true,
        holds: held,
        switches,
        fresh,
        ..Raw::default()
    }
}

impl Raw {
    /// The bytes read above the entry sp.
    fn args(&self) -> u32 {
        self.places
            .values()
            .filter_map(|p| match p {
                Place::Exact(o, n) if *o >= 0 => Some((o + *n as i32) as u32),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }

    /// The lowest offset at or above the entry sp whose address escapes
    /// or that an access reaches by arithmetic the run didn't follow: from
    /// there the function may reach up into its caller's frame, by an
    /// amount nobody knows (`va_list`, a pointer to a stack argument).
    fn reaches_up(&self) -> Option<i32> {
        let through = self.places.values().flat_map(|p| match p {
            Place::Through(b) => b.iter().copied().collect(),
            _ => Vec::new(),
        });
        self.escapes
            .iter()
            .map(|&(k, _)| k)
            .chain(through)
            .filter(|&k| k >= 0)
            .min()
    }
}

/// What a callee reads of its caller's frame: its exact stack-argument
/// bytes, and the offset above its sp from which it may reach further up
/// ([`Raw::reaches_up`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Reads {
    args: u32,
    up: Option<i32>,
}

impl Reads {
    fn of(raw: &Raw) -> Reads {
        Reads {
            args: raw.args(),
            up: raw.reaches_up(),
        }
    }

    /// What a callee not known reads: the most any function in `all`
    /// reads exactly, and the lowest any whose address `taken` reaches up
    /// from. (The exact bytes stay the most of every function, as
    /// `native/frame-escape` measured them.)
    fn most(all: &BTreeMap<u32, Reads>, taken: impl Fn(u32) -> bool) -> Reads {
        Reads {
            args: all.values().map(|r| r.args).max().unwrap_or(0),
            up: all
                .iter()
                .filter(|(f, _)| taken(**f))
                .filter_map(|(_, r)| r.up)
                .min(),
        }
    }
}

/// The frames of a program's functions, from their runs: `reads` gives
/// what each callee reads of its caller's frame (what any function does,
/// for a callee not known).
fn resolve(
    raw: Raw,
    reads: &dyn Fn(Option<u32>, Option<u32>) -> Reads,
    env: &dyn Env,
    params: &StackParams,
    vars: Vec<(i32, i32)>,
) -> Frame {
    // The slots: accessed ranges, overlaps merged.
    let mut ranges: Vec<(i32, i32)> = raw
        .places
        .values()
        .filter_map(|p| match p {
            Place::Exact(o, n) => Some((*o, o + *n as i32)),
            _ => None,
        })
        .collect();
    ranges.sort_unstable();
    let mut slots: Vec<Slot> = Vec::new();
    for (lo, hi) in ranges {
        match slots.last_mut() {
            Some(s) if lo < s.hi => s.hi = s.hi.max(hi),
            _ => slots.push(Slot {
                lo,
                hi,
                saved: false,
                escapes: 0,
            }),
        }
    }
    // An escaping address no access reaches is a slot of its own.
    let unplaced = |slots: &mut Vec<Slot>, b: i32| {
        if !slots.iter().any(|s| s.holds(b)) {
            let at = slots.partition_point(|s| s.lo < b);
            slots.insert(
                at,
                Slot {
                    lo: b,
                    hi: b,
                    saved: false,
                    escapes: 0,
                },
            );
        }
    };
    let mut points: BTreeSet<(i32, Kind)> = raw.escapes.clone();
    for (b, _) in &points {
        unplaced(&mut slots, *b);
    }
    // Held addresses too, as they may escape below.
    for &h in raw.holds.values().flatten() {
        unplaced(&mut slots, h);
    }
    for s in &mut slots {
        let words: Vec<bool> = raw
            .saves
            .range(s.lo..s.hi.max(s.lo + 1))
            .map(|(_, &v)| v)
            .collect();
        s.saved = s.hi - s.lo == 4 && words == [true];
    }
    // Stack arguments: what each callee reads above its sp. One that may
    // reach further up is an escaping address there, an object of unknown
    // size like any other; unless the frame is done with after the call
    // (a callee that never returns, a tail call): then the lift writes its
    // locals to the frame's bytes before it ([`Frame::flush`]).
    let mut ups = Vec::new();
    let mut flush = BTreeSet::new();
    for (&at, &(sp, callee, tail)) in &raw.calls {
        // A callee taking its stack arguments as parameters
        // ([`stack_params`]), each wholly in one slot here: the call
        // passes the slots' values, their addresses don't escape.
        let passed = |sp: i32| {
            let ps = callee.and_then(|c| params.get(&c))?;
            ps.iter()
                .all(|&(lo, n)| {
                    let (a, b) = (sp + lo, sp + lo + i32::from(n));
                    slots.iter().any(|s| s.lo <= a && b <= s.hi)
                })
                .then_some(())
        };
        if let Some(sp) = sp
            && (tail || passed(sp).is_none())
        {
            let r = reads(callee, raw.indirect.get(&at).copied());
            let n = r.args as i32;
            for s in &mut slots {
                if s.lo < sp + n && sp < s.hi.max(s.lo + 1) {
                    s.escapes |= Kind::Args as u8;
                }
            }
            if let Some(k) = r.up {
                if tail || !env.returns(callee) {
                    flush.insert(at);
                } else {
                    ups.push(sp + k);
                }
            }
        }
        // A tail call made with the frame still live (a slot of its own
        // at or above its sp, or sp unknown) hands the frame to its
        // callee, which may read it, or pop it, past what `reads` knows (a
        // callee in another context: m4a's SoundMain jumps into its IWRAM
        // mixer with the SoundInfo at its sp + 24): the locals go to the
        // frame's bytes first. The frame is done with after it.
        if tail && sp.is_none_or(|sp| slots.iter().any(|s| s.lo < 0 && s.hi.max(s.lo + 1) > sp)) {
            flush.insert(at);
        }
    }
    for &b in &ups {
        unplaced(&mut slots, b);
        points.insert((b, Kind::Args));
    }
    // What the stack-argument slots hold escapes too (`f(1, 2, 3, 4, &x)`).
    for s in slots.iter().filter(|s| s.escapes()) {
        for (_, held) in raw.holds.range(s.lo..s.hi.max(s.lo + 1)) {
            points.extend(held.iter().map(|&h| (h, Kind::Stored)));
        }
    }
    // Each escaping address and what it reaches, then what escaping slots
    // hold, until nothing new escapes.
    let mut done = BTreeSet::new();
    while let Some(&p) = points.iter().find(|p| !done.contains(*p)) {
        done.insert(p);
        let (b, k) = p;
        let Some(first) = slots.iter().position(|s| s.holds(b)) else {
            continue;
        };
        // A C variable holding `b` bounds the object; not for a callee
        // reaching up from its stack arguments, which C doesn't see.
        let end = match k {
            Kind::Args => None,
            _ => object_end(&vars, b),
        };
        for (j, s) in slots.iter_mut().enumerate().skip(first) {
            if j > first && (s.saved || (b < 0 && s.lo >= 0) || end.is_some_and(|e| s.lo >= e)) {
                break;
            }
            s.escapes |= k as u8;
        }
        for s in slots.iter().filter(|s| s.escapes()) {
            for (_, held) in raw.holds.range(s.lo..s.hi.max(s.lo + 1)) {
                for &h in held {
                    points.insert((h, Kind::Stored));
                }
            }
        }
    }
    if raw.lost {
        for s in &mut slots {
            s.escapes |= Kind::Lost as u8;
        }
    }
    Frame {
        args: raw.args(),
        calls: raw.calls,
        writes_callers: raw.writes_up,
        slots,
        lost: raw.lost,
        places: raw.places,
        flush,
        switches: raw.switches,
        fresh: raw.fresh,
        apart: raw.apart,
        lends: raw.lends,
        passed_else: raw.passed_else,
        vars,
    }
}

/// The frames of the functions in `funcs`, each run over the blocks
/// `blocks(f)` gives from its entry.
pub fn frames<'a>(
    funcs: &[(u32, BTreeMap<u32, FBlock<'a>>)],
    env: &dyn Env,
) -> BTreeMap<u32, Frame> {
    frames_with(funcs, env, &StackParams::new())
}

/// [`frames`], where the callees of `params` take their stack arguments
/// as parameters ([`stack_params`]).
pub fn frames_with<'a>(
    funcs: &[(u32, BTreeMap<u32, FBlock<'a>>)],
    env: &dyn Env,
    params: &StackParams,
) -> BTreeMap<u32, Frame> {
    frames_with_sets(funcs, env, params, &Sets::new(), &BTreeSet::new())
}

fn frames_with_sets(
    funcs: &[(u32, BTreeMap<u32, FBlock>)],
    env: &dyn Env,
    params: &StackParams,
    sets: &Sets,
    replaced: &BTreeSet<u32>,
) -> BTreeMap<u32, Frame> {
    let entries: BTreeSet<u32> = funcs.iter().map(|(e, _)| *e).collect();
    let raws: Vec<(u32, Raw)> = funcs
        .iter()
        .map(|(e, bs)| (*e, run(*e, bs, &entries, env, params)))
        .collect();
    let by: BTreeMap<u32, Reads> = raws.iter().map(|(e, r)| (*e, Reads::of(r))).collect();
    let most = Reads::most(&by, |f| env.taken(f));
    // A closed call to leaves that never reach their caller's stack
    // cannot observe a save through sp. Extend this bottom up to direct
    // calls made at or below entry sp with the same property. A shared
    // epilogue, missing body, lost offset or open call stops the proof.
    // Register arguments still escape independently in Run::pass. IRQs
    // nest below the banked sp and exact_sp still controls its value.
    let mut private = BTreeSet::new();
    if !sets.is_empty() {
        loop {
            let before = private.len();
            for ((e, r), (_, blocks)) in raws.iter().zip(funcs) {
                if blocks.contains_key(e)
                    && !replaced.contains(e)
                    && !r.lost
                    && r.switches.is_empty()
                    && r.fresh.is_empty()
                    // Even a negative base could be indexed into the
                    // caller. Require exact accesses wholly below entry
                    // sp and no escaped frame addresses.
                    && r.escapes.is_empty()
                    && r.places.values().all(|p| match p {
                        Place::Exact(o, n) => *o <= -(*n as i32),
                        Place::Through(_) => false,
                        Place::Elsewhere => true,
                    })
                    && r.calls.values().all(|&(sp, target, tail)| {
                        !tail
                            && sp.is_some_and(|o| o <= 0)
                            && target.is_some_and(|t| private.contains(&t))
                    })
                {
                    private.insert(*e);
                }
            }
            if private.len() == before {
                break;
            }
        }
    }
    let reads = |c: Option<u32>, site: Option<u32>| {
        if let Some(ts) = site.and_then(|a| sets.get(&a))
            && !ts.is_empty()
            && ts.is_subset(&private)
        {
            return Reads::default();
        }
        c.and_then(|c| by.get(&c).copied()).unwrap_or(most)
    };
    raws.into_iter()
        .map(|(e, r)| (e, resolve(r, &reads, env, params, env.vars(e))))
        .collect()
}

/// The parameters from the summaries: a callee's, where its summary has
/// no hole; all four otherwise. A function's address is taken if it is a
/// word of the context's bytes: a literal pool, a table in ROM. (Not any
/// constant of the IR: a call's target and its return address are
/// constants too.)
pub struct FromSummaries<'a> {
    pub sums: &'a Summaries,
    pub taken: BTreeSet<u32>,
    /// The indirect calls a holes file's `[[takes]]` names, by address.
    pub named: &'a BTreeSet<u32>,
    /// Each function's C variables in its frame.
    pub vars: &'a Vars,
}

impl Env for FromSummaries<'_> {
    fn params(&self, target: Option<u32>, at: u32) -> u16 {
        // And what a callee takes of r4-r11 (`Summary::takes`): the lift
        // passes it the caller's; and at a pointer call the holes file
        // names, all of r4-r11 (to whichever callees it names).
        let takes = |s: &Summary| (s.may_take() as u16) << 4;
        match target.and_then(|t| self.sums.get(t)) {
            None if self.named.contains(&at) => 0xfff,
            Some(s) => {
                let regs = if s.holes.is_empty() {
                    s.params as u16
                } else {
                    0xf | takes(s)
                };
                // FnPrinter::call also passes ip to direct readers. A
                // wrapper can hand its entry sp to one through r12.
                regs | (u16::from(s.ip.is_some()) << 12)
            }
            None => 0xf,
        }
    }

    fn taken(&self, f: u32) -> bool {
        self.taken.contains(&f)
    }

    fn returns(&self, target: Option<u32>) -> bool {
        target
            .and_then(|t| self.sums.get(t))
            .is_none_or(|s| s.returns)
    }

    fn vars(&self, f: u32) -> Vec<(i32, i32)> {
        self.vars.get(&f).cloned().unwrap_or_default()
    }
}

/// Each place in `bytes` that holds the address of a function of `all`,
/// with the address. Any byte offset counts: a script's bytecode packs
/// its pointers unaligned, and its reader puts them together byte by byte.
/// Off a word only a ROM address counts, as in discovery's scan, and not
/// ROM's first: a low RAM address (`0x0300_0094`) or the entry's is mostly
/// zeroes before a small byte, which any data has.
pub(super) fn pointers<'a>(
    all: &'a BTreeSet<u32>,
    bytes: &'a [u8],
) -> impl Iterator<Item = (usize, u32)> + 'a {
    // Most windows fail on the top byte alone.
    let mut tops = [false; 256];
    for k in all {
        tops[(k >> 24) as usize] = true;
    }
    bytes
        .windows(4)
        .enumerate()
        .filter(move |(_, w)| tops[w[3] as usize])
        .map(|(o, w)| (o, u32::from_le_bytes(w.try_into().unwrap())))
        .filter(|(o, w)| o % 4 == 0 || *w > 0x0800_0000)
        .filter(|(_, w)| all.contains(w))
}

/// The functions of `all` whose address `bytes` holds ([`pointers`]).
pub(super) fn taken(all: &BTreeSet<u32>, bytes: &[u8]) -> BTreeSet<u32> {
    pointers(all, bytes).map(|(_, k)| k).collect()
}

/// What exit `x` of block `gb` of `f` does, as the lifter prints it: a
/// jump to a block that isn't the function's own goes into another
/// function ([`Edge::Tail`]). `all`: every function's entry.
pub fn edge(ctx: &Ctx, f: &Func, all: &BTreeSet<u32>, gb: &GBlock, x: &ExitInfo) -> Edge {
    let e = match gb.block.insts[x.index].op {
        Op::Exit(e) => e,
        _ => unreachable!("an exit's inst is an exit"),
    };
    let to = |k: u32| {
        if f.blocks.contains_key(&k) {
            Edge::Goto(vec![k])
        } else {
            Edge::Tail(Some(k))
        }
    };
    match x.plan {
        Plan::Static(k) | Plan::Rekey(k) => to(k),
        Plan::Call { target, ret } => Edge::Call {
            target: Some(target),
            ret,
        },
        Plan::CallVia { ret, .. } => Edge::Call { target: None, ret },
        Plan::Dynamic {
            ret: Some(ret),
            target,
            ..
        } => Edge::Call {
            target: target.filter(|t| all.contains(t)),
            ret,
        },
        Plan::Dynamic { .. } if matches!(e, Exit::ExceptionReturn(_)) => Edge::Stop,
        Plan::Dynamic {
            target: None,
            local: false,
            ..
        } => Edge::Return,
        Plan::Dynamic { .. } => {
            let mut own = Vec::new();
            let mut other = false;
            for k in successors(ctx, x) {
                if f.blocks.contains_key(&k) {
                    own.push(k);
                } else {
                    other = true;
                }
            }
            if other {
                Edge::TailOr(own)
            } else {
                Edge::Goto(own)
            }
        }
        Plan::Swi { next } => Edge::Swi(next),
        Plan::Undefined { .. } | Plan::Unwind => Edge::Stop,
    }
}

/// Function `f`'s blocks for the run, each exit's edge as the lifter
/// prints it ([`edge`]). `all`: every function's entry.
pub fn fblocks<'a>(ctx: &Ctx, f: &'a Func, all: &BTreeSet<u32>) -> BTreeMap<u32, FBlock<'a>> {
    f.blocks
        .iter()
        .map(|(&k, gb)| {
            let edges = exits(ctx, gb)
                .iter()
                .map(|x| (x.index, edge(ctx, f, all, gb, x)))
                .collect();
            (
                k,
                FBlock {
                    insts: &gb.block.insts,
                    edges,
                },
            )
        })
        .collect()
}

/// The frames of one lifted context's functions, as the lifter prints
/// them ([`edge`]). `named`: the indirect calls a holes file's
/// `[[takes]]` names, by address.
pub fn of_code(
    ctx: &Ctx,
    funcs: &[Func],
    sums: &Summaries,
    named: &BTreeSet<u32>,
    vars: &Vars,
) -> BTreeMap<u32, Frame> {
    of_code_with(ctx, funcs, sums, named, &StackParams::new(), vars, None)
}

/// [`of_code`], where the callees of `params` take their stack arguments
/// as parameters ([`stack_params`]).
pub fn of_code_with(
    ctx: &Ctx,
    funcs: &[Func],
    sums: &Summaries,
    named: &BTreeSet<u32>,
    params: &StackParams,
    vars: &Vars,
    indirect: Option<(&Sets, &BTreeSet<u32>)>,
) -> BTreeMap<u32, Frame> {
    let all: BTreeSet<u32> = funcs.iter().map(|f| f.entry).collect();
    let fs: Vec<(u32, BTreeMap<u32, FBlock>)> = funcs
        .iter()
        .map(|f| (f.entry, fblocks(ctx, f, &all)))
        .collect();
    let env = FromSummaries {
        sums,
        taken: taken(&all, ctx.rom),
        named,
        vars,
    };
    match indirect {
        Some((sets, replaced)) => frames_with_sets(&fs, &env, params, sets, replaced),
        None => frames_with(&fs, &env, params),
    }
}

/// Each function's C variables in its frame ([`Frame::vars`]), by its
/// entry: bytes `lo..hi` from the entry sp.
pub type Vars = BTreeMap<u32, Vec<(i32, i32)>>;

/// The [`Vars`] of `funcs` the names files give (`maps`): each
/// `[locals]` variable with a stack slot (`slot = s`, from sp after the
/// prologue, [`crate::dwarf::prologue_sp`]) and a C type they size.
pub fn vars_of(funcs: &[Func], maps: Option<&super::fields::Maps>) -> Vars {
    let Some(maps) = maps else {
        return Vars::new();
    };
    let mut out = Vars::new();
    for f in funcs {
        let Some(vs) = maps.locals.get(&f.entry) else {
            continue;
        };
        let Some(base) = f
            .blocks
            .get(&f.entry)
            .and_then(|b| crate::dwarf::prologue_sp(&b.block.insts))
        else {
            continue;
        };
        let mut v: Vec<(i32, i32)> = vs
            .iter()
            .filter_map(|v| {
                let crate::names::Home::Slot(s) = v.home else {
                    return None;
                };
                let ty = maps.types.of_c(v.ty.as_deref()?)?;
                let n = i32::try_from(maps.types.size(&ty))
                    .ok()
                    .filter(|&n| n > 0)?;
                Some((base + s, base + s + n))
            })
            .collect();
        v.sort_unstable();
        v.dedup();
        if !v.is_empty() {
            out.insert(f.entry, v);
        }
    }
    out
}

/// The stack arguments each callee takes as parameters
/// (readable/lift-stack-args), by its entry: each a slot of its caller's
/// frame, (offset from its entry sp, bytes), the lift passing its value
/// as a `u32` (`saN`) where it passed the frame's bytes.
pub type StackParams = BTreeMap<u32, Vec<(i32, u8)>>;

/// The functions of one context, with their `frames`, that take their
/// stack arguments as parameters ([`StackParams`]): each `ok` gives (the
/// printer can pass them), whose address isn't a word of the context's
/// bytes (only direct calls reach it), every call to which is a direct
/// call that returns to it with sp known (no tail call, no fall: they
/// hand on a frame whose bytes the lift doesn't hold), and that only
/// loads from its caller's frame: no store there, sp never lost, each
/// slot at or above its entry sp one of 1, 2 or 4 bytes at an offset
/// they divide, that doesn't escape (no address of it passed on, no
/// callee reaching up into it), each access within it at an offset its
/// width divides. Its callers' slots there then count as locals
/// ([`Frame::in_locals`]); its loads read the parameters.
/// `bytes`: the context's (a function whose address they hold is taken).
pub fn stack_params(
    bytes: &[u8],
    frames: &BTreeMap<u32, Frame>,
    ok: impl Fn(u32) -> bool,
) -> StackParams {
    let all: BTreeSet<u32> = frames.keys().copied().collect();
    let taken = taken(&all, bytes);
    let mut bad: BTreeSet<u32> = taken;
    for fr in frames.values() {
        for &(sp, callee, tail) in fr.calls.values() {
            if let Some(c) = callee
                && (tail || sp.is_none() || fr.lost)
            {
                bad.insert(c);
            }
        }
    }
    let mut out = StackParams::new();
    for (&k, fr) in frames {
        if bad.contains(&k) || fr.lost || fr.writes_callers || !ok(k) {
            continue;
        }
        let up: Vec<&Slot> = fr.slots.iter().filter(|s| s.hi > 0 || s.lo >= 0).collect();
        let slots_ok = up.iter().all(|s| {
            let n = s.hi - s.lo;
            s.lo >= 0 && !s.escapes() && matches!(n, 1 | 2 | 4) && s.lo % n == 0
        });
        let places_ok = fr.places.values().all(|p| match p {
            Place::Exact(o, n) => *o < 0 || o % i32::from(*n) == 0,
            Place::Through(b) => b.iter().all(|&b| b < 0),
            Place::Elsewhere => true,
        });
        if up.is_empty() || !slots_ok || !places_ok {
            continue;
        }
        out.insert(k, up.iter().map(|s| (s.lo, (s.hi - s.lo) as u8)).collect());
    }
    out
}

impl Frame {
    /// The stack parameter (`params`, this function's [`StackParams`])
    /// the load at inst `i` of block `b` reads: its offset, and the
    /// load's byte in it and width.
    pub fn stack_param_at(&self, params: &[(i32, u8)], b: u32, i: usize) -> Option<(i32, u8, u8)> {
        match self.places.get(&(b, i))? {
            Place::Exact(o, n) => params
                .iter()
                .find(|&&(lo, len)| lo <= *o && o + i32::from(*n) <= lo + i32::from(len))
                .map(|&(lo, _)| (lo, (o - lo) as u8, *n)),
            _ => None,
        }
    }
}

pub mod lend;
mod stores;
pub use stores::{SP, StoreFn, stores};

#[cfg(test)]
mod tests;
