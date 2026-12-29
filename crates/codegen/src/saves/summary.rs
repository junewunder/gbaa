//! Per-function summaries (`docs/native-port-design.md` section 5,
//! "Registers"; `docs/research/registers-and-types.md`, "Van Emmerik's
//! preservation analysis"): which of r0–r3 a function reads on entry (its
//! parameters), which registers it leaves defined on every return that a
//! caller reads (its results), and whether r4–r11 and sp come back as they
//! came (the callee-save proof, [`super::prove`]).
//!
//! The summary's run is the proof's abstract run with one more fact per
//! register r0–r3 and r12: where its value came from ([`Org`]). The entry
//! value, a write of the function's own, a value a BIOS call or an
//! indirect call clobbered, or the value a direct call left there (by call
//! site). A read of a register that may still hold its entry value makes
//! it a parameter; a call reads its callee's parameters there. What the
//! proof fails on is a hole in the summary instead ([`Summary::holes`]),
//! and the run goes on where it can.
//!
//! Summaries are a least fixed point over the call graph (Van Emmerik's
//! premises for recursion): every function starts reading nothing and
//! never returning, and each is run again when a callee's summary grows.
//! An unknown callee (an indirect call) reads r0–r3 and returns a value in
//! r0, clobbering r1–r3 and r12; a BIOS call reads and writes what GBATEK
//! says it does. An indirect call whose callee set is known complete
//! ([`summarize_sets`]; the lifter's `native::fnref`) reads the union of
//! its callees' parameters and leaves what any of them may leave, like a
//! direct call to each (decision "Indirect calls pass r0-r3 until their
//! callee sets are known").
//!
//! [`compare`] checks summaries against DWARF prototypes ([`proto_regs`]):
//! the gate the stage-A lifter's parameter lists and return values rest
//! on.

use super::{State, V, Walk, prove, walk, width_mask};
use crate::func::{Ctx, Func};
use crate::names::SourceMap;
use analysis::ir::{Inst, Op};
use armv4t::decode::{BlockMode, Cond, Instr, Reg as DReg};
use armv4t::sem::Width;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// The registers a summary tracks, by slot: r0–r3 and r12.
const SLOTS: [u8; 5] = [0, 1, 2, 3, 12];

fn slot(r: usize) -> Option<usize> {
    match r {
        0..=3 => Some(r),
        12 => Some(4),
        _ => None,
    }
}

/// Where a register's value may have come from, in a summary's run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Org {
    /// Its value at the function's entry.
    entry: bool,
    /// A write of the function's own.
    own: bool,
    /// A BIOS call or an indirect call that doesn't define it.
    clob: bool,
    /// The direct calls (by call site) whose return left it.
    sites: BTreeSet<u32>,
    /// On every path, the machine holds a return address in it: a
    /// callee's entry lr the callee left there ([`Summary::lr_left`]),
    /// where the lift keeps the caller's value ([`Sum::lr_kept`]).
    ra: bool,
}

impl Org {
    pub(super) fn entry() -> Org {
        Org {
            entry: true,
            ..Org::default()
        }
    }

    pub(super) fn join(&self, o: &Org) -> Org {
        Org {
            entry: self.entry || o.entry,
            own: self.own || o.own,
            clob: self.clob || o.clob,
            sites: self.sites.union(&o.sites).copied().collect(),
            ra: self.ra && o.ra,
        }
    }
}

/// What a register may hold when a function returns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bits {
    /// Its value at entry.
    pub entry: bool,
    /// A value the function (or a callee that defines it) wrote.
    pub def: bool,
    /// A value nothing defines (a BIOS call's or an indirect call's
    /// leftovers).
    pub clob: bool,
}

/// Why a register is a parameter: the first read of it found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The function's own instruction at this address reads it.
    Reads(u32),
    /// The call at `at` passes it on to `callee`, which reads it.
    Callee { callee: u32, at: u32 },
    /// The indirect call at this address, taken to read r0–r3.
    Indirect(u32),
    /// The BIOS call `swi n` at `at` reads it.
    Bios { n: u8, at: u32 },
}

impl Cause {
    pub fn at(self) -> u32 {
        match self {
            Cause::Reads(at)
            | Cause::Callee { at, .. }
            | Cause::Indirect(at)
            | Cause::Bios { at, .. } => at,
        }
    }
}

/// A function's summary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// The parameters: bit `n` for rN, r0–r3, read on entry.
    pub params: u8,
    /// Why each parameter is one.
    pub causes: BTreeMap<u8, Cause>,
    /// What r0–r3 and r12 may hold on return (by [`SLOTS`]); all clear if
    /// it never returns.
    pub exit: [Bits; 5],
    /// Some path returns to the caller.
    pub returns: bool,
    /// The results: bit `n` for rN, r0–r3, defined on every return and
    /// read by a caller after a direct call (or an indirect one whose
    /// complete callee set has it).
    pub results: u16,
    /// The registers callers read after a direct call to it, or an
    /// indirect call whose complete callee set has it (bit `n` for
    /// rN, r0–r3 and r12), defined or not: with their own instructions,
    /// and by passing them on to a callee that reads them.
    pub read_after: u16,
    pub passed_after: u16,
    /// For each register in `passed_after`, a caller that passes it on
    /// and how.
    pub passed_by: BTreeMap<u8, (u32, Cause)>,
    /// For each register in `read_after`, a caller whose own instruction
    /// reads it, and that instruction's address.
    pub read_by: BTreeMap<u8, (u32, u32)>,
    /// The registers callers return as their own result without reading
    /// (`return f(x);`), where a caller of theirs reads it with its own
    /// instruction or forwards it again.
    pub forwarded_after: u16,
    /// The direct callees whose value it returns, by register.
    pub forwards: BTreeMap<u8, BTreeSet<u32>>,
    /// r4–r11 and sp proven kept ([`super::prove`]).
    pub keeps: bool,
    /// The registers of r4–r11 (bit `n` for rN) some return may leave
    /// other than they came: hand-written code's scratch registers. The
    /// lift keeps its callers' r4–r11 in their own locals, so that is
    /// sound only where no caller reads one before writing it (a hole at
    /// the reader), and nothing calls it through a pointer, where callers
    /// aren't known. A function's own read of one of r4–r11 as it came is
    /// a hole whether it changes them or not ([`Sum::entry_uses`]).
    pub changes: u16,
    /// The registers of r4–r11 (bit `n - 4` for rN) it reads as they came,
    /// some bit reaching a use: its own, or a callee's it passes them on
    /// to ([`Sum::call`]). Parameters by register: the lift passes them at
    /// each direct call and tail call, and at the indirect calls a holes
    /// file names ([`Passing`]); any other way in zeroes them, a hole.
    /// One only returned in r0–r3 isn't here ([`Summary::entry_returns`]).
    pub takes: u8,
    /// Why it reads r12 as it came (`None`: it doesn't), on some path:
    /// its own instruction, or a callee's it passes it on to. Compiled
    /// code never does (r12 is scratch at a call), but hand-written code
    /// may share its caller's: the Pokémon games' m4a mixer keeps the
    /// sample rate's step in r12 across its `bl` to the compressed-sample
    /// path, which multiplies by it. The lift passes it at each direct
    /// call and tail call (unit `native/emerald-m4a-compressed`); a
    /// pointer call zeroes it, a hard hole (`reads r12 at entry`).
    pub ip: Option<Cause>,
    /// The registers of r4–r11 (bit `n - 4` for rN) it gives back: ones it
    /// may change ([`Summary::changes`]) that a caller reads after a
    /// direct call to it before writing them (hand-written code that
    /// shares its caller's registers: the Pokémon games' m4a mixer calls
    /// its compressed-sample path by `bl` and stores the r9 it comes back
    /// with), or that a function giving them back tail-calls it with. The
    /// lift's direct call takes them into the caller's locals
    /// (`native/lift-gives`), so the read is no hole; a stand-in's can't,
    /// and nor can a pointer call (`changes r4-r11 and may be called
    /// through a pointer`).
    pub gives: u8,
    /// The calls its run saw pass a callee what it takes: (the call's
    /// address, the callee). The lift passes at no other: a call the run
    /// never reached (code past a hole) had its registers unread.
    pub passes: BTreeSet<(u32, u32)>,
    /// Why the summary may be incomplete: what the proof fails on, and
    /// each read of a register a callee (`Some`) or a BIOS or indirect
    /// call (`None`) left undefined, by the reading instruction.
    pub holes: BTreeSet<String>,
    /// A path's run ended at one of the holes (a jump into code it
    /// doesn't follow, to an unknown place, a mode change, a run that
    /// didn't settle): reads past it are unseen, so its parameters, and
    /// what it reads after its calls, may be incomplete.
    pub stopped: bool,
    /// Its run stopped where what its calls left isn't known (a run that
    /// didn't settle, its work left undone): a caller of each callee that
    /// may read all of r0-r3 after it.
    pub blind: bool,
    /// The registers of r0-r3 (bit `n` for rN) a caller whose run stopped
    /// at a hole may read after a direct call to it (or an indirect call
    /// whose complete callee set has it) past the hole: those its result
    /// is still in where the path stops (native/lift-returns-past-holes).
    /// What the caller reads before the hole is `read_after`.
    pub hidden_after: u16,
    /// The functions whose summaries its run used: its direct calls'
    /// callees, and the functions it tail-calls (a jump into another's
    /// entry the run doesn't go on through).
    pub callees: BTreeSet<u32>,
    /// Its indirect calls, by address (with a complete callee set or not).
    pub indirect_sites: BTreeSet<u32>,
    /// Its jumps into code not in this context (m4a's `SoundMain`'s
    /// constant `bx r3` into its IWRAM mixer), by target: the registers
    /// of r4–r11 (bit `n - 4` for rN) that may still hold bits of their
    /// entry values there, on some path. The lift jumps with every
    /// register, so the target takes these from this function's callers:
    /// those [`Passing::foreign`] says it takes are this function's reads,
    /// which it takes in turn.
    pub foreign: BTreeMap<u32, u8>,
    /// Another context's functions it jumps into that must give back
    /// registers of r4–r11 (bit `n - 4` for rN) it gives or reads after:
    /// [`Passing::foreign_gives`] for their own context.
    pub gives_foreign: BTreeMap<u32, u8>,
    /// Another context's functions it calls (directly, or in an indirect
    /// call's complete callee set), by key: the registers of r0–r3 (bit
    /// `n` for rN) it reads after the call. They are what would be that
    /// function's `read_after`, `passed_after` and `hidden_after` from
    /// this caller if the function were in this context. Its own context's
    /// summaries can't see this caller, so the shapes merge these into
    /// its demand (`native::shape`; unit `native/lift-returns-cross-context`).
    pub read_foreign: BTreeMap<u32, u8>,
    pub undefined_reads: BTreeMap<(u32, u8), Option<u32>>,
    /// The holes of entry values of r4–r11 returned in r0–r3, by the
    /// register they're in: holes where a caller's own instruction reads
    /// it (`read_after`, `forwarded_after`; agbcc's epilogue `pop {r3};
    /// mov r8, r3` leaves the entry r8 in r3, unread).
    pub entry_returns: BTreeMap<u8, BTreeSet<String>>,
    /// The registers of r0–r3 it returns holding one of r4–r11 exactly
    /// as it came, on every return where it holds bits of any: (r0–r3,
    /// r4–r11). m4a's `MPlayMain` ends `pop {r0-r7}; mov r8, r0; …`,
    /// leaving the entry r8 in r0 (its early `bx lr`, the argument). The
    /// lift passes the register at every call with a known callee (a
    /// `bl`, a tail call, a `call_fn` call's complete callee set), so it
    /// returns the caller's, as the machine does: a caller's own read of
    /// the result, or its return, is its read of the register it passed
    /// ([`Sum::echo_at`]), and this one's `entry_returns` hole is none.
    pub echoes: BTreeMap<u8, u8>,
    /// Its jumps by value (`pop {pc}`, `bx rN`) whose target the run
    /// proved its entry lr on every path (a pop of the word its prologue
    /// pushed lr to, or lr itself), by address: returns
    /// (`native/lift-pop-return`). Empty if the run didn't settle.
    pub lr_returns: BTreeSet<u32>,
    /// The functions it jumps into (a tail call, a fall into another's
    /// entry, the code after a call), and whether r14 held its entry lr
    /// at every such jump. Empty if the run didn't settle.
    pub lr_into: BTreeMap<u32, bool>,
    /// The registers of r0–r3 (bit `n` for rN) holding its entry lr, and
    /// nothing else, on every return (`native/lift-frame-gone`): agbcc's
    /// `pop {r0}; bx r0`; or a callee's it left there, on every return. A
    /// caller can't read the return address as a
    /// value (the lift's lr is a stand-in, `RET`), so it isn't a result:
    /// the lift gives the register back as the caller passed it, and the
    /// callers' runs take it so ([`Sum::lr_kept`]). 0 if the run stopped
    /// or didn't settle.
    pub lr_left: u8,
}

impl Summary {
    /// The registers (bit `n` for rN, r0–r3 and r12) defined on every
    /// return: never a leftover, and the entry value only where it's a
    /// parameter.
    pub fn defines(&self) -> u16 {
        defines(self.params, &self.exit)
    }

    /// [`Summary::takes`] where its callers pass them (a `takes r4-r11
    /// from its callers` hole): 0 for one whose read is a hard hole, or
    /// that nothing calls.
    pub fn passed(&self) -> u8 {
        if self.holes.iter().any(|h| h.contains(TAKES_READ)) {
            self.takes
        } else {
            0
        }
    }

    /// [`Summary::takes`] where a call may pass them: [`Summary::passed`],
    /// or a hard hole a holes file may yet name the callers of. 0 for one
    /// nothing calls.
    pub fn may_take(&self) -> u8 {
        let called = |h: &String| {
            h.contains(TAKES_READ) || h.contains(ENTRY_READ) || h.contains(PASSES_READ)
        };
        if self.holes.iter().any(called) {
            self.takes
        } else {
            0
        }
    }
}

/// What the lift passes of r4–r11 besides a direct call's: the holes
/// file's part of a summary's run.
#[derive(Clone, Debug, Default)]
pub struct Passing {
    /// By an indirect call's address: the functions it passes what they
    /// take (`[[takes]]`). The lift prints the call to one of them with
    /// the caller's registers, and their plain entries stop the program,
    /// so no other pointer call reaches one with zeroes.
    pub sites: BTreeMap<u32, BTreeSet<u32>>,
    /// Every function a `[[takes]]` names, one with no `sites` too: no
    /// pointer call reaches that one (code only jumped into, with the
    /// jumper's registers: m4a's mixer in IWRAM, from `SoundMain`'s
    /// constant `bx r3`), and its plain entry stops the program all the
    /// same (unit `native/nightmare-entry-reads`).
    pub named: BTreeSet<u32>,
    /// The functions a stand-in replaces: they take nothing.
    pub replaced: BTreeSet<u32>,
    /// In a RAM copy's context, the functions a pointer may call: those
    /// whose key the ROM holds as a word anywhere but at a constant
    /// jump's literal into the copy (m4a's `SoundMain`'s into its IWRAM
    /// mixer; unit `native/ram-copy-jump-only`). The rest are only
    /// jumped into or called directly, as a ROM function whose key no
    /// word holds. `None`: every one (no ROM to look in).
    pub pointed: Option<BTreeSet<u32>>,
    /// Another code context's functions, by key: what each takes of
    /// r4–r11 ([`Summary::takes`], bit `n - 4` for rN). A jump into one
    /// (WarioWare's sound driver's `bx r0` into its six IWRAM routines)
    /// runs its extended entry with every register the jumper has, so
    /// the jumper takes from its callers those it still has as they came,
    /// as a tail call's caller does (unit `native/ram-jump-passes-regs`).
    /// A call to one, direct or at a [`Passing::sites`] call, passes it
    /// the caller's registers all the same (Minish Cap's IWRAM entity
    /// loop's pointer call to its ROM NPC updater; unit
    /// `native/lift-takes-across-copies`).
    pub foreign: BTreeMap<u32, u8>,
    /// Another code context's functions a jump of this one's runs into,
    /// by key: what each may change of r4–r11 ([`Summary::changes`]).
    /// Such a jump with the entry lr is a tail call: the jumper returns
    /// what the target left (WarioWare's sound driver's routines, which
    /// advance r7 for their caller; unit native/warioware-stop-80f0669).
    pub foreign_changes: BTreeMap<u32, u16>,
    /// This context's functions that another context's jumpers give back
    /// a register of r4–r11 through ([`Summary::gives_foreign`]), by key:
    /// they give it back too ([`Summary::gives`]).
    pub foreign_gives: BTreeMap<u32, u8>,
}

fn defines(params: u8, exit: &[Bits; 5]) -> u16 {
    let mut m = 0;
    for (i, b) in exit.iter().enumerate() {
        let r = SLOTS[i];
        let param = r < 4 && params & 1 << r != 0;
        if !b.clob && (!b.entry || param) {
            m |= 1 << r;
        }
    }
    m
}

/// What a summary assumes of an indirect call's callee.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Assume {
    /// The registers of r0–r3 it reads (bit `n` for rN): all four is
    /// sound; none trusts the caller to have set up what it passes, as C
    /// does.
    pub indirect_params: u8,
}

impl Default for Assume {
    fn default() -> Assume {
        Assume {
            indirect_params: 0xf,
        }
    }
}

/// An indirect call's callee: reads r0–r3 (as [`Assume`] says), defines
/// r0, clobbers the rest.
const UNKNOWN: (u8, [Bits; 5]) = {
    let def = Bits {
        entry: false,
        def: true,
        clob: false,
    };
    let clob = Bits {
        entry: false,
        def: false,
        clob: true,
    };
    (0xf, [def, clob, clob, clob, clob])
};

/// What BIOS call `n` reads and defines (bit `n` for rN), per GBATEK; the
/// rest of r0–r3 it may clobber. One this doesn't know reads r0–r3 and
/// defines r0.
fn bios(n: u8) -> (u8, u8) {
    match n {
        0x01 | 0x19 | 0x1A | 0x1B => (0b0001, 0),
        0x02 | 0x03 | 0x05 | 0x1C | 0x1D | 0x1E | 0x28 | 0x29 => (0, 0),
        0x04 => (0b0011, 0),
        0x06 | 0x07 => (0b0011, 0b1011),
        0x08 | 0x09 => (0b0001, 0b0001),
        0x0A => (0b0011, 0b0001),
        0x0B | 0x0C | 0x0E | 0x10 => (0b0111, 0),
        0x0D => (0, 0b0001),
        0x0F => (0b1111, 0),
        0x11..=0x18 => (0b0011, 0),
        0x1F => (0b0111, 0b0001),
        0x25 => (0b0011, 0b0001),
        _ => (0b1111, 0b0001),
    }
}

/// Each indirect call's complete callee set, by the call's address.
pub type Sets = BTreeMap<u32, BTreeSet<u32>>;

/// A summary's run: the callees' summaries so far, and what it finds.
pub(super) struct Sum<'a> {
    sums: &'a BTreeMap<u32, Summary>,
    assume: Assume,
    /// The indirect calls whose callee sets are complete.
    sets: &'a Sets,
    pub(super) passing: &'a Passing,
    /// The program's context saves, by address ([`context_saves`]).
    saves: &'a BTreeSet<u32>,
    /// The functions proven to keep r4–r11 and sp ([`super::Proof`]).
    kept: &'a BTreeSet<u32>,
    params: BTreeMap<u8, Cause>,
    /// [`Summary::ip`], the first read found.
    ip: Option<Cause>,
    /// r0–r3 and r12's origins, joined over every return.
    exit: Option<Vec<Org>>,
    /// (callee, register): a read after a direct call (or one of a
    /// complete callee set) of what it left,
    /// the first found.
    used: BTreeMap<(u32, u8), Cause>,
    undefined: BTreeMap<(u32, u8), Option<u32>>,
    pub(super) holes: BTreeSet<String>,
    /// A path's run ended at a hole ([`Summary::stopped`]).
    pub(super) stopped: bool,
    /// (callee, register): a result of a direct call (or one of a
    /// complete callee set) still in r0-r3 where a path's run ended at a
    /// hole ([`Summary::hidden_after`]).
    hidden: BTreeSet<(u32, u8)>,
    /// [`Summary::blind`].
    blind: bool,
    /// Each call site's callee, `None` for an indirect one.
    sites: BTreeMap<u32, Option<u32>>,
    /// The functions it falls or jumps into and goes on through, with
    /// its own registers ([`super::Walk::flow`]).
    pub(super) falls: BTreeSet<u32>,
    /// [`Summary::foreign`].
    pub(super) foreign: BTreeMap<u32, u8>,
    /// The jumps by value whose target was the entry lr on some pass of
    /// the run, and those where it wasn't ([`Summary::lr_returns`]).
    pub(super) rets: BTreeSet<u32>,
    pub(super) not_rets: BTreeSet<u32>,
    /// The functions it tail-calls, and the code in another context it
    /// jumps to, each with whether r14 was its entry lr at every such jump
    /// ([`Summary::lr_into`]).
    pub(super) lr_into: BTreeMap<u32, bool>,
    /// The other functions' code it went on through, by the entry it
    /// jumped to.
    pub(super) inlined: BTreeSet<u32>,
    /// The functions whose summaries this run used.
    refs: BTreeSet<u32>,
    /// r4–r11 not as they came, over every return ([`Summary::changes`]).
    changes: u16,
    /// Reads of r4–r11 as they came whose bits reach a use: (the
    /// instruction, the register, how).
    entry_reads: BTreeSet<(u32, u8, Via)>,
    /// [`Summary::passes`].
    passes: BTreeSet<(u32, u32)>,
    /// Its reads of one of r4–r11 a direct callee changed, which the
    /// callee gives back ([`Summary::gives`]): (callee, register).
    given: BTreeSet<(u32, u8)>,
    /// What it gives back itself, as the runs so far have it
    /// ([`Summary::gives`]): each return reads those ([`Sum::ret`]).
    gives: u8,
    /// [`Summary::echoes`] over the returns so far, by r0–r3 (`None`
    /// before the first).
    echo: Option<[Echo; 4]>,
    /// [`Summary::lr_left`] over the returns so far (`None` before the
    /// first).
    lr_left: Option<u8>,
    /// The calls whose callee returns one of r4–r11 as it came in r0–r3
    /// ([`Summary::echoes`]), by site: for each of r0–r3, the registers
    /// of r4–r11 (bit `n - 4` for rN) whose entry values this function's
    /// register it passes held bits of. A read of the result with its own
    /// instruction, or its return, is a read of those ([`Sum::read`],
    /// [`Sum::ret`]).
    echo_at: BTreeMap<u32, [u8; 4]>,
    /// Reads of r4–r11 as they came whose every bit an op masks away:
    /// (the op's instruction, the register).
    masked: BTreeSet<(u32, u8)>,
    /// The frame pointers (bit `n` for rN, r7 or r11) it points at the
    /// stack word it saved them in: a frame record, whose entry value is
    /// the caller's frame pointer ([`Sum::frame_record`]).
    frames: u16,
    /// The stack words (by offset from the entry sp) it saved one of
    /// r0–r3 in as it came, and which: GCC's `push {r3, lr}`, which
    /// keeps sp 8-byte aligned ([`Sum::parked`]).
    parked: BTreeSet<(i32, u8)>,
}

/// What a function returns in one of r0–r3, over its returns, as to
/// r4–r11's entry values ([`Summary::echoes`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Echo {
    /// No bits of them.
    Clean,
    /// Where it holds any, exactly rN as it came.
    Of(u8),
    /// Bits of them otherwise.
    Mixed,
}

impl Echo {
    fn join(self, o: Echo) -> Echo {
        match (self, o) {
            (a, b) if a == b => a,
            (Echo::Clean, x) | (x, Echo::Clean) => x,
            _ => Echo::Mixed,
        }
    }
}

/// How bits of an entry value of r4–r11 reach a use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Via {
    /// The instruction's own: an address, a value stored, a condition.
    Own,
    /// In this register, to a callee (or BIOS call) that reads it.
    Arg(u8),
    /// In this register, returned.
    Ret(u8),
    /// As it came, to this callee, which takes it ([`Summary::takes`]),
    /// in this register of the callee's.
    Takes(u32, u8),
}

impl Via {
    fn text(self) -> String {
        match self {
            Via::Own => String::new(),
            Via::Arg(r) => format!(", passed in r{r}"),
            Via::Ret(r) => format!(", returned in r{r}"),
            Via::Takes(c, _) => format!(", which 0x{c:08x} takes"),
        }
    }
}

/// Each register of r4–r11 in `regs` (bit `n - 4` for rN).
fn entry_regs(regs: u8) -> impl Iterator<Item = u8> {
    (4..12u8).filter(move |r| regs & 1 << (r - 4) != 0)
}

impl<'a> Sum<'a> {
    fn new(
        sums: &'a BTreeMap<u32, Summary>,
        assume: Assume,
        sets: &'a Sets,
        passing: &'a Passing,
        saves: &'a BTreeSet<u32>,
        kept: &'a BTreeSet<u32>,
        gives: u8,
    ) -> Sum<'a> {
        Sum {
            sums,
            assume,
            sets,
            passing,
            saves,
            kept,
            params: BTreeMap::new(),
            ip: None,
            exit: None,
            used: BTreeMap::new(),
            undefined: BTreeMap::new(),
            holes: BTreeSet::new(),
            stopped: false,
            hidden: BTreeSet::new(),
            blind: false,
            sites: BTreeMap::new(),
            falls: BTreeSet::new(),
            foreign: BTreeMap::new(),
            rets: BTreeSet::new(),
            not_rets: BTreeSet::new(),
            lr_into: BTreeMap::new(),
            inlined: BTreeSet::new(),
            refs: BTreeSet::new(),
            changes: 0,
            entry_reads: BTreeSet::new(),
            passes: BTreeSet::new(),
            given: BTreeSet::new(),
            gives,
            echo: None,
            lr_left: None,
            echo_at: BTreeMap::new(),
            masked: BTreeSet::new(),
            frames: 0,
            parked: BTreeSet::new(),
        }
    }

    /// `callee`'s parameters and return state so far (`None`: unknown).
    fn callee(&self, callee: Option<u32>) -> (u8, [Bits; 5]) {
        match callee.and_then(|c| self.sums.get(&c)) {
            // A callee whose run lost its returns to a hole: what it
            // leaves is unknown, not nothing.
            Some(s) if Self::lost(s) => (s.params, UNKNOWN.1),
            Some(s) => (s.params, s.exit),
            None if callee.is_none() => (self.assume.indirect_params, UNKNOWN.1),
            None => UNKNOWN,
        }
    }

    /// What the call at `site` to `callee` reads and leaves: an indirect
    /// one with a complete callee set, the union of its callees'.
    fn at_site(&self, site: u32, callee: Option<u32>) -> (u8, [Bits; 5]) {
        let set = match callee {
            None => self.sets.get(&site),
            Some(_) => None,
        };
        let Some(set) = set else {
            return self.callee(callee);
        };
        let (mut p, mut x) = (0, [Bits::default(); 5]);
        for &c in set {
            let (cp, cx) = self.callee(Some(c));
            p |= cp;
            for (a, b) in x.iter_mut().zip(cx) {
                a.entry |= b.entry;
                a.def |= b.def;
                a.clob |= b.clob;
            }
        }
        (p, x)
    }

    /// The registers of r0-r3 (bit `n` for rN) the call at `site` to
    /// `callee` leaves as they were: those every callee it may reach (its
    /// own, or an indirect call's complete set) holds only its entry lr
    /// in on return ([`Summary::lr_left`]), which the lift gives back as
    /// passed. None for a stand-in's callee, nor an unknown one.
    pub(super) fn lr_kept(&self, site: u32, callee: Option<u32>) -> u8 {
        let ts = self.targets(site, callee);
        if ts.is_empty() {
            return 0;
        }
        ts.iter().fold(0xf, |m, c| {
            let lr = match self.sums.get(c) {
                Some(s) if !self.passing.replaced.contains(c) && s.returns => s.lr_left,
                _ => 0,
            };
            m & lr
        })
    }

    /// The functions the call at `site` to `callee` may reach whose
    /// summaries it uses: its callee, or an indirect call's complete set.
    fn targets(&self, site: u32, callee: Option<u32>) -> Vec<u32> {
        match callee {
            Some(c) => vec![c],
            None => self
                .sets
                .get(&site)
                .map(|s| s.iter().copied().collect())
                .unwrap_or_default(),
        }
    }

    /// `callee`'s summary so far finds no return, and no path of its run
    /// ended at a hole, which may have hidden one ([`Summary::stopped`]):
    /// a call to it doesn't come back.
    pub(super) fn never_returns(&self, callee: u32) -> bool {
        self.sums
            .get(&callee)
            .is_some_and(|s| !s.returns && !s.stopped)
    }

    /// `callee` is proven to keep r4–r11: a caller's constant in one is
    /// the same after a call to it ([`super::State::called`]).
    pub(super) fn keeps(&self, callee: u32) -> bool {
        self.kept.contains(&callee)
    }

    /// No return found, and a hole that may be why.
    fn lost(s: &Summary) -> bool {
        !s.returns && !s.holes.is_empty()
    }

    /// A path's run ends at a hole in state `s` (`None`: not known, a run
    /// cut short): what follows is unseen, and may read any result of a
    /// call the path's r0-r3 still hold there. One a path wrote over
    /// before the hole is none of those, and a read before it is seen.
    pub(super) fn stop(&mut self, s: Option<&State>) {
        self.stopped = true;
        let Some(s) = s else {
            self.blind = true;
            return;
        };
        for r in 0..4u8 {
            for site in &s.org[r as usize].sites {
                for c in self.targets(*site, self.sites[site]) {
                    self.hidden.insert((c, r));
                }
            }
        }
    }

    /// Register `r` read in state `s`, for `cause`.
    pub(super) fn read(&mut self, s: &State, r: usize, cause: Cause) {
        // A callee's or a BIOS call's argument holding bits of r4–r11's
        // entry values (`mov r0, r8; bl f`).
        if !matches!(cause, Cause::Reads(_))
            && let Some((regs, _)) = s.regs[r].taint()
        {
            for e in entry_regs(regs) {
                self.entry_reads.insert((cause.at(), e, Via::Arg(r as u8)));
            }
        }
        if let Some(&c) = s.chg.get(r.wrapping_sub(4))
            && c != 0
        {
            self.changed_read(cause.at(), r as u8, c);
        }
        let Some(i) = slot(r) else { return };
        let o = &s.org[i];
        if o.entry && r < 4 {
            self.params.entry(r as u8).or_insert(cause);
        }
        for site in &o.sites {
            // A result its callee returns one of r4–r11 in as it came:
            // read by this function's own instruction, a read of the
            // register it passed ([`Summary::echoes`]). Passed on to a
            // callee isn't, as for any other entry value returned.
            if let Cause::Reads(at) = cause
                && let Some(m) = self.echo_at.get(site)
            {
                for e in entry_regs(m[r]) {
                    self.entry_reads.insert((at, e, Via::Own));
                }
            }
            let callee = self.sites[site];
            for c in self.targets(*site, callee) {
                self.used.entry((c, r as u8)).or_insert(cause);
            }
            let (p, x) = self.at_site(*site, callee);
            if defines(p, &x) & 1 << r == 0 {
                self.undefined.insert((cause.at(), r as u8), callee);
            }
        }
        if o.clob {
            self.undefined.insert((cause.at(), r as u8), None);
        }
    }

    /// r12 read in state `s`, for `cause`, where the value reaches a use
    /// other than a store's ([`Summary::ip`]): saving it (`push {r12}`, a
    /// context save, an IRQ handler's `stmfd sp!, {r0-r3, r12, lr}`) is
    /// no use.
    pub(super) fn read_ip(&mut self, s: &State, cause: Cause) {
        if self.ip.is_none() && s.org[4].entry {
            self.ip = Some(cause);
        }
    }

    /// A read at `at` of `r`, one of r4–r11 that `by`, called directly
    /// before, may have changed: `by` gives it back and the lift's call
    /// takes it ([`Summary::gives`]). A stand-in has no extended entry to
    /// give with: there the lift's local is as it was before the call,
    /// not what the machine has, a hole.
    fn changed_read(&mut self, at: u32, r: u8, by: u32) {
        if self.passing.replaced.contains(&by) {
            self.holes.insert(format!(
                "0x{at:08x}: reads r4-r11 a callee changed: r{r}, by 0x{by:08x}"
            ));
        } else {
            self.given.insert((by, r));
        }
    }

    /// One of r0–r3 as it came (`r`), read at `at`: a use of the value
    /// held as [`V::Entry`], in a register or a stack word
    /// ([`super::Walk::block`]).
    pub(super) fn read_entry(&mut self, r: u8, at: u32) {
        self.params.entry(r).or_insert(Cause::Reads(at));
    }

    /// One of r0–r3 as it came (`r`) stored in the stack word at entry
    /// sp + `o`. Saving it is no read: a load of the word that gives it
    /// back whole goes on holding it, and only a use of that is a read;
    /// any other load of the word (a part of it, or where paths joined
    /// it with another value) is a read of `r` there.
    pub(super) fn park(&mut self, o: i32, r: u8) {
        self.parked.insert((o, r));
    }

    /// A load at `at` of `width` bytes at entry sp + `o`, which gives
    /// `got`: the registers parked in a word it covers are read, but
    /// where it gives one back whole.
    pub(super) fn parked(&mut self, o: i32, width: Width, got: V, at: u32) {
        if self.parked.is_empty() {
            return;
        }
        let n = match width {
            Width::Byte => 1,
            Width::Half => 2,
            Width::Word => 4,
        };
        let words = [o & !3, (o + n - 1) & !3];
        let hits: Vec<u8> = self
            .parked
            .iter()
            .filter(|(w, _)| words.contains(w))
            .map(|&(_, r)| r)
            .collect();
        for r in hits {
            if !(width == Width::Word && o & 3 == 0 && got == V::Entry(r)) {
                self.read_entry(r, at);
            }
        }
    }

    /// Register `r` written with `x`, in every case or (`guarded`) maybe.
    /// One of r0–r3 given back its entry value (`pop {r3}` after `push
    /// {r3}`) holds it again.
    pub(super) fn set(&self, s: &mut State, r: usize, x: V, guarded: bool) {
        let Some(i) = slot(r) else { return };
        if r < 4 && x == V::Entry(r as u8) {
            s.org[i] = if guarded {
                s.org[i].join(&Org::entry())
            } else {
                Org::entry()
            };
            return;
        }
        if guarded {
            s.org[i].own = true;
            s.org[i].ra = false;
        } else {
            s.org[i] = Org {
                own: true,
                ..Org::default()
            };
        }
    }

    /// A call at `at` to `callee` (`None`: an indirect one), in `s`.
    pub(super) fn call(&mut self, s: &mut State, callee: Option<u32>, at: u32) {
        let targets = self.targets(at, callee);
        self.refs.extend(targets.iter().copied());
        for &c in &targets {
            if self.sums.get(&c).is_some_and(Self::lost) {
                self.holes.insert(format!(
                    "calls 0x{c:08x}, whose summary has holes and no return"
                ));
            }
        }
        let (params, exit) = self.at_site(at, callee);
        for r in 0..4 {
            if params & 1 << r != 0 {
                // An indirect call with a complete callee set passes it
                // to the first callee that reads it.
                let reader = targets
                    .iter()
                    .copied()
                    .find(|&c| self.callee(Some(c)).0 & 1 << r != 0);
                let cause = match reader {
                    Some(c) => Cause::Callee { callee: c, at },
                    None => Cause::Indirect(at),
                };
                self.read(s, r, cause);
            }
        }
        // A direct callee reading r12 as it came reads this call's
        // (the lift passes it, [`Summary::ip`]).
        if let Some(c) = callee
            && !self.passing.replaced.contains(&c)
            && self.sums.get(&c).is_some_and(|x| x.ip.is_some())
        {
            let cause = Cause::Callee { callee: c, at };
            self.read(s, 12, cause);
            self.read_ip(s, cause);
        }
        // What a callee takes of r4–r11 is this call's own registers (the
        // lift passes them): one still as it came is taken in turn.
        let takers: Vec<u32> = match callee {
            Some(c) => vec![c],
            None => self
                .passing
                .sites
                .get(&at)
                .into_iter()
                .flatten()
                .copied()
                .collect(),
        };
        for c in takers {
            self.refs.insert(c);
            // A callee in another code context (a named site's in an
            // IWRAM copy calling a ROM function, or a ROM function's
            // constant call into the copy) takes what that context's
            // summary says ([`Passing::foreign`], unit
            // `native/lift-takes-across-copies`).
            let takes = match self.sums.get(&c) {
                _ if self.passing.replaced.contains(&c) => 0,
                Some(x) => x.takes,
                None => self.passing.foreign.get(&c).copied().unwrap_or(0),
            };
            // (A stack address through a named pointer call escapes
            // there: `native::frame` is handed the named sites.)
            if takes != 0 {
                self.passes.insert((at, c));
            }
            for n in entry_regs(takes) {
                if let Some((regs, _)) = s.regs[n as usize].taint() {
                    for e in entry_regs(regs) {
                        self.entry_reads.insert((at, e, Via::Takes(c, n)));
                    }
                }
                // The lift's local is as it was before an earlier callee
                // changed the register: not what the machine passes.
                let by = s.chg[n as usize - 4];
                if by != 0 {
                    self.changed_read(at, n, by);
                }
            }
        }
        self.echo_call(s, at, &targets);
        self.sites.insert(at, callee);
        let changes = callee
            .and_then(|c| self.sums.get(&c))
            .map_or(0, |c| c.changes);
        for r in (4..12).filter(|r| changes & 1 << r != 0) {
            s.regs[r] = V::Other;
            s.chg[r - 4] = callee.expect("a direct call");
        }
        // A register the callee holds only its entry lr in is the
        // caller's still ([`Sum::lr_kept`]).
        let kept = self.lr_kept(at, callee);
        for (i, (o, x)) in s.org.iter_mut().zip(exit).enumerate() {
            if i < 4 && kept & 1 << i != 0 {
                o.ra = true;
                continue;
            }
            let mut n = if x.entry { o.clone() } else { Org::default() };
            if x.def || x.clob {
                n.sites.insert(at);
                n.ra = false;
            }
            *o = n;
        }
    }

    /// A jump at `at` into `to`, a function of another code context's,
    /// in `s`: it runs on in `to`'s extended entry with every register,
    /// so what `to` takes ([`Passing::foreign`]) is this function's own
    /// read, as for a tail call ([`Sum::call`]).
    pub(super) fn jump_out(&mut self, s: &State, at: u32, to: u32) {
        let takes = self.passing.foreign.get(&to).copied().unwrap_or(0);
        for n in entry_regs(takes) {
            if let Some((regs, _)) = s.regs[n as usize].taint() {
                for e in entry_regs(regs) {
                    self.entry_reads.insert((at, e, Via::Takes(to, n)));
                }
            }
            let by = s.chg[n as usize - 4];
            if by != 0 {
                self.changed_read(at, n, by);
            }
        }
    }

    /// The call at `at` to `targets` in `s`, the state before it: where a
    /// callee returns one of r4–r11 as it came ([`Summary::echoes`]),
    /// which of this function's entry values the register the lift
    /// passes it holds bits of ([`Sum::echo_at`]).
    fn echo_call(&mut self, s: &State, at: u32, targets: &[u32]) {
        let mut m = [0u8; 4];
        for c in targets {
            let Some(x) = self.sums.get(c) else { continue };
            if self.passing.replaced.contains(c) {
                continue;
            }
            for (&r, &n) in &x.echoes {
                if let Some((regs, _)) = s.regs[n as usize].taint() {
                    m[r as usize] |= regs;
                }
                // The lift passes its local, as it was before an earlier
                // callee changed the register: not what the machine has.
                let by = s.chg[n as usize - 4];
                if by != 0 {
                    self.changed_read(at, n, by);
                }
            }
        }
        if m != [0; 4] {
            self.echo_at.insert(at, m);
        }
    }

    /// `swi n` at `at`, in `s`.
    pub(super) fn swi(&mut self, s: &mut State, n: u8, at: u32) {
        let (reads, defs) = bios(n);
        for r in 0..4 {
            if reads & 1 << r != 0 {
                self.read(s, r, Cause::Bios { n, at });
            }
        }
        for (r, o) in s.org[..4].iter_mut().enumerate() {
            *o = Org {
                own: defs & 1 << r != 0,
                clob: defs & 1 << r == 0,
                ..Org::default()
            };
        }
    }

    /// Inst `i` (of instruction `at`), with the values up to its own:
    /// where bits of r4–r11's entry values reach a use. The run follows
    /// which bits of each value may hold them ([`V::Part`]): a pure op
    /// passes on the bits that survive it, a copy to a register or a flag
    /// or a word stored on the stack or by a context save
    /// ([`context_saves`]) keeps them, and the rest is a use:
    /// an address, a value stored elsewhere, a condition (a guard, a
    /// select's), a jump's target. A use is a register parameter the lift
    /// doesn't pass (`Regs::call` zeroes r4–r12), a hard hole: TMC's
    /// `sub_080086D8` takes r8 and r11 from its hand-written callers. So
    /// is passing them to a callee ([`Sum::read`]) or returning them
    /// ([`Sum::ret`]). A pure op whose operand holds some and whose value
    /// holds none masked every bit away (agbcc builds a word byte by byte
    /// in a register it never set, `ands r4, r0; orrs r4, r1`): soft,
    /// recorded as `masked`.
    pub(super) fn entry_uses(&mut self, insts: &[Inst], i: usize, at: u32, vals: &[V]) {
        let op = insts[i].op;
        let taint = |v: analysis::ir::ValueId| vals[v.index()].taint();
        let mut uses = insts[i].guard.and_then(taint).map_or(0, |t| t.0);
        let pure = op.is_pure_bit()
            || matches!(
                op,
                Op::Bin(..)
                    | Op::Not(_)
                    | Op::MulLongLo { .. }
                    | Op::MulLongHi { .. }
                    | Op::Adc { .. }
                    | Op::Shift { .. }
                    | Op::Rrx { .. }
                    | Op::Sext { .. }
                    | Op::Select { .. }
                    | Op::BitToWord(_)
            );
        let mut held = 0;
        for v in op.operands() {
            let Some((regs, bits)) = taint(v) else {
                continue;
            };
            let kept = match op {
                Op::Store { addr, value, width } => {
                    v == value
                        && v != addr
                        && match vals[addr.index()] {
                            // A word on the stack keeps them (a save).
                            V::Sp(_) if width == Width::Word => true,
                            // So does a context save's word: the
                            // register whole, still as it came.
                            _ if width == Width::Word
                                && self.saves.contains(&at)
                                && matches!(insts[v.index()].op, Op::GetReg(r)
                                    if vals[v.index()] == V::Entry(r.index() as u8)) =>
                            {
                                true
                            }
                            _ => bits & width_mask(width) == 0,
                        }
                }
                Op::SetReg(..) | Op::SetFlag(..) | Op::YieldFlag(..) => true,
                Op::Select { c, .. } | Op::BSelect { c, .. } => v != c,
                _ => pure,
            };
            if kept {
                held |= regs;
            } else {
                uses |= regs;
            }
        }
        for r in entry_regs(uses) {
            self.entry_reads.insert((at, r, Via::Own));
        }
        // A select of one that holds them and one that doesn't is a
        // merge of paths, unknown as [`V::join`] takes it, not a mask.
        let merge = matches!(op, Op::Select { .. } | Op::BSelect { .. });
        if pure && !merge && vals[i].taint().is_none() {
            for r in entry_regs(held & !uses) {
                self.masked.insert((at, r));
            }
        }
    }

    /// Register `r` set to `x` in `s`: `add r7, sp, #12` after `push {r4,
    /// r5, r6, r7, lr}` points r7 at the word it saved r7 in, the frame
    /// record of code built with frame pointers (agb's: r7 in Thumb, r11
    /// in ARM). There every caller's r7 is its frame pointer, never a
    /// parameter, and a read of the entry r7 walks the chain of frames (a
    /// backtrace, agb's on a panic): natively r7 comes in as 0 (`Regs::call`),
    /// so the walk finds no frames. A hole of its own, soft.
    pub(super) fn frame_record(&mut self, s: &State, r: usize, x: V) {
        if let V::Sp(k) = x
            && matches!(r, 7 | 11)
            && s.slots.get(&k) == Some(&V::Entry(r as u8))
        {
            self.frames |= 1 << r;
        }
    }

    /// A return to the caller with `s`, at `at`. A value returned in
    /// r0–r3 with bits of r4–r11's entry values is a use of them where a
    /// caller reads it ([`Summary::entry_returns`]).
    pub(super) fn ret(&mut self, s: &State, at: u32) {
        for (r, v) in s.regs[..4].iter().enumerate() {
            if let Some((regs, _)) = v.taint() {
                for e in entry_regs(regs) {
                    self.entry_reads.insert((at, e, Via::Ret(r as u8)));
                }
            }
        }
        for (r, v) in s.regs[..12].iter().enumerate().skip(4) {
            if *v != V::Entry(r as u8) {
                self.changes |= 1 << r;
            }
            // One it gives back ([`Summary::gives`]) is read here, by the
            // caller that takes it: bits of r4–r11 as they came in it
            // (the register itself, on a path that leaves it alone) are
            // this function's to take.
            if self.gives & 1 << (r - 4) != 0 {
                if let Some((regs, _)) = v.taint() {
                    for e in entry_regs(regs) {
                        self.entry_reads.insert((at, e, Via::Own));
                    }
                }
                // As a callee of its own left it: that one's to give
                // first (a stand-in's can't: a hole).
                let by = s.chg[r - 4];
                if by != 0 {
                    self.changed_read(at, r as u8, by);
                }
            }
        }
        let now: [Echo; 4] = std::array::from_fn(|r| match s.regs[r] {
            V::Entry(n @ 4..=11) => Echo::Of(n),
            v if v.taint().is_some() => Echo::Mixed,
            _ => Echo::Clean,
        });
        // Its entry lr, or a callee's it left there.
        let lr = (0..4).fold(0u8, |m, r| {
            m | u8::from(s.regs[r] == V::Entry(14) || s.org.get(r).is_some_and(|o| o.ra)) << r
        });
        self.lr_left = Some(self.lr_left.map_or(lr, |m| m & lr));
        self.echo = Some(match self.echo {
            Some(e) => std::array::from_fn(|r| e[r].join(now[r])),
            None => now,
        });
        // A result of a call whose callee returns one of r4–r11 as it
        // came, returned: this function's caller's read of the register
        // this one passed it.
        for (r, o) in s.org[..4].iter().enumerate() {
            for site in &o.sites {
                if let Some(m) = self.echo_at.get(site) {
                    for e in entry_regs(m[r]) {
                        self.entry_reads.insert((at, e, Via::Ret(r as u8)));
                    }
                }
            }
        }
        self.exit = Some(match self.exit.take() {
            Some(e) => e.iter().zip(&s.org).map(|(a, b)| a.join(b)).collect(),
            None => s.org.clone(),
        });
    }

    /// The direct callees whose value it returns, by register.
    fn forwards(&self) -> BTreeMap<u8, BTreeSet<u32>> {
        let mut out: BTreeMap<u8, BTreeSet<u32>> = BTreeMap::new();
        for (i, o) in self.exit.iter().flatten().enumerate() {
            for site in &o.sites {
                for c in self.targets(*site, self.sites[site]) {
                    out.entry(SLOTS[i]).or_default().insert(c);
                }
            }
        }
        out
    }

    /// The return state as [`Bits`].
    fn exit_bits(&self) -> [Bits; 5] {
        let mut out = [Bits::default(); 5];
        let Some(e) = &self.exit else { return out };
        for (b, o) in out.iter_mut().zip(e) {
            b.entry = o.entry;
            b.def = o.own;
            b.clob = o.clob;
        }
        for (i, o) in e.iter().enumerate() {
            for site in &o.sites {
                let (_, x) = self.at_site(*site, self.sites[site]);
                out[i].def |= x[i].def;
                out[i].clob |= x[i].clob;
            }
        }
        out
    }
}

/// An entry read's hole, after its address: hard
/// (`analysis::holes::SUMMARY_HARD`).
const ENTRY_READ: &str = ": reads r4-r11 at entry: ";
/// [`ENTRY_READ`] in a function nothing enters by `Regs::call`, nor by
/// a tail call or fall from one so entered: soft.
const JUMPED_READ: &str = ": reads r4-r11 at entry, only jumped into: ";
/// [`ENTRY_READ`] where every way in passes the register
/// ([`Summary::takes`]): soft.
const TAKES_READ: &str = ": takes r4-r11 from its callers: ";

/// A pass-on read ([`Via::Takes`]) in a function a pointer call enters
/// with r4–r11 zeroed: soft, the hole is the reader's at the chain's end.
const PASSES_READ: &str = ": passes on r4-r11 a pointer call zeroes: ";

/// r4–r11, sp and lr: what a context save stores (bit `n` for rN).
const CONTEXT: u16 = 0x6ff0;

/// The context saves of `funcs`, by address: an unconditional ARM `stm`
/// of r4–r11 with sp and lr through another register (newlib's `setjmp`:
/// `stm r0!, {r4-r12, sp, lr}`), where some function of `funcs` has the
/// matching restore, an `ldm` of the same registers the same way
/// (`longjmp`'s), so each word is read back into the register it came
/// from. With sp and lr beside them the block is a point to resume at,
/// and r4–r11 there are what any callee keeps for its caller: stored
/// whole and as they came they are saved, as a `push` saves them, not
/// used. A value stored for its bits isn't stored so: Metroid's save
/// writer stores half of r9, alone. Nothing shows that no other code
/// reads a context block's words as data (a collector scanning a
/// `jmp_buf` for pointers would): such a reader finds the lift's zeroes
/// there, as it does in a stack frame's saved registers.
fn context_saves(funcs: &[Func]) -> BTreeSet<u32> {
    context_pairs(funcs.iter()).0
}

/// The context saves ([`context_saves`]) of `funcs`, and the restores a
/// save matches, each with its base register (`longjmp`'s `ldm r0!`: r0):
/// the restores the lift prints as a return into the caller of the save
/// that stored the block (native/lift-longjmp).
pub fn context_pairs<'a>(
    funcs: impl Iterator<Item = &'a Func> + Clone,
) -> (BTreeSet<u32>, BTreeMap<u32, u8>) {
    let blocks = |load: bool| {
        funcs
            .clone()
            .flat_map(|f| f.blocks.values())
            .flat_map(|b| &b.insns)
            .filter_map(move |&(at, i)| context_block(&i, load).map(|(m, r)| (at, m, r, i)))
    };
    let restores: Vec<(u32, BlockMode, u16, Instr)> = blocks(true).collect();
    let saves: Vec<(u32, BlockMode, u16, Instr)> = blocks(false)
        .filter(|&(_, m, r, _)| restores.iter().any(|x| (x.1, x.2) == (m, r)))
        .collect();
    let base = |i: &Instr| match *i {
        Instr::Block { rn, .. } => rn as u8,
        _ => unreachable!("a context block is a block transfer"),
    };
    (
        saves.iter().map(|x| x.0).collect(),
        restores
            .iter()
            .filter(|x| saves.iter().any(|s| (s.1, s.2) == (x.1, x.2)))
            .map(|x| (x.0, base(&x.3)))
            .collect(),
    )
}

/// `i`'s way and registers if it is a context block transfer the way
/// `load` says: an unconditional ARM `stm` (a save) or `ldm` (a restore,
/// `longjmp`'s) of r4–r11, sp and lr through a register that isn't sp
/// and isn't in the list ([`context_saves`]).
fn context_block(i: &Instr, load: bool) -> Option<(BlockMode, u16)> {
    match *i {
        Instr::Block {
            cond: Cond::Al,
            load: l,
            mode,
            rn,
            regs,
            psr: false,
            ..
        } if l == load
            && regs & CONTEXT == CONTEXT
            && rn != DReg::Sp
            && regs & 1 << rn as u16 == 0 =>
        {
            Some((mode, regs))
        }
        _ => None,
    }
}

/// Whether `i` is a context restore: `longjmp`'s `ldm r0!, {r4-r12, sp,
/// lr}`, which sets sp and lr to the ones its save stored, so its
/// return goes back into the frame of the function that called the save
/// (`setjmp`). Natively that frame's r4–r11 and sp are that function's
/// Rust locals, out of the restore's reach: the lift names the stack
/// switch it makes as this.
pub fn context_restore(i: &Instr) -> bool {
    context_block(i, true).is_some()
}

/// Every function's summary, by entry.
#[derive(Clone, Debug, Default)]
pub struct Summaries {
    pub by_entry: BTreeMap<u32, Summary>,
    /// Runs it took to settle, for the report.
    pub runs: usize,
}

impl Summaries {
    pub fn get(&self, entry: u32) -> Option<&Summary> {
        self.by_entry.get(&entry)
    }

    /// Where `entry`'s parameter `r` comes from at the end of its chain of
    /// callees that pass it on: the function and the read that isn't a
    /// pass-on.
    pub fn root(&self, entry: u32, r: u8) -> Option<(u32, Cause)> {
        let (mut f, mut seen) = (entry, BTreeSet::new());
        loop {
            let c = *self.get(f)?.causes.get(&r)?;
            match c {
                Cause::Callee { callee, .. } if seen.insert(f) => f = callee,
                _ => return Some((f, c)),
            }
        }
    }
}

/// A library routine's summary (`Ctx::library`: libgcc's `__muldf3`,
/// `__divdf3`): two doubles in r0-r3, one back in r0 and r1, r2, r3 and
/// r12 left as nothing defines; r4-r11 and sp kept.
fn library_summary(k: u32) -> Summary {
    let def = Bits {
        entry: false,
        def: true,
        clob: false,
    };
    let clob = Bits {
        entry: false,
        def: false,
        clob: true,
    };
    Summary {
        params: 0xf,
        causes: (0..4).map(|r| (r, Cause::Reads(k))).collect(),
        exit: [def, def, clob, clob, clob],
        returns: true,
        keeps: true,
        ..Summary::default()
    }
}

/// The summaries of `funcs`, which should be every function `ctx` has.
pub fn summarize(ctx: &Ctx, funcs: &[Func]) -> Summaries {
    summarize_with(ctx, funcs, Assume::default())
}

/// [`summarize`], assuming `assume` of indirect calls.
pub fn summarize_with(ctx: &Ctx, funcs: &[Func], assume: Assume) -> Summaries {
    summarize_sets(ctx, funcs, assume, &Sets::new())
}

/// [`summarize_with`], an indirect call in `sets` (by its address) taken
/// to call exactly the functions there: it reads their parameters and
/// leaves what they leave, and what is read after it is read after each.
/// `assume` holds for the rest.
pub fn summarize_sets(ctx: &Ctx, funcs: &[Func], assume: Assume, sets: &Sets) -> Summaries {
    summarize_passing(ctx, funcs, assume, sets, &Passing::default())
}

/// [`summarize_sets`], with what a holes file says of r4–r11's passing
/// ([`Passing`]).
pub fn summarize_passing(
    ctx: &Ctx,
    funcs: &[Func],
    assume: Assume,
    sets: &Sets,
    passing: &Passing,
) -> Summaries {
    summarize_proven(ctx, funcs, assume, sets, passing, &prove(ctx, funcs))
}

/// As `summarize_passing`, with the proof for this same context and functions.
pub(crate) fn summarize_proven(
    ctx: &Ctx,
    funcs: &[Func],
    assume: Assume,
    sets: &Sets,
    passing: &Passing,
    proof: &super::Proof,
) -> Summaries {
    let saves = context_saves(funcs);
    let by_entry: BTreeMap<u32, &Func> = funcs.iter().map(|f| (f.entry, f)).collect();
    let mut sums: BTreeMap<u32, Summary> =
        by_entry.keys().map(|&k| (k, Summary::default())).collect();
    // The library routines the runtime stands in for are leaves of a
    // known convention, never run; the functions inside their code aren't
    // either (a call into one is a hole of its caller's, `Walk`).
    let lib = ctx.library();
    for &k in lib.routines.keys() {
        sums.insert(k, library_summary(k));
    }
    // What another context's jumpers into one need it to give back.
    for (&k, &m) in &passing.foreign_gives {
        if let Some(s) = sums.get_mut(&k) {
            s.gives |= m;
        }
    }
    let mut used: BTreeMap<u32, BTreeMap<(u32, u8), Cause>> = BTreeMap::new();
    let mut hidden: BTreeMap<u32, BTreeSet<(u32, u8)>> = BTreeMap::new();
    // Each function's `bl` callees (a tail call's site is its callee).
    let mut bl: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    // Each function's tail callees and the functions it falls into: they
    // take its own r4-r11.
    let mut jumps: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    // By function, those that jump into it ([`Summary::gives`]).
    let mut jumpers: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    let mut callers: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    // Each function's reads of r4-r11 as they came that make it a taker.
    let mut reads: BTreeMap<u32, Vec<(u32, u8, Via)>> = BTreeMap::new();
    let mut work: VecDeque<u32> = by_entry
        .keys()
        .copied()
        .filter(|&k| !lib.inside(k))
        .collect();
    let mut queued: BTreeSet<u32> = work.iter().copied().collect();
    let mut runs = 0;
    // A run cut short ("didn't settle") isn't monotone in its callees, so
    // in principle two could re-queue each other: a guard.
    let cap = 64 * by_entry.len() + 64;
    while let Some(k) = work.pop_front() {
        queued.remove(&k);
        runs += 1;
        if runs > cap {
            for k in std::mem::take(&mut work) {
                if let Some(s) = sums.get_mut(&k) {
                    s.holes.insert("summaries didn't settle".into());
                    s.stopped = true;
                    s.blind = true;
                    s.lr_returns.clear();
                    s.lr_into.clear();
                }
            }
            break;
        }
        let w: Walk = walk(
            ctx,
            &by_entry,
            by_entry[&k],
            Some(Sum::new(
                &sums,
                assume,
                sets,
                passing,
                &saves,
                &proof.kept,
                sums.get(&k).map_or(0, |s| s.gives),
            )),
        )
        .expect("a summary's run records what the proof fails on");
        let ins = w.ins;
        let mut sum = w.sum.expect("a summary's run");
        // The entry lr's returns and jumps into other functions, known
        // only from a settled run: each pass's state only loses facts, so
        // an exit's last pass, the weakest, decides.
        let settled = !sum.holes.contains("didn't settle");
        let lr_returns: BTreeSet<u32> = if settled {
            sum.rets.difference(&sum.not_rets).copied().collect()
        } else {
            BTreeSet::new()
        };
        let mut lr_into = BTreeMap::new();
        if settled {
            lr_into = std::mem::take(&mut sum.lr_into);
            for &to in &sum.inlined {
                let e = ins.get(&to).is_some_and(|s| s.regs[14] == V::Entry(14));
                *lr_into.entry(to).or_insert(true) &= e;
            }
        }
        let mut returned: BTreeMap<u8, BTreeSet<String>> = BTreeMap::new();
        for &(at, r, via) in &sum.entry_reads {
            let hole = if sum.frames & 1 << r != 0 {
                format!("0x{at:08x}: reads the caller's frame pointer: r{r}")
            } else {
                format!("0x{at:08x}{ENTRY_READ}r{r}{}", via.text())
            };
            match via {
                Via::Ret(x) => {
                    returned.entry(x).or_default().insert(hole);
                }
                _ => {
                    sum.holes.insert(hole);
                }
            }
        }
        for &(at, r) in &sum.masked {
            sum.holes
                .insert(format!("0x{at:08x}: masks away r4-r11's entry bits: r{r}"));
        }
        let exit = sum.exit_bits();
        let params = sum.params.keys().fold(0, |m, &r| m | 1 << r);
        let taking: Vec<(u32, u8, Via)> = sum
            .entry_reads
            .iter()
            .filter(|&&(_, r, via)| !matches!(via, Via::Ret(_)) && sum.frames & 1 << r == 0)
            .copied()
            .collect();
        let takes = taking.iter().fold(0, |m, &(_, r, _)| m | 1 << (r - 4));
        reads.insert(k, taking);
        let new = Summary {
            params,
            causes: sum.params.clone(),
            exit,
            returns: sum.exit.is_some(),
            results: 0,
            read_after: 0,
            passed_after: 0,
            passed_by: BTreeMap::new(),
            read_by: BTreeMap::new(),
            forwarded_after: 0,
            forwards: sum.forwards(),
            keeps: proof.kept.contains(&k),
            changes: sum.changes,
            takes,
            ip: sum.ip,
            gives: sums.get(&k).map_or(0, |s| s.gives),
            passes: sum.passes.clone(),
            holes: sum.holes.clone(),
            stopped: sum.stopped,
            blind: sum.blind,
            hidden_after: 0,
            callees: sum.refs.clone(),
            indirect_sites: sum
                .sites
                .iter()
                .filter(|(_, c)| c.is_none())
                .map(|(&a, _)| a)
                .collect(),
            foreign: sum.foreign.clone(),
            gives_foreign: sums
                .get(&k)
                .map(|s| s.gives_foreign.clone())
                .unwrap_or_default(),
            read_foreign: BTreeMap::new(),
            undefined_reads: sum.undefined.clone(),
            entry_returns: returned,
            // (A run cut short may have returns it didn't see.)
            echoes: sum
                .echo
                .iter()
                .filter(|_| !sum.stopped)
                .flat_map(|e| e.iter().enumerate())
                .filter_map(|(r, e)| match e {
                    Echo::Of(n) => Some((r as u8, *n)),
                    _ => None,
                })
                .collect(),
            lr_returns,
            lr_into,
            lr_left: sum.lr_left.filter(|_| settled && !sum.stopped).unwrap_or(0),
        };
        for &c in &sum.refs {
            callers.entry(c).or_default().insert(k);
        }
        bl.insert(
            k,
            sum.sites
                .iter()
                .filter_map(|(&at, &c)| c.filter(|&c| c != at))
                .collect(),
        );
        jumps.insert(
            k,
            sum.sites
                .iter()
                .filter_map(|(&at, &c)| c.filter(|&c| c == at))
                .chain(sum.falls.iter().copied())
                .collect(),
        );
        used.insert(k, sum.used);
        hidden.insert(k, std::mem::take(&mut sum.hidden));
        let given = std::mem::take(&mut sum.given);
        for &j in &jumps[&k] {
            jumpers.entry(j).or_default().insert(k);
        }
        let old = &sums[&k];
        // What it may change decides what its jumpers hand on to it of
        // what they give (below): they run again when it grows.
        if old.changes != sum.changes {
            for &c in jumpers.get(&k).into_iter().flatten() {
                if queued.insert(c) {
                    work.push_back(c);
                }
            }
        }
        let grew = old.params != new.params
            || old.exit != new.exit
            || old.changes != new.changes
            || old.takes != new.takes
            || old.ip.is_some() != new.ip.is_some()
            || old.echoes != new.echoes
            || old.lr_left != new.lr_left
            || old.returns != new.returns
            || Sum::lost(old) != Sum::lost(&new);
        sums.insert(k, new);
        if grew {
            for &c in callers.get(&k).into_iter().flatten() {
                if queued.insert(c) {
                    work.push_back(c);
                }
            }
        }
        // What a callee gives back of r4–r11 ([`Summary::gives`]): what
        // this run read after a direct call to it; and of what this one
        // gives, what a function it jumps into (a tail call, a fall) may
        // change: this one returns what that one left. A function that
        // gives more runs again: its returns read it.
        let mine = sums[&k].gives;
        let more = given.into_iter().map(|(c, r)| (c, 1u8 << (r - 4))).chain(
            jumps[&k]
                .iter()
                .filter(|j| !passing.replaced.contains(j))
                .map(|&j| (j, mine & (sums.get(&j).map_or(0, |s| s.changes) >> 4) as u8)),
        );
        for (c, m) in more.collect::<Vec<_>>() {
            if let Some(s) = sums.get_mut(&c) {
                if m & !s.gives != 0 {
                    s.gives |= m;
                    if queued.insert(c) {
                        work.push_back(c);
                    }
                }
            } else if passing.foreign_changes.contains_key(&c) {
                // Another context's, jumped into: its own context's
                // summaries give it back ([`Passing::foreign_gives`]).
                let s = sums.get_mut(&k).expect("this run's summary");
                *s.gives_foreign.entry(c).or_default() |= m;
            }
        }
    }
    // A callee of another context's has no summary here: what its
    // caller reads after it goes in the caller's
    // [`Summary::read_foreign`], for the shapes.
    let mut foreign: Vec<(u32, u32, u8)> = Vec::new();
    for (caller, h) in hidden {
        for (c, r) in h {
            if let Some(s) = sums.get_mut(&c) {
                s.hidden_after |= 1 << r;
            } else {
                foreign.push((caller, c, r));
            }
        }
    }
    for (caller, u) in used {
        for ((c, r), cause) in u {
            if let Some(s) = sums.get_mut(&c) {
                if let Cause::Reads(at) = cause {
                    s.read_after |= 1 << r;
                    s.read_by.entry(r).or_insert((caller, at));
                } else {
                    s.passed_after |= 1 << r;
                    s.passed_by.entry(r).or_insert((caller, cause));
                }
            } else {
                foreign.push((caller, c, r));
            }
        }
    }
    for (caller, c, r) in foreign {
        if r < 4
            && let Some(s) = sums.get_mut(&caller)
        {
            *s.read_foreign.entry(c).or_default() |= 1 << r;
        }
    }
    // A value a caller returns unread is read where its callers read it,
    // from a chain that starts at a caller's own instruction (a pass-on
    // read is only as good as the callee's parameter it feeds).
    let mut todo: Vec<(u32, u8)> = sums
        .iter()
        .flat_map(|(&k, s)| {
            let m = s.read_after;
            (0..4u8)
                .filter(move |r| m & 1 << r != 0)
                .map(move |r| (k, r))
        })
        .collect();
    while let Some((f, r)) = todo.pop() {
        let cs: Vec<u32> = sums[&f]
            .forwards
            .get(&r)
            .into_iter()
            .flatten()
            .copied()
            .collect();
        for c in cs {
            if let Some(s) = sums.get_mut(&c)
                && (s.read_after | s.forwarded_after) & 1 << r == 0
            {
                s.forwarded_after |= 1 << r;
                todo.push((c, r));
            }
        }
    }
    for s in sums.values_mut() {
        let read = s.read_after | s.passed_after | s.forwarded_after;
        s.results = s.defines() & read & 0xf;
        // Passed on unset to the next callee isn't enough: a callee's
        // parameters may be more than it uses (Emerald's 0x080e24cc passes
        // the r3 a callee's `pop {r3}; mov r8, r3` left).
        let own = s.read_after | s.forwarded_after;
        for (&r, hs) in &s.entry_returns {
            // One returned exactly as it came is the caller's own read
            // ([`Summary::echoes`]).
            if own & 1 << r != 0 && !s.echoes.contains_key(&r) {
                s.holes.extend(hs.iter().cloned());
            }
        }
    }
    // A function that changes r4–r11 and may be called through a pointer:
    // its callers aren't all known, so none can be trusted not to read
    // them. A pointer is the key as a word anywhere in the ROM, but for
    // one a `[[takes]]` names with no call site: the holes file says no
    // pointer call reaches it, and its plain entry stops the program
    // (WarioWare's sound driver's routine 0, whose key two ROM words that
    // aren't pointers hold; unit native/warioware-stop-80f0669).
    let at_sites: BTreeSet<u32> = passing.sites.values().flatten().copied().collect();
    let words: BTreeSet<u32> = sums
        .iter()
        .filter(|(k, s)| s.changes != 0 && !(passing.named.contains(k) && !at_sites.contains(k)))
        .map(|(&k, _)| k)
        .collect();
    if !words.is_empty() {
        // Code not in the ROM (a RAM copy's context): the ones the
        // lift found the ROM points at, else any.
        let found: BTreeSet<u32> = if ctx.base == analysis::program::ROM_BASE {
            ctx.rom
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&w| u32::from_le_bytes(w))
                .filter(|w| words.contains(w))
                .collect()
        } else if let Some(p) = &passing.pointed {
            words.intersection(p).copied().collect()
        } else {
            words
        };
        for k in found {
            sums.get_mut(&k).expect("a summary").holes.insert(format!(
                "0x{k:08x}: changes r4-r11 and may be called through a pointer"
            ));
        }
    }
    // A read of r12 as it came ([`Summary::ip`]) is passed by a direct
    // call and a tail call, never by a pointer call (`call_fn`, a holes
    // file's `[[takes]]` site alike: `Regs::call` zeroes it): hard where a
    // pointer may reach the reader, as for r4–r11.
    let ip: BTreeSet<u32> = sums
        .iter()
        .filter(|(_, s)| s.ip.is_some())
        .map(|(&k, _)| k)
        .collect();
    if !ip.is_empty() {
        let mut found: BTreeSet<u32> = sets
            .values()
            .flatten()
            .filter(|k| ip.contains(k))
            .copied()
            .collect();
        if ctx.base == analysis::program::ROM_BASE {
            found.extend(
                ctx.rom
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&w| u32::from_le_bytes(w))
                    .filter(|w| ip.contains(w)),
            );
        } else if let Some(p) = &passing.pointed {
            found.extend(ip.intersection(p).copied());
        } else {
            found.extend(ip.iter().copied());
        }
        // One a `[[takes]]` names with no site reaching it is only jumped
        // into, its plain entry a stop ([`Passing::named`]): no pointer
        // call reaches it (m4a's IWRAM mixer piece whose key only a word
        // in compressed data holds; native/imperium-first-stops). A site
        // passes r4–r11, not r12.
        let at_sites: BTreeSet<u32> = passing.sites.values().flatten().copied().collect();
        found.retain(|k| !passing.named.contains(k) || at_sites.contains(k));
        for k in found {
            let s = sums.get_mut(&k).expect("a summary");
            let at = s.ip.map_or(k, Cause::at);
            s.holes.insert(format!(
                "0x{at:08x}: reads r12 at entry: a pointer call zeroes it"
            ));
        }
    }
    // An entry read of r4–r11 is a parameter by register. The lift passes
    // it at a `bl` and a tail call or fall (the extended entry, with the
    // caller's registers; one the caller still has as it came is the
    // caller's read too, `Sum::call`), and at the indirect calls a holes
    // file names: soft, `takes r4-r11 from its callers`. Any other way in
    // is `Regs::call`, which zeroes them: an indirect call (one of a
    // complete callee set, or through a pointer: the key as a word in
    // the ROM; a RAM copy's, a word but a constant jump's literal,
    // `Passing::pointed`), hard. One nothing calls is only jumped into, by functions
    // themselves only jumped into (agb's panic paths, discovery's entries
    // inside another function): soft. An entry value returned in r0–r3
    // isn't passed: hard wherever the function is called, or jumped into
    // from one that is, but where it is returned exactly as it came on
    // every return (`Summary::echoes`): every call with a known callee
    // passes it, and the caller's read is its own.
    //
    // A function a pointer call enters that only passes the register on
    // (`…, which 0x… takes`) uses nothing itself: the zero is wrong where
    // it is read, in the reader at the end of the chain of pass-ons. That
    // read is the hard hole, once (`…, zeroed through 0x…`), and the
    // pass-on soft (`passes on r4-r11 a pointer call zeroes`): one hole a
    // reader, as before calls passed registers, not one for every function
    // above it (moonbeam's `setjmp` made 499, before `context_saves`).
    // What the lift passes is as it was: by a `bl`, never by `call_fn`.
    let readers: BTreeSet<u32> = sums
        .iter()
        .filter(|(_, s)| s.holes.iter().any(|h| h.contains(ENTRY_READ)))
        .map(|(&k, _)| k)
        .collect();
    if !readers.is_empty() {
        let mut named: BTreeSet<u32> = passing.sites.values().flatten().copied().collect();
        named.extend(passing.named.iter().copied());
        let mut zeroed: BTreeSet<u32> = sets.values().flatten().copied().collect();
        if ctx.base == analysis::program::ROM_BASE {
            zeroed.extend(
                ctx.rom
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&w| u32::from_le_bytes(w))
                    .filter(|w| sums.contains_key(w)),
            );
        } else if let Some(p) = &passing.pointed {
            zeroed.extend(p.iter().filter(|k| sums.contains_key(k)));
        } else {
            zeroed.extend(sums.keys().copied());
        }
        let mut called: BTreeSet<u32> = bl.values().flatten().copied().collect();
        called.extend(zeroed.iter().copied());
        let mut todo: Vec<u32> = called.iter().copied().collect();
        while let Some(f) = todo.pop() {
            for &c in jumps.get(&f).into_iter().flatten() {
                if called.insert(c) {
                    todo.push(c);
                }
            }
        }
        // The reads at the ends of the chains from each function entered
        // zeroed, and the functions each is zeroed through.
        let mut ends: BTreeMap<(u32, u32, u8, Via), BTreeSet<u32>> = BTreeMap::new();
        // The zeroed functions whose every pass-on has such an end.
        let mut passers: BTreeSet<u32> = BTreeSet::new();
        // (A stand-in's function runs none of its code: its hole is its
        // own, as it was, which the lift leaves out with the function.)
        for &k in readers
            .iter()
            .filter(|k| zeroed.contains(k) && !named.contains(k) && !passing.replaced.contains(k))
        {
            let mut found = Vec::new();
            let mut rooted = true;
            for &(_, _, via) in &reads[&k] {
                let Via::Takes(c, n) = via else { continue };
                let (mut todo, mut seen, mut any) = (vec![(c, n)], BTreeSet::new(), false);
                while let Some((c, n)) = todo.pop() {
                    if !seen.insert((c, n)) {
                        continue;
                    }
                    for &(at, r, via) in reads.get(&c).into_iter().flatten() {
                        match via {
                            _ if r != n => {}
                            Via::Takes(c2, n2) => todo.push((c2, n2)),
                            _ => {
                                any = true;
                                found.push((c, at, r, via));
                            }
                        }
                    }
                }
                rooted &= any;
            }
            if rooted {
                passers.insert(k);
                for end in found {
                    ends.entry(end).or_default().insert(k);
                }
            }
        }
        for k in &readers {
            let s = sums.get_mut(k).expect("a summary");
            s.holes = std::mem::take(&mut s.holes)
                .into_iter()
                .filter_map(|h| {
                    let to = if !called.contains(k) && !named.contains(k) {
                        // Its jumpers' pass-on reads say no more than its own.
                        if h.contains(ENTRY_READ) && h.contains(", which 0x") {
                            return None;
                        }
                        JUMPED_READ
                    } else if h.contains(", returned in r") {
                        ENTRY_READ
                    } else if zeroed.contains(k) && !named.contains(k) {
                        if passers.contains(k) && h.contains(", which 0x") {
                            PASSES_READ
                        } else {
                            ENTRY_READ
                        }
                    } else {
                        TAKES_READ
                    };
                    Some(h.replace(ENTRY_READ, to))
                })
                .collect();
        }
        for ((f, at, r, via), through) in ends {
            // One entered zeroed itself has the read hard already.
            if zeroed.contains(&f) && !named.contains(&f) {
                continue;
            }
            let first = through.first().expect("a function it is zeroed through");
            let more = match through.len() - 1 {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            sums.get_mut(&f).expect("a summary").holes.insert(format!(
                "0x{at:08x}{ENTRY_READ}r{r}{}, zeroed through 0x{first:08x}{more}",
                via.text()
            ));
        }
    }
    for (k, why) in &proof.why {
        if let Some(s) = sums.get_mut(k) {
            s.holes.insert(format!("callee-saves: {why}"));
        }
    }
    Summaries {
        by_entry: sums,
        runs,
    }
}

/// The function a prototype names: the word before its parameters
/// (`GetMonData3` of `u32 GetMonData3(struct Pokemon *mon, …)`).
pub fn proto_name(proto: &str) -> Option<&str> {
    let name = proto[..proto.find('(')?]
        .split_whitespace()
        .next_back()?
        .trim_start_matches('*');
    (!name.is_empty()).then_some(name)
}

/// What a prototype gives the registers: its parameters (bit `n` for rN,
/// r0–r3) and its results (r0, or r0 and r1 for 64 bits; none for a
/// struct returned through a hidden first argument). `None` where a
/// parameter's size can't be read (a struct the map doesn't give).
pub fn proto_regs(m: &SourceMap, proto: &str, name: &str) -> Option<(u8, u16)> {
    let (ret, params) = crate::dwarf::proto_params(proto, name)?;
    let words = |t: &str| -> Option<u32> {
        let t = t
            .split_whitespace()
            .filter(|w| !matches!(*w, "const" | "volatile"))
            .collect::<Vec<_>>()
            .join(" ");
        if t.contains('*') || t.contains('[') || t.contains('(') {
            return Some(1);
        }
        match t.as_str() {
            "void" => return Some(0),
            "u64"
            | "s64"
            | "f64"
            | "double"
            | "long long"
            | "unsigned long long"
            | "long long int"
            | "long long unsigned int" => return Some(2),
            _ => {}
        }
        match m.types.get(&t) {
            Some(d) if d.kind != "enum" => Some(d.size.div_ceil(4)),
            None if t.starts_with("struct ") || t.starts_with("union ") => None,
            _ => Some(1),
        }
    };
    // A struct or union, by tag or typedef.
    let aggregate = |t: &str| {
        let t = t.replace("const ", "").replace("volatile ", "");
        let t = t.trim();
        t.starts_with("struct ")
            || t.starts_with("union ")
            || m.types.get(t).is_some_and(|d| d.kind != "enum")
    };
    let (mut at, mut results) = (0u32, 0u16);
    match words(&ret)? {
        0 => {}
        1 => results = 1,
        2 if !aggregate(&ret) => results = 0b11,
        // Returned in memory, through a hidden first argument.
        _ => at = 1,
    }
    let mut mask = (1u8 << at) - 1;
    for (_, ty) in &params {
        let n = if ty == "..." { 4 } else { words(ty)? };
        for _ in 0..n {
            if at < 4 {
                mask |= 1 << at;
            }
            at += 1;
        }
    }
    Some((mask, results))
}

/// A way a summary disagrees with its prototype.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    /// It reads a register past the prototype's parameters itself.
    ParamRead,
    /// It passes one on to a callee whose summary reads it (at the end of
    /// the chain of callees that pass it on, an instruction reads it).
    ParamCallee,
    /// An indirect call, taken to read r0–r3, reads one (here, or at the
    /// end of a chain of callees that pass it on).
    ParamIndirect,
    /// A BIOS call reads one.
    ParamBios,
    /// A caller's own instruction reads a register after it that the
    /// prototype doesn't return.
    ResultReadNotReturned,
    /// A caller passes a register it left, that the prototype doesn't
    /// return, on to a callee whose summary reads it.
    ResultPassedNotReturned,
    /// The prototype returns a register a return path leaves undefined.
    ResultUndefined,
    /// The prototype returns a value and no path returns.
    NeverReturns,
}

impl Category {
    pub const ALL: [Category; 8] = [
        Category::ParamRead,
        Category::ParamCallee,
        Category::ParamIndirect,
        Category::ParamBios,
        Category::ResultReadNotReturned,
        Category::ResultPassedNotReturned,
        Category::ResultUndefined,
        Category::NeverReturns,
    ];

    pub fn text(self) -> &'static str {
        match self {
            Category::ParamRead => "reads a register past its parameters itself",
            Category::ParamCallee => "passes a register past its parameters to a callee",
            Category::ParamIndirect => "an indirect call reads r0-r3 (maybe through callees)",
            Category::ParamBios => "a BIOS call reads a register past its parameters",
            Category::ResultReadNotReturned => "a caller reads a register it doesn't return",
            Category::ResultPassedNotReturned => {
                "a caller passes on or returns a register it doesn't return"
            }
            Category::ResultUndefined => "a return leaves its result undefined",
            Category::NeverReturns => "returns a value but never returns",
        }
    }
}

/// One function's summary against its prototype.
#[derive(Clone, Debug)]
pub struct Verdict {
    pub entry: u32,
    pub name: String,
    pub proto: String,
    /// The prototype's parameters and results ([`proto_regs`]).
    pub dwarf: (u8, u16),
    /// Each disagreement and what it is, in words.
    pub why: Vec<(Category, String)>,
}

/// Summaries against prototypes, over the functions both have.
#[derive(Clone, Debug, Default)]
pub struct Comparison {
    pub agree: Vec<Verdict>,
    pub disagree: Vec<Verdict>,
    /// Summarized functions the map gives no prototype for.
    pub no_proto: usize,
    /// Prototypes [`proto_regs`] can't read.
    pub unreadable: usize,
}

fn regs(m: u16) -> String {
    let v: Vec<String> = (0..16)
        .filter(|r| m & 1 << r != 0)
        .map(|r| format!("r{r}"))
        .collect();
    if v.is_empty() {
        "none".into()
    } else {
        v.join(",")
    }
}

/// Agree means the summary's parameters are among the prototype's, what
/// callers read after it is among what it returns, and it defines what
/// the prototype returns on every return.
pub fn compare(sums: &Summaries, m: &SourceMap) -> Comparison {
    let mut out = Comparison::default();
    for (&k, s) in &sums.by_entry {
        let Some(item) = m.functions.get(&k) else {
            out.no_proto += 1;
            continue;
        };
        let Some(proto) = &item.proto else {
            out.no_proto += 1;
            continue;
        };
        let Some((dp, dr)) = proto_regs(m, proto, &item.name) else {
            out.unreadable += 1;
            continue;
        };
        let mut why = Vec::new();
        for (&r, &c) in &s.causes {
            if dp & 1 << r != 0 {
                continue;
            }
            let (cat, text) = match c {
                Cause::Reads(at) => (Category::ParamRead, format!("r{r} read at 0x{at:08x}")),
                Cause::Callee { callee, at } => {
                    let root = sums.root(callee, r);
                    let cat = match root {
                        Some((_, Cause::Indirect(_))) => Category::ParamIndirect,
                        Some((_, Cause::Bios { .. })) => Category::ParamBios,
                        _ => Category::ParamCallee,
                    };
                    let text = match root {
                        Some((f, c)) => format!(
                            "r{r} passed to 0x{callee:08x} at 0x{at:08x}; from 0x{f:08x}'s {c:x?}"
                        ),
                        None => format!("r{r} passed to 0x{callee:08x} at 0x{at:08x}"),
                    };
                    (cat, text)
                }
                Cause::Indirect(at) => (
                    Category::ParamIndirect,
                    format!("r{r} at the indirect call at 0x{at:08x}"),
                ),
                Cause::Bios { n, at } => (
                    Category::ParamBios,
                    format!("r{r} read by swi 0x{n:02x} at 0x{at:08x}"),
                ),
            };
            why.push((cat, text));
        }
        let extra = s.read_after & !dr;
        if extra != 0 {
            why.push((
                Category::ResultReadNotReturned,
                format!("callers read {} after it", regs(extra)),
            ));
        }
        let extra = s.forwarded_after & !(s.read_after | s.passed_after) & !dr;
        if extra != 0 {
            why.push((
                Category::ResultPassedNotReturned,
                format!("callers return {} from it as their own result", regs(extra)),
            ));
        }
        let extra = s.passed_after & !s.read_after & !dr;
        if extra != 0 {
            let how: Vec<String> = s
                .passed_by
                .iter()
                .filter(|&(&r, _)| extra & 1 << r != 0)
                .map(|(&r, &(caller, c))| {
                    let root = match c {
                        Cause::Callee { callee, .. } => sums.root(callee, r),
                        _ => Some((caller, c)),
                    };
                    match root {
                        Some((f, rc)) if rc != c => {
                            format!("r{r} by 0x{caller:08x}'s {c:x?}, from 0x{f:08x}'s {rc:x?}")
                        }
                        _ => format!("r{r} by 0x{caller:08x}'s {c:x?}"),
                    }
                })
                .collect();
            why.push((
                Category::ResultPassedNotReturned,
                format!(
                    "callers pass {} on after it: {}",
                    regs(extra),
                    how.join("; ")
                ),
            ));
        }
        if dr != 0 && !s.returns {
            why.push((Category::NeverReturns, "no path returns".into()));
        } else if dr & !s.defines() != 0 {
            why.push((
                Category::ResultUndefined,
                format!("{} not defined on every return", regs(dr & !s.defines())),
            ));
        }
        let v = Verdict {
            entry: k,
            name: item.name.clone(),
            proto: proto.clone(),
            dwarf: (dp, dr),
            why,
        };
        if v.why.is_empty() {
            out.agree.push(v);
        } else {
            out.disagree.push(v);
        }
    }
    out
}
