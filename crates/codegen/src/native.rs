//! The stage-A lifter (`docs/native-port-design.md`, sections 1-6, stage
//! A; unit `native/lift-stage-a`): a whole program printed from the IR as
//! plain Rust over byte RAM and the hardware library, with no `Machine`,
//! no CPU, no cycles.
//!
//! **Map of this file**, in order (search for the names; how a concern
//! owned elsewhere works is that module's doc):
//!
//! 1. The prelude: [`PRELUDE`] (`native/prelude.rs`, hand-written, in
//!    every lifted crate) and [`prelude`], which swaps in
//!    `native/prelude_packed.rs` at `--layout packed`; `BIOS`, the
//!    `swi`s it has.
//! 2. The holes file and the lift's output: [`Holes`] (stand-ins, jump
//!    targets, `[[copy]]`s as [`SeenCopy`], names, the planted controls'
//!    and old behaviours' flags), [`Hole`], [`Lifted`].
//! 3. [`lift`], the driver, in its order: discovery's gaps decoded
//!    (`missing`, `force_code`); the overlays and the holes file's copies;
//!    one `Code` per context (`code`: functions, summaries, frames); RAM
//!    globals carved (`const_access`, `computed_ram`, then
//!    [`globals::Globals::carve`]); ROM's objects (`computed_rom`, then
//!    [`rom_data::RomData::carve`]); shapes (`shapes_of`); the
//!    function-address flow (`fn_ins`, `fn_flow`, `pass_cache`, `literal`)
//!    and the heap's ([`heap::follow`]); each
//!    function printed (a stand-in's text, else `FnPrinter::print`);
//!    `FNS`, `ENTRY`, `Ram` and the split into files
//!    ([`modules::split`]); the report (hard holes, `Soft`, frames) and
//!    the [`metrics`].
//! 4. `FnPrinter`, one function's Rust: `print` (signature, locals, the
//!    block loop, and `unpack`: the extended entry's registers its code
//!    reads as they came); `dead_writes` (liveness: the writes left out,
//!    and those only their block reads, printed as `let`s that `reg`
//!    reads); `block` (a block's IR as statements: memory accesses,
//!    typed fields via `typed_as`, `bank_sp(g, r13)` before I/O stores
//!    but where the bank already holds it (`redundant_banks`); `count`
//!    tallies each access for the metrics; `used` drops what nothing
//!    printed needs); stack locals (`local`, `declare_locals`, `flush`);
//!    control flow (`goto`, `fall_into`, `call`, `call_then`, `tail`,
//!    `ret`, and `exit`: branches, calls by value, `swi`, idle and spin
//!    loops).
//! 5. Free helpers: `dyn_targets` (a jump by value's known targets);
//!    signatures from a [`Shape`] (`plain`, `ret_ty`, `tuple`,
//!    `lhs`, `args`); locals' text (`local_addr`, `local_read`,
//!    `local_write`); IR to Rust (`expr`, `konst`, `pure`,
//!    `dead_addresses`, `v`, `flag`, `shift`). Then the tests.
//!
//! Elsewhere: what each function's parameters and results are,
//! [`shape`]; frames, escaping slots and which become locals, [`frame`];
//! function addresses and callee sets, [`fnref`]; RAM's globals, `pin`
//! and `ix`, both layouts, [`globals`]; ROM's objects as typed statics,
//! the prelude's `rom_at` and `rix`, [`rom_data`]; heap pointers as `Ref<T>`, the
//! prelude's `Game::at`, [`heap`]; accesses as the names files' named
//! fields, [`fields`]; metric names and bars,
//! [`metrics`]; the crate's files, [`modules`]; functions and data by the
//! names file's names, [`named`]; register locals and parameters by
//! their DWARF variables' names, [`local_names`]; `lift-check.toml`'s
//! programs, [`lift_check`]. A function's blocks and IR come from
//! [`crate::func`], its summary from [`crate::saves`].
//!
//! What each function becomes:
//!
//! - `fn f_<key>(g: &mut Game, sp: u32, a0: u32, a1: u32) -> Result<u32, Exit>`:
//!   its parameters and results from the summaries
//!   ([`crate::saves::summarize`]; [`shape`], unit `native/lift-params`),
//!   the stack pointer as a parameter, `Exit` passed up from the waits
//!   with `?`; `a_<key>`, its adapter, takes and gives all of r0-r3, for
//!   `call_fn`, printed only for a function a pointer can reach (`FNS`'s,
//!   or a stand-in calls it by name). A function whose summary has a hole (or rests on a
//!   callee's that stopped) keeps stage A's four-register form,
//!   `f_<key>(g, sp, a: [u32; 4]) -> Result<[u32; 4], Exit>`, with the
//!   summary printed above it. One that can't exit, itself or through a
//!   callee (no wait, `call_fn` or BIOS call on any path), returns its
//!   value with no `Result`, and its calls have no `?` ([`no_result`],
//!   unit `native/lift-no-exit-result`); its adapter, or for a
//!   four-register one a closure in `FNS`, takes it in `Ok`.
//! - Registers and NZCV are Rust locals; each block's IR values are `let`s.
//!   A write of one nothing reads after it is left out ([`live`], unit
//!   `native/lift-dead-writes`: a return reads its results, a call its
//!   parameters, a fall into another function everything). A pure value
//!   used once, or a constant, prints inside its use where nothing
//!   between writes what it reads (unit `native/lift-inline-temps`).
//!   r4-r11 outlive a call because callees keep them, or change only
//!   what no caller reads (the summaries' `keeps` and `changes`; a
//!   function that breaks that, `analysis::holes::SUMMARY_HARD`, is a
//!   hard hole).
//! - The extended entry, `x_<key>(g, Regs)`, takes every register and
//!   flag, and `f_<key>` above is then a call into it with r4-r12 and the
//!   flags zero and `lr` [`RET`] (or, where the body is `f_`'s, unit
//!   `native/lift-register-locals`, `x_` is a call into `f_`). A fall or jump into another function's
//!   entry (or a call's return into one) runs on in its `x_` with this
//!   one's registers and flags, as the hardware does (unit
//!   `native/lift-fallthrough`). One entry where one is enough (unit
//!   `native/lift-one-entry`, [`one_entry`]): `x_` only for a function
//!   something falls, jumps or calls into so, one that takes r4-r11 from
//!   its callers, or a named one (a backtrace finds it by `x_`'s key);
//!   else the body is `f_`'s own (its registers `Regs::call`'s where it
//!   was `x_`'s).
//! - A function that reads one of r4-r11 as it came (a parameter by
//!   register: hand-written code's, or agbcc's word built in an unset
//!   register and stored) takes it from its callers
//!   ([`crate::saves::Summary::takes`], unit `native/metroid-entry-reads`):
//!   a direct call is its `x_` with r0-r3 and the caller's own of those
//!   registers ([`taking`]), and a caller that still has one as it came
//!   takes it in turn. A pointer call can't (`call_fn` passes r0-r3): the
//!   read its zeroes reach is a hard hole unless the holes file names the
//!   indirect calls that reach the function (`[[takes]]`,
//!   [`Holes::takes`]), which then pass it theirs (none, `sites = []`,
//!   for code only jumped into: a jump passes every register). Its `f_`
//!   stops the program, so no call runs it on zeroes. A RAM copy's
//!   function whose key the ROM holds only as a constant jump's literal
//!   (m4a's mixer, from `SoundMain`'s `bx r3`) needs no `[[takes]]`: no
//!   pointer reaches it ([`jump_literals`]; unit
//!   `native/ram-copy-jump-only`), and a jumper that hands on a register
//!   it reads as it came takes it from its callers in turn
//!   ([`Passing::foreign`], unit `native/ram-jump-passes-regs`). So does
//!   a call into another context's function, direct (a constant call into
//!   a RAM copy) or at a `[[takes]]` site (Minish Cap's IWRAM entity loop
//!   calling its ROM NPC updater): the contexts' summaries run to a
//!   fixpoint with each other's takers (unit
//!   `native/lift-takes-across-copies`). A context save
//!   (`setjmp`'s `stm`, `saves::summary`'s `context_saves`) is no read.
//! - A function's blocks are printed from the structuring plan
//!   ([`crate::plan`], as the mod view's structured codegen has it; unit
//!   `native/lift-structured`): labeled `loop`s and blocks, a jump to a
//!   block a `continue`, a `break`, a fall-through or the block's code
//!   inline, an irreducible region a `loop { match b }` of its own.
//!   Joins print as the code after an `if`, a `match` or a loop (unit
//!   `native/lift-join-shape`): a labelled block nothing breaks out of
//!   prints bare; a `break` to where falling off goes is left out (an
//!   arm's last), takes a loop's label (out of the loop), or makes the
//!   guarded exit an `if` whose `else` is the rest of its block; arms of
//!   the same code are one; a labelled block whose body falls off at one
//!   arm alone takes the code after it into that arm; a compare tree's
//!   later blocks print nothing in the arms (else they print once, as a
//!   `match` of their own). A jump through a closed table of the
//!   cartridge ROM matches on its index (the value before it, where the
//!   index is that less its first case; the register plus that case,
//!   `match r0.wrapping_add(0x3)`, where the compare's block took it
//!   off, readable/table-offset-other-block), each arm's pattern the cases
//!   whose entries hold its target, in case order
//!   ([`FnPrinter::table_cases`], readable/jump-table-cases), as a C
//!   `switch` reads; another indirect jump on its target's key. A
//!   `match` on a value that takes a family of named values (a field's
//!   or global's, an enum parameter's, through the registers that carry
//!   it) names its cases so, `PEN_HOLD =>` ([`FnPrinter::value_family`],
//!   readable/switch-case-names). A constant written to a register or
//!   stored to a frame slot prints by name where the value goes to a
//!   return, a call or a variable of a known family
//!   ([`FnPrinter::write_family`], readable/constants-assigned-by-name). A function the plan doesn't take (a block no printed jump reaches, one
//!   nested too deep) stays a whole `loop { match b }` over local labels
//!   (0 the entry). The text is then indented 4 spaces a brace level
//!   ([`indent`], unit `native/lift-indent`). Each block starts with `pc` (prelude) of its guest
//!   address, which a stop names (unit `native/first-stop-guest-pc`:
//!   compiled code keeps no other pc): `runtime::guest_pc::set` in a build
//!   with the crate's `guest-pc` feature (`just lift`'s, the checks'),
//!   nothing in a plain one (unit `native/lift-one-entry`). The printer
//!   prints them; [`pc_marks`] takes them out of src/ into `pcs.txt`, and
//!   the crate's build script puts them back in a `guest-pc` build; calls are Rust calls; a return is a jump to the value
//!   `lr` held on entry, [`RET`] (prelude), told by value since compiled
//!   code moves it through the stack.
//! - Memory is `ld8/16/32` and `st8/16/32` over `Game::ram` (EWRAM then
//!   IWRAM, as bytes), the library's I/O registers (`Hw::read16` and
//!   `write16`), its palette, VRAM and OAM, and the ROM's bytes. A RAM
//!   access at a constant address is a typed global's field instead
//!   (`g.ram.d_02000100`, [`globals`]): `Game::ram` is a `Ram` struct of
//!   them at the guest's offsets, which derefs to the bytes (`--layout
//!   guest`), or in the lifter's order with the rest of RAM as bytes,
//!   each byte found by its offset (`--layout packed`, the play layout).
//! - Stack slots whose address doesn't escape ([`frame`]) are Rust locals,
//!   `l<bytes below the entry sp>`: a `u32` for an aligned word only ever
//!   accessed whole, else bytes (unit `native/frame-locals`); escaping
//!   slots stay IWRAM bytes, and sp is still passed. A value nothing
//!   printed uses (the address of an access to a local) isn't printed.
//! - BIOS calls are the library's ([`BIOS`] lists them): the waits
//!   (`IntrWait`, `VBlankIntrWait` as `hw::halt` until the game's handler
//!   sets the flag; `Halt`, `Stop`), `CpuSet`, `CpuFastSet` and LZ77 with
//!   their time (`hw::spend`), RL, `Div`, `Sqrt`, `ArcTan2`, `SoundBias`,
//!   `MidiKey2Freq`, `MultiBoot` (unit `native/lift-bios-calls`),
//!   `BgAffineSet`, `ObjAffineSet` (unit `native/lift-bios-affine`).
//! - An idle loop's back edge calls `hw::idle`, its way out (the branch
//!   not taken, an exit of its own: `Ctx::with_idle_exits`)
//!   `hw::idle_exit`, a spin loop's back edge `hw::spin_at` (`analysis::idle`,
//!   `runtime::spins`, as the play build's `--timing native` marks them).
//! - Function pointers are their keys (ROM or IWRAM address, Thumb bit):
//!   `call_fn` (prelude) looks them up in `FNS`; a RAM key that isn't
//!   there but holds one of the flash save library's stack routines is
//!   that routine's `hw::flash` call (unit `native/lift-flash-routines`).
//!   [`fnref`] follows every function
//!   address to its uses and reports the ROM words dense IDs could rewrite
//!   and each indirect call's callees (unit `native/fnref-flow`). At
//!   `--fn-ids dense` (unit `native/fnref-dense`, [`dense_ids`]) a
//!   function every address of which it proved is an ID from 1 instead,
//!   in the crate's copy of the ROM and in the code's constants, which
//!   `call_fn` finds in `DENSE`; the rest keep their keys (`--fn-ids rom`,
//!   the default and the native check's, keeps every key). An
//!   indirect call whose callee set is complete is summarised as calling
//!   exactly those (the summaries run again with the sets,
//!   [`crate::saves::summarize_sets`]), and passes `call_fn` only what
//!   they read, taking back what they may change ([`call_fn_args`]; unit
//!   `native/indirect-call-args`); an incomplete one passes all four.
//!
//! **Holes.** A function the lift can't print is a hard hole, named, and
//! the lift fails (and the crate, which gets a `compile_error!` for it),
//! unless the game's holes file gives a stand-in or, for an unresolved
//! jump, its targets ([`Holes`]):
//!
//! - CPU state: `mrs` and `msr` outside the reset and the IRQ wrappers
//!   (theirs are printed: [`PsrFns`]), user-bank transfers, exception
//!   returns, stack switches ([`Frame::switches`]: a task switcher's, which a stand-in
//!   runs on the prelude's host coroutines, `task_resume`; but a context
//!   restore some save matches, `longjmp`'s, which unwinds to the caller of
//!   `setjmp`, and one that loads sp and pc from a block a save filled,
//!   which unwinds to the frame that saved it: [`longjmp`]);
//! - an indirect jump Recovery didn't resolve;
//! - a BIOS call the prelude doesn't have;
//! - an undefined instruction, a jump to no code (but a compiler's trap,
//!   `udf #255` and the like, which the lift prints as a `panic!`: modern
//!   GCC ends a path it proved dereferences null with one);
//! - a function that returns without keeping r4-r11 and sp.
//!
//! Soft holes (counted in the report): every RAM access but the globals'
//! and the stack locals' is bytes, every pointer a guest address, every
//! ROM read at run time.

use crate::func::{Ctx, ExitInfo, Func, Idle, Plan, build_func, exits, key, successors};
use crate::plan;
use crate::saves::{Assume, Passing, Proof, Sets, Summaries, Summary, prove, summarize_proven};
use analysis::discovery::{self, Discovery};
use analysis::ir::{BinOp, BitOp, Exit, Inst, Op, ValueId};
use analysis::program::ROM_BASE;
use analysis::vsa::func::JumpRes;
use armv4t::sem::{Flag, PsrMask, ShiftType, Width};
use frame::{Frame, Kind, Local};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

pub mod aligned;
pub mod arm_values;
pub mod banks;
pub mod bitfields;
pub mod bounds;
pub mod casts;
mod chains;
pub mod clones;
pub mod collapse;
pub mod cond;
pub mod counted;
pub mod cut;
pub mod field_base;
pub mod fields;
pub mod find_field;
pub mod find_route;
pub mod first_stop;
pub mod flag_gives;
pub mod fn_check_names;
pub mod fnref;
pub mod fold;
pub mod frame;
pub mod globals;
pub mod heap;
pub mod helpers;
pub mod indent;
pub mod joins;
pub mod lent_types;
pub mod lift_check;
pub mod live;
pub mod local_names;
pub mod longjmp;
pub mod metrics;
pub mod modules;
pub mod named;
pub mod narrow;
pub mod param_copies;
pub mod pass_cache;
pub mod pc_marks;
pub mod protos;
pub mod proven_types;
pub mod ref_binds;
pub mod ref_params;
pub mod ref_results;
pub mod reg_facts;
pub mod reg_split;
mod regions;
pub mod rom_data;
pub mod shape;
pub mod signed;
mod stack_cursor;
pub mod switch;
mod syntax;
mod temps;
pub mod text_statics;
pub mod unread;
pub mod value_names;
pub mod writes;

use globals::{Globals, Layout, Obj, Place};
use metrics::{Metrics, Where};
use rom_data::RomData;
use shape::{Shape, Shapes};

/// What starts a comment giving the text a constant points at
/// ([`Holes::text`]): `// text: sFileScreenTextPointers[2] …: ["Start
/// Game", …]`. Not lifted code: `lines` leaves these lines out.
pub const TEXT_NOTE: &str = "// text: ";

/// Whether a printed line is a source line's comment ([`Holes::lines`]):
/// `// c/switch/main.c:42`, one word ending in `:<line>`. Not lifted code:
/// `lines` leaves these out, `line_notes` counts them.
pub fn is_line_note(l: &str) -> bool {
    l.trim_start()
        .strip_prefix("// ")
        .filter(|r| !r.contains(char::is_whitespace))
        .and_then(|r| r.rsplit_once(':'))
        .is_some_and(|(f, n)| {
            !f.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
        })
}

/// `text` (a function's, indented) without its source lines' comments
/// that have no statement under them (readable/lift-empty-source-comments):
/// one whose next line is another such comment (the printer keeps the
/// last of several before one statement, and a later pass may drop the
/// statement one stood above: an unread copy, a frame save) or closes a
/// block (`}`, `} else {`), a branch printing as the block's shape. A
/// block marker (`pc(0x…);`, out of the text later) is no statement.
/// `GBAA_BARE_NOTES=off` keeps them, to measure against.
pub fn drop_bare_notes(text: &str) -> String {
    if std::env::var_os("GBAA_BARE_NOTES").is_some_and(|v| v == "off") {
        return text.to_string();
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let marker = |l: &str| {
        let t = l.trim();
        t.starts_with("pc(0x") && t.ends_with(");") && !t.contains(' ')
    };
    let mut out = String::with_capacity(text.len());
    for (i, l) in lines.iter().enumerate() {
        if is_line_note(l.trim_end_matches('\n')) {
            let next = lines[i + 1..]
                .iter()
                .map(|n| n.trim())
                .find(|n| !n.is_empty() && !marker(n));
            if next.is_some_and(|n| n.starts_with('}') || is_line_note(n)) {
                continue;
            }
        }
        out.push_str(l);
    }
    out
}

/// The `[lines]` rows of `map` that start a source line, as `file:line`
/// by address ([`Holes::lines`]): a row whose text is its predecessor's
/// (the same line again, as GCC's row per instruction) is left out. A row
/// with no file takes the source file of the function holding it; one
/// with neither is left out.
pub fn line_starts(map: &crate::names::SourceMap) -> BTreeMap<u32, String> {
    let mut out = BTreeMap::new();
    let mut last: Option<String> = None;
    for (&a, l) in &map.lines {
        let file = l.file.as_deref().or_else(|| {
            let (&k, f) = map.functions.range(..=a | 1).next_back()?;
            let start = k & !1;
            let inside = f.size.is_none_or(|n| u64::from(a - start) < n.max(1));
            f.src.as_deref().filter(|_| inside)
        });
        let Some(file) = file else {
            last = None;
            continue;
        };
        let t = format!("{file}:{}", l.line);
        if last.as_ref() != Some(&t) {
            out.insert(a, t.clone());
        }
        last = Some(t);
    }
    out
}

/// The prelude every lifted crate starts with, at the guest layout.
pub const PRELUDE: &str = include_str!("native/prelude.rs");

/// The per-function check's driver (`gbaa-lift --fn-check`), written into
/// a checked lift as `src/fn_check.rs`.
pub const FN_CHECK_DRIVER: &str = include_str!("native/fn_check.rs");

/// What the play layout (`--layout packed`) puts in place of the
/// prelude's guest-layout `Ram` code ([`GUEST_RAM`] to [`GUEST_RAM_END`]).
const PACKED_RAM: &str = include_str!("native/prelude_packed.rs");
const GUEST_RAM: &str = "// `Ram` (printed after the prelude) is EWRAM and IWRAM byte for byte:";
const GUEST_RAM_END: &str = "/// The handler the game stored at";

/// The prelude for `layout`.
pub fn prelude(layout: Layout) -> String {
    match layout {
        Layout::Guest => PRELUDE.to_string(),
        Layout::Packed => {
            let (a, b) = (
                PRELUDE
                    .find(GUEST_RAM)
                    .expect("the guest layout's Ram code"),
                PRELUDE.find(GUEST_RAM_END).expect("irq_entry"),
            );
            format!("{}{PACKED_RAM}{}", &PRELUDE[..a], &PRELUDE[b..])
        }
    }
}

/// The BIOS calls the prelude has, the list `gbaa-holes` counts the rest
/// by.
use analysis::holes::NATIVE_BIOS as BIOS;

/// The printed test of an `[[open_bus]]` load's address `a` ([`Holes::open_bus`]):
/// unmapped, at or above 0x10000000 or between the BIOS's 16 KiB and EWRAM
/// (WarioWare's sound driver mixing a voice whose sample pointer is
/// garbage; unit native/warioware-stop-80f0669).
const OPEN_BUS: &str = "a >> 28 != 0 || (0x4000..0x0200_0000).contains(&a)";

/// What the game's holes file (`holes/<game>.toml`) gives: hand-written
/// stand-ins for functions, and targets for unresolved jumps.
#[derive(Clone, Debug, Default)]
pub struct Holes {
    /// By function key: the Rust that replaces it (a `pub fn f_<key>` of
    /// the lifted signature), and why. The lift reads it with the names
    /// files' names it uses as keys and addresses ([`named::resolve`]).
    pub standins: BTreeMap<u32, (String, String)>,
    /// The stand-ins that read their caller's return address (`lr =
    /// true`): each call sets `Game::lr` to it (the `bl`'s `r14`) first,
    /// as a task switcher's yield stores it for the task's resume.
    pub lr: BTreeSet<u32>,
    /// The stand-ins that say what they pass sp on to (`sp_to = [0x…]`):
    /// they keep no frame, and their code calls only these with sp, as it
    /// came, so they need sp exactly only where these do (`exact_sp`;
    /// native/lift-frame-exact-irq-reach). Any other stand-in needs it.
    pub sp_to: BTreeMap<u32, Vec<u32>>,
    /// By the jump's instruction address: its targets (keys), and why.
    pub jumps: BTreeMap<u32, (Vec<u32>, String)>,
    /// Function starts only data reaches (`[[roots]] keys = [0x…], why =
    /// "…"`): a callback in a ROM struct that discovery's pointer scan
    /// doesn't rank as code (Emerald's tileset init callbacks), as
    /// `gbaa-holes` counts its run's calls through a register to code
    /// discovery lacked. By key (interworking form, in ROM), and why. They
    /// join discovery's first descent ([`discovery::discover_with`]), so
    /// the lift has them as functions where the play build would hand them
    /// to its interpreter, and `FNS` has them: a pointer reaches each,
    /// though the function-address flow may miss how the code makes it.
    pub roots: BTreeMap<u32, String>,
    /// By function key: the indirect calls (their addresses) that reach a
    /// function reading one of r4-r11 as it came, and why (`[[takes]]
    /// entry = 0x…, sites = [0x…], why = "…"`): each passes it the
    /// caller's ([`crate::saves::Passing`]), and its plain entry stops the
    /// program, so a pointer call the file doesn't name can't run it on
    /// zeroes. With no sites (`sites = []`) no pointer call reaches it:
    /// code only jumped into, which gets the jumper's registers.
    pub takes: BTreeMap<u32, (Vec<u32>, String)>,
    /// Code the game copies to RAM itself that discovery's static copies
    /// don't have (by DMA, by its own loop, through a pointer):
    /// `[[copy]] src = 0x…, dst = 0x…, len = 0x…, roots = [0x…], why = "…"`
    /// in the holes file, as `gbaa-holes` prints its run's copies
    /// (`analysis::holes::ram_copies`, native/lift-ram-copies). Each is
    /// discovered at `dst` from `roots` (keys) and lifted as a static copy
    /// is, its functions at their RAM keys. One that overlaps a static copy
    /// or an earlier one, leaves the ROM or its RAM region, or has a root
    /// outside it is a hard hole.
    pub copies_seen: Vec<SeenCopy>,
    /// RAM the game keeps stacks in outside IWRAM (`[[stack]] start =
    /// 0x…, end = 0x…, why = "…"`): a task switcher's stacks (Kirby -
    /// Nightmare's in EWRAM). The lift doesn't use them; the native check
    /// (`route-check --native`) skips them as it skips IWRAM's stack, and
    /// fails unless every `sp` outside IWRAM the play build's interpreter
    /// saw lies in one (`start..=end`, an empty stack's `sp` its end).
    pub stacks: Vec<SeenStack>,
    /// RAM whose bytes the game writes but never reads, so they may hold
    /// anything (`[[garbage]] start = 0x…, end = 0x…, why = "…"`): a
    /// struct's padding that a whole-struct copy carries along with a
    /// stack's leftovers (Emerald's text printers'). The lift doesn't use
    /// them; the native check (`route-check --native`) skips them and
    /// prints that it does. Each lies in EWRAM or IWRAM.
    pub garbage: Vec<SeenGarbage>,
    /// Loads the game makes of unmapped memory (`[[open_bus]] at = 0x…,
    /// why = "…"`, by the load's instruction address): a lookup through a
    /// table entry that isn't a pointer, which the hardware answers with
    /// open bus, the last prefetched opcode. Each prints 0 where the
    /// address is unmapped ([`OPEN_BUS`]: at or above 0x10000000, or past
    /// the BIOS below EWRAM), the plain load elsewhere: the
    /// play build's open bus at `--timing native`, the native check's
    /// reference, whose interpreter keeps it only at the other timings and
    /// whose compiled code never sets it. One that names no load is a hard
    /// hole.
    pub open_bus: BTreeMap<u32, String>,
    /// A check's planted wrong store (`gbaa-lift --plant AT`): the store
    /// of the instruction at this address stores its value plus one, which
    /// the native check must catch.
    pub plant: Option<u32>,
    /// `--plant`'s store in a checked function's reference too
    /// (`gbaa-lift --plant-reference`): a planted wrong lift, which only
    /// the interpreter, the check's second reference, can catch.
    pub plant_reference: bool,
    /// The per-function check runs the interpreter as a second reference
    /// every this many compared runs (`gbaa-lift --interp-every N`; 0,
    /// never; unit `native/fn-check-interp`).
    pub fn_check_interp: u32,
    /// Stage A's old fall into another function (`gbaa-lift
    /// --fall-as-tail-call`): a tail call through its plain entry, which
    /// starts it with r4-r12 and the flags zeroed (after a call that
    /// returns into one too). The fallthrough check's planted
    /// control (`native/lift-fallthrough`): the native check must catch it
    /// on `agb/native-fallthrough` and `agb/native-entry-jump`
    /// (`native/entry-jump-test-program`).
    pub fall_as_tail_call: bool,
    /// Stage A's old dead writes (`gbaa-lift --keep-dead-writes`): every
    /// write of a register or flag printed, read or not, those nothing
    /// reads counted in `dead_flag_writes` (`native/lift-dead-writes`).
    pub keep_dead_writes: bool,
    /// Stage A's old temporaries (`gbaa-lift --keep-temps`): every IR
    /// value its own `let`, constants included, none printed inside its
    /// use (`native/lift-inline-temps`).
    pub keep_temps: bool,
    /// Stage A's old counted loops (`gbaa-lift --no-for-loops`): every
    /// loop a `loop`, none a `for` (`native/lift-for-loops`).
    pub no_for_loops: bool,
    /// Every stack argument in the caller's frame's bytes (`gbaa-lift
    /// --no-stack-params`): no callee takes them as parameters
    /// ([`frame::stack_params`]; readable/lift-stack-args).
    pub no_stack_params: bool,
    /// Every `let` of a value `vN` (`gbaa-lift --no-let-names`), none
    /// named for what it holds ([`value_names`]).
    pub no_let_names: bool,
    /// Every pointer variable `u32` (`gbaa-lift --no-ref-binds`), none
    /// declared the `Ref<T>` its accesses make ([`ref_binds`]).
    pub no_ref_binds: bool,
    /// Register locals stay whole, one local for all their values
    /// (`--no-reg-split`; readable/register-split).
    pub no_reg_split: bool,
    /// Stage A's old IRQs (`gbaa-lift --irq-at-waits`): `Game::cpsr` as
    /// bookkeeping only, so an IRQ due at a wait inside a critical section
    /// runs there, where the hardware holds it until the I bit clears. The
    /// IRQ-hold check's planted control (`native/lift-irq-hold`): the
    /// native check must catch it on `agb/native-irq-hold`.
    pub irq_at_waits: bool,
    /// The old `IME` (`gbaa-lift --ime-at-waits`): a store that sets `IME`
    /// again with an IRQ pending leaves it to the next wait, where the
    /// hardware takes it at once. The IME-release check's planted control
    /// (`native/ime-release`): the native check must catch it on
    /// `agb/native-ime-release`.
    pub ime_at_waits: bool,
    /// Stage A's old call of a function that takes r4-r11 from its
    /// callers (`gbaa-lift --takes-zeroed`): each call that passes them
    /// (a direct call, a `[[takes]]` site) passes zeroes instead, as the
    /// plain entry did, and r12 too ([`Summary::ip`]). The taker check's planted control
    /// (`native/taker-test-program`): the native check must catch it on
    /// `agb/native-takes`.
    pub takes_zeroed: bool,
    /// The old lift of a RAM copy the code patches
    /// (`gbaa-lift --patches-ignored`): no run sees the patches
    /// ([`crate::patches`]), so each copy runs as its ROM bytes. The
    /// planted control of native/lift-patched-iwram-loops: the native
    /// check must catch it on `agb/native-patched-loop`.
    pub patches_ignored: bool,
    /// Stage A's old call of a function that gives r4-r11 back to its
    /// callers (`gbaa-lift --gives-kept`): the caller keeps its own, as
    /// every call did. The planted control of `native/lift-gives`: the
    /// native check must catch it on `agb/native-gives`.
    pub gives_kept: bool,
    /// Each function's prototype as far as its registers, by key: its
    /// parameters and results (bit `n` for rN), from the names files
    /// (`crate::saves::proto_regs`; unit `native/lift-signature-holes`).
    /// A function with one takes its shape from it, unless the summaries
    /// prove it wrong ([`shape`]). Empty with `gbaa-lift
    /// --no-prototype-shapes`: the summaries' shapes alone.
    pub protos: BTreeMap<u32, (u8, u8)>,
    /// The parameters every form of a function's prototype passes, by
    /// key, where the names files give it a form passing fewer than the
    /// rest (`forms`: pret's `GetMonData2` beside `GetMonData3`, r0 and
    /// r1): a register passed on to it there proves no read
    /// ([`shape::Forms`]; readable/lift-proto-two-forms).
    pub proto_forms: shape::Forms,
    /// The wrong-prototype control (`gbaa-lift --plant-proto=KEY`): the
    /// function's prototype, taken unchecked, returns nothing. The native
    /// check must catch it where a caller uses the value.
    pub plant_proto: Option<u32>,
    /// The prototypes a protos file gives (`gbaa-lift --protos`,
    /// [`protos`]; native/lift-proto-overrides), by key, with why: in
    /// [`Holes::protos`] over the names files', and a refusal of one is
    /// a hard hole naming the read.
    pub proto_overrides: BTreeMap<u32, String>,
    /// Those of them taken unchecked (`gbaa-lift --plant-protos=FILE`):
    /// a planted wrong override the native check must catch.
    pub plant_protos: BTreeSet<u32>,
    /// The stand-ins written in their prototype's shape (`[[standin]]
    /// proto = true`): their callers take it ([`shape::Node::standin_shaped`]).
    /// Not under the per-function check, whose wrapper keeps four
    /// registers and enters the stand-in in its shape.
    pub standin_protos: BTreeSet<u32>,
    /// The stack-locals check's planted control (`gbaa-lift --plant-slot
    /// AT`, `native/frame-locals`): the store of the instruction at this
    /// address, which must be to a slot printed as a Rust local, stores
    /// its value plus one. The native check skips the guest stack, so it
    /// must catch this where the slot's value reaches a global.
    pub plant_slot: Option<u32>,
    /// The lent-locals check's planted control (`gbaa-lift --plant-lent
    /// AT`, `native/lift-lent-print`): the store of the instruction at
    /// this address, which must be through a borrowed parameter (a
    /// `Lent`), stores its value plus one; the native check must catch it.
    pub plant_lent: Option<u32>,
    /// The division check's planted control (`gbaa-lift --plant-div=AT`,
    /// `native/lift-libgcc-div`): the call of libgcc's division at this
    /// address (its last instruction: a Thumb `bl`'s second half), which
    /// must print as `/` or `%` ([`FnPrinter::division`]),
    /// gives its value plus one; the native check must catch it.
    pub plant_div: Option<u32>,
    /// The caller-alignment check's planted control (`gbaa-lift
    /// --plant-aligned=KEY`, `native/lift-aligned-params`): the function
    /// at KEY is taken to be passed r0-r3 word-aligned whatever its
    /// callers pass, so a load through one drops its rotate; a guest-pc
    /// build's `ld32`/`ld16` must stop the program where one isn't.
    pub plant_aligned: Option<u32>,
    /// Shadow every stack local in the frame's bytes (`gbaa-lift
    /// --shadow-locals`): a local starts as its bytes, every store to it
    /// writes them too, and every load reads them and prints a line to
    /// stderr (`shadow local:`) where they differ from the local, which
    /// is where something the escape analysis didn't see wrote the frame.
    pub shadow_locals: bool,
    /// The synthetic large lift (`gbaa-lift --copies N`, [`modules`]): the
    /// functions' modules N times over under different names. 0 or 1: once.
    pub copies: usize,
    /// Data names and sizes (0: not known) by guest address, from the
    /// game's names files (`gbaa-lift --names DIR`): a RAM global that
    /// starts at one is named so, else `d_<address>`, and spans a sized
    /// datum an access reaches ([`globals`]).
    pub names: BTreeMap<u32, (String, u32)>,
    /// Function names by key, from the same files: each lifted function's
    /// entry is printed so, and a constant address in a named datum as
    /// its name ([`named`]; unit `native/lift-fn-names`). Not with
    /// `--copies`, whose copies would repeat them.
    pub fn_names: BTreeMap<u32, String>,
    /// Each function's source file by key, from the same files (`src`,
    /// `src/script_pokemon_util.c`): the function goes in that file's
    /// module ([`modules`]; unit `native/lift-modules-by-source`).
    pub fn_srcs: BTreeMap<u32, String>,
    /// The same files' types (`codegen::types`), when they give any: the
    /// report counts the constant RAM accesses that land on a named field
    /// of a typed global ([`typed_fields`]; unit
    /// `native/mirror-katam-names`).
    pub types: Option<std::sync::Arc<crate::types::Types>>,
    /// The same files' types where a field or global takes a family of
    /// their named values (`[values]`): a constant stored to or compared
    /// with one prints as its name (unit `native/lift-value-names`).
    pub values: Option<std::sync::Arc<crate::types::Types>>,
    /// The same files' types, prototypes and DWARF variables: accesses
    /// through a pointer they type print as its named fields ([`fields`];
    /// unit `native/lift-typed-access`). `None`: the files give no types,
    /// or `--no-field-types`.
    pub fields: Option<std::sync::Arc<fields::Maps>>,
    /// The same files' map, where it has a text table (its `[text]`, or
    /// the game's own, `crate::text::Table`): a constant pointing at text,
    /// or at a table of pointers to it, gets a `// text: …` comment above
    /// the statement that uses it, as the mod view's notes
    /// ([`crate::lower::word_note`]; unit `native/lift-text`). Comments
    /// only: `lines` leaves them out, `text_notes` counts them.
    pub text: Option<std::sync::Arc<crate::names::SourceMap>>,
    /// The same files' map, where it has `[locals]` or prototypes: a
    /// function's register locals and parameters take its variables'
    /// names where liveness agrees, else a comment
    /// ([`local_names`]; unit `native/lift-local-names`). `None` with
    /// `--no-local-names`.
    pub dwarf: Option<std::sync::Arc<crate::names::SourceMap>>,
    /// The same files' line table, where they have one: each row that
    /// starts a source line, as `file:line` by its instruction's address
    /// ([`line_starts`]). Its `// c/switch/main.c:42` comment prints above
    /// the statement that instruction starts, as the mod view's `[lines]`
    /// notes (unit `native/lift-line-comments`). Comments only: `lines`
    /// leaves them out, `line_notes` counts them.
    pub lines: BTreeMap<u32, String>,
    /// Literals the text module prints in place of the decoded ones, by
    /// static name (`gbaa-lift --text-edit FILE`; [`text_statics`]): an
    /// editor's edit, made by the lifter, for a mod's check.
    pub text_edits: BTreeMap<String, String>,
    /// A mod's cut functions (unit `native/lift-mod-cut`, [`cut`]): by
    /// key, the Rust that takes the place of the function's whole printed
    /// text (its entries, as `gbaa-lift --cut` cut them), after the names
    /// pass. Unlike a stand-in it keeps the lifted signature, so its
    /// callers are printed as for the lift. From a replace file's
    /// `[[cut]] entry = 0x…, name = "…", file = "src/….rs"`, whose files
    /// `gbaa-lift` reads into here.
    pub cuts: BTreeMap<u32, String>,
    /// The replace file's cut files, by key, relative to it.
    pub cut_files: BTreeMap<u32, String>,
    /// The ROM a replace file's cuts were cut from (`[mod] rom_sha1`).
    pub cut_rom: Option<String>,
    /// The functions whose printed text [`Lifted::cut_texts`] keeps
    /// (`gbaa-lift --cut`).
    pub cut_want: BTreeSet<u32>,
    /// Record each RAM access the lift resolves ([`Lifted::touches`];
    /// `gbaa-lift --find FIELD`, [`find_field`]).
    pub find_touches: bool,
    /// Build the functions and stop: [`Lifted::spans`] and nothing else
    /// (`gbaa-lift --find FIELD --route`, which needs no print).
    pub spans_only: bool,
    /// Where `Ram`'s globals are (`gbaa-lift --layout`): the guest's
    /// offsets, or the play layout's order ([`globals::Layout`]).
    pub layout: Layout,
    /// Function pointers as dense IDs (`gbaa-lift --fn-ids dense`, unit
    /// `native/fnref-dense`): each function whose every address the flow
    /// proved is its index in `DENSE` from 1 ([`dense_ids`]); else (`rom`,
    /// the default and the native check's) every function's ID is its key.
    pub fn_ids_dense: bool,
    /// Why the function addresses aren't followed (`skip_fn_flow = "…"`
    /// in the holes file): [`fnref::follow`] only feeds the report and
    /// stage B's metrics, and on a game it doesn't settle in a session
    /// (Metroid: 68 s a round, rounds growing). `None`: followed.
    pub skip_fn_flow: Option<String>,
    /// The program's allocators, by key (`allocators = [0x…]` in the
    /// holes file; unit `native/fnref-heap-sites`): functions that return
    /// a pointer to memory nothing else points to yet (`malloc`, a
    /// wrapper that zeroes it). The function flow gives each direct call
    /// of one an object of its own ([`fnref::heap_env`]: unless
    /// `GBAA_FNREF_HEAP=0`, when the list isn't looked at).
    pub allocators: BTreeSet<u32>,
    /// Find the hard holes only (`gbaa-lift --holes-only`; the hole
    /// report's lift, native/holes-match-lift): no heap pointers, no
    /// modules, and unless [`Holes::holes_flow`], no function-address
    /// flow. The heap changes no hole. The flow's complete callee sets
    /// can: the second summaries take each such indirect call as calling
    /// exactly those, so a summary hole may rest on one (one each in
    /// Minish Cap and Kirby & the Amazing Mirror, of the corpus). Without
    /// it this is the lift's [`Lifted::holes`] but those, in seconds to a
    /// few minutes; [`Lifted::files`] is empty and the report one line.
    pub holes_only: bool,
    /// The per-function check (`gbaa-lift --fn-check KEY`, unit
    /// `native/fn-check-any`): the functions checked, by key. Each keeps
    /// its replacement (its stand-in; with none, the lift itself, which a
    /// `--plant` in it makes wrong) and gets the lift printed again as the
    /// reference, `ref_f_<key>`; its `f_<key>` runs the check's driver
    /// (`native/fn_check.rs`, the crate's `fn_check.rs`), whose `main`
    /// runs the program headless under the checks.
    pub fn_check: BTreeMap<u32, FnCheck>,
    /// The budgets the holes file records for its stand-ins (`check = {…}`),
    /// which `--fn-check` uses for a function it names.
    pub checks: BTreeMap<u32, FnCheck>,
    /// With [`Holes::holes_only`], follow the function addresses too
    /// (`--flow`): the whole lift's holes exactly, at the flow's cost (up
    /// to about 20 minutes a game).
    pub holes_flow: bool,
    /// The helpers file's `[[helper]]`s (`gbaa-lift --helpers FILE`;
    /// [`helpers`], native/lift-helper-match): each region alike the one
    /// at its `like` site prints as a call of it.
    pub helpers: Vec<helpers::Spec>,
    /// Make every helper's body wrong (`gbaa-lift --plant-helper`), which
    /// the native check must catch.
    pub plant_helper: bool,
    /// The helpers whose own body is checked (`gbaa-lift --fn-check-helper
    /// NAME`, native/fn-check-helper), each with its seed and budget: at
    /// each call the region (`ref_h_<name>`) and the helpers file's body
    /// run from the same state ([`helpers::module`]), in the per-function
    /// check's build. One with no body of its own is a hard hole.
    pub fn_check_helpers: BTreeMap<String, FnCheck>,
    /// The bar past which a repeated region prints as a generated helper
    /// (readable/lift-helper-auto; [`helpers::generate`]): `gbaa-lift`
    /// reads it from lift-check.toml's `[generated_helpers]`. None makes
    /// none.
    pub generated_helpers: Option<helpers::Bar>,
}

/// A checked function's budget (`[[standin]] check = { seed = …, runs =
/// …, digest = "…" }` in the holes file, or `gbaa-lift --fn-check`'s
/// defaults): the seed of its variants, the runs to compare, and the
/// digest of the reference's ends that seed and budget gave, if recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FnCheck {
    pub seed: u64,
    pub runs: u32,
    pub digest: Option<u64>,
}

impl Default for FnCheck {
    fn default() -> FnCheck {
        FnCheck {
            seed: 1,
            runs: 2000,
            digest: None,
        }
    }
}

impl Holes {
    /// Parse a holes file: `[[standin]] entry = 0x…, why = "…", code =
    /// '''…'''` (and `lr = true` for [`Holes::lr`], `proto = true` for
    /// [`Holes::standin_protos`], `sp_to = [0x…]` for
    /// [`Holes::sp_to`], `check = { seed, runs,
    /// digest }` for [`Holes::checks`]), `[[jump]] at = 0x…, targets = [0x…], why = "…"`,
    /// `[[takes]]` ([`Holes::takes`]), `[[roots]]` ([`Holes::roots`]), `[[copy]]` ([`Holes::copies_seen`]),
    /// `[[stack]]` ([`Holes::stacks`]), `[[garbage]]` ([`Holes::garbage`]), `[[open_bus]] at = 0x…, why = "…"`
    /// ([`Holes::open_bus`]), and at the top, `skip_fn_flow =
    /// "why"` and `allocators = [0x…]` ([`Holes::allocators`]).
    pub fn parse(text: &str) -> Result<Holes, String> {
        let t: toml::Table = text.parse().map_err(|e| format!("{e}"))?;
        let mut h = Holes::default();
        let int = |v: &toml::Value, what: &str| -> Result<u32, String> {
            v.as_integer()
                .map(|i| i as u32)
                .ok_or(format!("{what}: not an integer"))
        };
        let str_of = |e: &toml::Table, k: &str| -> Result<String, String> {
            e.get(k)
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .ok_or(format!("missing {k}"))
        };
        for (k, v) in &t {
            if k == "skip_fn_flow" {
                let why = v.as_str().ok_or("skip_fn_flow: not a string (why)")?;
                h.skip_fn_flow = Some(why.to_string());
                continue;
            }
            if k == "mod" {
                let m = v.as_table().ok_or("mod: not a table")?;
                if let Some(r) = m.get("rom_sha1") {
                    let r = r.as_str().ok_or("mod: rom_sha1: not a string")?;
                    h.cut_rom = Some(r.to_string());
                }
                continue;
            }
            if k == "allocators" {
                let list = v.as_array().ok_or("allocators: not a list of keys")?;
                for e in list {
                    h.allocators.insert(int(e, "allocators")?);
                }
                continue;
            }
            let list = v.as_array().ok_or(format!("{k}: not a list of tables"))?;
            for e in list {
                let e = e.as_table().ok_or(format!("{k}: not a table"))?;
                match k.as_str() {
                    "standin" => {
                        let entry = int(e.get("entry").ok_or("standin: missing entry")?, "entry")?;
                        h.standins
                            .insert(entry, (str_of(e, "code")?, str_of(e, "why")?));
                        if let Some(c) = e.get("check") {
                            let c = c.as_table().ok_or("standin: check: not a table")?;
                            let d = FnCheck::default();
                            let num = |k: &str| -> Result<Option<i64>, String> {
                                c.get(k)
                                    .map(|v| {
                                        v.as_integer()
                                            .ok_or(format!("standin: check: {k}: not an integer"))
                                    })
                                    .transpose()
                            };
                            let digest = match c.get("digest") {
                                None => None,
                                Some(v) => Some(
                                    v.as_str()
                                        .and_then(|t| u64::from_str_radix(t, 16).ok())
                                        .ok_or("standin: check: digest: not a hex string")?,
                                ),
                            };
                            h.checks.insert(
                                entry,
                                FnCheck {
                                    seed: num("seed")?.map_or(d.seed, |v| v as u64),
                                    runs: num("runs")?.map_or(d.runs, |v| v as u32),
                                    digest,
                                },
                            );
                        }
                        if let Some(v) = e.get("sp_to") {
                            let ks = v
                                .as_array()
                                .ok_or("standin: sp_to: not a list of keys")?
                                .iter()
                                .map(|v| int(v, "sp_to"))
                                .collect::<Result<Vec<_>, _>>()?;
                            h.sp_to.insert(entry, ks);
                        }
                        match e.get("lr") {
                            None => {}
                            Some(v) => match v.as_bool() {
                                Some(true) => {
                                    h.lr.insert(entry);
                                }
                                Some(false) => {}
                                None => return Err("standin: lr: not a bool".into()),
                            },
                        }
                        match e.get("proto") {
                            None => {}
                            Some(v) => match v.as_bool() {
                                Some(true) => {
                                    h.standin_protos.insert(entry);
                                }
                                Some(false) => {}
                                None => return Err("standin: proto: not a bool".into()),
                            },
                        }
                    }
                    "cut" => {
                        let entry = int(e.get("entry").ok_or("cut: missing entry")?, "entry")?;
                        h.cut_files.insert(entry, str_of(e, "file")?);
                    }
                    "jump" => {
                        let at = int(e.get("at").ok_or("jump: missing at")?, "at")?;
                        let targets = e
                            .get("targets")
                            .and_then(|v| v.as_array())
                            .ok_or("jump: missing targets")?
                            .iter()
                            .map(|v| int(v, "targets"))
                            .collect::<Result<Vec<_>, _>>()?;
                        h.jumps.insert(at, (targets, str_of(e, "why")?));
                    }
                    "takes" => {
                        let entry = int(e.get("entry").ok_or("takes: missing entry")?, "entry")?;
                        let sites = e
                            .get("sites")
                            .and_then(|v| v.as_array())
                            .ok_or("takes: missing sites")?
                            .iter()
                            .map(|v| int(v, "sites"))
                            .collect::<Result<Vec<_>, _>>()?;
                        if h.takes.insert(entry, (sites, str_of(e, "why")?)).is_some() {
                            return Err(format!("takes: {entry:#010x} twice"));
                        }
                    }
                    "copy" => {
                        let field = |f: &str| -> Result<u32, String> {
                            int(e.get(f).ok_or(format!("copy: missing {f}"))?, f)
                        };
                        let roots = e
                            .get("roots")
                            .and_then(|v| v.as_array())
                            .ok_or("copy: missing roots")?
                            .iter()
                            .map(|v| int(v, "roots"))
                            .collect::<Result<Vec<_>, _>>()?;
                        h.copies_seen.push(SeenCopy {
                            src: field("src")?,
                            dst: field("dst")?,
                            len: field("len")?,
                            roots,
                            why: str_of(e, "why")?,
                        });
                    }
                    "roots" => {
                        let why = str_of(e, "why")?;
                        let keys = e
                            .get("keys")
                            .and_then(|v| v.as_array())
                            .ok_or("roots: missing keys")?;
                        for v in keys {
                            let k = int(v, "keys")?;
                            if !(0x0800_0000..0x0A00_0000).contains(&(k & !1)) {
                                return Err(format!("roots: {k:#010x} is outside the ROM"));
                            }
                            if h.roots.insert(k, why.clone()).is_some() {
                                return Err(format!("roots: {k:#010x} twice"));
                            }
                        }
                    }
                    "open_bus" => {
                        let at = int(e.get("at").ok_or("open_bus: missing at")?, "at")?;
                        if h.open_bus.insert(at, str_of(e, "why")?).is_some() {
                            return Err(format!("open_bus: {at:#010x} twice"));
                        }
                    }
                    "stack" | "garbage" => {
                        let field = |f: &str| -> Result<u32, String> {
                            int(e.get(f).ok_or(format!("{k}: missing {f}"))?, f)
                        };
                        let (start, end) = (field("start")?, field("end")?);
                        if start >= end {
                            return Err(format!("{k}: {start:#010x} not below {end:#010x}"));
                        }
                        let why = str_of(e, "why")?;
                        if k == "stack" {
                            h.stacks.push(SeenStack { start, end, why });
                            continue;
                        }
                        let in_ram = |lo: u32, hi: u32| start >= lo && end <= hi;
                        if !in_ram(0x0200_0000, 0x0204_0000) && !in_ram(0x0300_0000, 0x0300_8000) {
                            return Err(format!(
                                "garbage: {start:#010x}..{end:#010x} isn't inside EWRAM or IWRAM"
                            ));
                        }
                        h.garbage.push(SeenGarbage { start, end, why });
                    }
                    _ => return Err(format!("unknown table {k}")),
                }
            }
        }
        Ok(h)
    }
}

/// One `[[copy]]` of the holes file ([`Holes::copies_seen`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenCopy {
    pub src: u32,
    pub dst: u32,
    pub len: u32,
    pub roots: Vec<u32>,
    pub why: String,
}

/// One `[[stack]]` of the holes file ([`Holes::stacks`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenStack {
    pub start: u32,
    pub end: u32,
    pub why: String,
}

/// One `[[garbage]]` of the holes file ([`Holes::garbage`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenGarbage {
    pub start: u32,
    pub end: u32,
    pub why: String,
}

/// A hard hole: the function, the instruction, its kind, and what it is.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hole {
    pub func: u32,
    pub at: u32,
    pub kind: HoleKind,
    pub what: String,
}

/// What kind of hard hole: the lift's count by kind, which the hole
/// report (`gbaa-holes`, native/holes-match-lift) prints as its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HoleKind {
    /// An indirect jump Recovery left unresolved and the holes file
    /// gives no targets for.
    Jump,
    /// A jump to ROM where discovery (and the gap decoding) found no code.
    NoCode,
    /// An undefined instruction that isn't a compiler's trap.
    Undefined,
    /// `msr`, `mrs`, a user-bank transfer, an exception return or a stack
    /// switch outside the reset and the IRQ wrappers.
    Cpu,
    /// A BIOS call the library doesn't have.
    Bios,
    /// A function whose summary has a hard hole
    /// (`analysis::holes::SUMMARY_HARD`), once.
    Summary,
    /// A call to a function that takes r4-r11 from its callers that
    /// can't pass them.
    Takes,
    /// The holes file names something that isn't there (a stand-in, a
    /// `[[takes]]`, a `[[copy]]`), or a check's plant missed.
    HolesFile,
}

impl HoleKind {
    pub const ALL: [HoleKind; 8] = [
        HoleKind::Jump,
        HoleKind::NoCode,
        HoleKind::Undefined,
        HoleKind::Cpu,
        HoleKind::Bios,
        HoleKind::Summary,
        HoleKind::Takes,
        HoleKind::HolesFile,
    ];

    /// The kind's short name: a column of the hole report's table.
    pub fn name(self) -> &'static str {
        match self {
            HoleKind::Jump => "jumps",
            HoleKind::NoCode => "no code",
            HoleKind::Undefined => "undefined",
            HoleKind::Cpu => "CPU state",
            HoleKind::Bios => "BIOS",
            HoleKind::Summary => "summaries",
            HoleKind::Takes => "r4-r11 not passed",
            HoleKind::HolesFile => "holes file",
        }
    }
}

/// `holes`' count of each kind, in [`HoleKind::ALL`]'s order.
pub fn holes_by_kind(holes: &[Hole]) -> [usize; 8] {
    let mut n = [0; 8];
    for h in holes {
        n[HoleKind::ALL.iter().position(|&k| k == h.kind).unwrap()] += 1;
    }
    n
}

impl std::fmt::Display for Hole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "hard hole in f_{:08x} at {:#010x}: {}",
            self.func, self.at, self.what
        )
    }
}

/// A lifted program.
pub struct Lifted {
    /// The crate's sources: `(path under src/, text)`, `main.rs` first
    /// ([`modules`]).
    pub files: Vec<(String, String)>,
    /// The hard holes no stand-in covers: the crate won't build.
    pub holes: Vec<Hole>,
    /// What was lifted, and the soft holes counted: ends with
    /// [`Lifted::metrics`]' lines.
    pub report: String,
    /// The counts the bars hold ([`metrics`]).
    pub metrics: Metrics,
    /// By key, the printed text (as the crate has it, names and all) of
    /// the functions of [`Holes::cut_want`] and [`Holes::cuts`], as lifted:
    /// before a cut takes its place.
    pub cut_texts: BTreeMap<u32, String>,
    /// At `--fn-ids dense`, the ROM words the crate's copy of the ROM
    /// holds as IDs: by address, the ID ([`dense_ids`]).
    pub dense_words: BTreeMap<u32, u32>,
    /// With [`Holes::find_touches`], each load and store of a printed
    /// function whose RAM place the lift knows ([`find_field`]).
    pub touches: Vec<find_field::Touch>,
    /// With [`Holes::find_touches`], each block of each function built
    /// (RAM copies' at their RAM addresses): `(first instruction, end,
    /// function key)`, for [`find_route`] to name the function a pc is in.
    pub spans: Vec<(u32, u32, u32)>,
    /// Where each block's `pc` was taken out of the modules
    /// ([`pc_marks`]): the crate's `pcs.txt`.
    pub pc_table: String,
    /// Every repeated pure region, `clones.txt` ([`clones::list`]; the
    /// report has the top of it).
    pub clones: String,
}

/// Fold the diamonds whose select has a declared helper's text
/// ([`fold`]; native/lift-task-struct): a `[[helper]]`'s `like` names a
/// folded select's region (its whole tree or its core,
/// [`helpers::regions_at`]) by its first instruction, and every diamond
/// whose fold has one of those texts is folded. The rest stay as they
/// are.
fn fold_helper_diamonds(ctxs: &[(Ctx, u32)], built: &mut [Vec<Func>], specs: &[helpers::Spec]) {
    let mut all: Vec<(usize, usize, Vec<fold::Fold>)> = Vec::new();
    for (ci, ((ctx, _), funcs)) in ctxs.iter().zip(built.iter()).enumerate() {
        for (fi, f) in funcs.iter().enumerate() {
            let fs = fold::folds(ctx, f);
            if !fs.is_empty() {
                all.push((ci, fi, fs));
            }
        }
    }
    let texts_of = |d: &fold::Fold| -> Vec<(u32, usize, usize, String)> {
        let insts = &d.block.block.insts;
        let (epochs, ats) = clones::positions(insts);
        d.selects
            .iter()
            .flat_map(|&s| helpers::regions_at(insts, &epochs, &ats, s))
            .map(|r| (r.first, r.inputs.len(), r.ops(), r.text()))
            .collect()
    };
    let mut texts: BTreeSet<String> = BTreeSet::new();
    for spec in specs.iter().filter(|s| s.kind == "fn") {
        for (_, _, fs) in &all {
            for d in fs {
                for (first, n, ops, t) in texts_of(d) {
                    if first == spec.like
                        && n == spec.params.len()
                        && spec.ops.is_none_or(|o| o == ops)
                    {
                        texts.insert(t);
                    }
                }
            }
        }
    }
    if texts.is_empty() {
        return;
    }
    for (ci, fi, fs) in all {
        let keep: Vec<fold::Fold> = fs
            .into_iter()
            .filter(|d| texts_of(d).iter().any(|(_, _, _, t)| texts.contains(t)))
            .collect();
        fold::apply(&mut built[ci][fi], keep);
    }
}

/// The literals of `funcs`' constant jumps (not calls) to a RAM
/// address, by their address in `ctx`: a pc-relative load of the target
/// in the jump's block, which no store there writes anywhere. Such a word
/// is a way in by a jump, which passes every register, not a pointer a
/// call may take ([`Passing::pointed`]; m4a's `SoundMain`, `ldr r3, =…;
/// bx r3` into its IWRAM mixer). Returned with the bytes every other
/// pc-relative load in `funcs` reads: a compiler shares one pool entry
/// between all the loads of a constant in a function, so a literal one
/// of those loads also reads may be stored, passed or called through,
/// and is not only a jump's ([`literals_only_jumped`]).
fn jump_literals(ctx: &Ctx, funcs: &[Func]) -> (BTreeSet<u32>, BTreeSet<u32>) {
    // Each pc-relative load, by the instruction's address: the word it
    // reads, and whether some block has it as a qualifying jump's load.
    let mut loads: BTreeMap<u32, (u32, u32, bool)> = BTreeMap::new();
    for gb in funcs.iter().flat_map(|f| f.blocks.values()) {
        let b = &gb.block;
        let read = |a: u32, instr| {
            let insn = analysis::program::Insn {
                addr: a,
                thumb: b.thumb,
                size: if b.thumb { 2 } else { 4 },
                instr,
                bl: None,
            };
            analysis::vsa::func::pool_read(&insn)
        };
        for &(a, instr) in &gb.insns {
            if let Some((p, e)) = read(a, instr) {
                loads.entry(a).or_insert((p, e, false));
            }
        }
        for x in exits(ctx, gb) {
            let t = match x.plan {
                Plan::Static(t)
                | Plan::Dynamic {
                    ret: None,
                    target: Some(t),
                    ..
                } if x.ret.is_none() => t,
                _ => continue,
            };
            if !analysis::vsa::func::is_ram(t & !1) {
                continue;
            }
            let stored = b.insts.iter().any(
                |i| matches!(i.op, Op::Store { value, .. } if crate::func::fold(b, value) == Some(t)),
            );
            if stored {
                continue;
            }
            for &(a, instr) in &gb.insns {
                // A word's load, of the target.
                if let Some((p, e)) = read(a, instr)
                    && e.wrapping_sub(p) == 4
                    && p.checked_sub(ctx.base)
                        .is_some_and(|o| (o as usize) + 4 <= ctx.rom.len())
                    && ctx.read(p, 4) == t
                {
                    loads.insert(a, (p, e, true));
                }
            }
        }
    }
    let mut jumps = BTreeSet::new();
    let mut other = BTreeSet::new();
    for (p, e, jump) in loads.into_values() {
        if jump {
            jumps.insert(p);
        } else {
            let mut q = p;
            while q != e {
                other.insert(q);
                q = q.wrapping_add(1);
            }
        }
    }
    (jumps, other)
}

/// The jump literals ([`jump_literals`]' first set, ROM addresses) no
/// other load reads a byte of (its second): only those words are a jump's
/// alone, and dropped from the words a pointer may call through.
fn literals_only_jumped(jumps: BTreeSet<u32>, other: &BTreeSet<u32>) -> BTreeSet<u32> {
    jumps
        .into_iter()
        .filter(|&p| !(0..4).any(|i| other.contains(&p.wrapping_add(i))))
        .collect()
}

/// One code context: the ROM, or an IWRAM copy at its destination.
struct Code<'a> {
    ctx: Ctx<'a>,
    funcs: Vec<Func>,
    sums: Summaries,
    proof: Proof,
    /// Each function's stack frame ([`frame`]).
    frames: BTreeMap<u32, Frame>,
}

/// Lift `rom` whole. `name` is the program's name for its front end.
pub fn lift(rom: &[u8], name: &str, holes: &Holes) -> Lifted {
    let mut last = std::env::var_os("GBAA_LIFT_TIMINGS").map(|_| std::time::Instant::now());
    let mut timed = |stage: &str| {
        if let Some(t) = &mut last {
            eprintln!("gbaa-lift: {stage} {:.3}s", t.elapsed().as_secs_f64());
            *t = std::time::Instant::now();
        }
    };
    // The holes file's roots: function starts only data reaches.
    let roots: Vec<u32> = holes.roots.keys().copied().collect();
    let mut disc = pass_cache::discover(rom, &roots);
    timed("discovery");
    fn build(ctx: &Ctx) -> Vec<Func> {
        let entries: Vec<_> = ctx.entries.iter().copied().collect();
        entries
            .par_iter()
            .with_min_len(32)
            .map(|&e| build_func(ctx, e))
            .collect()
    }
    // Discovery's gaps: a jump into ROM where it found no code (a scanned
    // fragment it stopped short in, a `bl`'s second half it took for a
    // literal pool; a `bx` to a known place, a `bx pc` veneer's ARM
    // code). Each such target is decoded as code from there, and
    // again from what that reaches, so the lift has the code the play
    // build would hand to its interpreter. Listed in the report.
    // The holes file's targets for jumps Recovery left unresolved are
    // followed as a table's cases, and decoded the same way if discovery
    // has no code there.
    let given = || holes.jumps.iter().map(|(&a, (ts, _))| (a, ts.as_slice()));
    let mut gaps = BTreeSet::new();
    let mut rom_funcs = None;
    for _ in 0..64 {
        let ctx = Ctx::new(rom, &disc)
            .with_library()
            .with_idle_exits()
            .with_jumps(given());
        let funcs = build(&ctx);
        let mut missing = missing(&ctx, &funcs);
        missing.extend(
            given()
                .flat_map(|(_, ts)| ts.iter().copied())
                .filter(|&k| (0x0800_0000..0x0A00_0000).contains(&(k & !1)) && !ctx.is_code(k)),
        );
        if missing.is_empty() {
            // The final gap check built the same ROM functions needed
            // below. Rebuild only if discovery changed on the last pass.
            rom_funcs = Some(funcs);
            break;
        }
        gaps.extend(missing.iter().copied());
        let before = disc.code.len();
        for &k in &missing {
            force_code(rom, &mut disc, k);
        }
        if disc.code.len() == before {
            break;
        }
    }
    timed("fill code gaps");
    let disc = disc;
    let mut overlays = discovery::overlays(rom, &disc);
    // The holes file's copies, which only a run shows.
    let mut bad_copies = Vec::new();
    for c in &holes.copies_seen {
        let ok = c.len > 0
            && c.src >= 0x0800_0000
            && (c.src - 0x0800_0000) as usize + c.len as usize <= rom.len()
            && [0x0200_0000..0x0204_0000, 0x0300_0000..0x0300_8000]
                .iter()
                .any(|r| r.contains(&c.dst) && c.dst + c.len <= r.end)
            && c.roots
                .iter()
                .all(|k| (c.dst..c.dst + c.len).contains(&(k & !1)))
            && !overlays
                .iter()
                .any(|o| c.dst < o.dst + o.len && o.dst < c.dst + c.len);
        if !ok {
            bad_copies.push(Hole {
                func: c.dst,
                at: c.dst,
                kind: HoleKind::HolesFile,
                what: "the holes file's copy is outside the ROM, EWRAM or IWRAM, has a root outside it, or overlaps another copy"
                    .into(),
            });
            continue;
        }
        let image = rom[(c.src - 0x0800_0000) as usize..][..c.len as usize].to_vec();
        let mut o_disc = discovery::discover_at(c.dst, image, &c.roots);
        // The IRQ handlers the ROM's code installs in the copy: its own
        // run's, for the summaries' run of an IRQ wrapper (`saves`).
        o_disc.irq_handlers.extend(
            disc.irq_handlers
                .iter()
                .filter(|&&h| (c.dst..c.dst + c.len).contains(&h)),
        );
        overlays.push(discovery::Overlay {
            src: c.src,
            dst: c.dst,
            len: c.len,
            disc: o_disc,
        });
    }
    let overlays = overlays;
    // The instructions of the copies a run saw the code patch
    // ([`crate::patches`]): each built as every version seen, by copy;
    // one that may leave its block is a hard hole, once its function is
    // known. `--patches-ignored` runs the copies' own bytes, as before.
    let mut patched: Vec<BTreeMap<u32, Vec<u32>>> = vec![BTreeMap::new(); overlays.len()];
    let mut unpatchable: Vec<(u32, String)> = Vec::new();
    if !holes.patches_ignored {
        for (at, (thumb, words)) in pass_cache::patches(rom, &overlays) {
            let Some(i) = overlays
                .iter()
                .position(|o| (o.dst..o.dst + o.len).contains(&at))
            else {
                continue;
            };
            let words: Vec<u32> = words.into_iter().collect();
            let o = &overlays[i];
            let n = if thumb { 2 } else { 4 };
            let off = (o.src - 0x0800_0000 + (at - o.dst)) as usize;
            let ours = rom[off..off + n]
                .iter()
                .rev()
                .fold(0u32, |x, &y| x << 8 | y as u32);
            let all: Vec<u32> = std::iter::once(ours).chain(words.iter().copied()).collect();
            match crate::patches::mergeable(at, thumb, &all) {
                Ok(()) => {
                    patched[i].insert(at, words);
                }
                Err(why) => {
                    let seen: Vec<String> = words.iter().map(|w| format!("{w:#x}")).collect();
                    let why = format!(
                        "IWRAM held {} here, the copy {ours:#x}; {why}",
                        seen.join(", ")
                    );
                    unpatchable.push((at, why))
                }
            }
        }
    }
    let patch_count = (
        patched.iter().map(BTreeMap::len).sum::<usize>(),
        patched
            .iter()
            .flat_map(|p| p.values())
            .map(Vec::len)
            .sum::<usize>(),
        unpatchable.len(),
    );
    // The indirect calls the holes file's `[[takes]]` names: they pass
    // their callees the caller's r4-r11.
    let named_sites: BTreeSet<u32> = holes
        .takes
        .values()
        .flat_map(|(sites, _)| sites.iter().copied())
        .collect();
    let mut ctxs = vec![(
        Ctx::new(rom, &disc)
            .with_library()
            .with_idle_exits()
            .with_jumps(given()),
        0x0800_0000,
    )];
    for (o, p) in overlays.iter().zip(patched) {
        let o_rom = &rom[(o.src - 0x0800_0000) as usize..][..o.len as usize];
        ctxs.push((
            Ctx::at(o.dst, o_rom, &o.disc)
                .with_library()
                .with_idle_exits()
                .with_jumps(given())
                .with_patches(p),
            o.src,
        ));
    }
    timed("overlays and patches");
    let mut built = vec![rom_funcs.unwrap_or_else(|| build(&ctxs[0].0))];
    built.extend(ctxs[1..].iter().map(|(ctx, _)| build(ctx)));
    // The context restores that load sp and pc from a saved block: their
    // jumps unwind ([`longjmp`]), so the functions are built again with
    // them so.
    fn pairs<'a, 'r>(
        ctxs: &'a [(Ctx<'r>, u32)],
        built: &'a [Vec<Func>],
    ) -> Vec<(&'a Ctx<'r>, &'a [Func])> {
        ctxs.iter()
            .zip(built)
            .map(|((c, _), f)| (c, f.as_slice()))
            .collect()
    }
    let mut unwinds = longjmp::find_unwinds(&pairs(&ctxs, &built));
    if !unwinds.is_empty() {
        for (i, (ctx, _)) in ctxs.iter_mut().enumerate() {
            ctx.unwinds = unwinds
                .iter()
                .filter(|u| u.ctx == i)
                .map(|u| u.at)
                .collect();
        }
        built = ctxs.iter().map(|(ctx, _)| build(ctx)).collect();
        longjmp::rewrite_sets(&mut unwinds, &pairs(&ctxs, &built));
    }
    // A patched instruction the lift runs as its copy's bytes alone: a
    // hard hole in each function whose blocks have it.
    for (at, why) in unpatchable {
        for f in built.iter().flatten() {
            let has = f
                .blocks
                .values()
                .any(|b| b.insns.iter().any(|&(a, _)| a == at));
            if has {
                bad_copies.push(Hole {
                    func: f.entry,
                    at,
                    kind: HoleKind::Undefined,
                    what: format!(
                        "a patched instruction: {why}, so the lift can't run its versions"
                    ),
                });
            }
        }
    }
    let spans: Vec<(u32, u32, u32)> = match holes.find_touches {
        true => built
            .iter()
            .flatten()
            .flat_map(|f| {
                f.blocks
                    .values()
                    .filter_map(|b| Some((b.insns.first()?.0, b.end, f.entry)))
            })
            .collect(),
        false => Vec::new(),
    };
    if holes.spans_only {
        return Lifted {
            files: Vec::new(),
            holes: Vec::new(),
            report: String::new(),
            metrics: Metrics::default(),
            cut_texts: BTreeMap::new(),
            dense_words: BTreeMap::new(),
            touches: Vec::new(),
            spans,
            pc_table: String::new(),
            clones: String::new(),
        };
    }
    // A RAM copy's functions a pointer may call: the ROM words that hold
    // a RAM address, but a constant jump's literal.
    let pointed = {
        let (mut jumps, mut other) = (BTreeSet::new(), BTreeSet::new());
        for ((ctx, src), funcs) in ctxs.iter().zip(&built) {
            let to_rom = |p: u32| p.wrapping_sub(ctx.base).wrapping_add(*src);
            let (j, o) = jump_literals(ctx, funcs);
            jumps.extend(j.into_iter().map(to_rom));
            other.extend(o.into_iter().map(to_rom));
        }
        let literals = literals_only_jumped(jumps, &other);
        rom.as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .map(|(i, &w)| (0x0800_0000 + 4 * i as u32, u32::from_le_bytes(w)))
            .filter(|&(p, w)| analysis::vsa::func::is_ram(w & !1) && !literals.contains(&p))
            .map(|(_, w)| w)
            .collect()
    };
    // The diamonds a declared helper names, each folded into its head
    // (native/lift-task-struct; [`fold`]): its region is then a tree the
    // helpers' matcher takes.
    if !holes.fn_ids_dense && !holes.helpers.is_empty() {
        fold_helper_diamonds(&ctxs, &mut built, &holes.helpers);
    }
    timed("build functions");
    let first = Passing {
        pointed: Some(pointed),
        ..Passing::default()
    };
    let mut codes: Vec<Code> = ctxs
        .into_iter()
        .zip(built)
        .map(|((ctx, _), funcs)| code(ctx, funcs, &named_sites, &first, holes.fields.as_deref()))
        .collect();
    timed("initial summaries");
    let holes = &library_standins(holes, &codes);
    // A function checked with no stand-in (`--fn-check`) is its own
    // replacement: a stand-in in name, so its callers take it as one.
    let synthetic: BTreeSet<u32> = holes
        .fn_check
        .keys()
        .copied()
        .filter(|k| !holes.standins.contains_key(k))
        .collect();
    let holes = &{
        let mut h = holes.clone();
        for &k in &synthetic {
            h.standins
                .insert(k, (String::new(), "the lift itself (--fn-check)".into()));
        }
        h
    };
    // A stand-in's names for the lift's functions and data, as the lift's
    // keys and addresses (native/standin-lift-names): so the reach, the
    // r4-r11 takers' check and the names pass see them as they see a
    // stand-in written by key.
    let holes = &{
        let mut h = holes.clone();
        if !(h.fn_names.is_empty() && h.names.is_empty()) {
            let own = named::code_word_set(&prelude(holes.layout));
            for (code, _) in h.standins.values_mut() {
                *code = named::resolve(code, &holes.fn_names, &holes.names, &own);
            }
        }
        h
    };
    // Every function, by key, over all contexts.
    let mut all: BTreeSet<u32> = BTreeSet::new();
    for c in &codes {
        all.extend(c.funcs.iter().map(|f| f.entry));
    }
    // The reset (the ROM's entry) and the IRQ wrappers the code installs,
    // whose `msr` and `mrs` are printed ([`PsrFns`]).
    let psr_fns = PsrFns::of(&disc, &overlays);
    // RAM's globals: what the constant-address accesses of the functions
    // printed (a stand-in's code is its own) reach. A checked cut's are
    // the lift's, as its stock build has them: the cut reads them so.
    // And what their computed ones reach, where the value sets bound it
    // (native/ref-in-object): one address is an access like a constant
    // one; a range, an object's extent.
    let mut ram = Vec::new();
    let mut konst = Vec::new();
    let mut ranges = Vec::new();
    let mut rom_ranges = Vec::new();
    let mut rom_sites = Vec::new();
    // The code's constants and pool words, for its text
    // (native/lift-text-editable).
    let mut code_consts = BTreeSet::new();
    for c in &codes {
        for f in c
            .funcs
            .iter()
            .filter(|f| !holes.standins.contains_key(&f.entry) || holes.cuts.contains_key(&f.entry))
        {
            for gb in f.blocks.values() {
                let insts = &gb.block.insts;
                let mut at = 0;
                for (i, inst) in insts.iter().enumerate() {
                    if let Op::Insn(a) = inst.op {
                        at = a;
                    }
                    if let Op::Const(x) | Op::Pool(x) = inst.op {
                        code_consts.insert(x);
                    }
                    if let Some((a, w)) = const_access(insts, &inst.op) {
                        ram.push((a, w));
                        konst.push((a, w));
                    } else if let Some((lo, hi, w)) = computed_ram(&c.ctx, insts, i, at) {
                        if lo == hi {
                            ram.push((lo, w));
                        } else {
                            ranges.push((lo, hi + w, w));
                        }
                    } else if let Some((lo, hi, w)) = computed_rom(&c.ctx, insts, &inst.op, at) {
                        rom_ranges.push((lo, hi + w, w));
                        rom_sites.push((at, lo, hi, w));
                    }
                }
            }
        }
    }
    timed("collect constants");
    let mut globals = Globals::carve(&ram, &ranges, &holes.names);
    // A global the names files type as a struct is that struct, its
    // accesses its fields (native/lift-struct-globals).
    if let Some(t) = &holes.types {
        globals.type_structs(t, &ram, &ranges);
    }
    // A field or global that takes named values prints them
    // (native/lift-value-names).
    if let Some(t) = &holes.values {
        globals.name_values(t.clone());
    }
    let typed_line = holes.types.as_deref().map(|t| typed_fields(t, &konst));
    let flow_ins: Vec<FlowIn> = codes
        .iter()
        .enumerate()
        .map(|(i, c)| FlowIn {
            ctx: &c.ctx,
            src: if i == 0 {
                0x0800_0000
            } else {
                overlays[i - 1].src
            },
            funcs: &c.funcs,
            frames: &c.frames,
            sums: &c.sums,
        })
        .collect();
    let no_flow = holes.holes_only && !holes.holes_flow;
    let (ins, pools, call_fn) = if no_flow {
        Default::default()
    } else {
        let standins: BTreeSet<u32> = holes.standins.keys().copied().collect();
        fn_ins(&flow_ins, &all, &named_sites, &standins)
    };
    timed("globals and flow input");
    let fnrefs = match &holes.skip_fn_flow {
        None if !no_flow => {
            let (flow, words) =
                // (The named data's extents, [`Holes::names`] where the
                // size is known, are the flow's RAM objects.)
                {
                    let named = holes
                        .names
                        .iter()
                        .filter(|(_, n)| n.1 > 0)
                        .map(|(a, n)| (*a, n.1))
                        .collect();
                    let records = holes.types.as_ref().map(|t| t.records()).unwrap_or_default();
                    let known = fnref::Program {
                        allocs: &holes.allocators,
                        named: &named,
                        records: &records,
                    };
                    fn_flow(rom, &disc, &overlays, &ins, &pools, &all, known)
                };
            Some((flow, words, call_fn))
        }
        _ => None,
    };
    // ROM's objects: what the computed loads the value sets bound to ROM
    // reach (native/rom-data-statics); one past the flow's widest read
    // only where it read no function word (native/rom-statics; without
    // a flow, where there is none).
    timed("function flow");
    let rom_data = {
        let read = fnrefs.as_ref().map(|(f, _, _)| &f.read);
        RomData::carve(
            &rom_ranges,
            rom,
            |x| all.contains(&x),
            |a| read.is_none_or(|r| r.contains(&a)),
        )
    };
    // The computed ROM loads no static holds (`load_computed_rom`, if the
    // function is printed): where, and the extent the value sets give.
    let rom_left: Vec<(u32, u32, u32, u32)> = rom_sites
        .into_iter()
        .filter(|&(_, lo, hi, w)| rom_data.object(lo, hi, w).is_none())
        .collect();
    // The game's text as statics an editor can change
    // (native/lift-text-editable).
    let texts = match &holes.text {
        Some(map) => text_statics::collect(
            &codes[0].ctx,
            map,
            &code_consts,
            &rom_data,
            &holes.text_edits,
        ),
        None => text_statics::collect(
            &codes[0].ctx,
            &Default::default(),
            &code_consts,
            &rom_data,
            &holes.text_edits,
        ),
    };
    let texts = match texts {
        Ok(t) => t,
        Err(e) => panic!("{e}"),
    };
    // A flow that didn't settle (its rounds or its token bound ran out:
    // native/whole-lift-memory) gives the heap what a skipped one does:
    // its sites and taken functions may be missing some.
    let settled = fnrefs.as_ref().filter(|(f, _, _)| !f.unsettled);
    let no_sites = BTreeMap::new();
    let taken: Option<BTreeSet<u32>> = settled.map(|(f, words, _)| {
        f.consts
            .values()
            .chain(words.values().map(|(k, _)| k))
            .copied()
            .collect()
    });
    timed("ROM data and text");
    let heap = if holes.holes_only {
        heap::Heap::default()
    } else {
        heap::cached_follow(
            &ins,
            settled.map_or(&no_sites, |(f, _, _)| &f.sites),
            taken.as_ref(),
            rom,
            &disc.copies,
            &globals,
        )
    };
    // Function pointers as dense IDs (native/fnref-dense): the plan
    // always, for the metric; printed only at `--fn-ids dense`.
    timed("heap");
    let dense = match &fnrefs {
        Some((f, words, _)) => dense_ids(f, words, &ins, rom, holes),
        None => Dense::default(),
    };
    // The function words a ROM static holds that the run read and a dense
    // build leaves as keys (native/rom-statics): by address, the key.
    let static_keys: BTreeMap<u32, u32> = match &fnrefs {
        Some((f, words, _)) => words
            .iter()
            .filter(|(w, _)| f.read.contains(w) && !dense.words.contains_key(w))
            .filter(|(w, _)| rom_data.overlapping(**w, **w + 4).is_some())
            .map(|(w, (k, _))| (*w, *k))
            .collect(),
        None => BTreeMap::new(),
    };
    let (dense_at, dense_ids_map) = match holes.fn_ids_dense {
        true => (dense.at.clone(), dense.ids.clone()),
        false => (BTreeMap::new(), BTreeMap::new()),
    };
    drop(ins);
    drop(flow_ins);
    // The summaries again, each indirect call with a complete callee set
    // taken as calling exactly those (native/indirect-call-args). The
    // frames, which the flows read, stay the first summaries'. With the
    // flow skipped there are no sets, and the first summaries stand.
    let sets = fnrefs
        .as_ref()
        .map(|f| complete_sets(&f.0))
        .unwrap_or_default();
    // And with what the holes file says of r4-r11's passing: its
    // `[[takes]]`, and a stand-in takes nothing.
    let mut passing = Passing {
        replaced: holes.standins.keys().copied().collect(),
        ..first
    };
    for (&k, (sites, _)) in &holes.takes {
        passing.named.insert(k);
        for &at in sites {
            passing.sites.entry(at).or_default().insert(k);
        }
    }
    let replaced_takes = codes.iter().any(|c| {
        let takes = |k| c.sums.get(k).is_some_and(|s| s.takes != 0);
        passing.replaced.iter().any(|&k| takes(k))
    });
    // And what each jump into another context's function passes it: the
    // jumper takes what the target takes (`Passing::foreign`), and its
    // callers in turn; and a named indirect call into another context's
    // likewise (unit `native/lift-takes-across-copies`). A context whose
    // jumps' or named calls' targets take more than its summaries saw is
    // summarized again, until none does (each pass only adds takers: a
    // few at most).
    // So does what such a jump's target changes of r4-r11 and what its
    // jumper needs it to give back (`Passing::foreign_changes`,
    // `Passing::foreign_gives`; unit native/warioware-stop-80f0669).
    passing.foreign = foreign_takes(&codes, &passing.sites);
    (passing.foreign_changes, passing.foreign_gives) = foreign_gives(&codes);
    let jumps_take = codes.iter().any(|c| {
        c.sums.by_entry.values().any(|s| {
            s.foreign
                .iter()
                .any(|(k, &m)| passing.foreign.get(k).is_some_and(|t| t & m != 0))
        })
    });
    let jumps_change = passing.foreign_changes.values().any(|&m| m & 0x0ff0 != 0);
    if !sets.is_empty() || !passing.named.is_empty() || replaced_takes || jumps_take || jumps_change
    {
        for c in &mut codes {
            c.sums = summarize_proven(
                &c.ctx,
                &c.funcs,
                Assume::default(),
                &sets,
                &passing,
                &c.proof,
            );
        }
    }
    for _ in 0..8 {
        let now = foreign_takes(&codes, &passing.sites);
        let (changes, gives) = foreign_gives(&codes);
        let changed: BTreeSet<u32> = now
            .iter()
            .filter(|&(k, t)| passing.foreign.get(k) != Some(t))
            .map(|(&k, _)| k)
            .chain(
                changes
                    .iter()
                    .filter(|&(k, m)| passing.foreign_changes.get(k) != Some(m))
                    .map(|(&k, _)| k),
            )
            .collect();
        let gave: BTreeSet<u32> = gives
            .iter()
            .filter(|&(k, m)| passing.foreign_gives.get(k) != Some(m))
            .map(|(&k, _)| k)
            .collect();
        if changed.is_empty() && gave.is_empty() {
            break;
        }
        passing.foreign = now;
        (passing.foreign_changes, passing.foreign_gives) = (changes, gives);
        for c in &mut codes {
            let jumps = c
                .sums
                .by_entry
                .values()
                .any(|s| reaches_changed(s, &passing.sites, &changed))
                || gave.iter().any(|&k| c.sums.get(k).is_some());
            if jumps {
                c.sums = summarize_proven(
                    &c.ctx,
                    &c.funcs,
                    Assume::default(),
                    &sets,
                    &passing,
                    &c.proof,
                );
            }
        }
    }
    // The functions a pointer can reach, `FNS`'s (unit
    // `native/lift-one-entry`): with a settled flow, those whose key the
    // code makes as a constant or reads from ROM (its closed world: no
    // other value is a function's address), and every ROM word that holds
    // one, the program's entry, the IWRAM copies' functions, the holes
    // file's `[[takes]]` and `[[roots]]` and any key a stand-in's text
    // names. Without one (skipped, unsettled, or `--copies`), every
    // function.
    timed("passing summaries");
    let reach: BTreeSet<u32> = match &taken {
        Some(taken) if holes.copies <= 1 => {
            let mut r = taken.clone();
            r.insert(key(0x0800_0000, false));
            r.extend(
                rom.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&w| u32::from_le_bytes(w))
                    .filter(|w| all.contains(w)),
            );
            r.extend(all.iter().filter(|&&k| k >> 24 != 0x08));
            r.extend(holes.takes.keys());
            // A `[[roots]]` key is one only data reaches: a pointer, by
            // definition, though the flow may miss how the code makes it
            // (WarioWare's sound driver keeps a literal in a stack slot
            // and ORs the Thumb bit in after loading it back).
            r.extend(holes.roots.keys().filter(|k| all.contains(k)));
            for (code, _) in holes.standins.values() {
                r.extend(all.iter().filter(|k| code.contains(&format!("{k:#010x}"))));
            }
            r
        }
        _ => all.clone(),
    };
    // `setjmp`'s callers and `longjmp`'s restores (native/lift-longjmp).
    let jumps = longjmp::find(&codes, &unwinds);
    // Each function's registers' known-zero bits at entry, from its
    // callers (native/lift-aligned-params).
    let align_in = aligned_entries(&codes, holes, &reach, &jumps);
    timed("alignment");
    let shapes = shapes_of(&codes, &all, holes, &reach, &jumps);
    // The summaries' shapes alone, to score them against the prototypes
    // (native/lift-signature-holes; `--no-prototype-shapes` prints them).
    let sum_shapes = (!holes.protos.is_empty()).then(|| {
        let mut h = holes.clone();
        h.protos.clear();
        h.plant_proto = None;
        h.plant_protos.clear();
        shapes_of(&codes, &all, &h, &reach, &jumps)
    });
    // A checked function's shape as if it weren't replaced: what its
    // callers would read, which the check compares (`--fn-check`).
    let mut cut_stack = frame::StackParams::new();
    let check_shapes = (!holes.fn_check.is_empty()).then(|| {
        let mut h = holes.clone();
        h.standins.retain(|k, _| !holes.fn_check.contains_key(k));
        let shaped = shapes_of(&codes, &all, &h, &reach, &jumps).shaped;
        // Recover the cuts' original signatures, but leave their callers'
        // slots in memory for the check's four-register wrapper.
        if !h.no_stack_params && h.fn_check.keys().any(|k| h.cuts.contains_key(k)) {
            h.fn_check.clear();
            let lr = lr_entries(&codes, &all, &h);
            for (c, skip) in codes.iter().zip(borrow_skips(&codes, &h, &shaped)) {
                cut_stack.extend(stack_params_of(c, &skip, &shaped, &reach, &lr));
            }
        }
        shaped
    });
    timed("shapes");
    let args = call_fn_args(&sets, &codes, &shapes.shaped);
    // The functions that take r4-r11 from their callers, over all
    // contexts; a stand-in that calls one by its plain entry would run
    // into its stop.
    let passed_by: BTreeMap<u32, u8> = codes
        .iter()
        .flat_map(|c| c.sums.by_entry.iter())
        .filter(|(k, s)| s.passed() != 0 && !holes.standins.contains_key(k))
        .map(|(&k, s)| (k, s.passed()))
        .collect();
    let takers: BTreeSet<u32> = passed_by.keys().copied().collect();
    // What every context's functions may change of r4-r11 and give back:
    // a jump into another context's takes what it gives
    // ([`FnPrinter::gives`]).
    let gives_by: BTreeMap<u32, (u16, u8)> = codes
        .iter()
        .flat_map(|c| c.sums.by_entry.iter())
        .map(|(&k, s)| (k, (s.changes, s.gives)))
        .collect();
    // The flags each callee gives back to its direct callers
    // ([`flag_gives`]).
    let flag_gives = flag_gives::givers(&codes, |k| holes.standins.contains_key(&k));
    let lr_ret = lr_entries(&codes, &all, holes);
    // The callees that take their stack arguments as parameters
    // (readable/lift-stack-args; [`frame::stack_params`]): shaped ones
    // that borrow by name ([`borrow_skips`]) and no pointer reaches.
    // Their callers' frames again, those slots now locals.
    let mut stack_params = frame::StackParams::new();
    if !holes.no_stack_params {
        let skips = borrow_skips(&codes, holes, &shapes.shaped);
        for (c, skip) in codes.iter_mut().zip(skips) {
            let ps = stack_params_of(c, &skip, &shapes.shaped, &reach, &lr_ret);
            if !ps.is_empty() || !sets.is_empty() {
                let vars = frame::vars_of(&c.funcs, holes.fields.as_deref());
                c.frames = frame::of_code_with(
                    &c.ctx,
                    &c.funcs,
                    &c.sums,
                    &named_sites,
                    &ps,
                    &vars,
                    Some((&sets, &passing.replaced)),
                );
                stack_params.extend(ps);
            }
        }
    }
    timed("stack parameters");
    let lends = code_lends(&codes, holes, &shapes.shaped, &stack_params);
    // Lent objects of their DWARF variable's type (native/lift-stack-typed-locals).
    let lent_types: Vec<lent_types::LentTypes> = codes
        .iter()
        .zip(&lends)
        .map(|(c, l)| lent_types::of_code(l, &c.frames, &c.funcs, holes.fields.as_deref()))
        .collect();
    let field_types = holes.fields.as_deref().map(|m| &m.types);
    timed("loans");
    let sp_exact = exact_sp(rom, &codes, &lends, &all, holes, &sets, &psr_fns);
    // What RAM each function may store to (native/lift-for-ram-bounds).
    let ram_writes = writes::ram_writes(
        codes.iter().map(|c| (&c.ctx, &c.funcs[..], &c.frames)),
        holes,
        psr_fns.wrappers.iter().copied(),
        settled.map_or(&no_sites, |(f, _, _)| &f.sites),
    );
    // Each function's text by key, in print order: the modules' contents.
    timed("stack and RAM writes");
    let mut out: Vec<(u32, String)> = Vec::new();
    let mut report = String::new();
    let mut hard = bad_copies;
    let mut soft = Soft::default();
    // The helpers file's patterns, each the region at its `like` site
    // (native/lift-helper-match); one refused is a hard hole naming why.
    // Function IDs as dense IDs would print the regions' constants and
    // ROM pointers otherwise: no helper is matched there.
    let mut helper_pats: Vec<helpers::Pattern> = Vec::new();
    for spec in holes.helpers.iter().filter(|_| !holes.fn_ids_dense) {
        let blocks = codes
            .iter()
            .flat_map(|c| c.funcs.iter().map(|f| (f.entry, &f.blocks)));
        let what = match helpers::resolve(spec, blocks, &holes.fn_names) {
            Ok(p) => match helper_pats
                .iter()
                .find(|q| q.text == p.text || q.spec.name == p.spec.name)
            {
                Some(q) => format!(
                    "helper {} (like {:#010x}): the same name or region as helper {}",
                    spec.name, spec.like, q.spec.name
                ),
                None => {
                    helper_pats.push(p);
                    continue;
                }
            },
            Err(why) => why,
        };
        hard.push(Hole {
            func: spec.like,
            at: spec.like,
            kind: HoleKind::HolesFile,
            what,
        });
    }
    // The clone count's repeated regions past the bar, each a helper
    // named by its shape (readable/lift-helper-auto); a declared one of
    // the same text names it instead.
    if let Some(bar) = holes.generated_helpers.filter(|_| !holes.fn_ids_dense) {
        let blocks = codes
            .iter()
            .flat_map(|c| c.funcs.iter().map(|f| (f.entry, &f.blocks)));
        let made = helpers::generate(blocks, bar, &helper_pats);
        helper_pats.extend(made);
    }
    // A helper checked (`--fn-check-helper`) must be one with a body of
    // its own: else there is nothing to check it against.
    for name in holes.fn_check_helpers.keys() {
        let what = match helper_pats.iter().find(|p| &p.spec.name == name) {
            Some(p) if p.spec.body.is_some() => continue,
            Some(p) => (
                p.spec.like,
                format!(
                    "--fn-check-helper {name}: the helper has no body of its own, so its body is the region and there is nothing to check"
                ),
            ),
            None => (
                0,
                format!(
                    "--fn-check-helper {name}: no helper of that name was resolved (see the helpers file and the refusals above)"
                ),
            ),
        };
        hard.push(Hole {
            func: what.0,
            at: what.0,
            kind: HoleKind::HolesFile,
            what: what.1,
        });
    }
    let mut helper_texts = HelperTexts::default();
    for (n, p) in helper_pats.iter().enumerate() {
        helper_texts.exact.insert(p.text.clone(), n);
        helper_texts
            .masked
            .entry(p.masked.clone())
            .or_default()
            .push(n);
    }
    timed("helper patterns");
    let mut fns = Vec::new();
    let entry = key(0x0800_0000, false);
    for (ci, ((c, lends), lent_types)) in codes.iter().zip(&lends).zip(&lent_types).enumerate() {
        fns.extend(c.funcs.iter().map(|f| f.entry));
        let print_batch = |funcs: &[Func], joined: fields::Joined| {
            let mut out = Vec::with_capacity(funcs.len());
            let mut hard = Vec::new();
            let mut soft = Soft {
                joined,
                ..Soft::default()
            };
            for f in funcs {
                let check = holes.fn_check.get(&f.entry);
                if let Some((code, why)) = holes.standins.get(&f.entry)
                    && check.is_none()
                {
                    let mut t = format!("// f_{:08x}: a stand-in: {why}\n", f.entry);
                    t.push_str(code);
                    if !t.ends_with('\n') {
                        t.push('\n');
                    }
                    // One in its prototype's shape (`proto = true`): the
                    // adapter `FNS` and pointer calls take.
                    if let Some(sh) = shapes.shaped.get(&f.entry) {
                        t.push_str(&shaped_adapter("a_", f.entry, *sh, "f_"));
                    }
                    t.push('\n');
                    out.push((f.entry, t));
                    soft.standins += 1;
                    continue;
                }
                if shapes.callee_hole.contains_key(&f.entry) {
                    soft.callee_holes += 1;
                }
                let print = |holes: &Holes, soft: &mut Soft| {
                    let mut p = FnPrinter {
                        ctx: &c.ctx,
                        f,
                        all: &all,
                        sums: &c.sums,
                        takers: &takers,
                        passed_by: &passed_by,
                        gives_by: &gives_by,
                        flag_gives: &flag_gives,
                        jumps: &jumps,
                        shapes: &shapes.shaped,
                        me: shapes
                            .shaped
                            .get(&f.entry)
                            .copied()
                            .filter(|_| check.is_none()),
                        holes,
                        found: Vec::new(),
                        soft,
                        labels: f.blocks.keys().enumerate().map(|(i, &k)| (k, i)).collect(),
                        in_region: Vec::new(),
                        rest_from: 0,
                        unguard: Vec::new(),
                        blind: Vec::new(),
                        quiet: Vec::new(),
                        scrutinee: None,
                        region: None,
                        outs: None,
                        edges: None,
                        frame: c.frames.get(&f.entry),
                        locals: c
                            .frames
                            .get(&f.entry)
                            .map(|fr| {
                                let mut locals =
                                    fr.locals(&lent_types.spans(lends, f.entry, field_types));
                                if let Some(guest) = lends.guest_slots.get(&f.entry) {
                                    locals.retain(|l| !guest.contains(&l.lo));
                                }
                                locals
                            })
                            .unwrap_or_default(),
                        lends,
                        stack_params: &stack_params,
                        lent_types,
                        exit_i: None,
                        cur: f.entry,
                        globals: &globals,
                        rom_data: &rom_data,
                        args: &args,
                        dense: &dense_at,
                        ids: &dense_ids_map,
                        heap: &heap,
                        psr: psr_fns.place(f.entry),
                        starts: narrow::Starts::new(),
                        align_in: align_in.get(&f.entry).copied().unwrap_or(aligned::NONE),
                        zstarts: BTreeMap::new(),
                        aligned_loads: BTreeSet::new(),
                        lr_ret: lr_ret.contains(&f.entry),
                        dead: BTreeMap::new(),
                        live_in: BTreeMap::new(),
                        divs: BTreeMap::new(),
                        field_in: FieldFacts::default(),
                        local: BTreeMap::new(),
                        bound: Default::default(),
                        fors: BTreeMap::new(),
                        steps: BTreeMap::new(),
                        top_fors: BTreeMap::new(),
                        ptr_cands: Vec::new(),
                        ptr_steps: BTreeMap::new(),
                        ptr_reads: BTreeMap::new(),
                        ptr_rounds: BTreeMap::new(),
                        first_lets: BTreeSet::new(),
                        tail_for: false,
                        banked: BTreeMap::new(),
                        field_at: BTreeMap::new(),
                        field_idx: BTreeMap::new(),
                        elem_addr: BTreeMap::new(),
                        inl: Vec::new(),
                        links: Vec::new(),
                        uses_now: Vec::new(),
                        frameless: false,
                        sp_exact: sp_exact.set.contains(&f.entry),
                        ram_writes: &ram_writes,
                        load_values: BTreeMap::new(),
                        arg_sums: BTreeMap::new(),
                        named_writes: BTreeMap::new(),
                        reg_fams: BTreeMap::new(),
                        ways_in: None,
                        printed: BTreeSet::new(),
                        fall: None,
                        tail_edge: false,
                        loops: Vec::new(),
                        join_depth: 0,
                        suffixes: BTreeMap::new(),
                        direct: None,
                        block_direct: None,
                        mark: None,
                        open_mark: None,
                        restoring: false,
                        helpers: &helper_pats,
                        helper_texts: &helper_texts,
                        helper_at: BTreeMap::new(),
                    };
                    let text = p.print(c.sums.get(f.entry));
                    // Its pure regions, as printed: a dead write uses nothing.
                    p.soft.clones.func(ci, f.entry, &f.blocks, &p.dead);
                    (text, p.found)
                };
                let (text, found) = match check {
                    None => print(holes, &mut soft),
                    Some(chk) => {
                        let (t, found) = fn_check_texts(
                            f.entry,
                            chk,
                            holes,
                            &synthetic,
                            check_shapes.as_ref().and_then(|s| s.get(&f.entry)).copied(),
                            c.sums.get(f.entry),
                            cut_stack.get(&f.entry).map_or(&[], Vec::as_slice),
                            &print,
                            &mut soft,
                        );
                        soft.standins += 1;
                        (t, found)
                    }
                };
                if found.is_empty() {
                    out.push((f.entry, text));
                } else {
                    let mut t = String::new();
                    for h in &found {
                        writeln!(
                            t,
                            "compile_error!(\"{}\");",
                            h.to_string().replace('"', "'")
                        )
                        .unwrap();
                    }
                    out.push((f.entry, t));
                    hard.extend(found);
                }
            }
            (out, hard, soft)
        };
        // Indexed collection keeps every function, diagnostic and metric
        // in serial print order regardless of work stealing.
        const BATCH: usize = 16;
        let batches: Vec<_> = c
            .funcs
            .par_chunks(BATCH)
            .map(|fs| print_batch(fs, fields::Joined::new()))
            .collect();
        for (fs, mut batch) in c.funcs.chunks(BATCH).zip(batches) {
            // Joined field accessors pick their name on first use. A
            // collision across batches needs the earlier names in scope.
            if fields::conflicts(&soft.joined, &batch.2.joined) {
                batch = print_batch(fs, std::mem::take(&mut soft.joined));
            }
            out.extend(batch.0);
            hard.extend(batch.1);
            soft.merge(batch.2);
        }
    }
    timed("print functions");
    // The protos file's prototypes and the stand-ins in their
    // prototype's shape (native/lift-proto-overrides): asked for, so a
    // refusal fails the lift.
    for (&k, why) in &shapes.refused {
        let what = if holes.proto_overrides.contains_key(&k) {
            "the protos file's prototype"
        } else if holes.standin_protos.contains(&k) && holes.standins.contains_key(&k) {
            "the stand-in's prototype (proto = true)"
        } else {
            continue;
        };
        hard.push(Hole {
            func: k,
            at: k,
            kind: HoleKind::HolesFile,
            what: format!("{what} is refused, where the summaries prove it wrong: {why}"),
        });
    }
    for &k in holes.proto_overrides.keys().filter(|k| !all.contains(k)) {
        hard.push(Hole {
            func: k,
            at: k,
            kind: HoleKind::HolesFile,
            what: "the protos file's prototype matches no function".into(),
        });
    }
    for &k in holes
        .standin_protos
        .iter()
        .filter(|k| holes.standins.contains_key(k) && !holes.protos.contains_key(k))
    {
        hard.push(Hole {
            func: k,
            at: k,
            kind: HoleKind::HolesFile,
            what: "the stand-in says proto = true, but no names file or protos file gives its function a prototype".into(),
        });
    }
    for k in holes.standins.keys().filter(|k| !all.contains(k)) {
        hard.push(Hole {
            func: *k,
            at: *k,
            kind: HoleKind::HolesFile,
            what: "the holes file's stand-in matches no function".into(),
        });
    }
    for &k in holes.cuts.keys().chain(&holes.cut_want) {
        let what = if !all.contains(&k) {
            "the mod's cut matches no function"
        } else if holes.standins.contains_key(&k) && !synthetic.contains(&k) {
            // A checked cut is the check's replacement (`fn_check_texts`).
            "the mod's cut is of a function the holes file replaces: cut the lift only"
        } else {
            continue;
        };
        hard.push(Hole {
            func: k,
            at: k,
            kind: HoleKind::HolesFile,
            what: what.into(),
        });
    }
    for (&f, (code, _)) in &holes.standins {
        for &k in takers
            .iter()
            .filter(|k| code.contains(&format!("f_{k:08x}(")))
        {
            hard.push(Hole {
                func: f,
                at: f,
                kind: HoleKind::HolesFile,
                what: format!("the stand-in calls f_{k:08x}, which takes r4-r11 from its callers and stops the program when called so"),
            });
        }
    }
    for (&k, (sites, _)) in &holes.takes {
        for &at in sites.iter().filter(|&&at| !soft.passes.contains(&(at, k))) {
            hard.push(Hole {
                func: k,
                at,
                kind: HoleKind::HolesFile,
                what: "the holes file's takes matches no indirect call (printed through call_fn) to a function that takes one of r4-r11 from its callers".into(),
            });
        }
        // One with no sites names a function only jumped into: stale if
        // the function takes nothing.
        if sites.is_empty() && !takers.contains(&k) {
            hard.push(Hole {
                func: k,
                at: k,
                kind: HoleKind::HolesFile,
                what: "the holes file's takes, with no sites, names a function that takes none of r4-r11 from its callers".into(),
            });
        }
    }
    // A jump into another context's function passes every register, and
    // the jumper takes from its callers what the target reads as it came
    // (`Passing::foreign`, unit `native/ram-jump-passes-regs`; m4a's
    // SoundMain sets r4, r5, r6 and r8 itself before its jump into the
    // IWRAM mixer, WarioWare's sound driver's callers before 0x080efe6d's
    // into its routines). A register the target reads that the jumper's
    // summary didn't take (the passes above didn't settle) is a hole.
    for c in &codes {
        for (&f, s) in &c.sums.by_entry {
            if holes.standins.contains_key(&f) {
                continue;
            }
            for (&k, &m) in &s.foreign {
                let Some(t) = codes
                    .iter()
                    .find_map(|o| o.sums.get(k))
                    .filter(|_| !holes.standins.contains_key(&k))
                else {
                    continue;
                };
                let missed = t.takes & m & !passing.foreign.get(&k).copied().unwrap_or(0);
                if missed != 0 {
                    let regs: Vec<String> = (4..12)
                        .filter(|r| missed & 1 << (r - 4) != 0)
                        .map(|r| format!("r{r}"))
                        .collect();
                    hard.push(Hole {
                        func: f,
                        at: f,
                        kind: HoleKind::Takes,
                        what: format!(
                            "a jump into {k:#010x}, another code context's, with {} as they came, which {k:#010x} reads at entry",
                            regs.join(", ")
                        ),
                    });
                }
            }
        }
    }
    if holes.holes_only {
        return Lifted {
            files: Vec::new(),
            report: format!(
                "gbaa-lift: {name}: {} functions; {} hard holes (--holes-only)\n",
                fns.len(),
                hard.len()
            ),
            holes: hard,
            metrics: Metrics::default(),
            cut_texts: BTreeMap::new(),
            dense_words: BTreeMap::new(),
            touches: std::mem::take(&mut soft.touches),
            spans,
            pc_table: String::new(),
            clones: String::new(),
        };
    }
    fns.sort_unstable();
    timed("validate");
    let entries_extra = one_entry(&mut out, &soft.entries, &reach, &holes.fn_names);
    // Functions that can't exit return no `Result` (unit
    // `native/lift-no-exit-result`); a stand-in's and a checked
    // function's text is the holes file's or the check's, so they keep it.
    let forced: BTreeSet<u32> = holes
        .standins
        .keys()
        .chain(holes.fn_check.keys())
        .copied()
        .collect();
    let printed = out.len();
    let never = cannot_exit(&out, &forced);
    no_result(&mut out, &never);
    // Pointer parameters typed in their signatures (unit
    // `native/lift-pointer-signatures`): not a stand-in's or a checked
    // function's, nor one a mod's cut calls (by key or name: the cut's
    // text is the mod's). Nor one a function being cut calls (`--cut`):
    // the cut is printed as the mod's build will call it
    // (native/cut-callee-shapes).
    timed("entry and result rewrites");
    let cutting: Vec<&str> = out
        .iter()
        .filter(|(k, _)| holes.cut_want.contains(k))
        .map(|(_, t)| t.as_str())
        .collect();
    let ref_skip: BTreeSet<u32> = forced
        .iter()
        .copied()
        .chain(out.iter().map(|o| o.0).filter(|k| {
            let name = holes.fn_names.get(k).map(|n| format!("{n}("));
            holes
                .cuts
                .values()
                .map(String::as_str)
                .chain(cutting.iter().copied())
                .any(|c| {
                    c.contains(&format!("f_{k:08x}"))
                        || name.as_ref().is_some_and(|n| c.contains(n))
                })
        }))
        .collect();
    ref_params::lift(&mut out, &ref_skip);
    timed("pointer parameter rewrites");
    // And results that hold a pointer, after the parameters (one it
    // typed counts as held).
    ref_results::lift(&mut out, &ref_skip);
    timed("pointer result rewrites");
    let plain = |k: u32| plain(&shapes.shaped, &never, k);
    let fns_reached: Vec<u32> = fns.iter().copied().filter(|k| reach.contains(k)).collect();
    let mut table = String::new();
    writeln!(
        table,
        "pub static FNS: [(u32, Fn); {}] = [",
        fns_reached.len()
    )
    .unwrap();
    for k in &fns_reached {
        writeln!(table, "    ({k:#010x}, {}),", plain(*k)).unwrap();
    }
    table.push_str("];\n");
    // The dense functions' entries by ID less one (native/fnref-dense);
    // empty, one line of wiring, at `--fn-ids rom`.
    let dense_fns: Vec<u32> = match holes.fn_ids_dense {
        true => dense.ids.keys().copied().collect(),
        false => Vec::new(),
    };
    writeln!(
        table,
        "\n/// By ID less one: the dense functions (`gbaa-lift --fn-ids dense`)."
    )
    .unwrap();
    match dense_fns.is_empty() {
        true => table.push_str("pub static DENSE: [Fn; 0] = [];\n"),
        false => {
            writeln!(table, "pub static DENSE: [Fn; {}] = [", dense_fns.len()).unwrap();
            for k in &dense_fns {
                writeln!(table, "    {},", plain(*k)).unwrap();
            }
            table.push_str("];\n");
        }
    }
    let n_funcs = fns.len();
    let mut main = String::new();
    main.push_str("// Generated by gbaa-lift (crates/codegen/src/native.rs). Don't edit; rerun `just lift`.\n");
    main.push_str("#![allow(unused_mut, unused_parens, unused_variables, unused_imports, unused_assignments, unreachable_code, unused_labels, non_snake_case, non_upper_case_globals, dead_code, long_running_const_eval, clippy::all)]\n\n");
    let mut pre = prelude(holes.layout);
    if !soft.rom_tables.is_empty() {
        pre.push_str(include_str!("native/prelude_rom_table.rs"));
    }
    for (on, flag) in [
        (holes.irq_at_waits, "IRQ_HOLD"),
        (holes.ime_at_waits, "IME_RELEASE"),
    ] {
        let set = format!("pub const {flag}: bool = true;");
        debug_assert!(pre.contains(&set));
        if on {
            pre = pre.replace(&set, &format!("pub const {flag}: bool = false;"));
        }
    }
    // The per-function check's build: functions checked, or helpers.
    let checking = !holes.fn_check.is_empty() || !holes.fn_check_helpers.is_empty();
    if checking {
        pre = fn_check_main(
            &pre,
            holes.fn_check.keys(),
            holes.fn_check_helpers.keys(),
            holes.fn_check_interp,
        );
    }
    main.push_str(&pre);
    main.push('\n');
    let ram_struct = globals.ram_struct(holes.layout);
    main.push_str(&ram_struct);
    for &t in &soft.ref_tys {
        main.push_str(&heap.types[t].decl());
    }
    // ROM's objects as typed statics (native/rom-data-statics): data,
    // like the names files' types, so not in `lines`.
    let mut rom_statics = rom_data.decls(&holes.names);
    if !rom_statics.is_empty() {
        rom_statics.insert_str(0, "\n/// ROM's objects the computed loads read, as views of `ROM` typed by their width.\n");
    }
    let mut rom_lines = rom_statics.lines().count();
    main.push_str(&rom_statics);
    // The I/O registers the code names (native/lift-io-names): like the
    // names' constants, not lifted code, so not in `lines`.
    let mut io_consts = String::new();
    if !soft.io_regs.is_empty() {
        io_consts.push_str("\n/// The GBA's I/O registers the code reads and writes, by address (pret's `REG_*`).\n");
        for &r in crate::io_regs::REGS
            .iter()
            .filter(|r| soft.io_regs.contains(r.0))
        {
            writeln!(
                io_consts,
                "pub const {}: u32 = {:#010x};",
                crate::io_regs::ident(r.0),
                r.1
            )
            .unwrap();
        }
    }
    let io_lines = io_consts.lines().count();
    main.push_str(&io_consts);
    // The named values the code stores and compares (native/lift-value-
    // names): like the I/O registers' names, not lifted code.
    let mut value_consts = String::new();
    let value_names = soft.value_names.take();
    if !value_names.is_empty() {
        value_consts.push_str("\n/// The named values (the names files' `[values]`: the decomp's constants and enums) a field or global the code stores or compares takes.\n");
        for (n, x) in &value_names {
            writeln!(value_consts, "pub const {n}: u32 = {x};").unwrap();
        }
    }
    let io_lines = io_lines + value_consts.lines().count();
    main.push_str(&value_consts);
    writeln!(main, "\npub const NAME: &str = {name:?};").unwrap();
    writeln!(main, "pub const ENTRY: Fn = {};\n", plain(entry)).unwrap();
    let named =
        (holes.copies <= 1 && !(holes.fn_names.is_empty() && holes.names.is_empty())).then(|| {
            named::apply(
                &mut main,
                &ram_struct,
                &mut table,
                &mut out,
                &fns,
                &holes.fn_names,
                &holes.names,
            )
        });
    // The table views have their own namespace. Emit their declarations
    // after naming so they don't claim the bare u32 addresses used by cuts.
    if !soft.rom_tables.is_empty() {
        let start = main.len();
        main.push_str("\npub mod rom_tables {\n");
        for table in soft.rom_tables.values() {
            table.declare_table(&mut main);
        }
        main.push_str("}\n");
        rom_lines += main[start..].lines().count();
    }
    // The per-function check's RAM names (native/lift-mod-run-edit-report):
    // after the names pass, which would take its strings for words in use.
    if checking {
        main.push_str(&fn_check_names::table(&holes.names, holes.types.as_deref()));
    }
    // Each statement at its block's depth (native/lift-indent): the
    // pieces above carry fixed indents. Before the cut's base text is kept,
    // so a cut and its re-cut see the same text; a cut itself is left as
    // written.
    // And a source line's comment with nothing under it goes
    // ([`drop_bare_notes`]): last, over every pass's text.
    for (k, t) in out.iter_mut() {
        if !forced.contains(k) {
            *t = chains::apply(t);
        }
        *t = indent::reindent(t);
        if !forced.contains(k) {
            *t = drop_bare_notes(t);
        }
    }
    // A mod's cut (unit `native/lift-mod-cut`): the function's text as
    // lifted kept for `gbaa-lift --cut`, then the cut's in its place.
    timed("name functions");
    let cut_texts: BTreeMap<u32, String> = out
        .iter()
        .filter(|(k, _)| holes.cut_want.contains(k) || holes.cuts.contains_key(k))
        .filter(|(k, _)| !holes.fn_check.contains_key(k))
        // As the crate's src/ has it: no block markers (pc_marks).
        .map(|(k, t)| (*k, pc_marks::strip(t).0))
        .collect();
    let mut cut_in = 0;
    for (k, t) in out.iter_mut() {
        // A checked cut goes where the check's replacement left it room,
        // after the names pass as any cut (which would rename what the
        // cut calls by name: `pen_set_`).
        if let Some(c) = holes.cuts.get(k)
            && holes.fn_check.contains_key(k)
        {
            if let Ok(r) = cut::Replacement::of(c, *k) {
                *t = t.replacen(&cut_marker(*k), &r.text, 1);
            }
            continue;
        }
        if let Some(c) = holes.cuts.get(k) {
            *t = c.clone();
            if !t.ends_with('\n') {
                t.push('\n');
            }
            cut_in += 1;
        }
    }
    // The names files' types, declared: like the names' constants, not
    // lifted code, so not in `lines`.
    // The struct globals' structs (`ram_t`, printed with `Ram`) too.
    let mut type_lines = globals.structs().lines().count();
    if let Some(maps) = &holes.fields {
        let text = fields::module(&maps.types, &soft.joined);
        type_lines += text.lines().count();
        main.push_str(&text);
    }
    let plains: Vec<String> = fns_reached.iter().map(|&k| plain(k)).collect();
    let mut files = modules::split(main, table, &plains, &out, &holes.fn_srcs, holes.copies);
    // The helpers' bodies (native/lift-helper-match), a module of their
    // own the root takes in whole.
    if helper_pats
        .iter()
        .any(|p| p.generated.is_none() || soft.helpers.calls.contains_key(&p.spec.name))
    {
        let text = helpers::module(
            &helper_pats,
            &soft.helpers,
            holes.plant_helper,
            &holes.fn_check_helpers,
        );
        files.files[0].1.push_str("mod helpers;\nuse helpers::*;\n");
        files.wiring += 2 + 6;
        files.files.push(("helpers.rs".into(), text));
    }
    // The block markers out of the text, into `pcs.txt` (native/lift-pc-markers).
    let pc_table = pc_marks::strip_modules(&mut files.files);
    if dense_fns.is_empty() {
        // DENSE's blank line, comment and empty table.
        files.wiring += 3;
    }
    // The game's text, a module of its own (native/lift-text-editable):
    // data, so not in `lines`; the prelude patches the ROM with it.
    let text_module = texts.module();
    let text_lines = text_module.lines().count();
    files.files[0].1.push_str("mod text;\n");
    files.wiring += 1;
    files.files.push(("text.rs".into(), text_module));
    if checking {
        files
            .files
            .push(("fn_check.rs".into(), FN_CHECK_DRIVER.into()));
    }
    timed("split modules");
    let blocks: usize = codes
        .iter()
        .flat_map(|c| &c.funcs)
        .map(|f| f.blocks.len())
        .sum();
    writeln!(
        report,
        "gbaa-lift: {name}: {n_funcs} functions ({} from IWRAM copies), {blocks} blocks; {} hard holes, {} stand-ins; code discovery missed, descended from {} targets: {}",
        codes[1..].iter().map(|c| c.funcs.len()).sum::<usize>(),
        hard.len(),
        soft.standins,
        gaps.len(),
        gaps.iter().map(|k| format!("{k:#010x}")).collect::<Vec<_>>().join(" ")
    )
    .unwrap();
    for h in &hard {
        writeln!(report, "  {h}").unwrap();
    }
    writeln!(report, "{}", texts.report()).unwrap();
    writeln!(
        report,
        "instructions of RAM copies the code patches (a run of {} frames; native/lift-patched-iwram-loops): {}, run as the {} versions seen besides their own; {} that may leave their block, not run so{}",
        crate::patches::FRAMES,
        patch_count.0,
        patch_count.1,
        patch_count.2,
        if holes.patches_ignored {
            " (--patches-ignored: no run, each copy run as its ROM bytes)"
        } else {
            ""
        }
    )
    .unwrap();
    writeln!(
        report,
        "falls and jumps into another function's entry, run on with the caller's registers and flags: {}{}",
        soft.falls,
        if holes.fall_as_tail_call {
            " (--fall-as-tail-call: every one a tail call, r4-r12 and the flags zeroed)"
        } else {
            ""
        }
    )
    .unwrap();
    // What is left: those still returning one that the text says can't
    // exit (0 unless the rewrite missed one).
    let result_left = cannot_exit(&out, &forced)
        .into_iter()
        .filter(|k| out.iter().any(|(o, t)| o == k && returns_result(t, *k)))
        .count();
    writeln!(
        report,
        "functions that can't exit, themselves or through a callee, printed without Result<_, Exit> (native/lift-no-exit-result): {} of {printed}; still returning one: {result_left}",
        never.len()
    )
    .unwrap();
    writeln!(
        report,
        "bank_sp calls printed: {} ({} stores' or waits' left out, the bank already holding their sp; {} left out of frameless functions)",
        soft.bank_sp_calls, soft.banks_left_out, soft.banks_frameless
    )
    .unwrap();
    writeln!(
        report,
        "flag writes printed: {}, of which nothing reads {}{}",
        soft.flag_writes,
        soft.dead_flag_writes,
        if holes.keep_dead_writes {
            " (--keep-dead-writes: every write of a register or flag printed)"
        } else {
            ""
        }
    )
    .unwrap();
    writeln!(
        report,
        "register locals: {} writes printed, {} register values as lets of their own; \
         {} registers and flags taken at entries, {} functions taking one never read as it came; \
         {} functions' bodies in their plain entry, parameters by name, {} packing them into Regs::call",
        soft.reg_writes, soft.reg_lets, soft.unpacked, soft.unpacked_unread, soft.body_in_plain, soft.regs_call
    )
    .unwrap();
    writeln!(
        report,
        "value lets printed: {}, values printed inside their use: {}, lets named for what they hold: {}{}",
        soft.value_lets,
        soft.inlined,
        soft.lets_named,
        if holes.keep_temps {
            " (--keep-temps: every value its own let)"
        } else {
            ""
        }
    )
    .unwrap();
    writeln!(
        report,
        "loops printed as for: {}, as loop: {}{}",
        soft.loops_for,
        soft.loops_plain,
        if holes.no_for_loops {
            " (--no-for-loops: every loop a loop)"
        } else {
            ""
        }
    )
    .unwrap();
    if holes.irq_at_waits {
        writeln!(
            report,
            "--irq-at-waits: IRQs run at waits whatever the CPSR's I bit (stage A's old Game::cpsr)"
        )
        .unwrap();
    }
    if holes.ime_at_waits {
        writeln!(
            report,
            "--ime-at-waits: an IRQ pending when IME is set again waits for the next wait (the old IME)"
        )
        .unwrap();
    }
    writeln!(
        report,
        "parameters and results from the summaries: {} functions shaped; four registers for the {} whose summary has a hole and the {} whose parameters rest on a callee's run that stopped at a hole; read after a tail call by value: {{{}}}",
        shapes.shaped.len(),
        soft.summary_holes,
        soft.callee_holes,
        reg_list(shapes.by_value as u16)
    )
    .unwrap();
    for (f, c) in &shapes.callee_hole {
        writeln!(report, "  f_{f:08x}: through f_{c:08x}").unwrap();
    }
    // Prototype shapes (native/lift-signature-holes): those taken, and
    // each refused by name with why.
    writeln!(
        report,
        "parameters and results from the prototypes: {} functions of {} with one ({} of them with a summary hole); refused for {}, where the summaries prove the prototype wrong{}",
        shapes.from_proto.len(),
        holes.protos.len(),
        shapes
            .from_proto
            .iter()
            .filter(|k| codes.iter().any(|c| c.sums.get(**k).is_some_and(|s| !s.holes.is_empty())))
            .count(),
        shapes.refused.len(),
        match holes.plant_proto {
            Some(k) => format!("; --plant-proto: f_{k:08x} taken to return nothing"),
            None => String::new(),
        } + &holes
            .plant_protos
            .iter()
            .map(|k| format!("; --plant-protos: f_{k:08x}'s taken unchecked"))
            .collect::<String>()
    )
    .unwrap();
    for (f, why) in &shapes.refused {
        let name = holes.fn_names.get(f).map_or("", String::as_str);
        writeln!(report, "  prototype refused: f_{f:08x} {name}: {why}").unwrap();
    }
    report.push_str(&hole_causes(
        &codes,
        sum_shapes.as_ref().unwrap_or(&shapes),
        holes,
    ));
    if let Some(alone) = &sum_shapes {
        report.push_str(&proto_agreement(&alone.shaped, holes));
    }
    writeln!(
        report,
        "callee-saves not proven (soft: each function's r4-r11 and sp are its own locals): {}",
        soft.unproven.len()
    )
    .unwrap();
    for (f, why) in &soft.unproven {
        writeln!(report, "  f_{f:08x}: {why}").unwrap();
    }
    // The stack frames of the functions printed (a stand-in's isn't).
    let frames: Vec<&Frame> = codes
        .iter()
        .flat_map(|c| {
            c.funcs
                .iter()
                .filter(|f| !holes.standins.contains_key(&f.entry))
                .filter_map(|f| c.frames.get(&f.entry))
        })
        .collect();
    let slots: usize = frames.iter().map(|f| f.slots.len()).sum();
    let escaping: usize = frames.iter().map(|f| f.escaping()).sum();
    let by_kind = Kind::ALL
        .iter()
        .map(|&k| {
            let n: usize = frames
                .iter()
                .flat_map(|f| &f.slots)
                .filter(|s| s.escapes & k as u8 != 0)
                .count();
            format!("{} {n}", k.what())
        })
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(
        report,
        "stack frames (native/frame.rs): {slots} slots in {} functions with any, {escaping} of them escaping ({by_kind}); {} functions lose sp's offset; sp-relative accesses left in memory to slots that don't escape {}, that do {}, in the caller's frame {}",
        frames.iter().filter(|f| !f.slots.is_empty()).count(),
        frames.iter().filter(|f| f.lost).count(),
        soft.sp_slots[0],
        soft.sp_slots[1],
        soft.sp_slots[2],
    )
    .unwrap();
    {
        let (mut slots, mut fns, mut acc, mut borrowed, mut ptrs, mut objs) = (0, 0, 0, 0, 0, 0);
        for (c, l) in codes.iter().zip(&lends) {
            slots += l.lent.values().map(BTreeSet::len).sum::<usize>();
            objs += l.objects.values().map(Vec::len).sum::<usize>();
            fns += l.lent.len();
            acc += l.accesses(&c.frames);
            borrowed += l
                .borrowed
                .values()
                .map(|m| m.count_ones() as usize)
                .sum::<usize>();
            ptrs += l.pointers;
        }
        writeln!(
            report,
            "lent slots (native/lift-stack-arrays): {slots} escaping slots in {fns} functions lend their address only to borrowed parameters ({borrowed} of {ptrs} pointer parameters borrowed), {acc} sp-relative accesses to them; printed (native/lift-lent-print) as {objs} host locals, {} accesses through a Lent",
            soft.lent_accesses
        )
        .unwrap();
        let typed: usize = lent_types
            .iter()
            .map(|l| l.objects.values().map(BTreeMap::len).sum::<usize>())
            .sum();
        let untyped: usize = lent_types.iter().map(|l| l.untyped).sum();
        let params: usize = lent_types.iter().map(|l| l.params.len()).sum();
        writeln!(
            report,
            "lent locals typed (native/lift-stack-typed-locals): {typed} of {} host locals of their DWARF variable's type, {params} borrowed parameters of one; {untyped} left bytes",
            typed + untyped
        )
        .unwrap();
    }
    match (&fnrefs, &holes.skip_fn_flow) {
        (Some(f), _) => report.push_str(&f.0.report(&f.1, &f.2)),
        (None, why) => writeln!(
            report,
            "function addresses (native/fnref-flow): not followed, as the holes file says: {}",
            why.as_deref().unwrap_or("")
        )
        .unwrap(),
    }
    if fnrefs.is_some() {
        writeln!(
            report,
            "dense IDs (native/fnref-dense, --fn-ids {}): {} functions every address of which the flow proved, IDs 1 to {}: {} ROM words and {} constants in the code hold one{}; {} function words in ROM and code constants left as keys",
            if holes.fn_ids_dense { "dense" } else { "rom: the plan, not printed" },
            dense.ids.len(),
            dense.ids.len(),
            dense.words.len(),
            dense.at.len(),
            if dense.ids.is_empty() {
                String::new()
            } else {
                format!(
                    " ({})",
                    dense
                        .ids
                        .iter()
                        .map(|(k, id)| format!("f_{k:08x} {id}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            },
            dense.left,
        )
        .unwrap();
        let list: Vec<String> = static_keys
            .iter()
            .map(|(w, k)| {
                let o = rom_data.overlapping(*w, *w + 4).expect("in a static");
                format!("{w:#010x} f_{k:08x} in {}", o.name)
            })
            .collect();
        writeln!(
            report,
            "function words in ROM statics left as keys (native/rom-statics): {}{}{}",
            list.len(),
            if list.is_empty() { "" } else { ": " },
            list.join(", ")
        )
        .unwrap();
    }
    let list: Vec<String> = rom_left
        .iter()
        .map(|(at, lo, hi, w)| {
            let st = codes
                .iter()
                .find_map(|c| c.ctx.disc.rec.accesses.get(at))
                .map_or(0, |x| x.stride);
            format!("{at:#010x} u{} {lo:#010x}..={hi:#010x} by {st}", w * 8)
        })
        .collect();
    writeln!(
        report,
        "computed ROM loads no static holds (native/rom-statics; load_computed_rom counts those printed): {}{}{}",
        list.len(),
        if list.is_empty() { "" } else { ": " },
        list.join(", ")
    )
    .unwrap();
    writeln!(
        report,
        "indirect call arguments (native/indirect-call-args): {} of {} call_fn calls have a complete callee set, {} of them passing all of r0-r3; of the {} complete sets, {} have callees whose summaries read all four between them, {} a four-register callee (a summary hole, a stand-in)",
        soft.indirect_complete,
        soft.indirect,
        soft.indirect_four_complete,
        sets.len(),
        args.union_four,
        args.four_reg_callee,
    )
    .unwrap();
    writeln!(
        report,
        "registers by caller (native/metroid-entry-reads): {} functions take one of r4-r11 as it came, passed by each direct call and tail call{}; {} indirect calls pass them as the holes file says",
        soft.takers.len(),
        soft.takers
            .iter()
            .map(|&(k, m)| {
                let regs: Vec<String> = (4..12)
                    .filter(|r| m & 1 << (r - 4) != 0)
                    .map(|r| format!("r{r}"))
                    .collect();
                format!(" f_{k:08x} {}", regs.join(" "))
            })
            .collect::<Vec<_>>()
            .concat(),
        soft.passes.len(),
    )
    .unwrap();
    writeln!(
        report,
        "alignment from callers (native/lift-aligned-params): {} functions entered knowing low bits of a register 0; {} load rotates dropped by what a block starts knowing{}",
        align_in.len(),
        soft.rotates_by_flow.len(),
        match holes.plant_aligned {
            Some(k) => format!("; --plant-aligned: f_{k:08x} taken to be passed r0-r3 word-aligned"),
            None => String::new(),
        }
    )
    .unwrap();
    writeln!(
        report,
        "registers given back (native/lift-gives): {} functions give back one of r4-r11 they changed{}; {} direct calls take them",
        soft.givers.len(),
        soft.givers
            .iter()
            .map(|&(k, m)| {
                let regs: Vec<String> = (4..12)
                    .filter(|r| m & 1 << (r - 4) != 0)
                    .map(|r| format!("r{r}"))
                    .collect();
                format!(" f_{k:08x} {}", regs.join(" "))
            })
            .collect::<Vec<_>>()
            .concat(),
        soft.gives_taken,
    )
    .unwrap();
    writeln!(
        report,
        "flags given back (native/imperium-stops-302): {} functions give a caller the flags it reads after the call{}",
        flag_gives.len(),
        flag_gives
            .iter()
            .map(|(&k, &m)| {
                let fl: String = Flag::ALL
                    .into_iter()
                    .filter(|fl| m & 1 << fl.index() != 0)
                    .map(|fl| &flag(fl)[..1])
                    .collect();
                format!(" f_{k:08x} {}", fl.to_uppercase())
            })
            .collect::<String>(),
    )
    .unwrap();
    writeln!(
        report,
        "stack locals (native/frame-locals): {} slots in {} functions printed as Rust locals, {} loads and stores to them; {} calls write the locals to the frame first",
        soft.local_slots,
        soft.local_fns,
        soft.locals,
        frames.iter().map(|f| f.flush.len()).sum::<usize>(),
    )
    .unwrap();
    writeln!(
        report,
        "frames gone (native/lift-frame-gone): {} functions keep nothing of their frame in memory and print no sp arithmetic, {} of them still passing sp on (a callee's or a BIOS call's frame, bank_sp); {} more with no slot escaping keep their sp arithmetic to pass sp on as the guest has it, to code that may store a stack address outside the stack (which the native check holds to the guest's) or that runs on their frame (written to memory for it), {} print sp arithmetic for no such reason; {} stack locals left out, written and never read; {} functions return their entry lr{}",
        soft.frameless,
        soft.frameless_pass_sp,
        soft.sp_arith_exact,
        soft.sp_arith_unescaped,
        soft.locals_unread,
        soft.lr_returned.len(),
        soft.lr_returned
            .iter()
            .map(|k| format!(" {k:#010x}"))
            .collect::<String>(),
    )
    .unwrap();
    writeln!(
        report,
        "IRQ rule of exact sp (native/lift-frame-exact-irq-reach): {}; {} functions the IRQ wrappers reach need sp exactly themselves{}",
        if sp_exact.irq { "on" } else { "off" },
        sp_exact.holders.len(),
        sp_exact.holders
            .iter()
            .map(|(k, (why, way))| {
                let way: String = way.iter().map(|w| format!(" from {w:#010x}")).collect();
                format!("\n  {k:#010x}{way}: {why}")
            })
            .collect::<String>(),
    )
    .unwrap();
    if !soft.traps.is_empty() {
        let at: BTreeSet<u32> = soft.traps.iter().copied().collect();
        let at: Vec<String> = at.iter().map(|a| format!("{a:#010x}")).collect();
        writeln!(
            report,
            "compilers' traps (native/lift-undefined-insns): {} `udf`s the compiler ends a path with, known by their encoding alone; each is a panic naming it, not a hard hole (printed where its function has no hard hole, which is a `compile_error!` whole): {}",
            at.len(),
            at.join(" "),
        )
        .unwrap();
    }
    let left: Vec<String> = soft
        .pairs_left
        .iter()
        .map(|a| format!("{a:#010x}"))
        .collect();
    writeln!(
        report,
        "narrowing idioms (native/lift-narrowing-casts): {} printed as casts; {} of the guest's {} shift pairs still printed as two shifts, by their second shift{}{}",
        soft.narrowings.len(),
        left.len(),
        soft.shift_pairs.len(),
        if left.is_empty() { "" } else { ": " },
        left.join(" "),
    )
    .unwrap();
    let chains: Vec<String> = soft
        .mask_chains
        .iter()
        .map(|a| format!("{a:#010x}"))
        .collect();
    writeln!(
        report,
        "mask chains (native/lift-mask-fold): {} links of `&` or `|` with constants folded into the next one's mask; {} chains left, their inner link used once but a `let` (it reads what is written before its use), by the outer link's instruction{}{}",
        soft.masks_folded,
        chains.len(),
        if chains.is_empty() { "" } else { ": " },
        chains.join(" "),
    )
    .unwrap();
    let objs = |st| soft.access.get(&(st, Where::Object)).copied().unwrap_or(0);
    writeln!(
        report,
        "pointers into one global (native/ref-in-object): {} loads and {} stores through a computed address the value sets bound to one typed global; {} computed RAM accesses no one global explains (pointer arithmetic the types don't explain)",
        objs(false),
        objs(true),
        soft.unexplained,
    )
    .unwrap();
    let refs = |st| soft.access.get(&(st, Where::Ref)).copied().unwrap_or(0);
    writeln!(
        report,
        "heap pointers (native/ref-heap): {} loads and {} stores through a Ref<T>, {} types; {} accesses through an object's pointer no type explains (left as bytes; {} sites' objects may be in a static array); the run took {} rounds, {:.1} s{}",
        refs(false),
        refs(true),
        soft.ref_tys.len(),
        soft.ref_unexplained,
        heap.statics.len(),
        heap.rounds,
        heap.secs,
        if heap.unsettled { " and didn't settle: nothing typed" } else { "" },
    )
    .unwrap();
    if holes.fields.is_some() {
        writeln!(
            report,
            "named fields (native/lift-typed-access): {} accesses through a pointer the names files type print as a named field, {} as bytes inside one; {} of them as an element by a variable index (native/lift-index-names); {} values print as an element's or its field's address by name (native/lift-element-address)",
            soft.named_fields, soft.named_inside, soft.named_index, soft.elem_addrs.len(),
        )
        .unwrap();
        writeln!(
            report,
            "bitfields (native/lift-bitfields): {} writes print as set_bits or a struct global's setter, {} loads as a struct global's getter, {} accesses of several fields through their joined accessor, {} accesses holding bitfields name none (left as arithmetic)",
            soft.bitfield_sets, soft.bitfield_global_reads, soft.bitfield_joined, soft.bitfield_arith,
        )
        .unwrap();
    }
    for &at in holes.open_bus.keys() {
        if !soft.open_bus_printed.contains(&at) {
            let h = Hole {
                func: at,
                at,
                kind: HoleKind::HolesFile,
                what: "[[open_bus]]: no load printed there".into(),
            };
            writeln!(report, "  {h}").unwrap();
            hard.push(h);
        }
    }
    if let Some(k) = holes.plant_aligned
        && !all.contains(&k)
    {
        let h = Hole {
            func: k,
            at: k,
            kind: HoleKind::HolesFile,
            what: "--plant-aligned: no lifted function has that key".into(),
        };
        writeln!(report, "  {h}").unwrap();
        hard.push(h);
    }
    if let Some(at) = holes.plant_div
        && !soft.planted_div
    {
        let h = Hole {
            func: at,
            at,
            kind: HoleKind::HolesFile,
            what: "--plant-div: no call of libgcc's division printed as / or % there".into(),
        };
        writeln!(report, "  {h}").unwrap();
        hard.push(h);
    }
    if let Some(at) = holes.plant_lent
        && !soft.planted_lent
    {
        let h = Hole {
            func: at,
            at,
            kind: HoleKind::HolesFile,
            what: "--plant-lent: no store through a borrowed parameter there".into(),
        };
        writeln!(report, "  {h}").unwrap();
        hard.push(h);
    }
    if let Some(at) = holes.plant_slot
        && !soft.planted_slot
    {
        let h = Hole {
            func: at,
            at,
            kind: HoleKind::HolesFile,
            what: "--plant-slot: no store to a stack local there".into(),
        };
        writeln!(report, "  {h}").unwrap();
        hard.push(h);
    }
    timed("report");
    let mut m = Metrics::default();
    let n = |x: usize| x as u64;
    // The prelude is hand-written, not lifted: its own metric, which may
    // rise with the evidence of why; `lines` (the lifted code, stand-ins
    // included) only goes down.
    let prelude = pre.lines().count();
    let all_lines: usize = files.files.iter().map(|(_, t)| t.lines().count()).sum();
    let const_lines = named.map_or(0, |n| n.const_lines);
    // The text comments ([`Holes::text`]) aren't lifted code either.
    let text_notes: usize = files
        .files
        .iter()
        .map(|(_, t)| {
            t.lines()
                .filter(|l| l.trim_start().starts_with(TEXT_NOTE))
                .count()
        })
        .sum();
    // Nor the register variables' comments ([`local_names`]).
    let local_notes: usize = files
        .files
        .iter()
        .map(|(_, t)| {
            t.lines()
                .filter(|l| l.trim_start().starts_with(local_names::LOCAL_NOTE))
                .count()
        })
        .sum();
    // Nor are the source lines' ([`Holes::lines`]).
    let line_notes: usize = files
        .files
        .iter()
        .map(|(_, t)| t.lines().filter(|l| is_line_note(l)).count())
        .sum();
    m.push(
        "lines",
        n(all_lines
            - files.wiring
            - prelude
            - const_lines
            - type_lines
            - rom_lines
            - io_lines
            - text_notes
            - local_notes
            - line_notes
            - text_lines),
    );
    // The integer casts the lifted functions print (native/lift-cast-types):
    // in the function modules ([`modules::is_module`]).
    let n_casts: usize = files
        .files
        .iter()
        .filter(|(p, _)| modules::is_module(p))
        .map(|(_, t)| casts::count(t))
        .sum();
    m.push("casts", n(n_casts));
    // Only where the names files give DWARF variables or prototypes.
    if holes.dwarf.is_some() {
        m.push("locals_named", n(soft.locals_named));
        m.push("regs_split", n(soft.regs_split));
        m.push("reg_webs_added", n(soft.reg_webs_added));
        m.push("reg_webs_typed", n(soft.reg_webs_typed));
        m.push("locals_noted", n(soft.locals_noted));
        m.push("params_folded", n(soft.params_folded));
    }
    m.push("io_named", soft.io_named);
    m.push("values_named", soft.values_named.get());
    m.push("io_unnamed", soft.io_unnamed);
    m.push("text_notes", n(text_notes));
    m.push("line_notes", n(line_notes));
    m.push("text_statics", n(texts.texts.len()));
    m.push("texts_left", n(texts.left.len()));
    m.push("lines_prelude", n(prelude));
    m.push("lines_types", n(type_lines));
    m.push("rom_statics", n(rom_data.len()));
    m.push("rom_refs", n(soft.rom_refs.len()));
    m.push("functions", n(n_funcs));
    m.push(
        "functions_iwram",
        n(codes[1..].iter().map(|c| c.funcs.len()).sum::<usize>()),
    );
    m.push("functions_lifted", n(n_funcs - soft.standins));
    // Library recognition (docs/native-stage-b.md, "Recognising the agb library") is parked:
    // nothing is recognised yet, and nothing replaced but the stand-ins.
    m.push("functions_recognised", 0);
    m.push("functions_unrecognised", n(n_funcs));
    m.push("functions_replaced", n(soft.standins));
    m.push("standins", n(soft.standins));
    m.push("functions_summary_hole", n(soft.summary_holes));
    m.push(
        "four_register_functions_without_summary_hole",
        n(soft.four_reg_clean),
    );
    m.push("callee_saves_unproven", n(soft.unproven.len()));
    m.push("hard_holes", n(hard.len()));
    // One entry per function (native/lift-one-entry): the entries the
    // lifted functions print beyond their one (an extended entry, an
    // adapter), and the guest pc set outside the prelude's `pc`, which
    // only the crate's `guest-pc` feature turns on.
    m.push("entries_beyond_one", n(entries_extra));
    // Functions that can't exit yet still return `Result<_, Exit>`
    // (native/lift-no-exit-result; barred at 0).
    m.push("functions_result_unneeded", n(result_left));
    m.push(
        "guest_pc_plain",
        n(out
            .iter()
            .map(|(_, t)| t.matches("guest_pc::set(").count())
            .sum()),
    );
    m.push("blocks", n(blocks));
    // Structured code (native/lift-structured): the functions and blocks
    // printed from the structuring plan, and their share in percent (no
    // bars: they should rise); those left in a `match b` (barred).
    let pct = |x: usize, of: usize| (x * 100).checked_div(of).unwrap_or(100) as u64;
    let (fs, fm) = (soft.fns_structured, soft.fns_match);
    let (bs, bm) = (soft.blocks_structured, soft.blocks_match);
    m.push("functions_structured", n(fs));
    m.push("functions_structured_pct", pct(fs, fs + fm));
    m.push("functions_in_match", n(fm));
    m.push("blocks_structured", n(bs));
    m.push("blocks_structured_pct", pct(bs, bs + bm));
    m.push("blocks_in_match", n(bm));
    // Compare trees on one value printed as a `match` (native/lift-switch-
    // match; no bar), the blocks they took in besides their first, and the
    // blocks with two or more such compares left as `if`s (barred).
    m.push("compare_trees_matched", n(soft.compare_trees));
    m.push("compare_tree_blocks", n(soft.compare_tree_blocks));
    m.push("compare_trees_left", n(soft.compare_trees_left));
    // Narrowing idioms (native/lift-narrowing-casts): the guest's shift
    // pairs still printed as two shifts (barred), and the narrowings
    // printed (no bar: they should rise).
    m.push("shift_pairs_left", n(soft.pairs_left.len()));
    m.push("narrowing_casts", n(soft.narrowings.len()));
    // Chains of `&` or `|` with constants (native/lift-mask-fold): the
    // links folded into one mask (no bar), and the chains left, each a
    // link whose inner link is used once but prints as a `let` (barred).
    m.push("masks_folded", soft.masks_folded);
    m.push("mask_chains", n(soft.mask_chains.len()));
    // Loads' rotates by their address's low bits still printed, the
    // address not proven aligned (native/lift-aligned-loads; barred).
    m.push("load_rotates_left", n(soft.rotates_left.len()));
    // Flag writes printed that nothing reads (native/lift-dead-writes):
    // none, but with --keep-dead-writes.
    m.push("dead_flag_writes", soft.dead_flag_writes);
    // `bank_sp` calls printed: one per run of stores at one sp
    // (native/lift-bank-sp-once).
    m.push("bank_sp_calls", soft.bank_sp_calls);
    // Frames gone (native/lift-frame-gone): functions printing sp
    // arithmetic though no slot of their frame escapes, and functions
    // returning a register that holds only their entry lr (both barred).
    m.push("sp_arith_unescaped", n(soft.sp_arith_unescaped));
    // Functions whose frame is in locals alone but keep their sp
    // arithmetic to pass sp on as the guest has it, to code that may
    // store a stack address outside the stack or that runs on their frame
    // (native/lift-frame-exact-narrow).
    m.push("sp_arith_exact", n(soft.sp_arith_exact));
    // The functions the IRQ wrappers reach that need sp exactly
    // themselves, each turning the IRQ rule on (barred, at 0 the rule is
    // off; native/lift-frame-exact-irq-reach).
    m.push("sp_irq_holders", n(sp_exact.holders.len()));
    m.push("lr_returned", n(soft.lr_returned.len()));
    // The `let`s of IR values printed (native/lift-inline-temps): a pure
    // value used once, or a constant, prints inside its use instead.
    m.push("value_lets", soft.value_lets);
    // Of those, the ones named for what they hold (native/lift-let-names).
    m.push("lets_named", n(soft.lets_named));
    // Of those, the ones declared `i32` (native/lift-signed-values).
    m.push("lets_signed", n(soft.lets_signed));
    // Pointer variables declared `Ref<T>` (native/lift-pointer-types; no
    // bar: they should rise), by where the type came from: the names
    // files' (`t::…`) and the heap runs' (proven); and the typed pointers
    // still made at a use, `Ref::<T>::new(…)` (barred).
    m.push("refs_bound_named", n(soft.refs_bound_named));
    m.push("refs_bound_proven", n(soft.refs_bound_proven));
    // Pointer types the lift proves from its parameters' accesses, with
    // no names file's type, scored against the prototypes' DWARF types
    // (native/lift-proven-pointer-types; no bars: a measurement).
    if let Some(t) = &holes.types {
        let p = proven_types::score(t, &soft.proven);
        m.push("proven_types_agree", n(p.agree));
        m.push("proven_types_disagree", n(p.disagree));
        m.push("proven_types_unproven", n(p.unproven));
    }
    // Register locals (native/lift-register-locals): writes of r0-r12's
    // mut locals printed (a value only its block reads is a `let`), and
    // functions whose entry unpacks a register or flag never read as it
    // came (bar 0).
    m.push("reg_local_writes", soft.reg_writes);
    m.push("unpacked_unread", n(soft.unpacked_unread));
    m.push("plain_entry_bodies", n(soft.body_in_plain));
    m.push("regs_call_entries", n(soft.regs_call));
    // Prototype shapes (native/lift-signature-holes): taken (no bar: it
    // should rise) and refused where the summaries prove one wrong.
    m.push("proto_shapes", n(shapes.from_proto.len()));
    m.push("proto_shapes_refused", n(shapes.refused.len()));
    // The `let`s nothing reads, and the sums still printed as
    // `add_with_carry(..).0` (native/lift-plain-arith): none.
    let text = || files.files.iter().map(|(_, t)| t.as_str());
    m.push("unread_lets", text().map(unread::unread_lets).sum());
    m.push("adc_sums", text().map(unread::adc_sums).sum());
    // Results (native/lift-returns-read): shaped functions giving back
    // more than one register, and the calls assigning such a tuple
    // (both barred; C gives back one value or none), the calls in the
    // function modules ([`modules::is_module`]), not the prelude's.
    m.push(
        "results_several",
        n(shapes
            .shaped
            .values()
            .filter(|sh| sh.results.count_ones() > 1)
            .count()),
    );
    m.push(
        "tuple_calls",
        files
            .files
            .iter()
            .filter(|(p, _)| modules::is_module(p))
            .map(|(_, t)| unread::tuple_calls(t))
            .sum(),
    );
    m.push("ref_new_at_use", text().map(ref_binds::at_use).sum());
    m.push("params_rebound", text().map(ref_params::rebound).sum());
    m.push("returns_addr", text().map(ref_results::returns_addr).sum());
    // Lent stack locals (native/lift-stack-typed-locals): those of their
    // DWARF variable's type (no bar: it should rise), and those left
    // bytes (barred).
    m.push(
        "lent_locals_typed",
        n(lent_types
            .iter()
            .map(|l| l.objects.values().map(BTreeMap::len).sum::<usize>())
            .sum()),
    );
    m.push(
        "lent_locals_untyped",
        n(lent_types.iter().map(|l| l.untyped).sum()),
    );
    // libgcc's division (native/lift-libgcc-div): the calls printed as
    // `/` or `%` (no bar: it should rise) and those left as calls (barred).
    m.push("libgcc_divisions", soft.divisions);
    m.push("libgcc_div_calls", soft.div_calls);
    // A field's address in a register, on its base (native/lift-field-base):
    // the accesses printed so (no bar: it should rise), and the `::to(` left.
    m.push("field_bases", soft.field_bases);
    m.push("ref_to_at_use", text().map(ref_binds::to_at_use).sum());
    // Structured loops (native/lift-for-loops): those printed as `for`
    // (no bar: it should rise) and the rest, as `loop` (barred).
    m.push("loops_for", soft.loops_for);
    m.push("loops_not_for", soft.loops_plain);
    // Indexing by a `for`'s variable (native/lift-for-index): the `for`s
    // whose body still multiplies or shifts it (barred), and the pointers
    // stepped beside it printed as the element they are (no bar).
    m.push("for_counter_arith", soft.for_counter_arith);
    m.push("for_stepped_elements", soft.ptrs_stepped);
    // Joins (native/lift-join-shape): the labelled blocks printed, where
    // the flow isn't an `if`, a `match` or a loop's, and the guest blocks
    // whose code printed more than once (both barred).
    m.push("labelled_blocks", soft.labelled_blocks);
    m.push("blocks_printed_again", soft.blocks_printed_again);
    // Arm values (native/lift-arm-values): labelled blocks printed as the
    // return after them or as an `if`'s other arm (no bar: they should
    // rise), and those left, by why (no bar: labelled_blocks is theirs).
    m.push("joins_to_return", soft.joins_to_return);
    m.push("joins_to_else", soft.joins_to_else);
    // A value chosen in each arm printed as the `if`'s or `match`'s
    // (readable/lift-arm-let-values): those printed (no bar: it should
    // rise) and those a check left (barred).
    m.push("arm_values", soft.arm_values.done);
    m.push("arm_values_left", soft.arm_values.left);
    m.push("collapsed_decls", soft.collapse.decls);
    m.push("collapsed_copies", soft.collapse.copies);
    for w in joins::Left::ALL {
        m.push(w.metric(), soft.joins_left.get(&w).copied().unwrap_or(0));
    }
    m.push_accesses(&soft.access);
    m.push("ram_globals", n(globals.0.len()));
    m.push("pointer_unexplained", soft.unexplained);
    m.push(
        "ref_accesses",
        soft.access.get(&(false, Where::Ref)).copied().unwrap_or(0)
            + soft.access.get(&(true, Where::Ref)).copied().unwrap_or(0),
    );
    m.push("ref_types", n(soft.ref_tys.len()));
    m.push("ref_unexplained", soft.ref_unexplained);
    m.push("named_field_accesses", soft.named_fields);
    m.push("named_inside_accesses", soft.named_inside);
    m.push("named_index_accesses", soft.named_index);
    m.push("named_element_addresses", n(soft.elem_addrs.len()));
    // Only a lift with types has it, and its bar: what the types leave.
    if holes.fields.is_some() {
        let unknown = |st| soft.access.get(&(st, Where::Unknown)).copied().unwrap_or(0);
        m.push(
            "computed_unknown_unnamed",
            unknown(false) + unknown(true) - soft.named_unknown,
        );
        m.push("bitfield_arith", soft.bitfield_arith);
        m.push("bitfield_joined", soft.bitfield_joined);
        m.push("bitfield_sets", soft.bitfield_sets);
    }
    m.push("sp_accesses_local_slot", soft.sp_slots[0]);
    m.push("sp_accesses_escaping_slot", soft.sp_slots[1]);
    m.push("sp_accesses_callers_frame", soft.sp_slots[2]);
    m.push("call_fn_calls", n(soft.indirect));
    m.push("call_fn_complete", n(soft.indirect_complete));
    m.push("call_fn_four_complete", n(soft.indirect_four_complete));
    m.push("jumps_by_value", n(soft.dyn_jumps));
    m.push("branches_on_raw_flags", soft.raw_flag_branches);
    m.push("entry_lr_returns", n(soft.lr_returns));
    m.push("entry_lr_returns_call_fn", n(soft.lr_returns_call_fn));
    m.push("closed_tables", n(soft.closed_tables));
    m.push("tables_by_case", n(soft.tables_by_case));
    if let Some(f) = &fnrefs {
        let fn_proven = f.1.keys().filter(|w| f.0.proven(**w)).count();
        m.push("fn_words_proven", n(fn_proven));
        m.push("fn_words_not_proven", n(f.1.len() - fn_proven));
        m.push("fn_ids_dense", n(dense.ids.len()));
        m.push("fn_keys_left", dense.left);
        m.push("rom_static_fn_keys", n(static_keys.len()));
    }
    // Only a lift with names has them (native/lift-data-names-inline):
    // the data constants named, and those inside a named datum left as
    // numbers (barred).
    if let Some(d) = named {
        m.push("data_constants_named", n(d.constants));
        m.push("data_constants_unnamed", n(d.unnamed));
    }
    m.push("gap_targets", n(gaps.len()));
    writeln!(
        report,
        "modules (native/modules.rs): {} files under src/, the largest {} lines{}",
        files.files.len(),
        files
            .files
            .iter()
            .map(|(_, t)| t.lines().count())
            .max()
            .unwrap_or(0),
        if holes.copies > 1 {
            format!(
                " (--copies {}: a synthetic lift, not the program)",
                holes.copies
            )
        } else {
            String::new()
        }
    )
    .unwrap();
    if let Some(n) = named {
        writeln!(report, "{}", n.line()).unwrap();
    }
    if cut_in != 0 {
        writeln!(
            report,
            "a mod's cut (gbaa-lift --replace's [[cut]]): {cut_in} functions printed as the mod has them"
        )
        .unwrap();
    }
    if let Some(l) = typed_line {
        writeln!(report, "{l}").unwrap();
    }
    // The repeated pure regions over every printed function
    // (readable/lift-clone-count, [`clones`]): the top in the report, all
    // of them in clones.txt.
    timed("metrics");
    let clone_list = std::mem::take(&mut soft.clones).finish();
    report.push_str(&clones::report(&clone_list, &holes.fn_names, 20, 6));
    report.push_str(&helpers::report(
        &helper_pats,
        &soft.helpers,
        &holes.fn_names,
    ));
    let clones = clones::list(&clone_list, &holes.fn_names);
    writeln!(
        report,
        "metrics (`name value`; bars: crates/codegen/lift-check.toml):"
    )
    .unwrap();
    report.push_str(&m.lines());
    timed("clones");
    Lifted {
        files: files.files,
        holes: hard,
        report,
        metrics: m,
        cut_texts,
        dense_words: match holes.fn_ids_dense {
            true => dense.words,
            false => BTreeMap::new(),
        },
        touches: soft.touches,
        spans,
        pc_table,
        clones,
    }
}

/// The ROM targets `funcs` jump to (not call: a call's return site with
/// no code follows a call that never returns) where discovery found no
/// code.
fn missing(ctx: &Ctx, funcs: &[Func]) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    for gb in funcs.iter().flat_map(|f| f.blocks.values()) {
        for x in exits(ctx, gb) {
            // A `bx` to a known place (a `bx pc` veneer's ARM code) too.
            if let Plan::Static(k)
            | Plan::Rekey(k)
            | Plan::Dynamic {
                target: Some(k), ..
            } = x.plan
                && (0x0800_0000..0x0A00_0000).contains(&(k & !1))
                && !ctx.is_code(k)
            {
                out.insert(k);
            }
        }
    }
    out
}

/// Take the ROM from `k` (a key) as code, up to the next instruction
/// discovery has, a Thumb `bx pc` or an ARM `b`, `bx lr` or `bx pc`, or
/// 64 instructions on: the block builder stops at the first exit, so what
/// lies past it is used only if something reaches it.
/// A Thumb `bl`'s halves are joined, the prefix's entry too if discovery
/// split them.
pub(crate) fn force_code(rom: &[u8], disc: &mut Discovery, k: u32) {
    use analysis::discovery::{Code, Evidence};
    use armv4t::decode::{Cond, Instr, Reg, decode_arm, decode_thumb};
    let thumb = k & 1 != 0;
    let mut a = k & !1;
    let half = |a: u32| -> Option<u16> {
        let o = (a - 0x0800_0000) as usize;
        rom.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    let code = |size| Code {
        size,
        thumb,
        evidence: Evidence::Scanned,
    };
    // A `bl` whose return site (past any `nop`s, `mov r8, r8`) is data
    // discovery knows (a literal pool) never returns: what follows it
    // isn't code. Decoding on would take the pool for instructions
    // (agb's qrcodegen: a panic call, a `nop`, then the pool).
    let pools = &disc.data;
    let data = |a: u32| {
        let i = pools.partition_point(|&(_, end)| end <= a);
        pools.get(i).is_some_and(|&(start, _)| start <= a)
    };
    let no_return = |mut a: u32| {
        while half(a) == Some(0x46C0) {
            a += 2;
        }
        data(a)
    };
    // A Thumb `bx pc` ends the run too, and in ARM an unconditional `b`,
    // `bx lr` or `bx pc` (a `bx rN` may be a call, after `mov lr, pc`):
    // what follows is reached only by a jump, in the other state (a `bx
    // pc` veneer's ARM code two or four bytes on, which a Thumb run past
    // it would claim as Thumb, and the next veneer's Thumb code after
    // that ARM `b`: newlib's, side by side). Thumb runs on past its `b`s:
    // a gap function's every branch a round of its own would outrun the
    // rounds. For the same reason code discovery has in the other state
    // stops the run past its first instruction: the two would overwrite
    // each other.
    for i in 0..64 {
        if disc.code.get(&a).is_some_and(|c| c.thumb == thumb || i > 0) {
            return;
        }
        if !thumb {
            let o = (a - 0x0800_0000) as usize;
            let Some(w) = rom.get(o..o + 4) else { return };
            disc.code.insert(a, code(4));
            a += 4;
            match decode_arm(u32::from_le_bytes(w.try_into().unwrap()), a - 4) {
                Instr::Branch {
                    cond: Cond::Al,
                    link: false,
                    ..
                }
                | Instr::Bx {
                    cond: Cond::Al,
                    rm: Reg::Pc | Reg::Lr,
                } => return,
                _ => continue,
            }
        }
        let Some(h) = half(a) else { return };
        match decode_thumb(h, a) {
            Instr::ThumbBlHi { .. }
                if half(a + 2)
                    .is_some_and(|l| matches!(decode_thumb(l, a + 2), Instr::ThumbBlLo { .. })) =>
            {
                disc.code.insert(a, code(4));
                a += 4;
                if no_return(a) {
                    return;
                }
            }
            Instr::ThumbBlLo { .. }
                if disc
                    .code
                    .get(&(a - 2))
                    .is_some_and(|c| c.thumb && c.size == 2)
                    && half(a - 2).is_some_and(|p| {
                        matches!(decode_thumb(p, a - 2), Instr::ThumbBlHi { .. })
                    }) =>
            {
                disc.code.insert(a - 2, code(4));
                a += 2;
                if no_return(a) {
                    return;
                }
            }
            Instr::Bx { rm: Reg::Pc, .. } => {
                disc.code.insert(a, code(2));
                return;
            }
            _ => {
                disc.code.insert(a, code(2));
                a += 2;
            }
        }
    }
}

/// The ROM address of the literal an `ldr rN, [pc, #k]` at `at` reads, if
/// it is one and the word there is `c`. `src`: where the context's bytes
/// are in ROM (an IWRAM copy's source).
fn literal(ctx: &Ctx, src: u32, at: u32, thumb: bool, c: u32) -> Option<u32> {
    let rd = |a: u32, n: usize| -> Option<u32> {
        let o = a.checked_sub(ctx.base)? as usize;
        let b = ctx.rom.get(o..o + n)?;
        Some(b.iter().rev().fold(0, |x, &y| x << 8 | y as u32))
    };
    let a = if thumb {
        let h = rd(at, 2)?;
        (h & 0xf800 == 0x4800).then(|| ((at + 4) & !3) + (h & 0xff) * 4)?
    } else {
        let w = rd(at, 4)?;
        let off = w & 0xfff;
        match w & 0x0fff_0000 {
            0x059f_0000 => at + 8 + off,
            0x051f_0000 => (at + 8).wrapping_sub(off),
            _ => return None,
        }
    };
    (rd(a, 4)? == c).then(|| a - ctx.base + src)
}

/// One code context, for [`fn_flow`]: its functions and their frames, and
/// where its bytes are in ROM (an IWRAM copy's source).
struct FlowIn<'a> {
    ctx: &'a Ctx<'a>,
    src: u32,
    funcs: &'a [Func],
    frames: &'a BTreeMap<u32, Frame>,
    /// The summaries the frames were made from: a direct call to one that
    /// may take r4-r11 passes every register ([`fnref::Out::takes`]).
    sums: &'a Summaries,
}

/// [`fnref::follow`] over every context's functions: the flow, every
/// function word in ROM outside code (its key, and whether a literal pool
/// read it), and the addresses of the calls printed through `call_fn`.
#[allow(clippy::type_complexity)]
fn fn_flow(
    rom: &[u8],
    disc: &Discovery,
    overlays: &[discovery::Overlay],
    ins: &[fnref::FnIn],
    pools: &BTreeSet<u32>,
    all: &BTreeSet<u32>,
    known: fnref::Program,
) -> (fnref::Flow, BTreeMap<u32, (u32, bool)>) {
    // Every function word in ROM that isn't an instruction (of the ROM's
    // code, or an IWRAM copy's).
    let in_code = |d: &Discovery, a: u32| {
        d.code
            .range(a.saturating_sub(3)..a + 4)
            .any(|(&k, c)| k + c.size > a)
    };
    let mut words = BTreeMap::new();
    for (i, b) in rom.as_chunks::<4>().0.iter().enumerate() {
        let w = 0x0800_0000 + 4 * i as u32;
        let v = u32::from_le_bytes(*b);
        if !all.contains(&v) || in_code(disc, w) {
            continue;
        }
        let copied = overlays
            .iter()
            .any(|o| (o.src..o.src + o.len).contains(&w) && in_code(&o.disc, o.dst + (w - o.src)));
        if !copied {
            words.insert(w, (v, pools.contains(&w)));
        }
    }
    // The start's copies of ROM data (not code) to RAM.
    let copies: Vec<(u32, u32, u32)> = disc
        .copies
        .iter()
        .copied()
        .filter(|(src, _, _)| !overlays.iter().any(|o| o.src == *src))
        .collect();
    (pass_cache::flow(rom, all, disc, ins, &copies, known), words)
}

/// Function pointers as dense IDs (unit `native/fnref-dense`;
/// `docs/native-port-design.md`, section 4; `gbaa-lift --fn-ids dense`):
/// the plan, made whatever the build's IDs, so the metric says what a
/// dense build leaves.
///
/// A function is dense when the flow settled and proved every address of
/// it the run read: each ROM word holding its key that a load read, and
/// each constant the code makes of it ([`fnref::Flow::proven`]; one not
/// proven may meet a dense one in a compare, so the function keeps its
/// key everywhere). A word the run never read holds no value the program
/// uses (the closed world, [`fnref`]): it neither stops its function
/// being dense nor is rewritten, so it stays a key. Nor is a function
/// whose key a stand-in's text names (hand-written code may make it). IDs
/// are from 1 in key order; a function that isn't dense keeps its key,
/// which `call_fn` still finds (`FNS`), so the two kinds never meet in a
/// compare (an ID is under 2^16, a key at least `0x0200_0000`).
#[derive(Debug, Default)]
struct Dense {
    /// By key, the ID of each dense function.
    ids: BTreeMap<u32, u32>,
    /// The ROM words that hold one: by address, the ID.
    words: BTreeMap<u32, u32>,
    /// The constants printed as one: by block and inst (a placed pool
    /// load's, and a code constant's, [`fnref::Origin::Code`]).
    at: BTreeMap<(u32, u32), u32>,
    /// The function words in ROM and code constants a dense build leaves
    /// as keys (metric `fn_keys_left`).
    left: u64,
}

fn dense_ids(
    flow: &fnref::Flow,
    words: &BTreeMap<u32, (u32, bool)>,
    ins: &[fnref::FnIn],
    rom: &[u8],
    holes: &Holes,
) -> Dense {
    let word = |a: u32| -> Option<u32> {
        let o = a.checked_sub(0x0800_0000)? as usize;
        Some(u32::from_le_bytes(rom.get(o..o + 4)?.try_into().ok()?))
    };
    // Each function's word origins the run read (a pool's in code
    // included), and its code constants.
    let mut read: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for &w in &flow.read {
        if let Some(k) = word(w) {
            read.entry(k).or_default().push(w);
        }
    }
    let usable = !flow.unsettled && flow.off.is_empty() && holes.copies <= 1;
    let named = |k: u32| {
        holes
            .standins
            .values()
            .any(|(code, _)| code.contains(&format!("{k:#010x}")))
    };
    let mut keys: BTreeSet<u32> = read.keys().copied().collect();
    keys.extend(flow.consts.values());
    let dense: Vec<u32> = keys
        .into_iter()
        .filter(|&k| usable && !named(k))
        .filter(|&k| {
            read.get(&k)
                .is_none_or(|ws| ws.iter().all(|&w| flow.proven(w)))
        })
        .filter(|&k| {
            flow.consts
                .iter()
                .filter(|(_, c)| **c == k)
                .all(|(o, _)| !flow.holes.contains_key(o))
        })
        .collect();
    let mut d = Dense {
        ids: dense
            .iter()
            .enumerate()
            .map(|(i, &k)| (k, i as u32 + 1))
            .collect(),
        ..Dense::default()
    };
    for (k, ws) in &read {
        if let Some(&id) = d.ids.get(k) {
            d.words.extend(ws.iter().map(|&w| (w, id)));
        }
    }
    for f in ins {
        for (&b, fb) in &f.blocks {
            for (&i, w) in &fb.pools {
                if let Some(&id) = d.words.get(w) {
                    d.at.insert((b, i as u32), id);
                }
            }
        }
    }
    for (o, k) in &flow.consts {
        if let (fnref::Origin::Code(b, i), Some(&id)) = (o, d.ids.get(k)) {
            d.at.insert((*b, *i), id);
        }
    }
    let words_left = words.keys().filter(|w| !d.words.contains_key(w)).count();
    let consts_left = flow
        .consts
        .values()
        .filter(|k| !d.ids.contains_key(k))
        .count();
    d.left = (words_left + consts_left) as u64;
    d
}

/// Every context's functions as the flows take them ([`fnref::FnIn`]),
/// the ROM words literal pools read that hold a function's key, and the
/// addresses of the calls printed through `call_fn`. `named`: the
/// indirect calls a holes file's `[[takes]]` names, which pass every
/// register. `standins`: the functions a holes file replaces, whose
/// hand-written code returns what it will ([`fnref::FnIn::leaves`]).
#[allow(clippy::type_complexity)]
fn fn_ins<'a>(
    codes: &[FlowIn<'a>],
    all: &BTreeSet<u32>,
    named: &BTreeSet<u32>,
    standins: &BTreeSet<u32>,
) -> (Vec<fnref::FnIn<'a>>, BTreeSet<u32>, BTreeSet<u32>) {
    let mut ins = Vec::new();
    let mut pools = BTreeSet::new();
    let mut call_fn = BTreeSet::new();
    for c in codes {
        let src = c.src;
        // The functions whose summary doesn't say what they leave: one
        // whose run stopped at a hole (a write past it is unseen), and
        // whatever calls or jumps into such a one, as the shapes have it
        // ([`shape::shapes`]).
        let mut blind: BTreeSet<u32> = c
            .funcs
            .iter()
            .map(|f| f.entry)
            .filter(|k| c.sums.get(*k).is_none_or(|s| s.stopped))
            .collect();
        loop {
            let more: Vec<u32> = c
                .funcs
                .iter()
                .map(|f| f.entry)
                .filter(|k| !blind.contains(k))
                .filter(|k| {
                    c.sums.get(*k).is_some_and(|s| {
                        s.callees
                            .iter()
                            .any(|x| blind.contains(x) || c.sums.get(*x).is_none())
                    })
                })
                .collect();
            if more.is_empty() {
                break;
            }
            blind.extend(more);
        }
        // Of r0-r3, what a function leaves as it came on every return.
        let leaves = |k: u32| -> u8 {
            let Some(s) = c.sums.get(k) else { return 0 };
            if blind.contains(&k) || standins.contains(&k) || !s.returns {
                return 0;
            }
            (0..4)
                .filter(|&r| {
                    let b = s.exit[r];
                    b.entry && !b.def && !b.clob
                })
                .fold(0, |m, r| m | 1 << r)
        };
        // And what it is given: its parameters; a register it may
        // return as it came on some path and changed on another (the
        // caller takes its return's value of that one); and one a BIOS
        // or indirect call may leave undefined, at a return or where it
        // reads it: the summaries count that a leftover, the flow keeps
        // what the call doesn't set ([`fnref`]'s BIOS table), so there
        // its entry value is still followed. All four where the summary
        // doesn't say.
        let reads = |k: u32| -> u8 {
            let Some(s) = c.sums.get(k) else { return 0xf };
            if blind.contains(&k) || standins.contains(&k) {
                return 0xf;
            }
            let undefined = s
                .undefined_reads
                .keys()
                .filter(|(_, r)| *r < 4)
                .fold(0u8, |m, (_, r)| m | 1 << r);
            (0..4)
                .filter(|&r| {
                    let b = s.exit[r];
                    b.clob || b.entry && b.def
                })
                .fold(s.params & 0xf | undefined, |m, r| m | 1 << r)
        };
        for f in c.funcs {
            let mut blocks = BTreeMap::new();
            let mut strides_of = BTreeMap::new();
            for (&k, gb) in &f.blocks {
                let insts = &gb.block.insts;
                let mut exits_of = BTreeMap::new();
                for x in exits(c.ctx, gb) {
                    let e = frame::edge(c.ctx, f, all, gb, &x);
                    if matches!(e, frame::Edge::Call { target: None, .. }) {
                        call_fn.insert(x.at);
                    }
                    let via = match x.plan {
                        Plan::CallVia { reg, .. } => Some(reg.index() as u8),
                        _ => None,
                    };
                    let takes = match e {
                        frame::Edge::Call {
                            target: Some(k), ..
                        } => c.sums.get(k).is_some_and(|s| s.may_take() != 0),
                        frame::Edge::Call { target: None, .. } => named.contains(&x.at),
                        _ => false,
                    };
                    let bios = match insts[x.index].op {
                        Op::Exit(Exit::Swi { comment, .. }) => {
                            Some(runtime::bios::number(comment, x.thumb))
                        }
                        _ => None,
                    };
                    exits_of.insert(
                        x.index,
                        fnref::Out {
                            edge: e,
                            via,
                            at: x.at,
                            bios,
                            takes,
                        },
                    );
                }
                let mut at = k & !1;
                let mut lits = BTreeMap::new();
                let mut hulls = BTreeMap::new();
                let mut strides = BTreeMap::new();
                for (i, inst) in insts.iter().enumerate() {
                    match inst.op {
                        Op::Insn(a) => at = a,
                        Op::Load { .. } | Op::Store { .. } => {
                            if let Some(x) = c.ctx.disc.rec.accesses.get(&at)
                                && let (false, false, Some(h)) = (x.sp, x.top, x.hull)
                            {
                                hulls.insert(i, h);
                                strides.insert(i, x.stride);
                            }
                        }
                        Op::Pool(v) => {
                            if let Some(w) = literal(c.ctx, src, at, gb.block.thumb, v) {
                                lits.insert(i, w);
                                if all.contains(&v) {
                                    pools.insert(w);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                blocks.insert(
                    k,
                    fnref::FBlock {
                        insts,
                        exits: exits_of,
                        pools: lits,
                        hulls,
                        bases: BTreeMap::new(),
                    },
                );
                strides_of.insert(k, strides);
            }
            // The accesses whose bounds start at a literal this function
            // loads, read by an index: tables it reads from their start.
            let lits: BTreeSet<u32> = blocks
                .values()
                .flat_map(|b: &fnref::FBlock| b.insts.iter())
                .filter_map(|inst| match inst.op {
                    Op::Pool(v) => Some(v),
                    _ => None,
                })
                .collect();
            for (k, b) in blocks.iter_mut() {
                b.bases = b
                    .hulls
                    .iter()
                    .filter(|(_, (lo, hi))| hi > lo && lits.contains(lo))
                    .map(|(&i, _)| (i, strides_of[k][&i]))
                    .collect();
            }
            ins.push(fnref::FnIn {
                entry: f.entry,
                blocks,
                frame: c.frames.get(&f.entry),
                leaves: leaves(f.entry),
                reads: reads(f.entry),
            });
        }
    }
    (ins, pools, call_fn)
}

/// The prelude of a checked lift (`--fn-check`): its RAM accesses noted
/// (the prelude's `FN_CHECK`), the driver's module, the checks' list, and
/// `main` the driver's, over the program's own (`play`).
fn fn_check_main<'a>(
    pre: &str,
    keys: impl Iterator<Item = &'a u32>,
    helpers: impl Iterator<Item = &'a String>,
    interp: u32,
) -> String {
    let on = "pub const FN_CHECK: bool = false;";
    let main = "fn main() -> std::process::ExitCode {\n    native_host::main(";
    assert!(
        pre.contains(on) && pre.contains(main),
        "the prelude's FN_CHECK and main"
    );
    let mut pre = pre.replace(on, "pub const FN_CHECK: bool = true;").replace(
        main,
        "fn play() -> std::process::ExitCode {\n    native_host::main(",
    );
    pre.push_str("\n// The per-function check (gbaa-lift --fn-check): the functions it runs.\nmod fn_check;\npub static FN_CHECKS: &[&fn_check::Spec] = &[");
    for k in keys {
        write!(pre, "&CHECK_{k:08x}, ").unwrap();
    }
    pre.push_str("];\n/// The helpers whose own body it checks (gbaa-lift --fn-check-helper).\npub static FN_CHECK_HELPERS: &[&fn_check::Helper] = &[");
    for h in helpers {
        write!(pre, "&HCHECK_{h}, ").unwrap();
    }
    write!(
        pre,
        "];\n/// The interpreter checks every this many compared runs (0: never).\npub const FN_CHECK_INTERP: u32 = {interp};\n\nfn main() -> std::process::ExitCode {{\n    fn_check::main(play)\n}}\n"
    )
    .unwrap();
    pre
}

/// `x_<key>` as a whole word, and `pub fn f_<key>(`, prefixed with `p`: a
/// second copy of a function's text beside the first.
fn prefix_fn(text: &str, k: u32, p: &str) -> String {
    let x = format!("x_{k:08x}");
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len() + 64);
    let mut last = 0;
    for (i, _) in text.match_indices(&x) {
        if (i == 0 || !word(b[i - 1])) && b.get(i + x.len()).is_none_or(|&c| !word(c)) {
            out.push_str(&text[last..i]);
            out.push_str(p);
            last = i;
        }
    }
    out.push_str(&text[last..]);
    out.replace(
        &format!("pub fn f_{k:08x}("),
        &format!("pub fn {p}f_{k:08x}("),
    )
}

/// The line a checked cut's function takes the place of, after the names
/// pass ([`fn_check_texts`]).
fn cut_marker(k: u32) -> String {
    format!(
        "// gbaa-lift: the cut of key {k:08x} goes here (not f_: the names pass names those).\n"
    )
}

/// A function's lift printed with the holes given: its text and holes.
type PrintFn<'a> = dyn Fn(&Holes, &mut Soft) -> (String, Vec<Hole>) + 'a;

/// A function under the per-function check (`--fn-check`, [`Holes::fn_check`]):
/// the lift as the reference (`ref_f_<key>`, no planted store but with
/// `--plant-reference`), the
/// replacement (`new_f_<key>`: the stand-in, or for a key with none, the
/// lift again with any `--plant`), its [`FnCheck`] as the driver's spec,
/// and `f_<key>` the driver's wrapper. `print` prints the function's lift
/// with the holes given.
#[allow(clippy::too_many_arguments)]
fn fn_check_texts(
    k: u32,
    chk: &FnCheck,
    holes: &Holes,
    synthetic: &BTreeSet<u32>,
    shape: Option<Shape>,
    sum: Option<&Summary>,
    stack: &[(i32, u8)],
    print: &PrintFn,
    soft: &mut Soft,
) -> (String, Vec<Hole>) {
    // The reference has no planted store, unless --plant-reference.
    let clean = if holes.plant_reference {
        holes.clone()
    } else {
        Holes {
            plant: None,
            plant_slot: None,
            plant_lent: None,
            plant_div: None,
            plant_aligned: None,
            ..holes.clone()
        }
    };
    let (rt, mut found) = print(&clean, soft);
    let mut t = format!(
        "// f_{k:08x}: under the per-function check (gbaa-lift --fn-check).\n// The reference: the lift.\n"
    );
    t.push_str(&prefix_fn(&rt, k, "ref_"));
    let replacement = if let Some(cut) = holes.cuts.get(&k) {
        // A mod's cut (unit `native/lift-mod-run`): its function, renamed,
        // behind an adapter from the check's call to its lifted signature.
        let want = 1 + shape.map_or(1, |sh| shape::regs(sh.params).count() + stack.len());
        let adapter = cut::Replacement::of(cut, k).and_then(|r| {
            // A cut made when the lift had no shape for it (or one for a
            // function it has none for now) is older than this lift: its
            // calls are of other shapes too (native/cut-callee-shapes).
            if r.four != shape.is_none() {
                return Err(format!(
                    "the cut of {} takes {}, but this lift's {}: --cut its directory again to merge",
                    r.name,
                    if r.four { "the four-register form" } else { "a shape" },
                    if r.four { "has a shape" } else { "takes the four-register form" },
                ));
            }
            if r.params != want {
                return Err(format!(
                    "the cut of {} takes {} parameters after g, but its function's shape {}",
                    r.name,
                    r.params,
                    want
                ));
            }
            let q = if r.result { "?" } else { "" };
            let call = match shape {
                Some(sh) => {
                    let (lets, extra) = stack_loads(stack, "sp");
                    format!(
                        "let [mut r0, mut r1, mut r2, mut r3] = a; {lets}{}{}(g, sp{}{extra}){q}; Ok([r0, r1, r2, r3])",
                        lhs(sh.results),
                        r.name,
                        args(sh.params)
                    )
                }
                None => format!("Ok({}(g, sp, a){q})", r.name),
            };
            Ok(format!(
                "{}pub fn new_f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ {call} }}\n",
                cut_marker(k)
            ))
        });
        match adapter {
            Ok(a) => {
                t.push_str(
                    "// The replacement: the mod's cut (gbaa-lift --replace DIR/replace.toml).\n",
                );
                t.push_str(&a);
            }
            Err(what) => found.push(Hole {
                func: k,
                at: k,
                kind: HoleKind::HolesFile,
                what,
            }),
        }
        "the mod's cut".to_string()
    } else if synthetic.contains(&k) {
        let (nt, nf) = print(holes, soft);
        found.extend(nf);
        t.push_str("// The replacement: the lift again (with --plant's store, if one is in it).\n");
        t.push_str(&prefix_fn(&nt, k, "new_"));
        if holes.plant_reference
            && (holes.plant.is_some()
                || holes.plant_slot.is_some()
                || holes.plant_lent.is_some()
                || holes.plant_div.is_some())
        {
            "the lift with --plant's store, as the reference is (--plant-reference)".to_string()
        } else if holes.plant.is_some() || holes.plant_slot.is_some() || holes.plant_lent.is_some()
        {
            "the lift with --plant's store (a planted wrong replacement)".to_string()
        } else {
            "the lift itself".to_string()
        }
    } else {
        let (code, why) = &holes.standins[&k];
        writeln!(t, "// The replacement: the stand-in: {why}").unwrap();
        // One in its prototype's shape (`proto = true`,
        // native/lift-proto-overrides) is entered in that shape, behind
        // an adapter from the check's four registers.
        let shaped = holes
            .standin_protos
            .contains(&k)
            .then(|| holes.protos.get(&k))
            .flatten()
            .map(|&(params, results)| Shape { params, results });
        let name = match shaped {
            Some(_) => format!("pub fn new_s_f_{k:08x}("),
            None => format!("pub fn new_f_{k:08x}("),
        };
        t.push_str(&code.replace(&format!("pub fn f_{k:08x}("), &name));
        if !t.ends_with('\n') {
            t.push('\n');
        }
        match shaped {
            Some(sh) => {
                t.push_str(&shaped_adapter("new_f_", k, sh, "new_s_f_"));
                "the holes file's stand-in, in its prototype's shape".to_string()
            }
            None => "the holes file's stand-in".to_string(),
        }
    };
    let cut = holes.cuts.contains_key(&k);
    let regs = |m: u8| -> String {
        let v: Vec<String> = (0..4)
            .filter(|r| m & 1 << r != 0)
            .map(|r| format!("r{r}"))
            .collect();
        if v.is_empty() {
            "none".into()
        } else {
            v.join(",")
        }
    };
    // What callers read: the shape's results, as if not replaced; a
    // function with no shape (a summary hole) all four registers.
    let (params, results, sig) = match (shape, sum) {
        (Some(sh), _) => (
            sh.params,
            sh.results,
            format!(
                "parameters {}; compared on return: {} (its shape: what its callers read)",
                regs(sh.params),
                regs(sh.results)
            ),
        ),
        (None, Some(s)) => (
            s.params & 0xF,
            0xF,
            format!(
                "parameters {} (its summary, which has a hole); compared on return: r0-r3",
                regs(s.params & 0xF)
            ),
        ),
        (None, None) => (
            0xF,
            0xF,
            "no summary: r0-r3 in, r0-r3 compared on return".to_string(),
        ),
    };
    // The typed globals the lift reads by field (not through `ld*`, so
    // not in the run's notes): inputs the variants change too.
    let mut fields: Vec<&str> = Vec::new();
    for (i, _) in rt.match_indices("g.ram.") {
        let rest = &rt[i + 6..];
        let n = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        if n > 0 && !fields.contains(&&rest[..n]) {
            fields.push(&rest[..n]);
        }
    }
    // A four-register function's r0-r3 that hold only its entry lr on
    // every return ([`Summary::lr_left`]: agbcc's `pop {r0}; bx r0`): the
    // lift gives them back as passed, the interpreter its return address.
    let lr_left = match (shape, sum) {
        (None, Some(s)) if s.returns => s.lr_left & 0xF,
        _ => 0,
    };
    let globals: Vec<String> = fields
        .iter()
        .map(|f| {
            format!(
                "|r: &Ram| (std::ptr::addr_of!(r.{f}) as usize - std::ptr::from_ref(r) as usize, size_of_val(&r.{f}))"
            )
        })
        .collect();
    writeln!(
        t,
        "pub static CHECK_{k:08x}: fn_check::Spec = fn_check::Spec {{ key: {k:#010x}, name: \"f_{k:08x}\", params: {params:#x}, results: {results:#x}, lr_left: {lr_left:#x}, sig: {sig:?}, replacement: {replacement:?}, cut: {cut}, globals: &[{}], seed: {}, runs: {}, digest: {} }};",
        globals.join(", "),
        chk.seed,
        chk.runs,
        chk.digest.map_or("None".into(), |d| format!("Some({d:#018x})"))
    )
    .unwrap();
    writeln!(
        t,
        "pub fn f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ fn_check::call(g, sp, a, &CHECK_{k:08x}, ref_f_{k:08x}, new_f_{k:08x}) }}"
    )
    .unwrap();
    // The wrapper already has the adapter's shape; a stand-in elsewhere
    // that calls `a_KEY` by name (Metroid's IWRAM copy of a ROM function)
    // reaches the check through it.
    writeln!(
        t,
        "pub fn a_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ f_{k:08x}(g, sp, a) }}\n"
    )
    .unwrap();
    (t, found)
}

/// `holes` with a stand-in for each library routine the code has
/// (`Ctx::library`: libgcc's `__muldf3` and `__divdf3`, a call of
/// `runtime::softfloat`) and for each function inside one's code (its
/// special-case paths, which only it calls: never run), unless the holes
/// file has its own.
fn library_standins(holes: &Holes, codes: &[Code]) -> Holes {
    let mut h = holes.clone();
    for c in codes {
        let lib = c.ctx.library();
        for f in c.funcs.iter().filter(|f| lib.inside(f.entry)) {
            let k = f.entry;
            let (code, why) = match lib.routines.get(&k) {
                Some(r) => (
                    format!(
                        "pub fn f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{\n    \
                         let r = {}(a[0] as u64 | (a[1] as u64) << 32, a[2] as u64 | (a[3] as u64) << 32);\n    \
                         Ok([r as u32, (r >> 32) as u32, a[2], a[3]])\n}}\n",
                        r.call()
                    ),
                    format!(
                        "libgcc's {} (analysis::softfloat), found by its code: {}, bit-exact",
                        r.name(),
                        r.call()
                    ),
                ),
                None => (
                    format!(
                        "pub fn f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{\n    \
                         unreachable!(\"0x{k:08x} is inside a libgcc routine that runtime::softfloat stands in for\")\n}}\n"
                    ),
                    "a path inside a libgcc routine the runtime stands in for (analysis::softfloat); only the routine calls it".into(),
                ),
            };
            h.standins.entry(k).or_insert((code, why));
        }
    }
    h
}

/// The functions whose entry lr (`r14` of their extended entry, `x_`) is
/// [`RET`] however they're entered (`native/lift-pop-return`). A call
/// (`f_`, `a_`, `call_fn`, an IRQ) passes `RET`; a fall or jump into
/// another function's entry (and the code after a call, where it is one)
/// passes the jumper's r14, which is `RET` where the summary's run saw r14
/// still the jumper's entry lr there ([`Summary::lr_into`]) and the
/// jumper is one of these, or where the run never reached the jump and
/// no path of it was cut short at a hole (the jump can't run: the code
/// after a call that never returns). The greatest such set: a cycle of
/// falls is entered from outside it. A jumper with no settled summary,
/// or a stand-in (its code is the holes file's), proves nothing of what
/// it jumps into.
///
/// A return the summary's run proved a jump to the entry lr
/// ([`Summary::lr_returns`]) is then a plain return: the word it pops is
/// the one its prologue pushed, under the run's assumptions, which the
/// lift's callers already rest on ([`crate::saves`]: a store through an
/// address it can't place doesn't hit a saved register's slot; a local
/// slot is a Rust local, which none can).
fn lr_entries(codes: &[Code], all: &BTreeSet<u32>, holes: &Holes) -> BTreeSet<u32> {
    // (jumper, the function it jumps into, r14 proven its entry lr there)
    let mut pairs: Vec<(u32, u32, bool)> = Vec::new();
    for c in codes {
        for f in &c.funcs {
            let sum = c
                .sums
                .get(f.entry)
                .filter(|_| !holes.standins.contains_key(&f.entry));
            for gb in f.blocks.values() {
                for x in exits(&c.ctx, gb) {
                    for k in successors(&c.ctx, &x) {
                        if f.blocks.contains_key(&k) || !all.contains(&k) {
                            continue;
                        }
                        // A jump the run never reached, with no path of
                        // it cut short, can't run (the code after a call
                        // that never returns).
                        let ok =
                            sum.is_some_and(|s| s.lr_into.get(&k).copied().unwrap_or(!s.stopped));
                        pairs.push((f.entry, k, ok));
                    }
                }
            }
        }
    }
    let mut set = all.clone();
    loop {
        let out: Vec<u32> = pairs
            .iter()
            .filter(|&&(j, k, ok)| set.contains(&k) && (!ok || !set.contains(&j)))
            .map(|&(_, k, _)| k)
            .collect();
        if out.is_empty() {
            return set;
        }
        for k in out {
            set.remove(&k);
        }
    }
}

/// The functions that pass sp on to code needing the guest's sp exactly
/// (`native/lift-frame-gone`), whose sp arithmetic stays printed though
/// nothing of their frame is in memory: a frameless function's callees run
/// on its entry sp, and one that may store an address in its frame outside
/// the stack (a pointer to a local, in a global) stores one the native
/// check holds to the guest's. Code needs sp exactly where its own frame's
/// addresses may be stored outside the stack ([`frame::stores`],
/// native/lift-frame-exact-narrow: by itself, or by a callee it hands one
/// to; not a frame only lent to callees that read and write through the
/// address, nor one stored only into the DMA registers, a DMA's source,
/// which the native check doesn't compare; a frame whose sp the run lost
/// stores whatever it puts in it but its saves), or it switches stacks, it
/// is a stand-in or has no frame; or it passes sp on to such code: a call,
/// a tail call or fall, a call by value to one of a complete callee set
/// (to any function if the set isn't complete), unless sp is a constant
/// there (the reset's crt0 sets each mode's stack before it calls the
/// game's main: [`Frame::apart`]); or, where the IRQ handlers need it (an
/// IRQ wrapper's own code does), where they may run, on the stack
/// `bank_sp` gives them: a BIOS call, an idle loop's edge, or a store that
/// may run them ([`may_release_irq`]: to `IME` or `HALTCNT`;
/// native/lift-frame-exact-narrow).
fn exact_sp(
    rom: &[u8],
    codes: &[Code],
    lends: &[frame::lend::Lends],
    all: &BTreeSet<u32>,
    holes: &Holes,
    sets: &Sets,
    psr: &PsrFns,
) -> ExactSp {
    // Whether each function's frame addresses may be stored outside the
    // stack, where the native check holds them to the guest's
    // (native/lift-frame-exact-narrow).
    let blocks: Vec<Vec<(u32, BTreeMap<u32, frame::FBlock>)>> = codes
        .iter()
        .map(|c| {
            c.funcs
                .iter()
                .map(|f| (f.entry, frame::fblocks(&c.ctx, f, all)))
                .collect()
        })
        .collect();
    let ios: Vec<_> = codes
        .iter()
        .map(|c| {
            // The DMA registers (DMA0SAD to DMA3CNT), which the native
            // check doesn't compare: a constant address, else Recovery's
            // value set.
            move |insts: &[Inst], addr: ValueId, at: u32| {
                let (lo, hi) = match konst(insts, addr) {
                    Some(a) => (a, a),
                    None => match c.ctx.disc.rec.accesses.get(&at) {
                        Some(x) if !x.sp && !x.top => match x.hull {
                            Some(h) => h,
                            None => return false,
                        },
                        _ => return false,
                    },
                };
                (0x0400_00B0..0x0400_00DC).contains(&lo) && (0x0400_00B0..0x0400_00DC).contains(&hi)
            }
        })
        .collect();
    let store_fns: Vec<frame::StoreFn> = codes
        .iter()
        .zip(&blocks)
        .zip(&ios)
        .flat_map(|((c, bs), io)| {
            bs.iter().map(move |(e, b)| frame::StoreFn {
                io,
                entry: *e,
                blocks: b,
                frame: c.frames.get(e),
            })
        })
        .collect();
    // A jump by value's callees, where it is closed (as below).
    let mut jumps: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for c in codes {
        for f in &c.funcs {
            for gb in f.blocks.values() {
                for x in exits(&c.ctx, gb) {
                    let Plan::Dynamic {
                        ret: None, target, ..
                    } = x.plan
                    else {
                        continue;
                    };
                    let thumb = gb.block.thumb;
                    let Ok(ts) = dyn_targets(&c.ctx, holes, x.at, thumb, target) else {
                        continue;
                    };
                    let out: Vec<u32> = ts
                        .into_iter()
                        .filter(|t| !f.blocks.contains_key(t))
                        .collect();
                    if closed_jump(&c.ctx, x.at, thumb) && out.iter().all(|t| all.contains(t)) {
                        jumps.insert(x.at, out);
                    }
                }
            }
        }
    }
    let set_of = |at: u32| {
        sets.get(&at)
            .map(|cs| cs.iter().copied().collect())
            .or_else(|| jumps.get(&at).cloned())
    };
    let stores = frame::stores(&store_fns, &set_of);
    // What each function passes sp on to.
    #[derive(Default)]
    struct Passes {
        to: BTreeSet<u32>,
        unknown: bool,
        irq: bool,
        own: bool,
        why: Vec<String>,
    }
    let mut fns: BTreeMap<u32, Passes> = BTreeMap::new();
    for (c, lend) in codes.iter().zip(lends) {
        for f in &c.funcs {
            let mut p = Passes::default();
            // A stand-in saying what it passes sp on to: those, and
            // nothing of the guest's code it replaces.
            if let Some(ts) = holes.sp_to.get(&f.entry)
                && holes.standins.contains_key(&f.entry)
            {
                p.to.extend(ts);
                fns.insert(f.entry, p);
                continue;
            }
            let frame = c.frames.get(&f.entry);
            // Its frame's addresses may be stored outside the stack, or
            // sp isn't the frame's.
            if holes.standins.contains_key(&f.entry) {
                p.why
                    .push("a stand-in (its holes entry has no sp_to)".into());
            }
            if stores.get(&f.entry).is_none_or(|m| m & frame::SP != 0) {
                p.why
                    .push("its frame's address may be stored outside the stack".into());
            }
            if frame.is_none_or(|fr| !fr.switches.is_empty() || !fr.fresh.is_empty()) {
                p.why
                    .push("sp isn't its frame's (a stack switch, or no frame)".into());
            }
            p.own = !p.why.is_empty();
            let sum = c.sums.get(f.entry);
            for (&k, gb) in &f.blocks {
                for x in exits(&c.ctx, gb) {
                    // On a stack of its own: the callee doesn't run on
                    // this function's sp, nor do the IRQ handlers.
                    if frame.is_some_and(|fr| fr.apart.contains(&x.at)) {
                        continue;
                    }
                    let mut callee = |t: u32| {
                        if !f.blocks.contains_key(&t) {
                            if all.contains(&t) {
                                p.to.insert(t);
                            } else {
                                {
                                    p.unknown = true;
                                    p.why.push(format!("a callee not lifted at {:#010x}", x.at));
                                }
                            }
                        }
                    };
                    match x.plan {
                        Plan::Call { target, ret } => {
                            callee(target);
                            // A return site that is another function's
                            // entry: the call returns into it, on this sp.
                            if !f.blocks.contains_key(&ret) && all.contains(&ret) {
                                p.to.insert(ret);
                            }
                        }
                        Plan::Static(t) | Plan::Rekey(t) => {
                            if !f.blocks.contains_key(&t) && all.contains(&t) {
                                p.to.insert(t);
                            }
                        }
                        Plan::Dynamic {
                            ret: Some(_),
                            target: Some(t),
                            ..
                        } if all.contains(&t) => callee(t),
                        Plan::Dynamic { ret: Some(_), .. }
                            if let Some(ts) =
                                rom_table_callees(&c.ctx, &gb.block.insts, &x, rom, all) =>
                        {
                            ts.into_iter().for_each(&mut callee)
                        }
                        Plan::CallVia { .. } | Plan::Dynamic { ret: Some(_), .. } => {
                            match sets.get(&x.at) {
                                Some(cs) => cs.iter().for_each(|&t| callee(t)),
                                None => {
                                    p.unknown = true;
                                    p.why.push(format!(
                                        "a call by value with no complete callee set at {:#010x}",
                                        x.at
                                    ));
                                }
                            }
                        }
                        Plan::Dynamic {
                            ret: None, target, ..
                        } => {
                            if sum.is_some_and(|s| s.lr_returns.contains(&x.at)) {
                                continue;
                            }
                            let thumb = gb.block.thumb;
                            match dyn_targets(&c.ctx, holes, x.at, thumb, target) {
                                Ok(ts) => ts.into_iter().for_each(&mut callee),
                                Err(_) => {
                                    p.unknown = true;
                                    p.why.push(format!(
                                        "a jump by value not resolved at {:#010x}",
                                        x.at
                                    ));
                                }
                            }
                            if !closed_jump(&c.ctx, x.at, thumb) {
                                {
                                    p.unknown = true;
                                    p.why.push(format!("a jump by value, not a proven return nor a closed table, at {:#010x}", x.at));
                                }
                            }
                        }
                        Plan::Swi { .. } => p.irq = true,
                        Plan::Undefined { .. } => {}
                        // Into another frame, on the sp it loaded.
                        Plan::Unwind => {
                            p.unknown = true;
                            p.why.push(format!("an unwind at {:#010x}", x.at));
                        }
                    }
                    if x.idle != Idle::No {
                        p.irq = true;
                    }
                }
                let insts = &gb.block.insts;
                let mut at = k & !1;
                for (i, inst) in insts.iter().enumerate() {
                    if let Op::Insn(a) = inst.op {
                        at = a;
                    }
                    let Op::Store { addr, width, .. } = inst.op else {
                        continue;
                    };
                    let stack = frame
                        .and_then(|fr| fr.places.get(&(k, i)))
                        .is_some_and(|pl| matches!(pl, frame::Place::Exact(..)));
                    // Mixed parameters can also store to REG_IME or other IO.
                    let lent = lend
                        .through
                        .get(&f.entry)
                        .and_then(|t| t.get(&(k, i)))
                        .is_some_and(|&(r, _, _)| !lend.mixed.contains(&(f.entry, r)));
                    if !stack && !lent && may_release_irq(&c.ctx, insts, addr, width, at) {
                        p.irq = true;
                    }
                }
            }
            fns.insert(f.entry, p);
        }
    }
    let exact = |irq: bool| -> BTreeSet<u32> {
        let mut set: BTreeSet<u32> = fns
            .iter()
            .filter(|(_, p)| p.own || p.unknown || (irq && p.irq))
            .map(|(&k, _)| k)
            .collect();
        // A callee nothing is known of (not lifted) needs it too.
        loop {
            let more: Vec<u32> = fns
                .iter()
                .filter(|(k, p)| {
                    !set.contains(k) && p.to.iter().any(|t| set.contains(t) || !fns.contains_key(t))
                })
                .map(|(&k, _)| k)
                .collect();
            if more.is_empty() {
                return set;
            }
            set.extend(more);
        }
    };
    // What turns the IRQ rule on: the functions the IRQ wrappers reach
    // (passing sp on, by the edges above, the wrappers themselves too)
    // that need sp exactly themselves, each with why and the way from a
    // wrapper (native/lift-frame-exact-irq-reach; barred).
    let mut holders: BTreeMap<u32, (String, Vec<u32>)> = BTreeMap::new();
    let mut seen: BTreeSet<u32> = BTreeSet::new();
    let mut by: BTreeMap<u32, u32> = BTreeMap::new();
    let mut work: std::collections::VecDeque<u32> = psr.wrappers.iter().copied().collect();
    while let Some(k) = work.pop_front() {
        if !seen.insert(k) {
            continue;
        }
        let p = fns.get(&k);
        let why = match p {
            None => Some("not lifted".to_string()),
            Some(p) if p.own || p.unknown => Some(p.why.join("; ")),
            Some(_) => None,
        };
        if let Some(why) = why {
            let mut way = Vec::new();
            let mut c = k;
            while let Some(&q) = by.get(&c) {
                if way.contains(&q) || q == k {
                    break;
                }
                way.push(q);
                c = q;
            }
            holders.insert(k, (why, way));
        }
        if let Some(p) = p {
            for &t in &p.to {
                if !seen.contains(&t) {
                    by.entry(t).or_insert(k);
                    work.push_back(t);
                }
            }
        }
    }
    let mut irq = false;
    loop {
        let set = exact(irq);
        let now = psr.wrappers.iter().any(|w| set.contains(w));
        if now == irq {
            // Those that pass it on: all but the ones needing it for their
            // own frame alone.
            let set = fns
                .iter()
                .filter(|(_, p)| {
                    p.unknown
                        || (irq && p.irq)
                        || p.to.iter().any(|t| set.contains(t) || !fns.contains_key(t))
                })
                .map(|(&k, _)| k)
                .collect();
            return ExactSp { set, irq, holders };
        }
        irq = now;
    }
}

/// What [`exact_sp`] finds.
struct ExactSp {
    /// The functions passing sp on to code needing the guest's exactly.
    set: BTreeSet<u32>,
    /// Whether the IRQ rule is on: an IRQ wrapper needs it.
    irq: bool,
    /// The functions the IRQ wrappers reach that need sp exactly
    /// themselves, turning the rule on: why, and the way from a wrapper
    /// (the caller first).
    holders: BTreeMap<u32, (String, Vec<u32>)>,
}

/// What each function of every context takes of r4-r11 from its callers
/// ([`Summary::takes`]) where another context jumps into it
/// ([`Summary::foreign`]), calls it directly ([`Summary::callees`]: a
/// constant call into a RAM copy) or reaches it by a named indirect call
/// (`sites`, [`Passing::sites`]; unit `native/lift-takes-across-copies`):
/// [`Passing::foreign`].
fn foreign_takes(codes: &[Code], sites: &BTreeMap<u32, BTreeSet<u32>>) -> BTreeMap<u32, u8> {
    let mut out = BTreeMap::new();
    for (i, c) in codes.iter().enumerate() {
        for s in c.sums.by_entry.values() {
            let named = s
                .indirect_sites
                .iter()
                .filter_map(|at| sites.get(at))
                .flatten()
                .chain(&s.callees)
                .filter(|&&k| c.sums.get(k).is_none());
            for &k in s.foreign.keys().chain(named) {
                let t = codes
                    .iter()
                    .enumerate()
                    .filter(|&(j, _)| j != i)
                    .find_map(|(_, o)| o.sums.get(k));
                if let Some(t) = t {
                    out.insert(k, t.takes);
                }
            }
        }
    }
    out
}

/// What each function of every context that another context jumps into
/// ([`Summary::foreign`]) may change of r4-r11 ([`Summary::changes`]),
/// and what the jumpers need each to give back ([`Summary::gives_foreign`]):
/// [`Passing::foreign_changes`] and [`Passing::foreign_gives`].
fn foreign_gives(codes: &[Code]) -> (BTreeMap<u32, u16>, BTreeMap<u32, u8>) {
    let mut changes = BTreeMap::new();
    let mut gives: BTreeMap<u32, u8> = BTreeMap::new();
    for (i, c) in codes.iter().enumerate() {
        for s in c.sums.by_entry.values() {
            for &k in s.foreign.keys() {
                let t = codes
                    .iter()
                    .enumerate()
                    .filter(|&(j, _)| j != i)
                    .find_map(|(_, o)| o.sums.get(k));
                if let Some(t) = t {
                    changes.insert(k, t.changes);
                }
            }
            for (&k, &m) in &s.gives_foreign {
                *gives.entry(k).or_default() |= m;
            }
        }
    }
    (changes, gives)
}

/// Whether `s` jumps into, calls, or calls through a named site
/// ([`Passing::sites`]), one of `changed`: another context's functions
/// whose [`Passing::foreign`] changed.
fn reaches_changed(
    s: &Summary,
    sites: &BTreeMap<u32, BTreeSet<u32>>,
    changed: &BTreeSet<u32>,
) -> bool {
    s.foreign
        .keys()
        .chain(&s.callees)
        .any(|k| changed.contains(k))
        || s.indirect_sites
            .iter()
            .filter_map(|at| sites.get(at))
            .flatten()
            .any(|k| changed.contains(k))
}

/// Whether a store may run the IRQ handlers in the native build: one that
/// may reach `IME` (written 0 to 1, it runs what is due:
/// [`runtime::hw::write_ime`]) or `HALTCNT` (a halt syncs). No other
/// store runs them (a DMA's runs through the program's memory, a sound
/// register's counts the timers, neither syncs). Where it may reach, as
/// the printer's `bank_sp` has it: a constant address, else Recovery's
/// value set (`FnPrinter::vsa_where`); unknown, it may.
fn may_release_irq(ctx: &Ctx, insts: &[Inst], addr: ValueId, width: Width, at: u32) -> bool {
    let (lo, hi) = match konst(insts, addr) {
        Some(a) => (a, a),
        None => match ctx.disc.rec.accesses.get(&at) {
            Some(x) if x.stack_only() => return false,
            Some(x) if !x.top => match x.hull {
                Some(h) => h,
                None => return false,
            },
            _ => return true,
        },
    };
    let n = match width {
        Width::Byte => 1,
        Width::Half => 2,
        Width::Word => 4,
    };
    let (lo, hi) = (lo & !(n - 1), (hi & !(n - 1)).saturating_add(n));
    // IME's halfword, and POSTFLG's with HALTCNT (a halfword store to
    // POSTFLG halts too).
    [(0x0400_0208, 0x0400_020A), (0x0400_0300, 0x0400_0302)]
        .iter()
        .any(|&(a, b)| lo < b && a < hi)
}

/// The registers of r4-r11 (bit `n - 4` for rN) `s` gives back in r0-r3
/// as they came ([`Summary::echoes`]) where a caller may read them: all,
/// for a function with no shape; for a shaped one, those in r0-r3 it
/// gives back (`shape`'s results). One no caller reads (agbcc's `pop
/// {r3}; mov r8, r3` after a `void` function) prints as nothing, so its
/// call needs no `Regs` to pass the caller's r8 in.
fn echoed(s: &Summary, shape: Option<&Shape>) -> u8 {
    let read = shape.map_or(0xf, |c| c.results);
    s.echoes
        .iter()
        .filter(|(r, _)| read & 1 << **r != 0)
        .fold(0, |m, (_, &n)| m | 1 << (n - 4))
}

/// Each context's stack locals lent to callees ([`frame::lend`];
/// native/lift-lent-print). A function borrows nothing that is a
/// stand-in, a checked one, a four-register one (its registers come in an
/// array, which can't hold a host local), one a call reaches by its `x_`
/// entry (it takes r4-r11 or r12 from its callers, or gives r4-r11 back
/// as they came where a caller reads them, [`echoed`]), or one another context calls or jumps to by address (a
/// RAM copy's call, which this context's run doesn't see).
fn code_lends(
    codes: &[Code],
    holes: &Holes,
    shaped: &BTreeMap<u32, Shape>,
    stack: &frame::StackParams,
) -> Vec<frame::lend::Lends> {
    codes
        .iter()
        .zip(borrow_skips(codes, holes, shaped))
        .map(|(c, skip)| {
            let l = frame::lend::of_code(&c.ctx, &c.funcs, &c.sums, shaped, &c.frames, stack, &skip);
            // `GBAA_LEND_DEBUG=1`: what this skip takes out of the run's own.
            if std::env::var_os("GBAA_LEND_DEBUG").is_some() {
                let none = BTreeSet::new();
                let all = frame::lend::of_code(&c.ctx, &c.funcs, &c.sums, shaped, &c.frames, stack, &none);
                for (k, m) in all.borrowed.iter().filter(|(k, _)| !l.borrowed.contains_key(k)) {
                    let s = c.sums.get(*k);
                    eprintln!(
                        "lend {k:#x}: borrows {m:#x} but skipped: standin {} checked {} shaped {} foreign {} passed {:#x} echoes {} ip {}",
                        holes.standins.contains_key(k),
                        holes.fn_check.contains_key(k),
                        shaped.contains_key(k),
                        foreign_of(codes).contains(k),
                        s.map_or(0, |s| s.passed()),
                        s.is_some_and(|s| echoed(s, shaped.get(k)) != 0),
                        s.is_some_and(|s| s.ip.is_some()),
                    );
                }
            }
            l
        })
        .collect()
}

/// The functions each context's run can't see every call of: those
/// another context calls or jumps to by address.
fn foreign_of(codes: &[Code]) -> BTreeSet<u32> {
    let mut foreign: BTreeSet<u32> = BTreeSet::new();
    for c in codes {
        let own: BTreeSet<u32> = c.funcs.iter().map(|f| f.entry).collect();
        for f in &c.funcs {
            for gb in f.blocks.values() {
                for x in exits(&c.ctx, gb) {
                    let t = match x.plan {
                        Plan::Call { target, .. } => Some(target),
                        Plan::Static(k) | Plan::Rekey(k) => Some(k),
                        Plan::Dynamic { target, .. } => target,
                        _ => None,
                    };
                    foreign.extend(t.filter(|t| !own.contains(t)));
                }
            }
        }
    }
    foreign
}

/// Stack parameters for these shapes, before promoting caller slots to locals.
fn stack_params_of(
    c: &Code,
    skip: &BTreeSet<u32>,
    shaped: &BTreeMap<u32, Shape>,
    reach: &BTreeSet<u32>,
    lr_ret: &BTreeSet<u32>,
) -> frame::StackParams {
    // Its body in its plain entry, which takes them: r4-r11 and
    // lr as they came unused ([`FnPrinter::entries`]).
    frame::stack_params(c.ctx.rom, &c.frames, |k| {
        !skip.contains(&k)
            && !reach.contains(&k)
            && lr_ret.contains(&k)
            && shaped
                .get(&k)
                .is_some_and(|sh| unused_high(c.sums.get(k), sh.results))
    })
}

/// Per context, the functions that take nothing from their callers but
/// in registers by name ([`code_lends`]'s, and [`frame::stack_params`]'s):
/// a stand-in, a checked one, a four-register one, one a call reaches by
/// its `x_` entry, or one another context reaches ([`foreign_of`]).
fn borrow_skips(
    codes: &[Code],
    holes: &Holes,
    shaped: &BTreeMap<u32, Shape>,
) -> Vec<BTreeSet<u32>> {
    let foreign = foreign_of(codes);
    codes
        .iter()
        .map(|c| {
            c.funcs
                .iter()
                .filter(|f| {
                    let k = &f.entry;
                    // A guest Lent would bypass the normal load's
                    // explicit open-bus override.
                    let open_bus = !holes.open_bus.is_empty()
                        && f.blocks
                            .values()
                            .any(|b| b.insns.iter().any(|(a, _)| holes.open_bus.contains_key(a)));
                    // A call passing it r4-r11 or r12, or taking r4-r11
                    // back as they came where a caller reads them
                    // ([`echoed`]), goes by `x_` and its `Regs`
                    // ([`FnPrinter::call`]).
                    let by_regs = c.sums.get(*k).is_some_and(|s| {
                        s.passed() != 0 || echoed(s, shaped.get(k)) != 0 || s.ip.is_some()
                    });
                    holes.standins.contains_key(k)
                        || holes.fn_check.contains_key(k)
                        || !shaped.contains_key(k)
                        || foreign.contains(k)
                        || open_bus
                        || by_regs
                })
                .map(|f| f.entry)
                .collect()
        })
        .collect()
}

/// Whether a function's r4-r11 as they came reach no use, and come back
/// in none of the `returned` registers' results ([`FnPrinter::entries`]).
fn unused_high(sum: Option<&Summary>, returned: u8) -> bool {
    sum.is_some_and(|s| {
        s.takes == 0
            && s.echoes.keys().all(|&r| returned & 1 << r == 0)
            && s.entry_returns.keys().all(|&r| returned & 1 << r == 0)
    })
}

/// One context's functions, summaries and frames. `named`: the indirect
/// calls a holes file's `[[takes]]` names, where a stack address in a
/// register the callees take escapes.
fn code<'a>(
    ctx: Ctx<'a>,
    funcs: Vec<Func>,
    named: &BTreeSet<u32>,
    passing: &Passing,
    maps: Option<&fields::Maps>,
) -> Code<'a> {
    // The proof depends only on the blocks. Passing and the indirect
    // callee sets change between summary runs, the blocks stay fixed.
    let proof = prove(&ctx, &funcs);
    let sums = summarize_proven(
        &ctx,
        &funcs,
        Assume::default(),
        &Sets::new(),
        passing,
        &proof,
    );
    // The C variables in each frame bound what an escaping address
    // reaches (readable/stack-slot-locals).
    let vars = frame::vars_of(&funcs, maps);
    let frames = frame::of_code(&ctx, &funcs, &sums, named, &vars);
    Code {
        ctx,
        funcs,
        sums,
        proof,
        frames,
    }
}

/// A printed function's entries, as [`FnPrinter::entries`] wrote them
/// above its body, which [`one_entry`] trims to what the program calls
/// (unit `native/lift-one-entry`).
#[derive(Clone, Debug, Default)]
struct Entries {
    /// `a_<key>`, a shaped function's four-register adapter, for `FNS`
    /// (empty for a four-register function, whose plain entry is that).
    adapter: String,
    /// The entries with the extended one, `x_<key>(g, Regs)`, and the
    /// body's head: `f_` a call into `x_` that holds the body (or, for a
    /// function that takes r4-r11 from its callers, a stop), or `x_` a
    /// call into `f_` that does (its body in the plain entry).
    keep_x: String,
    /// The body's head in the plain entry `f_` alone, where nothing needs
    /// `x_` (its registers from `Regs::call` where `x_` took them).
    no_x: String,
    /// It takes r4-r11 from its callers: the extended entry stays.
    taker: bool,
}

impl Entries {
    /// Every entry, as printed.
    fn all(&self) -> String {
        format!("{}{}", self.adapter, self.keep_x)
    }
}

/// A call of a lifted function by its numbered name in `t`: where the
/// name starts, its letter (`f`, `x` or `a`), its key, and where the
/// call's `)` is. A definition (`fn f_<key>(`) is no call.
fn lifted_calls(t: &str) -> Vec<(usize, u8, u32, usize)> {
    let b = t.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut calls = Vec::new();
    let mut j = 0;
    while j + 11 <= b.len() {
        let hit = matches!(b[j], b'f' | b'x' | b'a')
            && b[j + 1] == b'_'
            && (j == 0 || !word(b[j - 1]))
            && b[j + 2..j + 10].iter().all(u8::is_ascii_hexdigit)
            && b[j + 10] == b'('
            && !t[..j].ends_with("fn ");
        if !hit {
            j += 1;
            continue;
        }
        let k = u32::from_str_radix(&t[j + 2..j + 10], 16).expect("hex digits");
        let mut depth = 0usize;
        let mut close = None;
        for (i, &c) in b.iter().enumerate().skip(j + 10) {
            match c {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        match close {
            Some(c) => calls.push((j, b[j], k, c)),
            None => break,
        }
        j += 10;
    }
    calls
}

/// Where the `?` that passes up call `(_, letter, _, close)`'s `Exit` is:
/// right after it, or after the block it ends (`{ g.lr = r14; f_<key>(…)
/// }?`, a call that sets lr). `None` for a call with none.
fn call_question(t: &str, close: usize) -> Option<usize> {
    let rest = &t[close + 1..];
    if rest.starts_with('?') {
        Some(close + 1)
    } else if rest.starts_with(" }?") {
        Some(close + 3)
    } else {
        None
    }
}

/// The printed functions that can't exit, by key (unit
/// `native/lift-no-exit-result`; measured first by
/// `native/lift-one-entry`): a function's text can pass up an `Exit`
/// where it has an `Err(`, or a `?` anywhere but after a call of a lifted
/// function's `f_` or `x_` entry (a wait, `call_fn`, a BIOS call, an
/// adapter `a_`: any other), or where it calls by name a lifted function
/// that can (a `?`, or a tail call that returns its `Result`), or one not
/// printed. Those of `forced` (stand-ins, checked functions: their text
/// is the holes file's or the check's) count as exiting.
fn cannot_exit(out: &[(u32, String)], forced: &BTreeSet<u32>) -> BTreeSet<u32> {
    // By key: whether it exits itself, and the lifted functions it calls.
    let mut own: BTreeMap<u32, (bool, BTreeSet<u32>)> = BTreeMap::new();
    for (k, t) in out {
        let calls = lifted_calls(t);
        let passed: BTreeSet<usize> = calls
            .iter()
            .filter(|c| c.1 != b'a')
            .filter_map(|c| call_question(t, c.3))
            .collect();
        // A `return` of anything but `Ok(…)` or a lifted function's call
        // returns a `Result` it was given (`return call_fn(…);`).
        let lifted_at: BTreeSet<usize> =
            calls.iter().filter(|c| c.1 != b'a').map(|c| c.0).collect();
        let returns_other = t.match_indices("return ").any(|(i, _)| {
            let at = i + "return ".len();
            !t[at..].starts_with("Ok(") && !lifted_at.contains(&at)
        });
        let exits = forced.contains(k)
            || t.contains("Err(")
            || returns_other
            || t.match_indices('?').any(|(i, _)| !passed.contains(&i));
        let e = own.entry(*k).or_default();
        e.0 |= exits;
        e.1.extend(calls.iter().filter(|c| c.1 != b'a').map(|c| c.2));
    }
    // Exiting spreads to callers until nothing changes.
    let mut exits: BTreeSet<u32> = own.iter().filter(|(_, e)| e.0).map(|(&k, _)| k).collect();
    loop {
        let more: Vec<u32> = own
            .iter()
            .filter(|(k, e)| {
                !exits.contains(k)
                    && e.1
                        .iter()
                        .any(|c| exits.contains(c) || !own.contains_key(c))
            })
            .map(|(&k, _)| k)
            .collect();
        if more.is_empty() {
            break;
        }
        exits.extend(more);
    }
    own.into_keys().filter(|k| !exits.contains(k)).collect()
}

/// Whether `t`, function `k`'s text, still declares `f_<key>` or
/// `x_<key>` returning a `Result`.
fn returns_result(t: &str, k: u32) -> bool {
    t.lines().any(|l| {
        (l.starts_with(&format!("pub fn f_{k:08x}("))
            || l.starts_with(&format!("pub fn x_{k:08x}(")))
            && l.contains("-> Result<")
    })
}

/// The functions of `never` (they can't exit: [`cannot_exit`]) printed
/// with their plain return type (unit `native/lift-no-exit-result`):
/// their `f_` and `x_` entries return it, their returns give the value
/// itself, and every call of one by name loses its `?` (a stand-in's
/// too), or where a function that can exit returns its value (a tail
/// call, a stand-in's last expression), takes it in `Ok(…)`. An adapter
/// `a_` keeps its `Result`, an `Ok(…)` around the call.
fn no_result(out: &mut [(u32, String)], never: &BTreeSet<u32>) {
    for (k, t) in out.iter_mut() {
        let me = never.contains(k);
        // (where, bytes taken out, text put in), applied from the end.
        let mut edits: Vec<(usize, usize, &str)> = Vec::new();
        for (j, letter, c, close) in lifted_calls(t) {
            if letter == b'a' || !never.contains(&c) {
                continue;
            }
            match call_question(t, close) {
                Some(q) => edits.push((q, 1, "")),
                None if !me => {
                    edits.push((j, 0, "Ok("));
                    edits.push((close + 1, 0, ")"));
                }
                None => {}
            }
        }
        if me {
            let b = t.as_bytes();
            for (i, _) in t.match_indices("return Ok(") {
                let open = i + "return Ok".len();
                let mut depth = 0usize;
                let close = (open..b.len()).find(|&x| {
                    match b[x] {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                });
                if let Some(close) = close {
                    edits.push((i + "return ".len(), 3, ""));
                    edits.push((close, 1, ""));
                }
            }
            let mut at = 0;
            for l in t.split_inclusive('\n') {
                let entry = l.starts_with(&format!("pub fn f_{k:08x}("))
                    || l.starts_with(&format!("pub fn x_{k:08x}("));
                if entry
                    && let Some(r) = l.find("-> Result<")
                    && let Some(e) = l[r..].find(", Exit> {")
                {
                    edits.push((at + r + 3, "Result<".len(), ""));
                    edits.push((at + r + e, ", Exit>".len(), ""));
                }
                at += l.len();
            }
        }
        if edits.is_empty() {
            continue;
        }
        edits.sort_by_key(|e| std::cmp::Reverse((e.0, e.1)));
        for (at, n, put) in edits {
            t.replace_range(at..at + n, put);
        }
    }
}

/// Each printed function's entries trimmed to those something calls
/// (unit `native/lift-one-entry`): the extended entry `x_<key>` only
/// where some text calls it (a fall or jump into the function, a call
/// that passes r4-r11, a stand-in by name) or the function takes r4-r11
/// from its callers or has a name (a stop's backtrace finds the function
/// by its body's key: [`named`]); else the body is the plain entry's own.
/// The adapter `a_<key>` only for a function in `reach` (`FNS`) or that
/// some text calls by name. Returns how many entries the lifted
/// functions print beyond their one.
fn one_entry(
    out: &mut [(u32, String)],
    entries: &BTreeMap<u32, Entries>,
    reach: &BTreeSet<u32>,
    named: &BTreeMap<u32, String>,
) -> usize {
    // Each function's own entries, where its text has them as printed
    // (not a checked function's two copies, nor a hard hole's errors).
    let own: BTreeMap<u32, (usize, &Entries)> = out
        .iter()
        .enumerate()
        .filter_map(|(i, (k, t))| {
            let e = entries.get(k)?;
            t.contains(&e.all()).then_some((*k, (i, e)))
        })
        .collect();
    // The `x_` and `a_` names called anywhere but in their own entries.
    let mut called: BTreeSet<(u8, u32)> = BTreeSet::new();
    for (k, t) in out.iter() {
        let t = match own.get(k) {
            Some((_, e)) => t.replacen(&e.all(), "", 1),
            None => t.clone(),
        };
        let b = t.as_bytes();
        let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        for j in 0..b.len().saturating_sub(9) {
            if matches!(b[j], b'x' | b'a')
                && b[j + 1] == b'_'
                && (j == 0 || !word(b[j - 1]))
                && b.get(j + 10).is_none_or(|&c| !word(c))
                && let Ok(k) = u32::from_str_radix(&t[j + 2..j + 10], 16)
                && t[j + 2..j + 10].bytes().all(|c| c.is_ascii_hexdigit())
            {
                called.insert((b[j], k));
            }
        }
    }
    let mut extra = 0;
    for (&k, &(i, e)) in &own {
        let x = e.taker || named.contains_key(&k) || called.contains(&(b'x', k));
        let a = !e.adapter.is_empty() && (reach.contains(&k) || called.contains(&(b'a', k)));
        extra += usize::from(x) + usize::from(a);
        let new = match (x, a) {
            (true, true) => continue,
            (true, false) => e.keep_x.clone(),
            (false, true) => format!("{}{}", e.adapter, e.no_x),
            (false, false) => e.no_x.clone(),
        };
        out[i].1 = out[i].1.replacen(&e.all(), &new, 1);
    }
    extra
}

/// A region printed as a helper's call ([`FnPrinter::helper_at`]): the
/// pattern's index, the inputs, the site's first instruction, and
/// whether an earlier call's value (its one input) stands for it.
type HelperCall = (usize, Vec<ValueId>, u32, bool);

/// The helpers' patterns by their texts ([`helpers::Pattern`]): exact,
/// and masked (a near miss's).
#[derive(Default)]
struct HelperTexts {
    exact: BTreeMap<String, usize>,
    masked: BTreeMap<String, Vec<usize>>,
}

#[derive(Default)]
struct Soft {
    /// Each resolved RAM access, with [`Holes::find_touches`].
    touches: Vec<find_field::Touch>,
    /// The printed functions' pure regions (readable/lift-clone-count).
    clones: clones::Count,
    /// The helpers' calls, near misses and matches left ([`helpers`]).
    helpers: helpers::Tally,
    /// Each printed function's entries ([`one_entry`]).
    entries: BTreeMap<u32, Entries>,
    /// Loads (false) and stores (true) by where their address is.
    access: BTreeMap<(bool, Where), u64>,
    /// The sp-relative ones left in memory: to slots that don't escape
    /// (none should be: they are locals), to slots that do, and to the
    /// caller's frame.
    sp_slots: [u64; 3],
    /// Loads and stores printed as a stack local's.
    locals: u64,
    /// Computed RAM accesses no one global explains (native/ref-in-object).
    unexplained: u64,
    /// Accesses through a heap object's pointer no type explains
    /// (native/ref-heap).
    ref_unexplained: u64,
    /// Typed accesses through a field's address printed on its object's
    /// start: a register holding it ([`field_base`]), or a constant.
    field_bases: u64,
    /// The heap's types the printed accesses use.
    ref_tys: BTreeSet<usize>,
    /// Accesses printed through a pointer the names files type
    /// (native/lift-typed-access): as a named field, and as bytes inside
    /// one (`.field::<uN>(off)`).
    named_fields: u64,
    named_inside: u64,
    /// Of those, the ones printed as an element by a variable index
    /// (native/lift-index-names).
    named_index: u64,
    /// Bitfield writes printed as `set_bits` (native/lift-bitfields), or
    /// as a struct global's setter (native/lift-global-bitfields).
    bitfield_sets: u64,
    /// Loads of a struct global's bitfield printed as its getter
    /// (native/lift-global-bitfields).
    bitfield_global_reads: u64,
    /// Accesses holding bitfields through a typed pointer that name none.
    bitfield_arith: u64,
    /// Accesses holding several fields, bitfields among them, printed
    /// through an accessor named for them all ([`fields::joined_pointer`]).
    bitfield_joined: u64,
    /// Those accessors.
    joined: fields::Joined,
    /// Those of them the value sets don't bound (`computed_unknown`).
    named_unknown: u64,
    /// Stack locals, and the functions with any.
    local_slots: usize,
    local_fns: usize,
    /// Functions with nothing of their frame in memory
    /// ([`Frame::in_locals`]; native/lift-frame-gone), which print no sp
    /// arithmetic; those of them whose printed code still passes sp on
    /// (to a callee, a BIOS call, `bank_sp`); the functions that print sp
    /// arithmetic though no slot of theirs escapes (barred); and those
    /// that return a register holding only their entry lr (barred).
    frameless: usize,
    frameless_pass_sp: usize,
    sp_arith_unescaped: usize,
    /// Functions no slot of whose frame escapes that print sp arithmetic
    /// to pass sp on exactly ([`exact_sp`]).
    sp_arith_exact: usize,
    lr_returned: Vec<u32>,
    /// Stack locals left out: written, never read (a callee-saved
    /// register's or lr's save whose restore nothing reads).
    locals_unread: usize,
    /// The `--plant-slot` store printed.
    planted_slot: bool,
    /// The `--plant-lent` store printed.
    planted_lent: bool,
    /// The `--plant-div` division printed.
    planted_div: bool,
    /// Calls of libgcc's division (by their names-file symbol,
    /// [`division_of`]) printed as `/` or `%`, and those left as calls
    /// (native/lift-libgcc-div).
    divisions: u64,
    div_calls: u64,
    /// The loads and stores printed through a borrowed parameter, a
    /// `Lent`'s (native/lift-lent-print).
    lent_accesses: usize,
    /// The holes file's `[[open_bus]]` loads printed.
    open_bus_printed: BTreeSet<u32>,
    /// Conditions resting on a raw flag ([`cond::raw`]).
    raw_flag_branches: u64,
    /// Lifted functions whose summary has a hole, or that have none.
    summary_holes: usize,
    /// Lifted functions taking and returning all of r0-r3 whose summary
    /// has no hole (stage A printed every function so).
    four_reg_clean: usize,
    /// Lifted functions with a clean summary whose parameters rest on a
    /// callee's run that stopped at a hole ([`Shapes::callee_hole`]).
    callee_holes: usize,
    indirect: usize,
    /// Those with a complete callee set, and of them those passing all
    /// of r0-r3 still.
    indirect_complete: usize,
    indirect_four_complete: usize,
    /// The holes file's `[[takes]]` printed: (the indirect call, the
    /// function it passes r4-r11 to).
    passes: BTreeSet<(u32, u32)>,
    /// The functions that take one of r4-r11 from their callers.
    takers: Vec<(u32, u8)>,
    /// The functions that give one of r4-r11 back to their callers
    /// ([`Summary::gives`]), and the calls printed that take them.
    givers: Vec<(u32, u8)>,
    gives_taken: usize,
    dyn_jumps: usize,
    /// Jumps by value to the entry lr printed as a plain return, and those
    /// still through `call_fn`, the entry lr not proven `RET`
    /// ([`lr_entries`]).
    lr_returns: usize,
    lr_returns_call_fn: usize,
    /// Indirect jumps through a closed table ([`closed_jump`]), printed
    /// with no return and no `call_fn` arm; and those of them matched on
    /// their cases' indices ([`FnPrinter::table_cases`]).
    closed_tables: usize,
    tables_by_case: usize,
    /// Falls and jumps into another function's entry, printed through its
    /// extended entry.
    falls: usize,
    standins: usize,
    /// The compilers' traps planned as a stop of the game, by address
    /// (printed so unless the function has a hard hole).
    traps: Vec<u32>,
    /// Functions whose callee-saves the summaries don't prove, and why.
    unproven: Vec<(u32, String)>,
    /// Functions printed from the structuring plan ([`crate::plan`]), and
    /// the rest (a whole `loop { match b }`); blocks printed as structured
    /// code, and those left as a match's arms (a v1 function's, or an
    /// irreducible region's).
    fns_structured: usize,
    fns_match: usize,
    blocks_structured: usize,
    blocks_match: usize,
    /// The guest's shift pairs in printed blocks, by their second
    /// shift's address ([`narrow::guest_pairs`]), and of them those whose
    /// second shift still printed as one (not as a narrowing, nor folded
    /// to a constant or left unused); every narrowing printed, by
    /// (function, block, inst).
    shift_pairs: BTreeSet<u32>,
    pairs_left: BTreeSet<u32>,
    /// The word loads from a ROM static that holds ROM data pointers, by
    /// address: each may load a pointer into ROM (a `RomRef` in the
    /// design, a guest address here; native/rom-statics).
    rom_refs: BTreeSet<u32>,
    /// Named views needed by indexed ROM reads, by guest address.
    rom_tables: BTreeMap<u32, rom_data::RomObj>,
    narrowings: BTreeSet<(u32, u32, usize)>,
    /// Chains of `&` (or of `|`) with constants printed as one mask
    /// (native/lift-mask-fold): the links folded away, and the chains
    /// left, by the guest address of their outer link's instruction: its
    /// inner link is used once but a `let` (it reads what is written
    /// before its use). A link used again isn't a chain: it stays a value
    /// of its own.
    masks_folded: u64,
    mask_chains: BTreeSet<u32>,
    /// Values printed as an element's (or its field's) address by name
    /// (native/lift-element-address): (function, block, inst).
    elem_addrs: BTreeSet<(u32, u32, usize)>,
    /// A load's rotate by its address's low bits still printed
    /// ([`aligned`]).
    rotates_left: BTreeSet<(u32, u32, usize)>,
    /// Of the rotates dropped, those only the registers' facts at the
    /// block's start prove (its callers', earlier blocks'; native/lift-aligned-params).
    rotates_by_flow: BTreeSet<(u32, u32, usize)>,
    /// Flag writes printed, and of them those nothing reads
    /// ([`FnPrinter::dead_writes`]: none but with `--keep-dead-writes`).
    flag_writes: u64,
    dead_flag_writes: u64,
    /// Compare trees printed as a `match` ([`switch`]), the blocks they
    /// took in besides their first, and the blocks with two or more
    /// compares of one value against a constant left as `if`s.
    compare_trees: usize,
    compare_tree_blocks: usize,
    compare_trees_left: usize,
    /// `bank_sp` calls printed (before a store, a wait, a halt), and the
    /// stores' left out as the bank already held sp
    /// ([`FnPrinter::redundant_banks`]), and those left out of frameless
    /// functions ([`FnPrinter::needs_bank`]).
    bank_sp_calls: u64,
    banks_left_out: u64,
    banks_frameless: u64,
    /// I/O registers the printed accesses name (`native/lift-io-names`),
    /// declared in `main.rs`; constant-address I/O accesses printed by a
    /// register's name, and those no register holds (left as numbers).
    io_regs: BTreeSet<&'static str>,
    io_named: u64,
    io_unnamed: u64,
    /// The named values (`[values]`; native/lift-value-names) a store or
    /// compare prints, declared in `main.rs` with their values; and how
    /// many constants printed as one (`value_names`).
    value_names: std::cell::RefCell<BTreeMap<String, u32>>,
    values_named: std::cell::Cell<u64>,
    /// The `let`s of IR values printed (`value_lets`), and the values
    /// printed inside their use instead ([`FnPrinter::inline`]).
    value_lets: u64,
    inlined: u64,
    /// Writes of r0-r12's locals printed (`reg_local_writes`), and the
    /// register values printed as `let`s of their own instead
    /// ([`live::block_local`]; native/lift-register-locals).
    reg_writes: u64,
    reg_lets: u64,
    /// Functions whose entry unpacks a register or flag their code never
    /// reads as it came (`unpacked_unread`; bar 0), and the registers and
    /// flags unpacked in all.
    unpacked_unread: usize,
    unpacked: u64,
    /// Functions whose body is in their plain entry, its parameters
    /// arguments by name ([`FnPrinter::entries`]).
    body_in_plain: usize,
    /// DWARF variables and parameters whose register local or argument
    /// took the variable's name, and the variables left a comment
    /// ([`local_names`]).
    locals_named: usize,
    /// Register locals split into their webs (readable/register-split).
    regs_split: usize,
    /// Locals those splits added.
    reg_webs_added: usize,
    /// Webs of them named for the type of the `Ref` they hold.
    reg_webs_typed: usize,
    locals_noted: usize,
    /// Parameters that took their copy's name ([`param_copies`]).
    params_folded: usize,
    /// The `let vN` values named for what they hold ([`value_names`]).
    lets_named: usize,
    /// The `let`s declared `i32` ([`signed`]).
    lets_signed: usize,
    /// Pointer variables declared `Ref<T>` ([`ref_binds`]), by where
    /// their type came from: the names files', a heap run's.
    refs_bound_named: usize,
    refs_bound_proven: usize,
    /// Each function's accesses through its parameters
    /// ([`proven_types`]), where the names files give types.
    proven: BTreeMap<u32, proven_types::Facts>,
    /// And those whose plain entry still packs its arguments into
    /// [`Regs::call`] for `x_` (barred): what they take as they came is
    /// more than those (a flag, r4-r12, an lr not proven `RET`).
    regs_call: usize,
    /// The structured loops printed as `for` ([`FnPrinter::find_fors`])
    /// and as `loop`.
    loops_for: u64,
    loops_plain: u64,
    /// The `for`s whose body still multiplies or shifts the variable
    /// (barred), and the pointers stepped beside one printed as the
    /// element they are (no bar; native/lift-for-index).
    for_counter_arith: u64,
    ptrs_stepped: u64,
    /// Labelled blocks printed (a `break` leaves each), and the times a
    /// guest block's code printed again where it had printed already
    /// (unit `native/lift-join-shape`).
    labelled_blocks: u64,
    blocks_printed_again: u64,
    /// Labelled blocks printed without one: their breaks the return the
    /// code after them is, or their code an `if`'s other arm; those left,
    /// by why (native/lift-arm-values).
    joins_to_return: u64,
    joins_to_else: u64,
    joins_left: BTreeMap<joins::Left, u64>,
    /// `if`s and `match`es printed as their arms' value, and those a
    /// check left (readable/lift-arm-let-values).
    arm_values: arm_values::Count,
    /// Declarations moved to their first write and copies folded
    /// (readable/collapse-assign).
    collapse: collapse::Count,
}

impl Soft {
    /// Fold one batch in print order. Destructure exhaustively so a new
    /// metric must also say how to combine its counts.
    fn merge(&mut self, batch: Soft) {
        macro_rules! merge {
            (add: $($n:ident),*; extend: $($e:ident),*; flag: $($b:ident),*; custom: $($x:ident),*) => {
                let Soft {
                    $($n,)* $($e,)* $($b,)* $($x,)*
                } = batch;
                $(self.$n += $n;)*
                $(self.$e.extend($e);)*
                $(self.$b |= $b;)*
            };
        }
        merge! {
            add:
            locals, unexplained, ref_unexplained, field_bases, named_fields, named_inside,
            named_index, bitfield_sets, bitfield_global_reads, bitfield_arith, bitfield_joined,
            named_unknown, local_slots, local_fns, frameless, frameless_pass_sp,
            sp_arith_unescaped, sp_arith_exact, locals_unread, divisions, div_calls,
            lent_accesses, raw_flag_branches, summary_holes, four_reg_clean, callee_holes,
            indirect, indirect_complete, indirect_four_complete, gives_taken, dyn_jumps,
            lr_returns, lr_returns_call_fn, closed_tables, tables_by_case, falls, standins,
            fns_structured, fns_match, blocks_structured, blocks_match, masks_folded,
            flag_writes, dead_flag_writes, compare_trees, compare_tree_blocks,
            compare_trees_left, bank_sp_calls, banks_left_out, banks_frameless, io_named,
            io_unnamed, value_lets, inlined, reg_writes, reg_lets, unpacked_unread, unpacked,
            body_in_plain, locals_named, regs_split, reg_webs_added, reg_webs_typed,
            locals_noted, params_folded, lets_named, lets_signed, refs_bound_named,
            refs_bound_proven, regs_call, loops_for, loops_plain, for_counter_arith,
            ptrs_stepped, labelled_blocks, blocks_printed_again, joins_to_return, joins_to_else;
            extend:
            touches, entries, ref_tys, lr_returned, open_bus_printed, passes, takers, givers,
            traps, unproven, shift_pairs, pairs_left, rom_refs, rom_tables, narrowings,
            mask_chains, elem_addrs, rotates_left, rotates_by_flow, io_regs, proven;
            flag:
            planted_slot, planted_lent, planted_div;
            custom:
            clones, helpers, access, sp_slots, joined, value_names, values_named,
            joins_left, arm_values, collapse
        }
        self.clones.merge(clones);
        for (name, sites) in helpers.calls {
            self.helpers.calls.entry(name).or_default().extend(sites);
        }
        for (name, sites) in helpers.near {
            self.helpers.near.entry(name).or_default().extend(sites);
        }
        for (name, sites) in helpers.left {
            self.helpers.left.entry(name).or_default().extend(sites);
        }
        for (k, n) in access {
            *self.access.entry(k).or_default() += n;
        }
        for (k, n) in joins_left {
            *self.joins_left.entry(k).or_default() += n;
        }
        for (slot, n) in self.sp_slots.iter_mut().zip(sp_slots) {
            *slot += n;
        }
        self.joined.extend(joined);
        self.value_names.get_mut().extend(value_names.into_inner());
        *self.values_named.get_mut() += values_named.get();
        self.arm_values.done += arm_values.done;
        self.arm_values.left += arm_values.left;
        self.collapse.decls += collapse.decls;
        self.collapse.copies += collapse.copies;
    }
}

/// The facts `rN == rM + k` of one function ([`field_base::facts`]), by
/// key: at each block's start, and on each edge, by its blocks.
#[derive(Default)]
struct FieldFacts {
    /// None are printed: a function in the `match` form for a save or
    /// restore, or with patched versions of its blocks.
    off: bool,
    inc: BTreeMap<u32, BTreeSet<field_base::Fact>>,
    on: BTreeMap<(u32, u32), BTreeSet<field_base::Fact>>,
}

/// An object's start as a printed pointer: a register's local, or a
/// constant (named as data where it is, [`named`]).
fn base_text(b: field_base::Base) -> String {
    match b {
        field_base::Base::Reg(m) => format!("r{m}"),
        field_base::Base::Const(c) => format!("{c:#x}u32"),
    }
}

struct FnPrinter<'a, 'b> {
    ctx: &'a Ctx<'a>,
    f: &'a Func,
    all: &'a BTreeSet<u32>,
    /// This context's summaries.
    sums: &'a Summaries,
    /// Every context's functions that take r4-r11 from their callers.
    takers: &'a BTreeSet<u32>,
    /// What each of them takes ([`Summary::passed`]): a call into
    /// another context's passes it so ([`FnPrinter::passed`]).
    passed_by: &'a BTreeMap<u32, u8>,
    /// Every context's functions: what each may change of r4-r11
    /// ([`Summary::changes`]) and gives back ([`Summary::gives`]).
    gives_by: &'a BTreeMap<u32, (u16, u8)>,
    /// The flags each callee gives back ([`flag_gives`]).
    flag_gives: &'a BTreeMap<u32, u8>,
    /// The program's context saves and restores ([`longjmp`]).
    jumps: &'a longjmp::Jumps,
    /// Every shaped function's parameters and results.
    shapes: &'a BTreeMap<u32, Shape>,
    /// This one's, `None` for the four-register form.
    me: Option<Shape>,
    holes: &'a Holes,
    found: Vec<Hole>,
    soft: &'b mut Soft,
    labels: BTreeMap<u32, usize>,
    /// Printing structured ([`FnPrinter::plan`]): the nodes in a region,
    /// by label; the region whose blocks are being printed; and the planned
    /// edges of the exit being printed, which its jumps to its own blocks
    /// take ([`FnPrinter::goto`]). `None` in v1 form.
    in_region: Vec<bool>,
    /// The next block printed starts at this inst: the rest of a block
    /// whose compare run a `match` arm printed ([`FnPrinter::switch_bodies`]).
    rest_from: usize,
    /// The guest blocks whose code printed so far, to count one printed
    /// again ([`Soft::blocks_printed_again`]).
    printed: BTreeSet<u32>,
    /// Joins (unit `native/lift-join-shape`): the labelled block whose
    /// code follows where the node being printed ends, if falling off its
    /// end goes there; whether the exit being printed ends its block's
    /// code (its last, or a `match` arm), so an edge inlined there falls
    /// there too; and the loops printing, innermost last, each with the
    /// labelled block falling out of it goes to, which a `break` to that
    /// block takes the loop's label for.
    fall: Option<usize>,
    tail_edge: bool,
    loops: Vec<regions::Loop>,
    join_depth: usize,
    /// Straight-line regions attached to incoming edges, by merge node.
    suffixes: BTreeMap<usize, String>,
    /// The labelled block whose body's last node is the one printing
    /// (`direct`), and so whose every way of falling off its body is that
    /// block's; and, while that block's last exit prints, the label its
    /// `match`'s or jump table's one arm that falls off marks
    /// ([`fall_mark`]), where the code after the labelled block goes.
    direct: Option<usize>,
    block_direct: Option<usize>,
    mark: Option<usize>,
    /// An open `match`'s mark and its arms before the rest that fall off.
    open_mark: Option<(usize, usize)>,
    /// It has a context restore ([`longjmp`]): its `ldm` keeps the
    /// buffer in `ctx_buf`, and a return after it is a `restore`.
    restoring: bool,
    /// The insts whose guards print nothing while a block's uses are
    /// counted: a compare tree's tests ([`FnPrinter::operands`]).
    /// Empty but then.
    unguard: Vec<bool>,
    /// The exits whose printed code doesn't read their target value
    /// ([`FnPrinter::blind_exits`]), by inst, while a block's uses are
    /// counted, with what each reads instead: a jump table's index
    /// ([`FnPrinter::table_cases`]), else nothing. Empty but then.
    blind: Vec<Option<Vec<ValueId>>>,
    /// The loads a block may leave out where nothing uses their value
    /// ([`FnPrinter::quiet_loads`]), by inst, while its uses are counted.
    /// Empty but then.
    quiet: Vec<bool>,
    /// And the value its `match` reads, used once more ([`FnPrinter::uses`]).
    scrutinee: Option<ValueId>,
    region: Option<usize>,
    outs: Option<Vec<plan::Out>>,
    edges: Option<Vec<plan::Edge>>,
    /// The function's stack frame.
    frame: Option<&'a Frame>,
    /// What RAM each function and block may store to, and the IRQ
    /// handlers ([`writes`]).
    ram_writes: &'a writes::RamWrites,
    /// Its slots printed as Rust locals ([`Frame::locals`]), its lent
    /// objects among them.
    locals: Vec<Local>,
    /// Its context's lends ([`frame::lend`]; native/lift-lent-print): its
    /// borrowed parameters print as `pN: Lent<'_>`, their accesses as the
    /// `Lent`'s, and what it lends or passes on to a borrowed parameter
    /// as a `Lent`.
    lends: &'a frame::lend::Lends,
    /// The callees taking their stack arguments as parameters, over
    /// every context ([`frame::stack_params`]; readable/lift-stack-args).
    stack_params: &'a frame::StackParams,
    /// Its context's lent objects and borrowed parameters of a C type
    /// ([`lent_types`]; native/lift-stack-typed-locals): such an object
    /// is a `Local<T, N>`, such a parameter a `Lent<'_, T>`, and their
    /// accesses its fields.
    lent_types: &'a lent_types::LentTypes,
    /// The exit being printed, by inst index: which call's lends
    /// [`FnPrinter::call`] passes.
    exit_i: Option<usize>,
    /// The block being printed.
    cur: u32,
    /// The helpers' patterns ([`helpers`]), and their texts' and masked
    /// texts' index in it.
    helpers: &'a [helpers::Pattern],
    helper_texts: &'a HelperTexts,
    /// The regions printed as a helper's call, by (block, root inst):
    /// the pattern's index, the inputs and the site's first instruction
    /// ([`FnPrinter::helper_sites`]).
    /// A root whose value an earlier call gave is that call's value (its
    /// one input), marked `true`.
    helper_at: BTreeMap<(u32, usize), HelperCall>,
    /// RAM's typed globals.
    globals: &'a Globals,
    /// ROM's objects read at computed addresses, as typed statics.
    rom_data: &'a RomData,
    /// What each `call_fn` call with a complete callee set passes and
    /// takes back ([`call_fn_args`]), by its address.
    args: &'a Args,
    /// The constants printed as a dense function's ID, by block and inst
    /// ([`Dense::at`]; empty but at `--fn-ids dense`).
    dense: &'a BTreeMap<(u32, u32), u32>,
    /// By key, each dense function's ID (empty but at `--fn-ids dense`).
    ids: &'a BTreeMap<u32, u32>,
    /// The heap's types and the accesses through them.
    heap: &'a heap::Heap,
    /// Whether it is the reset or an IRQ wrapper, whose `msr` and `mrs`
    /// are printed ([`PsrFns`]); elsewhere they are hard holes.
    psr: Option<PsrPlace>,
    /// The registers each block starts with a known constant in
    /// ([`narrow::starts`]).
    starts: narrow::Starts,
    /// Its registers' known-zero bits at entry, its callers'
    /// ([`aligned_entries`]), and each block's ([`FnPrinter::zero_starts`]).
    align_in: aligned::Regs,
    zstarts: BTreeMap<u32, aligned::Regs>,
    /// The loads whose rotate is dropped, their address proven aligned
    /// ([`aligned`]), by block and inst: printed with no `& !3`, so a
    /// guest-pc build's `ld32` checks it.
    aligned_loads: BTreeSet<(u32, usize)>,
    /// Its entry lr is [`RET`] on every way in ([`lr_entries`]): a jump by
    /// value to the entry lr is a plain return.
    lr_ret: bool,
    /// The writes of registers and flags nothing printed reads, by block
    /// ([`FnPrinter::dead_writes`]): left out.
    dead: BTreeMap<u32, Vec<bool>>,
    /// What is live at each block's start, as `dead` has it.
    live_in: BTreeMap<u32, live::Live>,
    /// The calls of libgcc's division printed as `/` or `%` ([`DivSites`]).
    divs: DivSites,
    /// The facts `rN == rM + k` at each block's start ([`field_base`]):
    /// a field's address in a register printed on its base's. Empty in a
    /// function printed in the `match` form for a save or restore, or with
    /// patched block versions.
    field_in: FieldFacts,
    /// The writes of r0-r12 only their own block reads, by block
    /// ([`FnPrinter::dead_writes`]): each prints as a `let`.
    local: BTreeMap<u32, Vec<Option<live::Local>>>,
    /// What each of r0-r12 holds as the block printing now let it
    /// (`native/lift-register-locals`): a name or a constant its reads
    /// print instead of the register's local.
    bound: [Option<String>; 13],
    /// The loops printed as `for`, by label ([`FnPrinter::find_fors`]),
    /// and the write of each one's step, left out: its block and inst.
    fors: BTreeMap<usize, counted::For>,
    steps: BTreeMap<u32, usize>,
    /// The `for`s whose start tests their range ([`bounds::Test::Top`]),
    /// by label: the label falling out of the loop goes to, which the
    /// start's exit breaks to, so a `for` that runs out goes there too.
    top_fors: BTreeMap<usize, usize>,
    /// The pointers a `for` steps beside its variable that print as the
    /// element they are ([`counted::Stepped`]; native/lift-for-index):
    /// the candidates the typed flow takes; their steps, left out, by
    /// block; and their reads, by block and inst: the element, the
    /// register's name and the index's Rust.
    ptr_cands: Vec<counted::Stepped>,
    ptr_steps: BTreeMap<u32, Vec<usize>>,
    ptr_reads: BTreeMap<(u32, usize), (fields::Indexed, String, String)>,
    /// Each such read's register and round ([`FnPrinter::stepped_base`]).
    ptr_rounds: BTreeMap<(u32, usize), (usize, Vec<u32>)>,
    /// The `for`s whose variable's first value a stepped pointer's index
    /// takes, kept before the loop as `rN_first`, by label.
    first_lets: BTreeSet<usize>,
    /// Whether the code printed last may end in a `for`: unlike a `loop`,
    /// it has type `()`, so at the function's end `unreachable!()` follows.
    tail_for: bool,
    /// The stores and waits whose `bank_sp` the bank already holds, by block
    /// ([`FnPrinter::redundant_banks`]): printed without it.
    banked: BTreeMap<u32, Vec<bool>>,
    /// The accesses whose address the names files type, by block and
    /// inst, and where in its object it is ([`FnPrinter::field_types`]).
    field_at: BTreeMap<(u32, usize), fields::At>,
    /// Those of them whose address is a typed pointer plus a scaled index
    /// (native/lift-index-names), by block and inst.
    field_idx: BTreeMap<(u32, usize), fields::Indexed>,
    /// The values that are an element's address (or a field's in it) by
    /// a typed pointer plus a scaled index, printed by name where
    /// [`fields::address_indexed`] names one
    /// (native/lift-element-address), by block and inst.
    elem_addr: BTreeMap<(u32, usize), fields::Indexed>,
    /// The current block's values printed inside their use, by value:
    /// their expressions ([`FnPrinter::inline`]; `None`, a `let`).
    inl: Vec<Option<String>>,
    /// The current block's values that are a plain `x & c` or `x | c`
    /// with a constant `c` (native/lift-mask-fold), by value: the op, the
    /// value `x` it masks once a chain of inlined links is folded, and the
    /// mask ([`FnPrinter::mask_link`]).
    links: Vec<Option<(BinOp, ValueId, u32)>>,
    /// How many times something printed uses each of the current block's
    /// values ([`FnPrinter::uses`]).
    uses_now: Vec<u32>,
    /// Nothing of its frame is in memory ([`FnPrinter::is_frameless`]):
    /// set as the function starts printing.
    frameless: bool,
    /// It passes sp on to code needing the guest's exactly ([`exact_sp`]):
    /// its sp arithmetic stays.
    sp_exact: bool,
    /// The current block's loads of a field or global that takes a family
    /// of named values (`[values]`; native/lift-value-names), and the other
    /// values its compares test that have one
    /// ([`FnPrinter::compare_values`]), by inst: the names by value, which
    /// a compare of the value with one prints.
    load_values: BTreeMap<usize, BTreeMap<u32, String>>,
    /// The current block's last write, by inst, of each argument register
    /// its call (its exit's) passes to a parameter that takes a family of
    /// named values: the names by value, which a sum's constant there
    /// prints as (`j.wrapping_add(MON_DATA_MOVE1)`; native/lift-value-args).
    arg_sums: BTreeMap<usize, BTreeMap<u32, String>>,
    /// The current block's writes of a constant to a register whose value
    /// goes where a family of named values is known, by inst: the family
    /// ([`FnPrinter::named_writes`]).
    named_writes: BTreeMap<usize, BTreeMap<u32, String>>,
    /// [`FnPrinter::family_in`] of a block's register, as
    /// [`FnPrinter::write_family`] asks it.
    reg_fams: BTreeMap<(u32, u8), Fam>,
    /// Each block's ways in: the block and exit each comes from
    /// ([`FnPrinter::family_in`]). Made the first time it is asked.
    ways_in: Option<BTreeMap<u32, Vec<(u32, ExitInfo)>>>,
}

/// The value of a constant as the printer writes it (`0x2u32`).
fn const_text(e: &str) -> Option<u32> {
    let h = e.strip_prefix("0x")?.strip_suffix("u32")?;
    u32::from_str_radix(&h.replace('_', ""), 16).ok()
}

/// Whether an untyped store at `w` ([`FnPrinter::vsa_where`]) may reach
/// I/O, where it may set `IME` again and run a handler on the current
/// stack: so the lift banks sp before it. Not a stack store, nor one at a
/// constant or computed range wholly outside I/O.
fn store_may_reach_io(w: Where) -> bool {
    match w {
        Where::Sp => false,
        Where::Const(r) | Where::Computed(r) => metrics::REGIONS[r] == "io",
        _ => true,
    }
}

/// Where an `msr` or `mrs` the lifter prints is: the hole report's
/// `CpuWhere::Boot` and `CpuWhere::Wrapper`, known without a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PsrPlace {
    /// The reset, the ROM's entry: its mode switches set each mode's sp,
    /// the program's start.
    Boot,
    /// An IRQ handler the code installs (a constant stored to the BIOS's
    /// IRQ vector): its PSR saves and its switch to system mode and back
    /// around the call.
    Wrapper,
}

/// The functions whose `msr` and `mrs` the lifter prints (the
/// `native/lift-psr-boot-irq` unit; `docs/research/native-holes.md`, "What
/// the Stage-A lifter should know"): the reset at the ROM's entry, and the
/// IRQ handlers the code installs, ROM or RAM (discovery's
/// `irq_handlers`). Their `msr cpsr` is the prelude's `msr_cpsr`, which
/// banks sp by mode as the hardware does and runs the IRQs a cleared I bit
/// releases; `mrs cpsr` is `mrs_cpsr` (the flags from the locals); the
/// SPSR is `Game::spsr`, which the prelude's IRQ entry sets. Anywhere else
/// they stay hard holes: a critical section's or a mode switch elsewhere
/// needs a stand-in.
struct PsrFns {
    wrappers: BTreeSet<u32>,
}

/// The reset's key: ARM code at the ROM's start.
const RESET: u32 = 0x0800_0000;

impl PsrFns {
    fn of(disc: &Discovery, overlays: &[discovery::Overlay]) -> PsrFns {
        let mut wrappers = disc.irq_handlers.clone();
        for o in overlays {
            wrappers.extend(&o.disc.irq_handlers);
        }
        PsrFns { wrappers }
    }

    fn place(&self, k: u32) -> Option<PsrPlace> {
        if self.wrappers.contains(&k) {
            Some(PsrPlace::Wrapper)
        } else if k == RESET {
            Some(PsrPlace::Boot)
        } else {
            None
        }
    }
}

fn v(i: ValueId) -> String {
    format!("v{}", i.0)
}

fn flag(f: Flag) -> &'static str {
    match f {
        Flag::N => "nf",
        Flag::Z => "zf",
        Flag::C => "cf",
        Flag::V => "vf",
    }
}

fn shift(k: ShiftType) -> &'static str {
    match k {
        ShiftType::Lsl => "Lsl",
        ShiftType::Lsr => "Lsr",
        ShiftType::Asr => "Asr",
        ShiftType::Ror => "Ror",
    }
}

fn is_bit(op: &Op) -> bool {
    crate::print::is_bit(op)
}

/// Borrow an untyped object's bytes once per call, even if several
/// arguments point into it. Specify the type when all uses call `at`.
fn shared_lent(
    bindings: &mut BTreeMap<i32, String>,
    l: Local,
    offset: i32,
    init: impl FnOnce() -> String,
) -> String {
    let name = format!("q_{}", l.name());
    bindings
        .entry(l.lo)
        .or_insert_with(|| format!("let {name}: Lent<'_> = {}; ", init()));
    if offset == l.lo {
        name
    } else {
        format!("{name}.at({})", off_text(offset - l.lo))
    }
}

impl FnPrinter<'_, '_> {
    /// The registers each block starts with a constant in, over the
    /// edges between its blocks its exits print ([`FnPrinter::jumps`]).
    fn starts(&self) -> narrow::Starts {
        let edges: Vec<narrow::Edge> = block_edges(self.ctx, self.holes, self.sums, self.f)
            .into_iter()
            .map(|e| narrow::Edge {
                from: e.from,
                exit: e.exit,
                to: e.to,
                after: if e.bios {
                    narrow::After::Unknown
                } else {
                    e.after
                },
            })
            .collect();
        let f = self.f;
        narrow::starts(f.entry, &edges, |k| &f.blocks[&k].block.insts)
    }

    /// The registers' known-zero bits each block starts with
    /// ([`aligned::starts`]), from its entry's (its callers',
    /// [`aligned_entries`]) over the edges [`FnPrinter::starts`] takes.
    fn zero_starts(&self) -> BTreeMap<u32, aligned::Regs> {
        let f = self.f;
        let none = BTreeMap::new();
        let known: BTreeMap<u32, Vec<Option<u32>>> = f
            .blocks
            .iter()
            .map(|(&k, b)| {
                (
                    k,
                    narrow::values(&b.block.insts, self.starts.get(&k).unwrap_or(&none)),
                )
            })
            .collect();
        let edges = block_edges(self.ctx, self.holes, self.sums, f);
        aligned::starts(
            f.entry,
            self.align_in,
            &edges,
            &unwind_lands(self.jumps, f),
            |k| (&f.blocks[&k].block.insts, &known[&k]),
        )
    }

    fn hole(&mut self, at: u32, kind: HoleKind, what: impl Into<String>) {
        self.found.push(Hole {
            func: self.f.entry,
            at,
            kind,
            what: what.into(),
        });
    }

    fn print(&mut self, sum: Option<&Summary>) -> String {
        let f = self.f;
        self.starts = self.starts();
        self.zstarts = self.zero_starts();
        self.frameless = self.is_frameless();
        let mut s = String::new();
        match sum {
            Some(sum) if sum.holes.is_empty() => {
                if self.me.is_none() {
                    self.soft.four_reg_clean += 1;
                }
            }
            _ => self.soft.summary_holes += 1,
        }
        // The summary, as a comment: what a four-register function reads
        // and defines (a shaped one's signature says it).
        if let Some(sum) = sum {
            let regs = |m: u16| {
                (0..4)
                    .filter(|r| m & 1 << r != 0)
                    .map(|r| format!("r{r}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            if self.me.is_none() {
                writeln!(
                    s,
                    "/// Reads {{{}}}; returns {{{}}}{}.",
                    regs(sum.params as u16),
                    regs(sum.results),
                    if sum.returns { "" } else { "; never returns" }
                )
                .unwrap();
            } else if !sum.returns {
                s.push_str("/// Never returns.\n");
            }
            // Callers keep r4-r11 and sp in their own locals, so a callee
            // can't change them; only a function that returns sp changed,
            // or reads r4-r11 a callee changed or as they came
            // (`analysis::holes::SUMMARY_HARD`), is lifted wrongly.
            if let Some(h) = sum
                .holes
                .iter()
                .find(|h| analysis::holes::summary_hard(&analysis::holes::summary_kind(h)))
            {
                self.hole(f.entry, HoleKind::Summary, format!("summary: {h}"));
            } else if sum.returns && !sum.keeps {
                self.soft.unproven.push((
                    f.entry,
                    sum.holes.iter().next().cloned().unwrap_or_default(),
                ));
            }
        }
        // A stack switch (a task switcher's): sp is the frame's own
        // natively, so the frames the guest left on the stack it leaves
        // would be lost. A stand-in runs such code on host coroutines
        // (the prelude's `task_resume`, `task_yield`, `task_exit`).
        // A context restore (`longjmp`'s `ldm`) is one too, named: its
        // return goes into the frame of its save's caller (`setjmp`'s),
        // whose r4-r11 and sp are that function's locals natively. One a
        // save matches is lifted ([`longjmp`]): no hole; one with no save
        // to match is a hole, named. So is an sp loaded from a saved block
        // that a jump to the frame that saved it follows ([`longjmp`]'s
        // unwinds).
        for &at in self.frame.map(|fr| &fr.switches).into_iter().flatten() {
            if self.jumps.restores.contains_key(&at) || self.jumps.sp_loads.contains(&at) {
                continue;
            }
            let restore = f
                .blocks
                .values()
                .flat_map(|b| &b.insns)
                .any(|(a, i)| *a == at && crate::saves::context_restore(i));
            self.hole(
                at,
                HoleKind::Cpu,
                if restore {
                    "CPU state: a context restore (longjmp: a return into its save's caller's frame, \
                     whose r4-r11 and sp are that function's locals)"
                } else {
                    "CPU state: a stack switch (sp set to a value not made from the frame's)"
                },
            );
        }
        // sp set to a constant (a fresh stack, the SDK's `SoftReset`) is
        // the guest's bytes from there on, as lifted; only a return could
        // reach the frames left behind.
        if sum.is_none_or(|s| s.returns) {
            for &at in self.frame.map(|fr| &fr.fresh).into_iter().flatten() {
                self.hole(
                    at,
                    HoleKind::Cpu,
                    "CPU state: a stack switch (sp set to a constant in a function that returns)",
                );
            }
        }
        // The plain entry, for calls, and the extended one, for a fall or
        // jump from another function, which passes its registers and flags.
        // They print once the body has: whether the body can go in `f_`,
        // and what `x_` unpacks, depend on what it reads as it came
        // ([`FnPrinter::entries`]).
        let ty = ret_ty(self.me);
        let head = s.len();
        s.push_str(&self.declare_locals());
        self.restoring = self.jumps.restores_in(f);
        if self.restoring {
            s.push_str("    let mut ctx_buf: u32 = 0;\n");
        }
        let catch = self.jumps.catch(f.entry).is_some();
        // The entry first: label 0.
        let mut order: Vec<u32> = vec![f.entry];
        order.extend(f.blocks.keys().copied().filter(|&k| k != f.entry));
        self.labels = order.iter().enumerate().map(|(i, &k)| (k, i)).collect();
        // A resume point ([`longjmp`]): its restores' targets.
        let resume: Vec<u32> = if catch {
            Vec::new()
        } else {
            self.jumps
                .resumes
                .get(&f.entry)
                .into_iter()
                .flatten()
                .copied()
                .collect()
        };
        let catch = catch || !resume.is_empty();
        // libgcc's division calls printed as `/` or `%` read r0 and r1
        // alone ([`FnPrinter::division`]): those whose other results are
        // live after them stay calls, and read all they pass, until none
        // changes.
        self.divs = self.div_candidates();
        loop {
            (self.dead, self.live_in, self.local) = self.dead_writes();
            let before = self.divs.len();
            let live_in = std::mem::take(&mut self.live_in);
            self.divs = std::mem::take(&mut self.divs)
                .into_iter()
                .filter_map(|(at, (k, ret, div, _))| {
                    let (w, rem) = self.div_pick(k, ret, div, &live_in)?;
                    Some((at, (k, ret, div, Some((w, rem)))))
                })
                .collect();
            self.live_in = live_in;
            if self.divs.len() == before {
                break;
            }
        }
        self.field_in = if catch || self.restoring || !f.variants.is_empty() {
            FieldFacts {
                off: true,
                ..FieldFacts::default()
            }
        } else {
            self.field_bases()
        };
        (self.field_at, self.field_idx, self.elem_addr, _) = self.field_types();
        self.proven_facts();
        self.banked = self.redundant_banks();
        // A catch point prints in the `match` form: a restore goes on at
        // its save's return site's label ([`longjmp`]).
        let plan = if catch { None } else { self.plan(&order) };
        if let Some(p) = plan {
            if !self.holes.no_for_loops {
                self.find_fors(&p.tree, None);
                self.stepped_ptrs();
            }
            self.soft.fns_structured += 1;
            self.soft.blocks_match += p.region_blocks;
            self.soft.blocks_structured += order.len() - p.region_blocks;
            if p.regions > 0 {
                s.push_str("    let mut b = 0usize;\n");
            }
            // A jump that falls through prints nothing on its line.
            let mut body = self.seq(&p.tree);
            assert!(
                !body.contains(['\u{1}', '\u{2}']),
                "{:#010x}: a fall mark left in the printed code",
                f.entry
            );
            if self.tail_for {
                body.push_str("    unreachable!()\n");
            }
            for l in body.lines().filter(|l| !l.trim().is_empty()) {
                writeln!(s, "{l}").unwrap();
            }
            s.push_str("}\n\n");
            return self.finish(s, head, sum, &ty);
        }
        self.soft.fns_match += 1;
        self.soft.blocks_match += order.len();
        if catch {
            let mut arms = String::new();
            for k in &order {
                let label = self.labels[k];
                arms.push_str(&self.arm(label));
            }
            let body = if resume.is_empty() {
                s.push_str(&catch_form(&arms, &ty));
                fill_ctx_regs(&s[head..])
            } else {
                // Each target: its label, or the jump into its function.
                let to: Vec<(u32, String)> = resume
                    .iter()
                    .map(|&k| match self.labels.get(&k) {
                        Some(l) => (k, format!("b = {l}")),
                        None => (k, format!("{{ {} }}", self.fall_into(k))),
                    })
                    .collect();
                s.push_str(&resume_form(&arms, &ty, &to));
                fill_resume_regs(&s[head..])
            };
            s.truncate(head);
            s.push_str(&body);
        } else {
            if f.blocks.len() == 1 {
                s.push_str("    let b = 0usize;\n    loop {\n        match b {\n");
            } else {
                s.push_str("    let mut b = 0usize;\n    loop {\n        match b {\n");
            }
            for k in &order {
                let label = self.labels[k];
                s.push_str(&self.arm(label));
            }
            s.push_str("            _ => unreachable!(),\n        }\n    }\n}\n\n");
        }
        self.finish(s, head, sum, &ty)
    }

    /// Both the structured and dispatch-loop bodies have the same late
    /// edits. Keep their order here, including the entry tracking shared
    /// by the plain and extended versions of the function.
    fn finish(&mut self, mut s: String, head: usize, sum: Option<&Summary>, ty: &str) -> String {
        self.frame_gone(&mut s, head, sum);
        let e = self.entries(&s[head..], ty);
        s.insert_str(head, &e);
        let doubt = self.name_locals(&mut s, head, e.len());
        self.fold_param_copies(&mut s, head);
        self.name_values(&mut s, head, doubt);
        self.bind_refs(&mut s, head);
        self.sign_values(&mut s, head);
        self.drop_sums(&mut s, head);
        self.arm_values(&mut s, head);
        self.collapse(&mut s, head);
        if !self.holes.keep_temps {
            self.edit_kept(&mut s, head, temps::apply);
        }
        self.edit_kept(&mut s, head, stack_cursor::apply);
        s
    }

    /// Each `if` and `match` whose arms all end writing one name printed
    /// as that write of its value ([`arm_values`]): over every other
    /// pass's text (theirs match `x = v;` lines) but [`Self::collapse`]'s.
    /// `GBAA_ARM_VALUES=off` leaves them, to measure against.
    fn arm_values(&mut self, s: &mut String, head: usize) {
        if std::env::var_os("GBAA_ARM_VALUES").is_some_and(|v| v == "off") {
            return;
        }
        let t = arm_values::apply(&s[head..], &mut self.soft.arm_values);
        s.truncate(head);
        s.push_str(&t);
    }

    /// Whether a store that may reach I/O, a wait or a halt banks sp first
    /// (`bank_sp`): not in a frameless function (native/lift-lent-frameless).
    /// It keeps nothing in memory for a handler to overwrite, and no IRQ
    /// handler that runs there reads the bank: one that does (an IRQ
    /// wrapper's switch to system mode) would make each function where it
    /// may run need sp exactly ([`exact_sp`]), which a frameless one doesn't.
    fn needs_bank(&self) -> bool {
        !self.frameless
    }

    /// Whether nothing of the function's frame is in memory
    /// ([`Frame::in_locals`]; native/lift-frame-gone): its sp arithmetic
    /// isn't printed, so its callees run on its entry sp. Not where it
    /// passes sp on to code needing the guest's exactly ([`exact_sp`]),
    /// in the reset or an IRQ wrapper (their `msr` banks sp), nor with
    /// `--shadow-locals` (the shadow keeps the frame's bytes).
    fn is_frameless(&self) -> bool {
        !self.sp_exact
            && self.psr.is_none()
            && !self.holes.shadow_locals
            && self.frame.is_some_and(|f| f.in_locals(&self.locals))
    }

    /// After the body printed (`s` from `head`, the locals' declarations
    /// first; native/lift-frame-gone): leaves out each word local that is
    /// written and never read (lr's or a callee-saved register's save,
    /// whose restore nothing reads), its declaration too, unless the
    /// frame's bytes may be read for it (`--shadow-locals`, a call that
    /// writes the locals to the frame); and the writes of lr (a call's
    /// return address) where nothing reads it; and counts what the metrics bar:
    /// sp arithmetic printed though no slot escapes, an entry lr returned.
    fn frame_gone(&mut self, s: &mut String, head: usize, sum: Option<&Summary>) {
        let shadowed = self.holes.shadow_locals || self.frame.is_some_and(|f| !f.flush.is_empty());
        // `name = value;`, alone or under a guard, or (a local's) its
        // declaration: the lines of `body` that go with `names`.
        let without = |body: &str, names: &[String]| -> String {
            let gone = |line: &str| {
                let t = line.trim();
                let t = t
                    .strip_prefix("if ")
                    .and_then(|t| t.split_once(" { "))
                    .and_then(|(_, t)| t.strip_suffix(" }"))
                    .unwrap_or(t);
                names.iter().any(|n| {
                    t.strip_prefix(n.as_str())
                        .and_then(|t| t.strip_prefix(" = "))
                        .is_some_and(|v| v.ends_with(';') && !v[..v.len() - 1].contains(';'))
                        || t.strip_prefix("let mut ")
                            .and_then(|t| t.strip_prefix(n.as_str()))
                            .is_some_and(|t| t == ": u32 = 0;")
                })
            };
            body.split_inclusive('\n').filter(|l| !gone(l)).collect()
        };
        // The word locals nothing reads, then lr (its writes before calls)
        // if nothing reads it once its save is gone.
        let mut body = s[head..].to_string();
        let before = body.len();
        let mut locals_gone = 0;
        if !shadowed {
            let unread: Vec<String> = self
                .locals
                .iter()
                .filter(|l| l.word)
                .map(Local::name)
                .filter(|n| !reads_name(&body, n))
                .collect();
            locals_gone = unread.len();
            body = without(&body, &unread);
        }
        if !reads_name(&body, "r14") {
            body = without(&body, &["r14".to_string()]);
        }
        // A value let for a write gone, nothing reads now: a register's (a
        // save, `mov r3, r8; push {r3}`; lr's, `mov lr, r9`) goes; a
        // load's (an `ldm` into locals nothing reads) stays a bus access,
        // as the printer leaves any load nothing reads.
        if body.len() != before {
            let dead: Vec<usize> = unread::unread_at(&body);
            let mut at = 0;
            let mut kept = String::with_capacity(body.len());
            for l in body.split_inclusive('\n') {
                let name = at + l.find("let ").map_or(0, |p| p + 4);
                at += l.len();
                let parts = l
                    .trim()
                    .strip_prefix("let ")
                    .and_then(|t| t.split_once(": u32 = "))
                    .and_then(|(v, e)| Some((v, e.strip_suffix(';')?)))
                    .filter(|(v, _)| plain_value(v) && dead.binary_search(&name).is_ok());
                let Some((_, e)) = parts else {
                    kept.push_str(l);
                    continue;
                };
                let reg = e
                    .strip_prefix('r')
                    .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
                let load = ["ld8(", "ld16(", "ld32("].iter().any(|f| e.starts_with(f));
                if load {
                    let ind = &l[..l.len() - l.trim_start().len()];
                    writeln!(kept, "{ind}{e};").unwrap();
                } else if !reg {
                    kept.push_str(l);
                }
            }
            body = kept;
        }
        s.truncate(head);
        s.push_str(&body);
        self.soft.locals_unread += locals_gone;
        self.soft.local_slots -= locals_gone;
        if locals_gone > 0 && locals_gone == self.locals.len() {
            self.soft.local_fns -= 1;
        }
        let body = &s[head..];
        let arith = body.lines().any(|l| l.contains("r13 = r13."));
        if self.frameless {
            self.soft.frameless += 1;
            self.soft.frameless_pass_sp += usize::from(reads_name(body, "r13"));
        } else if self.frame.is_some_and(|f| !f.lost && f.escaping() == 0) && arith {
            // Writing its locals to the frame for a callee ([`Frame::flush`])
            // is a reason too: the callee runs on that sp.
            if self.sp_exact || self.frame.is_some_and(|f| !f.flush.is_empty()) {
                self.soft.sp_arith_exact += 1;
            } else {
                self.soft.sp_arith_unescaped += 1;
            }
        }
        let lr = sum.filter(|s| s.returns).map_or(0, |s| s.lr_left);
        if lr & self.returned() != 0 {
            self.soft.lr_returned.push(self.f.entry);
        }
    }

    /// The `let vN` values of the function's text from `head` named for
    /// what they hold ([`value_names`]): last, over every other pass's
    /// text.
    fn name_values(&mut self, s: &mut String, head: usize, doubt: BTreeSet<u8>) {
        if self.holes.no_let_names {
            return;
        }
        let map = self.holes.dwarf.as_deref().or(self.holes.text.as_deref());
        // Where a call returns: its r0-r3 and r12 are the callee's.
        let returns = self
            .f
            .blocks
            .values()
            .flat_map(|gb| exits(self.ctx, gb))
            .filter_map(|x| match x.plan {
                Plan::Call { ret, .. }
                | Plan::CallVia { ret, .. }
                | Plan::Dynamic { ret: Some(ret), .. }
                | Plan::Swi { next: ret } => Some(ret & !1),
                _ => None,
            })
            .collect();
        let ctx = value_names::Ctx {
            map,
            values: self.holes.values.as_deref(),
            entry: self.f.entry,
            returns,
            doubt,
        };
        let (text, n) = value_names::name(&s[head..], &ctx);
        if n > 0 {
            s.replace_range(head.., &text);
            self.soft.lets_named += n;
        }
    }

    /// The names the function's C declares only as integers (its DWARF
    /// locals'), as the lift prints them ([`ref_binds::bind_in`]).
    fn c_ints(&self) -> BTreeSet<String> {
        let Some(map) = self.holes.dwarf.as_deref().or(self.holes.text.as_deref()) else {
            return BTreeSet::new();
        };
        let Some(locals) = map.locals.get(&self.f.entry) else {
            return BTreeSet::new();
        };
        let (mut ints, mut other) = (BTreeSet::new(), BTreeSet::new());
        for l in locals {
            let Some(id) = map.lift_local_ident(&l.name) else {
                continue;
            };
            match l.ty.as_deref().is_some_and(ref_binds::c_integer) {
                true => ints.insert(id),
                false => other.insert(id),
            };
        }
        ints.retain(|n| !other.contains(n));
        ints
    }

    /// The function's pointer variables declared as the `Ref<T>` their
    /// accesses make of them ([`ref_binds`]): last, after the names.
    fn bind_refs(&mut self, s: &mut String, head: usize) {
        if self.holes.no_ref_binds {
            return;
        }
        // Its entries as printed stay ([`one_entry`] finds them so), but
        // for the end its two copies share (`no_x` and `keep_x`: the
        // register locals' `let`, which a register local typed changes):
        // a parameter's binding goes after them.
        let k = self.f.entry;
        let all = self.soft.entries.get(&k).map(Entries::all);
        let at = all
            .as_ref()
            .and_then(|e| s[head..].find(e.as_str()).map(|i| (i, i + e.len())));
        let after = at.map_or(0, |a| a.1);
        let shared = self.soft.entries.get(&k).map_or(0, |e| {
            let (a, b) = (e.keep_x.as_bytes(), e.no_x.as_bytes());
            a.iter()
                .rev()
                .zip(b.iter().rev())
                .take_while(|(x, y)| x == y)
                .count()
        });
        let keep = at.map(|(a, b)| {
            let mid = b - shared.min(b - a);
            ref_binds::Keep {
                frozen: (a, mid),
                track: (mid, b),
            }
        });
        let ints = self.c_ints();
        let types = self.holes.fields.as_deref().map(|m| &m.types);
        let size = |t: &str| types?.printed_size(t);
        let (text, n, moved) = ref_binds::bind_in(&s[head..], after, keep, &ints, &size);
        if n == ref_binds::Bound::default() {
            return;
        }
        // The entries as they are now: each copy's own start, then the
        // common end as bound.
        let mut new_all = all.clone();
        if let (Some(e), Some(keep), Some((a, b))) = (self.soft.entries.get_mut(&k), keep, moved) {
            let end = &text[a..b];
            let old = keep.track.1 - keep.track.0;
            let mut ne = Entries {
                adapter: e.adapter.clone(),
                keep_x: format!("{}{end}", &e.keep_x[..e.keep_x.len() - old]),
                no_x: format!("{}{end}", &e.no_x[..e.no_x.len() - old]),
                taker: e.taker,
            };
            if !text.contains(&ne.all()) {
                return;
            }
            new_all = Some(ne.all());
            std::mem::swap(e, &mut ne);
        }
        let kept = new_all.is_none_or(|e| at.is_none() || text.contains(&e));
        if kept {
            s.replace_range(head.., &text);
            self.soft.refs_bound_named += n.named;
            self.soft.refs_bound_proven += n.proven;
        }
    }

    /// The function's values that save casts as `i32` declared so
    /// ([`signed`]): last, after the `Ref` bindings. Of the entries' text
    /// (both copies, [`Entries`]) only the end they share may change (the
    /// register locals' tuple, as [`Self::bind_refs`] keeps it), and the
    /// marks of signed loads, which every text loses here
    /// ([`signed::unmark`]).
    fn sign_values(&mut self, s: &mut String, head: usize) {
        let k = self.f.entry;
        let (keep, shared) = self.entries_keep(&s[head..]);
        // A mark in the shared end: the entries stay as they are.
        let keep =
            keep.map(
                |kp| match s[head + kp.track.0..head + kp.track.1].contains(signed::MARK) {
                    true => ref_binds::Keep {
                        frozen: (kp.frozen.0, kp.track.1),
                        track: (kp.track.1, kp.track.1),
                    },
                    false => kp,
                },
            );
        let signed = signed::sign_in(&s[head..], keep);
        // Its marked loads are plain ones wherever this pass leaves them.
        if s[head..].contains(signed::MARK) {
            let plain = signed::unmark(&s[head..]);
            s.replace_range(head.., &plain);
            if let Some(e) = self.soft.entries.get_mut(&k) {
                for t in [&mut e.adapter, &mut e.keep_x, &mut e.no_x] {
                    *t = signed::unmark(t);
                }
            }
        }
        let Some((text, n, track)) = signed else {
            return;
        };
        if n == 0 {
            return;
        }
        // The entries as they are now: each copy's own start, then the
        // common end as signed.
        let mut new_all = None;
        if let (Some(e), Some(kp), Some((a, b))) = (self.soft.entries.get(&k), keep, track) {
            let old = (kp.track.1 - kp.track.0).min(shared);
            let end = &text[a..b];
            let ne = Entries {
                adapter: e.adapter.clone(),
                keep_x: format!("{}{end}", &e.keep_x[..e.keep_x.len() - old]),
                no_x: format!("{}{end}", &e.no_x[..e.no_x.len() - old]),
                taker: e.taker,
            };
            if !text.contains(&ne.all()) {
                return;
            }
            new_all = Some(ne);
        }
        let kept = match &new_all {
            Some(_) => true,
            None => self.soft.entries.get(&k).is_none_or(|e| {
                let all = e.all();
                !s[head..].contains(&all) || text.contains(&all)
            }),
        };
        if kept {
            if let (Some(ne), Some(e)) = (new_all, self.soft.entries.get_mut(&k)) {
                *e = ne;
            }
            s.replace_range(head.., &text);
            self.soft.lets_signed += n;
        }
    }

    /// Where the function's entries are in `text` (one function's printed
    /// text, [`Entries::all`]): their bytes but the end the two copies
    /// share frozen, that end tracked; and the shared end's length.
    fn entries_keep(&self, text: &str) -> (Option<ref_binds::Keep>, usize) {
        let k = self.f.entry;
        let all = self.soft.entries.get(&k).map(Entries::all);
        let at = all
            .as_ref()
            .and_then(|e| text.find(e.as_str()).map(|i| (i, i + e.len())));
        let shared = self.soft.entries.get(&k).map_or(0, |e| {
            let (a, b) = (e.keep_x.as_bytes(), e.no_x.as_bytes());
            a.iter()
                .rev()
                .zip(b.iter().rev())
                .take_while(|(x, y)| x == y)
                .count()
        });
        let keep = at.map(|(a, b)| {
            let mid = b - shared.min(b - a);
            ref_binds::Keep {
                frozen: (a, mid),
                track: (mid, b),
            }
        });
        (keep, shared)
    }

    /// The function's `let`s of a pure sum nothing reads left out
    /// ([`unread::drop_unread`]; readable/lift-unread-addr-sums): a
    /// typed access took the read its `p.addr() + k` was for; and its
    /// locals nothing reads, only written pure values
    /// (readable/lift-unread-entry-copies: an entry's register a body
    /// copies a borrowed pointer's address into). Last, as the names and
    /// `Ref` bindings make those sums. Of the entries' text (both copies,
    /// [`Entries`]) only the end they share changes, as
    /// [`Self::sign_values`] keeps it. `GBAA_UNREAD_COPIES=off` leaves
    /// the locals, to measure against.
    fn drop_sums(&mut self, s: &mut String, head: usize) {
        let copies = std::env::var_os("GBAA_UNREAD_COPIES").is_none_or(|v| v != "off");
        self.edit_kept(s, head, |t, frozen| {
            let (text, n, end) = unread::drop_unread(t, frozen, copies);
            (n > 0).then_some((text, end))
        });
    }

    /// The function's declarations moved to their first write and its
    /// copies folded into what they copy ([`collapse`];
    /// readable/collapse-assign): last, over every other pass's text, as
    /// [`Self::arm_values`] makes writes of a whole `if`. Of the entries
    /// only the end they share changes, as [`Self::drop_sums`] keeps it.
    /// `GBAA_COLLAPSE=off` leaves them, to measure against.
    fn collapse(&mut self, s: &mut String, head: usize) {
        if std::env::var_os("GBAA_COLLAPSE").is_some_and(|v| v == "off") {
            return;
        }
        let mut n = collapse::Count::default();
        let replaced = self.edit_kept(s, head, |t, frozen| {
            let (text, c, end) = collapse::apply(t, frozen);
            n = c;
            (c != collapse::Count::default()).then_some((text, end))
        });
        // Counted only when the text reached the lift.
        if replaced {
            self.soft.collapse.decls += n.decls;
            self.soft.collapse.copies += n.copies;
        }
    }

    /// The function's text from `head` as `edit` gives it (`None`: as it
    /// is), the entries' text but the end both copies share
    /// ([`Entries`]) frozen and that end tracked: the new text and where
    /// the end is now. Kept only where the entries still read as they did;
    /// true when it was (the text replaced).
    fn edit_kept(
        &mut self,
        s: &mut String,
        head: usize,
        edit: impl FnOnce(&str, Option<unread::Frozen>) -> Option<(String, Option<usize>)>,
    ) -> bool {
        let k = self.f.entry;
        let (keep, shared) = self.entries_keep(&s[head..]);
        let frozen = keep.map(|kp| unread::Frozen {
            frozen: kp.frozen,
            end: kp.track.1,
        });
        let Some((text, end)) = edit(&s[head..], frozen) else {
            return false;
        };
        // The entries as they are now: each copy's own start, then the
        // common end as left.
        let mut new_e = None;
        if let (Some(e), Some(kp), Some(end)) = (self.soft.entries.get(&k), keep, end) {
            let old = (kp.track.1 - kp.track.0).min(shared);
            let tail = &text[kp.track.0..end];
            let ne = Entries {
                adapter: e.adapter.clone(),
                keep_x: format!("{}{tail}", &e.keep_x[..e.keep_x.len() - old]),
                no_x: format!("{}{tail}", &e.no_x[..e.no_x.len() - old]),
                taker: e.taker,
            };
            if !text.contains(&ne.all()) {
                return false;
            }
            new_e = Some(ne);
        }
        let kept = new_e.is_some()
            || self.soft.entries.get(&k).is_none_or(|e| {
                let all = e.all();
                !s[head..].contains(&all) || text.contains(&all)
            });
        if kept {
            if let (Some(ne), Some(e)) = (new_e, self.soft.entries.get_mut(&k)) {
                *e = ne;
            }
            s.replace_range(head.., &text);
        }
        kept
    }

    /// The function's register locals and parameters by their DWARF
    /// names, where liveness agrees, else a comment where each variable's
    /// range starts ([`local_names`]): over `s` from `head`, whose
    /// entries (`e_len` bytes, the adapter's first, which keeps its
    /// registers) the printer keeps too ([`Entries`]). Gives the
    /// registers whose reads may hold another value than their DWARF
    /// variable's ([`local_names::Split::doubt`]).
    fn name_locals(&mut self, s: &mut String, head: usize, e_len: usize) -> BTreeSet<u8> {
        let Some(names) = self.holes.dwarf.clone() else {
            return BTreeSet::new();
        };
        let k = self.f.entry;
        let Some(e) = self.soft.entries.get(&k) else {
            return BTreeSet::new();
        };
        let start = head + e.adapter.len();
        if !s[head..].starts_with(&e.adapter) {
            return BTreeSet::new();
        }
        let mut words = local_names::words_of(&s[start..]);
        words.extend(local_names::words_of(&e.no_x));
        let facts = local_names::Facts {
            f: self.f,
            dead: &self.dead,
            local: &self.local,
            live_in: &self.live_in,
        };
        // A register's webs apart where that names them
        // ([`reg_split`], [`local_names::split`]; readable/register-split).
        let split = if self.holes.no_reg_split {
            local_names::Split::default()
        } else {
            let body_at = head + e_len;
            let entry_words = rust_words(&e.no_x);
            let cands: Vec<String> = (0..13)
                .map(|r| format!("r{r}"))
                .filter(|r| entry_words.contains(r.as_str()))
                .collect();
            reg_split::webs(&s[body_at..], &cands)
                .map(|ws| local_names::split(&names, &facts, &ws, &s[body_at..], &words))
                .unwrap_or_default()
        };
        let mut e_len = e_len;
        if !split.regs.is_empty() {
            let body_at = head + e_len;
            let body = reg_split::apply(&s[body_at..], split.edits.clone());
            let decls: String = split
                .decls
                .iter()
                .map(|n| format!("    let mut {n}: u32 = 0;\n"))
                .collect();
            s.truncate(body_at);
            s.push_str(&decls);
            s.push_str(&body);
            let entries = local_names::rename(&s[start..body_at], &split.entry_renames);
            s.replace_range(start..body_at, &entries);
            e_len = start + entries.len() - head;
            if let Some(e) = self.soft.entries.get_mut(&k) {
                e.keep_x = local_names::rename(&e.keep_x, &split.entry_renames);
                e.no_x = local_names::rename(&e.no_x, &split.entry_renames);
            }
            self.soft.locals_named += split.named;
            self.soft.regs_split += split.regs.len();
            self.soft.reg_webs_added += split.added;
            self.soft.reg_webs_typed += split.typed;
        }
        let Some(e) = self.soft.entries.get(&k) else {
            return split.doubt;
        };
        if !split.regs.is_empty() {
            words = local_names::words_of(&s[start..]);
            words.extend(local_names::words_of(&e.no_x));
        }
        let written = written_words(&s[head + e_len..]);
        let mut n = local_names::plan(&names, &facts, &words, &written, &split.regs);
        // Its frame locals by their variables' names too
        // (readable/stack-slot-locals).
        if let Some(base) = self
            .f
            .blocks
            .get(&k)
            .and_then(|b| crate::dwarf::prologue_sp(&b.block.insts))
        {
            // A local of bytes: not a word, nor a lent object of a type.
            let ls: Vec<(String, i32, i32, bool)> = self
                .locals
                .iter()
                .map(|l| {
                    let bytes = !l.word && self.typed_local(l).is_none();
                    (l.name(), l.lo, l.lo + l.len as i32, bytes)
                })
                .collect();
            let taken: BTreeSet<String> = n.renames.values().cloned().collect();
            let fr = local_names::frame_names(&names, k, base, &ls, &words, &taken);
            n.named += fr.len();
            n.renames.extend(fr);
        }
        if n.renames.is_empty() && n.notes.is_empty() {
            return split.doubt;
        }
        // A `for` variable's first value, kept beside it
        // ([`FnPrinter::first_lets`]), takes its name too.
        let mut renames = n.renames.clone();
        for (r, name) in &n.renames {
            if r.strip_prefix('r').is_some_and(|d| d.parse::<u8>().is_ok()) {
                renames.insert(format!("{r}_first"), format!("{name}_first"));
            }
        }
        let renamed = local_names::rename(&s[start..], &renames);
        let (text, noted) = local_names::insert_notes(&renamed, &n.notes);
        s.replace_range(start.., &text);
        if let Some(e) = self.soft.entries.get_mut(&k) {
            e.keep_x = local_names::rename(&e.keep_x, &n.renames);
            e.no_x = local_names::rename(&e.no_x, &n.renames);
        }
        self.soft.locals_named += n.named;
        self.soft.locals_noted += noted;
        split.doubt
    }

    /// A parameter its body only copies into the prototype's name for it
    /// takes that name ([`param_copies`]; readable/c-params): over `s`
    /// from `head` and the entries' copies alike ([`Entries`]).
    /// On by default since both games' lifts built and routed with it
    /// (readable/c-params-on); `GBAA_PARAM_COPIES=off` leaves it out (an A/B).
    fn fold_param_copies(&mut self, s: &mut String, head: usize) {
        if std::env::var_os("GBAA_PARAM_COPIES").is_some_and(|v| v == "off") {
            return;
        }
        let Some(names) = self.holes.dwarf.clone() else {
            return;
        };
        let k = self.f.entry;
        let Some(e) = self.soft.entries.get(&k) else {
            return;
        };
        let start = head + e.adapter.len();
        if !s[head..].starts_with(&e.all()) {
            return;
        }
        // A name Rust can't take (`type`) or the printer's own stays rN.
        let protos =
            local_names::proto_names(&names, k).map(|n| n.filter(|id| param_copies::takes(id)));
        let folds = param_copies::plan(&s[start..], &protos);
        let signed = local_names::proto_signed(&names, k);
        let folds = param_copies::keep_signs(&s[start..], folds, &signed, |t| {
            signed::sign_in(t, None).map_or_else(|| casts::count(t), |s| casts::count(&s.0))
        });
        if folds.is_empty() {
            return;
        }
        let keep_x = param_copies::apply(&e.keep_x, &folds, false);
        let no_x = param_copies::apply(&e.no_x, &folds, false);
        let text = param_copies::apply(&s[start..], &folds, true);
        if !text.starts_with(&keep_x) {
            return;
        }
        s.replace_range(start.., &text);
        if let Some(e) = self.soft.entries.get_mut(&k) {
            e.keep_x = keep_x;
            e.no_x = no_x;
        }
        self.soft.params_folded += folds.len();
    }

    /// The function's entries and the start of its body
    /// (native/lift-register-locals), given the `body` printed. Of the
    /// registers and flags `body` names, each it reads as it came (live at
    /// the entry block's start, [`FnPrinter::dead_writes`]) is taken, the
    /// rest declared (zero or false: nothing reads that before writing
    /// it). sp is always taken: the printed code passes it by name (calls,
    /// `bank_sp`), which liveness doesn't see. A `mut` only for a register
    /// the body writes.
    ///
    /// Where all it takes is sp, its parameters (r0-r3 of a four-register
    /// function's array), an entry lr proven [`RET`] ([`lr_entries`]) and
    /// r4-r11 its summary shows reach no use (saved and restored for a
    /// caller that keeps its own), the body goes in the plain entry, `f_`, those its arguments by name,
    /// and the extended entry, `x_`, calls it with its `Regs`' values.
    /// Otherwise `f_` calls `x_` with [`Regs::call`]'s, and `x_` holds the
    /// body. A function that takes r4-r11 ([`taking`]) has a plain entry
    /// that panics: the plain one would zero them.
    ///
    /// A shaped function's plain entry takes its parameters and gives
    /// its results; its adapter, `a_<key>`, is the four-register form
    /// `call_fn` takes it by (`FNS`), and gives back the registers that
    /// aren't results as they came.
    fn entries(&mut self, body: &str, ty: &str) -> String {
        let k = self.f.entry;
        let words = rust_words(body);
        let live = self
            .live_in
            .get(&self.f.entry)
            .copied()
            .unwrap_or(live::ALL);
        let written = written_words(body);
        // (register number or 15 + flag index, `mut `, name)
        let (mut taken, mut zeros) = (Vec::new(), Vec::new());
        let regs = (0..15).map(|r| (r, format!("r{r}"), live::reg(r), "0u32"));
        let flags = Flag::ALL.into_iter().map(|fl| {
            (
                15 + fl.index(),
                flag(fl).to_string(),
                live::flag(fl),
                "false",
            )
        });
        // A four-register function gives back as passed each of r0-r3
        // holding only its entry lr on every return ([`FnPrinter::ret`]):
        // taken, and kept as it came in `e<n>`.
        let kept = if self.me.is_none() { self.lr_left() } else { 0 };
        let keep_lines: String = (0..4)
            .filter(|r| kept & 1 << r != 0)
            .map(|r| format!("    let e{r}: u32 = r{r};\n"))
            .collect();
        for (i, name, bit, zero) in regs.chain(flags) {
            let keep = i < 4 && kept & 1 << i != 0;
            if !words.contains(name.as_str()) && !keep {
                continue;
            }
            let m = if written.contains(&name) { "mut " } else { "" };
            // Live as liveness has it, and read in the text: a stack local
            // written and never read is left out after liveness ran
            // ([`FnPrinter::frame_gone`]), and with it a save's read.
            if (live & bit != 0 && reads_name(body, &name)) || name == "r13" || keep {
                self.soft.unpacked += 1;
                taken.push((i, m, name));
            } else {
                zeros.push((format!("{m}{name}"), zero.to_string()));
            }
        }
        // The check of that, on the text alone: a register taken that the
        // printed code never reads (one kept as `e<n>` is read there).
        self.soft.unpacked_unread += taken_unread(
            body,
            taken
                .iter()
                .filter(|t| !(t.0 < 4 && kept & 1 << t.0 != 0))
                .map(|t| t.2.as_str()),
        );
        let let_line = |names: Vec<String>, from: Vec<String>| match &names[..] {
            [] => String::new(),
            [n] => format!("    let {n} = {};\n", from[0]),
            ns => format!("    let ({}) = ({});\n", ns.join(", "), from.join(", ")),
        };
        let taker = self.me.is_none() && self.passed(k) != 0;
        if self.gives(k) != 0 {
            self.soft.givers.push((k, self.gives(k)));
        }
        let params: u8 = self.me.map_or(0xf, |sh| sh.params);
        // r4-r11 as they came reach no use (a save, its restore unread:
        // callers keep their own) and come back in no result it gives
        // (agbcc's `pop {r3}; mov r8, r3` leaves the entry r8 in r3, which
        // a shaped function doesn't return unless r3 is a result): `x_`'s
        // and `Regs::call`'s zeroes alike.
        let returned = self.me.map_or(0xf, |sh| sh.results);
        let unused_high = unused_high(self.sums.get(k), returned);
        let in_f = !taker
            && taken.iter().all(|&(i, _, _)| {
                i == 13
                    || (i < 4 && params & 1 << i != 0)
                    // One a shaped function's liveness keeps live past its
                    // parameters (a read past a hole the prototype
                    // settles): 0, as `Regs::call` gives it.
                    || (i < 4 && self.me.is_some())
                    || (i == 14 && self.lr_ret)
                    || ((4..12).contains(&i) && unused_high)
            });
        // Each entry is kept apart ([`Entries`]): [`one_entry`] keeps
        // those the program calls once every function is printed.
        let mut e = Entries::default();
        // Its borrowed parameters (native/lift-lent-print): `pN: Lent<'_>`,
        // and rN, where the body reads it as it came, the `Lent`'s guest
        // address (with `--shadow-locals`; else `Lent::NOWHERE`, which a
        // null check finds nonzero): what it computes from
        // that reaches only the `Lent`'s accesses and passes, which print
        // over it.
        let borrowed = self.lends.borrowed.get(&k).copied().unwrap_or(0);
        // Its stack parameters (readable/lift-stack-args): `, saN: u32`
        // each, and an entry by registers or by `a_` loads them from the
        // frame's bytes there.
        let stack = self.my_stack_params().to_vec();
        let stack_sig: String = stack
            .iter()
            .map(|&(lo, _)| format!(", {}: u32", stack_param_name(lo)))
            .collect();
        let (x_lets, x_args) = stack_loads(&stack, "s.r[13]");
        let (a_lets, a_args) = stack_loads(&stack, "sp");
        let lent_lets: String = taken
            .iter()
            .filter(|&&(i, _, _)| i < 4 && borrowed & 1 << i != 0)
            .map(|&(i, m, ref name)| format!("    let {m}{name}: u32 = p{i}.addr();\n"))
            .collect();
        if !in_f && !stack_sig.is_empty() {
            self.hole(
                k & !1,
                HoleKind::Summary,
                "a function taking its stack arguments as parameters (readable/lift-stack-args) whose body needs its extended entry (its lr, r4-r11, r12 or flags as they came): its frame::stack_params check missed what FnPrinter::entries found",
            );
        }
        if in_f {
            self.soft.body_in_plain += 1;
            // Its arguments by name; `_` for one the body doesn't take.
            let arg = |r: usize| {
                taken
                    .iter()
                    .find(|&&(i, _, _)| i == r)
                    .map_or("_".to_string(), |(_, m, name)| format!("{m}{name}"))
            };
            let sig = match self.me {
                None => format!(
                    "{}: u32, [{}]: [u32; 4]",
                    arg(13),
                    (0..4).map(arg).collect::<Vec<_>>().join(", ")
                ),
                Some(sh) => {
                    std::iter::once(13)
                        .chain(shape::regs(sh.params))
                        .map(|r| match r < 4 && borrowed & 1 << r != 0 {
                            true => format!("p{r}: {}", self.lent_param_ty(r as u8)),
                            false => format!("{}: u32", arg(r)),
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                        + &stack_sig
                }
            };
            let call = match self.me {
                None => "s.r[13], [s.r[0], s.r[1], s.r[2], s.r[3]]".to_string(),
                Some(sh) => {
                    std::iter::once(13)
                        .chain(shape::regs(sh.params))
                        .map(|r| format!("s.r[{r}]"))
                        .collect::<Vec<_>>()
                        .join(", ")
                        + &x_args
                }
            };
            if let Some(sh) = self.me {
                e.adapter = format!(
                    "pub fn a_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ let [mut r0, mut r1, mut r2, mut r3] = a; {a_lets}{}f_{k:08x}(g, sp{}{a_args})?; Ok([r0, r1, r2, r3]) }}\n",
                    lhs(sh.results),
                    args(sh.params),
                );
            }
            // The entry lr, proven `RET`, r0-r3 past its parameters and
            // r4-r11 (unused, as `Regs::call` gives them), then what it
            // declares.
            let (mut names, mut from): (Vec<String>, Vec<String>) = taken
                .iter()
                .filter(|&&(i, _, _)| {
                    (4..15).contains(&i) && i != 13 || i < 4 && params & 1 << i == 0
                })
                .map(|&(i, m, ref name)| {
                    let v = if i == 14 { "RET" } else { "0u32" };
                    (format!("{m}{name}"), v.to_string())
                })
                .unzip();
            for (n, z) in zeros {
                names.push(n);
                from.push(z);
            }
            e.no_x = format!(
                "pub fn f_{k:08x}(g: &mut Game, {sig}) -> Result<{ty}, Exit> {{\n{}",
                let_line(names, from) + &keep_lines + &lent_lets
            );
            // Registers can't hold a host local: nothing enters a borrower
            // by them ([`frame::lend`]), but a named one keeps `x_`.
            e.keep_x = if borrowed != 0 {
                format!(
                    "pub fn x_{k:08x}(g: &mut Game, s: Regs) -> Result<{ty}, Exit> {{ let _ = (g, s); panic!(\"0x{k:08x} borrows a host local: no entry by registers\") }}\n{}",
                    e.no_x
                )
            } else {
                format!(
                    "pub fn x_{k:08x}(g: &mut Game, s: Regs) -> Result<{ty}, Exit> {{ {x_lets}f_{k:08x}(g, {call}) }}\n{}",
                    e.no_x
                )
            };
            let all = e.all();
            self.soft.entries.insert(k, e);
            return all;
        }
        if !taker {
            self.soft.regs_call += 1;
        }
        // The plain entry: a call into `x_`, or where `x_` isn't needed,
        // the body's head with `Regs::call`'s registers in `s`.
        let (plain, head) = match self.me {
            None if taker => {
                let m = self.passed(k);
                self.soft.takers.push((k, m));
                let regs: Vec<String> = (4..12)
                    .filter(|r| m & 1 << (r - 4) != 0)
                    .map(|r| format!("r{r}"))
                    .collect();
                e.taker = true;
                (
                    format!(
                        "pub fn f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ let _ = (g, sp, a); panic!(\"0x{k:08x} takes {} from its caller, and this call (through a pointer the holes file's takes doesn't name, or a stand-in's) passes none\") }}\n",
                        regs.join(", ")
                    ),
                    String::new(),
                )
            }
            None => (
                format!(
                    "pub fn f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ x_{k:08x}(g, Regs::call(sp, a)) }}\n"
                ),
                format!(
                    "pub fn f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{\n    let s = Regs::call(sp, a);\n"
                ),
            ),
            Some(sh) => {
                let ps: String = shape::regs(sh.params)
                    .map(|r| match r < 4 && borrowed & 1 << r != 0 {
                        true => format!(", p{r}: {}", self.lent_param_ty(r as u8)),
                        false => format!(", a{r}: u32"),
                    })
                    .chain(std::iter::once(stack_sig.clone()))
                    .collect();
                let a: Vec<String> = (0..4)
                    .map(|r| {
                        if borrowed & 1 << r != 0 {
                            format!("p{r}.addr()")
                        } else if sh.params & 1 << r != 0 {
                            format!("a{r}")
                        } else {
                            "0".into()
                        }
                    })
                    .collect();
                let call_regs = format!("[{}]", a.join(", "));
                e.adapter = format!(
                    "pub fn a_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ let [mut r0, mut r1, mut r2, mut r3] = a; {a_lets}{}f_{k:08x}(g, sp{}{a_args})?; Ok([r0, r1, r2, r3]) }}\n",
                    lhs(sh.results),
                    args(sh.params),
                );
                (
                    format!(
                        "pub fn f_{k:08x}(g: &mut Game, sp: u32{ps}) -> Result<{ty}, Exit> {{ x_{k:08x}(g, Regs::call(sp, {call_regs})) }}\n"
                    ),
                    format!(
                        "pub fn f_{k:08x}(g: &mut Game, sp: u32{ps}) -> Result<{ty}, Exit> {{\n    let s = Regs::call(sp, {call_regs});\n"
                    ),
                )
            }
        };
        // One line: `let (mut r0, r13, mut r1) = (s.r[0], s.r[13], 0u32);`.
        let (mut names, mut from): (Vec<String>, Vec<String>) = taken
            .iter()
            .map(|&(i, m, ref name)| {
                let src = if i < 15 {
                    format!("s.r[{i}]")
                } else {
                    format!("s.f[{}]", i - 15)
                };
                (format!("{m}{name}"), src)
            })
            .unzip();
        for (n, z) in zeros {
            names.push(n);
            from.push(z);
        }
        let lets = let_line(names, from) + &keep_lines;
        e.keep_x = format!(
            "{plain}pub fn x_{k:08x}(g: &mut Game, s: Regs) -> Result<{ty}, Exit> {{\n{lets}"
        );
        e.no_x = if e.taker {
            e.keep_x.clone()
        } else {
            format!("{head}{lets}")
        };
        let all = e.all();
        self.soft.entries.insert(k, e);
        all
    }

    /// Block `label`'s code as an arm of a `match b`. The block's guest
    /// address is kept for a stop to name (`pc`, `runtime::guest_pc`), on
    /// the arm's own line.
    fn arm(&mut self, label: usize) -> String {
        let k = self.key_of(label);
        format!(
            "            {label} => {{ pc({k:#010x});\n{}            }}\n",
            self.block_at(k)
        )
    }

    fn key_of(&self, label: usize) -> u32 {
        *self
            .labels
            .iter()
            .find(|&(_, &l)| l == label)
            .expect("a label of the function's")
            .0
    }

    /// Block `k`'s code.
    fn block_at(&mut self, k: u32) -> String {
        self.printing(k);
        let gb = &self.f.blocks[&k];
        let xs = exits(self.ctx, gb);
        self.cur = k;
        self.block(&gb.block.insts, &xs, gb.block.thumb)
    }

    /// Block `k`'s code printing: counted if it printed already.
    fn printing(&mut self, k: u32) {
        if !self.printed.insert(k) {
            self.soft.blocks_printed_again += 1;
        }
    }

    /// Where the exit at inst `i` of block `b` (an index into `keys`)
    /// goes on in the function, for [`fields::flow`] and
    /// [`proven_types::flow`]: a call at its return site, with its callee.
    fn flow_succs(
        &self,
        keys: &[u32],
        index: &BTreeMap<u32, usize>,
        xs: &[Vec<ExitInfo>],
        b: usize,
        i: usize,
    ) -> Vec<(usize, fields::After)> {
        let Some(x) = xs[b].iter().find(|x| x.index == i) else {
            return Vec::new();
        };
        let to = |k: u32, after| index.get(&k).map(|&s| (s, after)).into_iter().collect();
        match x.plan {
            Plan::Static(k) | Plan::Rekey(k) => to(k, fields::After::Jump),
            Plan::Call { target, ret } => to(ret, fields::After::Call(Some(target))),
            Plan::CallVia { ret, .. }
            | Plan::Dynamic { ret: Some(ret), .. }
            | Plan::Swi { next: ret } => to(ret, fields::After::Call(None)),
            Plan::Dynamic {
                ret: None, target, ..
            } => {
                let thumb = self.f.blocks[&keys[b]].block.thumb;
                dyn_targets(self.ctx, self.holes, x.at, thumb, target)
                    .map(|ts| {
                        ts.into_iter()
                            .filter_map(|t| Some((*index.get(&t)?, fields::After::Jump)))
                            .collect()
                    })
                    .unwrap_or_default()
            }
            Plan::Undefined { .. } | Plan::Unwind => Vec::new(),
        }
    }

    /// The frame's word slot the access at inst `i` of block `b` is of.
    fn flow_slot(&self, keys: &[u32], b: usize, i: usize) -> Option<i32> {
        let (l, d, n) = self.frame?.local_at(&self.locals, keys[b], i)?;
        (l.word && d == 0 && n == 4).then_some(l.lo)
    }

    /// What this function does with its parameters, with no names file's
    /// type ([`proven_types`]; unit `native/lift-proven-pointer-types`):
    /// kept for the whole program's score, where the names files give
    /// one to score against.
    fn proven_facts(&mut self) {
        if self.holes.types.is_none() {
            return;
        }
        let mut keys: Vec<u32> = vec![self.f.entry];
        keys.extend(self.f.blocks.keys().copied().filter(|&k| k != self.f.entry));
        let index: BTreeMap<u32, usize> = keys.iter().enumerate().map(|(i, &k)| (k, i)).collect();
        let xs: Vec<Vec<ExitInfo>> = keys
            .iter()
            .map(|k| exits(self.ctx, &self.f.blocks[k]))
            .collect();
        let insts: Vec<&[Inst]> = keys
            .iter()
            .map(|k| &self.f.blocks[k].block.insts[..])
            .collect();
        let facts = proven_types::flow(
            &insts,
            |b, i| self.flow_succs(&keys, &index, &xs, b, i),
            |b, i| self.flow_slot(&keys, b, i),
        );
        self.soft.proven.insert(self.f.entry, facts);
    }

    /// The accesses of this function whose address the names files type
    /// ([`fields::flow`]; unit `native/lift-typed-access`), by block and
    /// inst. An exit goes on where [`FnPrinter::dead_writes`] has it: a
    /// call at its return site, with the callee's r0. Then those of them
    /// that index an element ([`fields::Indexed`]).
    #[allow(clippy::type_complexity)]
    fn field_types(
        &self,
    ) -> (
        BTreeMap<(u32, usize), fields::At>,
        BTreeMap<(u32, usize), fields::Indexed>,
        BTreeMap<(u32, usize), fields::Indexed>,
        BTreeMap<(u32, usize), fields::Indexed>,
    ) {
        let Some(maps) = self.holes.fields.as_deref() else {
            return Default::default();
        };
        let mut keys: Vec<u32> = vec![self.f.entry];
        keys.extend(self.f.blocks.keys().copied().filter(|&k| k != self.f.entry));
        let index: BTreeMap<u32, usize> = keys.iter().enumerate().map(|(i, &k)| (k, i)).collect();
        let xs: Vec<Vec<ExitInfo>> = keys
            .iter()
            .map(|k| exits(self.ctx, &self.f.blocks[k]))
            .collect();
        let insts: Vec<&[Inst]> = keys
            .iter()
            .map(|k| &self.f.blocks[k].block.insts[..])
            .collect();
        // The pointers stepped beside a `for`'s variable
        // ([`FnPrinter::ptr_cands`]).
        let mut steps = fields::Steps::default();
        for c in &self.ptr_cands {
            for k in &c.round {
                steps
                    .reads
                    .insert((index[k], c.reg), (c.by as i32).unsigned_abs());
            }
            steps.skip.insert((index[&c.latch], c.step));
        }
        // The registers an access's index may name where its block
        // doesn't read them (readable/index-fold-unread-register): r0-r12
        // live into the block, so every write that reaches it prints as
        // the register's local (none left out as dead, no block's own
        // `let`), but a pointer stepped beside a `for`, whose local keeps
        // its value from before the loop. None where [`field_base`]'s
        // printing is off (a catch point's, a restore's, variants').
        let stepped: u32 = self.ptr_cands.iter().fold(0, |m, c| m | live::reg(c.reg));
        let named: Vec<u16> = match self.field_in.off {
            true => Vec::new(),
            false => keys
                .iter()
                .map(|k| {
                    let l = self.live_in.get(k).copied().unwrap_or(0);
                    (l & 0x1fff & !stepped) as u16
                })
                .collect(),
        };
        let at = fields::flow_stepped(
            maps,
            self.f.entry,
            &insts,
            |b, i| self.flow_succs(&keys, &index, &xs, b, i),
            |b, i| self.flow_slot(&keys, b, i),
            &steps,
            &named,
        );
        let key = |(b, i): (usize, usize)| (keys[b], i);
        (
            at.access.into_iter().map(|(k, a)| (key(k), a)).collect(),
            at.index.into_iter().map(|(k, x)| (key(k), x)).collect(),
            // Only one used other than as an access's address, which
            // prints the element's field ([`fields::pointer_indexed`]).
            at.value
                .into_iter()
                .filter(|&((b, i), _)| {
                    let v = ValueId(i as u32);
                    insts[b].iter().any(|inst| match inst.op {
                        Op::Load { .. } => false,
                        Op::Store { value, .. } => value == v,
                        // A halfword or word access's alignment mask, or
                        // its rotate's amount.
                        Op::Bin(BinOp::And, a, m)
                            if a == v
                                && matches!(insts[b][m.index()].op,
                                    Op::Const(k) | Op::Pool(k) if [1, 3, !1, !3].contains(&k)) =>
                        {
                            false
                        }
                        ref op => op.operands().contains(&v),
                    })
                })
                .filter(|((b, _), x)| {
                    let global = konst(insts[*b], x.base).is_some();
                    fields::address_indexed(&maps.types, x, global, "", "", "").is_some()
                })
                .map(|(k, x)| (key(k), x))
                .collect(),
            at.stepped.into_iter().map(|(k, x)| (key(k), x)).collect(),
        )
    }

    /// The writes of r0-r12 and the flags nothing printed reads after
    /// them, by block ([`live::dead`]; unit `native/lift-dead-writes`), as
    /// [`FnPrinter::exit`] prints each exit: a jump to a block reads what
    /// it does; a return its results; a direct call its parameters (a
    /// shaped callee's; all of r0-r3 for a four-register one) and the
    /// r4-r11 its callee takes, then what its return site reads; a call through
    /// `call_fn` r0-r11 (a `[[takes]]` site passes some of r4-r11); a
    /// `swi` r0-r3; anything into another function's extended entry, or
    /// that this function can't follow, everything. `--keep-dead-writes`
    /// prints them all the same, counted (`dead_flag_writes`).
    ///
    /// Also the writes of r0-r12 only their own block reads
    /// ([`live::block_local`]), which print as `let`s.
    #[allow(clippy::type_complexity)]
    fn dead_writes(
        &self,
    ) -> (
        BTreeMap<u32, Vec<bool>>,
        BTreeMap<u32, live::Live>,
        BTreeMap<u32, Vec<Option<live::Local>>>,
    ) {
        let keys: Vec<u32> = self.f.blocks.keys().copied().collect();
        let index: BTreeMap<u32, usize> = keys.iter().enumerate().map(|(i, &k)| (k, i)).collect();
        let xs: Vec<Vec<ExitInfo>> = self
            .f
            .blocks
            .values()
            .map(|gb| exits(self.ctx, gb))
            .collect();
        let insts: Vec<&[Inst]> = self
            .f
            .blocks
            .values()
            .map(|gb| &gb.block.insts[..])
            .collect();
        // (What it gives back of r4-r11, its returns read too.)
        // (And the flags it gives back: [`flag_gives`].)
        let results = live::low(self.returned())
            | live::high(self.gives(self.f.entry))
            | self
                .flags_given(self.f.entry)
                .fold(0, |l, fl| l | live::flag(fl));
        // What a direct call of `k` passes of r4-r11, and what it sets of
        // them after (given back: live before it too, so never a block's
        // own `let`).
        let high = |k: u32| live::high(self.passed(k) | self.echoes(k) | self.gives(k));
        let plain = |k: u32| self.passed(k) | self.echoes(k) | self.gives(k) == 0;
        let out = |b: usize, i: usize| {
            let Some(x) = xs[b].iter().find(|x| x.index == i) else {
                return (Vec::new(), live::ALL);
            };
            // Going on at `k`: its block, or (into another function, a
            // hole) everything.
            let to = |k: u32| match index.get(&k) {
                Some(&s) => (vec![s], 0),
                None => (Vec::new(), live::ALL),
            };
            let then = |k: u32, reads: live::Live| {
                let (s, l) = to(k);
                (s, l | reads)
            };
            match x.plan {
                Plan::Static(k) | Plan::Rekey(k) => to(k),
                // A call whose return site is no function's code (it never
                // returns): the `unreachable!` after it reads nothing
                // ([`FnPrinter::call_then`]).
                Plan::Call { target, ret }
                    if !index.contains_key(&ret) && !self.all.contains(&ret) =>
                {
                    let reads = match self.shape(target) {
                        Some(c) if plain(target) => {
                            live::low(c.params & !self.lent_regs(keys[b], i))
                        }
                        _ => live::low(0xf) | high(target),
                    };
                    (Vec::new(), reads)
                }
                // A shaped callee's call prints its parameters only, and
                // a `Lent` for each it borrows (native/lift-lent-print).
                Plan::Call { ret, .. } if self.divs.contains_key(&x.at) => then(ret, live::low(3)),
                Plan::Call { target, ret } => match self.shape(target) {
                    Some(c) if plain(target) => {
                        then(ret, live::low(c.params & !self.lent_regs(keys[b], i)))
                    }
                    _ => then(ret, live::low(0xf) | high(target)),
                },
                Plan::CallVia { reg, ret, .. } => then(
                    ret,
                    live::low(0xf) | live::high(0xff) | live::reg(reg.index()),
                ),
                Plan::Dynamic { ret: Some(ret), .. } => {
                    then(ret, live::low(0xf) | live::high(0xff))
                }
                // A plain return ([`FnPrinter::exit`]): its results.
                Plan::Dynamic { ret: None, .. } if !self.reads_target(x) => (Vec::new(), results),
                Plan::Dynamic {
                    ret: None, target, ..
                } => {
                    let thumb = self.f.blocks[&keys[b]].block.thumb;
                    let Ok(ts) = dyn_targets(self.ctx, self.holes, x.at, thumb, target) else {
                        return (Vec::new(), live::ALL);
                    };
                    // The return, or a tail call through `call_fn`; a
                    // closed table's targets only.
                    let fallback = if closed_jump(self.ctx, x.at, thumb) {
                        0
                    } else {
                        results | live::low(0xf)
                    };
                    let mut out = (Vec::new(), fallback);
                    for t in ts {
                        let (s, l) = to(t);
                        out.0.extend(s);
                        out.1 |= l;
                    }
                    out
                }
                Plan::Swi { next } => {
                    let reads = match self.f.blocks[&keys[b]].block.insts[x.index].op {
                        Op::Exit(Exit::Swi { comment, .. }) => {
                            swi_reads(runtime::bios::number(comment, x.thumb))
                        }
                        _ => 0xf,
                    };
                    then(next, live::low(reads))
                }
                Plan::Undefined { trap: true } => (Vec::new(), 0),
                Plan::Undefined { trap: false } => (Vec::new(), live::ALL),
                // A context restore's jump passes r0-r12 and sp on
                // ([`FnPrinter::exit`]).
                Plan::Unwind => {
                    let sets = self.jumps.unwinds.get(&x.at).copied().unwrap_or(0);
                    let mut l = live::low(0xf) | live::reg(13);
                    for r in (4..13).filter(|r| sets & 1 << r != 0) {
                        l |= live::reg(r);
                    }
                    (Vec::new(), l)
                }
            }
        };
        // The exits that print their reads through the block's names
        // ([`FnPrinter::reg`]): a direct call but a taker's (its
        // arguments; it sets its results) returning to a block of this
        // function's, and a plain return.
        let by_name = |b: usize, i: usize| {
            let x = xs[b].iter().find(|x| x.index == i)?;
            match x.plan {
                Plan::Call { target, ret } if plain(target) && index.contains_key(&ret) => {
                    Some(live::low(
                        self.shape(target)
                            .map_or(0xf, |c| c.results | self.clobbers(target)),
                    ))
                }
                Plan::Dynamic { ret: None, .. } if !self.reads_target(x) => Some(0),
                _ => None,
            }
        };
        // What an exit sets as printed: such a call's results (and what
        // its callee clobbers unread: [`FnPrinter::clobbers`]), and a BIOS
        // call's ([`swi_writes`]).
        let kills = |b: usize, i: usize| {
            let Some(x) = xs[b].iter().find(|x| x.index == i) else {
                return 0;
            };
            match (x.plan, &insts[b][i].op) {
                (Plan::Swi { .. }, Op::Exit(Exit::Swi { comment, .. })) => {
                    live::low(swi_writes(runtime::bios::number(*comment, x.thumb)))
                }
                _ => by_name(b, i).unwrap_or(0),
            }
        };
        let (dead, live_in) = live::dead_and_live_killing(&insts, out, kills);
        let local = live::block_local(&insts, &live_in, out, by_name);
        (
            keys.iter().copied().zip(dead).collect(),
            keys.iter().copied().zip(live_in).collect(),
            keys.into_iter().zip(local).collect(),
        )
    }

    /// The facts `rN == rM + k` at each block's start and on each edge
    /// ([`field_base`]), by key, over the edges [`FnPrinter::dead_writes`]'
    /// liveness takes ([`FnPrinter::field_edges`]).
    fn field_bases(&self) -> FieldFacts {
        let keys: Vec<u32> = self.f.blocks.keys().copied().collect();
        let index: BTreeMap<u32, usize> = keys.iter().enumerate().map(|(i, &k)| (k, i)).collect();
        let xs: Vec<Vec<ExitInfo>> = self
            .f
            .blocks
            .values()
            .map(|gb| exits(self.ctx, gb))
            .collect();
        let insts: Vec<&[Inst]> = self
            .f
            .blocks
            .values()
            .map(|gb| &gb.block.insts[..])
            .collect();
        let edges = |b: usize, i: usize| {
            let Some(x) = xs[b].iter().find(|x| x.index == i) else {
                return Vec::new();
            };
            self.field_edges(keys[b], x)
                .into_iter()
                .filter_map(|(k, kills)| {
                    Some(field_base::Edge {
                        to: *index.get(&k)?,
                        kills,
                    })
                })
                .collect()
        };
        let Some(&entry) = index.get(&self.f.entry) else {
            return FieldFacts::default();
        };
        let f = field_base::facts(&insts, entry, edges);
        FieldFacts {
            off: false,
            inc: f
                .inc
                .into_iter()
                .zip(keys.iter().copied())
                .filter_map(|(f, k)| Some((k, f?)))
                .filter(|(_, f)| !f.is_empty())
                .collect(),
            on: f
                .edges
                .into_iter()
                .map(|((a, b), f)| ((keys[a], keys[b]), f))
                .collect(),
        }
    }

    /// Where exit `x` of block `key` goes on, by key (some maybe no block
    /// of this function's), as [`FnPrinter::dead_writes`]' liveness has
    /// it, each with the registers its printed exit sets (bit `n` for
    /// rN): a direct call's r0-r3, r12 and the r4-r11 its callee takes or
    /// gives back; a call through a pointer or `call_fn` everything; a
    /// BIOS call r0-r3 and r12.
    fn field_edges(&self, key: u32, x: &ExitInfo) -> Vec<(u32, u16)> {
        const LOW: u16 = 0x100f;
        match x.plan {
            Plan::Static(k) | Plan::Rekey(k) => vec![(k, 0)],
            Plan::Call { target, ret } => {
                let high = self.passed(target) | self.echoes(target) | self.gives(target);
                vec![(ret, LOW | u16::from(high) << 4)]
            }
            Plan::CallVia { ret, .. } | Plan::Dynamic { ret: Some(ret), .. } => {
                vec![(ret, u16::MAX)]
            }
            Plan::Dynamic { ret: None, .. } if !self.reads_target(x) => Vec::new(),
            Plan::Dynamic {
                ret: None, target, ..
            } => {
                let thumb = self.f.blocks[&key].block.thumb;
                match dyn_targets(self.ctx, self.holes, x.at, thumb, target) {
                    Ok(ts) => ts.into_iter().map(|t| (t, 0)).collect(),
                    Err(_) => Vec::new(),
                }
            }
            Plan::Swi { next } => vec![(next, LOW)],
            Plan::Undefined { .. } | Plan::Unwind => Vec::new(),
        }
    }

    /// The start of the object `x` points `k` bytes into at inst `at` of
    /// the block printing now, printed, for an access's pointer
    /// ([`field_base::base_of`]): a constant (`gLevel + 0x54`, 0x54 into
    /// a `t::Level`, is `gLevel`, named as data where it is), or a
    /// register the block's start has live, so that its variable holds
    /// the value.
    fn field_base(&self, at: usize, x: ValueId, k: u32) -> Option<String> {
        if self.field_in.off {
            return None;
        }
        let insts = &self.f.blocks[&self.cur].block.insts;
        if let Some(c) = konst(insts, x) {
            return Some(base_text(field_base::Base::Const(c.wrapping_sub(k))));
        }
        // A block no fact reaches still has its own sums.
        let none = BTreeSet::new();
        let inc = self.field_in.inc.get(&self.cur).unwrap_or(&none);
        let live = self.live_in.get(&self.cur).copied()?;
        field_base::base_of(insts, inc, at, x, k, live & !self.steps_left_out()).map(base_text)
    }

    /// The start of the object a `for`'s stepped pointer (register `reg`
    /// of the loop whose round is `round`, [`counted::Stepped`]) points
    /// `k` bytes into before the loop, printed: from the facts on the
    /// edges into the round ([`field_base::base_in`]), a constant or a
    /// register live at the round's start that nothing in the round
    /// writes, the printed exits included.
    fn stepped_base(&self, reg: usize, round: &[u32], k: u32) -> Option<String> {
        if self.field_in.off {
            return None;
        }
        let inside: BTreeSet<u32> = round.iter().copied().collect();
        let mut on: Option<BTreeSet<field_base::Fact>> = None;
        let mut ok = live::ALL;
        for ((a, b), f) in &self.field_in.on {
            if !inside.contains(a) && inside.contains(b) {
                on = Some(match on {
                    None => f.clone(),
                    Some(o) => o.intersection(f).copied().collect(),
                });
                ok &= self.live_in.get(b).copied().unwrap_or(0);
            }
        }
        for &b in round {
            let gb = self.f.blocks.get(&b)?;
            for inst in &gb.block.insts {
                if let Op::SetReg(r, _) = inst.op {
                    ok &= !live::reg(r.index());
                }
            }
            for x in exits(self.ctx, gb) {
                for (_, kills) in self.field_edges(b, &x) {
                    ok &= !u32::from(kills);
                }
            }
        }
        field_base::base_in(&on?, reg as u8, k, ok & !self.steps_left_out()).map(base_text)
    }

    /// The registers a `for` steps whose step is left out (its variable,
    /// a pointer stepped beside it): their locals don't follow the
    /// machine's, so none is a base for [`FnPrinter::field_base`].
    fn steps_left_out(&self) -> u32 {
        let reg = |b: u32, i: usize| match self.f.blocks.get(&b).map(|gb| gb.block.insts[i].op) {
            Some(Op::SetReg(r, _)) => 1 << r.index(),
            _ => 0,
        };
        let fors = self.steps.iter().map(|(&b, &i)| reg(b, i));
        let ptrs = self
            .ptr_steps
            .iter()
            .flat_map(|(&b, is)| is.iter().map(move |&i| (b, i)))
            .map(|(b, i)| reg(b, i));
        fors.chain(ptrs).fold(0, |m, r| m | r)
    }

    /// Which stores of a block print a `bank_sp` before them (`cur` the
    /// block; `typed`, `objs` and `refs` from [`FnPrinter::accesses`]):
    /// those that may reach I/O ([`store_may_reach_io`]), as
    /// [`FnPrinter::block`] prints them, but a stack local's; none in a
    /// frameless function ([`FnPrinter::needs_bank`]).
    fn store_banks(
        &self,
        insts: &[Inst],
        typed: &[Option<Place>],
        objs: &[Option<Obj>],
        refs: &[Option<HeapRef>],
    ) -> Vec<bool> {
        let mut pc = 0;
        insts
            .iter()
            .enumerate()
            .map(|(i, inst)| {
                if let Op::Insn(a) = inst.op {
                    pc = a;
                }
                let Op::Store { addr, .. } = inst.op else {
                    return false;
                };
                let local = self.in_local(i);
                let io = (!local || self.mixed_access(i))
                    && typed[i].is_none()
                    && objs[i].is_none()
                    && refs[i].is_none_or(|r| r.named)
                    && store_may_reach_io(self.vsa_where(insts, addr, pc));
                io && self.needs_bank()
            })
            .collect()
    }

    /// The stores and waits whose `bank_sp` is redundant, by block ([`banks::redundant`];
    /// unit `native/lift-bank-sp-once`): on every way to it the bank holds
    /// the same `r13`. Only a plain jump to one of the function's blocks
    /// keeps the bank; a call, a `swi`, a wait or anything leaving the
    /// function doesn't.
    fn redundant_banks(&mut self) -> BTreeMap<u32, Vec<bool>> {
        let keys: Vec<u32> = self.f.blocks.keys().copied().collect();
        // Block 0 is the entry.
        let mut order = vec![self.f.entry];
        order.extend(keys.iter().copied().filter(|&k| k != self.f.entry));
        let index: BTreeMap<u32, usize> = order.iter().enumerate().map(|(i, &k)| (k, i)).collect();
        let cur = self.cur;
        let mut banks = Vec::new();
        for &k in &order {
            self.cur = k;
            let insts = &self.f.blocks[&k].block.insts;
            let (typed, objs, refs) = self.accesses(insts);
            banks.push(self.store_banks(insts, &typed, &objs, &refs));
        }
        self.cur = cur;
        let xs: Vec<Vec<ExitInfo>> = order
            .iter()
            .map(|k| exits(self.ctx, &self.f.blocks[k]))
            .collect();
        let insts: Vec<&[Inst]> = order
            .iter()
            .map(|k| &self.f.blocks[k].block.insts[..])
            .collect();
        let redundant = banks::redundant(&insts, &banks, |b, i| {
            let Some(x) = xs[b].iter().find(|x| x.index == i) else {
                return Vec::new();
            };
            let at = |k: u32, keeps: bool| index.get(&k).map(|&s| (s, keeps));
            match x.plan {
                Plan::Static(k) | Plan::Rekey(k) => at(k, x.idle == Idle::No).into_iter().collect(),
                Plan::Call { ret, .. }
                | Plan::CallVia { ret, .. }
                | Plan::Dynamic { ret: Some(ret), .. }
                | Plan::Swi { next: ret } => at(ret, false).into_iter().collect(),
                Plan::Dynamic {
                    ret: None, target, ..
                } => {
                    let thumb = self.f.blocks[&order[b]].block.thumb;
                    dyn_targets(self.ctx, self.holes, x.at, thumb, target)
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|t| at(t, false))
                        .collect()
                }
                Plan::Undefined { .. } | Plan::Unwind => Vec::new(),
            }
        });
        order.into_iter().zip(redundant).collect()
    }

    /// The function's structuring plan ([`plan::plan`], as the mod view's
    /// structured codegen has it: `docs/structured-codegen-design.md`)
    /// over the jumps this printer prints between its blocks (`order`,
    /// by label), if every block ends in its one unconditional exit, they
    /// all reach from the entry and it nests at most [`MAX_INDENT`] deep. Else it is printed as v1's
    /// `loop { match b }`.
    fn plan(&mut self, order: &[u32]) -> Option<plan::Planned> {
        let last_exit = |gb: &crate::func::GBlock| {
            let insts = &gb.block.insts;
            matches!(insts.last(), Some(i) if matches!(i.op, Op::Exit(_)) && i.guard.is_none())
        };
        if !self.f.blocks.values().all(last_exit) {
            return None;
        }
        let exits: Vec<Vec<plan::Exit>> = order
            .iter()
            .map(|k| {
                let gb = &self.f.blocks[k];
                exits(self.ctx, gb)
                    .iter()
                    .map(|x| {
                        let mut targets = Vec::new();
                        for t in self.jumps(&gb.block.insts[x.index].op, x) {
                            if let Some(&l) = self.labels.get(&t)
                                && !targets.contains(&l)
                            {
                                targets.push(l);
                            }
                        }
                        plan::Exit {
                            targets,
                            leaves: true,
                        }
                    })
                    .collect()
            })
            .collect();
        let succ = exits
            .iter()
            .map(|xs| {
                let set: BTreeSet<usize> =
                    xs.iter().flat_map(|x| x.targets.iter().copied()).collect();
                set.into_iter().collect()
            })
            .collect();
        let g = crate::cfg::Cfg::new(order.to_vec(), succ);
        if !g.unreachable.is_empty() {
            return None;
        }
        let p = plan::plan(&g, &exits).ok()?;
        if p.depth().indent > MAX_INDENT {
            return None;
        }
        let mut in_region = vec![false; order.len()];
        mark_regions(&p.tree, &mut in_region);
        self.in_region = in_region;
        Some(p)
    }

    /// The plan's loops printed as `for` ([`counted`], unit
    /// `native/lift-for-loops`), into `fors`, each one's step into
    /// `steps`. A loop of one block `h`, not the function's entry, whose
    /// first exit is its guarded jump back to itself; one other block
    /// jumps to `h`, by one plain jump, leaving the variable a constant.
    /// The variable, one of r0-r12, is written once in `h` before the
    /// jump back (the step, under a guard too, as an ARM `strcc r3, [r1],
    /// #4` steps) and not read after it in the round; the run from what
    /// the jump in leaves known gives its range, round by round, guards
    /// and all.
    ///
    /// The `for` binding (`mut` where anything printed inside the loop
    /// writes it) shadows the register, and the step is left out. So
    /// after the last round's jump back isn't taken, `h` must write the
    /// register before reading it, or go only by plain jumps to blocks
    /// that don't read it before writing it ([`live`]); and no edge out
    /// of what is printed inside the loop goes to a block that reads it
    /// before writing it, as there the function's own local, which the
    /// loop didn't write, is read.
    ///
    /// `fall` is where falling off `seq` goes, as [`FnPrinter::seq`]
    /// prints it: a loop's, where falling out of it goes (a `for` tested
    /// at its start runs out there). Inside an inlined edge, taken as
    /// nowhere.
    fn find_fors(&mut self, seq: &[plan::Node], fall: Option<usize>) {
        let len = seq.len();
        for (i, n) in seq.iter().enumerate() {
            let after = if i + 1 == len { fall } else { None };
            match n {
                plan::Node::Block { exits, .. } => {
                    for e in exits.iter().flat_map(|o| &o.edges) {
                        if let plan::How::Inline(s) = &e.how {
                            self.find_fors(s, None);
                        }
                    }
                }
                plan::Node::Loop { label, body } => {
                    let found = self
                        .counted_loop(*label, body)
                        .map(|(f, h, step)| (f, h, step, None))
                        .or_else(|| self.bounded_loop(*label, body, after));
                    if let Some((f, h, step, top)) = found
                        && !self.steps.contains_key(&h)
                    {
                        self.fors.insert(*label, f);
                        self.steps.insert(h, step);
                        if let Some(y) = top {
                            self.top_fors.insert(*label, y);
                        }
                    }
                    self.find_fors(body, None);
                }
                plan::Node::Labeled { label, body } => self.find_fors(body, Some(*label)),
                plan::Node::Region { .. } => {}
            }
        }
    }

    /// Loop `label` (`body`) as a `for` ([`FnPrinter::find_fors`]), with
    /// its block and the inst of its step.
    fn counted_loop(
        &self,
        label: usize,
        body: &[plan::Node],
    ) -> Option<(counted::For, u32, usize)> {
        let [plan::Node::Block { node, exits: outs }] = body else {
            return None;
        };
        let h = self.key_of(*node);
        if h == self.f.entry {
            return None;
        }
        let gb = &self.f.blocks[&h];
        let insts = &gb.block.insts;
        let xs = exits(self.ctx, gb);
        if xs.len() < 2 || xs.len() != outs.len() {
            return None;
        }
        let back = &xs[0];
        if !matches!(back.plan, Plan::Static(k) | Plan::Rekey(k) if k == h)
            || insts[back.index].guard.is_none()
            || !matches!(&outs[0].edges[..], [plan::Edge { to, how: plan::How::Continue(l) }] if to == node && *l == label)
        {
            return None;
        }
        // The one way in.
        let mut ins = Vec::new();
        for (&k, b) in &self.f.blocks {
            if k == h {
                continue;
            }
            for x in exits(self.ctx, b) {
                if self.jumps(&b.block.insts[x.index].op, &x).contains(&h) {
                    ins.push((k, x));
                }
            }
        }
        let [(p, ref px)] = ins[..] else { return None };
        if !matches!(px.plan, Plan::Static(_) | Plan::Rekey(_)) {
            return None;
        }
        let mut start = counted::State::unknown();
        counted::run(&self.f.blocks[&p].block.insts, &mut start, px.index);
        // The blocks printed inside the loop: those its exits inline; and
        // the edges out of them, to blocks printed outside it.
        let mut inside: Vec<u32> = Vec::new();
        let mut out_to: Vec<usize> = Vec::new();
        let mut todo: Vec<&plan::Node> = Vec::new();
        for e in outs[1..].iter().flat_map(|o| &o.edges) {
            match &e.how {
                plan::How::Inline(s) => todo.extend(s),
                plan::How::Continue(l) if *l == label => return None,
                _ => out_to.push(e.to),
            }
        }
        while let Some(n) = todo.pop() {
            match n {
                plan::Node::Block { node, exits } => {
                    inside.push(self.key_of(*node));
                    for e in exits.iter().flat_map(|o| &o.edges) {
                        match &e.how {
                            plan::How::Inline(s) => todo.extend(s),
                            // Back to `h` (not a way in, as it has one),
                            // or to an inner loop's start.
                            plan::How::Continue(l) if *l == label => return None,
                            plan::How::Continue(l) if inside.contains(&self.key_of(*l)) => {}
                            _ => out_to.push(e.to),
                        }
                    }
                }
                plan::Node::Loop { body, .. } | plan::Node::Labeled { body, .. } => {
                    todo.extend(body)
                }
                plan::Node::Region { .. } => return None,
            }
        }
        let others = |k: &u32| exits(self.ctx, &self.f.blocks[k]);
        for r in 0..13 {
            let bit = live::reg(r);
            let set = |i: &Inst| matches!(i.op, Op::SetReg(q, _) if q.index() == r);
            let get = |i: &Inst| matches!(i.op, Op::GetReg(q) if q.index() == r);
            let writes: Vec<usize> = (0..back.index).filter(|&i| set(&insts[i])).collect();
            let [step] = writes[..] else { continue };
            if insts[step..back.index].iter().any(get) {
                continue;
            }
            // After the jump back, until `h` writes it: no read, and only
            // plain jumps to blocks it isn't live in.
            let mut ok = true;
            for (i, inst) in insts.iter().enumerate().skip(back.index + 1) {
                if get(inst) {
                    ok = false;
                    break;
                }
                if set(inst) && inst.guard.is_none() {
                    break;
                }
                if let Some(x) = xs.iter().find(|x| x.index == i) {
                    let plain = matches!(x.plan, Plan::Static(t) | Plan::Rekey(t)
                        if self.live_in.get(&t).is_some_and(|l| l & bit == 0));
                    if !plain {
                        ok = false;
                        break;
                    }
                }
            }
            let live_out = out_to.iter().any(|&l| {
                self.live_in
                    .get(&self.key_of(l))
                    .is_none_or(|v| v & bit != 0)
            });
            if !ok || live_out {
                continue;
            }
            let Some(vs) = counted::values(insts, back.index, r, start.clone()) else {
                continue;
            };
            let Some(mut f) = counted::For::of(r, &vs) else {
                continue;
            };
            // Whether anything printed inside writes it: a write in `h`
            // or a block inside, or a call's results or a fall's.
            let calls = |xs: &[ExitInfo]| {
                xs.iter().any(|x| {
                    !matches!(x.plan, Plan::Static(t) | Plan::Rekey(t) if self.f.blocks.contains_key(&t))
                })
            };
            f.mutable = writes.len() < insts.iter().filter(|i| set(i)).count()
                || inside
                    .iter()
                    .any(|k| self.f.blocks[k].block.insts.iter().any(set))
                || (r < 4 && (calls(&xs) || inside.iter().any(|k| calls(&others(k)))));
            let mut all = inside.clone();
            all.push(h);
            f.ptrs = self.stepped_in(&f, h, back.index, &[h], &all, h);
            return Some((f, h, step));
        }
        None
    }

    /// The registers loop `f` steps beside its variable by a constant
    /// a round that may print as the element they are
    /// ([`counted::Stepped`]; unit `native/lift-for-index`), for the
    /// typed flow to name ([`FnPrinter::stepped_ptrs`]). The variable
    /// starts at a constant and steps by 1. The register is written once
    /// in a round (`round`, `latch` last), by the latch before its jump
    /// back (`back`): itself plus a constant, unguarded; read nowhere
    /// after that in the latch, nor in what is printed inside the loop
    /// (`inside`) outside a round. Nothing but its reads in a round sees
    /// it: no exit of `inside` reads it (a call's parameters, a return's
    /// results), no call writes it, and it isn't live where an exit
    /// leaves the loop. So the printed register keeps its value from
    /// before the loop, and each read in a round, the element, prints
    /// the guest's value.
    fn stepped_in(
        &self,
        f: &counted::For,
        latch: u32,
        back: usize,
        round: &[u32],
        inside: &[u32],
        h: u32,
    ) -> Vec<counted::Stepped> {
        if self.holes.fields.is_none() || !(f.step == 1 || f.step == -1) {
            return Vec::new();
        }
        let insts = &self.f.blocks[&latch].block.insts;
        let dead_at = |t: u32, bit: live::Live| self.live_in.get(&t).is_some_and(|v| v & bit == 0);
        let konst = |x: ValueId| match insts[x.index()].op {
            Op::Const(c) | Op::Pool(c) => Some(c),
            _ => None,
        };
        let mut out = Vec::new();
        for r in (0..13).filter(|&r| r != f.reg) {
            let bit = live::reg(r);
            let set = |i: &Inst| matches!(i.op, Op::SetReg(q, _) if q.index() == r);
            let get = |i: &Inst| matches!(i.op, Op::GetReg(q) if q.index() == r);
            let sets: usize = round
                .iter()
                .map(|k| {
                    self.f.blocks[k]
                        .block
                        .insts
                        .iter()
                        .filter(|i| set(i))
                        .count()
                })
                .sum();
            if sets != 1 {
                continue;
            }
            let Some(st) = (0..back).find(|&i| set(&insts[i])) else {
                continue;
            };
            if insts[st].guard.is_some() || insts[st + 1..].iter().any(get) {
                continue;
            }
            // Itself plus a constant.
            let Op::SetReg(_, x) = insts[st].op else {
                continue;
            };
            let is_r = |v: ValueId| get(&insts[v.index()]);
            let by = match insts[x.index()].op {
                Op::Bin(BinOp::Add, a, b) if is_r(a) => konst(b),
                Op::Bin(BinOp::Add, a, b) if is_r(b) => konst(a),
                Op::Bin(BinOp::Sub, a, b) if is_r(a) => konst(b).map(u32::wrapping_neg),
                Op::Adc { a, b, c } if is_r(a) => {
                    match (&insts[b.index()].op, &insts[c.index()].op) {
                        (Op::Const(k) | Op::Pool(k), Op::Bit(false)) => Some(*k),
                        (Op::Not(n), Op::Bit(true)) => konst(*n).map(u32::wrapping_neg),
                        _ => None,
                    }
                }
                _ => None,
            };
            let Some(by) = by.filter(|&b| b != 0 && (b as i32).unsigned_abs() <= 0x1_0000) else {
                continue;
            };
            // Read only in a round: not in what runs once the loop is done.
            if inside
                .iter()
                .filter(|k| !round.contains(k))
                .any(|k| self.f.blocks[k].block.insts.iter().any(get))
            {
                continue;
            }
            // No exit sees it but going round again, or where it is dead.
            let leaves = |t: u32| t != h && !inside.contains(&t) && !dead_at(t, bit);
            let mut ok = true;
            for k in inside {
                let on = round.contains(k);
                for x in exits(self.ctx, &self.f.blocks[k]) {
                    ok &= match x.plan {
                        Plan::Static(t) | Plan::Rekey(t) => !leaves(t),
                        Plan::Call { target, ret } => {
                            let hi = live::high(
                                self.passed(target) | self.echoes(target) | self.gives(target),
                            );
                            r >= 4
                                && hi & bit == 0
                                && !leaves(ret)
                                && !(on && self.gives(target) & 1 << (r - 4) != 0)
                        }
                        Plan::Swi { next } => r >= 4 && !leaves(next),
                        Plan::Undefined { trap } => trap,
                        _ => false,
                    };
                }
            }
            if !ok {
                continue;
            }
            // The element's index: rounds gone by, the way it steps; from
            // a start not a constant, the variable's first value, kept
            // before the loop ([`FnPrinter::first_lets`]).
            let up = (f.step > 0) == ((by as i32) > 0);
            let v = format!("r{}", f.reg);
            let first = match f.start {
                Some(k) => format!("{k:#x}u32"),
                None => format!("{v}_first"),
            };
            let index = match (up, f.start) {
                (true, Some(0)) => v,
                (true, _) => format!("{v}.wrapping_sub({first})"),
                (false, _) => format!("{first}.wrapping_sub({v})"),
            };
            out.push(counted::Stepped {
                reg: r,
                latch,
                step: st,
                by,
                round: round.to_vec(),
                index,
            });
        }
        out
    }

    /// The pointers stepped beside a `for`'s variable
    /// ([`FnPrinter::stepped_in`]) the typed flow names an element of at
    /// every read in a round, with the flow over the rest left as they
    /// are: their steps left out, their reads printed as the element
    /// (native/lift-for-index).
    fn stepped_ptrs(&mut self) {
        let Some(maps) = self.holes.fields.clone() else {
            return;
        };
        let mut labels: BTreeMap<(u32, usize), usize> = BTreeMap::new();
        let mut cands: Vec<counted::Stepped> = Vec::new();
        for (&l, f) in &self.fors {
            for c in &f.ptrs {
                labels.insert((c.latch, c.step), l);
                cands.push(c.clone());
            }
        }
        // One loop's register only.
        let regs: Vec<(u32, usize)> = cands.iter().map(|c| (c.latch, c.reg)).collect();
        cands.retain(|c| regs.iter().filter(|&&(_, r)| r == c.reg).count() == 1);
        while !cands.is_empty() {
            self.ptr_cands = cands.clone();
            let (at, idx, elem, stepped) = self.field_types();
            let named = |c: &counted::Stepped| {
                c.round.iter().all(|k| {
                    let insts = &self.f.blocks[k].block.insts;
                    let end = if *k == c.latch { c.step } else { insts.len() };
                    (0..end).all(|i| {
                        !matches!(insts[i].op, Op::GetReg(q) if q.index() == c.reg)
                            || stepped.get(&(*k, i)).is_some_and(|x| {
                                fields::address_indexed(&maps.types, x, false, "", "", "").is_some()
                            })
                    })
                })
            };
            let n = cands.len();
            if std::env::var_os("GBAA_STEP_WHY").is_some() {
                for c in &cands {
                    eprintln!(
                        "step-why {:#010x} r{} by {:#x}: named {}",
                        self.f.entry,
                        c.reg,
                        c.by,
                        named(c)
                    );
                }
            }
            cands.retain(named);
            if cands.len() < n {
                continue;
            }
            for c in &cands {
                if c.index.contains("_first") {
                    self.first_lets.insert(labels[&(c.latch, c.step)]);
                }
                self.ptr_steps.entry(c.latch).or_default().push(c.step);
                for (&(k, i), x) in &stepped {
                    let is_c = c.round.contains(&k)
                        && matches!(self.f.blocks[&k].block.insts[i].op, Op::GetReg(q) if q.index() == c.reg);
                    if is_c {
                        self.ptr_reads
                            .insert((k, i), (x.clone(), format!("r{}", c.reg), c.index.clone()));
                        self.ptr_rounds.insert((k, i), (c.reg, c.round.clone()));
                    }
                }
            }
            self.soft.ptrs_stepped += cands.len() as u64;
            (self.field_at, self.field_idx, self.elem_addr) = (at, idx, elem);
            return;
        }
        self.ptr_cands.clear();
    }

    /// Loop `label` (`body`) as a `for` over a range [`bounds::prove`]
    /// proves (unit `native/lift-for-bounds`): a body of any number of
    /// blocks, whose one jump back to its start is its latch's; one way
    /// in from outside it. With its latch's key and the inst of its step.
    ///
    /// The counter is the register written once in a round (the blocks
    /// the latch is reached from without passing the start), by the latch
    /// before its jump back, and by no call there (r0-r3 by any, r4-r11 by
    /// one that gives them back); the bound's register written nowhere in
    /// a round, or the bound loaded from RAM each round, which no store
    /// that may run in a round reaches ([`FnPrinter::loaded_bound`];
    /// unit `native/lift-for-ram-bounds`). The binding shadows the
    /// counter, so: the latch reads it nowhere after its step, and its exits after the step go where it
    /// isn't live; no edge out of what is printed inside goes where it is.
    /// What is printed inside but runs once the loop is done may write it:
    /// the binding is `mut`. A pointer call in a round (whose writes
    /// aren't known) leaves the loop a `loop`.
    ///
    /// The range is tested by the latch's jump back, or by an exit of
    /// the latch's before its unguarded jump back, or by the loop's start
    /// ([`bounds::Test`]; unit `native/lift-for-top-tested`). A start
    /// that tests it runs nothing before its test, but flags dead where
    /// its exit goes (`after`, where falling out of the loop goes, so a
    /// `for` that runs out goes there too: with the label, the fourth
    /// item). Its rounds may be none, as the range's.
    fn bounded_loop(
        &self,
        label: usize,
        body: &[plan::Node],
        after: Option<usize>,
    ) -> Option<(counted::For, u32, usize, Option<usize>)> {
        let r = self.bounded_why(label, body, after);
        if std::env::var_os("GBAA_FOR_WHY").is_some() {
            match &r {
                Err(why) => eprintln!(
                    "for-why {:#010x} 'l{label} at {:#010x}: {why}",
                    self.f.entry,
                    self.key_of(label)
                ),
                Ok((f, _, _, top)) => eprintln!(
                    "for-why {:#010x} 'l{label}: a for, r{} {}{}",
                    self.f.entry,
                    f.reg,
                    f.range(),
                    if top.is_some() {
                        ", tested at its start"
                    } else {
                        ""
                    }
                ),
            }
        }
        r.ok()
    }

    /// [`FnPrinter::bounded_loop`], or why not (`GBAA_FOR_WHY` prints
    /// it).
    fn bounded_why(
        &self,
        label: usize,
        body: &[plan::Node],
        out_to: Option<usize>,
    ) -> Result<(counted::For, u32, usize, Option<usize>), String> {
        let h = self.key_of(label);
        if h == self.f.entry {
            return Err("the entry".into());
        }
        // The blocks printed inside, and each edge out of one: its block,
        // its exit's index among the block's exits, and its target.
        let mut inside: Vec<u32> = Vec::new();
        let mut edges: Vec<(u32, usize, u32)> = Vec::new();
        let mut start_outs: Option<&[plan::Out]> = None;
        let mut todo: Vec<&plan::Node> = body.iter().collect();
        while let Some(n) = todo.pop() {
            match n {
                plan::Node::Block { node, exits: outs } => {
                    let k = self.key_of(*node);
                    inside.push(k);
                    if k == h {
                        start_outs = Some(outs);
                    }
                    for (i, o) in outs.iter().enumerate() {
                        for e in &o.edges {
                            if let plan::How::Inline(s) = &e.how {
                                todo.extend(s);
                            }
                            edges.push((k, i, self.key_of(e.to)));
                        }
                    }
                }
                plan::Node::Loop { body, .. } | plan::Node::Labeled { body, .. } => {
                    todo.extend(body)
                }
                plan::Node::Region { .. } => return Err("a region inside".into()),
            }
        }
        // The one jump back.
        let backs: Vec<&(u32, usize, u32)> = edges.iter().filter(|e| e.2 == h).collect();
        let [&(l, bi, _)] = backs[..] else {
            return Err(format!("{} jumps back", backs.len()));
        };
        // The latch runs once a round: no way round from it back to it
        // but through the start (an inner loop's cycle).
        let mut seen: Vec<u32> = Vec::new();
        let mut go: Vec<u32> = vec![l];
        while let Some(k) = go.pop() {
            for e in edges
                .iter()
                .filter(|e| e.0 == k && e.2 != h && inside.contains(&e.2))
            {
                if e.2 == l {
                    return Err("the latch in an inner loop".into());
                }
                if !seen.contains(&e.2) {
                    seen.push(e.2);
                    go.push(e.2);
                }
            }
        }
        let lb = &self.f.blocks[&l];
        let lxs = exits(self.ctx, lb);
        let back = *lxs.get(bi).ok_or("no exit")?;
        let latch = &lb.block.insts;
        if !matches!(back.plan, Plan::Static(k) | Plan::Rekey(k) if k == h) {
            return Err("jump back not a jump".into());
        }
        // The round: the blocks the latch is reached from without passing
        // the start. The rest printed inside run once the loop is done.
        let mut round: Vec<u32> = vec![l];
        let mut go: Vec<u32> = vec![l];
        while let Some(k) = go.pop() {
            if k == h {
                continue;
            }
            for e in edges.iter().filter(|e| e.2 == k && inside.contains(&e.0)) {
                if !round.contains(&e.0) {
                    round.push(e.0);
                    go.push(e.0);
                }
            }
        }
        // Where the range may be tested: the jump back, guarded; else the
        // latch's last guarded exit before it, or the start's first exit.
        let mut tests: Vec<bounds::Test> = Vec::new();
        let mut top_why = String::new();
        if latch[back.index].guard.is_some() {
            tests.push(bounds::Test::Back);
        } else {
            if let Some(x) = lxs
                .iter()
                .rfind(|x| x.index < back.index && latch[x.index].guard.is_some())
            {
                tests.push(bounds::Test::Exit(x.index));
            }
            match self.start_test(h, l, &round, start_outs, out_to) {
                Ok((e, leaves)) => {
                    top_why = "start tests; ".into();
                    tests.push(bounds::Test::Top(&self.f.blocks[&h].block.insts, e, leaves))
                }
                Err(w) => top_why = format!("start: {w}; "),
            }
        }
        if tests.is_empty() {
            return Err(format!("jump back not a guarded jump; {top_why}"));
        }
        // What each part writes: each register a block sets, or a call or
        // `swi` may (all of them, a pointer call: unknown).
        let (mut written, mut by_calls, mut after): (u16, u16, u16) = (0, 0, 0);
        for k in &inside {
            let b = &self.f.blocks[k];
            let on = round.contains(k);
            let mut w: u16 = 0;
            for i in &b.block.insts {
                match i.op {
                    Op::SetReg(q, _) => w |= 1 << q.index(),
                    Op::SetCpsr { .. } | Op::SetUserReg(..) if on => {
                        return Err("a CPSR write".into());
                    }
                    Op::SetCpsr { .. } | Op::SetUserReg(..) => w = u16::MAX,
                    _ => {}
                }
            }
            let mut c: u16 = 0;
            for x in exits(self.ctx, b) {
                match x.plan {
                    Plan::Static(_) | Plan::Rekey(_) | Plan::Undefined { .. } | Plan::Unwind => {}
                    Plan::Call { target, .. } => c |= 0xf | u16::from(self.gives(target)) << 4,
                    Plan::Swi { .. } => c |= 0xf,
                    Plan::Dynamic { ret: None, .. } => {}
                    // One whose callee set is complete writes what a direct
                    // call of each would (unit
                    // `native/lift-for-ram-bounds-games`).
                    Plan::Dynamic { ret: Some(_), .. } | Plan::CallVia { .. } if on => {
                        let cs = self.ram_writes.via.get(&x.at).ok_or("a pointer call")?;
                        c |= 0xf;
                        for &t in cs {
                            c |= u16::from(self.gives(t)) << 4;
                        }
                    }
                    Plan::Dynamic { ret: Some(_), .. } | Plan::CallVia { .. } => c = u16::MAX,
                }
            }
            if on {
                written |= w;
                by_calls |= c;
            } else {
                after |= w | c;
            }
        }
        // The one way in, from outside.
        let mut ins = Vec::new();
        for (&k, b) in &self.f.blocks {
            if inside.contains(&k) {
                continue;
            }
            for x in exits(self.ctx, b) {
                if self.jumps(&b.block.insts[x.index].op, &x).contains(&h) {
                    ins.push((k, x));
                }
            }
        }
        let [(p, ref px)] = ins[..] else {
            return Err(format!("{} ways in", ins.len()));
        };
        if !matches!(px.plan, Plan::Static(_) | Plan::Rekey(_)) {
            return Err("way in not a jump".into());
        }
        // The block before the way in, by a plain jump its one way in (not
        // the entry, which its caller enters too): its guards and loads
        // hold at the way in ([`bounds::Before`]).
        let before = (p != self.f.entry)
            .then(|| {
                let mut ins = Vec::new();
                for (&k, b) in &self.f.blocks {
                    for x in exits(self.ctx, b) {
                        if self.jumps(&b.block.insts[x.index].op, &x).contains(&p) {
                            ins.push((k, x));
                        }
                    }
                }
                match ins[..] {
                    [(k, ref x)]
                        if k != p && matches!(x.plan, Plan::Static(_) | Plan::Rekey(_)) =>
                    {
                        Some(bounds::Before {
                            insts: &self.f.blocks[&k].block.insts,
                            exit: x.index,
                        })
                    }
                    _ => None,
                }
            })
            .flatten();
        let mut why = String::new();
        let kept = 0x1fff & !(written | by_calls);
        // sp too, where no block of the round sets it (a call gives it
        // back): a bound in a stack slot ([`FnPrinter::loaded_bound`]).
        let kept_sp = kept | u16::from(written & 1 << 13 == 0) << 13;
        for r in 0..13 {
            let bit = live::reg(r);
            let set = |i: &Inst| matches!(i.op, Op::SetReg(q, _) if q.index() == r);
            let get = |i: &Inst| matches!(i.op, Op::GetReg(q) if q.index() == r);
            let sets: usize = round
                .iter()
                .map(|k| {
                    self.f.blocks[k]
                        .block
                        .insts
                        .iter()
                        .filter(|i| set(i))
                        .count()
                })
                .sum();
            if sets == 1 && by_calls & 1 << r != 0 {
                why += &format!("r{r} written by a call; ");
            }
            if sets != 1 || by_calls & 1 << r != 0 {
                continue;
            }
            let Some(step) = (0..back.index).find(|&i| set(&latch[i])) else {
                continue;
            };
            if latch[step + 1..].iter().any(get) {
                why += &format!("r{r} read after its step; ");
                continue;
            }
            let dead_at = |t: u32| self.live_in.get(&t).is_some_and(|v| v & bit == 0);
            // The latch's exits after the step: plain jumps where it isn't
            // live.
            let after_ok = lxs.iter().filter(|x| x.index > step).all(
                |x| matches!(x.plan, Plan::Static(t) | Plan::Rekey(t) if t == h || dead_at(t)),
            );
            // Out of what's printed inside: where it isn't live.
            let out_ok = edges
                .iter()
                .filter(|e| !inside.contains(&e.2))
                .all(|e| dead_at(e.2));
            if !after_ok || !out_ok {
                why += &format!("r{r} read after the loop; ");
                continue;
            }
            let via = self.step_via(r, kept & !(1 << r), by_calls, l, h, &round, &edges);
            let mut proven = Err("");
            let mut by = None;
            for &t in &tests {
                proven = bounds::why(&bounds::Loop {
                    reg: r,
                    latch,
                    back: back.index,
                    way_in: &self.f.blocks[&p].block.insts,
                    enter: px.index,
                    kept: kept_sp & !(1 << r),
                    test: t,
                    via: &via,
                    before,
                });
                if proven.is_ok() {
                    by = Some(t);
                    break;
                }
            }
            let proven = match proven {
                Ok(p) => p,
                Err(w) => {
                    why += &format!("r{r}: {w}; ");
                    continue;
                }
            };
            let range = match &proven.load {
                None => proven.range,
                Some((li, a)) => match self.loaded_bound(l, *li, a, &round) {
                    Ok(t) => proven.range.replace(bounds::BOUND, &t),
                    Err(w) => {
                        why += &format!("r{r}: {w}; ");
                        continue;
                    }
                },
            };
            let top = match by {
                Some(bounds::Test::Top(..)) => out_to,
                _ => None,
            };
            let mut f = counted::For {
                reg: r,
                mutable: after & 1 << r != 0,
                first: proven.start.unwrap_or(0),
                last: 0,
                step: proven.by,
                text: Some(range),
                start: proven.start,
                ptrs: Vec::new(),
            };
            f.ptrs = self.stepped_in(&f, l, back.index, &round, &inside, h);
            return Ok((f, l, proven.step, top));
        }
        Err(if why.is_empty() {
            format!("{top_why}no counter")
        } else {
            format!("{top_why}{why}")
        })
    }

    /// A `for`'s bound loaded each round by the latch's inst `li` from
    /// `a` (over the registers at the loop's start; [`bounds::Proven`]),
    /// printed for the range's end where nothing that may run in a round
    /// (`round`'s blocks, the functions they call, the IRQ handlers;
    /// [`writes`]) stores to its bytes: a global's in RAM, kept off them;
    /// one through a pointer, with nothing in RAM stored to, but for the
    /// callees' own frames, the BIOS's words at IWRAM's top and, if none
    /// of its slots escape, this function's frame. One in a stack local
    /// the frame prints as a Rust local (none lent, so only this
    /// function's stores reach it), where no block of the round stores to
    /// it: the local.
    fn loaded_bound(
        &self,
        lk: u32,
        li: usize,
        a: &bounds::Sym,
        round: &[u32],
    ) -> Result<String, &'static str> {
        let latch = &self.f.blocks[&lk].block.insts;
        let Op::Load { width, .. } = latch[li].op else {
            return Err("bound not a load");
        };
        let n = bytes(width);
        let local = self.frame.and_then(|fr| fr.local_at(&self.locals, lk, li));
        if a.base == Some(13) || local.is_some() {
            let fr = self.frame.ok_or("bound in the frame's bytes")?;
            let (lo, d, ln) = local.ok_or("bound in the frame's bytes")?;
            if lo.lent || self.holes.shadow_locals {
                return Err("bound in a lent local");
            }
            for k in round {
                let insts = &self.f.blocks[k].block.insts;
                for (i, inst) in insts.iter().enumerate() {
                    if matches!(inst.op, Op::Store { .. })
                        && fr
                            .local_at(&self.locals, *k, i)
                            .is_some_and(|(o, _, _)| o.lo == lo.lo)
                    {
                        return Err("bound's local stored to in a round");
                    }
                }
            }
            return Ok(self.local_read(&lo, d, ln));
        }
        let mut w = self.ram_writes.irq.clone();
        for k in round {
            match self.ram_writes.by_block.get(&(self.f.entry, *k)) {
                Some(b) => w.join(b),
                None => w = writes::Writes::any(),
            }
            for x in exits(self.ctx, &self.f.blocks[k]) {
                match x.plan {
                    Plan::Call { target, .. } => w.join(&self.ram_writes.call(target)),
                    // A call through a pointer: its callees' where the set
                    // is complete (else its block's `any`; unit
                    // `native/lift-for-ram-bounds-games`).
                    Plan::CallVia { .. } | Plan::Dynamic { ret: Some(_), .. } => {
                        match self.ram_writes.via.get(&x.at) {
                            Some(cs) => cs.iter().for_each(|&c| w.join(&self.ram_writes.call(c))),
                            None => w = writes::Writes::any(),
                        }
                    }
                    Plan::Static(t) | Plan::Rekey(t) if !self.f.blocks.contains_key(&t) => {
                        w.join(&self.ram_writes.call(t))
                    }
                    _ => {}
                }
            }
        }
        let (f, m) = match width {
            Width::Byte => ("ld8", ""),
            Width::Half => ("ld16", " & !1"),
            Width::Word => ("ld32", " & !3"),
        };
        if let Some(addr) = a.as_const() {
            let lo = addr & !(n - 1);
            if !matches!(lo >> 24, 0x02 | 0x03) {
                return Err("bound loaded from outside RAM");
            }
            if w.hits(lo, lo + n) {
                return Err("bound's bytes may be stored to in a round");
            }
            return Ok(
                match globals::ram_at(lo).and_then(|o| self.globals.place(o, n)) {
                    Some(p) if p.bit.is_none() => globals::load(&p, n),
                    _ => format!("{f}(g, {lo:#x})"),
                },
            );
        }
        // The BIOS's words at IWRAM's top (the IRQ flags a handler
        // acknowledges, its vector) hold no object a pointer reaches.
        let bios = |&(lo, hi): &(u32, u32)| lo >= 0x0300_7ff0 && hi <= 0x0300_8000;
        if w.any || !w.ranges.iter().all(bios) {
            return Err("RAM may be stored to in a round, the bound through a pointer");
        }
        if w.stack && self.frame.is_none_or(|fr| fr.escaping() > 0) {
            return Err("the frame stored to in a round, the bound through a pointer");
        }
        // Not I/O, whose registers change by themselves.
        let at = latch[..li]
            .iter()
            .rev()
            .find_map(|i| match i.op {
                Op::Insn(a) => Some(a),
                _ => None,
            })
            .unwrap_or(0);
        if self.ctx.disc.rec.accesses.get(&at).is_some_and(|x| {
            x.hull.is_some_and(|(lo, hi)| {
                !(matches!(lo >> 24, 0x02 | 0x03) && matches!(hi >> 24, 0x02 | 0x03))
            })
        }) {
            return Err("bound may be loaded from outside RAM");
        }
        let q = a.base.ok_or("bound's address unknown")?;
        let base = match a.add {
            0 => format!("r{q}"),
            k => format!("r{q}.wrapping_add({k:#x})"),
        };
        Ok(format!("{f}(g, {base}{m})"))
    }

    /// Where loop start `h` (latch `l`, the round `round`, its plan's
    /// exits `outs`) may test the loop's range ([`bounds::Test::Top`]):
    /// the index of its first exit, guarded, and whether that one leaves;
    /// or why not. A jump out of the round, the rest of the block the
    /// round's; or into it, the block's one other exit a plain jump out.
    /// The way out planned as a break to `after` (where falling out of the
    /// loop goes) with the flags dead there; nothing before it but pure
    /// values, reads and flag writes.
    fn start_test(
        &self,
        h: u32,
        l: u32,
        round: &[u32],
        outs: Option<&[plan::Out]>,
        after: Option<usize>,
    ) -> Result<(usize, bool), &'static str> {
        if h == l {
            return Err("the latch");
        }
        let b = &self.f.blocks[&h];
        let insts = &b.block.insts;
        let xs = exits(self.ctx, b);
        let jump = |x: &ExitInfo| match x.plan {
            Plan::Static(t) | Plan::Rekey(t) => Some(t),
            _ => None,
        };
        let x = *xs.first().ok_or("no exit")?;
        if insts[x.index].guard.is_none() {
            return Err("first exit unguarded");
        }
        let tx = jump(&x).ok_or("first exit not a jump")?;
        // Its first exit leaves, the rest of the block a round's; or it
        // stays and the block's one other exit, a jump, leaves.
        let (out, t, leaves, test_end) = if !round.contains(&tx) {
            (0, tx, true, x.index)
        } else {
            let [_, y] = xs[..] else {
                return Err("first exit stays, not two exits");
            };
            let ty = jump(&y).filter(|_| insts[y.index].guard.is_none());
            match ty {
                Some(ty) if !round.contains(&ty) => (1, ty, false, y.index),
                _ => return Err("no exit out of the loop"),
            }
        };
        let quiet = |i: &Inst| {
            pure(&i.op)
                || matches!(
                    i.op,
                    Op::GetReg(_)
                        | Op::GetFlag(_)
                        | Op::SetFlag(..)
                        | Op::YieldFlag(..)
                        | Op::Insn(_)
                        | Op::Timing(_)
                )
        };
        let before = insts[..test_end].iter().enumerate();
        if !before
            .into_iter()
            .all(|(i, inst)| i == x.index || quiet(inst))
        {
            return Err("runs code before its test");
        }
        let outs = outs.ok_or("not printed inside")?;
        let edges = &outs.get(out).ok_or("no exit planned")?.edges;
        let after = after.ok_or("nothing after the loop")?;
        if !matches!(edges[..], [plan::Edge { how: plan::How::Break(y), .. }] if y == after) {
            return Err("exit not out to after the loop");
        }
        if self.live_in.get(&t).is_none_or(|v| v & live::FLAGS != 0) {
            return Err("flags live after the loop");
        }
        Ok((x.index, leaves))
    }

    /// The registers loop `h`'s latch `l` starts each round with a known
    /// value of, for [`bounds::Loop::via`]: each written once in the round
    /// (and by no call there), in a block other than the latch that every
    /// way from the start to the latch passes, as a [`bounds::Sym`] over
    /// the counter `r` and the registers `kept` nothing in the loop
    /// writes, all as they were at the loop's start (unit
    /// `native/lift-for-step-via`: agbcc's `r9 = r8 + 1` early in the
    /// body, `r8 = r9 as u8` in the latch).
    #[allow(clippy::too_many_arguments)]
    fn step_via(
        &self,
        r: usize,
        kept: u16,
        by_calls: u16,
        l: u32,
        h: u32,
        round: &[u32],
        edges: &[(u32, usize, u32)],
    ) -> Vec<(usize, bounds::Sym)> {
        // Whether every way from the start to the latch within the round
        // passes block `d`.
        let on_every_way = |d: u32| {
            if d == h {
                return true;
            }
            let mut seen: Vec<u32> = vec![h];
            let mut go: Vec<u32> = vec![h];
            while let Some(k) = go.pop() {
                for e in edges.iter().filter(|e| e.0 == k) {
                    let t = e.2;
                    if t == l {
                        return false;
                    }
                    if t != d && t != h && round.contains(&t) && !seen.contains(&t) {
                        seen.push(t);
                        go.push(t);
                    }
                }
            }
            true
        };
        let mut via = Vec::new();
        for q in 0..13 {
            if q == r || by_calls & 1 << q != 0 {
                continue;
            }
            let set = |i: &Inst| matches!(i.op, Op::SetReg(x, _) if x.index() == q);
            let mut at = round
                .iter()
                .filter(|k| self.f.blocks[*k].block.insts.iter().any(set));
            let (Some(&d), None) = (at.next(), at.next()) else {
                continue;
            };
            let insts = &self.f.blocks[&d].block.insts;
            if d == l || insts.iter().filter(|i| set(i)).count() != 1 || !on_every_way(d) {
                continue;
            }
            // The counter is written only by the latch: at `d` it is as
            // at the loop's start.
            let mut regs: [Option<bounds::Sym>; 16] = Default::default();
            for (x, s) in regs.iter_mut().enumerate() {
                if x == r || kept & 1 << x != 0 {
                    *s = Some(bounds::Sym::reg(x));
                }
            }
            bounds::eval(insts, &mut regs, insts.len());
            if let Some(s) = regs[q].take()
                && s.base.is_none_or(|b| b < 16)
            {
                via.push((q, s));
            }
        }
        via
    }

    /// The keys an exit's printed code may jump to ([`FnPrinter::exit`]):
    /// those in this function are its edges.
    fn jumps(&self, op: &Op, x: &ExitInfo) -> Vec<u32> {
        exit_targets(self.ctx, self.holes, op, x)
    }

    /// A sequence of nodes: falling off one but the last goes to the
    /// next (the code after a labelled block, which its node says);
    /// falling off the last where falling off the sequence goes.
    ///
    /// A labelled block nothing breaks out of, whose body falls off at
    /// one `match` or jump table arm alone (its last block's, which
    /// marks it: [`fall_mark`]), takes the code after it into that arm
    /// (unit `native/lift-join-shape`).
    fn seq(&mut self, seq: &[plan::Node]) -> String {
        let (outer, direct) = (self.fall, self.direct);
        let mut s = String::new();
        let mut i = 0;
        while i < seq.len() {
            let last = i + 1 == seq.len();
            self.fall = if last { outer } else { None };
            self.direct = if last { direct } else { None };
            let plan::Node::Labeled { label, body } = &seq[i] else {
                let n = self.node(&seq[i]);
                i += 1;
                s.push_str(&n);
                continue;
            };
            i += 1;
            let (n, mut rest) = self.labeled(*label, body, &seq[i..], (outer, direct));
            let (mark, end) = (fall_mark(*label), arm_end(*label));
            if n.matches(&mark).count() == 1
                && !n.contains(&format!("break 'b{label};"))
                && i < seq.len()
            {
                self.fall = outer;
                self.direct = direct;
                let rest = match rest.take() {
                    Some(r) => r,
                    None => self.seq(&seq[i..]),
                };
                let n = n.replacen(&mark, &format!("\n{rest}"), 1);
                // Its `match` now ends the sequence: an arm's `break` to
                // where falling off it goes is its end.
                let mut parts: Vec<String> = n.split(&end).map(str::to_string).collect();
                let n = match outer {
                    Some(o) => {
                        let k = parts.len();
                        let mut fell = false;
                        for p in &mut parts[..k - 1] {
                            let q = fall_off(p, o);
                            fell |= q != *p;
                            *p = q;
                        }
                        let n = parts.concat();
                        // Those arms now fall off it too: the code after
                        // it can't go into the one arm the code just
                        // moved in marked.
                        if fell {
                            n.replace(&fall_mark(o), "").replace(&arm_end(o), "")
                        } else {
                            n
                        }
                    }
                    None => parts.concat(),
                };
                s.push_str(&n);
                break;
            }
            s.push_str(&n.replace(&mark, "").replace(&end, ""));
            // The code after it, printed already to see if it only returns.
            if let Some(r) = rest {
                s.push_str(&r);
                break;
            }
        }
        (self.fall, self.direct) = (outer, direct);
        s
    }

    /// An update on the way to a return, or one that only some arms
    /// execute before rejoining. The latter can fall through to the
    /// outer join. Calls, waits and a common final store stay shared.
    fn suffix_end(&self, label: usize, bypass: bool) -> Option<regions::End> {
        use regions::End;
        let mut key = self.key_of(label);
        for depth in 0..=2 {
            let block = &self.f.blocks[&key];
            let xs = exits(self.ctx, block);
            match &xs[..] {
                [x] if x.idle == Idle::No && matches!(x.plan, Plan::Dynamic { ret: None, .. }) => {
                    return (self.lr_ret
                        && !block
                            .block
                            .insts
                            .iter()
                            .any(|i| matches!(i.op, Op::Store { .. }))
                        && self
                            .sums
                            .get(self.f.entry)
                            .is_some_and(|s| s.lr_returns.contains(&x.at)))
                    .then_some(End::Return);
                }
                [
                    ExitInfo {
                        plan: Plan::Static(to),
                        idle: Idle::No,
                        ..
                    },
                ] if self.labels.contains_key(to) => key = *to,
                _ => return (depth > 0 && bypass).then_some(End::Join),
            }
        }
        bypass.then_some(End::Join)
    }

    /// Labelled block `label`'s code (`body`), and the code after it
    /// (`after`, if printed here). Its `break`s go where the code
    /// after it only returns, or where each ends an `if`'s arm at the top
    /// of what falls to its end ([`joins`], native/lift-arm-values), or,
    /// failing that, where the code after it only restores the stack and
    /// returns (an early return at the decision); it is
    /// printed bare when none is left. `outer` is the sequence's fall and
    /// direct, which its last node takes.
    fn labeled(
        &mut self,
        label: usize,
        body: &[plan::Node],
        after: &[plan::Node],
        outer: (Option<usize>, Option<usize>),
    ) -> (String, Option<String>) {
        let off = std::env::var_os("GBAA_JOINS").is_some_and(|v| v == "off");
        let mut rest = None;
        if !off
            && let Some(part) = regions::Suffix::of(label, body, after, outer.0)
            && let Some(end) = self.suffix_end(label, part.bypass)
            && self.loops.is_empty()
        {
            (self.fall, self.direct) = outer;
            let mut code = self.seq(after);
            if part.fits(&code) && (!part.terminal || joins::return_only(&code, "").is_none()) {
                if let Some(next) = part.next
                    && !self.suffixes.contains_key(&next)
                {
                    writeln!(code, "    break 'b{next};").unwrap();
                }
                self.suffixes.insert(label, code);
                // Keep an implicit successor explicit until its own join.
                // Other arms can still fall through to a different join.
                self.fall = outer
                    .0
                    .filter(|l| end == regions::End::Join || Some(*l) != part.next);
                self.direct = None;
                let before = self.seq(body);
                (self.fall, self.direct) = outer;
                self.suffixes.remove(&label);
                return (before, Some(String::new()));
            }
            rest = Some(code);
        }
        let last = after.is_empty();
        self.fall = if last { outer.0 } else { None };
        self.direct = if last { outer.1 } else { None };
        let saved = (self.fall.replace(label), self.direct.replace(label));
        self.join_depth += 1;
        let mut b = self.seq(body);
        self.join_depth -= 1;
        (self.fall, self.direct) = saved;
        self.tail_for = false;
        let brk = format!("break 'b{label};");

        if !b.contains(&brk) || off {
            if off && b.contains(&brk) {
                self.soft.labelled_blocks += 1;
                b = format!("    'b{label}: {{\n{b}    }}\n");
            }
            return (b, rest);
        }
        // A tail restoring the stack before it returns is copied only
        // where the breaks can't join as an `if`'s arms instead: copies
        // of it at each arm's end read worse than the one join.
        let mut late = None;
        if !after.is_empty() {
            (self.fall, self.direct) = outer;
            let r = rest.take().unwrap_or_else(|| self.seq(after));
            if let Some(ret) = joins::return_only(&r, &b) {
                if joins::sets(ret) {
                    late = Some(ret.to_string());
                } else {
                    self.soft.joins_to_return += 1;
                    b = b.replace(&brk, &format!("\n{ret}\n"));
                }
            }
            rest = Some(r);
        }
        // A `match` arm's marks for the code after it stay where they are.
        let left = if b.contains(&brk) && !b.contains(['\u{1}', '\u{2}']) {
            match joins::else_join(&b, &brk) {
                Ok(t) => {
                    self.soft.joins_to_else += 1;
                    b = t;
                    None
                }
                Err(why) => Some(why),
            }
        } else if b.contains(&brk) {
            Some(joins::Left::Marked)
        } else {
            None
        };
        if let Some(why) = left {
            match late {
                Some(ret) => {
                    self.soft.joins_to_return += 1;
                    b = b.replace(&brk, &format!("\n{ret}\n"));
                }
                None => *self.soft.joins_left.entry(why).or_default() += 1,
            }
        }
        if !b.contains(&brk) && diverges(&b) {
            // Every exit is now explicit, including the final one.
            rest = Some(String::new());
        }
        if b.contains(&brk) {
            self.soft.labelled_blocks += 1;
            b = format!("    'b{label}: {{\n{b}    }}\n");
        }
        (b, rest)
    }

    fn node(&mut self, n: &plan::Node) -> String {
        match n {
            plan::Node::Block { node, exits } => {
                let k = self.key_of(*node);
                let outer = self.edges.take();
                self.block_direct = self.direct.take();
                let outs = exits.clone();
                let body = self.block_with(k, outs);
                self.edges = outer;
                format!("    pc({k:#010x});\n{body}")
            }
            plan::Node::Loop { label, body } => {
                let is_for = self.fors.contains_key(label);
                let head = match self.fors.get(label) {
                    Some(f) => {
                        self.soft.loops_for += 1;
                        let m = if f.mutable { "mut " } else { "" };
                        format!("for {m}r{} in {}", f.reg, f.range())
                    }
                    None => {
                        self.soft.loops_plain += 1;
                        "loop".to_string()
                    }
                };
                // Falling out of the loop goes where falling off it does;
                // falling off its body goes round again.
                let after = self.fall.take();
                // A `for` tested at its start runs out where its start's
                // exit goes ([`FnPrinter::find_fors`] took it from there).
                if let Some(&y) = self.top_fors.get(label) {
                    assert_eq!(after, Some(y), "loop {label}'s start's exit");
                }
                let direct = self.direct.take();
                let mut round = body.clone();
                let mut ends = Vec::new();
                regions::round_end(&mut round, *label, &mut ends);
                self.loops.push(regions::Loop {
                    ends,
                    label: *label,
                    after,
                    depth: self.join_depth,
                    named: false,
                });
                let b = self.seq(&round);
                let scope = self.loops.pop().unwrap();
                (self.fall, self.direct) = (after, direct);
                if let Some(f) = self.fors.get(label)
                    && counter_arith(&b, f.reg)
                {
                    self.soft.for_counter_arith += 1;
                }
                let first = match self.fors.get(label) {
                    Some(f) if self.first_lets.contains(label) => {
                        format!("    let r{0}_first: u32 = r{0};\n", f.reg)
                    }
                    _ => String::new(),
                };
                let name = if scope.named {
                    format!("'l{label}: ")
                } else {
                    String::new()
                };
                let s = format!("{first}    {name}{head} {{\n{b}    }}\n");
                self.tail_for = is_for;
                s
            }
            // Printed bare where nothing breaks out of it ([`Self::labeled`]).
            plan::Node::Labeled { .. } => unreachable!("FnPrinter::seq prints a labelled block"),
            // v1's `loop { match b }` over the region's blocks, entered at
            // the label the edge into it set; leaving it, `match b` picks
            // the edge on.
            plan::Node::Region {
                label,
                blocks,
                exits,
                ..
            } => {
                let mut s = format!("    'r{label}: loop {{\n        match b {{\n");
                let outer = (self.region.replace(*label), self.edges.take());
                let fall = self.fall.take();
                let direct = self.direct.take();
                for b in blocks {
                    let plan::Node::Block { node, exits } = b else {
                        unreachable!("a region holds blocks")
                    };
                    let k = self.key_of(*node);
                    let body = self.block_with(k, exits.clone());
                    writeln!(
                        s,
                        "            {node} => {{ pc({k:#010x});\n{body}            }}"
                    )
                    .unwrap();
                }
                (self.region, self.edges) = outer;
                (self.fall, self.direct) = (fall, direct);
                s.push_str("            _ => unreachable!(),\n        }\n    }\n");
                let mut tail_for = false;
                if !exits.is_empty() {
                    s.push_str("    match b {\n");
                    for e in exits {
                        self.tail_for = false;
                        let t = self.edge(e);
                        tail_for |= self.tail_for;
                        writeln!(s, "        {} => {{ {t} }}", e.to).unwrap();
                    }
                    s.push_str("        _ => unreachable!(),\n    }\n");
                }
                self.tail_for = tail_for;
                s
            }
        }
    }

    /// Block `k`'s code, its exits' jumps taking `outs`, by exit.
    fn block_with(&mut self, k: u32, outs: Vec<plan::Out>) -> String {
        let saved = self.outs.replace(outs);
        let cur = self.cur;
        let s = self.block_at(k);
        self.outs = saved;
        self.cur = cur;
        s
    }

    /// A planned edge's code: what follows the jump to its target. A jump
    /// into a region, or out of one, sets `b` to its target's label, which
    /// the region's `match b` reads.
    fn edge(&mut self, e: &plan::Edge) -> String {
        if let Some(code) = self.suffixes.get(&e.to) {
            debug_assert!(matches!(e.how, plan::How::Next | plan::How::Break(_)));
            return format!("\n{code}");
        }
        let set = if self.in_region[e.to] || matches!(e.how, plan::How::Leave) {
            format!("b = {}; ", e.to)
        } else {
            String::new()
        };
        let then = match &e.how {
            // Where falling out of a loop goes, out of the loop.
            plan::How::Break(l) => match self
                .loops
                .iter()
                .rev()
                .find(|a| a.after == Some(*l))
                .map(|a| a.label)
            {
                Some(x) => regions::jump(&mut self.loops, self.join_depth, x, false),
                None => format!("break 'b{l};"),
            },
            plan::How::Continue(l) => regions::jump(&mut self.loops, self.join_depth, *l, true),
            plan::How::Next => String::new(),
            plan::How::Inline(seq) => {
                let seq = seq.clone();
                let region = self.region.take();
                let tail = std::mem::take(&mut self.tail_edge);
                let fall = if tail { self.fall } else { None };
                let outer = std::mem::replace(&mut self.fall, fall);
                let direct = self.direct.take();
                let s = format!("\n{}", self.seq(&seq));
                (self.fall, self.direct) = (outer, direct);
                self.tail_edge = tail;
                self.region = region;
                s
            }
            plan::How::Goto => format!(
                "continue 'r{};",
                self.region.expect("a goto inside a region")
            ),
            plan::How::Leave => {
                format!("break 'r{};", self.region.expect("a leave inside a region"))
            }
        };
        format!("{set}{then}")
    }

    /// A block's accesses printed as a typed global's field, and the
    /// address arithmetic only they used, which isn't printed; the
    /// computed accesses into one global; and those through a heap
    /// `Ref<T>` ([`FnPrinter::block`]; `cur` the block).
    #[allow(clippy::type_complexity)]
    fn accesses(
        &self,
        insts: &[Inst],
    ) -> (Vec<Option<Place>>, Vec<Option<Obj>>, Vec<Option<HeapRef>>) {
        let mut typed: Vec<Option<Place>> = insts
            .iter()
            .map(|inst| {
                let (a, w) = const_access(insts, &inst.op)?;
                self.globals.place(a, w)
            })
            .collect();
        // The computed accesses into one global (native/ref-in-object),
        // which print their address: the pointer finds or checks the field.
        let mut pc = 0;
        let objs: Vec<Option<Obj>> = insts
            .iter()
            .enumerate()
            .map(|(i, inst)| {
                if let Op::Insn(a) = inst.op {
                    pc = a;
                }
                if const_access(insts, &inst.op).is_some() {
                    return None;
                }
                let (lo, hi, w) = computed_ram(self.ctx, insts, i, pc)?;
                self.globals
                    .object(globals::guest(lo), globals::guest(hi), w)
            })
            .collect();
        // The bitfields the accesses through a typed pointer name
        // (native/lift-bitfields).
        let bitfields = self.bitfields(insts);
        // The accesses the value sets don't bound that the heap's run
        // types (native/ref-heap): a field through a `Ref<T>`, which
        // prints its address too.
        let mut pc = 0;
        let mut refs: Vec<Option<HeapRef>> = insts
            .iter()
            .enumerate()
            .map(|(i, inst)| {
                if let Op::Insn(a) = inst.op {
                    pc = a;
                }
                let (Op::Load { addr, .. } | Op::Store { addr, .. }) = inst.op else {
                    return None;
                };
                if typed[i].is_some() || objs[i].is_some() {
                    return None;
                }
                // A load from one of ROM's statics indexes it instead
                // (native/rom-data-statics).
                if self.rom_static(insts, &inst.op, pc).is_some() {
                    return None;
                }
                let heap = (self.vsa_where(insts, addr, pc) == Where::Unknown)
                    .then(|| self.heap.access.get(&(self.f.entry, self.cur, i)).copied())
                    .flatten();
                // Else through a pointer the names files type
                // (native/lift-typed-access), where it lands on a field:
                // not a frame's local, which prints as one. One that is a
                // typed pointer plus a scaled index prints as an element
                // (native/lift-index-names), where it names one: that
                // takes the place of its bitfields (native/lift-bitfields).
                let mut idx = None;
                let mut bits = bitfields.bits.get(&i).copied();
                let (f, named) = match heap {
                    Some(f) => (f, false),
                    None => {
                        let at = self.field_at.get(&(self.cur, i))?;
                        let maps = self.holes.fields.as_deref()?;
                        let width = match inst.op {
                            Op::Load { width, .. } | Op::Store { width, .. } => bytes(width),
                            _ => unreachable!(),
                        };
                        let local = self.in_local(i);
                        if local {
                            return None;
                        }
                        idx = self.field_idx.get(&(self.cur, i)).filter(|x| {
                            fields::pointer_indexed(&maps.types, x, width, "", "", "").is_some()
                        });
                        if idx.is_some() {
                            bits = None;
                        }
                        // Bitfields it names none of: through the
                        // accessor of all it holds.
                        let joined = bits.is_none() && self.holds_bitfields(i, inst);
                        let printed = match (idx, joined) {
                            (Some(_), _) => true,
                            (None, true) => maps.types.joined(&at.ty, at.off, width).is_some(),
                            (None, false) => {
                                fields::pointer(&maps.types, at, width, "", 0, bits).is_some()
                            }
                        };
                        if !printed {
                            return None;
                        }
                        let f = heap::Field {
                            ty: 0,
                            off: at.off,
                            width: width as u8,
                        };
                        (f, true)
                    }
                };
                // Through the pointer the address adds a constant to, if
                // that's in the object: the addition isn't printed. And
                // the one that adds a constant to, and so on, while the
                // constants stay in it (`p + 0x888 + 4` is `p`;
                // readable/index-fold).
                let plus = |v: ValueId, off: u32| match insts[v.index()].op {
                    Op::Bin(BinOp::Add, x, y) if konst(insts, v).is_none() => {
                        match (konst(insts, x), konst(insts, y)) {
                            (None, Some(c)) if c <= off => Some((x, c)),
                            (Some(c), None) if c <= off => Some((y, c)),
                            _ => None,
                        }
                    }
                    // Thumb's `adds rd, rn, #k` (agbcc's address of a
                    // field past a load's reach), for a named field.
                    Op::Adc { a, b, c }
                        if named && matches!(insts[c.index()].op, Op::Bit(false)) =>
                    {
                        match (konst(insts, a), konst(insts, b)) {
                            (None, Some(c)) if c <= off => Some((a, c)),
                            (Some(c), None) if c <= off => Some((b, c)),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                let mut base = plus(addr, f.off);
                while let Some((x, c)) = base
                    && let Some((y, d)) = plus(x, f.off - c)
                {
                    base = Some((y, c + d));
                }
                let (base, ix, ix2) = match idx {
                    Some(x) => (Some((x.base, 0)), Some(x.i), x.j.map(|(j, _)| j)),
                    None => (base, None, None),
                };
                Some(HeapRef {
                    f,
                    base,
                    idx: ix,
                    idx2: ix2,
                    named,
                    bits: bits.filter(|_| named),
                    fold: None,
                    joined: named
                        && ix.is_none()
                        && bits.is_none()
                        && self.holds_bitfields(i, inst),
                })
            })
            .collect();
        // A fold needs its load printed by name too: it takes its place.
        for (&s, fold) in &bitfields.folds {
            let named = |i: usize| refs[i].is_some_and(|r| r.named && r.bits.is_some());
            if named(s) && named(fold.load) {
                refs[s].as_mut().expect("named").fold = Some(*fold);
            }
        }
        // A struct global's bitfield the code names prints as its getter
        // or setter (native/lift-global-bitfields).
        for (&i, &bits) in &bitfields.bits {
            let Some((a, w)) = const_access(insts, &insts[i].op) else {
                continue;
            };
            let (Some(p), Some((owner, ident))) =
                (&mut typed[i], self.globals.bitfield(a, w, bits))
            else {
                continue;
            };
            p.bit = Some(globals::Bit {
                owner,
                ident,
                lo: bits.0,
                read: bitfields.reads.contains(&i),
                fold: None,
                set: bitfields.sets.contains(&i).then_some(bits.0),
            });
        }
        for (&s, fold) in &bitfields.folds {
            let named = |i: usize| typed[i].as_ref().is_some_and(|p| p.bit.is_some());
            if named(s) && named(fold.load) {
                typed[s]
                    .as_mut()
                    .and_then(|p| p.bit.as_mut())
                    .expect("named")
                    .fold = Some(*fold);
            }
        }
        (typed, objs, refs)
    }

    /// Each load and store of the block from `from` on whose RAM place
    /// the lift knows, into [`Soft::touches`] ([`find_field`]): a
    /// constant address, one the value sets bound (each element of an
    /// array global it indexes, else each aligned slot of its range), or
    /// a field through a pointer the names files type.
    fn touches(&mut self, insts: &[Inst], from: usize, objs: &[Option<Obj>]) {
        let mut pc = 0;
        for (i, inst) in insts.iter().enumerate() {
            if let Op::Insn(a) = inst.op {
                pc = a;
            }
            let write = match inst.op {
                Op::Store { .. } => true,
                Op::Load { .. } => false,
                _ => continue,
            };
            if i < from {
                continue;
            }
            let place = if let Some((lo, w)) = const_access(insts, &inst.op) {
                find_field::Place::Ram {
                    lo,
                    hi: lo,
                    w,
                    stride: w,
                }
            } else if let Some((lo, hi, w)) = computed_ram(self.ctx, insts, i, pc) {
                let stride = match &objs[i] {
                    Some(Obj::Index { elem, .. }) => (*elem).max(w),
                    _ => w,
                };
                find_field::Place::Ram { lo, hi, w, stride }
            } else if let Some((at, w, _)) = self.typed_access(i, inst) {
                find_field::Place::Typed {
                    ty: at.ty.clone(),
                    off: at.off,
                    w,
                }
            } else {
                continue;
            };
            self.soft.touches.push(find_field::Touch {
                func: self.f.entry,
                at: pc,
                write,
                place,
            });
        }
    }

    /// The bitfields access `i` of the block can name through a pointer
    /// the names files type ([`fields`], [`crate::types::Types::bits_at`]):
    /// empty for any other access or inst, or one that holds bitfields
    /// with no accessor of its width.
    fn bitfield_unit(&self, i: usize, inst: &Inst) -> Vec<(u32, u32)> {
        match self.typed_access(i, inst) {
            Some((at, w, maps)) => maps.types.bits_at(&at.ty, at.off, w),
            None => Vec::new(),
        }
    }

    /// Whether access `i` of the block holds a bitfield (with others or
    /// not) through a pointer the names files type
    /// ([`crate::types::Types::joined`]).
    fn holds_bitfields(&self, i: usize, inst: &Inst) -> bool {
        self.typed_access(i, inst)
            .is_some_and(|(at, w, maps)| maps.types.joined(&at.ty, at.off, w).is_some())
    }

    /// Access `i` through a pointer the names files type, not a frame's
    /// local: where it is in its object, its width and the types.
    fn typed_access(&self, i: usize, inst: &Inst) -> Option<(&fields::At, u32, &fields::Maps)> {
        let (Op::Load { width, .. } | Op::Store { width, .. }) = inst.op else {
            return None;
        };
        let at = self.field_at.get(&(self.cur, i))?;
        let maps = self.holes.fields.as_deref()?;
        let local = self.in_local(i);
        (!local).then_some((at, bytes(width), maps))
    }

    /// The block's bitfield accesses ([`bitfields`]): which field each
    /// names, and the stores printed as `set_bits`; through a typed
    /// pointer or into a struct global at its constant address.
    fn bitfields(&self, insts: &[Inst]) -> bitfields::Found {
        if self.holes.fields.is_none() {
            return bitfields::Found::default();
        }
        let unread = self.dead.get(&self.cur).filter(|d| d.len() == insts.len());
        bitfields::find(
            insts,
            |i| match const_access(insts, &insts[i].op) {
                // A struct global's, at its constant address
                // (native/lift-global-bitfields).
                Some((a, w)) => self.globals.bits_at(a, w),
                None if self.holds_bitfields(i, &insts[i]) => self.bitfield_unit(i, &insts[i]),
                None => Vec::new(),
            },
            |i| unread.is_some_and(|d| d[i]),
        )
    }

    /// The text the block's constants point at (unit `native/lift-text`),
    /// by the constant's inst: each address once, where the map has a
    /// text table ([`Holes::text`]). One line each: a line break in the
    /// text prints as `\n`.
    fn text_notes(&self, insts: &[Inst]) -> BTreeMap<usize, String> {
        let mut out = BTreeMap::new();
        let Some(map) = self.holes.text.as_deref() else {
            return out;
        };
        let mut said = BTreeSet::new();
        for (i, inst) in insts.iter().enumerate() {
            let (Op::Const(x) | Op::Pool(x)) = inst.op else {
                continue;
            };
            if !(0x0800_0000..0x0a00_0000).contains(&x) || !said.insert(x) {
                continue;
            }
            if let Some(n) = crate::lower::word_note(self.ctx, map, x, false) {
                out.insert(i, n.replace('\r', "\\r").replace('\n', "\\n"));
            }
        }
        out
    }

    /// A block's code. An exit in its middle may print its target inline,
    /// another block: this one's names by inst are put back after.
    fn block(&mut self, insts: &[Inst], xs: &[ExitInfo], thumb: bool) -> String {
        let load_values = std::mem::take(&mut self.load_values);
        let arg_sums = std::mem::take(&mut self.arg_sums);
        let named_writes = std::mem::take(&mut self.named_writes);
        let s = self.block_code(insts, xs, thumb);
        self.load_values = load_values;
        self.arg_sums = arg_sums;
        self.named_writes = named_writes;
        s
    }

    fn block_code(&mut self, insts: &[Inst], xs: &[ExitInfo], thumb: bool) -> String {
        let mut s = String::new();
        let mut at = 0u32;
        let ind = "                ";
        let from = std::mem::take(&mut self.rest_from);
        let (typed, objs, refs) = self.accesses(insts);
        if self.holes.find_touches {
            self.touches(insts, from, &objs);
        }
        self.load_values = (0..insts.len())
            .filter(|&i| matches!(insts[i].op, Op::Load { .. }))
            .filter_map(|i| Some((i, self.access_values(insts, i, &typed, &refs)?)))
            .collect();
        self.arg_sums = self.arg_sums(insts, xs);
        self.named_writes = self.named_writes(insts, xs);
        let banks = self.store_banks(insts, &typed, &objs, &refs);
        let banked = match self.banked.get(&self.cur) {
            Some(r) if r.len() == insts.len() => r.clone(),
            _ => vec![false; insts.len()],
        };
        self.soft
            .ref_tys
            .extend(refs.iter().flatten().filter(|r| !r.named).map(|r| r.f.ty));
        let dead = dead_addresses(insts, &typed);
        // Conditions as comparisons and bit tests (native/lift-branch-conditions).
        let conds = cond::forms(insts);
        self.soft.raw_flag_branches += cond::raw(insts, &conds);
        // A compare of any value with a family of named values (a register
        // holding an enum parameter or a call's named result, a spilled
        // one's reload; [`FnPrinter::value_family`]) names its constant
        // too (readable/constants-by-name).
        self.compare_values(insts, &conds);
        // The writes of registers and flags nothing reads after them
        // (`dead_writes`), left out but with `--keep-dead-writes`.
        let unread: Vec<bool> = match self.dead.get(&self.cur) {
            Some(d) if d.len() == insts.len() => d.clone(),
            _ => vec![false; insts.len()],
        };
        let keep = self.holes.keep_dead_writes;
        // A `for`'s step, which its range takes the place of.
        let step = self.steps.get(&self.cur).copied();
        // A pointer stepped beside it, which its element takes the place
        // of ([`FnPrinter::stepped_ptrs`]).
        let ptr_steps = self.ptr_steps.get(&self.cur).cloned().unwrap_or_default();
        // A frame nothing is in memory of prints no sp arithmetic
        // (native/lift-frame-gone).
        let frameless = self.frameless;
        let mut skip: Vec<bool> = unread
            .iter()
            .enumerate()
            .map(|(i, &u)| {
                (u && !keep)
                    || step == Some(i)
                    || ptr_steps.contains(&i)
                    || (frameless && matches!(insts[i].op, Op::SetReg(r, _) if r.index() == 13))
            })
            .collect();
        // A bitfield's load a `set_bits` takes the place of.
        for f in refs.iter().flatten().filter_map(|r| r.fold) {
            skip[f.load] = true;
        }
        for f in typed.iter().flatten().filter_map(|p| p.bit.as_ref()?.fold) {
            skip[f.load] = true;
        }
        // A compare tree at the block's end prints as a `match`: its
        // tests' guards aren't printed, its register and flag writes are
        // its arms'.
        let cur = self.cur;
        let outs = self.outs.clone();
        // A run of two tests or more; else one test whose block goes on
        // comparing, two or more in all.
        let tree = self
            .switch_tree(cur, insts, xs, outs.as_deref(), 0, 2)
            .or_else(
                |n| match self.switch_tree(cur, insts, xs, outs.as_deref(), 0, 1) {
                    Ok(t) if t.tests() >= 2 => Ok(t),
                    _ => Err(n),
                },
            );
        let tree = match tree {
            // The rest of a block whose run another's arm printed.
            _ if from > 0 => None,
            // A `for`'s block: its range stands for the jump back's test.
            _ if step.is_some() => None,
            Ok(t) => match switch::arms(&t) {
                Some(a) => Some((t, a)),
                None => {
                    self.soft.compare_trees_left += 1;
                    None
                }
            },
            Err(n) => {
                self.soft.compare_trees_left += usize::from(n >= 2);
                None
            }
        };
        // The tests' guards print nothing; the value compared prints as a
        // `let` the `match` reads.
        self.unguard = (0..insts.len())
            .map(|i| {
                tree.as_ref()
                    .is_some_and(|(t, _)| t.run.tests.iter().any(|&(j, _)| j == i))
            })
            .collect();
        let scrutinee = tree.as_ref().map(|(t, _)| t.run.value);
        self.scrutinee = scrutinee;
        // The narrowing idioms and shifts by a constant, printed over the
        // value they narrow or shift ([`narrow`]).
        let none = BTreeMap::new();
        let known = narrow::values(insts, self.starts.get(&self.cur).unwrap_or(&none));
        // A load's rotate by an amount proven 0 prints as the load
        // ([`aligned`]): proven by the address's arithmetic, from the
        // registers as the block starts (its callers' and earlier blocks'
        // facts, [`FnPrinter::zero_starts`]), or by the prelude's check of
        // a heap object's or a typed field's pointer.
        let start = self
            .zstarts
            .get(&self.cur)
            .copied()
            .unwrap_or(aligned::NONE);
        let kz = aligned::zero_bits(insts, &known, &start);
        let kz_alone =
            (start != aligned::NONE).then(|| aligned::zero_bits(insts, &known, &aligned::NONE));
        let checked: Vec<bool> = (0..insts.len())
            .map(|i| {
                // A stack local's slot is at an offset its accesses'
                // widths divide, from the entry sp ([`frame`]).
                let local = self.in_local(i);
                let heap = typed[i].is_none()
                    && objs[i].is_none()
                    && refs[i].is_some()
                    && self.callers_off(i).is_none();
                matches!(insts[i].op, Op::Load { .. }) && ((local && !self.mixed_access(i)) || heap)
            })
            .collect();
        let zero = aligned::zero_shifts(insts, &kz, &checked);
        // Those its address proves aligned print with no `& !3`: in a
        // guest-pc build, `ld32` and `ld16` check it (native/lift-aligned-params).
        for (i, inst) in insts.iter().enumerate() {
            if let Op::Shift { v, amount, .. } = inst.op
                && kz[amount.index()] | !0xff == u32::MAX
                && let Some(l) = aligned::load_shift(insts, v, amount)
            {
                self.aligned_loads.insert((self.cur, l));
                if kz_alone
                    .as_ref()
                    .is_some_and(|z| z[amount.index()] | !0xff != u32::MAX)
                {
                    self.soft
                        .rotates_by_flow
                        .insert((self.f.entry, self.cur, i));
                }
            }
        }
        let forms: Vec<_> = (0..insts.len())
            .map(|i| match insts[i].op {
                Op::Shift { v, .. } if zero[i] => Some((v, narrow::Form::Same)),
                _ => narrow::form(insts, &known, i),
            })
            .collect();
        let pairs = narrow::guest_pairs(&self.f.blocks[&self.cur].insns);
        self.soft.shift_pairs.extend(&pairs);
        self.blind = self.blind_exits(insts, xs);
        let quiet = self.quiet_loads(insts, &typed, &objs, &refs);
        self.quiet = quiet.clone();
        // The regions printed as a helper's call ([`helpers`]): their
        // roots read the inputs, and what only they read is left out.
        let whole_block = from == 0 && tree.is_none() && step.is_none();
        self.helper_sites(
            insts,
            &typed,
            &refs,
            &conds,
            &forms,
            &mut skip,
            &dead,
            whole_block,
        );
        let uses = self.uses(insts, &typed, &refs, &skip, &dead, &conds, &forms);
        let used: Vec<bool> = uses.iter().map(|&n| n > 0).collect();
        // The values printed inside their use, not as `let`s (unit
        // `native/lift-inline-temps`); the block's own, a nested block's
        // (an inlined edge's) set aside while that prints.
        let mut inline = self.inline(insts, &typed, &refs, &skip, &dead, &uses, &conds, &forms);
        // A rotate proven 0 is its load's name wherever it is read, not a
        // `let` copying it; or, its one use, the expression inlined. But
        // not where a condition's form names it (its text prints `vN`).
        let named: BTreeSet<usize> = conds
            .iter()
            .flatten()
            .filter(|f| !f.takes_inlined())
            .flat_map(|f| f.uses.iter().map(|x| x.index()))
            .collect();
        for (i, f) in forms.iter().enumerate() {
            if let Some((x, narrow::Form::Same)) = f
                && !inline[x.index()]
                && !named.contains(&i)
            {
                inline[i] = true;
            }
        }
        if let Some(x) = scrutinee {
            inline[x.index()] = false;
        }
        for &(b, i) in self.helper_at.keys() {
            if b == self.cur {
                inline[i] = false;
            }
        }
        self.unguard = Vec::new();
        self.blind = Vec::new();
        self.quiet = Vec::new();
        self.scrutinee = None;
        let outer = std::mem::replace(&mut self.inl, vec![None; insts.len()]);
        let outer_links = std::mem::replace(&mut self.links, vec![None; insts.len()]);
        let outer_uses = std::mem::replace(&mut self.uses_now, uses.clone());
        // A register value only this block reads prints as a `let`
        // ([`live::block_local`]), but in a block printed in pieces (a
        // compare tree's, a `for`'s): its reads go by `bound`.
        let outer_bound = std::mem::take(&mut self.bound);
        // Only where something printed reads it: a call or return by
        // name, or a read whose value is used; else it is the write it
        // was (a value a call's result overwrites, say).
        let local: Vec<bool> = match self.local.get(&self.cur) {
            Some(l) if l.len() == insts.len() && from == 0 && tree.is_none() && step.is_none() => l
                .iter()
                .map(|l| {
                    l.as_ref()
                        .is_some_and(|l| l.by_exit || l.reads.iter().any(|&j| used[j]))
                })
                .collect(),
            _ => vec![false; insts.len()],
        };
        // Where falling off the block goes: the labelled block its last
        // exit falls to the end of. A guarded exit that breaks to it
        // prints as an `if` whose `else` is the rest of the block (unit
        // `native/lift-join-shape`); what closes each, innermost last.
        let fall = self.fall.filter(|_| self.outs.is_some());
        // Whether its ways of falling off are its labelled block's.
        let direct = self.block_direct.take().filter(|_| from == 0);
        let latch = if tree.is_none() && from == 0 {
            self.loops
                .last()
                .and_then(|scope| regions::latch(scope, self.labels[&cur], outs.as_deref()?, xs))
        } else {
            None
        };
        let decision = (|| {
            if tree.is_some() || from != 0 || step.is_some() || self.psr.is_some() {
                return None;
            }
            let d = regions::Decision::of(outs.as_deref()?, xs, fall?)?;
            if self.suffixes.contains_key(&fall?)
                || [d.first, d.second, d.last]
                    .iter()
                    .any(|i| self.frame.is_some_and(|f| f.flush.contains(&(cur, *i))))
            {
                return None;
            }
            if d.taken.is_none() {
                // The rest is still in this block. A let scoped to the
                // right operand must not supply a later use (including
                // an implicit register read by an exit).
                let rhs = d.first + 1..d.second;
                if local[rhs.clone()].iter().any(|v| *v)
                    || insts[d.second + 1..].iter().any(|i| {
                        i.op.operands()
                            .into_iter()
                            .chain(i.guard)
                            .any(|v| rhs.contains(&v.index()))
                    })
                {
                    return None;
                }
            } else if !insts[d.second + 1..d.last].iter().all(|i| {
                matches!(
                    i.op,
                    Op::Timing(_) | Op::YieldFlag(..) | Op::Insn(_) | Op::Const(_)
                )
            }) {
                return None;
            }
            Some(d)
        })();
        let mut left = None;
        let mut closers: Vec<String> = Vec::new();
        // An open `match`'s marks ([`FnPrinter::print_switch`]): its
        // label, how many arms before the rest fall off, and where the
        // rest starts.
        let mut open_mark: Option<(usize, usize, usize)> = None;
        let mut notes = self.text_notes(insts);
        let mut pending: Vec<String> = Vec::new();
        // The source line an instruction starts ([`Holes::lines`]), above
        // the next statement printed; of several before one statement,
        // the last (the one whose instruction the statement ends with).
        let holes = self.holes;
        let mut line: Option<&str> = None;
        let flush = |s: &mut String, p: &mut Vec<String>, line: &mut Option<&str>| {
            if let Some(l) = line.take() {
                writeln!(s, "{ind}// {l}").unwrap();
            }
            for n in p.drain(..) {
                writeln!(s, "{ind}{TEXT_NOTE}{n}").unwrap();
            }
        };
        for (i, inst) in insts.iter().enumerate() {
            let id = ValueId(i as u32);
            if i < from {
                if let Op::Insn(a) = inst.op {
                    at = a;
                }
                continue;
            }
            if let Op::Insn(a) = inst.op
                && let Some(l) = holes.lines.get(&a)
            {
                line = Some(l);
            }
            // The text a constant points at, above the next statement
            // printed: its `let`, or one it prints inside. A form may
            // print it whole, the constant's own value unused.
            if let Some(n) = notes.remove(&i)
                && !dead[i]
                && !skip[i]
            {
                pending.push(n);
            }
            if dead[i] || skip[i] || ((pure(&inst.op) || quiet[i]) && !used[i]) {
                continue;
            }
            // A read of a register this block let: the `let`'s name.
            if let Op::GetReg(r) = inst.op
                && let Some(Some(b)) = self.bound.get(r.index())
            {
                self.inl[i] = Some(b.clone());
                continue;
            }
            // A helper's call ([`FnPrinter::helper_sites`]).
            if let Some((n, ins, first, again)) = self.helper_at.get(&(self.cur, i)).cloned() {
                if again {
                    self.inl[i] = Some(v(ins[0]));
                } else if used[i] {
                    flush(&mut s, &mut pending, &mut line);
                    let p = &self.helpers[n];
                    let args: Vec<String> = ins.iter().map(|&x| self.whole(x)).collect();
                    let ty = if p.ret_bit { "bool" } else { "u32" };
                    writeln!(s, "{ind}let {}: {ty} = {};", v(id), p.call(&args)).unwrap();
                    self.soft
                        .helpers
                        .calls
                        .entry(p.spec.name.clone())
                        .or_default()
                        .insert((self.f.entry, first));
                }
                continue;
            }
            // A narrowing idiom counts printed inline or as a `let`; so
            // does a guest shift pair left a shift.
            if forms[i].is_some_and(|(_, f)| f.narrows()) {
                self.soft.narrowings.insert((self.f.entry, self.cur, i));
            } else if matches!(inst.op, Op::Shift { .. }) && pairs.contains(&at) {
                self.soft.pairs_left.insert(at);
            }
            // A load's rotate still printed ([`aligned`]).
            if let Op::Shift { v: x, amount, .. } = inst.op
                && forms[i].is_none_or(|(_, f)| f != narrow::Form::Same)
                && aligned::load_shift(insts, x, amount).is_some()
            {
                self.soft.rotates_left.insert((self.f.entry, self.cur, i));
            }
            if inline[i] {
                let e = self.value_or_mask(insts, i, at, &conds[i], forms[i]);
                self.inl[i] = Some(e);
                self.soft.inlined += 1;
                continue;
            }
            if let Some((t, arms)) = &tree {
                // The writes before the first test are every arm's.
                if t.run.deferred(insts, i) && i > t.run.tests[0].0 {
                    if let Op::SetFlag(..) = inst.op {
                        self.soft.flag_writes += 1;
                        self.soft.dead_flag_writes += u64::from(unread[i]);
                    }
                    continue;
                }
                if i == t.run.at() {
                    flush(&mut s, &mut pending, &mut line);
                    self.mark = direct.filter(|_| closers.is_empty());
                    let m = self.print_switch(t, arms, insts, xs, thumb, &skip);
                    self.mark = None;
                    s.push_str(&m);
                    open_mark = self.open_mark.take().map(|(l, n)| (l, n, s.len()));
                    // The rest of the block is the `match`'s last arm.
                    if let switch::End::Rest(_) = t.run.end {
                        closers.push(format!("{ind}    }}\n{ind}}}\n"));
                    }
                    continue;
                }
                if t.run.exit(i) {
                    continue;
                }
            }
            // A load of a stack local nothing uses (a callee-saved
            // register's restore before a return) reads a Rust local:
            // nothing to print.
            if matches!(inst.op, Op::Load { .. })
                && !used[i]
                && !self.holes.shadow_locals
                && self.in_local(i)
                && !self.mixed_access(i)
            {
                continue;
            }
            if let Op::SetFlag(..) = inst.op {
                self.soft.flag_writes += 1;
                self.soft.dead_flag_writes += u64::from(unread[i]);
            }
            if !matches!(inst.op, Op::Insn(_) | Op::Timing(_) | Op::YieldFlag(..)) {
                flush(&mut s, &mut pending, &mut line);
            }
            let guard = inst.guard.map(|g| self.whole(g));
            let stmt = |s: &mut String, body: String| match &guard {
                Some(g) => writeln!(s, "{ind}if {g} {{ {body} }}").unwrap(),
                None => writeln!(s, "{ind}{body}").unwrap(),
            };
            match inst.op {
                Op::Insn(a) => {
                    at = a;
                    // A context restore: the buffer it loads ([`longjmp`]).
                    if let Some(&rn) = self.jumps.restores.get(&a) {
                        writeln!(s, "{ind}ctx_buf = {};", self.reg(rn as usize)).unwrap();
                    }
                }
                Op::Timing(_) | Op::YieldFlag(..) => {}
                Op::SetReg(r, x) if local[i] => {
                    // Its own `let`, or (a name or a constant) none.
                    let (e, named) = self.write_named(i, self.arg_sum(i, self.whole(x)));
                    let b = if named || plain_value(&e) {
                        e
                    } else {
                        writeln!(s, "{ind}let {}: u32 = {e};", v(id)).unwrap();
                        v(id)
                    };
                    self.bound[r.index()] = Some(b);
                    self.soft.reg_lets += 1;
                }
                Op::SetReg(r, x) => {
                    if let Some(b) = self.bound.get_mut(r.index()) {
                        *b = None;
                        self.soft.reg_writes += 1;
                    }
                    let (e, _) = self.write_named(i, self.arg_sum(i, self.whole(x)));
                    stmt(&mut s, format!("r{} = {e};", r.index()))
                }
                Op::SetFlag(fl, x) => stmt(&mut s, format!("{} = {};", flag(fl), self.whole(x))),
                Op::GetReg(r) => {
                    self.soft.value_lets += 1;
                    let e = self
                        .stepped_read(i)
                        .unwrap_or_else(|| format!("r{}", r.index()));
                    writeln!(s, "{ind}let {}: u32 = {e};", v(id)).unwrap()
                }
                Op::GetFlag(fl) => {
                    self.soft.value_lets += 1;
                    writeln!(s, "{ind}let {}: bool = {};", v(id), flag(fl)).unwrap()
                }
                Op::GetUserReg(_) | Op::SetUserReg(..) => self.hole(
                    at,
                    HoleKind::Cpu,
                    "CPU state: a user-bank register transfer",
                ),
                Op::GetCpsr | Op::GetSpsr if self.psr.is_none() => {
                    self.hole(at, HoleKind::Cpu, "CPU state: mrs (reads a PSR)")
                }
                Op::SetCpsr { .. } | Op::SetSpsr { .. } if self.psr.is_none() => {
                    self.hole(at, HoleKind::Cpu, "CPU state: msr (writes a PSR)")
                }
                // The reset's and the IRQ wrapper's ([`PsrFns`]).
                Op::GetCpsr => {
                    writeln!(s, "{ind}let {}: u32 = mrs_cpsr(g, nf, zf, cf, vf);", v(id)).unwrap()
                }
                Op::GetSpsr => writeln!(s, "{ind}let {}: u32 = g.spsr;", v(id)).unwrap(),
                Op::SetCpsr { v: x, mask } => {
                    let x = self.val(x);
                    let mut body = String::new();
                    if mask.contains(PsrMask::FLAGS) {
                        for (fl, bit) in Flag::ALL.into_iter().zip([31, 30, 29, 28]) {
                            write!(body, "{} = {x} & 1 << {bit} != 0; ", flag(fl)).unwrap();
                        }
                    }
                    if mask.contains(PsrMask::CONTROL) {
                        write!(body, "r13 = msr_cpsr(g, r13, {x});").unwrap();
                    }
                    if !body.is_empty() {
                        stmt(&mut s, body.trim_end().to_string());
                    }
                }
                Op::SetSpsr { v: x, mask } => {
                    let m = mask.bits();
                    stmt(
                        &mut s,
                        format!("g.spsr = g.spsr & !{m:#x} | {} & {m:#x};", self.val(x)),
                    );
                }
                Op::Load { width, addr } => {
                    let off = match (&typed[i], &objs[i]) {
                        (Some(_), _) => const_access(insts, &inst.op).map(|a| a.0),
                        (None, Some(Obj::Pin(_, o))) => Some(*o),
                        _ => None,
                    };
                    self.count_bitfield(i, inst, refs[i], &typed[i], off);
                    let mut rom = false;
                    let (f, m) = match width {
                        Width::Byte => ("ld8", ""),
                        _ if self.aligned_loads.contains(&(self.cur, i)) => {
                            (if width == Width::Half { "ld16" } else { "ld32" }, "")
                        }
                        Width::Half => ("ld16", " & !1"),
                        Width::Word => ("ld32", " & !3"),
                    };
                    let mem = match (&typed[i], &objs[i], refs[i]) {
                        _ if let Some(o) = self.callers_off(i) => {
                            format!("{f}(g, {}{m})", callers_addr(o))
                        }
                        (Some(p), _, _) => match &p.bit {
                            // Only its field's bits are read: its value
                            // where the access has it.
                            Some(b) if b.read => {
                                self.soft.bitfield_global_reads += 1;
                                match b.lo {
                                    0 => format!("{}.{}()", b.owner, b.ident),
                                    k => format!("({}.{}() << {k})", b.owner, b.ident),
                                }
                            }
                            _ => globals::load(p, bytes(width)),
                        },
                        (None, Some(o), _) => {
                            o.load(&format!("{}{m}", self.val(addr)), bytes(width))
                        }
                        (None, None, Some(r)) if r.named => {
                            // A signed C word's load: marked for
                            // [`signed`], which prints it `g.val(…)` where
                            // its let is `i32`, else `g.get(…)` again.
                            let get = match width == Width::Word
                                && !self.holes.open_bus.contains_key(&at)
                                && self.field_signed(i, r)
                            {
                                true => signed::MARK,
                                false => "g.get(",
                            };
                            format!("{get}{})", self.field_ptr(i, r, addr))
                        }
                        (None, None, Some(r)) => match r.base {
                            Some((b, c)) => self.heap.load(r.f, &self.val(b), r.f.off - c),
                            None => self.heap.load(r.f, &self.val(addr), r.f.off),
                        },
                        (None, None, None) => match self.rom_static(insts, &inst.op, at) {
                            Some(o) => {
                                rom = true;
                                let ptrs = o.ptrs;
                                let e = if let Some((table, x)) = self.rom_table(insts, i) {
                                    let e = table.element(&fields::index_text(x, &self.leaf(x.i)));
                                    self.soft.rom_tables.insert(table.base, table);
                                    format!("rom_tables::{e}")
                                } else {
                                    o.load(&format!("{}{m}", self.val(addr)))
                                };
                                if ptrs {
                                    self.soft.rom_refs.insert(at);
                                }
                                e
                            }
                            None => format!("{f}(g, {})", self.io_addr(insts, addr, width, m)),
                        },
                    };
                    let mem = match self.holes.open_bus.contains_key(&at) {
                        true => {
                            self.soft.open_bus_printed.insert(at);
                            // A typed field's access prints from its base
                            // pointer, so the address value may have no
                            // `let`: the field's address by name instead.
                            let named = mem
                                .strip_prefix("g.get(")
                                .and_then(|e| e.strip_suffix(')'))
                                .filter(|_| matches!(refs[i], Some(r) if r.named));
                            match named {
                                Some(p) => format!(
                                    "{{ let a: u32 = {p}.addr(); if {OPEN_BUS} {{ 0 }} else {{ g.get({p}) }} }}"
                                ),
                                None => format!(
                                    "{{ let a: u32 = {}{m}; if {OPEN_BUS} {{ 0 }} else {{ {f}(g, a) }} }}",
                                    self.val(addr)
                                ),
                            }
                        }
                        false => mem,
                    };
                    let e = match (self.local(i), self.lent_at(i)) {
                        _ if let Some(x) = self.stack_param_load(i) => x,
                        (_, Some((r, k, n))) => {
                            self.soft.lent_accesses += 1;
                            let x = match self
                                .lent_index(i)
                                .map_or_else(|| self.lent_field(r, k, n), |_| None)
                            {
                                Some(f) => format!("p{r}.get(g, {f}, {:#010x})", self.f.entry),
                                None => format!(
                                    "{}.ld{}(g, {}, {:#010x})",
                                    self.lent_base(r, i),
                                    n * 8,
                                    off_text(k),
                                    self.f.entry
                                ),
                            };
                            if self.holes.shadow_locals {
                                format!(
                                    "{{ let x: u32 = {x}; if !p{r}.is_guest() {{ let m: u32 = {mem}; if x != m {{ eprintln!(\"shadow local: {at:#010x} loads {{x:#x}} through p{r}, the frame's bytes hold {{m:#x}}\"); }} }} x }}"
                                )
                            } else {
                                x
                            }
                        }
                        (Some((l, d, n)), None) => {
                            let x = self.local_read(&l, d, n);
                            if self.holes.shadow_locals {
                                format!(
                                    "{{ let x: u32 = {x}; let m: u32 = {mem}; if x != m {{ eprintln!(\"shadow local: {at:#010x} loads {{x:#x}} from {}, the frame's bytes hold {{m:#x}}\"); }} x }}",
                                    l.name()
                                )
                            } else {
                                x
                            }
                        }
                        (None, None) => {
                            let w = self.count(
                                insts,
                                addr,
                                at,
                                i,
                                false,
                                typed_as(&typed[i], &objs[i], refs[i].is_some_and(|r| !r.named))
                                    .or(rom.then_some(Where::RomStatic)),
                            );
                            self.soft.named_unknown +=
                                u64::from(w == Where::Unknown && refs[i].is_some_and(|r| r.named));
                            mem
                        }
                    };
                    // One nothing reads is still a bus access.
                    if !used[i] {
                        stmt(&mut s, format!("{e};"));
                        continue;
                    }
                    self.soft.value_lets += 1;
                    match &guard {
                        Some(gv) => writeln!(
                            s,
                            "{ind}let {}: u32 = if {gv} {{ {e} }} else {{ 0 }};",
                            v(id)
                        )
                        .unwrap(),
                        None => writeln!(s, "{ind}let {}: u32 = {e};", v(id)).unwrap(),
                    }
                }
                Op::Store { width, addr, value } => {
                    let off = match (&typed[i], &objs[i]) {
                        (Some(_), _) => const_access(insts, &inst.op).map(|a| a.0),
                        (None, Some(Obj::Pin(_, o))) => Some(*o),
                        _ => None,
                    };
                    self.count_bitfield(i, inst, refs[i], &typed[i], off);
                    let (f, m) = match width {
                        Width::Byte => ("st8", ""),
                        Width::Half => ("st16", " & !1"),
                        Width::Word => ("st32", " & !3"),
                    };
                    let local = self.local(i);
                    let lent = self.lent_at(i);
                    let plant = if self.holes.plant == Some(at)
                        || (local.is_some() && self.holes.plant_slot == Some(at))
                        || (lent.is_some() && self.holes.plant_lent == Some(at))
                    {
                        self.soft.planted_slot |= local.is_some();
                        self.soft.planted_lent |= lent.is_some();
                        ".wrapping_add(1)"
                    } else {
                        ""
                    };
                    // One term: a field's store casts it (`{val} as u16`).
                    // A constant one of the field's named values is that
                    // name (native/lift-value-names).
                    // So is one stored to a frame slot whose other values
                    // take a family (readable/constants-assigned-by-name).
                    let named = konst(insts, value).and_then(|c| {
                        let vs = self
                            .access_values(insts, i, &typed, &refs)
                            .or_else(|| self.stored_family(i))?;
                        self.value_name(&vs, c)
                    });
                    // A constant filling a global's field whole is a
                    // literal of its type (native/lift-equipment-words).
                    let lit = konst(insts, value).filter(|_| named.is_none() && plant.is_empty());
                    let val = format!("{}{plant}", named.unwrap_or_else(|| self.val(value)));
                    // An `&` with a mask the store's width holds needs
                    // no other where a global's part takes it
                    // (native/lift-mask-fold).
                    let fits = plant.is_empty()
                        && matches!(self.links.get(value.index()), Some(Some((BinOp::And, _, k))) if k & !globals::mask(bytes(width)) == 0);
                    let mem = match (&typed[i], &objs[i], refs[i]) {
                        _ if let Some(o) = self.callers_off(i) => {
                            format!("{f}(g, {}{m}, {val});", callers_addr(o))
                        }
                        (Some(p), _, _) => match &p.bit {
                            Some(b) if b.fold.is_some() || b.set.is_some() => {
                                self.soft.bitfield_sets += 1;
                                let v = match (b.fold, b.set) {
                                    (Some(f), _) => self.fold_value(f.v, plant),
                                    (None, Some(lo)) => {
                                        self.fold_value(bitfields::FoldValue::Of(value, lo), plant)
                                    }
                                    (None, None) => unreachable!(),
                                };
                                format!("{}.set_{}({v});", b.owner, b.ident)
                            }
                            _ => lit
                                .and_then(|c| globals::store_const(p, bytes(width), c))
                                .unwrap_or_else(|| {
                                    globals::store_fitting(p, bytes(width), &val, fits)
                                }),
                        },
                        (None, Some(o), _) => {
                            let a = format!("{}{m}", self.val(addr));
                            lit.and_then(|c| o.store_const(&a, bytes(width), c))
                                .unwrap_or_else(|| o.store_fitting(&a, bytes(width), &val, fits))
                        }
                        (None, None, Some(r)) if r.named => match r.fold {
                            Some(f) => {
                                let v = self.fold_value(f.v, plant);
                                self.soft.bitfield_sets += 1;
                                format!("g.set_bits({}, {v});", self.field_ptr(i, r, addr))
                            }
                            None => format!("g.set({}, {val});", self.field_ptr(i, r, addr)),
                        },
                        (None, None, Some(r)) => match r.base {
                            Some((b, c)) => self.heap.store(r.f, &self.val(b), r.f.off - c, &val),
                            None => self.heap.store(r.f, &self.val(addr), r.f.off, &val),
                        },
                        (None, None, None) => {
                            format!("{f}(g, {}, {val});", self.io_addr(insts, addr, width, m))
                        }
                    };
                    let body = match (local, lent) {
                        (_, Some((r, k, n))) => {
                            self.soft.lent_accesses += 1;
                            let w = match self
                                .lent_index(i)
                                .map_or_else(|| self.lent_field(r, k, n), |_| None)
                            {
                                Some(f) => {
                                    format!("p{r}.set(g, {f}, {val}, {:#010x});", self.f.entry)
                                }
                                None => format!(
                                    "{}.st{}(g, {}, {val}, {:#010x});",
                                    self.lent_base(r, i),
                                    n * 8,
                                    off_text(k),
                                    self.f.entry
                                ),
                            };
                            let w = if banks[i] && !banked[i] {
                                self.soft.bank_sp_calls += 1;
                                format!("bank_sp(g, r13); {w}")
                            } else {
                                w
                            };
                            if self.holes.shadow_locals {
                                format!("{w} if !p{r}.is_guest() {{ {mem} }}")
                            } else {
                                w
                            }
                        }
                        (Some((l, d, n)), None) => {
                            let w = self.local_write(&l, d, n, &val);
                            if self.holes.shadow_locals {
                                format!("{w} {mem}")
                            } else {
                                w
                            }
                        }
                        (None, None) => {
                            let w = self.count(
                                insts,
                                addr,
                                at,
                                i,
                                true,
                                typed_as(&typed[i], &objs[i], refs[i].is_some_and(|r| !r.named)),
                            );
                            self.soft.named_unknown +=
                                u64::from(w == Where::Unknown && refs[i].is_some_and(|r| r.named));
                            let io = typed[i].is_none()
                                && objs[i].is_none()
                                && refs[i].is_none_or(|r| r.named)
                                && store_may_reach_io(w);
                            assert_eq!(
                                banks[i],
                                io && self.needs_bank(),
                                "{at:#010x}: the bank plan's store isn't the printed one"
                            );
                            self.soft.banks_frameless += u64::from(io && !self.needs_bank());
                            if banks[i] && !banked[i] {
                                // sp goes to the current mode's bank: the
                                // reset, an IRQ wrapper or what they call
                                // may be in another mode than system.
                                self.soft.bank_sp_calls += 1;
                                format!("bank_sp(g, r13); {mem}")
                            } else {
                                self.soft.banks_left_out += u64::from(banks[i]);
                                mem
                            }
                        }
                    };
                    stmt(&mut s, body);
                }
                Op::Exit(e) => {
                    let x = xs
                        .iter()
                        .find(|x| x.index == i)
                        .copied()
                        .expect("every exit planned");
                    if let Some(d) = &decision {
                        if i == d.first || i == d.second {
                            let g = inst.guard.expect("non-final exit");
                            let term = if (i == d.first || d.taken.is_none()) == d.either {
                                self.whole(g)
                            } else {
                                self.negated(g, &conds)
                            };
                            if i == d.first {
                                left = Some((s.len(), term));
                            } else {
                                let (at, first) = left.take().expect("first test");
                                let prep = s.split_off(at);
                                let mut statements = String::new();
                                for line in prep.lines() {
                                    if joins::is_comment(line.trim()) {
                                        writeln!(s, "{line}").unwrap();
                                    } else {
                                        statements.push_str(line.trim());
                                        statements.push(' ');
                                    }
                                }
                                let condition = d.condition(&first, &statements, &term);
                                writeln!(s, "{ind}if {condition} {{").unwrap();
                                if let Some(edge) = &d.taken {
                                    let taken = self.edge(edge);
                                    writeln!(s, "{taken}\n{ind}}}").unwrap();
                                } else {
                                    closers.push(format!("{ind}}}\n"));
                                }
                            }
                            continue;
                        }
                        if i == d.last && d.taken.is_some() {
                            self.tail_for = false;
                            continue;
                        }
                    }
                    // Structured, the exit's jumps take its planned edges.
                    if let Some(outs) = &self.outs {
                        let j = xs
                            .iter()
                            .position(|y| y.index == i)
                            .expect("an exit of the block's");
                        let mut edges = outs[j].edges.clone();
                        if latch == Some(i) {
                            edges[0].how = plan::How::Next;
                        }
                        self.edges = Some(edges);
                    }
                    // The last exit ends the block's code; so does a
                    // guarded one where the rest of the block can be its
                    // `else` (below).
                    self.tail_edge = guard.is_none() || fall.is_some();
                    self.mark = direct.filter(|_| guard.is_none() && closers.is_empty());
                    let body = format!("{}{}", self.flush(i), self.exit(e, &x, thumb));
                    self.mark = None;
                    self.tail_edge = false;
                    self.edges = None;
                    // One that may fall off (to where falling off the
                    // block goes) has the rest of the block as its `else`.
                    let then = if latch == Some(i) {
                        Some(String::new())
                    } else {
                        fall.filter(|_| guard.is_some())
                            .map(|l| fall_off(&body, l))
                            .filter(|t| !diverges(t))
                    };
                    match (&guard, then) {
                        (Some(_), Some(t)) if t.trim().is_empty() => {
                            let g = inst.guard.expect("a guarded exit");
                            let not = self.negated(g, &conds);
                            writeln!(s, "{ind}if {not} {{").unwrap();
                            let back = if latch == Some(i) { body.as_str() } else { "" };
                            closers.push(format!("{ind}}}\n{back}"));
                        }
                        (Some(gv), Some(t)) => {
                            writeln!(s, "{ind}if {gv} {{\n{t}{ind}}} else {{").unwrap();
                            closers.push(format!("{ind}}}\n"));
                        }
                        (Some(gv), None) => writeln!(s, "{ind}if {gv} {{\n{body}{ind}}}").unwrap(),
                        (None, _) => s.push_str(&body),
                    }
                }
                ref op => {
                    let ty = if is_bit(op) { "bool" } else { "u32" };
                    let e = self.value_or_mask(insts, i, at, &conds[i], forms[i]);
                    self.soft.value_lets += 1;
                    writeln!(s, "{ind}let {}: {ty} = {e};", v(id)).unwrap();
                }
            }
        }
        // The rest is the open `match`'s last arm: its one way of falling
        // off, or none and the arm before it.
        if let Some((l, falls, at)) = open_mark {
            let rest_falls = closers.len() > 1 || !diverges(&s[at..]);
            match (falls, rest_falls) {
                (1, false) => s.push_str(&arm_end(l)),
                (0, true) if closers.len() == 1 => {
                    s.push_str(&fall_mark(l));
                    s.push_str(&arm_end(l));
                }
                _ => s = s.replace(&fall_mark(l), "").replace(&arm_end(l), ""),
            }
        }
        for c in closers.iter().rev() {
            s.push_str(c);
        }
        self.inl = outer;
        self.links = outer_links;
        self.uses_now = outer_uses;
        self.bound = outer_bound;
        s
    }

    /// What a `set_bits` or a bitfield's setter puts in its field, with
    /// `plant` (a planted store's `.wrapping_add(1)`, or nothing).
    fn fold_value(&self, v: bitfields::FoldValue, plant: &str) -> String {
        match v {
            bitfields::FoldValue::Const(c) => format!("{c:#x}u32{plant}"),
            bitfields::FoldValue::Of(x, 0) if plant.is_empty() => self.whole(x),
            bitfields::FoldValue::Of(x, 0) => format!("{}{plant}", self.val(x)),
            bitfields::FoldValue::Of(x, k) => format!("({} >> {k}){plant}", self.val(x)),
        }
    }

    /// Count access `i` where it holds bitfields through a typed pointer
    /// ([`FnPrinter::bitfield_unit`]): by the field it names, or as one
    /// left to the arithmetic (native/lift-bitfields).
    ///
    /// One into a struct global (at its constant address, or pinned to
    /// it: `off`, its offset in `Game::ram`) whose layout holds the bitfields prints through their storage
    /// field, named for them all: joined, but where it is the getter or
    /// setter, counted where printed (native/lift-global-bitfields).
    fn count_bitfield(
        &mut self,
        i: usize,
        inst: &Inst,
        r: Option<HeapRef>,
        typed: &Option<Place>,
        off: Option<u32>,
    ) {
        let w = match inst.op {
            Op::Load { width, .. } | Op::Store { width, .. } => bytes(width),
            _ => return,
        };
        if off.is_some_and(|o| self.globals.holds_bits(o, w)) {
            match typed.as_ref().and_then(|p| p.bit.as_ref()) {
                Some(b) if b.read || b.fold.is_some() || b.set.is_some() => {}
                _ => self.soft.bitfield_joined += 1,
            }
            return;
        }
        if !self.holds_bitfields(i, inst) {
            return;
        }
        match r.filter(|r| r.named) {
            Some(r) if r.bits.is_some() => {}
            Some(r) if r.joined => self.soft.bitfield_joined += 1,
            _ => self.soft.bitfield_arith += 1,
        }
    }

    /// The names of the values the field or global the access at inst `i`
    /// reads or writes whole takes (`[values]`; native/lift-value-names),
    /// by value: a typed global's ([`Place::values`]) or a field through a
    /// pointer the names files type ([`fields::values`]).
    fn access_values(
        &self,
        insts: &[Inst],
        i: usize,
        typed: &[Option<Place>],
        refs: &[Option<HeapRef>],
    ) -> Option<BTreeMap<u32, String>> {
        if let Some(p) = &typed[i] {
            return p.values.clone();
        }
        let r = refs[i]?;
        if !r.named {
            return None;
        }
        let (Op::Load { width, .. } | Op::Store { width, .. }) = insts[i].op else {
            return None;
        };
        let maps = self.holes.fields.as_deref()?;
        let at = self.field_at.get(&(self.cur, i))?;
        fields::values(&maps.types, at, bytes(width)).cloned()
    }

    /// `k` by its name in `vs` (a field's named values), recorded for
    /// `main.rs`'s declarations.
    fn value_name(&self, vs: &BTreeMap<u32, String>, k: u32) -> Option<String> {
        let n = vs.get(&k)?;
        self.soft.value_names.borrow_mut().insert(n.clone(), k);
        self.soft.values_named.set(self.soft.values_named.get() + 1);
        Some(n.clone())
    }

    /// [`FnPrinter::arg_sums`] of a block: for its exit's direct call,
    /// each argument register's last write before it, unguarded, where
    /// the callee's parameter takes named values and the decomp's calls
    /// pass it a sum of one ([`crate::types::Types::sum_values_of_arg`]):
    /// `side + BIT_FLANK` gives `GetBattlerAtPosition`'s none.
    fn arg_sums(&self, insts: &[Inst], xs: &[ExitInfo]) -> BTreeMap<usize, BTreeMap<u32, String>> {
        let mut out = BTreeMap::new();
        let Some(t) = self.holes.values.as_deref() else {
            return out;
        };
        for x in xs {
            let Plan::Call { target, .. } = x.plan else {
                continue;
            };
            for r in 0..4 {
                let Some(vs) = t.sum_values_of_arg(target, r) else {
                    continue;
                };
                let last = insts[..x.index.min(insts.len())]
                    .iter()
                    .rposition(|inst| matches!(inst.op, Op::SetReg(w, _) if w.index() == r));
                if let Some(i) = last
                    && insts[i].guard.is_none()
                {
                    out.insert(i, vs.clone());
                }
            }
        }
        out
    }

    /// [`FnPrinter::named_writes`] of a block: each write of a constant
    /// to r0-r12 whose family [`FnPrinter::write_family`] knows
    /// (readable/constants-assigned-by-name).
    fn named_writes(
        &mut self,
        insts: &[Inst],
        xs: &[ExitInfo],
    ) -> BTreeMap<usize, BTreeMap<u32, String>> {
        let mut out = BTreeMap::new();
        if self.holes.values.is_none() {
            return out;
        }
        for (i, inst) in insts.iter().enumerate() {
            let Op::SetReg(r, v) = inst.op else {
                continue;
            };
            let Some(c) = konst(insts, v) else {
                continue;
            };
            if r.index() > 12 {
                continue;
            }
            if let Some(vs) = self.write_family(insts, xs, i, r.0)
                && vs.contains_key(&c)
            {
                out.insert(i, vs);
            }
        }
        out
    }

    /// The family of the value inst `i` of the current block writes to
    /// register `r`, by where it goes. Nothing may read it in this block
    /// (a read prints what the write binds). It is followed by the exits
    /// after it, through the blocks there until each way writes `r`
    /// again; the families met must be one:
    /// - at a block that reads it, what `r` holds there on every way in
    ///   ([`FnPrinter::family_in`]): the other values the variable takes;
    /// - at a return, in r0, the function's result's
    ///   ([`crate::types::Types::values_of_ret`]):
    ///   `GetGenderFromSpeciesAndPersonality`'s `0xfe` is `MON_FEMALE`;
    /// - at a later block's call, in r0-r3, the parameter's.
    fn write_family(
        &mut self,
        insts: &[Inst],
        xs: &[ExitInfo],
        i: usize,
        r: u8,
    ) -> Option<BTreeMap<u32, String>> {
        let reads = |x: &Inst| matches!(x.op, Op::GetReg(w) if w.0 == r);
        let writes = |x: &Inst| matches!(x.op, Op::SetReg(w, _) if w.0 == r) && x.guard.is_none();
        let end = insts[i + 1..]
            .iter()
            .position(writes)
            .map_or(insts.len(), |n| i + 1 + n);
        if insts[i + 1..end].iter().any(reads) {
            return None;
        }
        let after: Vec<ExitInfo> = xs
            .iter()
            .filter(|x| i < x.index && x.index < end)
            .copied()
            .collect();
        let f = self.f;
        let mut fam = Fam::Open;
        let mut seen = BTreeSet::new();
        let mut todo = Vec::new();
        self.goes_to(&after, r, true, &mut fam, &mut todo)?;
        while let Some(b) = todo.pop() {
            if !seen.insert(b) {
                continue;
            }
            let gb = f.blocks.get(&b)?;
            let insts = &gb.block.insts;
            let end = insts.iter().position(writes).unwrap_or(insts.len());
            let read = insts[..end].iter().any(reads);
            if read {
                let got = match self.reg_fams.get(&(b, r)) {
                    Some(got) => got.clone(),
                    None => {
                        let got = self.family_in(b, r, &mut BTreeSet::new());
                        self.reg_fams.insert((b, r), got.clone());
                        got
                    }
                };
                fam = fam.meet(got);
            }
            let mut xs = exits(self.ctx, gb);
            xs.retain(|x| x.index < end);
            self.goes_to(&xs, r, false, &mut fam, &mut todo)?;
            if fam == Fam::None {
                return None;
            }
        }
        match fam {
            Fam::One(vs) => Some(vs),
            Fam::Open | Fam::Consts(_) | Fam::None => None,
        }
    }

    /// Where `r`'s value goes by the exits `xs`, for
    /// [`FnPrinter::write_family`]: the blocks to follow it into, and the
    /// family a return or a call takes it by, met into `fam`. A call in
    /// the writing block (`here`) names its own arguments
    /// ([`FnPrinter::arg_reg`]). `None`: somewhere unknown.
    fn goes_to(
        &self,
        xs: &[ExitInfo],
        r: u8,
        here: bool,
        fam: &mut Fam,
        todo: &mut Vec<u32>,
    ) -> Option<()> {
        let values = self.holes.values.as_deref()?;
        let entry = self.f.entry;
        for x in xs {
            let ret = matches!(
                x.plan,
                Plan::Dynamic {
                    ret: None,
                    local: false,
                    ..
                }
            ) && self.lr_ret
                && self
                    .sums
                    .get(entry)
                    .is_some_and(|s| s.lr_returns.contains(&x.at));
            if ret {
                if r == 0
                    && self.me.is_some_and(|m| m.results & 1 != 0)
                    && let Some(vs) = values.values_of_ret(entry)
                {
                    *fam = std::mem::replace(fam, Fam::None).meet(Fam::One(vs.clone()));
                }
                continue;
            }
            match x.plan {
                Plan::Static(_) => {}
                Plan::Call { target, .. } if r < 4 => {
                    if !here && let Some(vs) = values.values_of_arg(target, r as usize) {
                        *fam = std::mem::replace(fam, Fam::None).meet(Fam::One(vs.clone()));
                    }
                    continue;
                }
                // A callee keeps r4-r11.
                Plan::Call { .. } | Plan::CallVia { .. } | Plan::Swi { .. }
                    if (4..12).contains(&r) => {}
                _ => return None,
            }
            todo.extend(successors(self.ctx, x));
        }
        Some(())
    }

    /// The family of the frame slot the store at inst `i` of the current
    /// block writes ([`FnPrinter::slot_family`]).
    fn stored_family(&mut self, i: usize) -> Option<BTreeMap<u32, String>> {
        self.holes.values.as_ref()?;
        match self.slot_family(self.cur, i, &mut BTreeSet::new())? {
            Fam::One(vs) => Some(vs),
            Fam::Open | Fam::Consts(_) | Fam::None => None,
        }
    }

    /// `e`, the value inst `i` writes to a register, by its name where it
    /// is a constant of a known family ([`FnPrinter::named_writes`]), and
    /// whether it is one.
    fn write_named(&self, i: usize, e: String) -> (String, bool) {
        let named = self
            .named_writes
            .get(&i)
            .and_then(|vs| self.value_name(vs, const_text(&e)?));
        match named {
            Some(n) => (n, true),
            None => (e, false),
        }
    }

    /// `e`, the value inst `i` writes to an argument register
    /// ([`FnPrinter::arg_sums`]), with a sum's constant that is one of the
    /// parameter's named values by that name: `j.wrapping_add(0xd)` is
    /// `j.wrapping_add(MON_DATA_MOVE1)` (a sum of 0 isn't one). A
    /// constant alone is the call's to name ([`FnPrinter::arg_reg`]).
    fn arg_sum(&self, i: usize, e: String) -> String {
        let Some(vs) = self.arg_sums.get(&i) else {
            return e;
        };
        let Some(head) = e.strip_suffix(')') else {
            return e;
        };
        let Some(at) = head.rfind(".wrapping_add(") else {
            return e;
        };
        let k = &head[at + ".wrapping_add(".len()..];
        let k = k.strip_suffix("u32").unwrap_or(k);
        let Some(c) = k
            .strip_prefix("0x")
            .and_then(|h| u32::from_str_radix(&h.replace('_', ""), 16).ok())
            .filter(|&c| c != 0)
        else {
            return e;
        };
        match self.value_name(vs, c) {
            Some(n) => format!("{}.wrapping_add({n})", &head[..at]),
            None => e,
        }
    }

    /// [`FnPrinter::load_values`] for each value a compare of the block's
    /// sets beside a constant or tests by a mask
    /// ([`cond::Form::named_values`]), where it isn't a load already
    /// there: its family by [`FnPrinter::value_family`].
    fn compare_values(&mut self, insts: &[Inst], conds: &[Option<cond::Form>]) {
        if self.holes.values.is_none() {
            return;
        }
        let mut xs = BTreeSet::new();
        for c in conds.iter().flatten() {
            for x in c.named_values() {
                if !self.load_values.contains_key(&x.index()) {
                    xs.insert(x);
                }
            }
        }
        for x in xs {
            if let Some(vs) = self.value_family(self.cur, insts, x) {
                self.load_values.insert(x.index(), vs);
            }
        }
    }

    /// `k` by its name where `x` is a value of the current block whose
    /// family [`FnPrinter::load_values`] holds: a compare's constant, or
    /// (`bit`) a mask's bit, where the family is flags ([`is_flags`]).
    fn load_value(&self, x: ValueId, k: u32, bit: bool) -> Option<String> {
        let vs = self.load_values.get(&x.index())?;
        if bit && !is_flags(vs) {
            return None;
        }
        self.value_name(vs, k)
    }

    /// Whether the access `i` names ([`FnPrinter::field_ptr`]) is a whole
    /// signed integer field ([`crate::types::Types::signed_at`]).
    fn field_signed(&self, i: usize, r: HeapRef) -> bool {
        let Some(maps) = self.holes.fields.as_deref() else {
            return false;
        };
        let w = r.f.width as u32;
        if r.idx.is_some() {
            return self
                .field_idx
                .get(&(self.cur, i))
                .is_some_and(|x| fields::indexed_signed(&maps.types, x, w));
        }
        !r.joined
            && r.bits.is_none()
            && self
                .field_at
                .get(&(self.cur, i))
                .is_some_and(|at| maps.types.signed_at(&at.ty, at.off, w))
    }

    /// The printed pointer of the access at inst `i` through a pointer
    /// the names files type ([`fields::pointer`]), counted.
    fn field_ptr(&mut self, i: usize, r: HeapRef, addr: ValueId) -> String {
        let maps = self
            .holes
            .fields
            .as_deref()
            .expect("a named access has types");
        if let Some(ix) = r.idx {
            let x = &self.field_idx[&(self.cur, i)].clone();
            let (p, ix, start) = match self.ptr_reads.get(&(self.cur, x.base.index())) {
                // A stepped pointer: what it pointed into before the loop
                // ([`FnPrinter::stepped_base`]).
                Some((_, p, ix)) if x.i == fields::Leaf::Val(x.base) => {
                    let (reg, round) = &self.ptr_rounds[&(self.cur, x.base.index())];
                    match self
                        .stepped_base(*reg, round, x.at.off)
                        .filter(|_| x.at.off != 0)
                    {
                        Some(m) => {
                            self.soft.field_bases += 1;
                            (m, ix.clone(), true)
                        }
                        None => (p.clone(), ix.clone(), false),
                    }
                }
                // The base a field's address in a register is from
                // ([`field_base`]).
                _ => match self
                    .field_base(i, x.base, x.at.off)
                    .filter(|_| x.at.off != 0)
                {
                    Some(m) => {
                        self.soft.field_bases += 1;
                        (m, fields::index_text(x, &self.leaf(ix)), true)
                    }
                    None => (
                        self.val(x.base),
                        fields::index_text(x, &self.leaf(ix)),
                        false,
                    ),
                },
            };
            let j = x.j.map_or(String::new(), |(j, _)| self.leaf(j));
            let (e, whole) =
                fields::pointer_indexed_at(&maps.types, x, r.f.width as u32, &p, &ix, &j, start)
                    .expect("checked when the access was found");
            self.soft.named_index += 1;
            if whole {
                self.soft.named_fields += 1;
            } else {
                self.soft.named_inside += 1;
            }
            return e;
        }
        let at = self.field_at[&(self.cur, i)].clone();
        let (x, k) = match r.base {
            Some((b, c)) => (b, at.off - c),
            None => (addr, at.off),
        };
        // A field's address a register holds, on its base's register
        // ([`field_base`]): the same address.
        let (p, k) = match self.field_base(i, x, k).filter(|_| k != 0) {
            Some(m) => {
                self.soft.field_bases += 1;
                (m, 0)
            }
            None => (self.val(x), k),
        };
        if r.joined {
            return fields::joined_pointer(
                &maps.types,
                &mut self.soft.joined,
                &at,
                r.f.width as u32,
                &p,
                k,
            )
            .expect("checked when the access was found");
        }
        let (e, whole) = fields::pointer(&maps.types, &at, r.f.width as u32, &p, k, r.bits)
            .expect("checked when the access was found");
        if whole {
            self.soft.named_fields += 1;
        } else {
            self.soft.named_inside += 1;
        }
        e
    }

    /// Count an access by the instruction at `at`: one printed `typed` as
    /// a field as that; a constant address by
    /// its region; else as the value-set analysis knows the instruction's
    /// addresses (code it didn't reach, such as discovery's gaps, is
    /// unknown). An sp-relative one also by whether the slot it reaches
    /// escapes ([`frame`]; one the frame's run didn't place, as escaping).
    fn count(
        &mut self,
        insts: &[Inst],
        addr: ValueId,
        at: u32,
        i: usize,
        store: bool,
        typed: Option<Where>,
    ) -> Where {
        let w = typed.unwrap_or_else(|| self.vsa_where(insts, addr, at));
        *self.soft.access.entry((store, w)).or_default() += 1;
        self.soft.ref_unexplained += (w == Where::Unknown
            && self.heap.unexplained.contains(&(self.f.entry, self.cur, i)))
            as u64;
        self.soft.unexplained += (w == Where::Computed(0)) as u64;
        if w == Where::Sp {
            let esc = self
                .frame
                .and_then(|f| f.escapes_at(self.cur, i))
                .unwrap_or(true);
            let callers = self.frame.is_some_and(|f| f.in_callers(self.cur, i));
            let k = match (esc, callers) {
                (true, _) => 1,
                (false, true) => 2,
                (false, false) => 0,
            };
            self.soft.sp_slots[k] += 1;
        }
        w
    }

    /// The address of a byte access by `width` at `addr`, aligned by
    /// `mask` (` & !1`): a constant one in I/O space by the register's name
    /// (`REG_IME`, `(REG_VCOUNT + 0x1)`; [`crate::io_regs::base`],
    /// `native/lift-io-names`), the same value; else the value.
    fn io_addr(&mut self, insts: &[Inst], addr: ValueId, width: Width, mask: &str) -> String {
        let w = bytes(width);
        let Some(x) = konst(insts, addr).filter(|&x| metrics::region(x) == 1) else {
            return format!("{}{mask}", self.val(addr));
        };
        let Some((reg, off)) = crate::io_regs::base(x, w) else {
            self.soft.io_unnamed += 1;
            return format!("{}{mask}", self.val(addr));
        };
        self.soft.io_named += 1;
        self.soft.io_regs.insert(reg);
        let name = crate::io_regs::ident(reg);
        let a = match off {
            0 => name,
            o => format!("({name} + {o:#x})"),
        };
        // An aligned constant's mask changes nothing.
        if x % w == 0 { a } else { format!("{a}{mask}") }
    }

    /// Both the printer and its use counts substitute the index for the
    /// address, so the base and scale disappear when nothing else reads them.
    fn rom_table(&self, insts: &[Inst], i: usize) -> Option<(rom_data::RomObj, &fields::Indexed)> {
        let x = self.field_idx.get(&(self.cur, i))?;
        let base = konst(insts, x.base)?;
        let at = insts[..i].iter().rev().find_map(|inst| match inst.op {
            Op::Insn(a) => Some(a),
            _ => None,
        })?;
        let extent = computed_rom(self.ctx, insts, &insts[i].op, at)?;
        let t = &self.holes.fields.as_ref()?.types;
        Some((
            self.rom_data.table(t, &self.holes.names, base, x, extent)?,
            x,
        ))
    }

    /// The ROM static a load reads ([`rom_data`]), if the value sets bound
    /// it to one.
    fn rom_static(&self, insts: &[Inst], op: &Op, at: u32) -> Option<&rom_data::RomObj> {
        let (lo, hi, w) = computed_rom(self.ctx, insts, op, at)?;
        self.rom_data.object(lo, hi, w)
    }

    /// Where an access by the instruction at `at` is, untyped: a constant
    /// address by its region; else as the value-set analysis knows the
    /// instruction's addresses.
    fn vsa_where(&self, insts: &[Inst], addr: ValueId, at: u32) -> Where {
        match konst(insts, addr) {
            Some(a) => Where::Const(metrics::region(a)),
            None => match self.ctx.disc.rec.accesses.get(&at) {
                Some(x) if x.stack_only() => Where::Sp,
                Some(x) if !x.sp && !x.top => x
                    .hull
                    .and_then(|(lo, hi)| metrics::region_of(lo, hi))
                    .map_or(Where::Unknown, Where::Computed),
                _ => Where::Unknown,
            },
        }
    }

    /// The block's regions that print as a helper's call
    /// (native/lift-helper-match): each region with a pattern's text
    /// ([`helpers::region`]) whose loads read guest memory, in a block
    /// printed whole (`whole_block`; not a compare tree's, a `for`'s or
    /// the rest of one printed in pieces), into
    /// [`FnPrinter::helper_at`]; and in `skip`, the values only those
    /// calls read. A region alike but for its constants is a near miss.
    #[allow(clippy::too_many_arguments)]
    fn helper_sites(
        &mut self,
        insts: &[Inst],
        typed: &[Option<Place>],
        refs: &[Option<HeapRef>],
        conds: &[Option<cond::Form>],
        forms: &[Option<(ValueId, narrow::Form)>],
        skip: &mut [bool],
        dead: &[bool],
        whole_block: bool,
    ) {
        let cur = self.cur;
        self.helper_at.retain(|&(b, _), _| b != cur);
        if self.helpers.is_empty() {
            return;
        }
        let (epochs, ats) = clones::positions(insts);
        let entry = self.f.entry;
        let mut found: Vec<(usize, helpers::Region)> = Vec::new();
        for i in 0..insts.len() {
            if skip[i] || dead[i] {
                continue;
            }
            // A select's core (a folded diamond's, [`helpers::core_cut`])
            // where the whole region isn't a helper's.
            let all = helpers::regions_at(insts, &epochs, &ats, i);
            let Some(mut r) = all.first().cloned() else {
                continue;
            };
            // A declared helper's (whole or core) before one made from the
            // clone count (whole only).
            let named = |c: &&helpers::Region, declared: bool| {
                self.helper_texts
                    .exact
                    .get(&c.text())
                    .is_some_and(|&n| self.helpers[n].generated.is_none() == declared)
            };
            if let Some(c) = all
                .iter()
                .find(|c| named(c, true))
                .or_else(|| all.first().filter(|c| named(c, false)))
            {
                r = c.clone();
            }
            let text = r.text();
            let Some(&n) = self.helper_texts.exact.get(&text) else {
                if let Some(ns) = self.helper_texts.masked.get(&helpers::masked(&text)) {
                    for &n in ns {
                        self.soft
                            .helpers
                            .near
                            .entry(self.helpers[n].spec.name.clone())
                            .or_default()
                            .insert((entry, r.first, text.replace('\n', " ")));
                    }
                }
                continue;
            };
            let why = if !whole_block {
                Some("its block prints in pieces (a compare tree's, a for's)")
            } else if r.interior.iter().any(|&j| {
                matches!(insts[j].op, Op::Load { .. })
                    && (self.in_local(j)
                        || self.lent_at(j).is_some()
                        || self.callers_off(j).is_some()
                        || self.stack_param_load(j).is_some()
                        || self.holes.open_bus.contains_key(&ats[j]))
            }) {
                Some("a load of it reads a frame slot the lift keeps in a Rust local")
            } else if r.interior.iter().any(|&j| skip[j]) {
                Some("a value of it prints another way (a for's step, a bitfield's fold)")
            } else if r.inputs.iter().any(|&j| skip[j] || dead[j]) {
                Some("an input of it isn't printed")
            } else {
                None
            };
            match why {
                Some(w) => {
                    self.soft
                        .helpers
                        .left
                        .entry(self.helpers[n].spec.name.clone())
                        .or_default()
                        .insert((entry, r.first, w.to_string()));
                }
                None => found.push((n, r)),
            }
        }
        if found.is_empty() {
            return;
        }
        let roots: BTreeSet<usize> = found.iter().map(|(_, r)| r.root).collect();
        // A second call of one helper on the same inputs with no store
        // between is the first's value: its one input is that call.
        let mut firsts: BTreeMap<(usize, Vec<usize>, u32), usize> = BTreeMap::new();
        for (n, r) in &found {
            let first = *firsts
                .entry((*n, r.inputs.clone(), epochs[r.root]))
                .or_insert(r.root);
            let ins = match first == r.root {
                true => r.inputs.iter().map(|&j| ValueId(j as u32)).collect(),
                false => vec![ValueId(first as u32)],
            };
            self.helper_at
                .insert((cur, r.root), (*n, ins, r.first, first != r.root));
        }
        // What the calls take the place of: their values but those
        // something else printed reads, as [`FnPrinter::uses`] counts
        // with the rest left out (and what those read, to a fixed point).
        let mut gone: BTreeSet<usize> = found
            .iter()
            .flat_map(|(_, r)| r.interior.iter().copied())
            .filter(|j| !roots.contains(j))
            .collect();
        loop {
            let mut left = skip.to_vec();
            for &j in &gone {
                left[j] = true;
            }
            let uses = self.uses(insts, typed, refs, &left, dead, conds, forms);
            let kept: Vec<usize> = gone.iter().copied().filter(|&j| uses[j] > 0).collect();
            if kept.is_empty() {
                break;
            }
            for j in kept {
                gone.remove(&j);
            }
        }
        for j in gone {
            skip[j] = true;
        }
    }

    /// How many times something printed uses each of a block's values.
    /// An access printed as a stack local's (unless `--shadow-locals`
    /// reads the frame's bytes too) or a typed global's (`typed`) doesn't
    /// use its address, so the arithmetic only the address needed isn't
    /// printed ([`pure`]), and neither does a write `skip` leaves out (a
    /// dead one's, [`FnPrinter::dead_writes`]) or an address `dead`
    /// leaves out ([`dead_addresses`]); a value printed over another
    /// ([`narrow::form`]) uses only that one, and a condition with a
    /// closed form ([`cond::Form`]) what the form reads.
    #[allow(clippy::too_many_arguments)]
    fn uses(
        &self,
        insts: &[Inst],
        typed: &[Option<Place>],
        refs: &[Option<HeapRef>],
        skip: &[bool],
        dead: &[bool],
        conds: &[Option<cond::Form>],
        forms: &[Option<(ValueId, narrow::Form)>],
    ) -> Vec<u32> {
        let mut uses = vec![0u32; insts.len()];
        if let Some(x) = self.scrutinee {
            uses[x.index()] = 1;
        }
        for (i, inst) in insts.iter().enumerate().rev() {
            if skip[i] || dead[i] || (self.gone_if_unused(i, &inst.op) && uses[i] == 0) {
                continue;
            }
            for x in self.operands(insts, i, inst, typed, refs, conds, forms) {
                uses[x.index()] += 1;
            }
        }
        uses
    }

    /// The values inst `i`'s printed code uses, its guard last ([`uses`]):
    /// a timing mark or a yielded flag uses none, printed as nothing (nor
    /// its guard); a value printed over another ([`narrow::form`]) uses
    /// only that one; and a compare tree's test none for its guard, which
    /// the `match` replaces ([`FnPrinter::unguard`]).
    ///
    /// [`uses`]: FnPrinter::uses
    #[allow(clippy::too_many_arguments)]
    fn operands(
        &self,
        insts: &[Inst],
        i: usize,
        inst: &Inst,
        typed: &[Option<Place>],
        refs: &[Option<HeapRef>],
        conds: &[Option<cond::Form>],
        forms: &[Option<(ValueId, narrow::Form)>],
    ) -> Vec<ValueId> {
        // A helper's call reads its inputs ([`FnPrinter::helper_sites`]).
        if let Some((_, ins, _, _)) = self.helper_at.get(&(self.cur, i)) {
            return ins.clone();
        }
        let local = !self.holes.shadow_locals && self.in_local(i);
        let field = typed[i].is_some();
        let callers = self.callers_off(i).is_some();
        let base = refs[i].and_then(|r| r.base).map(|(b, _)| b);
        // (A register's value coming in is no value of the block's.)
        let idx = refs[i].and_then(|r| r.idx).and_then(fields::Leaf::val);
        let idx2 = refs[i].and_then(|r| r.idx2).and_then(fields::Leaf::val);
        let fold = refs[i].and_then(|r| r.fold);
        // A holes file's `[[open_bus]]` load prints over its address
        // alone, whatever else would name it.
        if let Op::Load { addr, .. } = inst.op
            && !self.holes.open_bus.is_empty()
            && let Some(at) = insts[..i].iter().rev().find_map(|x| match x.op {
                Op::Insn(a) => Some(a),
                _ => None,
            })
            && self.holes.open_bus.contains_key(&at)
        {
            return vec![addr];
        }
        let ops = match inst.op {
            // Printed as nothing.
            Op::Timing(_) | Op::YieldFlag(..) => return Vec::new(),
            // `set_bits`: its pointer and the field's value.
            Op::Store { addr, .. } if let Some(f) = fold => {
                let v = match f.v {
                    bitfields::FoldValue::Of(x, _) => Some(x),
                    bitfields::FoldValue::Const(_) => None,
                };
                base.or(Some(addr)).into_iter().chain(v).collect()
            }
            // A borrowed parameter's access at an index reads the index.
            Op::Load { .. } if local || field || callers => {
                self.lent_index(i).into_iter().collect()
            }
            Op::Store { value, .. } if local || field || callers => {
                self.lent_index(i).into_iter().chain([value]).collect()
            }
            Op::Load { .. } if let Some((_, x)) = self.rom_table(insts, i) => {
                x.i.val().into_iter().collect()
            }
            // An element through a stepped pointer: named by the loop's
            // variable, not the pointer's read ([`FnPrinter::field_ptr`]).
            Op::Load { .. } if idx.is_some() && self.stepped_access(i) => Vec::new(),
            Op::Store { value, .. } if idx.is_some() && self.stepped_access(i) => vec![value],
            Op::Load { .. } if base.is_some() => base.into_iter().chain(idx).chain(idx2).collect(),
            Op::Store { value, .. } if base.is_some() => base
                .into_iter()
                .chain(idx)
                .chain(idx2)
                .chain([value])
                .collect(),
            _ if let Some(f) = &conds[i] => f.uses.clone(),
            // An element's address by name: its pointer and index, over
            // a narrowing form's sum.
            _ if let Some(x) = self.elem_addr.get(&(self.cur, i)) => [Some(x.base), x.i.val()]
                .into_iter()
                .flatten()
                .chain(x.j.and_then(|(j, _)| j.val()))
                .collect(),
            _ if let Some((x, f)) = forms[i] => [x].into_iter().chain(f.others()).collect(),
            Op::Exit(_) if let Some(Some(r)) = self.blind.get(i) => r.clone(),
            ref op => op.operands(),
        };
        let guard = inst
            .guard
            .filter(|_| !self.unguard.get(i).copied().unwrap_or(false));
        ops.into_iter().chain(guard).collect()
    }

    /// Which of a block's values print inside their one use rather than
    /// as a `let` (unit `native/lift-inline-temps`): a pure value used
    /// once, and a constant at every use, where nothing between the value
    /// and its use writes a register or flag it reads (through the values
    /// inlined into it too). Loads stay `let`s, and so do the operands of
    /// an exit and of a PSR write, which print theirs more than once
    /// (constants but). Inlined into a value that is itself inlined, a
    /// value is read where that one's use is. A condition's closed form
    /// ([`cond::Form`]) that is a comparison takes its operands inlined;
    /// any other (a join of two, an overflow test) names their `let`s, so
    /// those stay `let`s, whoever else uses them (a constant too).
    #[allow(clippy::too_many_arguments)]
    fn inline(
        &self,
        insts: &[Inst],
        typed: &[Option<Place>],
        refs: &[Option<HeapRef>],
        skip: &[bool],
        dead: &[bool],
        uses: &[u32],
        conds: &[Option<cond::Form>],
        forms: &[Option<(ValueId, narrow::Form)>],
    ) -> Vec<bool> {
        let n = insts.len();
        let mut inline = vec![false; n];
        if self.holes.keep_temps {
            return inline;
        }
        let konst = |op: &Op| matches!(op, Op::Const(_) | Op::Pool(_) | Op::Bit(_));
        // What each pending value reads: r0-r15 as bits 0-15, the flags
        // 16-19; `None` once it is printed as a `let` or used.
        let mut reads: Vec<Option<u32>> = vec![None; n];
        // The values a printed form names.
        let mut named = vec![false; n];
        for (i, f) in conds.iter().enumerate() {
            if let Some(f) = f
                && !f.takes_inlined()
                && !(dead[i] || skip[i] || uses[i] == 0)
            {
                for x in &f.uses {
                    named[x.index()] = true;
                }
            }
        }
        let flag_bit = |f: Flag| 1u32 << (16 + f as u32);
        for (i, inst) in insts.iter().enumerate() {
            let op = &inst.op;
            if dead[i] || skip[i] || (self.gone_if_unused(i, op) && uses[i] == 0) {
                continue;
            }
            let mut r = match *op {
                Op::GetReg(g) => 1 << g.index(),
                Op::GetFlag(f) => flag_bit(f),
                _ => 0,
            };
            // A jump table matched on its cases prints its index once.
            let cases = matches!(self.blind.get(i), Some(Some(r)) if !r.is_empty());
            let whole =
                cases || !matches!(op, Op::Exit(_) | Op::SetCpsr { .. } | Op::SetSpsr { .. });
            let ops = match &conds[i] {
                Some(f) if !f.takes_inlined() => Vec::new(),
                _ => self.operands(insts, i, inst, typed, refs, conds, forms),
            };
            for x in ops {
                let x = x.index();
                if named[x] {
                    reads[x] = None;
                } else if konst(&insts[x].op) {
                    inline[x] = true;
                } else if whole && let Some(rx) = reads[x].take() {
                    inline[x] = true;
                    r |= rx;
                }
            }
            // A write ends every pending value that reads what it writes.
            let w = match *op {
                Op::SetReg(g, _) => 1 << g.index(),
                Op::SetFlag(f, _) => flag_bit(f),
                Op::SetCpsr { .. } | Op::SetUserReg(..) => u32::MAX,
                _ => 0,
            };
            if w != 0 {
                for p in reads.iter_mut() {
                    if p.is_some_and(|p| p & w != 0) {
                        *p = None;
                    }
                }
            }
            if pure(op) && uses[i] == 1 && !konst(op) {
                reads[i] = Some(r);
            }
        }
        inline
    }

    /// The expression of a value `op`: a condition's closed form if it
    /// has one (`cond`, [`cond::Form`]); over the value it narrows or
    /// shifts if it has a `form` ([`narrow::form`]); else of its operands.
    fn value(
        &self,
        op: &Op,
        cond: &Option<cond::Form>,
        form: Option<(ValueId, narrow::Form)>,
    ) -> String {
        if let Some(c) = cond {
            return c.text_named(&|x| self.val(x), &|x, k, bit| self.load_value(x, k, bit));
        }
        match form {
            // A copy is the whole value, not an operand (no parentheses).
            Some((x, narrow::Form::Copy)) => self.whole(x),
            Some((x, form)) => form.print_with(&self.val(x), &|y| self.whole(y)),
            None => expr(op, &|x| self.val(x), &|x| self.whole(x)),
        }
    }

    /// What a jump or call by value to `t` takes as its function's key:
    /// `form` (the Thumb bit's rule), or at `--fn-ids dense` `t` itself
    /// where it is a dense function's ID (the prelude's `is_dense_id`).
    fn keyed(&self, t: &str, form: String) -> String {
        match self.ids.is_empty() {
            true => form,
            false => format!("(if is_dense_id({t}) {{ {t} }} else {{ {form} }})"),
        }
    }

    /// The ID function `k` has (its key but at `--fn-ids dense`).
    fn id(&self, k: u32) -> u32 {
        self.ids.get(&k).copied().unwrap_or(k)
    }

    /// Inst `i`'s value ([`FnPrinter::value`]), or the ID it holds where
    /// it is a dense function's constant ([`Dense::at`]).
    fn value_at(
        &mut self,
        i: usize,
        op: &Op,
        cond: &Option<cond::Form>,
        form: Option<(ValueId, narrow::Form)>,
    ) -> String {
        match self.dense.get(&(self.cur, i as u32)) {
            Some(id) => format!("{id:#x}u32"),
            None if let Some(e) = self.stepped_read(i) => e,
            None if cond.is_none()
                && let Some(e) = self.elem_address(i) =>
            {
                self.soft.elem_addrs.insert((self.f.entry, self.cur, i));
                e
            }
            None => self.value(op, cond, form),
        }
    }

    /// Inst `i`'s value ([`FnPrinter::value_at`]), or where it is a
    /// plain mask its chain folded ([`FnPrinter::mask_link`]); `at` is the
    /// guest instruction it is in.
    fn value_or_mask(
        &mut self,
        insts: &[Inst],
        i: usize,
        at: u32,
        cond: &Option<cond::Form>,
        form: Option<(ValueId, narrow::Form)>,
    ) -> String {
        match self.mask_link(insts, i, at, cond, form) {
            Some(e) => e,
            None => self.value_at(i, &insts[i].op, cond, form),
        }
    }

    /// A chain of `&` with constants, or of `|`, as one mask
    /// (native/lift-mask-fold): clearing flags bit by bit compiles to one
    /// `and` each, and
    /// `((x & 0xfffffffd) & 0xffffef8f)` prints as `x & !0x1072u32`.
    /// Inst `i`, `x op c` with `c` a constant within the block and `x`
    /// not, is a link (recorded in [`FnPrinter::links`]); where `x` is a
    /// link of the same op printed inside it (an inlined value: used once,
    /// nothing between writing what it reads), it prints over that link's
    /// value with the masks joined. An `&` then an `|` doesn't fold. An
    /// `&` mask with more bits set than clear prints as `!` its clear
    /// bits. A value printed some other way (a condition's form, a
    /// narrowing's, a dense ID, an element's address) is no link.
    fn mask_link(
        &mut self,
        insts: &[Inst],
        i: usize,
        at: u32,
        cond: &Option<cond::Form>,
        form: Option<(ValueId, narrow::Form)>,
    ) -> Option<String> {
        let Op::Bin(o @ (BinOp::And | BinOp::Or), a, b) = insts[i].op else {
            return None;
        };
        if cond.is_some()
            || form.is_some()
            || self.dense.contains_key(&(self.cur, i as u32))
            || self.ptr_reads.contains_key(&(self.cur, i))
            || self.elem_addr.contains_key(&(self.cur, i))
        {
            return None;
        }
        let (x, c) = match (konst(insts, a), konst(insts, b)) {
            (None, Some(c)) => (a, c),
            (Some(c), None) => (b, c),
            _ => return None,
        };
        let join = |m: u32| if o == BinOp::And { m & c } else { m | c };
        let (base, mask) = match self.links.get(x.index()).copied().flatten() {
            Some((o2, y, m)) if o2 == o && matches!(self.inl.get(x.index()), Some(Some(_))) => {
                self.soft.masks_folded += 1;
                (y, join(m))
            }
            Some((o2, _, _)) if o2 == o && self.uses_now.get(x.index()) == Some(&1) => {
                // GBAA_MASK_WHY=1 prints each chain left with its links.
                if std::env::var_os("GBAA_MASK_WHY").is_some() {
                    eprintln!(
                        "mask chain left at {at:#010x} in {:#x}: {:?} over {:?}",
                        self.f.entry,
                        insts[i].op,
                        insts[x.index()].op
                    );
                }
                self.soft.mask_chains.insert(at);
                (x, c)
            }
            _ => (x, c),
        };
        self.links[i] = Some((o, base, mask));
        Some(match o {
            BinOp::And if mask.count_ones() > 16 => {
                format!("{} & !{:#x}u32", self.val(base), !mask)
            }
            BinOp::And => format!("{} & {mask:#x}u32", self.val(base)),
            _ => format!("{} | {mask:#x}u32", self.val(base)),
        })
    }

    /// Whether the access at inst `i` is an element through a pointer
    /// stepped beside a `for`'s variable ([`FnPrinter::stepped_ptrs`]).
    fn stepped_access(&self, i: usize) -> bool {
        self.field_idx.get(&(self.cur, i)).is_some_and(|x| {
            x.i == fields::Leaf::Val(x.base)
                && self.ptr_reads.contains_key(&(self.cur, x.base.index()))
        })
    }

    /// Inst `i`'s value where it reads a pointer stepped beside a `for`'s
    /// variable ([`FnPrinter::stepped_ptrs`]): the element's address
    /// (native/lift-for-index).
    fn stepped_read(&self, i: usize) -> Option<String> {
        let (x, p, ix) = self.ptr_reads.get(&(self.cur, i))?;
        let maps = self.holes.fields.as_deref()?;
        Some(
            fields::address_indexed(&maps.types, x, false, p, ix, "")
                .expect("checked when the pointer was found"),
        )
    }

    /// Inst `i`'s value as an element's address by name, if it is one
    /// ([`FnPrinter::elem_addr`]; native/lift-element-address).
    fn elem_address(&self, i: usize) -> Option<String> {
        let x = self.elem_addr.get(&(self.cur, i))?;
        let maps = self.holes.fields.as_deref()?;
        let global = konst(&self.f.blocks[&self.cur].block.insts, x.base).is_some();
        let j = x.j.map_or(String::new(), |(j, _)| self.leaf(j));
        fields::address_indexed(
            &maps.types,
            x,
            global,
            &self.val(x.base),
            &fields::index_text(x, &self.leaf(x.i)),
            &j,
        )
    }

    /// An index ([`fields::Leaf`]) where an operand goes: a value
    /// ([`FnPrinter::val`]), or the local of a register whose value
    /// coming into the block it is (readable/index-fold-unread-register).
    fn leaf(&self, l: fields::Leaf) -> String {
        match l {
            fields::Leaf::Val(x) => self.val(x),
            fields::Leaf::Reg(r) => format!("r{r}"),
        }
    }

    /// Value `x` where an operand goes: its name, or its inlined
    /// expression ([`FnPrinter::inline`]), in parentheses unless it is
    /// one term.
    fn val(&self, x: ValueId) -> String {
        match self.inl.get(x.index()) {
            Some(Some(e)) if !one_term(e) => format!("({e})"),
            Some(Some(e)) => e.clone(),
            _ => v(x),
        }
    }

    /// Negate the comparison itself when the condition was inlined.
    fn negated(&self, g: ValueId, conds: &[Option<cond::Form>]) -> String {
        match (&self.inl[g.index()], &conds[g.index()]) {
            (Some(_), Some(c)) if c.takes_inlined() => c
                .not()
                .text_named(&|x| self.val(x), &|x, k, bit| self.load_value(x, k, bit)),
            _ => format!("!{}", self.val(g)),
        }
    }

    /// Value `x` where a whole expression goes (an assignment's right
    /// side, a condition): its name or its inlined expression as it is.
    fn whole(&self, x: ValueId) -> String {
        match self.inl.get(x.index()) {
            Some(Some(e)) => e.clone(),
            _ => v(x),
        }
    }

    /// The writes of block `k`'s insts nothing reads ([`FnPrinter::dead_writes`]),
    /// and those left out.
    fn unread(&self, k: u32, n: usize) -> (Vec<bool>, Vec<bool>) {
        let unread: Vec<bool> = match self.dead.get(&k) {
            Some(d) if d.len() == n => d.clone(),
            _ => vec![false; n],
        };
        let keep = self.holes.keep_dead_writes;
        let skip = unread.iter().map(|&u| u && !keep).collect();
        (unread, skip)
    }

    /// The compare tree at the end of block `cur` ([`switch::run`], its
    /// first run of at least `min` tests), with
    /// the trees of the blocks its plain jumps go on to: a block of the
    /// plan's reached by that edge alone ([`plan::How::Inline`]), that
    /// does nothing before its run, and compares the register holding
    /// the same value. Else how many of its exits compare one value.
    fn switch_tree(
        &self,
        cur: u32,
        insts: &[Inst],
        xs: &[ExitInfo],
        outs: Option<&[plan::Out]>,
        depth: usize,
        min: usize,
    ) -> Result<switch::Tree, usize> {
        let run = switch::run(insts, min)?;
        let mut next: Vec<_> = run
            .exits()
            .map(|i| self.switch_next(cur, insts, xs, outs, &run, i, depth))
            .collect();
        next.resize(run.tests.len() + 1, None);
        Ok(switch::Tree { run, next })
    }

    #[allow(clippy::too_many_arguments)]
    fn switch_next(
        &self,
        cur: u32,
        insts: &[Inst],
        xs: &[ExitInfo],
        outs: Option<&[plan::Out]>,
        run: &switch::Run,
        i: usize,
        depth: usize,
    ) -> Option<switch::Tree> {
        let (outs, j) = (outs?, xs.iter().position(|y| y.index == i)?);
        let x = &xs[j];
        if depth >= 8
            || !switch::plain(&insts[i].op)
            || !matches!(x.plan, Plan::Static(_))
            || x.idle != Idle::No
            || self.frame.is_some_and(|f| f.flush.contains(&(cur, i)))
        {
            return None;
        }
        let (node, exits) = inline_block(outs.get(j)?)?;
        if self.in_region[node] {
            return None;
        }
        let reg = switch::holder(insts, run.value, i)?;
        let k = self.key_of(node);
        let gb = &self.f.blocks[&k];
        let nxs = exits_of_block(self.ctx, gb);
        let n = &gb.block.insts;
        let t = self
            .switch_tree(k, n, &nxs, Some(exits), depth + 1, 1)
            .ok()?;
        // Its block prints nothing in the arms but its leaves (unit
        // `native/lift-join-shape`): no write the run defers that is
        // read, and no value its exits take. Else it prints once, as a
        // `match` of its own inside this one's arm.
        let (_, nskip) = self.unread(k, n.len());
        let silent = (0..n.len()).all(|d| !t.run.deferred(n, d) || nskip[d])
            && tree_lets(n, &t.run, &nskip, &self.blind_exits(n, &nxs), false).is_empty();
        (silent
            && switch::quiet_before(n, t.run.start)
            && n[t.run.value.index()].op == Op::GetReg(reg))
        .then_some(t)
    }

    /// A compare tree as a `match` on its value, each leaf an arm
    /// ([`switch::arms`]), the last `_`: when the run ends at its last
    /// test, that arm is left open for the rest of the block, which
    /// [`FnPrinter::block`] closes.
    fn print_switch(
        &mut self,
        t: &switch::Tree,
        arms: &[Vec<(u32, u32)>],
        insts: &[Inst],
        xs: &[ExitInfo],
        thumb: bool,
        skip: &[bool],
    ) -> String {
        let ind = "                ";
        let (cur, outs) = (self.cur, self.outs.clone());
        // Its cases by the names of the values the value takes
        // (readable/switch-case-names).
        let fam = self.value_family(cur, insts, t.run.value);
        // (The arms' own blocks print with marks of their own.)
        let mark = self.mark.take();
        let bodies = self.switch_bodies(t, insts, xs, thumb, skip, cur, outs.as_deref(), true);
        self.cur = cur;
        self.soft.compare_trees += 1;
        let open = matches!(t.run.end, switch::End::Rest(_));
        // Where falling off the `match` goes, the end of its block's
        // code: the labelled block falling off that goes to. An arm's
        // `break` to it is the same as its end (unit
        // `native/lift-join-shape`).
        let fall = self.fall.filter(|_| outs.is_some());
        let bodies: Vec<String> = bodies
            .into_iter()
            .map(|b| match fall {
                Some(l) => fall_off(&b, l),
                None => b,
            })
            .collect();
        let mut bodies = merge_arms(bodies, arms, open);
        // Its one arm that falls off takes the code after its labelled
        // block, if its block's ways of falling off are that block's.
        // An open one's last arm is the rest of the block, which
        // [`FnPrinter::block`] marks, or takes these marks back from.
        if let Some(l) = mark {
            let k = bodies.len() - usize::from(open);
            let falls: Vec<usize> = (0..k).filter(|&n| !diverges(&bodies[n].0)).collect();
            if falls.len() == 1 || (open && falls.is_empty()) {
                if let [n] = falls[..] {
                    bodies[n].0.push_str(&fall_mark(l));
                }
                for b in &mut bodies[..k] {
                    b.0.push_str(&arm_end(l));
                }
                if open {
                    self.open_mark = Some((l, falls.len()));
                }
            }
        }
        let mut s = format!("{ind}match {} {{\n", v(t.run.value));
        for (n, (b, a)) in bodies.iter().enumerate() {
            let pat = match &fam {
                _ if n + 1 == bodies.len() => "_".to_string(),
                Some(vs) => self.named_pattern(a, vs),
                None => switch::pattern(a),
            };
            let closed = n + 1 < bodies.len() || !open;
            // A one-line arm on one line, an empty one as `{}`.
            if closed && b.trim().is_empty() {
                writeln!(s, "{ind}    {pat} => {{}}").unwrap();
                continue;
            }
            if closed && b.lines().count() == 1 {
                writeln!(s, "{ind}    {pat} => {{ {} }}", b.trim()).unwrap();
                continue;
            }
            write!(s, "{ind}    {pat} => {{\n{b}").unwrap();
            if closed {
                writeln!(s, "{ind}    }}").unwrap();
            }
        }
        if !open {
            writeln!(s, "{ind}}}").unwrap();
        }
        s
    }

    /// Each leaf's code: the run's writes before its exit, then the
    /// exit, or the next block's run's leaves; a run ending at its last
    /// test, the writes before the rest. At the `top` the writes before
    /// the first test are printed before the `match`.
    #[allow(clippy::too_many_arguments)]
    fn switch_bodies(
        &mut self,
        t: &switch::Tree,
        insts: &[Inst],
        xs: &[ExitInfo],
        thumb: bool,
        skip: &[bool],
        cur: u32,
        outs: Option<&[plan::Out]>,
        top: bool,
    ) -> Vec<String> {
        let ind = "                ";
        let from = if top { t.run.tests[0].0 } else { t.run.start };
        let rest = match t.run.end {
            switch::End::Rest(r) => Some(r),
            switch::End::Exit(_) => None,
        };
        let mut out = Vec::new();
        for (n, i) in t.run.exits().chain(rest).enumerate() {
            let mut pre = String::new();
            let unread = self.arm_unread(insts, &t.run, from, i, xs);
            for d in from..i {
                if !t.run.deferred(insts, d) || skip[d] || unread[d - from] {
                    continue;
                }
                let body = match insts[d].op {
                    Op::SetReg(r, x) => {
                        self.soft.reg_writes += u64::from(r.index() < 13);
                        format!("r{} = {};", r.index(), self.whole(x))
                    }
                    Op::SetFlag(fl, x) => format!("{} = {};", flag(fl), self.whole(x)),
                    _ => unreachable!("a run defers register and flag writes"),
                };
                match insts[d].guard {
                    Some(g) => writeln!(pre, "{ind}if {} {{ {body} }}", self.whole(g)).unwrap(),
                    None => writeln!(pre, "{ind}{body}").unwrap(),
                }
            }
            // The rest of the block: at the top the open arm's, which the
            // block goes on printing; else printed here from its inst.
            if Some(i) == rest {
                if !top {
                    // Its block's only code, with what it reads.
                    self.printing(cur);
                    let lets = tree_lets(insts, &t.run, skip, &self.blind_exits(insts, xs), true);
                    self.rest_from = i;
                    self.cur = cur;
                    let saved = self.outs.replace(outs.expect("a structured tree").to_vec());
                    let body = self.block(insts, xs, thumb);
                    self.outs = saved;
                    let lets = unread::read_lets(&lets, &body);
                    self.soft.value_lets += lets.lines().count() as u64;
                    writeln!(pre, "{ind}pc({cur:#010x});").unwrap();
                    pre.push_str(&lets);
                    pre.push_str(&body);
                }
                out.push(pre);
                continue;
            }
            let j = xs
                .iter()
                .position(|y| y.index == i)
                .expect("an exit of the block's");
            match &t.next[n] {
                None => {
                    self.cur = cur;
                    self.edges = outs.map(|o| o[j].edges.clone());
                    let Op::Exit(e) = insts[i].op else {
                        unreachable!("a run's exits are exits")
                    };
                    // Every arm ends the block's code.
                    self.tail_edge = true;
                    let body = format!("{}{}", self.flush(i), self.exit(e, &xs[j], thumb));
                    self.tail_edge = false;
                    self.edges = None;
                    out.push(format!("{pre}{body}"));
                }
                Some(nt) => {
                    let (node, exits) = inline_block(&outs.expect("a structured tree")[j])
                        .expect("a tree's next block is inline");
                    let k = self.key_of(node);
                    let gb = &self.f.blocks[&k];
                    let (n, nthumb) = (&gb.block.insts, gb.block.thumb);
                    let nxs = exits_of_block(self.ctx, gb);
                    let (unread, nskip) = self.unread(k, n.len());
                    // The rest of the block, if any, counts its own.
                    let stop = match nt.run.end {
                        switch::End::Rest(r) => r,
                        switch::End::Exit(_) => n.len(),
                    };
                    for (d, inst) in n[..stop].iter().enumerate() {
                        if let Op::SetFlag(..) = inst.op
                            && !nskip[d]
                        {
                            self.soft.flag_writes += 1;
                            self.soft.dead_flag_writes += u64::from(unread[d]);
                        }
                    }
                    self.soft.compare_tree_blocks += 1;
                    // It prints nothing of its own in the arms
                    // ([`FnPrinter::switch_next`]) but the rest of its
                    // block, if any, in its arm; its values print as their
                    // `let`s there.
                    let outer = std::mem::replace(&mut self.inl, vec![None; n.len()]);
                    let outer_links = std::mem::replace(&mut self.links, vec![None; n.len()]);
                    let outer_uses = std::mem::take(&mut self.uses_now);
                    for b in self.switch_bodies(nt, n, &nxs, nthumb, &nskip, k, Some(exits), false)
                    {
                        out.push(format!("{pre}{b}"));
                    }
                    self.inl = outer;
                    self.links = outer_links;
                    self.uses_now = outer_uses;
                }
            }
        }
        out
    }

    /// Which of a run's writes from inst `from` to its exit at `i` (or
    /// the rest of its block, there) an arm leaves out, by inst from
    /// `from`: those the arm's code doesn't read (unit
    /// `native/lift-plain-arith`). The run's tests, which read its flags,
    /// print as the `match`; so a write is read only if it is the last of
    /// its register or flag before the exit (no unguarded one after it)
    /// and live where the exit goes on (a block of this function's,
    /// [`FnPrinter::dead_writes`]; anywhere else, and the rest of a block,
    /// everything). A write also stays where a read of the same register
    /// or flag follows it within the run. sp, lr and pc always stay.
    fn arm_unread(
        &self,
        insts: &[Inst],
        run: &switch::Run,
        from: usize,
        i: usize,
        xs: &[ExitInfo],
    ) -> Vec<bool> {
        let mut out = vec![false; i.saturating_sub(from)];
        if self.holes.keep_dead_writes {
            return out;
        }
        let x = xs.iter().find(|x| x.index == i);
        let mut need = match x.map(|x| x.plan) {
            Some(Plan::Static(k) | Plan::Rekey(k)) => {
                self.live_in.get(&k).copied().unwrap_or(live::ALL)
            }
            _ => live::ALL,
        };
        need |= live::reg(13) | live::reg(14) | live::reg(15);
        for d in (from..i).rev() {
            let bit = match insts[d].op {
                Op::SetReg(r, _) if run.deferred(insts, d) => live::reg(r.index()),
                Op::SetFlag(f, _) if run.deferred(insts, d) => live::flag(f),
                Op::GetReg(r) => {
                    need |= live::reg(r.index());
                    continue;
                }
                Op::GetFlag(f) => {
                    need |= live::flag(f);
                    continue;
                }
                _ => continue,
            };
            out[d - from] = need & bit == 0;
            if insts[d].guard.is_none() {
                need &= !bit;
            }
        }
        out
    }

    /// This function's stack parameters ([`frame::stack_params`]):
    /// (offset from its entry sp, bytes).
    fn my_stack_params(&self) -> &[(i32, u8)] {
        self.stack_params
            .get(&self.f.entry)
            .map_or(&[], |v| v.as_slice())
    }

    /// The load at inst `i` of the current block of a stack parameter
    /// ([`frame::stack_params`]; readable/lift-stack-args), as its value:
    /// `saN`, or the bytes of it the load reads.
    fn stack_param_load(&self, i: usize) -> Option<String> {
        let ps = self.my_stack_params();
        let (lo, d, n) = self.frame?.stack_param_at(ps, self.cur, i)?;
        let len = ps.iter().find(|p| p.0 == lo)?.1;
        Some(part_of(&stack_param_name(lo), d, n, len))
    }

    /// What the call at the exit printing passes callee `k` for its stack
    /// parameters ([`frame::stack_params`]): `, value` each, the bytes at
    /// the call's sp plus its offset: a stack local's, or else the
    /// frame's (from `r13`, sp at the call), loaded before the call
    /// (which borrows `g`) by the `let stkN` of the first string.
    fn stack_args(&self, k: u32) -> (String, String) {
        let Some(ps) = self.stack_params.get(&k) else {
            return (String::new(), String::new());
        };
        let mut lets = String::new();
        let at = self.exit_i.map(|i| (self.cur, i));
        let sp = self
            .frame
            .zip(at)
            .and_then(|(f, at)| f.calls.get(&at))
            .and_then(|c| c.0);
        let args = ps
            .iter()
            .map(|&(lo, len)| {
                let local = sp.and_then(|sp| {
                    let o = sp + lo;
                    let l = self
                        .locals
                        .iter()
                        .find(|l| l.holds(o) && o + i32::from(len) <= l.lo + l.len as i32)?;
                    let d = (o - l.lo) as u32;
                    Some(match l.word {
                        true => part_of(&l.name(), d as u8, len, 4),
                        false => self.local_read(l, d, len),
                    })
                });
                let v = local.unwrap_or_else(|| {
                    let ld = match self.frameless {
                        // Nothing of the frame is in memory: its bytes at
                        // the call's sp, as the guest's (sp from the
                        // entry's).
                        true => stack_load("r13", sp.unwrap_or(0) + lo, len),
                        false => stack_load("r13", lo, len),
                    };
                    write!(lets, "let stk{lo}: u32 = {ld}; ").unwrap();
                    format!("stk{lo}")
                });
                format!(", {v}")
            })
            .collect::<String>();
        (lets, args)
    }

    /// In a frameless function, the offset from its entry sp of the
    /// access at inst `i` of the current block, if it is into the
    /// caller's frame ([`Frame::callers_only`]): printed from `r13`, the
    /// entry sp, as no sp arithmetic is.
    fn callers_off(&self, i: usize) -> Option<i32> {
        self.frame
            .filter(|_| self.frameless)
            .and_then(|f| f.callers_only(self.cur, i))
    }

    /// The access at inst `i` of the current block through a borrowed
    /// parameter ([`frame::lend::Lends::through`]; native/lift-lent-print):
    /// (parameter, offset, width).
    fn lent_at(&self, i: usize) -> Option<(u8, i32, u8)> {
        self.lends
            .through
            .get(&self.f.entry)?
            .get(&(self.cur, i))
            .copied()
    }

    /// A mixed borrow can access the bus, including unaligned reads
    /// and I/O writes. Only a pure local can skip those effects.
    fn mixed_access(&self, i: usize) -> bool {
        self.lent_at(i)
            .is_some_and(|(r, _, _)| self.lends.mixed.contains(&(self.f.entry, r)))
    }

    /// The index of the access at inst `i` of the current block through
    /// a borrowed parameter, if it is at one ([`frame::lend::Lends::index`]).
    fn lent_index(&self, i: usize) -> Option<ValueId> {
        self.lends
            .index
            .get(&self.f.entry)?
            .get(&(self.cur, i))
            .map(|&x| ValueId(x))
    }

    /// `pN`, or where the access at inst `i` is at an index
    /// ([`FnPrinter::lent_index`]), `pN.idx(i)`: the `Lent` checks it.
    fn lent_base(&self, r: u8, i: usize) -> String {
        match self.lent_index(i) {
            Some(x) => format!("p{r}.idx({})", self.whole(x)),
            None => format!("p{r}"),
        }
    }

    /// Whether the access at inst `i` of the current block is a host
    /// local's: a stack local's ([`Frame::local_at`]), through a
    /// borrowed parameter ([`FnPrinter::lent_at`]), or a stack
    /// parameter's ([`FnPrinter::stack_param_load`]).
    fn in_local(&self, i: usize) -> bool {
        self.frame
            .is_some_and(|f| f.local_at(&self.locals, self.cur, i).is_some())
            || self.lent_at(i).is_some()
            || self.stack_param_load(i).is_some()
    }

    /// The stack local the access at inst `i` of the current block lands
    /// in, if any ([`Frame::local_at`]), counted.
    fn local(&mut self, i: usize) -> Option<(Local, u32, u8)> {
        let r = self.frame?.local_at(&self.locals, self.cur, i);
        self.soft.locals += r.is_some() as u64;
        r
    }

    /// The stack locals' declarations, after the entry's registers: each
    /// zero, or its frame bytes with `--shadow-locals`; and the entry sp,
    /// `sp0`, where a flush or the shadow needs the frame's address.
    fn declare_locals(&mut self) -> String {
        let mut s = String::new();
        if self.locals.is_empty() {
            return s;
        }
        self.soft.local_slots += self.locals.len();
        self.soft.local_fns += 1;
        let shadow = self.holes.shadow_locals;
        if shadow || self.frame.is_some_and(|f| !f.flush.is_empty()) {
            s.push_str("    let sp0: u32 = r13;\n");
        }
        for l in &self.locals {
            let name = l.name();
            if let Some(x) = self.typed_local(l) {
                // A lent object of its variable's type
                // (native/lift-stack-typed-locals).
                let init = if shadow {
                    let bs: Vec<String> = (0..l.len)
                        .map(|j| format!("ld8(g, {}) as u8", local_addr(l, j)))
                        .collect();
                    format!("Local::of([{}])", bs.join(", "))
                } else {
                    "Local::new()".to_string()
                };
                let ty = self.rust_ty(&x.ty);
                writeln!(s, "    // {}: {}", x.var, x.c).unwrap();
                writeln!(s, "    let {name}: Local<{ty}, {}> = {init};", l.len).unwrap();
                continue;
            }
            let (ty, init) = if l.word {
                let init = if shadow {
                    format!("ld32(g, {})", local_addr(l, 0))
                } else {
                    "0".into()
                };
                ("u32".to_string(), init)
            } else {
                let init = if shadow {
                    let bs: Vec<String> = (0..l.len)
                        .map(|j| format!("ld8(g, {}) as u8", local_addr(l, j)))
                        .collect();
                    format!("[{}]", bs.join(", "))
                } else {
                    format!("[0; {}]", l.len)
                };
                (format!("[u8; {}]", l.len), init)
            };
            writeln!(s, "    let mut {name}: {ty} = {init};").unwrap();
        }
        s
    }

    /// Before a call the frame is done with after, whose callee may reach
    /// up into it ([`Frame::flush`]): every stack local to its bytes.
    fn flush(&self, i: usize) -> String {
        let ind = "                ";
        if !self.frame.is_some_and(|f| f.flush.contains(&(self.cur, i))) {
            return String::new();
        }
        let mut s = String::new();
        for l in &self.locals {
            let name = l.name();
            if l.word {
                writeln!(s, "{ind}st32(g, {}, {name});", local_addr(l, 0)).unwrap();
            } else if self.typed_local(l).is_some() {
                writeln!(
                    s,
                    "{ind}for (j, x) in {name}.bytes().iter().enumerate() {{ st8(g, {}.wrapping_add(j as u32), *x as u32); }}",
                    local_addr(l, 0)
                )
                .unwrap();
            } else {
                writeln!(
                    s,
                    "{ind}for (j, x) in {name}.iter().enumerate() {{ st8(g, {}.wrapping_add(j as u32), *x as u32); }}",
                    local_addr(l, 0)
                )
                .unwrap();
            }
        }
        s
    }

    /// A jump to block or function `k`: a label, or a fall into another
    /// function, which runs on with this one's registers and flags (its
    /// extended entry; a stand-in has only the plain one).
    fn goto(&mut self, k: u32, at: u32) -> String {
        if let (Some(&l), Some(edges)) = (self.labels.get(&k), &self.edges) {
            let e = edges
                .iter()
                .find(|e| e.to == l)
                .cloned()
                .unwrap_or_else(|| {
                    panic!("{at:#010x}: a jump to {k:#010x} the plan has no edge for")
                });
            self.edge(&e)
        } else if let Some(l) = self.labels.get(&k) {
            format!("b = {l}; continue;")
        } else if self.all.contains(&k) {
            self.fall_into(k)
        } else {
            self.hole(
                at,
                HoleKind::NoCode,
                format!("a jump to {k:#010x}, where there's no code"),
            );
            String::new()
        }
    }

    /// A fall or jump into function `k`'s entry, as the last thing this
    /// one does.
    fn fall_into(&mut self, k: u32) -> String {
        let callee = self.shape(k);
        let (lhs, call) = if self.holes.fall_as_tail_call || self.holes.standins.contains_key(&k) {
            self.call(k)
        } else {
            self.soft.falls += 1;
            (
                callee.map_or("[r0, r1, r2, r3] = ".into(), |c| lhs(c.results)),
                format!(
                    "x_{k:08x}(g, Regs {{ r: [r0, r1, r2, r3, r4, r5, r6, r7, r8, r9, r10, r11, r12, r13, r14], f: [nf, zf, cf, vf] }})"
                ),
            )
        };
        self.tail(Some(k), callee.map(|c| c.results), &lhs, &call)
    }

    /// What `k` takes of r4-r11 from its callers (bit `n - 4` for rN,
    /// [`Summary::passed`]), another context's function's too (the
    /// summaries ran with it, [`Passing::foreign`]; unit
    /// `native/lift-takes-across-copies`): 0 for a stand-in.
    fn passed(&self, k: u32) -> u8 {
        if self.holes.standins.contains_key(&k) {
            return 0;
        }
        match self.sums.get(k) {
            Some(s) => s.passed(),
            None => self.passed_by.get(&k).copied().unwrap_or(0),
        }
    }

    /// Whether a direct call passes `k` r12 ([`Summary::ip`]): false for
    /// a stand-in, or with `--takes-zeroed`.
    fn ip(&self, k: u32) -> bool {
        !self.holes.standins.contains_key(&k)
            && !self.holes.takes_zeroed
            && self.sums.get(k).is_some_and(|s| s.ip.is_some())
    }

    /// The registers of r4-r11 (bit `n - 4` for rN) `k` returns in r0-r3
    /// as they came where a caller may read them ([`echoed`]): a call
    /// passes them, so it returns the caller's, as the machine does. 0
    /// for a stand-in.
    fn echoes(&self, k: u32) -> u8 {
        if self.holes.standins.contains_key(&k) {
            return 0;
        }
        self.sums
            .get(k)
            .map_or(0, |s| echoed(s, self.shape(k).as_ref()))
    }

    /// What `k` gives back of r4-r11 to a direct call or a jump (bit
    /// `n - 4` for rN, [`Summary::gives`]), whatever its context: 0 for a
    /// stand-in.
    fn gives(&self, k: u32) -> u8 {
        if self.holes.standins.contains_key(&k) {
            return 0;
        }
        match self.sums.get(k) {
            Some(s) => s.gives,
            None => self.gives_by.get(&k).map_or(0, |&(_, g)| g),
        }
    }

    /// After a direct call of `k`: this function's locals take what `k`
    /// gives back (`Game::gave`, set by `k`'s returns: [`FnPrinter::ret`]).
    /// Nothing with `--gives-kept` ([`Holes::gives_kept`]).
    /// And the flags `k` gives back ([`flag_gives`]), from
    /// `Game::gave_f`.
    fn take_given(&self, k: u32) -> String {
        let flags: String = self
            .flags_given(k)
            .map(|fl| format!(" {} = g.gave_f[{}];", flag(fl), fl.index()))
            .collect();
        if self.holes.gives_kept {
            return flags;
        }
        (4..12)
            .filter(|r| self.gives(k) & 1 << (r - 4) != 0)
            .map(|r| format!(" r{r} = g.gave[{}];", r - 4))
            .collect::<String>()
            + &flags
    }

    /// The flags `k` gives back to a direct call ([`flag_gives`]).
    fn flags_given(&self, k: u32) -> impl Iterator<Item = Flag> + use<> {
        let m = self.flag_gives.get(&k).copied().unwrap_or(0);
        Flag::ALL
            .into_iter()
            .filter(move |fl| m & 1 << fl.index() != 0)
    }

    /// Before a return of this function's: what it gives back, into
    /// `Game::gave`.
    fn give(&self) -> String {
        (4..12)
            .filter(|r| self.gives(self.f.entry) & 1 << (r - 4) != 0)
            .map(|r| format!("g.gave[{}] = {}; ", r - 4, self.reg(r)))
            .chain(
                self.flags_given(self.f.entry)
                    .map(|fl| format!("g.gave_f[{}] = {}; ", fl.index(), flag(fl))),
            )
            .collect()
    }

    /// What a call passes of `m` (bits of r4-r11 its callee takes): all
    /// of them, or none with `--takes-zeroed` ([`Holes::takes_zeroed`]).
    fn taken(&self, m: u8) -> u8 {
        if self.holes.takes_zeroed { 0 } else { m }
    }

    /// A direct call at `at` to `k`: a hole where `k` takes r4-r11 from
    /// its callers and this call can't be shown to pass them (the
    /// summary's run never reached it, or `k` is another context's).
    fn passes_at(&mut self, at: u32, k: u32) {
        if !self.takers.contains(&k) {
            return;
        }
        let seen = self
            .sums
            .get(self.f.entry)
            .is_some_and(|s| s.passes.contains(&(at, k)));
        if self.passed(k) == 0 || !seen {
            self.hole(at, HoleKind::Takes, format!("a call to {k:#010x}, which takes r4-r11 from its callers, that the summaries didn't see pass them (past a hole in this function, or from another code context)"));
        }
    }

    /// `k`'s shape, `None` for a four-register function or a stand-in
    /// (but one in its prototype's shape, `proto = true`).
    fn shape(&self, k: u32) -> Option<Shape> {
        if self.holes.standins.contains_key(&k) && !self.holes.standin_protos.contains(&k) {
            return None;
        }
        self.shapes.get(&k).copied()
    }

    /// The registers of r0-r3 a shaped callee may change but doesn't give
    /// back (native/lift-returns-read): no caller reads them after it, so
    /// the caller's copy is dead across the call.
    fn clobbers(&self, k: u32) -> u8 {
        if self.holes.standins.contains_key(&k) {
            return 0;
        }
        match (self.shape(k), self.sums.get(k)) {
            (Some(c), Some(s)) if s.returns => shape::changed(s) & !c.results,
            _ => 0,
        }
    }

    /// A plain call of `k` with this function's registers: what it
    /// assigns its results to, and the call (without `?`).
    fn call(&self, k: u32) -> (String, String) {
        let (m, e, ip) = (self.passed(k), self.echoes(k), self.ip(k));
        if m | e != 0 || ip {
            return (self.results_lhs(k), taking(k, self.taken(m) | e, ip));
        }
        let four = (0..4).map(|r| self.reg(r)).collect::<Vec<_>>().join(", ");
        match self.shape(k) {
            None if self.holes.lr.contains(&k) => (
                "[r0, r1, r2, r3] = ".into(),
                format!("{{ g.lr = r14; f_{k:08x}(g, r13, [{four}]) }}"),
            ),
            None => (
                "[r0, r1, r2, r3] = ".into(),
                format!("f_{k:08x}(g, r13, [{four}])"),
            ),
            Some(c) => {
                let (lent, shared) = self.lent_args(k);
                let args: String = shape::regs(c.params)
                    .map(|r| match lent.iter().find(|(x, _)| *x == r) {
                        Some((_, e)) => format!(", {e}"),
                        None if self.lends.borrowed.get(&k).is_some_and(|m| m & 1 << r != 0) => {
                            format!(", Lent::guest({})", self.arg_reg(k, r))
                        }
                        None => format!(", {}", self.arg_reg(k, r)),
                    })
                    .collect();
                let (lets, st) = self.stack_args(k);
                let call = format!("f_{k:08x}(g, r13{args}{st})");
                let call = if shared.is_empty() && lets.is_empty() {
                    call
                } else {
                    format!("{{ {shared}{lets}{call} }}")
                };
                (lhs(c.results), call)
            }
        }
    }

    /// The `Lent`s the call at the exit printing passes
    /// (native/lift-lent-print), by its register: a lent object of this
    /// frame (`Lent::of(&mut lN, offset)`, with `--shadow-locals` its
    /// guest address too), or this function's borrowed parameter plus a
    /// constant (`pN.at(k)`). An object passed in two registers is one
    /// borrow. The second result declares one binding per shared object. The object
    /// is the one holding the bytes callee `k`'s parameter reaches from
    /// the address, which needn't hold the address itself (a struct
    /// whose callee reads only a field past its start: the `Lent` is
    /// then at a negative offset); one reaching nothing gets
    /// `Lent::NONE`.
    fn lent_args(&self, k: u32) -> (Vec<(usize, String)>, String) {
        let Some(i) = self.exit_i else {
            return (Vec::new(), String::new());
        };
        let at = (self.cur, i);
        let mut out = Vec::new();
        if let Some(ps) = self
            .lends
            .passes
            .get(&self.f.entry)
            .and_then(|m| m.get(&at))
        {
            for &(r, p, c) in ps {
                let e = if c == 0 {
                    format!("p{p}")
                } else {
                    format!("p{p}.at({})", off_text(c))
                };
                out.push((r as usize, e));
            }
        }
        let mut shared = BTreeMap::new();
        let lent = self
            .lends
            .lent_passes
            .get(&self.f.entry)
            .and_then(|m| m.get(&at));
        // The lent object address `o` passed in callee register `r` is
        // in: the one holding the first byte its borrower reaches.
        let local = |r: u8, o: i32| {
            let (lo, hi) = self.lends.reach.get(&(k, r)).copied()?;
            if lo >= hi {
                return None;
            }
            self.locals
                .iter()
                .find(|l| l.lent && l.holds(o + lo))
                .copied()
        };
        for &(r, o) in lent.into_iter().flatten() {
            let twice = |l: &Local| {
                lent.into_iter()
                    .flatten()
                    .filter(|&&(r, o)| local(r, o).as_ref() == Some(l))
                    .count()
                    > 1
            };
            let e = match local(r, o) {
                // A typed one lends by `&self`: no borrow to share.
                Some(l) if self.typed_local(&l).is_some() => self.lent_of(&l, o - l.lo),
                Some(l) if twice(&l) => shared_lent(&mut shared, l, o, || self.lent_of(&l, 0)),
                Some(l) => self.lent_of(&l, o - l.lo),
                // Its borrowers reach nothing of the frame.
                None => "Lent::NONE".to_string(),
            };
            out.push((r as usize, e));
        }
        (out, shared.into_values().collect())
    }

    /// The registers r0-r3 (bit `n` for rN) the call at exit `i` of
    /// block `b` passes a `Lent` in ([`FnPrinter::lent_args`]): not the
    /// register's value.
    fn lent_regs(&self, b: u32, i: usize) -> u8 {
        let k = self.f.entry;
        let at = (b, i);
        let own = self.lends.passes.get(&k).and_then(|m| m.get(&at));
        let lent = self.lends.lent_passes.get(&k).and_then(|m| m.get(&at));
        own.into_iter()
            .flatten()
            .map(|p| p.0)
            .chain(lent.into_iter().flatten().map(|p| p.0))
            .fold(0, |m, r| m | 1 << r)
    }

    /// Stack local `l`'s type, if it is a lent object of one
    /// ([`lent_types`]; native/lift-stack-typed-locals).
    fn typed_local(&self, l: &Local) -> Option<&lent_types::Typed> {
        l.lent
            .then(|| self.lent_types.object(self.f.entry, l.lo))
            .flatten()
    }

    /// The names files' Rust type for `ty` (`t::Ctx`).
    fn rust_ty(&self, ty: &crate::types::Ty) -> String {
        match self.holes.fields.as_deref() {
            Some(m) => fields::rust(&m.types, ty),
            None => "u8".into(),
        }
    }

    /// The field accessor, `|s| s.pos().x()`, of the scalar the `n`
    /// bytes at `d` of `ty` are.
    fn field_fn(&self, ty: &crate::types::Ty, d: u32, n: u8) -> Option<String> {
        let m = self.holes.fields.as_deref()?;
        let steps = m.types.scalar_at(ty, d, u32::from(n))?;
        Some(format!("|s| s{}", lent_types::path(&steps)))
    }

    /// The field accessor of an access through borrowed parameter `r` of
    /// a type, `k` bytes on from its start, `n` wide.
    fn lent_field(&self, r: u8, k: i32, n: u8) -> Option<String> {
        let ty = self.lent_types.params.get(&(self.f.entry, r))?;
        let k = u32::try_from(k).ok()?;
        let f = self.field_fn(ty, k, n);
        assert!(
            f.is_some(),
            "{:#010x}: an access through typed p{r} at {k} fits no field",
            self.f.entry
        );
        f
    }

    /// Borrowed parameter `r`'s Rust type: `Lent<'_, t::Ctx>` where it has
    /// a C type (native/lift-stack-typed-locals), else `Lent<'_>`.
    fn lent_param_ty(&self, r: u8) -> String {
        match self.lent_types.params.get(&(self.f.entry, r)) {
            Some(ty) => format!("Lent<'_, {}>", self.rust_ty(ty)),
            None => "Lent<'_>".into(),
        }
    }

    /// The accessors of the run of whole fields the `n` bytes at `d` of
    /// `ty` cover ([`crate::types::Types::scalars_at`]): each one's
    /// offset from `d`, width and `|s| s.bounds().y()`.
    fn fields_fn(&self, ty: &crate::types::Ty, d: u32, n: u8) -> Option<Vec<(u32, u32, String)>> {
        let m = self.holes.fields.as_deref()?;
        let run = m.types.scalars_at(ty, d, u32::from(n))?;
        Some(
            run.into_iter()
                .map(|(o, w, steps)| (o, w, format!("|s| s{}", lent_types::path(&steps))))
                .collect(),
        )
    }

    /// A load of `n` bytes at byte `d` of stack local `l`: a typed one's
    /// field, or the fields it covers joined (a merged load), [`local_read`]
    /// else.
    fn local_read(&self, l: &Local, d: u32, n: u8) -> String {
        let Some(x) = self.typed_local(l) else {
            return local_read(l, d, n);
        };
        if let Some(f) = self.field_fn(&x.ty, d, n) {
            return format!("{}.get({f})", l.name());
        }
        let run = self
            .fields_fn(&x.ty, d, n)
            .expect("a typed local's access fits a field or a run of them");
        let parts: Vec<String> = run
            .iter()
            .map(|(o, _, f)| match o {
                0 => format!("{}.get({f})", l.name()),
                _ => format!("{}.get({f}) << {}", l.name(), o * 8),
            })
            .collect();
        format!("({})", parts.join(" | "))
    }

    /// A store of `val`'s low `n` bytes at byte `d` of stack local `l`: a
    /// typed one's field, or each field of the run it covers its part (a
    /// merged store: a constant split, else the value shifted down), else
    /// [`local_write`].
    fn local_write(&self, l: &Local, d: u32, n: u8, val: &str) -> String {
        let Some(x) = self.typed_local(l) else {
            return local_write(l, d, n, val);
        };
        if let Some(f) = self.field_fn(&x.ty, d, n) {
            return format!("{}.set({f}, {val});", l.name());
        }
        let run = self
            .fields_fn(&x.ty, d, n)
            .expect("a typed local's access fits a field or a run of them");
        let name = l.name();
        match const_text(val) {
            Some(c) => run
                .iter()
                .map(|(o, w, f)| {
                    let part = (u64::from(c) >> (o * 8)) & ((1u64 << (w * 8)) - 1);
                    format!("{name}.set({f}, {part:#x}u32);")
                })
                .collect::<Vec<_>>()
                .join(" "),
            None => {
                let sets: Vec<String> = run
                    .iter()
                    .map(|(o, _, f)| match o {
                        0 => format!("{name}.set({f}, v);"),
                        _ => format!("{name}.set({f}, v >> {});", o * 8),
                    })
                    .collect();
                format!("{{ let v: u32 = {val}; {} }}", sets.join(" "))
            }
        }
    }

    /// Lent object `l` of this frame as a `Lent` at byte `d` of it.
    fn lent_of(&self, l: &Local, d: i32) -> String {
        let name = l.name();
        let off = off_text(d);
        let typed = self.typed_local(l).is_some();
        if self.holes.shadow_locals {
            let base = local_addr(l, 0);
            return if typed {
                format!("{name}.shadow({off}, {base})")
            } else {
                format!("Lent::shadow(&mut {name}, {off}, {base})")
            };
        }
        let expr = if typed {
            format!("{name}.lend({off})")
        } else {
            format!("Lent::of(&mut {name}, {off})")
        };
        lent_alignment(expr, l.lo)
    }

    /// Argument register `r` of a call of `k` as [`FnPrinter::reg`]
    /// reads it, a constant one of the named values its parameter's type
    /// takes as that name (native/lift-value-names).
    fn arg_reg(&self, k: u32, r: usize) -> String {
        let e = self.reg(r);
        let named = const_text(&e).and_then(|c| {
            let vs = self.holes.values.as_deref()?.values_of_arg(k, r)?;
            self.value_name(vs, c)
        });
        named.unwrap_or(e)
    }

    /// What a call of `k`'s `x_` entry ([`taking`]) assigns its results
    /// to: its shape's, or all of r0-r3 for a four-register function.
    fn results_lhs(&self, k: u32) -> String {
        match self.shape(k) {
            Some(c) => lhs(c.results),
            None => "[r0, r1, r2, r3] = ".into(),
        }
    }

    /// A direct call of `k` at `at`: a call of libgcc's
    /// division printed as `/` or `%` where it can be ([`FnPrinter::division`]),
    /// else the call statement.
    fn call_or_division(&mut self, k: u32, at: u32) -> String {
        if let Some(d) = self.division(k, at) {
            self.soft.divisions += 1;
            return d;
        }
        self.soft.div_calls += u64::from(self.div_routine(k).is_some());
        self.call_stmt(k)
    }

    /// Whether `k` is one of libgcc's division routines, by its
    /// names-file symbol ([`division_of`]).
    fn div_routine(&self, k: u32) -> Option<Div> {
        division_of(self.holes.fn_names.get(&k)?)
    }

    /// The direct calls of libgcc's division that may print as `/` or `%`
    /// ([`FnPrinter::division`]), before liveness: `k` is shaped, takes
    /// r0 and r1, takes nothing past r0-r3 and gives nothing back, and
    /// returns to a block of this function.
    fn div_candidates(&self) -> DivSites {
        let mut out = BTreeMap::new();
        for gb in self.f.blocks.values() {
            for x in exits(self.ctx, gb) {
                let Plan::Call { target: k, ret } = x.plan else {
                    continue;
                };
                let Some(div) = self.div_routine(k) else {
                    continue;
                };
                let Some(c) = self.shape(k) else { continue };
                if self.passed(k) | self.echoes(k) | self.gives(k) != 0
                    || self.ip(k)
                    || c.params & 3 != 3
                    || !self.labels.contains_key(&ret)
                {
                    continue;
                }
                out.insert(x.at, (k, ret, div, None));
            }
        }
        out
    }

    /// What a division call of `k` returning to `ret` prints, with
    /// `live_in` live at each block: the register (a quotient's or a
    /// remainder's, of those the routine gives: `__aeabi_idivmod` gives
    /// both) and whether it is a remainder; `None` where another result
    /// of `k` is live at `ret`, so the call stays.
    fn div_pick(
        &self,
        k: u32,
        ret: u32,
        div: Div,
        live_in: &BTreeMap<u32, live::Live>,
    ) -> Option<(usize, bool)> {
        let c = self.shape(k)?;
        let live = live_in.get(&ret).copied().unwrap_or(live::ALL) & 0xf;
        let (w, rem) = match div.rem {
            Some(r) if live & 1 << r != 0 || (live & 1 == 0 && c.results & 1 == 0) => (r, true),
            _ => (0, div.mod_r0),
        };
        let others = u32::from(c.results) & !(1u32 << w);
        (c.results & 1 << w != 0 && live & others == 0).then_some((w, rem))
    }

    /// A call of libgcc's division `k` (native/lift-libgcc-div; the
    /// callee known by its names-file symbol, [`division_of`]) as C's
    /// `/` or `%`, truncating, as `i32` or `u32`: one of
    /// [`FnPrinter::div_candidates`] where, of the results `k` gives,
    /// only the one printed is live at its return ([`FnPrinter::div_pick`]).
    /// Its liveness takes it to read r0 and r1 alone: what else the
    /// routine takes it only passes back, on its divide-by-0 path. A
    /// divisor that may be 0 keeps the call on that path (`if d != 0 {
    /// … } else { k(…)? }`: what the routine gives then is its own; its
    /// other parameters 0, as their values reach only results no one
    /// reads); a signed one that may be -1 divides by `wrapping_div`, as
    /// libgcc gives `i32::MIN` for `i32::MIN / -1`.
    fn division(&mut self, k: u32, at: u32) -> Option<String> {
        let &(dk, _, div, Some((w, rem))) = self.divs.get(&at)? else {
            return None;
        };
        if dk != k {
            return None;
        }
        let c = self.shape(k)?;
        let (n0, d0) = (self.reg(0), self.reg(1));
        let dc = const_text(&d0);
        // A dividend and divisor read once each, in order.
        let bind = dc.is_none() && !is_name(&d0);
        let (n, d) = if bind {
            ("n".to_string(), "d".to_string())
        } else {
            (n0.clone(), d0.clone())
        };
        let n = if one_term(&n) { n } else { format!("({n})") };
        let sym = if rem { "%" } else { "/" };
        let plant = self.holes.plant_div == Some(at) && dc != Some(0);
        self.soft.planted_div |= plant;
        let e = match (div.signed, dc) {
            (false, Some(dv)) => format!("{n} {sym} {dv:#x}"),
            (false, None) => format!("{n} {sym} {d}"),
            (true, Some(dv)) if dv as i32 != -1 => {
                format!("({n} as i32 {sym} {}) as u32", dv as i32)
            }
            (true, _) => format!(
                "({n} as i32).wrapping_{}({d} as i32) as u32",
                if rem { "rem" } else { "div" }
            ),
        };
        let e = if plant {
            format!("({e}).wrapping_add(1)")
        } else {
            e
        };
        let args: String = shape::regs(c.params)
            .map(|r| match r {
                0 => format!(", {n}"),
                1 => format!(", {d}"),
                _ => ", 0u32".to_string(),
            })
            .collect();
        let pick = match shape::regs(c.results).position(|r| r == w) {
            Some(i) if c.results.count_ones() > 1 => format!(".{i}"),
            _ => String::new(),
        };
        let (lets, st) = self.stack_args(k);
        let call = match lets.is_empty() {
            true => format!("f_{k:08x}(g, r13{args}{st})?{pick}"),
            false => format!("{{ {lets}f_{k:08x}(g, r13{args}{st})?{pick} }}"),
        };
        Some(match dc {
            Some(0) => format!("r{w} = {call};"),
            Some(_) => format!("r{w} = {e};"),
            None if bind => format!(
                "r{w} = {{ let (n, d) = ({n0}, {d0}); if d != 0 {{ {e} }} else {{ {call} }} }};"
            ),
            None => format!("r{w} = if {d} != 0 {{ {e} }} else {{ {call} }};"),
        })
    }

    /// The call statement: `lhs call?;`.
    fn call_stmt(&mut self, k: u32) -> String {
        let (lhs, call) = self.call(k);
        let given = self.take_given(k);
        self.soft.gives_taken += usize::from(!given.is_empty());
        format!("{lhs}{call}?;{given}")
    }

    /// Register `r` as the code printing now reads it: what this block
    /// let it be ([`FnPrinter::bound`]), or its local.
    fn reg(&self, r: usize) -> String {
        match self.bound.get(r) {
            Some(Some(b)) => b.clone(),
            _ => format!("r{r}"),
        }
    }

    /// The registers of `m` (bit `n` for rN of r0-r3), each as
    /// [`FnPrinter::reg`] reads it, as a value: `()`, `r0`, `(r0, v3)`.
    fn regs_value(&self, m: u8) -> String {
        let rs: Vec<String> = shape::regs(m).map(|r| self.reg(r)).collect();
        match &rs[..] {
            [] => "()".into(),
            [r] => r.clone(),
            _ => format!("({})", rs.join(", ")),
        }
    }

    /// The registers of r0-r3 (bit `n` for rN) its summary shows hold
    /// its entry lr only on every return ([`Summary::lr_left`]): no value.
    fn lr_left(&self) -> u8 {
        self.sums
            .get(self.f.entry)
            .filter(|s| s.returns)
            .map_or(0, |s| s.lr_left)
    }

    /// The registers of r0-r3 its returns give back: a shaped function's
    /// results; a four-register one's four, but one holding its entry lr
    /// only ([`FnPrinter::lr_left`]), which it gives back as passed, as a
    /// shaped one does each register that isn't a result (the summaries'
    /// callers take it so: `Sum::lr_kept`).
    fn returned(&self) -> u8 {
        self.me.map_or(0xf & !self.lr_left(), |sh| sh.results)
    }

    /// The return statement.
    fn ret(&self) -> String {
        let returned = self.returned();
        let e = match self.me {
            None => format!(
                "[{}]",
                (0..4)
                    .map(|r| if returned & 1 << r != 0 {
                        self.reg(r)
                    } else {
                        format!("e{r}")
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Some(s) => self.regs_value(s.results),
        };
        // After a context restore, a return into its save's caller
        // ([`longjmp`]).
        let restore = if self.restoring {
            format!(
                "if ctx_buf != 0 {{ restore(ctx_buf, [{}]); }} ",
                (0..4).map(|r| self.reg(r)).collect::<Vec<_>>().join(", ")
            )
        } else {
            String::new()
        };
        format!("{restore}{}return Ok({e});", self.give())
    }

    /// A tail call, `call` of `k` (`None`: through `call_fn`) giving
    /// `results` (`None`: all of r0-r3) into `lhs`: returned as it is
    /// where this function gives the same. One that gives r4-r11 back
    /// ([`Summary::gives`]) takes what `k` gives first, then returns its
    /// own: `k` gives every one of them it may change (the summaries'
    /// closure over jumps), or it is a hole.
    fn tail(&mut self, k: Option<u32>, results: Option<u8>, lhs: &str, call: &str) -> String {
        let mine = self.gives(self.f.entry);
        if mine == 0 {
            return if results == self.me.map(|m| m.results) {
                format!("return {call};")
            } else {
                format!("{lhs}{call}?; {}", self.ret())
            };
        }
        let given = match k {
            Some(k) => {
                // (No summary: a stand-in, which may change any of
                // them; another code context's has its own.)
                let changes = match self.sums.get(k) {
                    Some(s) => (s.changes >> 4) as u8,
                    None => self.gives_by.get(&k).map_or(0xff, |&(c, _)| (c >> 4) as u8),
                };
                if mine & changes & !self.gives(k) != 0 {
                    self.hole(
                        self.f.entry & !1,
                        HoleKind::Takes,
                        format!("gives r4-r11 back to its callers and jumps into {k:#010x}, which changes one and doesn't give it back (a stand-in, or another code context's)"),
                    );
                }
                self.take_given(k)
            }
            None => String::new(),
        };
        format!("{lhs}{call}?;{given} {}", self.ret())
    }

    fn call_then(&mut self, call: String, ret: u32, at: u32) -> String {
        // A return site that is another function's entry: the call
        // returns into it, as a fall (a callee that never returns never
        // gets there; `--fall-as-tail-call` makes it a tail call, as for a
        // fall). One with no code: the callee never returns.
        let then = if self.labels.contains_key(&ret) {
            self.goto(ret, at)
        } else if self.all.contains(&ret) {
            self.fall_into(ret)
        } else {
            NEVER_RETURNS.to_string()
        };
        format!("{call}\n                    {then}")
    }

    /// An indirect call at `at` to key `k` through `call_fn`: all of
    /// r0-r3 in and out, or, where its callee set is complete, what its
    /// callees read in and what they may change out.
    fn call_fn(&mut self, at: u32, k: &str) -> String {
        self.soft.indirect += 1;
        let (pass, back) = self.args.by_site.get(&at).copied().unwrap_or((0xf, 0xf));
        if self.args.by_site.contains_key(&at) {
            self.soft.indirect_complete += 1;
            if pass == 0xf {
                self.soft.indirect_four_complete += 1;
            }
        }
        // The functions the holes file says this call reaches that take
        // one of r4-r11 (`[[takes]]`): to those, with this function's.
        let mut named: Vec<(u32, u8, bool)> = self
            .holes
            .takes
            .iter()
            .filter(|(_, (sites, _))| sites.contains(&at))
            .map(|(&e, _)| (e, self.passed(e)))
            .filter(|&(e, m)| {
                let seen = |s: &Summary| s.passes.contains(&(at, e));
                m != 0 && self.sums.get(self.f.entry).is_some_and(seen)
            })
            .map(|(e, m)| (e, self.taken(m), true))
            .collect();
        // And those of its callee set that return one of r4-r11 as it
        // came: with that register ([`FnPrinter::echoes`]).
        for &e in self.args.echoes.get(&at).into_iter().flatten() {
            if let Some(n) = named.iter_mut().find(|n| n.0 == e) {
                n.1 |= self.echoes(e);
            } else if self.echoes(e) != 0 {
                named.push((e, self.echoes(e), false));
            }
        }
        if !named.is_empty() {
            let mut t = format!("match {k} {{ ");
            for (e, m, takes) in named {
                if takes {
                    self.soft.passes.insert((at, e));
                }
                write!(
                    t,
                    "{:#010x} => {{ {}{}?; }} ",
                    self.id(e),
                    self.results_lhs(e),
                    taking(e, m, false)
                )
                .unwrap();
            }
            write!(t, "k => {{ {} }} }}", call_fn_text("k", pass, back)).unwrap();
            return t;
        }
        call_fn_text(k, pass, back)
    }

    /// Whether exit `x`'s printed code ([`FnPrinter::exit`]) reads its
    /// target value: only a dynamic jump's does, unless it is a plain
    /// return to the entry lr or a call through a register whose one
    /// callee is called directly.
    fn reads_target(&self, x: &ExitInfo) -> bool {
        if x.plan == Plan::Unwind {
            return true;
        }
        let Plan::Dynamic { ret, target, .. } = x.plan else {
            return false;
        };
        if ret.is_some() {
            return !target.is_some_and(|tk| self.all.contains(&tk) && !self.takers.contains(&tk));
        }
        let to_lr = self
            .sums
            .get(self.f.entry)
            .is_some_and(|s| s.lr_returns.contains(&x.at));
        !(to_lr && self.lr_ret)
    }

    /// The loads of a block's `insts` whose read has no effect, so that
    /// one nothing uses prints as nothing (unit `native/lift-plain-arith`):
    /// a stack slot's, a typed global's or heap object's, or one the
    /// value-set analysis bounds to RAM, ROM or the display memories. One
    /// that may reach I/O, SRAM or anywhere still prints, as a statement.
    fn quiet_loads(
        &self,
        insts: &[Inst],
        typed: &[Option<Place>],
        objs: &[Option<Obj>],
        refs: &[Option<HeapRef>],
    ) -> Vec<bool> {
        let quiet_region = |r: usize| matches!(metrics::REGIONS[r], "ram" | "rom" | "display");
        let mut at = 0;
        let mut q = vec![false; insts.len()];
        for (i, inst) in insts.iter().enumerate() {
            match inst.op {
                Op::Insn(a) => at = a,
                Op::Load { addr, .. } => {
                    let w = typed_as(&typed[i], &objs[i], refs[i].is_some())
                        .unwrap_or_else(|| self.vsa_where(insts, addr, at));
                    q[i] = match w {
                        Where::Global
                        | Where::Object
                        | Where::Ref
                        | Where::RomStatic
                        | Where::Sp => true,
                        Where::Const(r) | Where::Computed(r) => quiet_region(r),
                        Where::Unknown => false,
                    };
                }
                _ => {}
            }
        }
        q
    }

    /// Whether inst `i`, op `op`, of the block whose uses are counted
    /// prints as nothing where nothing uses it: a pure op or a quiet load
    /// ([`FnPrinter::quiet_loads`]).
    fn gone_if_unused(&self, i: usize, op: &Op) -> bool {
        pure(op) || self.quiet.get(i).copied().unwrap_or(false)
    }

    /// The exits of a block's `insts` whose printed code doesn't read
    /// their target ([`FnPrinter::reads_target`]), by inst, with what
    /// each reads instead: a jump table matched on its cases reads its
    /// index ([`FnPrinter::table_cases`]), any other nothing.
    fn blind_exits(&self, insts: &[Inst], xs: &[ExitInfo]) -> Vec<Option<Vec<ValueId>>> {
        let mut b = vec![None; insts.len()];
        for x in xs {
            if x.index < insts.len() && matches!(insts[x.index].op, Op::Exit(_)) {
                b[x.index] = match self.table_cases(insts, x) {
                    Some(c) => Some(vec![c.x]),
                    None => (!self.reads_target(x)).then(Vec::new),
                };
            }
        }
        b
    }

    /// The jump through a closed table ([`closed_jump`]) that exit `x` of
    /// `insts` is, by its cases (readable/jump-table-cases): its target
    /// the word of the cartridge ROM's table at `base + (x << 2)`, every
    /// entry Recovery bounds it to a target it resolved. The `match`
    /// then goes on `x` with each target's indices, as a C `switch`
    /// reads, not on the code address the entry holds; on the value `x`
    /// is less a constant (its first case), with the indices plus it,
    /// where it is one (readable/switch-case-names); on the index plus
    /// that constant where the block before (the compare's) took it off
    /// ([`FnPrinter::index_less_before`],
    /// readable/table-offset-other-block). `None` for any other jump,
    /// which matches on its target's key.
    fn table_cases(&self, insts: &[Inst], x: &ExitInfo) -> Option<TableCases> {
        let Plan::Dynamic { ret: None, .. } = x.plan else {
            return None;
        };
        let (exchange, t) = match insts.get(x.index)?.op {
            Op::Exit(Exit::Jump(t)) => (false, t),
            Op::Exit(Exit::JumpExchange(t)) => (true, t),
            _ => return None,
        };
        if self.ctx.base != ROM_BASE || !closed_jump(self.ctx, x.at, x.thumb) {
            return None;
        }
        let src = [x.at, x.at.wrapping_sub(2)]
            .into_iter()
            .find_map(|a| self.ctx.disc.rec.jumps.get(&a))
            .and_then(|j| match j {
                JumpRes::Resolved(j) => j.table,
                _ => None,
            })?;
        if src.size != 4 {
            return None;
        }
        let op = |v: ValueId| insts.get(v.index()).map(|i| i.op);
        let cst = |v: ValueId| match op(v)? {
            Op::Const(c) | Op::Pool(c) => Some(c),
            _ => None,
        };
        // An `ldr`'s rotate by its address's low bits: none, the table's
        // words aligned.
        let t = match op(t)? {
            Op::Shift {
                kind: ShiftType::Ror,
                v,
                ..
            } => v,
            _ => t,
        };
        let Op::Load {
            width: Width::Word,
            addr,
        } = op(t)?
        else {
            return None;
        };
        // Thumb's `adds` is an `AddWithCarry` with no carry in.
        let (a, b) = match op(addr)? {
            Op::Bin(BinOp::Add, a, b) => (a, b),
            Op::Adc { a, b, c } if matches!(op(c)?, Op::Bit(false) | Op::Const(0)) => (a, b),
            _ => return None,
        };
        let (base, scaled) = match (cst(a), cst(b)) {
            (Some(c), None) => (c, b),
            (None, Some(c)) => (c, a),
            _ => return None,
        };
        let Op::Shift {
            kind: ShiftType::Lsl,
            v: ix,
            amount,
        } = op(scaled)?
        else {
            return None;
        };
        if cst(amount)? != 2
            || base % 4 != 0
            || src.first < base
            || (src.first - base) % 4 != 0
            || u64::from(src.last) + 4 > ROM_BASE as u64 + self.ctx.rom.len() as u64
        {
            return None;
        }
        let targets: BTreeSet<u32> = self.ctx.table_targets(x.at, x.thumb)?.into_iter().collect();
        let first = (src.first - base) / 4;
        let mut keys = Vec::new();
        for n in 0..src.entries() {
            let w = self.ctx.read(src.first + 4 * n, 4);
            let k = match () {
                _ if exchange && w & 1 != 0 => w,
                _ if exchange || !x.thumb => w & !3,
                _ => w | 1,
            };
            if !targets.contains(&k) {
                return None;
            }
            keys.push((first + n, k));
        }
        // An index less its first case (`sub r0, #1`: agbcc's `adds` of
        // its negation, with carry in) switches on the value before it:
        // each case its index plus that.
        // The index less its first case in the block before, the
        // compare's (agbcc: `subs r0, #3; cmp r0, #50; bhi`, the table in
        // a block of its own; readable/table-offset-other-block): the
        // match goes on the register plus it, its cases the value's.
        let (y, add, from) = match index_less(insts, ix) {
            Some((y, add)) => (y, add, None),
            None => match self.index_less_before(insts, ix) {
                Some((p, y, add)) => (ix, add, Some((p, y))),
                None => (ix, 0, None),
            },
        };
        let (lo, n) = (keys.first()?.0.wrapping_sub(add), keys.len() as u32);
        if add == 0 || lo.checked_add(n - 1).is_none() {
            return Some(TableCases {
                x: ix,
                keys,
                plus: 0,
                from: None,
            });
        }
        let keys = keys
            .into_iter()
            .map(|(n, k)| (n.wrapping_sub(add), k))
            .collect();
        Some(TableCases {
            x: y,
            keys,
            plus: if from.is_some() {
                add.wrapping_neg()
            } else {
                0
            },
            from,
        })
    }

    /// The index `ix` of the table jump ending `insts` as the block
    /// before computed it, less a constant ([`FnPrinter::table_cases`]):
    /// `ix` reads a register nothing in its own block writes, the block
    /// has one way in, and that block's last write of the register before
    /// its exit is [`index_less`]'s shape. That block, the value before the
    /// subtraction in it, and what was added (the negated first case).
    fn index_less_before(&self, insts: &[Inst], ix: ValueId) -> Option<(u32, ValueId, u32)> {
        let Op::GetReg(r) = insts.get(ix.index())?.op else {
            return None;
        };
        if insts[..ix.index()]
            .iter()
            .any(|i| matches!(i.op, Op::SetReg(w, _) if w == r))
        {
            return None;
        }
        let f = self.f;
        let (&b, _) = f
            .blocks
            .iter()
            .find(|(_, gb)| std::ptr::eq(gb.block.insts.as_slice(), insts))?;
        if b == f.entry {
            return None;
        }
        let mut ins = f.blocks.iter().flat_map(|(&k, gb)| {
            exits(self.ctx, gb)
                .into_iter()
                .filter(move |x| successors(self.ctx, x).contains(&b))
                .map(move |x| (k, x))
        });
        let (p, x) = ins.next()?;
        if ins.next().is_some() {
            return None;
        }
        // The way in neither a call's return nor a SWI's.
        if x.ret == Some(b)
            || matches!(x.plan, Plan::Call { ret, .. } | Plan::CallVia { ret, .. } if ret == b)
            || matches!(x.plan, Plan::Swi { next } if next == b)
        {
            return None;
        }
        let pi = &f.blocks[&p].block.insts;
        let w = pi[..x.index.min(pi.len())]
            .iter()
            .rposition(|i| matches!(i.op, Op::SetReg(w, _) if w == r))?;
        let Inst {
            op: Op::SetReg(_, v),
            guard: None,
            ..
        } = pi[w]
        else {
            return None;
        };
        let (y, add) = index_less(pi, v)?;
        Some((p, y, add))
    }

    /// The family of named values (`[values]`) value `x` of block `b`'s
    /// `insts` takes, which a `match` on it names its cases by
    /// (readable/switch-case-names): a load of a field or global that
    /// takes one ([`FnPrinter::access_values`]), or a register that holds
    /// one where the block starts, on every way in ([`Fam`]), or a reload
    /// of a frame slot every store into which holds one
    /// ([`FnPrinter::slot_family`]: an enum parameter spilled); its copy
    /// (`adds rD, rS, #0`), its narrowing to a byte or halfword, or an
    /// `ldr`'s rotate of it by the address's low bits is the same value.
    /// A way that brings a constant the family holds agrees with it
    /// (readable/constants-assigned-by-name).
    fn value_family(
        &mut self,
        b: u32,
        insts: &[Inst],
        x: ValueId,
    ) -> Option<BTreeMap<u32, String>> {
        self.holes.values.as_ref()?;
        let mut seen = BTreeSet::new();
        match self.family_of(b, insts, x, &mut seen) {
            Fam::One(vs) => Some(vs),
            Fam::Open | Fam::Consts(_) | Fam::None => None,
        }
    }

    /// [`FnPrinter::value_family`] of `x`, the ways in `seen` so far.
    fn family_of(
        &mut self,
        b: u32,
        insts: &[Inst],
        x: ValueId,
        seen: &mut BTreeSet<(u32, u8)>,
    ) -> Fam {
        let Some(inst) = insts.get(x.index()) else {
            return Fam::None;
        };
        let cst = |v: ValueId| match insts.get(v.index()).map(|i| i.op) {
            Some(Op::Const(c)) => Some(c),
            _ => None,
        };
        let zero = |v: ValueId| {
            matches!(
                insts.get(v.index()).map(|i| i.op),
                Some(Op::Const(0) | Op::Bit(false))
            )
        };
        match inst.op {
            Op::Const(c) | Op::Pool(c) => Fam::Consts(BTreeSet::from([c])),
            Op::Bin(BinOp::And, y, m) if matches!(cst(m), Some(0xff | 0xffff)) => {
                self.family_of(b, insts, y, seen)
            }
            // A copy: agbcc's `adds rD, rS, #0`.
            Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Or, y, k) if zero(k) => {
                self.family_of(b, insts, y, seen)
            }
            Op::Adc { a: y, b: k, c } if zero(k) && zero(c) => self.family_of(b, insts, y, seen),
            // An `ldr`'s rotate by its address's low bits: none, a word's
            // aligned (as [`FnPrinter::table_cases`] reads it).
            Op::Shift {
                kind: ShiftType::Ror,
                v,
                ..
            } if matches!(
                insts.get(v.index()).map(|i| i.op),
                Some(Op::Load {
                    width: Width::Word,
                    ..
                })
            ) =>
            {
                self.family_of(b, insts, v, seen)
            }
            Op::Shift {
                kind: ShiftType::Lsr | ShiftType::Asr,
                v,
                amount,
            } if matches!(cst(amount), Some(16 | 24)) => match insts.get(v.index()).map(|i| i.op) {
                Some(Op::Shift {
                    kind: ShiftType::Lsl,
                    v: y,
                    amount: a,
                }) if cst(a) == cst(amount) => self.family_of(b, insts, y, seen),
                _ => Fam::None,
            },
            Op::Load { .. } => {
                if let Some(fam) = self.slot_family(b, x.index(), seen) {
                    return fam;
                }
                let cur = std::mem::replace(&mut self.cur, b);
                let (typed, _, refs) = self.accesses(insts);
                let vs = self.access_values(insts, x.index(), &typed, &refs);
                self.cur = cur;
                vs.map_or(Fam::None, Fam::One)
            }
            Op::GetReg(r) => {
                // Its last write in the block before, else the block's way in.
                match insts[..x.index()]
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, i)| matches!(i.op, Op::SetReg(w, _) if w == r))
                {
                    Some((_, Inst { guard: Some(_), .. })) => Fam::None,
                    Some((
                        _,
                        &Inst {
                            op: Op::SetReg(_, v),
                            ..
                        },
                    )) => self.family_of(b, insts, v, seen),
                    Some(_) => Fam::None,
                    None => self.family_in(b, r.0, seen),
                }
            }
            _ => Fam::None,
        }
    }

    /// The family a reload of a frame slot takes (an enum parameter
    /// spilled to the stack and read back at the switch): the load at inst
    /// `i` of block `b` reaches its own frame's slot exactly, and those
    /// bytes are a parameter's home by the DWARF
    /// ([`FnPrinter::param_home_family`]); or the slot is one no
    /// callee reaches ([`FnPrinter::slot_kept`]), and every store into the
    /// function's frame
    /// that touches those bytes writes them from the same offset, as wide
    /// or wider; their values' families met. `None`: not such a load
    /// (ask its access instead).
    fn slot_family(&mut self, b: u32, i: usize, seen: &mut BTreeSet<(u32, u8)>) -> Option<Fam> {
        let fr = self.frame?;
        let frame::Place::Exact(o, n) = *fr.places.get(&(b, i))? else {
            return None;
        };
        if let Some(fam) = self.param_home_family(b, o, n) {
            return Some(fam);
        }
        if o + i32::from(n) > 0 || !self.slot_kept(fr, o, n)? {
            return None;
        }
        // A slot's way in, kept apart from the registers' (r is 0-15).
        if !seen.insert((o as u32, SLOT_WAY)) {
            return Some(Fam::Open);
        }
        let f = self.f;
        let mut stores = Vec::new();
        for (&(sb, si), p) in &fr.places {
            let Some(inst) = f.blocks.get(&sb).and_then(|gb| gb.block.insts.get(si)) else {
                continue;
            };
            let Op::Store { value, .. } = inst.op else {
                continue;
            };
            match *p {
                frame::Place::Exact(so, sn)
                    if so + i32::from(sn) <= o || o + i32::from(n) <= so => {}
                frame::Place::Exact(so, sn) if so == o && sn >= n && inst.guard.is_none() => {
                    stores.push((sb, value));
                }
                frame::Place::Elsewhere => {}
                _ => return Some(Fam::None),
            }
        }
        let mut fam = if stores.is_empty() {
            Fam::None
        } else {
            Fam::Open
        };
        for (sb, v) in stores {
            if matches!(fam, Fam::None) {
                break;
            }
            let insts = &f.blocks[&sb].block.insts;
            fam = fam.meet(self.family_of(sb, insts, v, seen));
        }
        Some(fam)
    }

    /// The family of the parameter whose stack home, the DWARF says,
    /// starts frame bytes `o..o + n` and fits in them where block `b`
    /// reads them (agbcc spills a `u8` parameter it reads after calls as
    /// a word, `str r1, [sp, #4]`): its argument register's
    /// ([`crate::types::Types::values_of_arg`]), whatever else is stored
    /// there (`fontId = str[i]` in a font change) or however its slot
    /// escapes. The bytes are that C variable, so its cases are its
    /// type's names. `None`: no such parameter, or another variable
    /// shares the bytes.
    fn param_home_family(&self, b: u32, o: i32, n: u8) -> Option<Fam> {
        let map = self.holes.dwarf.as_deref()?;
        let vars = map.locals.get(&self.f.entry)?;
        let entry = self.f.blocks.get(&self.f.entry)?;
        let base = crate::dwarf::prologue_sp(&entry.block.insts)?;
        let types = self.holes.types.as_deref().or(self.holes.values.as_deref());
        let size = |c: Option<&str>| {
            c.and_then(|c| Some(types?.size(&types?.of_c(c)?) as i32))
                .filter(|&z| z > 0)
                .unwrap_or(4)
        };
        let (lo, hi) = (o, o + i32::from(n));
        let mut home = None;
        for l in vars {
            let crate::names::Home::Slot(k) = l.home else {
                continue;
            };
            let (a, z) = (base + k, base + k + size(l.ty.as_deref()));
            if z <= lo || hi <= a || !(l.from <= b && b < l.to) {
                continue;
            }
            if home.is_some() || !l.param || a != lo || z > hi {
                return None;
            }
            home = Some(l);
        }
        let ident = map.local_ident(&home?.name)?;
        let values = self.holes.values.as_deref()?;
        let r = values
            .proto_of(self.f.entry)?
            .args
            .iter()
            .position(|a| a.as_ref().is_some_and(|(id, _)| *id == ident))?;
        values.values_of_arg(self.f.entry, r).cloned().map(Fam::One)
    }

    /// Whether no callee reaches bytes `o..o + n` of `fr`, a frame slot
    /// (`None`: no slot holds them): it doesn't escape, or it escapes only
    /// by [`Kind::Call`] from addresses at or below it each of which lies
    /// in a lent object (`self.locals`) that ends below it, whose borrowers
    /// reach only its bytes ([`frame::lend`]).
    fn slot_kept(&self, fr: &Frame, o: i32, n: u8) -> Option<bool> {
        let s = fr.slots.iter().find(|s| s.lo <= o && o < s.hi)?;
        if o + i32::from(n) > s.hi {
            return Some(false);
        }
        if !s.escapes() {
            return Some(true);
        }
        if s.escapes != Kind::Call as u8 || fr.passed_else.iter().any(|&k| k < s.hi) {
            return Some(false);
        }
        let lent_below = |k: i32| {
            self.locals
                .iter()
                .any(|l| l.lent && l.holds(k) && l.lo + l.len as i32 <= s.lo)
        };
        Some(
            fr.lends
                .values()
                .flatten()
                .all(|&(_, k)| k >= s.hi || lent_below(k)),
        )
    }

    /// The family register `r` holds where block `b` starts: the one each
    /// way in leaves in it (a call's or a SWI's return none in r0-r3, r12
    /// or lr), the entry's a parameter's whose C type is an enum family's
    /// ([`crate::types::Types::values_of_arg`]).
    fn family_in(&mut self, b: u32, r: u8, seen: &mut BTreeSet<(u32, u8)>) -> Fam {
        if !seen.insert((b, r)) {
            return Fam::Open;
        }
        let mut fam = Fam::Open;
        if b == self.f.entry {
            let vs = (r < 4)
                .then(|| self.holes.values.as_deref()?.values_of_arg(b, r as usize))
                .flatten();
            fam = fam.meet(vs.cloned().map_or(Fam::None, Fam::One));
        }
        let f = self.f;
        if self.ways_in.is_none() {
            let mut m: BTreeMap<u32, Vec<(u32, ExitInfo)>> = BTreeMap::new();
            for (&k, gb) in &f.blocks {
                for x in exits(self.ctx, gb) {
                    for t in successors(self.ctx, &x) {
                        m.entry(t).or_default().push((k, x));
                    }
                }
            }
            self.ways_in = Some(m);
        }
        let ins = self
            .ways_in
            .as_ref()
            .and_then(|m| m.get(&b))
            .cloned()
            .unwrap_or_default();
        for (p, x) in ins {
            if matches!(fam, Fam::None) {
                break;
            }
            let returns = x.ret == Some(b)
                || matches!(x.plan, Plan::Call { ret, .. } | Plan::CallVia { ret, .. } if ret == b)
                || matches!(x.plan, Plan::Swi { next } if next == b);
            // A direct call's result in r0 takes its callee's family, or
            // the one a constant it is passed keys ([`keyed_family`];
            // readable/constants-by-name); what else a call returns in,
            // none.
            if returns && r == 0 {
                let target = match x.plan {
                    Plan::Call { target, ret, .. } if ret == b => Some(target),
                    _ => None,
                };
                let pi = &f.blocks[&p].block.insts;
                let vs = target.and_then(|k| {
                    let t = self.holes.values.as_deref()?;
                    t.values_of_ret(k)
                        .or_else(|| keyed_family(t, k, pi, x.index))
                });
                match vs {
                    Some(vs) => {
                        fam = fam.meet(Fam::One(vs.clone()));
                        continue;
                    }
                    None => return Fam::None,
                }
            }
            if returns && matches!(r, 0..=3 | 12 | 14) {
                return Fam::None;
            }
            let pi = &f.blocks[&p].block.insts;
            let last = pi[..x.index.min(pi.len())]
                .iter()
                .rposition(|i| matches!(i.op, Op::SetReg(w, _) if w.0 == r));
            let got = match last.map(|n| &pi[n]) {
                Some(Inst { guard: Some(_), .. }) => Fam::None,
                Some(&Inst {
                    op: Op::SetReg(_, v),
                    ..
                }) => self.family_of(p, pi, v, seen),
                Some(_) => Fam::None,
                None => self.family_in(p, r, seen),
            };
            fam = fam.meet(got);
        }
        fam
    }

    /// [`switch::named_pattern`] by the names `vs` gives, recorded for
    /// `main.rs`'s declarations ([`FnPrinter::value_name`]).
    fn named_pattern(&self, ranges: &[(u32, u32)], vs: &BTreeMap<u32, String>) -> String {
        let (p, used) = switch::named_pattern(ranges, |v| vs.get(&v).cloned());
        for v in used {
            self.value_name(vs, v);
        }
        p
    }

    /// The insts of the block whose exit `x` is: the block being
    /// printed's, else the one holding its instruction.
    fn exit_insts(&self, x: &ExitInfo) -> Option<&[Inst]> {
        let f = self.f;
        let is_exit = |gb: &crate::func::GBlock| {
            gb.insns.iter().any(|&(a, _)| a == x.at)
                && matches!(
                    gb.block.insts.get(x.index),
                    Some(Inst {
                        op: Op::Exit(_),
                        ..
                    })
                )
        };
        f.blocks
            .get(&self.cur)
            .filter(|gb| is_exit(gb))
            .or_else(|| f.blocks.values().find(|gb| is_exit(gb)))
            .map(|gb| gb.block.insts.as_slice())
    }

    /// Exit `x`'s code ([`FnPrinter::exit_code`]), with the call it makes
    /// knowing its exit ([`FnPrinter::exit_i`]).
    fn exit(&mut self, e: Exit, x: &ExitInfo, thumb: bool) -> String {
        self.exit_i = Some(x.index);
        let s = self.exit_code(e, x, thumb);
        self.exit_i = None;
        s
    }

    fn exit_code(&mut self, e: Exit, x: &ExitInfo, thumb: bool) -> String {
        self.tail_for = false;
        let ind = "                    ";
        let at = x.at;
        let regs = "[r0, r1, r2, r3]";
        let mut s = String::new();
        // sp goes to the current mode's bank, as at a store.
        let wait = match x.idle {
            Idle::Edge => "bank_sp(g, r13); hw::idle(g)?; ",
            Idle::Spin => &format!("bank_sp(g, r13); hw::spin_at(g, {at:#x})?; "),
            Idle::Exit => "bank_sp(g, r13); hw::idle_exit(g)?; ",
            _ => "",
        };
        // Even when a wait ends the run, its incoming bank can be reused.
        let held = self.banked.get(&self.cur).and_then(|b| b.get(x.index)) == Some(&true)
            && self.f.blocks[&self.cur].insns.iter().any(|&(a, _)| a == at);
        let wait = if wait.is_empty() || (self.needs_bank() && !held) {
            self.soft.bank_sp_calls += u64::from(!wait.is_empty());
            wait
        } else {
            self.soft.banks_left_out += u64::from(self.needs_bank());
            self.soft.banks_frameless += u64::from(!self.needs_bank());
            wait.strip_prefix("bank_sp(g, r13); ").unwrap_or(wait)
        };
        match x.plan {
            Plan::Static(k) | Plan::Rekey(k) => {
                let j = self.goto(k, at);
                writeln!(s, "{ind}{wait}{j}").unwrap();
            }
            Plan::Call { target, ret } => {
                self.passes_at(at, target);
                // A call of a context save in a catch point ([`longjmp`]):
                // the buffer it is given, where a restore of it goes on,
                // and what the save stores natively (the registers a
                // restore sets back, [`catch_form`]).
                if self.jumps.save_fns.contains(&target)
                    && let Some(&l) = self.labels.get(&ret)
                    && self.jumps.catch(self.f.entry).is_some()
                {
                    writeln!(
                        s,
                        "{ind}ctx_buf = {}; ctx_at = {l}; ctx_regs = {CTX_REGS};",
                        self.reg(0)
                    )
                    .unwrap();
                }
                let c = self.call_or_division(target, at);
                let c = self.call_then(c, ret, at);
                writeln!(s, "{ind}{wait}{c}").unwrap();
            }
            Plan::CallVia { reg, ret, .. } => {
                let r = reg.index();
                let t = format!("r{r}");
                let c = self.call_fn(
                    at,
                    &self.keyed(&t, format!("if {t} & 1 != 0 {{ {t} }} else {{ {t} & !3 }}")),
                );
                let c = self.call_then(c, ret, at);
                writeln!(s, "{ind}{wait}{c}").unwrap();
            }
            Plan::Dynamic { ret, target, .. } => {
                let t = match e {
                    Exit::Jump(t) | Exit::JumpExchange(t) => self.val(t),
                    Exit::ExceptionReturn(_) => {
                        self.hole(
                            at,
                            HoleKind::Cpu,
                            "CPU state: an exception return (CPSR = SPSR)",
                        );
                        return s;
                    }
                    _ => unreachable!("a dynamic exit jumps"),
                };
                // The key of the target value, as the jump takes it.
                let k = match e {
                    Exit::JumpExchange(_) => {
                        format!("(if {t} & 1 != 0 {{ {t} }} else {{ {t} & !3 }})")
                    }
                    _ if thumb => format!("({t} | 1)"),
                    _ => format!("({t} & !3)"),
                };
                let k = self.keyed(&t, k);
                if let Some(ret) = ret {
                    // An indirect call.
                    // (One that takes r4-r11 from its callers goes by
                    // `call_fn` all the same: the summaries took this for
                    // an indirect call, so what it would pass went unread.)
                    let c = match target {
                        Some(tk) if self.all.contains(&tk) && !self.takers.contains(&tk) => {
                            self.call_or_division(tk, at)
                        }
                        Some(tk) if self.all.contains(&tk) => {
                            if !self
                                .sums
                                .get(self.f.entry)
                                .is_some_and(|s| s.passes.contains(&(at, tk)))
                            {
                                self.hole(at, HoleKind::Takes, format!("a call through a register to {tk:#010x}, which takes r4-r11 from its callers: not passed (the holes file's takes can name the call)"));
                            }
                            self.call_fn(at, &k)
                        }
                        _ => self.call_fn(at, &k),
                    };
                    let c = self.call_then(c, ret, at);
                    writeln!(s, "{ind}{c}").unwrap();
                    return s;
                }
                // A return, a jump through a table or a known target, or a
                // tail call through a register.
                let targets = match dyn_targets(self.ctx, self.holes, at, thumb, target) {
                    Ok(ts) => ts,
                    Err(a) => {
                        self.hole(
                            a, HoleKind::Jump,
                            "an indirect jump Recovery didn't resolve (give its targets in the holes file)",
                        );
                        target.into_iter().collect()
                    }
                };
                // A jump to the entry lr, which is `RET`: a plain return,
                // the popped word left in its register
                // (`native/lift-pop-return`).
                let to_lr = self
                    .sums
                    .get(self.f.entry)
                    .is_some_and(|s| s.lr_returns.contains(&at));
                if to_lr && self.lr_ret {
                    self.soft.lr_returns += 1;
                    writeln!(s, "{ind}{}", self.ret()).unwrap();
                    return s;
                }
                if to_lr {
                    self.soft.lr_returns_call_fn += 1;
                }
                // A closed table ([`closed_jump`]): its targets are all
                // there is, so no return and no `call_fn` arm.
                let closed = !targets.is_empty() && closed_jump(self.ctx, at, thumb);
                let t = if closed {
                    self.soft.closed_tables += 1;
                    format!("unreachable!(\"{at:#010x}: a jump outside its table\")")
                } else {
                    writeln!(s, "{ind}let t: u32 = {t};").unwrap();
                    writeln!(s, "{ind}if t & !3 == RET {{ {} }}", self.ret()).unwrap();
                    // Anything else is a function's entry, taken as a tail
                    // call (`call_fn` panics on any other value): the
                    // match's last arm, as a target's jump may fall through
                    // (structured).
                    self.tail(
                        None,
                        None,
                        "[r0, r1, r2, r3] = ",
                        &format!("call_fn(g, {k}, r13, {regs})"),
                    )
                };
                // A table matched on its cases: on its index, each arm's
                // pattern the indices whose entries hold its targets.
                let cases = closed
                    .then(|| self.exit_insts(x).and_then(|is| self.table_cases(is, x)))
                    .flatten();
                // Its cases by the names of the values the value takes
                // (readable/switch-case-names), its exit the current block's.
                let f = self.f;
                let here = f.blocks.get(&self.cur).map(|gb| gb.block.insts.as_slice());
                // (Or the block before's value, where it took the first
                // case off.)
                let fam = match (&cases, here) {
                    (
                        Some(TableCases {
                            from: Some((p, y)), ..
                        }),
                        _,
                    ) => match f.blocks.get(p).map(|gb| gb.block.insts.as_slice()) {
                        Some(pi) => self.value_family(*p, pi, *y),
                        None => None,
                    },
                    (Some(c), Some(is))
                        if self.exit_insts(x).is_some_and(|e| std::ptr::eq(e, is)) =>
                    {
                        self.value_family(self.cur, is, c.x)
                    }
                    _ => None,
                };
                if targets.is_empty() {
                    writeln!(s, "{ind}{t}").unwrap();
                } else {
                    self.soft.dyn_jumps += 1;
                    match &cases {
                        Some(c) => {
                            self.soft.tables_by_case += 1;
                            let on = match c.plus {
                                0 => self.whole(c.x),
                                k => format!("{}.wrapping_add({k:#x})", self.val(c.x)),
                            };
                            writeln!(s, "{ind}match {on} {{").unwrap();
                        }
                        None => writeln!(s, "{ind}match {k} {{").unwrap(),
                    }
                    let mut tail_for = false;
                    // Ending the block's code, an arm's `break` to where
                    // falling off it goes is its end; arms of the same
                    // code are one (unit `native/lift-join-shape`).
                    let fall = self.fall.filter(|_| self.tail_edge);
                    let mark = self.mark.take();
                    let mut arms: Vec<(Vec<u32>, String)> = Vec::new();
                    for tk in targets {
                        let j = self.goto(tk, at);
                        let j = fall.map_or(j.clone(), |l| fall_off(&j, l));
                        tail_for |= std::mem::take(&mut self.tail_for);
                        match arms.iter_mut().find(|(_, b)| b.trim() == j.trim()) {
                            Some((ks, _)) => ks.push(tk),
                            None => arms.push((vec![tk], j)),
                        }
                    }
                    // Its one arm that falls off takes the code after its
                    // labelled block ([`FnPrinter::seq`]).
                    if let Some(l) = mark {
                        let falls: Vec<usize> =
                            (0..arms.len()).filter(|&n| !diverges(&arms[n].1)).collect();
                        if let [n] = falls[..] {
                            arms[n].1.push_str(&fall_mark(l));
                            for a in &mut arms {
                                a.1.push_str(&arm_end(l));
                            }
                        }
                    }
                    // By case, each arm's pattern the indices whose
                    // entries hold its targets, in the order of its first.
                    let mut pats: Vec<(u32, String, String)> = Vec::new();
                    for (ks, j) in arms {
                        let pat = match &cases {
                            Some(c) => {
                                let mut ranges: Vec<(u32, u32)> = Vec::new();
                                for &(n, _) in c.keys.iter().filter(|(_, k)| ks.contains(k)) {
                                    match ranges.last_mut() {
                                        Some((_, hi)) if *hi + 1 == n => *hi = n,
                                        _ => ranges.push((n, n)),
                                    }
                                }
                                let Some(&(first, _)) = ranges.first() else {
                                    // A target no entry in its bounds holds.
                                    continue;
                                };
                                match &fam {
                                    Some(vs) => (first, self.named_pattern(&ranges, vs)),
                                    None => (first, switch::pattern(&ranges)),
                                }
                            }
                            None => (
                                0,
                                ks.iter()
                                    .map(|k| format!("{:#010x}", self.id(*k)))
                                    .collect::<Vec<_>>()
                                    .join(" | "),
                            ),
                        };
                        pats.push((pat.0, pat.1, j));
                    }
                    // (Stable: by address, as they were, where not by case.)
                    pats.sort_by_key(|p| p.0);
                    for (_, pat, j) in pats {
                        writeln!(s, "{ind}    {pat} => {{ {j} }}").unwrap();
                    }
                    self.tail_for = tail_for;
                    writeln!(s, "{ind}    _ => {{ {t} }}").unwrap();
                    writeln!(s, "{ind}}}").unwrap();
                }
            }
            // A context restore's jump into the frame that saved its block
            // ([`longjmp`]): an unwinding with the target's key, the sp it
            // loaded, and r0-r3 and the r4-r12 its function writes.
            Plan::Unwind => {
                let (Exit::Jump(t) | Exit::JumpExchange(t)) = e else {
                    unreachable!("an unwind jumps")
                };
                let t = self.val(t);
                let k = if thumb {
                    format!("{t} | 1")
                } else {
                    format!("{t} & !3")
                };
                let sets = self.jumps.unwinds.get(&at).copied().unwrap_or(0);
                let regs: Vec<String> = (0..13)
                    .map(|r| {
                        if r < 4 || sets & 1 << r != 0 {
                            self.reg(r)
                        } else {
                            "0".into()
                        }
                    })
                    .collect();
                writeln!(
                    s,
                    "{ind}resume({k}, {}, [{}], {sets:#x});",
                    self.reg(13),
                    regs.join(", ")
                )
                .unwrap();
            }
            Plan::Swi { next } => {
                let Exit::Swi { comment, .. } = e else {
                    unreachable!("a swi plan is a swi exit")
                };
                let n = runtime::bios::number(comment, thumb);
                let call = match n {
                    // The restart is `main`'s (the prelude's `soft_reset`).
                    0x00 => "soft_reset(g)?;".to_string(),
                    0x01 => "register_ram_reset(g, r0);".to_string(),
                    // `Stop` is a halt, as in the play build.
                    0x02 | 0x03 => {
                        if self.needs_bank() && !held {
                            self.soft.bank_sp_calls += 1;
                            "bank_sp(g, r13); hw::halt(g)?;".to_string()
                        } else {
                            self.soft.banks_left_out += u64::from(self.needs_bank());
                            self.soft.banks_frameless += u64::from(!self.needs_bank());
                            "hw::halt(g)?;".to_string()
                        }
                    }
                    0x04 => "r0 = intr_wait(g, r13, r0 != 0, r1)?;".to_string(),
                    0x05 => "r0 = intr_wait(g, r13, true, 1)?; r1 = 1;".to_string(),
                    0x06 => {
                        "let mut r = [r0, r1, r2, r3]; div(&mut r); [r0, r1, r2, r3] = r;".to_string()
                    }
                    0x08 => "r0 = hw::bios::sqrt(r0);".to_string(),
                    0x0A => "let (a, t) = hw::bios::arc_tan2_of(r0 as i32, r1 as i32); \
                        r0 = a as u32; r1 = t.map_or(r1, |t| t as u32); r3 = 0x170;"
                        .to_string(),
                    0x0B => "let mut r = [r0, r1, r2, r3]; cpu_set(g, r13, &mut r)?; [r0, r1, r2, r3] = r;".to_string(),
                    0x0C => "let mut r = [r0, r1, r2, r3]; cpu_fast_set(g, r13, &mut r)?; [r0, r1, r2, r3] = r;".to_string(),
                    0x0E | 0x0F => format!(
                        "let mut r = [r0, r1, r2, r3]; affine_set(g, &mut r, {}); [r0, r1, r2, r3] = r;",
                        n == 0x0E
                    ),
                    0x11 | 0x12 => format!(
                        "let mut r = [r0, r1, r2, r3]; lz77(g, r13, &mut r, {}, {at:#010x}, {thumb})?; [r0, r1, r2, r3] = r;",
                        n == 0x12
                    ),
                    0x13 => "let mut r = [r0, r1, r2, r3]; huff(g, &mut r); [r0, r1, r2, r3] = r;"
                        .to_string(),
                    0x14 | 0x15 => format!(
                        "let mut r = [r0, r1, r2, r3]; rl(g, &mut r, {}); [r0, r1, r2, r3] = r;",
                        n == 0x15
                    ),
                    0x19 => "sound_bias(g, r0);".to_string(),
                    0x1F => "r0 = hw::bios::midi_key2freq(ld32(g, r0.wrapping_add(4) & !3), r1, r2);"
                        .to_string(),
                    // No link cable: no client answers (the play build's).
                    0x25 => "r0 = 1;".to_string(),
                    // `SoundDriverVSyncOff`: the play build's BIOS has no
                    // sound driver, so does nothing.
                    0x28 => String::new(),
                    _ => {
                        debug_assert!(!BIOS.contains(&n));
                        self.hole(at, HoleKind::Bios, format!("BIOS call {n:#04x}, which the library doesn't have"));
                        return s;
                    }
                };
                // The BIOS region then reads the opcode after the call's
                // return, as the play build's (`swi_done`). After a halt too:
                // the IRQ that wakes it returns into the BIOS's Halt, which
                // then returns from the call (the play build finishes its
                // pending call there; mGBA agrees, agb/native-bios-region's
                // slot 10).
                let c = self.call_then(format!("{call} swi_done(g);"), next, at);
                writeln!(s, "{ind}{c}").unwrap();
            }
            // A compiler's trap: the game stops there, as `call_fn` does
            // on a call to no function.
            // An instruction the code patches holding bytes no run saw
            // ([`crate::patches`]): the game stops there.
            Plan::Undefined { trap: true } if self.ctx.patched.contains_key(&at) => writeln!(
                s,
                "{ind}panic!(\"{at:#010x}: the code patched this instruction to bytes the lift has no version of\");"
            )
            .unwrap(),
            Plan::Undefined { trap: true } => {
                self.soft.traps.push(at);
                writeln!(
                    s,
                    "{ind}panic!(\"{at:#010x}: a compiler's trap (undefined instruction), which stops the game\");"
                )
                .unwrap()
            }
            Plan::Undefined { trap: false } => {
                self.hole(at, HoleKind::Undefined, "an undefined instruction")
            }
        }
        s
    }
}

/// The deepest a structured function's printed Rust may nest
/// ([`plan::Depth::indent`]); a deeper one stays a `loop { match b }`.
/// Deeper than the mod view's ([`crate::lower::MAX_INDENT`], whose tokens
/// go through `syn`): rustc parses this text itself (agb's `core::fmt`
/// code nests 93 deep).
const MAX_INDENT: usize = 256;

/// Mark the nodes of `seq`'s regions in `in_region`, by label.
fn mark_regions(seq: &[plan::Node], in_region: &mut [bool]) {
    let edges = |es: &[plan::Edge], in_region: &mut [bool]| {
        for e in es {
            if let plan::How::Inline(s) = &e.how {
                mark_regions(s, in_region);
            }
        }
    };
    for n in seq {
        match n {
            plan::Node::Block { exits, .. } => {
                for o in exits {
                    edges(&o.edges, in_region);
                }
            }
            plan::Node::Loop { body, .. } | plan::Node::Labeled { body, .. } => {
                mark_regions(body, in_region)
            }
            plan::Node::Region { blocks, exits, .. } => {
                for b in blocks {
                    if let plan::Node::Block { node, .. } = b {
                        in_region[*node] = true;
                    }
                }
                edges(exits, in_region);
            }
        }
    }
}

/// The report's line on the names files' types (unit
/// `native/mirror-katam-names`): of the constant accesses into EWRAM or
/// IWRAM (`ram`: their offsets in `Game::ram` and widths), those in a
/// typed global, those exactly one of its scalars (an element or field,
/// [`crate::types::Types::walk`]), and those of these inside a struct or
/// union field (`gKirbys[1].base.x`). Counted only: the printer still
/// prints them as `Ram`'s fields ([`globals`]).
fn typed_fields(t: &crate::types::Types, ram: &[(u32, u32)]) -> String {
    let (mut all, mut typed, mut whole, mut field) = (0, 0, 0, 0);
    for &(o, w) in ram {
        let a = globals::guest(o);
        all += 1;
        let Some((k, ty)) = t.global_at(a) else {
            continue;
        };
        typed += 1;
        let Some((p, _)) = t.walk(ty, a - k, w, None) else {
            continue;
        };
        whole += 1;
        if p.iter().any(|s| matches!(s, crate::types::Step::Field(_))) {
            field += 1;
        }
    }
    format!(
        "types (gbaa-lift --names): of {all} constant RAM accesses, {typed} in a typed global, \
         {whole} exactly one of its scalars, {field} a named struct field"
    )
}

/// How an access printed typed is counted: a constant address's field
/// (`Global`), a computed one's (`Object`), or a heap object's through
/// its `Ref<T>` (`Ref`).
fn typed_as(field: &Option<Place>, obj: &Option<Obj>, r: bool) -> Option<Where> {
    match (field, obj, r) {
        (Some(_), _, _) => Some(Where::Global),
        (None, Some(_), _) => Some(Where::Object),
        (None, None, true) => Some(Where::Ref),
        (None, None, false) => None,
    }
}

/// An access printed as a heap object's field (native/ref-heap): the
/// field, and the pointer it goes through if not its address: a value
/// the address adds a constant to.
#[derive(Clone, Copy)]
struct HeapRef {
    /// Not the heap's: a field of a type the names files give
    /// ([`fields`]), printed over the same `ld*`/`st*` (`f.ty` unused).
    named: bool,
    f: heap::Field,
    base: Option<(ValueId, u32)>,
    /// A named access's index, the base then the typed pointer it is
    /// added to scaled ([`fields::Indexed`]; native/lift-index-names).
    idx: Option<fields::Leaf>,
    /// Its second index, into an array in the first's element
    /// ([`fields::Indexed::j`]; readable/index-fold).
    idx2: Option<fields::Leaf>,
    /// A named access's bitfield, by its bits ([`bitfields`]).
    bits: Option<(u32, u32)>,
    /// A named store printed as `g.set_bits(..)` with its load.
    fold: Option<bitfields::Fold>,
    /// A named access holding bitfields that names none of them: through
    /// the accessor of all the fields it holds
    /// ([`fields::joined_pointer`]).
    joined: bool,
}

fn bytes(w: Width) -> u32 {
    match w {
        Width::Byte => 1,
        Width::Half => 2,
        Width::Word => 4,
    }
}

/// A load or store whose address is a constant in RAM: its offset in
/// `Game::ram` (aligned as the access aligns it) and width in bytes.
fn const_access(insts: &[Inst], op: &Op) -> Option<(u32, u32)> {
    let (Op::Load { width, addr } | Op::Store { width, addr, .. }) = *op else {
        return None;
    };
    let w = bytes(width);
    Some((globals::ram_at(konst(insts, addr)? & !(w - 1))?, w))
}

/// How the value sets know the address of the load or store `insts[i]`,
/// by the instruction at `at` (`analysis::vsa::func::Access`): its own
/// transfer's, where the instruction makes several (an `ldm`'s or `stm`'s
/// words, `Recovery::transfers`) and the block still has each of them,
/// else the whole instruction's, which an `ldm`'s words share
/// (readable/word-load-byte-fields: a struct copy's `stm` stores each
/// word at one address, not anywhere in the struct).
fn access_of(ctx: &Ctx, insts: &[Inst], i: usize, at: u32) -> Option<analysis::vsa::func::Access> {
    let whole = ctx.disc.rec.accesses.get(&at).copied();
    let Some(each) = ctx.disc.rec.transfers.get(&at).filter(|e| !e.is_empty()) else {
        return whole;
    };
    let start = insts[..=i]
        .iter()
        .rposition(|x| x.op == Op::Insn(at))
        .map_or(0, |s| s + 1);
    let end = insts[start..]
        .iter()
        .position(|x| matches!(x.op, Op::Insn(_)))
        .map_or(insts.len(), |e| start + e);
    let mem: Vec<usize> = (start..end)
        .filter(|&j| matches!(insts[j].op, Op::Load { .. } | Op::Store { .. }))
        .collect();
    match mem.iter().position(|&j| j == i) {
        Some(k) if mem.len() == each.len() => Some(each[k]),
        _ => whole,
    }
}

/// A load or store whose address isn't a constant in its block but which
/// the value sets bound to RAM ([`access_of`] `insts[i]`, by the
/// instruction at `at`): the offsets in `Game::ram` of its lowest and
/// highest address (aligned as the access aligns them, in one mirror) and
/// its width in bytes.
fn computed_ram(ctx: &Ctx, insts: &[Inst], i: usize, at: u32) -> Option<(u32, u32, u32)> {
    let (Op::Load { width, addr } | Op::Store { width, addr, .. }) = insts[i].op else {
        return None;
    };
    if konst(insts, addr).is_some() {
        return None;
    }
    let x = access_of(ctx, insts, i, at)?;
    let (lo, hi) = x.hull.filter(|_| !x.sp && !x.top)?;
    if metrics::region_of(lo, hi) != Some(0) {
        return None;
    }
    let w = bytes(width);
    let (lo, hi) = (lo & !(w - 1), hi & !(w - 1));
    let (o_lo, o_hi) = (globals::ram_at(lo)?, globals::ram_at(hi)?);
    (o_hi >= o_lo && o_hi - o_lo == hi - lo).then_some((o_lo, o_hi, w))
}

/// A load whose address isn't a constant in its block but which the value
/// sets bound to ROM, by the instruction at `at`: its lowest and highest
/// address (aligned as the load aligns them) and its width in bytes
/// ([`rom_data`], native/rom-data-statics).
fn computed_rom(ctx: &Ctx, insts: &[Inst], op: &Op, at: u32) -> Option<(u32, u32, u32)> {
    let Op::Load { width, addr } = *op else {
        return None;
    };
    if konst(insts, addr).is_some() {
        return None;
    }
    let x = ctx.disc.rec.accesses.get(&at)?;
    let (lo, hi) = x.hull.filter(|_| !x.sp && !x.top)?;
    if metrics::region_of(lo, hi) != Some(2) {
        return None;
    }
    let w = bytes(width);
    Some((lo & !(w - 1), hi & !(w - 1), w))
}

/// The values of a block's address arithmetic (constants and the ops
/// [`konst`] folds) that nothing uses but the accesses `typed` prints as
/// fields, which don't print their address; and the loads from constant
/// ROM addresses nothing uses (a literal pool's, whose word the IR has as
/// a `Pool` constant), with their addresses.
fn dead_addresses(insts: &[Inst], typed: &[Option<Place>]) -> Vec<bool> {
    let mut uses = vec![0u32; insts.len()];
    for (i, inst) in insts.iter().enumerate() {
        let skip = match inst.op {
            Op::Load { addr, .. } | Op::Store { addr, .. } if typed[i].is_some() => Some(addr),
            _ => None,
        };
        let mut ops = inst.op.operands();
        if let Some(a) = skip {
            let k = ops
                .iter()
                .position(|&o| o == a)
                .expect("the access's address");
            ops.remove(k);
        }
        for o in ops.into_iter().chain(inst.guard) {
            uses[o.index()] += 1;
        }
    }
    let mut dead = vec![false; insts.len()];
    for i in (0..insts.len()).rev() {
        let folds = matches!(
            insts[i].op,
            Op::Const(_) | Op::Pool(_) | Op::Bin(..) | Op::Not(_)
        ) && konst(insts, ValueId(i as u32)).is_some();
        // A literal pool's load whose word the IR has as a `Pool` constant:
        // ROM reads change nothing.
        let pool = match insts[i].op {
            Op::Load { addr, .. } => konst(insts, addr).is_some_and(|a| metrics::region(a) == 2),
            _ => false,
        };
        if (folds && insts[i].guard.is_none() || pool) && uses[i] == 0 {
            dead[i] = true;
            for o in insts[i].op.operands() {
                uses[o.index()] -= 1;
            }
        }
    }
    dead
}

/// The callee-set run ([`fnref`]) over one code context, the ROM's,
/// without a lift: the flow, and each indirect call's complete callee set
/// ([`complete_sets`]), for [`crate::saves::summarize_sets`]. `sums` are
/// the summaries the frames need ([`frame::of_code`]); `gbaa-recompile
/// --summaries` runs it on Emerald. The lift runs it over every context
/// with the stand-ins' code, so its sets can differ. `allocs`: the
/// program's allocators ([`Holes::allocators`], which this run has no
/// holes file to read from).
pub fn callee_sets(
    rom: &[u8],
    disc: &Discovery,
    ctx: &Ctx,
    funcs: &[Func],
    sums: &Summaries,
    allocs: &BTreeSet<u32>,
) -> (fnref::Flow, Sets) {
    let none = BTreeSet::new();
    let frames = frame::of_code(ctx, funcs, sums, &none, &frame::Vars::new());
    let all: BTreeSet<u32> = funcs.iter().map(|f| f.entry).collect();
    let overlays = discovery::overlays(rom, disc);
    let ins = [FlowIn {
        ctx,
        src: 0x0800_0000,
        funcs,
        frames: &frames,
        sums,
    }];
    let (ins, pools, _) = fn_ins(&ins, &all, &none, &none);
    let known = fnref::Program {
        allocs,
        named: &BTreeMap::new(),
        records: &BTreeMap::new(),
    };
    let (flow, _) = fn_flow(rom, disc, &overlays, &ins, &pools, &all, known);
    let sets = complete_sets(&flow);
    (flow, sets)
}

/// Each indirect call's complete callee set, from the flow: the calls (not
/// the jumps by value) whose target can hold no other function. A flow
/// that didn't settle (a step cap, the rounds run out) may be missing
/// callees, so it gives no sets, as it proves no words.
fn complete_sets(flow: &fnref::Flow) -> Sets {
    if flow.unsettled {
        return Sets::new();
    }
    flow.sites
        .iter()
        .filter(|(_, s)| s.complete && !s.tail)
        .map(|(&a, s)| (a, s.callees.clone()))
        .collect()
}

/// A call of `k`, which takes the registers of `m` (bit `n - 4` for rN,
/// of r4-r11) from its callers, and r12 with `ip` ([`Summary::ip`]): its
/// extended entry with r0-r3 and those of the caller's, the rest as
/// `Regs::call` gives them (without `?`).
fn taking(k: u32, m: u8, ip: bool) -> String {
    let hi: Vec<String> = (4..12)
        .map(|r| {
            if m & 1 << (r - 4) != 0 {
                format!("r{r}")
            } else {
                "0".into()
            }
        })
        .collect();
    format!(
        "x_{k:08x}(g, Regs {{ r: [r0, r1, r2, r3, {}, {}, r13, RET], f: [false; 4] }})",
        hi.join(", "),
        if ip { "r12" } else { "0" }
    )
}

/// A `call_fn` call to key `k` passing the registers of `pass` (0 for the
/// rest) and taking back those of `back` (bits for r0-r3).
fn call_fn_text(k: &str, pass: u8, back: u8) -> String {
    let a: Vec<String> = (0..4)
        .map(|r| {
            if pass & 1 << r != 0 {
                format!("r{r}")
            } else {
                "0".into()
            }
        })
        .collect();
    let call = format!("call_fn(g, {k}, r13, [{}])?", a.join(", "));
    if back == 0xf {
        return format!("[r0, r1, r2, r3] = {call};");
    }
    if back == 0 {
        return format!("{{ {call}; }}");
    }
    let set: Vec<String> = shape::regs(back)
        .map(|r| format!(" r{r} = o[{r}];"))
        .collect();
    format!("{{ let o = {call};{} }}", set.concat())
}

/// [`call_fn_args`] for one callee set: what the call passes and takes
/// back, given each callee's shape (`None`: four registers).
fn site_args(cs: &BTreeSet<u32>, shape: impl Fn(u32) -> Option<Shape>) -> (u8, u8) {
    let (mut reads, mut back, mut kept) = (0u8, 0u8, 0u8);
    for &c in cs {
        let (p, r) = shape(c).map_or((0xf, 0xf), |sh| (sh.params, sh.results));
        reads |= p;
        back |= r;
        kept |= !r & 0xf;
    }
    (reads | (back & kept), back)
}

struct Args {
    by_site: BTreeMap<u32, (u8, u8)>,
    /// The callees of each call's set that return one of r4-r11 as it
    /// came ([`Summary::echoes`]): it calls them with that register.
    echoes: BTreeMap<u32, Vec<u32>>,
    /// The sites whose callees' summaries (holes or not) read all four
    /// between them, and those with a four-register callee.
    union_four: usize,
    four_reg_callee: usize,
}

/// What each indirect call with a complete callee set passes `call_fn`
/// and takes back from it (bits for r0-r3), by its address. A shaped
/// callee's adapter reads its parameters and gives back its results and
/// the rest as they went in; a four-register one (a summary hole, a
/// stand-in) reads and gives back all four. So the call takes back what
/// any callee may change, and passes what any reads, and what one may
/// change while another leaves it as it came (that one gives back what
/// was passed).
fn call_fn_args(sets: &Sets, codes: &[Code], shaped: &BTreeMap<u32, Shape>) -> Args {
    let sums: BTreeMap<u32, &Summary> = codes
        .iter()
        .flat_map(|c| c.sums.by_entry.iter().map(|(&k, s)| (k, s)))
        .collect();
    let mut a = Args {
        by_site: BTreeMap::new(),
        echoes: BTreeMap::new(),
        union_four: 0,
        four_reg_callee: 0,
    };
    for (&at, cs) in sets {
        let echo: Vec<u32> = cs
            .iter()
            .copied()
            .filter(|c| sums.get(c).is_some_and(|s| !s.echoes.is_empty()))
            .collect();
        if !echo.is_empty() {
            a.echoes.insert(at, echo);
        }
        let raw = cs
            .iter()
            .fold(0, |m, c| m | sums.get(c).map_or(0xf, |s| s.params));
        a.union_four += usize::from(raw == 0xf);
        a.four_reg_callee += usize::from(cs.iter().any(|c| !shaped.contains_key(c)));
        a.by_site
            .insert(at, site_args(cs, |c| shaped.get(&c).copied()));
    }
    a
}

/// The report's table of why functions keep four registers without a
/// prototype (native/lift-signature-holes; `shapes` the summaries' alone):
/// each summary hole's kind (its
/// text with addresses and registers left out), by the functions that
/// have one of that kind, and those whose parameters rest on a callee's
/// hole or that a stand-in replaces.
fn hole_causes(codes: &[Code], shapes: &Shapes, holes: &Holes) -> String {
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut holey = 0;
    for c in codes {
        for f in &c.funcs {
            if holes.standins.contains_key(&f.entry) {
                continue;
            }
            let Some(s) = c.sums.get(f.entry) else {
                continue;
            };
            if s.holes.is_empty() {
                continue;
            }
            holey += 1;
            let mine: BTreeSet<String> = s.holes.iter().map(|h| hole_kind(h)).collect();
            for k in mine {
                *kinds.entry(k).or_default() += 1;
            }
        }
    }
    let mut t = format!(
        "summary holes by kind (a function counted once per kind it has): {holey} functions with one, {} whose parameters rest on a callee's, {} stand-ins\n",
        shapes.callee_hole.len(),
        holes.standins.len()
    );
    let mut v: Vec<(&String, &usize)> = kinds.iter().collect();
    v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (k, n) in v {
        writeln!(t, "  {n:>6}  {k}").unwrap();
    }
    t
}

/// A summary hole's text with addresses, register numbers and the
/// counts after them left out: its kind.
fn hole_kind(h: &str) -> String {
    let mut out = String::new();
    let mut it = h.chars().peekable();
    while let Some(ch) = it.next() {
        if ch == '0' && it.peek() == Some(&'x') {
            it.next();
            while it.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                it.next();
            }
            out.push('…');
        } else if ch == 'r' && it.peek().is_some_and(|c| c.is_ascii_digit()) {
            while it.peek().is_some_and(|c| c.is_ascii_digit()) {
                it.next();
            }
            out.push_str("rN");
        } else if ch.is_ascii_digit() {
            while it.peek().is_some_and(|c| c.is_ascii_digit()) {
                it.next();
            }
            out.push('N');
        } else {
            out.push(ch);
        }
    }
    // Lists of registers or functions after a colon: one kind.
    match out.find(": rN") {
        Some(i) => out[..i + 4].to_string(),
        None => out,
    }
}

/// Where the exit `x` of a block, its exit inst `op`, may go on
/// ([`FnPrinter::jumps`]): a jump's targets, a call's return site.
fn exit_targets(ctx: &Ctx, holes: &Holes, op: &Op, x: &ExitInfo) -> Vec<u32> {
    match x.plan {
        Plan::Static(k) | Plan::Rekey(k) => vec![k],
        Plan::Call { ret, .. } | Plan::CallVia { ret, .. } => vec![ret],
        Plan::Dynamic { ret: Some(r), .. } => vec![r],
        Plan::Dynamic { ret: None, .. } if matches!(op, Op::Exit(Exit::ExceptionReturn(_))) => {
            vec![]
        }
        Plan::Dynamic {
            ret: None, target, ..
        } => dyn_targets(ctx, holes, x.at, x.thumb, target)
            .unwrap_or_else(|_| target.into_iter().collect()),
        Plan::Swi { next } => vec![next],
        Plan::Undefined { .. } | Plan::Unwind => vec![],
    }
}

/// Every edge between `f`'s blocks its exits print ([`exit_targets`]), with
/// how it leaves the registers ([`narrow::starts`], [`aligned::starts`]):
/// after a direct call, less the r4-r11 its callee may give back changed
/// (`sums`, `f`'s context's: all of them for a callee it has no summary of).
fn block_edges(ctx: &Ctx, holes: &Holes, sums: &Summaries, f: &Func) -> Vec<aligned::Edge> {
    use narrow::After;
    let mut edges = Vec::new();
    for (&k, gb) in &f.blocks {
        for x in exits(ctx, gb) {
            let after = match x.plan {
                Plan::Static(_) | Plan::Rekey(_) | Plan::Dynamic { ret: None, .. } => After::Jump,
                Plan::Call { .. } | Plan::CallVia { .. } | Plan::Dynamic { ret: Some(_), .. } => {
                    After::KeptCall
                }
                // A BIOS call keeps r4-r11 and sp as a call does (for the
                // constants' flow, nothing known after it).
                Plan::Swi { .. } => After::KeptCall,
                Plan::Undefined { .. } | Plan::Unwind => After::Unknown,
            };
            let clear = match x.plan {
                Plan::Call { target, .. } if holes.standins.contains_key(&target) => 0,
                Plan::Call { target, .. } => sums.get(target).map_or(0xff, |s| s.gives) as u16,
                _ => 0,
            } << 4;
            for to in exit_targets(ctx, holes, &gb.block.insts[x.index].op, &x) {
                if f.blocks.contains_key(&to) {
                    edges.push(aligned::Edge {
                        from: k,
                        exit: x.index,
                        to,
                        after,
                        clear,
                        bios: matches!(x.plan, Plan::Swi { .. }),
                    });
                }
            }
        }
    }
    edges
}

/// The blocks of `f` an unwind lands in ([`longjmp`]): a save's return
/// sites in its caller, a restore's targets. Registers no edge brings
/// reach them, so they start with no alignment known.
fn unwind_lands(jumps: &longjmp::Jumps, f: &Func) -> BTreeSet<u32> {
    let mut out: BTreeSet<u32> = jumps.catches.get(&f.entry).cloned().unwrap_or_default();
    out.extend(
        jumps
            .resumes
            .values()
            .flatten()
            .filter(|k| f.blocks.contains_key(k)),
    );
    out
}

/// Each function's registers' known-zero bits at its entry, from its
/// callers' (native/lift-aligned-params): where every way into it is a
/// direct call in its own code context from a lifted function, what all
/// those calls agree on, as each caller knows its registers there
/// ([`aligned::starts`] from its own entry's). None for a function a
/// pointer may reach (`reach`, `FNS`'s), one another function jumps,
/// falls or returns into, one an unwind lands in, one a stand-in's text
/// names or replaces, one a stand-in's or a mod's cut's guest code
/// calls, or one another context calls. A fixed point from
/// all bits known 0, as the facts only fall; `--plant-aligned=KEY`'s
/// function is passed r0-r3 word-aligned whatever its callers pass.
fn aligned_entries(
    codes: &[Code],
    holes: &Holes,
    reach: &BTreeSet<u32>,
    jumps: &longjmp::Jumps,
) -> BTreeMap<u32, aligned::Regs> {
    struct Fn_<'a> {
        ctx: usize,
        f: &'a Func,
        edges: Vec<aligned::Edge>,
        known: BTreeMap<u32, Vec<Option<u32>>>,
        lands: BTreeSet<u32>,
        /// Its direct calls: block, exit inst, callee.
        calls: Vec<(u32, usize, u32)>,
    }
    let mut fns: Vec<Fn_> = Vec::new();
    let mut ctx_of: BTreeMap<u32, usize> = BTreeMap::new();
    // Entered other than by a direct call of its own context's.
    let mut barred: BTreeSet<u32> = reach.clone();
    for (code, _) in holes.standins.values() {
        for c in codes {
            for f in &c.funcs {
                let k = f.entry;
                if code.contains(&format!("{k:08x}")) {
                    barred.insert(k);
                }
            }
        }
    }
    for (ci, c) in codes.iter().enumerate() {
        for f in &c.funcs {
            ctx_of.insert(f.entry, ci);
            // A stand-in's or a mod's cut's code isn't this guest code:
            // what it passes its callees is unknown.
            if holes.standins.contains_key(&f.entry) || holes.cuts.contains_key(&f.entry) {
                barred.insert(f.entry);
                for gb in f.blocks.values() {
                    for x in exits(&c.ctx, gb) {
                        if let Plan::Call { target, .. } = x.plan {
                            barred.insert(target);
                        }
                    }
                }
                continue;
            }
            let edges = block_edges(&c.ctx, holes, &c.sums, f);
            let nstarts = narrow::starts(
                f.entry,
                &edges
                    .iter()
                    .map(|e| narrow::Edge {
                        from: e.from,
                        exit: e.exit,
                        to: e.to,
                        after: if e.bios {
                            narrow::After::Unknown
                        } else {
                            e.after
                        },
                    })
                    .collect::<Vec<_>>(),
                |k| &f.blocks[&k].block.insts,
            );
            let none = BTreeMap::new();
            let known = f
                .blocks
                .iter()
                .map(|(&k, b)| {
                    (
                        k,
                        narrow::values(&b.block.insts, nstarts.get(&k).unwrap_or(&none)),
                    )
                })
                .collect();
            let mut calls = Vec::new();
            for (&k, gb) in &f.blocks {
                for x in exits(&c.ctx, gb) {
                    if let Plan::Call { target, .. } = x.plan {
                        calls.push((k, x.index, target));
                    }
                    for t in exit_targets(&c.ctx, holes, &gb.block.insts[x.index].op, &x) {
                        if !f.blocks.contains_key(&t) {
                            barred.insert(t);
                        }
                    }
                }
            }
            let lands = unwind_lands(jumps, f);
            fns.push(Fn_ {
                ctx: ci,
                f,
                edges,
                known,
                lands,
                calls,
            });
        }
    }
    for t in jumps
        .resumes
        .values()
        .chain(jumps.catches.values())
        .flatten()
    {
        barred.insert(*t);
    }
    // A callee another context calls.
    for fun in &fns {
        for &(_, _, t) in &fun.calls {
            if ctx_of.get(&t) != Some(&fun.ctx) {
                barred.insert(t);
            }
        }
    }
    let callees: BTreeSet<u32> = fns
        .iter()
        .flat_map(|f| f.calls.iter().map(|c| c.2))
        .collect();
    let mut top = [u32::MAX; 16];
    top[14] = 0;
    top[15] = 0;
    let mut entry: BTreeMap<u32, aligned::Regs> = callees
        .iter()
        .filter(|&&t| !barred.contains(&t) && ctx_of.contains_key(&t))
        .map(|&t| (t, top))
        .collect();
    let planted = |k: u32, r: aligned::Regs| match holes.plant_aligned {
        Some(p) if p == k => {
            let mut r = r;
            for z in &mut r[..4] {
                *z |= 3;
            }
            r
        }
        _ => r,
    };
    let index: BTreeMap<u32, usize> = fns
        .iter()
        .enumerate()
        .map(|(i, f)| (f.f.entry, i))
        .collect();
    // Each eligible callee's call sites' facts: caller, block, exit inst.
    let mut sites: BTreeMap<u32, BTreeMap<(usize, u32, usize), aligned::Regs>> = BTreeMap::new();
    let mut work: std::collections::VecDeque<usize> = (0..fns.len()).collect();
    let mut queued = vec![true; fns.len()];
    while let Some(i) = work.pop_front() {
        queued[i] = false;
        let fun = &fns[i];
        let at = planted(
            fun.f.entry,
            entry.get(&fun.f.entry).copied().unwrap_or(aligned::NONE),
        );
        let block = |k: u32| (&fun.f.blocks[&k].block.insts[..], &fun.known[&k][..]);
        let starts = aligned::starts(fun.f.entry, at, &fun.edges, &fun.lands, block);
        let mut changed = BTreeSet::new();
        for &(b, x, t) in &fun.calls {
            if !entry.contains_key(&t) {
                continue;
            }
            let (insts, known) = block(b);
            let r = aligned::regs_at(insts, known, starts.get(&b).unwrap_or(&aligned::NONE), x);
            let slot = sites.entry(t).or_default();
            if slot.insert((i, b, x), r) != Some(r) {
                changed.insert(t);
            }
        }
        for t in changed {
            let mut m = top;
            for r in sites[&t].values() {
                for (a, b) in m.iter_mut().zip(r) {
                    *a &= b;
                }
            }
            if entry.get(&t) != Some(&m) {
                entry.insert(t, m);
                if let Some(&j) = index.get(&t)
                    && !queued[j]
                {
                    queued[j] = true;
                    work.push_back(j);
                }
            }
        }
    }
    if let Some(p) = holes.plant_aligned {
        let r = planted(p, entry.get(&p).copied().unwrap_or(aligned::NONE));
        entry.insert(p, r);
    }
    entry.retain(|_, r| *r != aligned::NONE);
    entry
}

/// The summaries' shapes against the prototypes, where both speak: what
/// a game with no prototypes gets (native/lift-signature-holes).
fn proto_agreement(alone: &BTreeMap<u32, Shape>, holes: &Holes) -> String {
    let (mut none, mut same, mut fewer, mut more, mut results) = (0, 0, 0, 0, 0);
    for (k, &(params, res)) in &holes.protos {
        let Some(sh) = alone.get(k) else {
            none += 1;
            continue;
        };
        if sh.params == params && sh.results == res {
            same += 1;
            continue;
        }
        if sh.params & !params != 0 {
            more += 1;
        } else if sh.params != params {
            fewer += 1;
        }
        if sh.results != res {
            results += 1;
        }
    }
    format!(
        "the summaries' shapes against the prototypes ({} with one): {none} no shape (a hole, a callee's, a stand-in); {same} the same; {fewer} fewer parameters (one the function never reads), {more} more; {results} other results (a register callers read or that is kept, against the prototype's value)\n",
        holes.protos.len()
    )
}

/// Every function's shape ([`shape::shapes`]), over all code contexts.
fn shapes_of(
    codes: &[Code],
    all: &BTreeSet<u32>,
    holes: &Holes,
    reach: &BTreeSet<u32>,
    jumps: &longjmp::Jumps,
) -> Shapes {
    let mut nodes = BTreeMap::new();
    for (i, c) in codes.iter().enumerate() {
        let edges = |f: &Func| {
            let mut e = shape::edges(&c.ctx, f, all, |at, thumb, target| {
                dyn_targets(&c.ctx, holes, at, thumb, target).unwrap_or_default()
            });
            // A jump after a context restore in its block goes back into
            // the save's caller by unwinding (`longjmp`), which takes all
            // four from it: no function's return.
            e.by_value.retain(|at| {
                !f.blocks.values().any(|b| {
                    b.insns.iter().any(|(a, _)| a == at)
                        && b.insns.iter().any(|(a, _)| jumps.restores.contains_key(a))
                })
            });
            // A stand-in that only forwards to a lifted function is a
            // jump into it: its guest code never runs.
            if let Some(k) = holes
                .standins
                .get(&f.entry)
                .and_then(|(code, _)| shape::forwarded_to(code))
                .filter(|k| all.contains(k))
            {
                e = shape::Edges {
                    jumps: [k].into(),
                    ..shape::Edges::default()
                };
            }
            e
        };
        let proto = |k: u32| {
            let &(params, results) = holes.protos.get(&k)?;
            Some(match holes.plant_proto == Some(k) {
                true => (Shape { params, results: 0 }, true),
                false => (Shape { params, results }, holes.plant_protos.contains(&k)),
            })
        };
        nodes.extend(shape::nodes_of(
            i,
            &c.funcs,
            &c.sums,
            edges,
            |k| holes.standins.contains_key(&k),
            // A checked function with no stand-in of the holes file's is
            // replaced by its lift or a mod's cut (`synthetic`'s empty code).
            |k| {
                holes.fn_check.contains_key(&k)
                    && holes
                        .standins
                        .get(&k)
                        .is_some_and(|(code, _)| code.is_empty())
            },
            |k| reach.contains(&k),
            proto,
            &holes.proto_forms,
        ));
    }
    // A stand-in in its prototype's shape (native/lift-proto-overrides);
    // a checked one keeps the check's four-register wrapper.
    for (k, n) in nodes.iter_mut() {
        n.standin_shaped =
            n.standin && holes.standin_protos.contains(k) && !holes.fn_check.contains_key(k);
    }
    shape::shapes(&nodes)
}

/// The known targets of a jump by value at `at` (not a call): its own
/// (`target`), a resolved table's cases, the constant RAM address of a
/// jump into a copy's code ([`JumpRes::Ram`]: a function of an overlay,
/// or a hole where the jump goes), the holes file's for one Recovery
/// didn't resolve or took for a tail call through a pointer. `Err` with
/// the jump's address where it's unresolved and the holes file gives none.
fn dyn_targets(
    ctx: &Ctx,
    holes: &Holes,
    at: u32,
    thumb: bool,
    target: Option<u32>,
) -> Result<Vec<u32>, u32> {
    let jumps = &ctx.disc.rec.jumps;
    let mut targets: Vec<u32> = target.into_iter().collect();
    let jump_at = [at, at.wrapping_sub(2)]
        .into_iter()
        .find(|a| jumps.contains_key(a));
    match jump_at.map(|a| (a, &jumps[&a])) {
        Some((_, JumpRes::Resolved(_))) => {
            targets.extend(ctx.table_targets(at, thumb).unwrap_or_default());
        }
        Some((a, JumpRes::Ram(t))) => match holes.jumps.get(&a) {
            Some((ts, _)) => targets.extend(ts),
            None => targets.push(*t),
        },
        Some((a, JumpRes::Unresolved | JumpRes::Rejected(_))) => match holes.jumps.get(&a) {
            Some((ts, _)) => targets.extend(ts),
            None => return Err(a),
        },
        // Not recorded (a tail call through a pointer, `bx` with sp and
        // lr as they came): the holes file's targets, if it gives any.
        None => {
            if let Some((ts, _)) = [at, at.wrapping_sub(2)]
                .iter()
                .find_map(|a| holes.jumps.get(a))
            {
                targets.extend(ts);
            }
        }
    }
    targets.sort_unstable();
    targets.dedup();
    Ok(targets)
}

/// The callees of a call by value whose target is a word loaded from the
/// cartridge ROM at addresses Recovery bounds (`rom`, the ROM's bytes from
/// 0x08000000): each word there, if every one is a function's key in
/// `all`. The IRQ dispatcher's `ldr r0, [r1]` from its handler table, r1
/// the table plus 4 times the flag's index (native/lift-frame-exact-irq-reach).
fn rom_table_callees(
    ctx: &Ctx,
    insts: &[Inst],
    x: &ExitInfo,
    rom: &[u8],
    all: &BTreeSet<u32>,
) -> Option<Vec<u32>> {
    let Op::Exit(Exit::Jump(t) | Exit::JumpExchange(t)) = insts.get(x.index)?.op else {
        return None;
    };
    // An `ldr`'s rotate by its address's low bits: none, the addresses
    // below all word-aligned.
    let t = match insts[t.index()].op {
        Op::Shift {
            kind: ShiftType::Ror,
            v,
            ..
        } => v,
        _ => t,
    };
    let Op::Load {
        width: Width::Word, ..
    } = insts[t.index()].op
    else {
        return None;
    };
    let at = insts[..t.index()].iter().rev().find_map(|i| match i.op {
        Op::Insn(a) => Some(a),
        _ => None,
    })?;
    let acc = ctx.disc.rec.accesses.get(&at)?;
    if acc.sp || acc.top {
        return None;
    }
    let (lo, hi) = acc.hull?;
    let step = if lo == hi { 4 } else { acc.stride };
    if step == 0 || step % 4 != 0 || lo % 4 != 0 || lo < 0x0800_0000 || hi - lo > 0x400 {
        return None;
    }
    let mut out = Vec::new();
    let mut a = lo;
    while a <= hi {
        let o = (a - 0x0800_0000) as usize;
        let w = u32::from_le_bytes(rom.get(o..o + 4)?.try_into().ok()?);
        if !all.contains(&w) {
            return None;
        }
        out.push(w);
        a += step;
    }
    out.sort_unstable();
    out.dedup();
    Some(out)
}

/// The register number [`FnPrinter::slot_family`] marks a frame slot's
/// way in by, in the `seen` set of (block, register) ways.
const SLOT_WAY: u8 = 0xff;

/// What the ways into a value say of the family of named values it
/// takes ([`FnPrinter::value_family`]).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Fam {
    /// Nothing yet: only ways round a loop back to where it was asked.
    Open,
    /// Only these constants yet, which a family holding them all takes in.
    Consts(BTreeSet<u32>),
    /// This family's, its names by value.
    One(BTreeMap<u32, String>),
    /// None, or two that differ.
    None,
}

impl Fam {
    /// Both ways' family.
    fn meet(self, o: Fam) -> Fam {
        match (self, o) {
            (Fam::Open, x) | (x, Fam::Open) => x,
            (Fam::Consts(mut a), Fam::Consts(b)) => {
                a.extend(b);
                Fam::Consts(a)
            }
            (Fam::Consts(c), Fam::One(vs)) | (Fam::One(vs), Fam::Consts(c))
                if c.iter().all(|k| vs.contains_key(k)) =>
            {
                Fam::One(vs)
            }
            (Fam::One(a), Fam::One(b)) if a == b => Fam::One(a),
            _ => Fam::None,
        }
    }
}

/// The family callee `k`'s result takes by the constant an argument
/// register holds at the call, the exit at inst `at` of `insts`
/// ([`crate::types::Types::values_of_keyed`]: `GetMonData2(mon,
/// MON_DATA_SPECIES)` gives a species): the register's last write before
/// it in the block, unguarded.
fn keyed_family<'t>(
    t: &'t crate::types::Types,
    k: u32,
    insts: &[Inst],
    at: usize,
) -> Option<&'t BTreeMap<u32, String>> {
    let mut found = None;
    for r in t.keyed_regs(k) {
        let w = insts[..at.min(insts.len())]
            .iter()
            .rposition(|i| matches!(i.op, Op::SetReg(w, _) if w.index() == r));
        let Some(Inst {
            op: Op::SetReg(_, v),
            guard: None,
            ..
        }) = w.map(|w| &insts[w])
        else {
            continue;
        };
        let Some(c) = konst(insts, *v) else { continue };
        match (found, t.values_of_keyed(k, r, c)) {
            (_, None) => {}
            (None, Some(vs)) => found = Some(vs),
            (Some(a), Some(b)) if a == b => {}
            // Two registers key two families: none.
            (Some(_), Some(_)) => return None,
        }
    }
    found
}

/// Whether a family's names are flags: three or more, each a single bit
/// (or 0, none set), so a mask of its values is their `|`
/// (readable/constants-by-name).
fn is_flags(vs: &BTreeMap<u32, String>) -> bool {
    vs.keys().filter(|&&k| k != 0).count() >= 3 && vs.keys().all(|k| k.count_ones() <= 1)
}

/// Value `v` of `is` as a value less a constant (`sub r0, #1`: agbcc's
/// `adds` of its negation, with carry in): that value, and what was added.
fn index_less(is: &[Inst], v: ValueId) -> Option<(ValueId, u32)> {
    let op = |v: ValueId| is.get(v.index()).map(|i| i.op);
    let cst = |v: ValueId| match op(v)? {
        Op::Const(c) | Op::Pool(c) => Some(c),
        _ => None,
    };
    let bit = |v: ValueId| match op(v)? {
        Op::Bit(b) => Some(u32::from(b)),
        Op::Const(c @ (0 | 1)) => Some(c),
        _ => None,
    };
    match op(v)? {
        Op::Bin(BinOp::Sub, y, k) if let Some(k) = cst(k) => Some((y, k.wrapping_neg())),
        Op::Bin(BinOp::Add, y, k) if let Some(k) = cst(k) => Some((y, k)),
        Op::Adc { a: y, b: k, c } if let (Some(k), Some(c)) = (cst(k), bit(c)) => {
            Some((y, k.wrapping_add(c)))
        }
        _ => None,
    }
}

/// A jump table's cases ([`FnPrinter::table_cases`]): the value `x` it
/// switches on, and each case's value Recovery bounds it to with its
/// entry's target key. Its entry is loaded at `x`, or at `x` plus a
/// constant (`x - first case`), which the cases take back out.
struct TableCases {
    x: ValueId,
    keys: Vec<(u32, u32)>,
    /// Added to `x` where the match prints it: the first case, where the
    /// block before took it off ([`FnPrinter::index_less_before`]).
    plus: u32,
    /// That block, and the value before it took the first case off, whose
    /// family names the cases.
    from: Option<(u32, ValueId)>,
}

/// Whether the indirect jump at `at` goes only to the targets
/// [`dyn_targets`] gives: a table Recovery resolved (its index bounded by
/// the compare before it), so neither a return nor another function's
/// entry is among them. Its printed `match` has no `call_fn` arm, and no
/// register is live past it but its targets' (unit
/// `native/lift-register-locals`). A holes file's targets aren't proven:
/// those keep the fallback.
fn closed_jump(ctx: &Ctx, at: u32, thumb: bool) -> bool {
    let jumps = &ctx.disc.rec.jumps;
    [at, at.wrapping_sub(2)]
        .into_iter()
        .find_map(|a| jumps.get(&a))
        .is_some_and(|j| matches!(j, JumpRes::Resolved(j) if !j.targets.is_empty()))
        && ctx
            .table_targets(at, thumb)
            .is_some_and(|ts| !ts.is_empty())
}

/// The plain four-register entry of `k`, as `FNS` holds it: a shaped
/// function's adapter, or for one of `never` (it can't exit, so returns
/// its registers as they are: [`no_result`]) a closure taking them in
/// `Ok`.
fn plain(shapes: &BTreeMap<u32, Shape>, never: &BTreeSet<u32>, k: u32) -> String {
    if shapes.contains_key(&k) {
        format!("a_{k:08x}")
    } else if never.contains(&k) {
        format!("|g, sp, a| Ok(f_{k:08x}(g, sp, a))")
    } else {
        format!("f_{k:08x}")
    }
}

/// What a catch point's call of a context save stores, till its function
/// prints whole: the registers [`catch_form`] sets back.
const CTX_REGS: &str = "\u{5}";
/// And where [`catch_form`] sets them back.
const CTX_BACK: &str = "\u{6}";

/// A catch point's `match` form ([`longjmp`]), its `arms` printed: run in
/// the prelude's `catch_restore`, and a restore of the buffer its last
/// call of a save was given goes on at that call's return site
/// (`ctx_at`), r0-r3 as the restore returned them, its r4-r11 and sp as
/// they were at the call. [`fill_ctx_regs`] names those registers. Its
/// `return v` keeps the `Result` ([`cannot_exit`]), as the closure's type
/// says.
fn catch_form(arms: &str, ty: &str) -> String {
    format!(
        "    let mut b = 0usize;
    let (mut ctx_buf, mut ctx_at): (u32, usize) = (0, 0);
    let mut ctx_regs = {CTX_REGS};
    loop {{
        let thrown = match catch_restore(|| -> Result<{ty}, Exit> {{ loop {{
        match b {{
{arms}            _ => unreachable!(),
        }}
        }} }}) {{
            Ok(v) => return v,
            Err(t) => t,
        }};
        let got = restored(thrown, ctx_buf);
{CTX_BACK}        b = ctx_at;
    }}
}}

"
    )
}

/// A resume point's `match` form ([`longjmp`]), its `arms` printed: run
/// in the prelude's `catch_restore`, and an unwinding of a restore of a
/// saved block whose sp is this frame's (its sp at the call under way)
/// and whose key is one of `targets` goes on there (each with the code
/// that does: its label's, or the jump into its function), r0-r3 and the r4-r12 the
/// restorer wrote as it had them ([`fill_resume_regs`] names them). Any
/// other goes on up.
fn resume_form(arms: &str, ty: &str, targets: &[(u32, String)]) -> String {
    let keys: Vec<String> = targets.iter().map(|(k, _)| format!("{k:#010x}")).collect();
    let mut to = String::new();
    for (k, l) in targets {
        write!(to, "{k:#010x} => {l}, ").unwrap();
    }
    format!(
        "    let mut b = 0usize;
    loop {{
        let thrown = match catch_restore(|| -> Result<{ty}, Exit> {{ loop {{
        match b {{
{arms}            _ => unreachable!(),
        }}
        }} }}) {{
            Ok(v) => return v,
            Err(t) => t,
        }};
        let got = resumed(thrown, {RESUME_SP}, &[{}]);
{CTX_BACK}        match got.key {{ {to}_ => unreachable!() }}
    }}
}}

",
        keys.join(", ")
    )
}

/// Where [`resume_form`] passes its sp, till its function prints whole.
const RESUME_SP: &str = "\u{7}";

/// A resume point's text with its registers in ([`resume_form`]): r0-r3
/// and those of r4-r12 its body names, set from the restorer's, and its
/// sp, if it names one, the frame's to match.
fn fill_resume_regs(s: &str) -> String {
    let words = rust_words(s);
    let has = |r: usize| words.contains(format!("r{r}").as_str());
    let mut back = String::new();
    for r in (0..4).filter(|&r| has(r)) {
        writeln!(back, "        r{r} = got.r[{r}];").unwrap();
    }
    for r in (4..13).filter(|&r| has(r)) {
        writeln!(
            back,
            "        if got.sets & 1 << {r} != 0 {{ r{r} = got.r[{r}]; }}"
        )
        .unwrap();
    }
    let sp = if has(13) { "Some(r13)" } else { "None" };
    s.replace(CTX_BACK, &back).replace(RESUME_SP, sp)
}

/// A catch point's text with its registers in ([`catch_form`]): those of
/// r0-r11 and sp its body names, taken at each call of the save and set
/// back with r0-r3 as the restore gave them.
fn fill_ctx_regs(s: &str) -> String {
    let words = rust_words(s);
    let has = |r: usize| words.contains(format!("r{r}").as_str());
    let kept: Vec<String> = (4..12)
        .chain([13])
        .filter(|&r| has(r))
        .map(|r| format!("r{r}"))
        .collect();
    let mut back = String::new();
    for r in (0..4).filter(|&r| has(r)) {
        writeln!(back, "        r{r} = got[{r}];").unwrap();
    }
    for (i, r) in kept.iter().enumerate() {
        writeln!(back, "        {r} = ctx_regs[{i}];").unwrap();
    }
    let first = s.find(CTX_REGS).unwrap_or(0);
    let (head, rest) = s.split_at(first);
    let rest = rest
        .replacen(CTX_REGS, &format!("[0u32; {}]", kept.len()), 1)
        .replace(CTX_REGS, &format!("[{}]", kept.join(", ")))
        .replace(CTX_BACK, &back);
    format!("{head}{rest}")
}

/// A four-register entry `<from><key>` calling `<to><key>`, a function
/// of shape `sh` (a stand-in in its prototype's shape,
/// native/lift-proto-overrides): r0-r3 in, its results over them out.
fn shaped_adapter(from: &str, k: u32, sh: Shape, to: &str) -> String {
    format!(
        "pub fn {from}{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{ let [mut r0, mut r1, mut r2, mut r3] = a; {}{to}{k:08x}(g, sp{})?; Ok([r0, r1, r2, r3]) }}\n",
        lhs(sh.results),
        args(sh.params),
    )
}

/// A function's return type: all of r0-r3 (`None`), or its results.
fn ret_ty(s: Option<Shape>) -> String {
    match s.map(|s| s.results.count_ones()) {
        None => "[u32; 4]".into(),
        Some(0) => "()".into(),
        Some(1) => "u32".into(),
        Some(n) => format!("({})", vec!["u32"; n as usize].join(", ")),
    }
}

/// The registers of `m` as a value: `()`, `r0`, `(r0, r1)`.
fn tuple(m: u8) -> String {
    let rs: Vec<String> = shape::regs(m).map(|r| format!("r{r}")).collect();
    match rs.len() {
        1 => rs[0].clone(),
        _ => format!("({})", rs.join(", ")),
    }
}

/// What a call's results are assigned to: nothing, `r0 = `, `(r0, r1) = `.
fn lhs(m: u8) -> String {
    if m == 0 {
        String::new()
    } else {
        format!("{} = ", tuple(m))
    }
}

/// A call's arguments after `sp`: `, r0, r2`.
fn args(m: u8) -> String {
    shape::regs(m).map(|r| format!(", r{r}")).collect()
}

/// `{r0, r1}`.
fn reg_list(m: u16) -> String {
    (0..4)
        .filter(|r| m & 1 << r != 0)
        .map(|r| format!("r{r}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The calls of libgcc's division printed as `/` or `%`, by the exit's
/// address ([`FnPrinter::division`]): callee, return site, routine, and
/// the register printed and whether it is a remainder (`None` until the
/// liveness settles).
type DivSites = BTreeMap<u32, (u32, u32, Div, Option<(usize, bool)>)>;

/// One of libgcc's division routines (native/lift-libgcc-div): signed or
/// unsigned, and what it gives: the quotient in r0, the remainder in r0
/// (`mod_r0`: agbcc's `__modsi3`), or the quotient in r0 and the remainder
/// in `rem` (GCC's `__aeabi_idivmod`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Div {
    signed: bool,
    mod_r0: bool,
    rem: Option<usize>,
}

/// The division routine a names-file symbol names: agbcc's four
/// (`__divsi3`, `__udivsi3`, `__modsi3`, `__umodsi3`) and GCC's
/// `__aeabi_idiv`, `__aeabi_uidiv`, `__aeabi_idivmod` and
/// `__aeabi_uidivmod`, or a linker's Thumb veneer of one
/// (`____aeabi_uidivmod_from_thumb`). By name, not code (the owner's
/// decision of 2026-11-24: naming, not the parked library recognition).
fn division_of(name: &str) -> Option<Div> {
    let n = name.trim_start_matches('_');
    let n = n.strip_suffix("_from_thumb").unwrap_or(n);
    let d = |signed, mod_r0, rem| {
        Some(Div {
            signed,
            mod_r0,
            rem,
        })
    };
    match n {
        "divsi3" | "aeabi_idiv" => d(true, false, None),
        "udivsi3" | "aeabi_uidiv" => d(false, false, None),
        "modsi3" => d(true, true, None),
        "umodsi3" => d(false, true, None),
        "aeabi_idivmod" => d(true, false, Some(1)),
        "aeabi_uidivmod" => d(false, false, Some(1)),
        _ => None,
    }
}

/// Whether `e` is a plain name (a local, a register): read twice, it
/// reads the same.
fn is_name(e: &str) -> bool {
    e.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && e.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether expression `e` is one term, needing no parentheses as an
/// operand: no space outside brackets, and no prefix operator.
fn one_term(e: &str) -> bool {
    if e.starts_with(['!', '-', '&', '*']) {
        return false;
    }
    let mut depth = 0i32;
    for c in e.chars() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ' ' if depth == 0 => return false,
            _ => {}
        }
    }
    true
}

/// Whether `op` is printed as a `let` of a value and does nothing else, so
/// it needn't be printed where nothing uses it.
fn pure(op: &Op) -> bool {
    !matches!(
        op,
        Op::Insn(_)
            | Op::Timing(_)
            | Op::YieldFlag(..)
            | Op::SetReg(..)
            | Op::SetFlag(..)
            | Op::GetUserReg(_)
            | Op::SetUserReg(..)
            | Op::GetCpsr
            | Op::GetSpsr
            | Op::SetCpsr { .. }
            | Op::SetSpsr { .. }
            | Op::Load { .. }
            | Op::Store { .. }
            | Op::Exit(_)
    )
}

/// Keep the low bits of the object's base separately from the offset
/// within it. The caller's entry sp is word aligned.
fn lent_alignment(expr: String, lo: i32) -> String {
    match lo & 3 {
        0 => expr,
        bits => format!("{expr}.with_low_bits({bits})"),
    }
}

/// Byte `d` of stack local `l`'s frame bytes: `sp0` less how far below
/// it the byte is.
fn local_addr(l: &Local, d: u32) -> String {
    format!("sp0.wrapping_sub({:#x})", (-l.lo) as u32 - d)
}

/// The address of the caller's frame `o` bytes above the entry sp, in a
/// frameless function (`r13` is its entry sp: [`FnPrinter::callers_off`]).
fn callers_addr(o: i32) -> String {
    if o == 0 {
        "r13".into()
    } else {
        format!("r13.wrapping_add({o:#x})")
    }
}

/// A stack parameter's name: `sa<its offset from the callee's entry sp>`
/// (readable/lift-stack-args).
fn stack_param_name(lo: i32) -> String {
    format!("sa{lo}")
}

/// Bytes `d..d + n` of `len` held zero-extended in the `u32` `name`, as a
/// `u32`.
fn part_of(name: &str, d: u8, n: u8, len: u8) -> String {
    let x = match d {
        0 => name.to_string(),
        d => format!("({name} >> {})", 8 * u32::from(d)),
    };
    if d + n >= len {
        x
    } else {
        format!("{x} & {:#x}", (1u64 << (8 * u32::from(n))) - 1)
    }
}

/// Bind stack arguments before the call borrows `g`, and pass them in slot order.
fn stack_loads(stack: &[(i32, u8)], sp: &str) -> (String, String) {
    stack
        .iter()
        .map(|&(lo, len)| {
            (
                format!("let stk{lo}: u32 = {}; ", stack_load(sp, lo, len)),
                format!(", stk{lo}"),
            )
        })
        .unzip()
}

/// A load of `len` bytes at `sp` plus `lo` (a stack argument, from the
/// frame's bytes).
fn stack_load(sp: &str, lo: i32, len: u8) -> String {
    let a = match lo {
        0 => sp.to_string(),
        o => format!("{sp}.wrapping_add({})", off_text(o)),
    };
    format!("ld{}(g, {a})", 8 * u32::from(len))
}

/// A signed offset as the printer writes it: `0x4`, `-0x4`.
fn off_text(k: i32) -> String {
    if k < 0 {
        format!("-{:#x}", -(k as i64))
    } else {
        format!("{k:#x}")
    }
}

/// A load of `n` bytes at byte `d` of stack local `l`, as a `u32`.
fn local_read(l: &Local, d: u32, n: u8) -> String {
    let name = l.name();
    if l.word {
        return name;
    }
    let b = |j: u32| format!("{name}[{}]", d + j);
    match n {
        1 => format!("u32::from({})", b(0)),
        2 => format!("u32::from(u16::from_le_bytes([{}, {}]))", b(0), b(1)),
        _ => format!(
            "u32::from_le_bytes([{}, {}, {}, {}])",
            b(0),
            b(1),
            b(2),
            b(3)
        ),
    }
}

/// A store of `val`'s low `n` bytes at byte `d` of stack local `l`. A
/// constant (`0x8u32`) that fits prints at the store's width, uncast.
fn local_write(l: &Local, d: u32, n: u8, val: &str) -> String {
    let name = l.name();
    let fits = |bits: u32| {
        val.strip_prefix("0x")
            .and_then(|v| v.strip_suffix("u32"))
            .and_then(|v| u32::from_str_radix(v, 16).ok())
            .filter(|c| c >> bits == 0)
    };
    match (l.word, n) {
        (true, _) => format!("{name} = {val};"),
        (_, 1) => match fits(8) {
            Some(c) => format!("{name}[{d}] = {c:#x}u8;"),
            None => format!("{name}[{d}] = ({val}) as u8;"),
        },
        (_, 2) => match fits(16) {
            Some(c) => format!(
                "{name}[{d}..{}].copy_from_slice(&{c:#x}u16.to_le_bytes());",
                d + 2
            ),
            None => format!(
                "{name}[{d}..{}].copy_from_slice(&(({val}) as u16).to_le_bytes());",
                d + 2
            ),
        },
        _ => format!(
            "{name}[{d}..{}].copy_from_slice(&({val}).to_le_bytes());",
            d + 4
        ),
    }
}

/// The value of `x` if it is a constant within its block: a literal, a
/// pool word, or arithmetic on them.
fn konst(insts: &[Inst], x: ValueId) -> Option<u32> {
    match insts[x.index()].op {
        Op::Const(c) | Op::Pool(c) => Some(c),
        Op::Bin(o, a, b) => {
            let (a, b) = (konst(insts, a)?, konst(insts, b)?);
            Some(match o {
                BinOp::Add => a.wrapping_add(b),
                BinOp::Sub => a.wrapping_sub(b),
                BinOp::Mul => a.wrapping_mul(b),
                BinOp::And => a & b,
                BinOp::Or => a | b,
                BinOp::Xor => a ^ b,
            })
        }
        Op::Not(a) => konst(insts, a).map(|a| !a),
        _ => None,
    }
}

/// The single block an exit's one planned edge brings inline: its node
/// and its exits' plan.
fn inline_block(o: &plan::Out) -> Option<(usize, &[plan::Out])> {
    let [e] = o.edges.as_slice() else { return None };
    let plan::How::Inline(seq) = &e.how else {
        return None;
    };
    match seq.as_slice() {
        [plan::Node::Block { node, exits }] if *node == e.to => Some((*node, exits.as_slice())),
        _ => None,
    }
}

/// The mark in a `match` arm's code where the code after labelled block
/// `l` goes ([`FnPrinter::seq`]), at its end: gone from every function
/// printed.
fn fall_mark(l: usize) -> String {
    format!("\u{1}fall {l}\u{1}")
}

/// The mark at the end of each arm of the `match` that took a
/// [`fall_mark`], so that a `break` ending one can go once the code after
/// its labelled block is in its arm ([`FnPrinter::seq`]).
fn arm_end(l: usize) -> String {
    format!("\u{2}end {l}\u{2}")
}

/// A call with no return site. It is a statement even when a join
/// follows it (a guest-pc build inserts the next block's marker).
const NEVER_RETURNS: &str = r#"unreachable!("a call that never returns returned");"#;

/// Whether an arm's code `b` ends in a jump away (`break`, `continue`,
/// `return`), as printed; one that may fall off the end of the arm
/// doesn't (one ending in a block is taken to).
fn diverges(b: &str) -> bool {
    if b.trim_end().ends_with(NEVER_RETURNS) {
        return true;
    }
    let Some(t) = b.trim_end().strip_suffix(';') else {
        return false;
    };
    let start = t.rfind(['\n', ';', '{', '}']).map_or(0, |i| i + 1);
    let last = t[start..].trim();
    ["break", "continue", "return"]
        .iter()
        .any(|w| last == *w || last.starts_with(&format!("{w} ")))
}

/// An arm's code `b` with the `break` to labelled block `l` that ends it
/// left out: the arm falls to the end of the `match` there.
fn fall_off(b: &str, l: usize) -> String {
    let brk = format!("break 'b{l};");
    let t = b.trim_end();
    match t.strip_suffix(&brk) {
        Some(rest) => {
            let rest = rest.trim_end();
            if rest.is_empty() {
                String::new()
            } else {
                format!("{rest}\n")
            }
        }
        None => b.to_string(),
    }
}

/// A `match`'s arms with those of the same code as one, its patterns
/// theirs in order (unit `native/lift-join-shape`); the last stays last,
/// with those of its code, as the `_` arm. An `open` match's last arm
/// goes on in its block, so it takes in none.
fn merge_arms(
    bodies: Vec<String>,
    arms: &[Vec<(u32, u32)>],
    open: bool,
) -> Vec<(String, Vec<(u32, u32)>)> {
    let n = bodies.len();
    let mut out: Vec<(String, Vec<(u32, u32)>)> = Vec::new();
    let last = bodies.last().cloned();
    for (i, (b, a)) in bodies.into_iter().zip(arms).enumerate() {
        let to_last = i + 1 < n && !open && last.as_ref().is_some_and(|l| l.trim() == b.trim());
        if to_last {
            continue;
        }
        match out
            .iter_mut()
            .take(if i + 1 == n { 0 } else { usize::MAX })
            .find(|(o, _)| o.trim() == b.trim())
        {
            Some((_, p)) => p.extend(a),
            None => out.push((b, a.clone())),
        }
    }
    // The ranges of each arm sorted and joined.
    for (_, p) in &mut out {
        p.sort_unstable();
        let mut joined: Vec<(u32, u32)> = Vec::new();
        for &(lo, hi) in p.iter() {
            match joined.last_mut() {
                Some((_, h)) if h.wrapping_add(1) == lo && *h != u32::MAX => *h = hi,
                _ => joined.push((lo, hi)),
            }
        }
        *p = joined;
    }
    out
}

/// A block's exits ([`exits`]), named apart from the planned `exits`.
fn exits_of_block(ctx: &Ctx, gb: &crate::func::GBlock) -> Vec<ExitInfo> {
    exits(ctx, gb)
}

/// The reads and pure values a compare run printed inside another's arm
/// needs ([`FnPrinter::switch_bodies`]), in order: with `rest`, those the
/// rest of its block takes (the block's printer prints the rest itself);
/// else those its printed writes and guards and its exits (those `blind`
/// doesn't mark, [`FnPrinter::blind_exits`]) take.
fn tree_lets(
    insts: &[Inst],
    run: &switch::Run,
    skip: &[bool],
    blind: &[Option<Vec<ValueId>>],
    rest: bool,
) -> String {
    let ind = "                ";
    let mut need = vec![false; insts.len()];
    let stop = match run.end {
        switch::End::Rest(r) => r,
        switch::End::Exit(_) => insts.len(),
    };
    if rest {
        for inst in &insts[stop..] {
            for x in inst.op.operands().into_iter().chain(inst.guard) {
                if x.index() < stop {
                    need[x.index()] = true;
                }
            }
        }
    }
    for (i, inst) in insts.iter().enumerate().take(stop).rev() {
        let root = !rest
            && ((run.deferred(insts, i) && !skip[i])
                || (i >= run.start && matches!(inst.op, Op::Exit(_))));
        if !(root || need[i]) {
            continue;
        }
        if root {
            let guard = inst.guard.filter(|_| !run.exit(i));
            // An exit whose printed code doesn't read its target (a jump
            // table's reads its index).
            let ops = match inst.op {
                Op::Exit(_) if let Some(Some(r)) = blind.get(i) => r.clone(),
                op => op.operands(),
            };
            for x in ops.into_iter().chain(guard) {
                need[x.index()] = true;
            }
        } else {
            for x in inst.op.operands() {
                need[x.index()] = true;
            }
        }
    }
    let mut s = String::new();
    for (i, inst) in insts.iter().enumerate().take(stop) {
        if !need[i] || matches!(inst.op, Op::Exit(_)) {
            continue;
        }
        let id = v(ValueId(i as u32));
        match inst.op {
            Op::GetReg(r) => writeln!(s, "{ind}let {id}: u32 = r{};", r.index()).unwrap(),
            Op::GetFlag(fl) => writeln!(s, "{ind}let {id}: bool = {};", flag(fl)).unwrap(),
            ref op => {
                let ty = if is_bit(op) { "bool" } else { "u32" };
                writeln!(s, "{ind}let {id}: {ty} = {};", expr(op, &v, &v)).unwrap();
            }
        }
    }
    s
}

/// Whether the word at `s` of `b` follows a `.` (a field or method), not
/// a range's `..` (`0..r5`, a `for`'s: unit `native/lift-for-bounds`).
pub(crate) fn after_dot(b: &[u8], s: usize) -> bool {
    s > 0 && b[s - 1] == b'.' && !(s > 1 && b[s - 2] == b'.')
}

/// The words of `text` that may name a local: identifiers not after a `.`
/// and not starting with a digit.
fn rust_identifiers(text: &str) -> impl Iterator<Item = &str> {
    let b = text.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < b.len() {
            if !word(b[i]) {
                i += 1;
                continue;
            }
            let s = i;
            while i < b.len() && word(b[i]) {
                i += 1;
            }
            if !b[s].is_ascii_digit() && !after_dot(b, s) {
                return Some(&text[s..i]);
            }
        }
        None
    })
}

fn rust_words(text: &str) -> BTreeSet<&str> {
    rust_identifiers(text).collect()
}

/// The registers of r0-r3 (bit `n` for rN) BIOS call `n`'s printed code
/// ([`FnPrinter::exit`]'s `Plan::Swi`) reads: `VBlankIntrWait` none, as
/// it sets its own. All four for one the library doesn't have (a hole).
fn swi_reads(n: u8) -> u8 {
    match n {
        0x00 | 0x02 | 0x03 | 0x05 | 0x25 | 0x28 => 0,
        0x01 | 0x08 | 0x19 => 0b1,
        0x04 | 0x0A => 0b11,
        0x1F => 0b111,
        _ => 0xf,
    }
}

/// The registers of r0-r3 BIOS call `n`'s printed code ([`swi_reads`])
/// sets whatever it reads: its results.
fn swi_writes(n: u8) -> u8 {
    match n {
        0x04 | 0x08 | 0x1F | 0x25 => 0b1,
        0x05 => 0b11,
        0x0A => 0b1011,
        0x06 | 0x0B | 0x0C | 0x0E | 0x0F | 0x11..=0x15 => 0xf,
        _ => 0,
    }
}

/// 1 if printed code `body` reads one of the registers and flags `taken`
/// nowhere ([`reads_name`]), else 0: `unpacked_unread`'s count of one
/// function.
fn taken_unread<'a>(body: &str, mut taken: impl Iterator<Item = &'a str>) -> usize {
    usize::from(taken.any(|name| !reads_name(body, name)))
}

/// Whether printed code `body` reads `name` anywhere: the check behind
/// `unpacked_unread`, made on the text alone, apart from the liveness that
/// decided what an entry takes. Each statement (split at `;`, `{`, `}` and
/// line ends; a match arm's pattern apart from its code) reads the names
/// in it but the one a `let`, a plain `x = ` or a tuple's or array's
/// assignment (`[r0, r1] = `) writes; `r13 = r13.wrapping_add(4)` and
/// `r1 += 1` read theirs. Text order is not control order (a loop's
/// write comes before the read at its exit the loop may skip), so a read
/// after a write still counts.
fn reads_name(body: &str, name: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r"^\s*(?:let\s+)?(?:mut\s+)?(?:([A-Za-z_][A-Za-z0-9_]*)(?:\s*:\s*[^=]+)?|[\[(]([^\[\]()=]*)[\])])\s*=(?:[^=]|$)",
        )
        .expect("a valid pattern")
    });
    let names = |t: &str| rust_identifiers(t).any(|w| w == name);
    for line in body.split(['\n', ';', '{', '}']) {
        if !line.contains(name) {
            continue;
        }
        // A match arm's pattern, then its code.
        let (pat, st) = line.split_once("=>").unwrap_or(("", line));
        if names(pat) {
            return true;
        }
        let written = re.captures(st).and_then(|c| {
            let whole = c.get(0)?;
            let hit = match (c.get(1), c.get(2)) {
                (Some(w), _) => w.as_str() == name,
                (_, Some(ws)) => names(ws.as_str()),
                _ => false,
            };
            hit.then(|| whole.end() - 1)
        });
        let rest = written.map_or(st, |eq| &st[eq..]);
        if names(rest) {
            return true;
        }
    }
    false
}

/// The locals `text` assigns: `x = `, `x += `, and each name of a tuple's
/// or array's assignment (`[r0, r1] = `), or of a `for mut x`.
fn written_words(text: &str) -> BTreeSet<String> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r"(?:^|[^A-Za-z0-9_.])(?:([A-Za-z_][A-Za-z0-9_]*)|[\[(]([^\[\]()=;]*)[\])]) *(?:[-+*/%^&|]|<<|>>)?= *[^=]",
        )
        .expect("a valid pattern")
    });
    let mut out = BTreeSet::new();
    for c in re.captures_iter(text) {
        if let Some(w) = c.get(1) {
            out.insert(w.as_str().to_string());
        }
        if let Some(ws) = c.get(2) {
            out.extend(rust_identifiers(ws.as_str()).map(str::to_owned));
        }
    }
    out
}

/// Whether `e` is a value's name (`v7`) or a constant (`0x10u32`): what
/// a register's `let` may stand for in its reads unprinted.
fn plain_value(e: &str) -> bool {
    let name = e
        .strip_prefix('v')
        .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
    let constant = e.strip_suffix("u32").is_some_and(|d| {
        d.strip_prefix("0x").map_or_else(
            || !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()),
            |h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()),
        )
    });
    name || constant
}

/// A pure op as a Rust expression over earlier values, each printed by
/// `v` as an operand and `w` as a call's argument or a branch (a `vN`, or
/// its expression where it is inlined: [`FnPrinter::val`],
/// [`FnPrinter::whole`]).
fn expr(op: &Op, v: &dyn Fn(ValueId) -> String, w: &dyn Fn(ValueId) -> String) -> String {
    use Op::*;
    match *op {
        Const(c) | Pool(c) => format!("{c:#x}u32"),
        Bit(b) => format!("{b}"),
        GetReg(r) => format!("r{}", r.index()),
        GetFlag(f) => flag(f).to_string(),
        Bin(o, a, b) => {
            let (a, b) = (v(a), v(b));
            match o {
                BinOp::Add => format!("{a}.wrapping_add({b})"),
                BinOp::Sub => format!("{a}.wrapping_sub({b})"),
                BinOp::Mul => format!("{a}.wrapping_mul({b})"),
                BinOp::And => format!("{a} & {b}"),
                BinOp::Or => format!("{a} | {b}"),
                BinOp::Xor => format!("{a} ^ {b}"),
            }
        }
        Not(a) | BNot(a) => format!("!{}", v(a)),
        MulLongLo { signed, a, b } => format!("prim::mul_long({signed}, {}, {}).0", w(a), w(b)),
        MulLongHi { signed, a, b } => format!("prim::mul_long({signed}, {}, {}).1", w(a), w(b)),
        // Where no form names it ([`narrow::form`]), a sum as it is.
        Adc { a, b, c } => format!(
            "{}.wrapping_add({}).wrapping_add(u32::from({}))",
            v(a),
            w(b),
            w(c)
        ),
        AdcCarry { a, b, c } => format!("prim::add_with_carry({}, {}, {}).1", w(a), w(b), w(c)),
        AdcOverflow { a, b, c } => {
            format!("prim::add_with_carry({}, {}, {}).2", w(a), w(b), w(c))
        }
        MulCarry {
            kind,
            a,
            b,
            acc_lo,
            acc_hi,
        } => format!(
            "prim::mul_carry(MulKind::{kind:?}, {}, {}, ({} as u64) << 32 | {} as u64)",
            w(a),
            w(b),
            v(acc_hi),
            v(acc_lo)
        ),
        Shift { kind, v: x, amount } => format!(
            "prim::shift(ShiftType::{}, {}, {}, false).0",
            shift(kind),
            w(x),
            w(amount)
        ),
        ShiftCarry {
            kind,
            v: x,
            amount,
            carry_in,
        } => format!(
            "prim::shift(ShiftType::{}, {}, {}, {}).1",
            shift(kind),
            w(x),
            w(amount),
            w(carry_in)
        ),
        Rrx { v: x, carry_in } => format!("prim::rrx({}, {}).0", w(x), w(carry_in)),
        Sext { v: x, bits } => format!("prim::sext({}, {bits})", w(x)),
        Select { c, a, b } | BSelect { c, a, b } => {
            format!("if {} {{ {} }} else {{ {} }}", w(c), w(a), w(b))
        }
        BitToWord(b) => format!("{} as u32", v(b)),
        TestBit { v: x, n } => format!("({} >> {n}) & 1 != 0", v(x)),
        IsZero(x) => format!("{} == 0", v(x)),
        BBin(o, a, b) => {
            let (a, b) = (v(a), v(b));
            match o {
                BitOp::And => format!("{a} & {b}"),
                BitOp::Or => format!("{a} | {b}"),
                BitOp::Xor => format!("{a} ^ {b}"),
            }
        }
        _ => unreachable!("not a pure op: {op:?}"),
    }
}

/// Whether `body`, a `for`'s printed body, still multiplies or shifts its
/// variable (`rN`, or a `let` of it): an index the lift printed as
/// arithmetic (native/lift-for-index's `for_counter_arith`).
fn counter_arith(body: &str, reg: usize) -> bool {
    let mut names = vec![format!("r{reg}")];
    for l in body.lines() {
        let l = l.trim();
        if let Some(rest) = l.strip_prefix("let ")
            && let Some((name, val)) = rest.split_once(": u32 = ")
            && val.strip_suffix(';') == Some(names[0].as_str())
        {
            names.push(name.to_string());
        }
    }
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    names.iter().any(|n| {
        body.match_indices(n.as_str()).any(|(at, _)| {
            let before = body[..at].chars().next_back();
            let after = &body[at + n.len()..];
            if before.is_some_and(word) || after.chars().next().is_some_and(word) {
                return false;
            }
            after.starts_with(" <<")
                || after.starts_with(".wrapping_mul(")
                || body[..at].ends_with(".wrapping_mul(")
                || body[..at].ends_with("u32 * ")
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lent_rotation_uses_the_object_base_before_forwarding() {
        let expr = "Lent::of(&mut l13, -0x7)";
        assert_eq!(
            lent_alignment(expr.into(), -13),
            format!("{expr}.with_low_bits(3)")
        );
        assert_eq!(lent_alignment("x.lend(1)".into(), -16), "x.lend(1)");
    }

    #[test]
    fn two_repeated_arguments_share_only_their_own_object() {
        let mut bindings = BTreeMap::new();
        let args = [-8, -8, -4, -4].map(|lo| {
            let l = Local {
                lo,
                len: 4,
                word: false,
                lent: true,
            };
            shared_lent(&mut bindings, l, lo, || {
                format!("Lent::of(&mut {}, 0)", l.name())
            })
        });
        assert_eq!(args, ["q_l8", "q_l8", "q_l4", "q_l4"]);
        assert_eq!(bindings.len(), 2);
        assert!(bindings[&-8].contains("q_l8: Lent<'_> = Lent::of(&mut l8, 0)"));
        assert!(bindings[&-4].contains("q_l4: Lent<'_> = Lent::of(&mut l4, 0)"));
    }

    #[test]
    fn batch_counts_add_and_diagnostics_stay_in_print_order() {
        let mut total = Soft::default();
        for k in [5, 2] {
            let mut batch = Soft {
                locals: 1,
                traps: vec![k],
                planted_slot: k == 5,
                ..Soft::default()
            };
            batch.access.insert((false, Where::Object), 3);
            batch
                .helpers
                .calls
                .entry("example".into())
                .or_default()
                .insert((k, 1));
            batch.value_names.get_mut().insert("VALUE".into(), k);
            total.merge(batch);
        }
        assert_eq!(total.traps, [5, 2]);
        assert_eq!(total.locals, 2);
        assert!(total.planted_slot);
        assert_eq!(total.access[&(false, Where::Object)], 6);
        assert_eq!(total.helpers.calls["example"].len(), 2);
        assert_eq!(total.value_names.get_mut()["VALUE"], 2);
    }

    /// A constant agrees with a family that holds it, in either order, and
    /// rules out one that doesn't (readable/constants-assigned-by-name).
    #[test]
    fn a_family_takes_in_the_constants_it_holds() {
        let one = Fam::One(BTreeMap::from([(0, "A".into()), (2, "B".into())]));
        let c = |k: &[u32]| Fam::Consts(k.iter().copied().collect());
        assert_eq!(c(&[0]).meet(one.clone()), one);
        assert_eq!(one.clone().meet(c(&[0, 2])), one);
        assert_eq!(c(&[0]).meet(c(&[2])), c(&[0, 2]));
        assert_eq!(c(&[0]).meet(c(&[1])).meet(one.clone()), Fam::None);
        assert_eq!(one.clone().meet(c(&[1])), Fam::None);
        assert_eq!(Fam::Open.meet(c(&[1])), c(&[1]));
    }

    #[test]
    fn only_known_non_io_ranges_skip_the_bank() {
        assert!(!store_may_reach_io(Where::Computed(metrics::region(
            0x0300_0000
        ))));
        assert!(store_may_reach_io(Where::Computed(metrics::region(
            0x0400_0208
        ))));
        assert!(store_may_reach_io(Where::Unknown));
    }

    #[test]
    fn libgcc_division_is_known_by_its_symbol() {
        let d = |signed, mod_r0, rem| {
            Some(Div {
                signed,
                mod_r0,
                rem,
            })
        };
        assert_eq!(division_of("__divsi3"), d(true, false, None));
        assert_eq!(division_of("__udivsi3"), d(false, false, None));
        assert_eq!(division_of("__modsi3"), d(true, true, None));
        assert_eq!(division_of("__umodsi3"), d(false, true, None));
        assert_eq!(division_of("__aeabi_idiv"), d(true, false, None));
        assert_eq!(division_of("__aeabi_uidiv"), d(false, false, None));
        assert_eq!(division_of("__aeabi_idivmod"), d(true, false, Some(1)));
        // A linker's Thumb veneer of one.
        assert_eq!(
            division_of("____aeabi_uidivmod_from_thumb"),
            d(false, false, Some(1))
        );
        for other in ["__div0", "__aeabi_idiv0", "__aeabi_ldiv0", "divide", "Div"] {
            assert_eq!(division_of(other), None, "{other}");
        }
        assert!(is_name("v21") && is_name("unk_be3") && is_name("r1"));
        assert!(!is_name("0x5u32") && !is_name("r4 << 8") && !is_name("ld32(g, r1)"));
    }

    #[test]
    fn a_taken_register_the_printed_code_never_reads_is_counted() {
        // r1 is only written; r0 is read after its write, as a loop's
        // exit may read the value it came with; r13's write reads it.
        let body = "    r1 = 5;\n    r0 = ld32(g, r1);\n    r13 = r13.wrapping_add(4);\n    return Ok(r0);\n";
        assert!(reads_name(body, "r0"));
        assert!(reads_name(body, "r13"));
        assert_eq!(taken_unread(body, ["r0", "r13"].into_iter()), 0);
        let only_written =
            "    r1 = 5;\n    [r2, r3] = f(g);\n    let r4 = 0;\n    return Ok(r0);\n";
        for r in ["r1", "r2", "r3", "r4"] {
            assert!(!reads_name(only_written, r), "{r}");
        }
        assert_eq!(taken_unread(only_written, ["r0", "r1"].into_iter()), 1);
        assert_eq!(taken_unread(only_written, ["r0"].into_iter()), 0);
        // A compound write, a match arm's pattern and a condition read.
        assert!(reads_name("    r1 += 1;\n", "r1"));
        assert!(reads_name("    match r2 { 0 => { r2 = 1; } }\n", "r2"));
        assert!(reads_name("    5 => r3 = r3 | 1,\n", "r3"));
        assert!(reads_name("    if cf { r0 = 1; }\n", "cf"));
        assert!(!reads_name("    cf = v7 >= 100;\n", "cf"));
    }

    #[test]
    fn a_break_ending_an_arm_where_it_falls_anyway_goes() {
        assert_eq!(fall_off("    x = 1;\n    break 'b6;\n", 6), "    x = 1;\n");
        assert_eq!(fall_off("break 'b6;", 6), "");
        // Another label's, or one not at the end, stays.
        assert_eq!(fall_off("break 'b16;\n", 6), "break 'b16;\n");
        assert_eq!(fall_off("break 'b6; x = 1;\n", 6), "break 'b6; x = 1;\n");
    }

    #[test]
    fn an_arm_diverges_only_when_its_last_statement_jumps_away() {
        assert!(diverges("    x = 1;\n    break 'b3;\n"));
        assert!(diverges("f(g)?; return Ok(r0);"));
        assert!(diverges("continue 'l2;"));
        assert!(!diverges(""));
        assert!(!diverges("x = 1;"));
        assert!(diverges(&format!("f(g)?;\n  {NEVER_RETURNS}\n")));
        assert!(!diverges(&format!("if x {{ {NEVER_RETURNS} }}")));
        // A block may fall off its end: taken to.
        assert!(!diverges("if v { return Ok(r0); }"));
        assert!(!diverges("let returned: u32 = 1;"));
    }

    #[test]
    fn arms_of_the_same_code_are_one_and_the_last_takes_its_own() {
        let arms = vec![
            vec![(1, 1)],
            vec![(2, 4)],
            vec![(5, 5)],
            vec![(6, u32::MAX), (0, 0)],
        ];
        let bodies: Vec<String> = ["a", "b", "a", "b"].map(String::from).to_vec();
        let m = merge_arms(bodies.clone(), &arms, false);
        // 2..=4 is the last's code: `_` takes it.
        assert_eq!(
            m,
            vec![
                ("a".to_string(), vec![(1, 1), (5, 5)]),
                ("b".to_string(), vec![(0, 0), (6, u32::MAX)]),
            ]
        );
        // An open `match`'s last arm goes on in its block: none join it.
        let m = merge_arms(bodies, &arms, true);
        assert_eq!(m.len(), 3);
        assert_eq!(m[1], ("b".to_string(), vec![(2, 4)]));
    }

    /// A ROM whose reset jumps by `ldr r3, =0x03000000; bx r3` into code
    /// a `[[copy]]` puts in IWRAM, `ldr r0, [r4]; bx lr`: it reads r4 as
    /// it came. `first` and `before_jump` are the reset's first
    /// instruction and the one before its `bx`; `pointer`, whether the
    /// copy's address is also a word of the ROM besides the jump's literal.
    fn jump_into_a_copy(first: u32, before_jump: u32, pointer: bool) -> Vec<Hole> {
        let mut words = vec![0xE1A0_0000u32; 0x48];
        words[0] = first;
        if first == BL_SHARER {
            // The called function loads the jump's literal too (one pool
            // entry shared) and stores it: `ldr r1, [pc, #-0x14]` (the word
            // at 0x14); `str r1, [r0]`; `bx lr`.
            words[8] = 0xE51F_1014;
            words[9] = 0xE580_1000;
            words[10] = 0xE12F_FF1E;
        }
        words[1] = 0xE59F_3008; // ldr r3, [pc, #8]: the word at 0x14
        words[2] = before_jump;
        words[3] = 0xE12F_FF13; // bx r3
        words[4] = 0xEAFF_FFFE; // b .
        words[5] = 0x0300_0000;
        words[6] = if pointer { 0x0300_0000 } else { 0 };
        words[0x40] = 0xE594_0000; // ldr r0, [r4]
        words[0x41] = 0xE12F_FF1E; // bx lr
        let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let mut holes = Holes::parse(
            "[[copy]]\nsrc = 0x08000100\ndst = 0x03000000\nlen = 8\nroots = [0x03000000]\nwhy = \"t\"\n",
        )
        .unwrap();
        holes.holes_only = true;
        // The ROM never makes its copy, which the patch run would take
        // for code patched to IWRAM's zeroes ([`crate::patches`]).
        holes.patches_ignored = true;
        lift(&rom, "t", &holes).holes
    }

    /// Chains of `&` with constants print as one mask, `!` its clear bits
    /// where it has more set than clear, and chains of `|` as one; an `&`
    /// then an `|` doesn't fold, nor a chain whose inner link is used
    /// again; one past a write of the register it masks folds, the value
    /// read before the write (native/lift-mask-fold).
    #[test]
    fn mask_chains_print_as_one_mask() {
        let mut words = [0xE1A0_0000u32; 0x18];
        words[0] = 0xE3C1_0002; // bic r0, r1, #2
        words[1] = 0xE3C0_0070; // bic r0, r0, #0x70
        words[2] = 0xE3C0_0A01; // bic r0, r0, #0x1000
        words[3] = 0xE581_0000; // str r0, [r1]
        words[4] = 0xE381_2001; // orr r2, r1, #1
        words[5] = 0xE382_2004; // orr r2, r2, #4
        words[6] = 0xE581_2004; // str r2, [r1, #4]
        words[7] = 0xE201_30F0; // and r3, r1, #0xf0
        words[8] = 0xE383_3001; // orr r3, r3, #1
        words[9] = 0xE581_3008; // str r3, [r1, #8]
        words[10] = 0xE201_40F0; // and r4, r1, #0xf0
        words[11] = 0xE204_5030; // and r5, r4, #0x30
        words[12] = 0xE581_400C; // str r4, [r1, #12]
        words[13] = 0xE581_5010; // str r5, [r1, #16]
        words[14] = 0xE201_60F0; // and r6, r1, #0xf0
        words[15] = 0xE3A0_1000; // mov r1, #0
        words[16] = 0xE206_7030; // and r7, r6, #0x30
        words[17] = 0xE581_7000; // str r7, [r1]
        words[18] = 0xEAFF_FFFE; // b .
        let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let l = lift(&rom, "t", &Holes::parse("").unwrap());
        let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
        let reset = &text[text.find("pub fn f_08000000(").expect("the reset")..];
        let reset = &reset[..reset.find("\n}\n").unwrap()];
        assert!(reset.contains("(r1 & !0x1072u32)"), "{reset}");
        assert!(reset.contains("(r1 | 0x5u32)"), "{reset}");
        assert!(reset.contains("((r1 & 0xf0u32) | 0x1u32)"), "{reset}");
        assert!(reset.contains("(v37 & 0x30u32)"), "{reset}");
        assert!(reset.contains("(r1 & 0x30u32)"), "{reset}");
        assert_eq!(l.metrics.get("masks_folded"), Some(4));
        assert_eq!(l.metrics.get("mask_chains"), Some(0));
        assert!(
            l.report
                .contains("4 links of `&` or `|` with constants folded into the next one's mask; 0 chains left"),
            "{}",
            l.report
        );
    }

    #[test]
    fn named_rom_read_needs_the_arrays_scale_and_extent() {
        let print = |shift: u32, mask: u32, named: bool| {
            let mut words = [0u32; 24];
            words[0] = 0xe59f_2010; // ldr r2, [pc, #16]
            words[1] = 0xe201_1000 | mask; // and r1, r1, #mask
            words[2] = 0xe792_0001 | shift << 7; // ldr r0, [r2, r1, lsl #shift]
            words[3] = 0xe583_0000; // str r0, [r3]
            words[4] = 0xe583_2004; // str r2, [r3, #4] (the table's address)
            words[5] = 0xeaff_fffe; // b .
            words[6] = 0x0800_0020;
            let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
            let sha = crate::names::sha1_hex(&rom);
            let map = format!(
                "[map]\nrom_sha1 = \"{sha}\"\n[data]\n0x08000020 = {{ name = \"gMasks\", size = 16, type = \"const u32 [4]\" }}\n"
            );
            let names = crate::names::SourceMap::from_texts(&sha, &[&map]).unwrap();
            let mut h = Holes::parse("").unwrap();
            if named {
                h.names = names.data_sizes();
            }
            h.fields = Some(std::sync::Arc::new(fields::Maps {
                types: names.typed.clone(),
                ..Default::default()
            }));
            let l = lift(&rom, "t", &h);
            l.files.iter().map(|(_, t)| t.as_str()).collect::<String>()
        };
        let t = print(2, 3, true);
        let reset = &t[t.find("pub fn f_08000000(").unwrap()..];
        let reset = &reset[..reset.find("\n}\n").unwrap()];
        assert!(
            reset.contains("rom_tables::gMasks[") && !reset.contains("0x8000020"),
            "{reset}"
        );
        assert!(reset.contains("gMasks /* 0x08000020 */"), "{reset}");
        assert!(t.contains("pub const gMasks: u32 = 0x08000020;"));
        assert!(t.contains("pub static gMasks: super::RomTable<u32, 4>"));
        assert!(!t.contains("gMasks_"));
        for t in [print(1, 3, true), print(2, 7, true), print(2, 3, false)] {
            assert!(t.contains("ROM_08000020[rix(") && !t.contains("gMasks["));
        }
    }

    /// A shift pair prints as a cast, and an `and` with a register a block
    /// before set to 0xff as `as u8` (native/lift-narrowing-casts).
    #[test]
    fn narrowing_idioms_print_as_casts() {
        let mut words = [0xE1A0_0000u32; 0x10];
        words[0] = 0xE1A0_0C01; // mov r0, r1, lsl #24
        words[1] = 0xE1A0_0C40; // mov r0, r0, asr #24
        words[2] = 0xE581_0000; // str r0, [r1]
        words[3] = 0xE3A0_20FF; // mov r2, #0xff
        words[4] = 0xEAFF_FFFF; // b 0x08000014
        words[5] = 0xE001_3002; // and r3, r1, r2
        words[6] = 0xE581_3000; // str r3, [r1]
        words[7] = 0xEAFF_FFFE; // b .
        let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let l = lift(&rom, "t", &Holes::parse("").unwrap());
        let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
        let reset = &text[text.find("pub fn f_08000000(").expect("the reset")..];
        let reset = &reset[..reset.find("\n}\n").unwrap()];
        assert!(reset.contains(" as i8 as u32"), "{reset}");
        assert!(reset.contains(" as u8 as u32"), "{reset}");
        assert!(!reset.contains("prim::shift"), "{reset}");
        assert_eq!(l.metrics.get("shift_pairs_left"), Some(0));
        assert_eq!(l.metrics.get("narrowing_casts"), Some(2));
        assert!(
            l.report
                .contains("0 of the guest's 1 shift pairs still printed"),
            "{}",
            l.report
        );
    }

    /// The reset of [`a_loop_lifts_as_a_rust_loop`], then `words` from
    /// 0x0800000c, lifted with `holes`: its text and metrics.
    fn countdown(after: &[u32], holes: &Holes) -> (String, Metrics) {
        let mut words = [0xE1A0_0000u32; 0x10];
        words[0] = 0xE3A0_000A; // mov r0, #10
        words[1] = 0xE250_0001; // subs r0, r0, #1
        words[2] = 0x1AFF_FFFD; // bne 0x08000004
        words[3..3 + after.len()].copy_from_slice(after);
        let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let l = lift(&rom, "t", holes);
        let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
        let reset = &text[text.find("pub fn f_08000000(").expect("the reset")..];
        (reset[..reset.find("\n}\n").unwrap()].to_string(), l.metrics)
    }

    /// A reset passing `f` (0x08000010) a pointer to 0x08000080, which
    /// loops `for (i = 0; i < gCount; i++) cb(store)` (`gCount` the byte
    /// at 0x03000070) calling it each round; 0x08000080 stores a byte to
    /// `store`. `f`'s text.
    fn calls_through_a_pointer_in_a_round(store: u32) -> String {
        let mut words = [0xE1A0_0000u32; 0x28];
        words[0] = 0xE59F_0004; // ldr r0, [pc, #4]: the word at 0x0c
        words[1] = 0xEB00_0001; // bl 0x08000010
        words[2] = 0xEAFF_FFFE; // b .
        words[3] = 0x0800_0080;
        words[4] = 0xE92D_4070; // push {r4, r5, r6, lr}
        words[5] = 0xE1A0_6000; // mov r6, r0
        words[6] = 0xE59F_5030; // ldr r5, [pc, #0x30]: the word at 0x50
        words[7] = 0xE5D5_1000; // ldrb r1, [r5]
        words[8] = 0xE351_0000; // cmp r1, #0
        words[9] = 0xDA00_0006; // ble 0x08000044
        words[10] = 0xE3A0_4000; // mov r4, #0
        words[11] = 0xE1A0_E00F; // mov lr, pc
        words[12] = 0xE12F_FF16; // bx r6
        words[13] = 0xE284_4001; // add r4, r4, #1
        words[14] = 0xE5D5_1000; // ldrb r1, [r5]
        words[15] = 0xE154_0001; // cmp r4, r1
        words[16] = 0xBAFF_FFF9; // blt 0x0800002c
        words[17] = 0xE8BD_8070; // pop {r4, r5, r6, pc}
        words[20] = 0x0300_0070;
        words[32] = 0xE59F_1008; // ldr r1, [pc, #8]: the word at 0x90
        words[33] = 0xE5C1_0000; // strb r0, [r1]
        words[34] = 0xE12F_FF1E; // bx lr
        words[36] = store;
        let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let l = lift(&rom, "t", &Holes::parse("").unwrap());
        let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
        let f = text
            .find("pub fn x_08000010(")
            .or_else(|| text.find("pub fn f_08000010("))
            .map(|i| &text[i..])
            .expect("f");
        f[..f.find("\n}\n").unwrap()].to_string()
    }

    /// A round's call through a pointer whose callee set is complete
    /// stores what its callees do (unit
    /// `native/lift-for-ram-bounds-games`): to the bound's byte, the loop
    /// stays a `loop`; elsewhere, a `for` to the loaded bound.
    #[test]
    fn a_round_calling_through_a_pointer_stores_its_callees_writes() {
        let other = calls_through_a_pointer_in_a_round(0x0300_0080);
        assert!(other.contains("    for r4 in "), "{other}");
        let bound = calls_through_a_pointer_in_a_round(0x0300_0070);
        assert!(!bound.contains("for "), "{bound}");
        assert!(bound.contains("    loop {"), "{bound}");
    }

    /// A reset calling `f` (0x08000010), `TrySelectRibbonUp`'s shape: it
    /// keeps an 8-byte frame and returns 0 when r0 <= 8 or, past 24, r1 is
    /// 0; otherwise both other paths share a byte store and return 1. The
    /// two `return 0` paths share `mov r0, #0`, which falls into the
    /// epilogue (`add sp`, `pop`; with `store`, `strb r0, [r3]` first).
    /// `f`'s text.
    fn early_return(store: bool) -> String {
        let mut words = [0xE1A0_0000u32; 0x20];
        words[0] = 0xEB00_0002; // bl 0x08000010
        words[1] = 0xEAFF_FFFE; // b .
        words[4] = 0xE92D_4010; // push {r4, lr}
        words[5] = 0xE24D_D008; // sub sp, sp, #8
        words[6] = 0xE350_0018; // cmp r0, #24
        words[7] = 0x8A00_0003; // bhi 0x08000030
        words[8] = 0xE350_0008; // cmp r0, #8
        words[9] = 0x9A00_0008; // bls 0x0800004c
        words[10] = 0xE240_1009; // sub r1, r0, #9
        words[11] = 0xEA00_0003; // b 0x08000040
        words[12] = 0xE351_0000; // cmp r1, #0
        words[13] = 0x0A00_0004; // beq 0x0800004c
        words[14] = 0xE28D_0004; // add r0, sp, #4
        words[15] = 0xEB00_0007; // bl 0x08000060
        words[16] = 0xE5C2_1000; // strb r1, [r2]
        words[17] = 0xE3A0_0001; // mov r0, #1
        words[18] = 0xEA00_0000; // b 0x08000050
        words[19] = 0xE3A0_0000; // mov r0, #0
        let tail: &[u32] = if store {
            &[0xE5C3_0000, 0xE28D_D008, 0xE8BD_8010] // strb r0, [r3]; add sp, sp, #8; pop {r4, pc}
        } else {
            &[0xE28D_D008, 0xE8BD_8010] // add sp, sp, #8; pop {r4, pc}
        };
        words[20..20 + tail.len()].copy_from_slice(tail);
        words[24] = 0xE5C0_1000; // strb r1, [r0]
        words[25] = 0xE12F_FF1E; // bx lr
        let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let l = lift(&rom, "t", &Holes::parse("").unwrap());
        let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
        let f = text
            .find("pub fn x_08000010(")
            .or_else(|| text.find("pub fn f_08000010("))
            .map(|i| &text[i..])
            .expect("f");
        f[..f.find("\n}\n").unwrap()].to_string()
    }

    #[test]
    fn a_short_circuit_read_is_only_on_the_second_path() {
        let words = [
            0xeb00_0000u32, // bl f
            0xeaff_fffe,    // b .
            0xe350_0000,    // f: cmp r0, #0
            0x0a00_0003,    // beq set
            0xe5d1_2000,    // ldrb r2, [r1]
            0xe352_0000,    // cmp r2, #0
            0x0a00_0002,    // beq done
            0xeaff_ffff,    // b set
            0xe3a0_0004,    // set: mov r0, #4
            0xeaff_ffff,    // b done
            0xe5c3_0000,    // done: strb r0, [r3]
            0xe12f_ff1e,    // bx lr
        ];
        let rom: Vec<_> = words.into_iter().flat_map(u32::to_le_bytes).collect();
        let l = lift(&rom, "t", &Holes::parse("").unwrap());
        let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
        let f = text
            .split("pub fn f_08000008(")
            .nth(1)
            .unwrap()
            .split("\n}")
            .next()
            .unwrap();
        assert_eq!(f.matches("ld8(").count(), 1, "{f}");
        assert_eq!(f.matches("st8(").count(), 1, "{f}");
        assert!(f.contains("&&") && !f.contains("break 'b"), "{f}");
        assert!(f.find("&&") < f.find("ld8("), "{f}");
    }

    /// A break to a tail that only returns is that tail, an early return
    /// at the decision; a tail that stores first stays one labelled
    /// block's code, the store printed once after it (the stack
    /// restoration a tail may also hold is
    /// `joins::tests::a_stack_restoring_tail_is_a_return`'s).
    #[test]
    fn a_break_to_the_epilogue_is_an_early_return() {
        let f = early_return(false);
        assert!(!f.contains("break 'b4;"), "{f}");
        assert!(!f.contains("'b4: {"), "{f}");
        let ret0 = f.find("r0 = 0x0u32;\n").expect("the return 0") + 13;
        assert!(f[ret0..].trim_start().starts_with("return r0;"), "{f}");
        let f = early_return(true);
        assert!(f.contains("'b4: {"), "{f}");
        assert!(f.contains("break 'b4;"), "{f}");
        assert_eq!(f.matches("st8(g, r3, r0);").count(), 1, "{f}");
    }

    /// A reset that counts r0 down from 10 in a loop and then spins
    /// prints from its structuring plan: an unlabelled loop and no `match b`,
    /// the countdown a `for` over its range (`native/lift-for-loops`), its
    /// step left out; with `--no-for-loops`, a `loop`.
    #[test]
    fn a_loop_lifts_as_a_rust_loop() {
        const SPIN: u32 = 0xEAFF_FFFE; // b .
        let (reset, m) = countdown(&[SPIN], &Holes::parse("").unwrap());
        assert!(
            reset.contains("    for r0 in (1_u32..=10).rev() {"),
            "{reset}"
        );
        let body = &reset[reset.find("for r0 in ").unwrap()..];
        assert!(!body.contains("continue '"), "{reset}");
        assert!(body.contains("hw::idle(g)?;\n"), "{reset}");
        assert!(!body.contains("r0 = "), "the step is left out: {reset}");
        assert!(!reset.contains("match b"), "{reset}");
        assert_eq!(m.get("functions_in_match"), Some(0));
        assert_eq!(m.get("blocks_structured_pct"), Some(100));
        assert_eq!(m.get("loops_for"), Some(1));
        let old = Holes {
            no_for_loops: true,
            ..Holes::parse("").unwrap()
        };
        let (reset, m) = countdown(&[SPIN], &old);
        assert!(reset.contains("    loop {"), "{reset}");
        assert_eq!(m.get("loops_for"), Some(0));
    }

    /// A pool word pointing at text the map's `[text]` decodes gets the
    /// mod view's note above the statement that uses it (unit
    /// `native/lift-text`); `lines` leaves the comment out, and without
    /// the map the text is the same but for it.
    #[test]
    fn a_constant_pointing_at_text_gets_its_text_as_a_comment() {
        let mut words = [0xE1A0_0000u32; 0x10];
        words[0] = 0xE59F_0010; // ldr r0, =0x08000020
        words[1] = 0xE3A0_1403; // mov r1, #0x03000000
        words[2] = 0xE581_0000; // str r0, [r1]
        words[3] = 0xEAFF_FFFE; // b .
        words[6] = 0x0800_0020;
        let mut rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        rom.truncate(0x20);
        rom.extend(b"HI THERE\xff\0\0\0");
        let sha = crate::names::sha1_hex(&rom);
        let chars: Vec<String> = "HI TER"
            .chars()
            .map(|c| format!("{{ bytes = \"{:02X}\", char = \"{c}\" }}", c as u32))
            .collect();
        let map = format!(
            "[map]\nrom_sha1 = \"{sha}\"\n[data]\n0x08000020 = {{ name = \"sHello\", size = 9 }}\n\
             [text]\nchars = [{}]\n",
            chars.join(", ")
        );
        let names = crate::names::SourceMap::from_texts(&sha, &[&map]).unwrap();
        assert!(names.text.is_some());
        let with = Holes {
            text: Some(std::sync::Arc::new(names)),
            ..Holes::parse("").unwrap()
        };
        // The code's files, and src/text.rs (native/lift-text-editable).
        let text = |h: &Holes| {
            let l = lift(&rom, "t", h);
            let t: String = l
                .files
                .iter()
                .filter(|(p, _)| p != "text.rs")
                .map(|(_, t)| t.as_str())
                .collect();
            let statics = l
                .files
                .iter()
                .find(|(p, _)| p == "text.rs")
                .unwrap()
                .1
                .clone();
            (t, l.metrics, statics)
        };
        let (t, m, statics) = text(&with);
        let (plain, pm, none) = text(&Holes::parse("").unwrap());
        // The string is a static an edit changes; the constant reads it
        // where it is, so it may not grow.
        assert!(
            statics.contains("pub static TEXT_08000020: Text = Text { at: 0x08000020, slot: 9, grow: false, refs: &[0x18], s: \"HI THERE\" };"),
            "{statics}"
        );
        assert!(none.contains("pub static TEXTS: &[&Text] = &[];"), "{none}");
        assert_eq!(
            (m.get("text_statics"), pm.get("text_statics")),
            (Some(1), Some(0))
        );
        let note = format!("{TEXT_NOTE}sHello: \"HI THERE\"");
        let at = t.find(&note).unwrap_or_else(|| panic!("{note} in {t}"));
        let next = t[at..].lines().nth(1).unwrap();
        assert!(next.contains("0x8000020"), "{next}");
        // The note's line, at whatever depth it sits, is all that differs.
        let without: String = t
            .split_inclusive('\n')
            .filter(|l| l.trim() != note)
            .collect();
        assert_eq!(without, plain);
        assert_eq!(m.get("text_notes"), Some(1));
        assert_eq!(pm.get("text_notes"), Some(0));
        assert_eq!(m.get("lines"), pm.get("lines"));
    }

    /// A register local takes its DWARF variable's name where every
    /// access of the register is in the variable's range, and the
    /// parameter its prototype's name where its local is never written
    /// (unit `native/lift-local-names`); a range that misses an access
    /// leaves a comment where it starts, which `lines` leaves out.
    #[test]
    fn register_locals_take_their_dwarf_names_where_liveness_agrees() {
        let mut words = [0xE1A0_0000u32; 0x10];
        words[0] = 0xE3A0_0003; // mov r0, #3
        words[1] = 0xEB00_0001; // bl 0x08000010
        words[2] = 0xEAFF_FFFE; // b .
        words[4] = 0xE1A0_2000; // count: mov r2, r0
        words[5] = 0xE252_2001; // subs r2, r2, #1
        words[6] = 0x1AFF_FFFD; // bne 0x08000014
        words[7] = 0xE3A0_1403; // mov r1, #0x03000000
        words[8] = 0xE581_2000; // str r2, [r1]
        words[9] = 0xE12F_FF1E; // bx lr
        let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let sha = crate::names::sha1_hex(&rom);
        let lifted = |from: u32| {
            let map = format!(
                "[map]\nrom_sha1 = \"{sha}\"\n[functions]\n\
                 0x08000010 = {{ name = \"count\", size = 24, proto = \"void count(u32 k)\" }}\n\
                 [locals]\n0x08000010 = [\n  {{ name = \"left\", reg = 2, from = {from:#010x}, to = 0x08000028, type = \"u32\" }},\n]\n"
            );
            let names = crate::names::SourceMap::from_texts(&sha, &[&map]).unwrap();
            let h = Holes {
                dwarf: Some(std::sync::Arc::new(names)),
                ..Holes::parse("").unwrap()
            };
            let l = lift(&rom, "t", &h);
            let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
            let f = &text[text.find("pub fn f_08000010(").expect("count")..];
            (f[..f.find("\n}\n").unwrap()].to_string(), l.metrics)
        };
        let (f, m) = lifted(0x0800_0010);
        assert!(f.contains("left") && !f.contains("r2"), "{f}");
        assert!(f.contains("k: u32") && !f.contains("r0"), "{f}");
        assert_eq!(
            (m.get("locals_named"), m.get("locals_noted")),
            (Some(2), Some(0))
        );
        // The range starts after the first write: a comment, not a name.
        let (f, m) = lifted(0x0800_0014);
        assert!(f.contains("r2") && !f.contains("let mut left"), "{f}");
        // A read of r2 where its block starts takes the variable's name
        // (native/lift-let-names).
        assert!(f.contains("let left: u32 = r2;"), "{f}");
        assert!(
            f.contains(&format!("{}r2: left", local_names::LOCAL_NOTE)),
            "{f}"
        );
        assert_eq!(
            (m.get("locals_named"), m.get("locals_noted")),
            (Some(1), Some(1))
        );
        let (_, plain) = {
            let l = lift(&rom, "t", &Holes::parse("").unwrap());
            (l.files, l.metrics)
        };
        assert_eq!(m.get("lines"), plain.get("lines"));
        assert_eq!(plain.get("locals_named"), None);
    }

    /// Each source line's first instruction gets the line table's `//
    /// file:line` above its statement (unit `native/lift-line-comments`):
    /// a row repeating the line before it prints nothing, a row with no
    /// file takes its function's; `lines` leaves the comments out, and
    /// without the table the text is the same but for them.
    #[test]
    fn a_source_line_prints_as_a_comment_above_its_statement() {
        let words = [
            0xE3A0_0005u32, // mov r0, #5
            0xE3A0_1403,    // mov r1, #0x03000000
            0xE581_0000,    // str r0, [r1]
            0xE3A0_0006,    // mov r0, #6
            0xE581_0004,    // str r0, [r1, #4]
            0xEAFF_FFFE,    // b .
        ];
        let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let sha = crate::names::sha1_hex(&rom);
        let map = format!(
            "[map]\nrom_sha1 = \"{sha}\"\n[functions]\n\
             0x08000000 = {{ name = \"start\", size = 24, src = \"c/t.c\" }}\n\
             [lines]\n0x08000000 = 3\n0x08000004 = 3\n0x0800000c = \"c/u.h:4\"\n"
        );
        let names = crate::names::SourceMap::from_texts(&sha, &[&map]).unwrap();
        let starts = line_starts(&names);
        assert_eq!(
            starts.into_iter().collect::<Vec<_>>(),
            [
                (0x0800_0000, "c/t.c:3".to_string()),
                (0x0800_000c, "c/u.h:4".to_string())
            ]
        );
        let with = Holes {
            lines: line_starts(&names),
            ..Holes::parse("").unwrap()
        };
        let text = |h: &Holes| {
            let l = lift(&rom, "t", h);
            let t: String = l
                .files
                .iter()
                .filter(|(p, _)| p != "text.rs")
                .map(|(_, t)| t.as_str())
                .collect();
            (t, l.metrics)
        };
        let (t, m) = text(&with);
        let (plain, pm) = text(&Holes::parse("").unwrap());
        for (note, stored) in [("// c/t.c:3", "= 5;"), ("// c/u.h:4", "= 6;")] {
            let at = t.find(note).unwrap_or_else(|| panic!("{note} in {t}"));
            let next = t[at..].lines().nth(1).unwrap();
            assert!(next.contains(stored), "{note} then {next}");
        }
        let stripped: String = t
            .lines()
            .filter(|l| !is_line_note(l))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(stripped, plain);
        assert_eq!(m.get("line_notes"), Some(2));
        assert_eq!(pm.get("line_notes"), Some(0));
        assert_eq!(m.get("lines"), pm.get("lines"));
        assert!(!is_line_note("// sp+8: x") && !is_line_note("// r4: keyInput"));
    }

    /// A source line's comment with nothing under it goes
    /// (readable/lift-empty-source-comments): the earlier of two in a row,
    /// one above a block's `}` (a block marker between is nothing); one
    /// above a statement, or a text note, stays.
    #[test]
    fn a_source_line_comment_with_no_statement_under_it_goes() {
        let t = "fn f() {\n    // c/t.c:3\n    // c/t.c:4\n    let a = 1;\n    if a {\n        \
                 // c/t.c:5\n        g(a);\n        // c/t.c:6\n    } else {\n        \
                 // c/t.c:8\n        pc(0x08000010);\n    }\n    // c/t.c:9\n    \
                 // text: x: \"y\"\n    h(x);\n}\n";
        let want = "fn f() {\n    // c/t.c:4\n    let a = 1;\n    if a {\n        \
                    // c/t.c:5\n        g(a);\n    } else {\n        pc(0x08000010);\n    }\n    \
                    // c/t.c:9\n    // text: x: \"y\"\n    h(x);\n}\n";
        assert_eq!(drop_bare_notes(t), want);
    }

    /// A countdown whose register a block after the loop reads stays a
    /// `loop`: the `for` binding would hide its last value.
    #[test]
    fn a_counter_read_after_its_loop_stays_a_loop() {
        let after = [
            0xEAFF_FFFF, // b 0x08000010, a block of its own
            0xE3A0_1403, // mov r1, #0x03000000
            0xE581_0000, // str r0, [r1]
            0xEAFF_FFFE, // b .
        ];
        let (reset, m) = countdown(&after, &Holes::parse("").unwrap());
        assert!(reset.contains("    loop {"), "{reset}");
        assert_eq!(m.get("loops_for"), Some(0));
    }

    /// A value read from r0 and used once prints inside its use, but not
    /// past a write of r0 between them: there it stays a `let`.
    #[test]
    fn a_single_use_value_prints_inside_its_use_unless_a_write_comes_between() {
        let mut words = [0xE1A0_0000u32; 0x10];
        words[0] = 0xE280_1001; // add r1, r0, #1
        words[1] = 0xE3A0_0000; // mov r0, #0
        words[2] = 0xE3A0_2403; // mov r2, #0x03000000
        words[3] = 0xE582_1000; // str r1, [r2]
        words[4] = 0xE3A0_1000; // mov r1, #0
        words[5] = 0xEB00_0001; // bl 0x08000020 (reads r0)
        words[6] = 0xEAFF_FFFE; // b .
        words[8] = 0xE280_0001; // add r0, r0, #1
        words[9] = 0xE12F_FF1E; // bx lr
        let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let print = |holes: &Holes| {
            let l = lift(&rom, "t", holes);
            let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
            let reset = &text[text.find("pub fn f_08000000(").expect("the reset")..];
            (reset[..reset.find("\n}\n").unwrap()].to_string(), l.metrics)
        };
        let (reset, m) = print(&Holes::parse("").unwrap());
        let sum = reset
            .find(": u32 = r0.wrapping_add(0x1);")
            .unwrap_or_else(|| panic!("r0 + 1 a let: {reset}"));
        // r0's new value, only the call reads, is its argument
        // (native/lift-register-locals).
        let write = reset
            .find("(g, r13, 0x0u32)")
            .unwrap_or_else(|| panic!("r0's new value the call's argument: {reset}"));
        assert!(sum < write, "{reset}");
        // Constants print at their use.
        assert!(!reset.contains(": u32 = 0x"), "{reset}");
        let (old, old_m) = print(&Holes {
            keep_temps: true,
            ..Holes::parse("").unwrap()
        });
        assert!(old.contains(": u32 = 0x"), "{old}");
        assert!(m.get("value_lets") < old_m.get("value_lets"));
    }

    /// `bl 0x08000020`, the start of a function [`jump_into_a_copy`] gives
    /// a load and store of the jump's literal.
    const BL_SHARER: u32 = 0xEB00_0006;

    #[test]
    fn code_in_a_copy_only_jumped_into_takes_the_jumpers_registers() {
        const NOP: u32 = 0xE1A0_0000;
        const SET_R4: u32 = 0xE3A0_4402; // mov r4, #0x02000000
        let text = |hs: Vec<Hole>| hs.iter().map(|h| h.to_string()).collect::<Vec<_>>();
        // The jumper sets r4, and no word but the jump's literal holds the
        // copy's address: no pointer call reaches it.
        assert_eq!(
            text(jump_into_a_copy(SET_R4, NOP, false)),
            Vec::<String>::new()
        );
        // A pointer may call it: r4 zeroed.
        let hs = text(jump_into_a_copy(SET_R4, NOP, true));
        assert!(
            hs.iter().any(|h| h.contains("reads r4-r11 at entry: r4")),
            "{hs:?}"
        );
        // The literal stored too (`str r3, [r0]`): the address escapes.
        let hs = text(jump_into_a_copy(SET_R4, 0xE580_3000, false));
        assert!(
            hs.iter().any(|h| h.contains("reads r4-r11 at entry: r4")),
            "{hs:?}"
        );
        // Another function loads the same pool entry and stores it: the
        // literal isn't the jump's alone (the jumper sets r4 just before
        // the jump, so only the pointer call zeroes it).
        let hs = text(jump_into_a_copy(BL_SHARER, SET_R4, false));
        assert!(
            hs.iter().any(|h| h.contains("reads r4-r11 at entry: r4")),
            "{hs:?}"
        );
        // The jumper handing on the r4 it came with takes it from its
        // callers: `a_jump_into_a_copy_passes_what_the_copy_reads`.
    }

    /// A function at 0x08000010 that jumps into a copy at 0x03000000
    /// (`ldr r3, =0x03000000; bx r3`) reading r4 as it came, `bl`ed by
    /// the reset after `set` (and through a pointer too, its key a ROM
    /// word, where `pointer`): the hard holes.
    fn jump_with_callers_regs(set: u32, pointer: bool) -> Vec<String> {
        let mut words = vec![0xE1A0_0000u32; 0x48];
        words[0] = set;
        words[1] = 0xEB00_0001; // bl 0x08000010
        words[2] = 0xEAFF_FFFE; // b .
        words[4] = 0xE59F_3008; // ldr r3, [pc, #8]: the word at 0x20
        words[6] = 0xE12F_FF13; // bx r3
        words[8] = 0x0300_0000;
        words[9] = if pointer { 0x0800_0010 } else { 0 };
        words[0x40] = 0xE594_0000; // ldr r0, [r4]
        words[0x41] = 0xE12F_FF1E; // bx lr
        let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let mut holes = Holes::parse(
            "[[copy]]\nsrc = 0x08000100\ndst = 0x03000000\nlen = 8\nroots = [0x03000000]\nwhy = \"t\"\n",
        )
        .unwrap();
        holes.holes_only = true;
        // The ROM never makes its copy, which the patch run would take
        // for code patched to IWRAM's zeroes ([`crate::patches`]).
        holes.patches_ignored = true;
        lift(&rom, "t", &holes)
            .holes
            .iter()
            .map(|h| h.to_string())
            .collect()
    }

    /// A jump into another context's function passes it every register:
    /// the jumper takes what the target reads as it came from its callers,
    /// as a tail call's caller does (native/ram-jump-passes-regs).
    #[test]
    fn a_jump_into_a_copy_passes_what_the_copy_reads() {
        const SET_R4: u32 = 0xE3A0_4402; // mov r4, #0x02000000
        // Its caller sets r4 and calls it directly: no hole.
        assert_eq!(jump_with_callers_regs(SET_R4, false), Vec::<String>::new());
        // A pointer may call it, with r4 zeroed: the read is hard, its.
        let hs = jump_with_callers_regs(SET_R4, true);
        assert!(
            hs.iter().any(|h| h.contains("hard hole in f_08000010")
                && h.contains("reads r4-r11 at entry: r4, which 0x03000000 takes")),
            "{hs:?}"
        );
        assert!(
            !hs.iter().any(|h| h.contains("another code context's")),
            "{hs:?}"
        );
    }

    /// A ROM whose reset sets r4 (`set`) and calls 0x08000010, which
    /// jumps into an IWRAM copy at 0x03000000: `push {lr}; ldr r1, =K;
    /// mov lr, pc; bx r1; pop {pc}`, K = 0x08000030 the ROM's `ldr r0,
    /// [r4]; bx lr`, which reads r4 as it came. `takes`: whether the
    /// holes file names the copy's call (at 0x0300000c) as reaching K.
    /// The holes, and the copy's text.
    fn copy_calls_rom_taker(set: u32, takes: bool) -> (Vec<String>, String) {
        let mut words = vec![0xE1A0_0000u32; 0x48];
        words[0] = set;
        words[1] = 0xEB00_0001; // bl 0x08000010
        words[2] = 0xEAFF_FFFE; // b .
        words[4] = 0xE59F_3008; // ldr r3, [pc, #8]: the word at 0x20
        words[6] = 0xE12F_FF13; // bx r3
        words[8] = 0x0300_0000;
        words[12] = 0xE594_0000; // 0x08000030: ldr r0, [r4]
        words[13] = 0xE12F_FF1E; // bx lr
        words[0x40] = 0xE52D_E004; // 0x03000000: push {lr}
        words[0x41] = 0xE59F_1008; // ldr r1, [pc, #8]: the word at 0x03000014
        words[0x42] = 0xE1A0_E00F; // mov lr, pc
        words[0x43] = 0xE12F_FF11; // bx r1
        words[0x44] = 0xE49D_F004; // pop {pc}
        words[0x45] = 0x0800_0030;
        let rom: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let mut file = String::from(
            "[[copy]]\nsrc = 0x08000100\ndst = 0x03000000\nlen = 0x18\nroots = [0x03000000]\nwhy = \"t\"\n\
             [[roots]]\nkeys = [0x08000030]\nwhy = \"t\"\n",
        );
        if takes {
            file.push_str("[[takes]]\nentry = 0x08000030\nsites = [0x0300000c]\nwhy = \"t\"\n");
        }
        // The ROM never makes its copy ([`jump_into_a_copy`]).
        let holes = Holes {
            patches_ignored: true,
            ..Holes::parse(&file).unwrap()
        };
        let l = lift(&rom, "t", &holes);
        let text: String = l.files.iter().map(|(_, t)| t.as_str()).collect();
        let copy = text
            .find("pub fn x_03000000(")
            .or_else(|| text.find("pub fn f_03000000("))
            .map(|i| &text[i..])
            .map(|t| t[..t.find("\n}\n").unwrap()].to_string())
            .expect("the copy");
        (l.holes.iter().map(|h| h.to_string()).collect(), copy)
    }

    /// A `[[takes]]` site in one code context, an IWRAM copy, reaching a
    /// taker in another, the ROM, passes its registers: the copy takes
    /// them in turn from its jumper, which takes them from the reset,
    /// which sets them (native/lift-takes-across-copies).
    #[test]
    fn a_takes_site_passes_into_another_context() {
        const SET_R4: u32 = 0xE3A0_4402; // mov r4, #0x02000000
        let (hs, copy) = copy_calls_rom_taker(SET_R4, true);
        assert_eq!(hs, Vec::<String>::new());
        assert!(
            copy.contains("x_08000030(g, Regs { r: [r0, r1, r2, r3, r4,"),
            "{copy}"
        );
        // Unnamed, the pointer call zeroes r4: a hole.
        let (hs, _) = copy_calls_rom_taker(SET_R4, false);
        assert!(!hs.is_empty(), "{hs:?}");
    }

    #[test]
    fn each_function_keeps_only_the_entries_something_calls() {
        let e = |k: u32, shaped: bool| Entries {
            adapter: if shaped {
                format!("pub fn a_{k:08x}() {{ f_{k:08x}() }}\n")
            } else {
                String::new()
            },
            keep_x: format!("pub fn f_{k:08x}() {{ x_{k:08x}() }}\npub fn x_{k:08x}() {{\n"),
            no_x: format!("pub fn f_{k:08x}() {{\n"),
            taker: false,
        };
        // 1 falls into 2; 3 is reached by a pointer; 4 is called by name
        // by a stand-in (5); 6 has a name.
        let entries: BTreeMap<u32, Entries> = [1, 2, 3, 4, 6]
            .map(|k| (k, e(k, true)))
            .into_iter()
            .collect();
        let mut out: Vec<(u32, String)> = [1, 2, 3, 4, 6]
            .map(|k| {
                let body = if k == 1 {
                    "    x_00000002()\n}\n"
                } else {
                    "}\n"
                };
                (k, format!("{}{body}", entries[&k].all()))
            })
            .into_iter()
            .collect();
        out.push((5, "pub fn f_00000005() { a_00000004() }\n".into()));
        let reach = BTreeSet::from([3]);
        let named = BTreeMap::from([(6, "named".to_string())]);
        let extra = one_entry(&mut out, &entries, &reach, &named);
        let text = |k: u32| out.iter().find(|(o, _)| *o == k).unwrap().1.clone();
        assert_eq!(text(1), "pub fn f_00000001() {\n    x_00000002()\n}\n");
        assert_eq!(text(2), format!("{}}}\n", entries[&2].keep_x));
        assert_eq!(
            text(3),
            format!("{}{}}}\n", entries[&3].adapter, entries[&3].no_x)
        );
        assert_eq!(
            text(4),
            format!("{}{}}}\n", entries[&4].adapter, entries[&4].no_x)
        );
        assert_eq!(text(6), format!("{}}}\n", entries[&6].keep_x));
        assert_eq!(extra, 4);
    }

    #[test]
    fn a_function_exits_through_a_wait_or_a_callee_that_can() {
        let out = vec![
            (
                1,
                "r0 = f_00000002(g, r13, x(1))?; f_00000003(g)?;".to_string(),
            ),
            (2, "bank_sp(g, r13); hw::idle(g)?;".to_string()),
            (3, "r0 = f_00000004(g, r13)?;".to_string()),
            (4, "Ok(r0)".to_string()),
            // A tail call of one that can exit, and one that sets lr.
            (5, "return f_00000002(g, r13);".to_string()),
            (6, "r0 = { g.lr = r14; f_00000004(g, r13) }?;".to_string()),
            // A stand-in, and a call through an adapter.
            (7, "f_00000004(g, sp, a)".to_string()),
            (8, "a_00000004(g, sp, a)?;".to_string()),
            // A tail call through a pointer, and of one that can't exit.
            (
                9,
                "return call_fn(g, r0, r13, [r0, r1, r2, r3]);".to_string(),
            ),
            (10, "return f_00000004(g, r13);".to_string()),
        ];
        // 2 waits, 1 and 5 call it; 7 is forced, 8 calls an adapter, 9
        // returns `call_fn`'s `Result`.
        assert_eq!(
            cannot_exit(&out, &BTreeSet::from([7])),
            BTreeSet::from([3, 4, 6, 10])
        );
    }

    #[test]
    fn a_function_that_cannot_exit_returns_its_value() {
        let mut out = vec![
            (
                1,
                "pub fn f_00000001(g: &mut Game, r13: u32) -> Result<(u32, u32), Exit> {\n    \
                 r0 = f_00000002(g, r13)?;\n    return Ok((r0, f(r1)));\n}\n"
                    .to_string(),
            ),
            (
                3,
                "pub fn a_00000003(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> { let [mut r0, mut r1, mut r2, mut r3] = a; r0 = f_00000003(g, sp)?; Ok([r0, r1, r2, r3]) }\n\
                 pub fn f_00000003(g: &mut Game, sp: u32) -> Result<u32, Exit> { x_00000003(g, Regs::call(sp, [0, 0, 0, 0])) }\n\
                 pub fn x_00000003(g: &mut Game, s: Regs) -> Result<u32, Exit> {\n    \
                 hw::idle(g)?; r0 = { g.lr = r14; f_00000001(g, r13) }?;\n    return f_00000002(g, r13);\n}\n"
                    .to_string(),
            ),
            (7, "    f_00000001(g, sp, a)?;\n    f_00000002(g, sp, a)\n".to_string()),
        ];
        no_result(&mut out, &BTreeSet::from([1, 2]));
        assert_eq!(
            out[0].1,
            "pub fn f_00000001(g: &mut Game, r13: u32) -> (u32, u32) {\n    \
             r0 = f_00000002(g, r13);\n    return (r0, f(r1));\n}\n"
        );
        assert!(out[1].1.contains("r0 = f_00000003(g, sp)?; Ok("));
        assert!(out[1].1.contains("-> Result<u32, Exit> { x_00000003"));
        assert!(
            out[1]
                .1
                .contains("r0 = { g.lr = r14; f_00000001(g, r13) };")
        );
        assert!(out[1].1.contains("return Ok(f_00000002(g, r13));"));
        assert_eq!(
            out[2].1,
            "    f_00000001(g, sp, a);\n    Ok(f_00000002(g, sp, a))\n"
        );
        assert!(!returns_result(&out[0].1, 1));
        assert!(returns_result(&out[1].1, 3));
    }

    #[test]
    fn dense_ids_go_to_functions_every_read_address_of_which_is_proven() {
        // A's two words and C's word and constant are proven; B's word
        // isn't, so its constant stays a key too; A's unread word at 0x10
        // stays a key and stops nothing.
        let (a, b, c) = (0x0800_0101u32, 0x0800_0201u32, 0x0800_0301u32);
        let rom: Vec<u8> = [a, a, b, c, a]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        let mut flow = fnref::Flow {
            read: [0x0800_0000, 0x0800_0004, 0x0800_0008, 0x0800_000c].into(),
            ..Default::default()
        };
        flow.holes.insert(
            fnref::Origin::Word(0x0800_0008),
            (0x0800_0100, fnref::Why::Arithmetic),
        );
        flow.consts.insert(fnref::Origin::Code(0x0800_0101, 3), c);
        flow.consts.insert(fnref::Origin::Code(0x0800_0201, 1), b);
        let words = (0..5u32)
            .map(|i| (0x0800_0000 + 4 * i, ([a, a, b, c, a][i as usize], false)))
            .collect();
        let d = dense_ids(&flow, &words, &[], &rom, &Holes::default());
        assert_eq!(d.ids, [(a, 1), (c, 2)].into());
        assert_eq!(
            d.words,
            [(0x0800_0000, 1), (0x0800_0004, 1), (0x0800_000c, 2)].into()
        );
        assert_eq!(d.at, [((0x0800_0101, 3), 2)].into());
        assert_eq!(d.left, 3);
        // A key a stand-in names stays one; an unsettled flow makes none.
        let mut h = Holes::default();
        h.standins.insert(
            0x0800_0400,
            ("call_fn(g, 0x08000101, sp, a)".into(), "".into()),
        );
        assert_eq!(dense_ids(&flow, &words, &[], &rom, &h).ids, [(c, 1)].into());
        flow.unsettled = true;
        assert!(
            dense_ids(&flow, &words, &[], &rom, &Holes::default())
                .ids
                .is_empty()
        );
    }

    #[test]
    fn a_flow_that_did_not_settle_gives_no_callee_sets() {
        let mut flow = fnref::Flow::default();
        flow.sites.insert(
            0x0800_0100,
            fnref::Site {
                callees: [0x0800_0201].into(),
                complete: true,
                tail: false,
                lost: None,
            },
        );
        assert_eq!(complete_sets(&flow).len(), 1);
        flow.unsettled = true;
        assert!(complete_sets(&flow).is_empty());
    }

    #[test]
    fn a_complete_callee_set_passes_what_its_callees_read() {
        let sh = |params, results| Some(Shape { params, results });
        // f reads r0 and gives r0; g reads r1 and gives r0 and r2. The
        // call passes r0, r1, and r2, which f leaves as it came while g
        // changes it; it takes back r0 and r2, and r3 stays the caller's.
        let shapes = |c: u32| match c {
            1 => sh(0b0001, 0b0001),
            2 => sh(0b0010, 0b0101),
            _ => None,
        };
        assert_eq!(site_args(&[1, 2].into(), shapes), (0b0111, 0b0101));
        // Every callee gives r0 back: it isn't passed for that.
        assert_eq!(site_args(&[1].into(), shapes), (0b0001, 0b0001));
        // A four-register callee: all four, both ways.
        assert_eq!(site_args(&[1, 3].into(), shapes), (0xf, 0xf));
        assert_eq!(
            call_fn_text("k", 0b0011, 0b0001),
            "{ let o = call_fn(g, k, r13, [r0, r1, 0, 0])?; r0 = o[0]; }"
        );
        assert_eq!(
            call_fn_text("k", 0xf, 0xf),
            "[r0, r1, r2, r3] = call_fn(g, k, r13, [r0, r1, r2, r3])?;"
        );
        // Nothing back (each callee leaves only its lr in r0).
        assert_eq!(
            call_fn_text("k", 0b0001, 0),
            "{ call_fn(g, k, r13, [r0, 0, 0, 0])?; }"
        );
    }

    #[test]
    fn the_reset_and_installed_irq_handlers_print_their_psr_ops() {
        let p = PsrFns {
            wrappers: BTreeSet::from([0x0300_0c7c, 0x0800_0104]),
        };
        assert_eq!(p.place(RESET), Some(PsrPlace::Boot));
        assert_eq!(p.place(0x0800_0104), Some(PsrPlace::Wrapper));
        assert_eq!(p.place(0x0300_0c7c), Some(PsrPlace::Wrapper));
        // A critical section's elsewhere stays a hole.
        assert_eq!(p.place(0x0800_2728), None);
    }

    #[test]
    fn holes_file_parses_a_standins_proto() {
        let t = "[[standin]]\nentry = 0x0800017d\nwhy = \"w\"\ncode = \"\"\nproto = true\n";
        assert!(
            Holes::parse(t)
                .unwrap()
                .standin_protos
                .contains(&0x0800_017d)
        );
        assert!(Holes::parse(&t.replace("true", "1")).is_err());
    }

    #[test]
    fn holes_file_parses_a_standins_check() {
        let t = "[[standin]]\nentry = 0x0800017d\nwhy = \"w\"\ncode = \"\"\ncheck = { seed = 7, digest = \"00ff\" }\n";
        let h = Holes::parse(t).unwrap();
        assert_eq!(
            h.checks[&0x0800_017d],
            FnCheck {
                seed: 7,
                runs: 2000,
                digest: Some(0xFF)
            }
        );
        assert!(Holes::parse(&t.replace("\"00ff\"", "\"zz\"")).is_err());
        assert!(Holes::parse(&t.replace("seed = 7", "seed = \"7\"")).is_err());
    }

    #[test]
    fn prefix_fn_renames_one_functions_entries() {
        let t = "pub fn f_08000100(g: &mut Game) { x_08000100(g) }\npub fn x_08000100(g: &mut Game) { x_08000100(g); ax_08000100(g); x_081000100; f_08000100(g) }\n";
        assert_eq!(
            prefix_fn(t, 0x0800_0100, "ref_"),
            "pub fn ref_f_08000100(g: &mut Game) { ref_x_08000100(g) }\npub fn ref_x_08000100(g: &mut Game) { ref_x_08000100(g); ax_08000100(g); x_081000100; f_08000100(g) }\n"
        );
    }

    #[test]
    fn holes_file_parses_standins_and_jumps() {
        let h = Holes::parse(
            r#"
[[standin]]
entry = 0x03000000
why = "the IRQ wrapper"
code = '''
pub fn f_03000000() {}
'''

[[jump]]
at = 0x08001234
targets = [0x08001240, 0x08001251]
why = "a table"
"#,
        )
        .unwrap();
        assert_eq!(h.standins[&0x0300_0000].1, "the IRQ wrapper");
        assert!(h.standins[&0x0300_0000].0.contains("f_03000000"));
        assert!(h.lr.is_empty());
        assert_eq!(h.jumps[&0x0800_1234].0, vec![0x0800_1240, 0x0800_1251]);
        let yield_ = "[[standin]]\nentry = 0x080001a1\nwhy = \"a yield\"\ncode = \"\"\nlr = ";
        let h = Holes::parse(&format!("{yield_}true\n")).unwrap();
        assert_eq!(h.lr, BTreeSet::from([0x0800_01a1]));
        assert!(Holes::parse(&format!("{yield_}1\n")).is_err());
        let h = Holes::parse(
            "[[copy]]\nsrc = 0x08000104\ndst = 0x03000c7c\nlen = 0x230\nroots = [0x03000c7c, 0x03000d84]\nwhy = \"seen\"\n",
        )
        .unwrap();
        assert_eq!(
            h.copies_seen,
            vec![SeenCopy {
                src: 0x0800_0104,
                dst: 0x0300_0c7c,
                len: 0x230,
                roots: vec![0x0300_0c7c, 0x0300_0d84],
                why: "seen".into(),
            }]
        );
        assert!(Holes::parse("[[copy]]\nsrc = 0x08000104\nwhy = \"x\"\n").is_err());
        let h = Holes::parse(
            "[[stack]]\nstart = 0x0203bee0\nend = 0x0203ffe0\nwhy = \"task stacks\"\n",
        )
        .unwrap();
        assert_eq!(
            h.stacks,
            vec![SeenStack {
                start: 0x0203_bee0,
                end: 0x0203_ffe0,
                why: "task stacks".into(),
            }]
        );
        assert!(Holes::parse("[[stack]]\nstart = 0x10\nend = 0x10\nwhy = \"x\"\n").is_err());
        assert!(Holes::parse("[[stack]]\nstart = 0x10\nwhy = \"x\"\n").is_err());
        // Garbage: RAM the game never reads, inside EWRAM or IWRAM.
        let h =
            Holes::parse("[[garbage]]\nstart = 0x02020000\nend = 0x02020002\nwhy = \"padding\"\n")
                .unwrap();
        assert_eq!(
            h.garbage,
            vec![SeenGarbage {
                start: 0x0202_0000,
                end: 0x0202_0002,
                why: "padding".into(),
            }]
        );
        assert!(h.stacks.is_empty());
        assert!(
            Holes::parse("[[garbage]]\nstart = 0x08000000\nend = 0x08000002\nwhy = \"x\"\n")
                .is_err()
        );
        assert!(
            Holes::parse("[[garbage]]\nstart = 0x0203fffe\nend = 0x03000002\nwhy = \"x\"\n")
                .is_err()
        );
        assert!(
            Holes::parse("[[garbage]]\nstart = 0x02000002\nend = 0x02000002\nwhy = \"x\"\n")
                .is_err()
        );
        let h = Holes::parse("[[open_bus]]\nat = 0x0803500c\nwhy = \"no room\"\n").unwrap();
        assert_eq!(h.open_bus[&0x0803_500c], "no room");
        assert!(Holes::parse("[[open_bus]]\nwhy = \"x\"\n").is_err());
        let twice = "[[open_bus]]\nat = 0x10\nwhy = \"x\"\n";
        assert!(Holes::parse(&format!("{twice}{twice}")).is_err());
        // Roots: function starts only data reaches, one why for the list.
        let h = Holes::parse("[[roots]]\nkeys = [0x080a0b21, 0x080a0c01]\nwhy = \"tilesets\"\n")
            .unwrap();
        assert_eq!(h.roots.len(), 2);
        assert_eq!(h.roots[&0x080a_0c01], "tilesets");
        assert!(Holes::parse("[[roots]]\nkeys = [0x03000001]\nwhy = \"x\"\n").is_err());
        assert!(Holes::parse("[[roots]]\nkeys = [0x08000001, 0x08000001]\nwhy = \"x\"\n").is_err());
        assert!(Holes::parse("[[roots]]\nwhy = \"x\"\n").is_err());
        let h = Holes::parse(
            "[[takes]]\nentry = 0x08000015\nsites = [0x08000006, 0x08000020]\nwhy = \"its caller's r5\"\n",
        )
        .unwrap();
        assert_eq!(h.takes[&0x0800_0015].0, vec![0x0800_0006, 0x0800_0020]);
        assert!(Holes::parse("[[takes]]\nentry = 0x08000015\nwhy = \"no sites\"\n").is_err());
        // No sites: code only jumped into.
        let h = Holes::parse("[[takes]]\nentry = 0x08000015\nsites = []\nwhy = \"jumped into\"\n")
            .unwrap();
        assert!(h.takes[&0x0800_0015].0.is_empty());
        assert_eq!(
            taking(0x0800_0015, 0b10_0010, false),
            "x_08000015(g, Regs { r: [r0, r1, r2, r3, 0, r5, 0, 0, 0, r9, 0, 0, 0, r13, RET], f: [false; 4] })"
        );
        assert!(Holes::parse("[[nothing]]\nx = 1\n").is_err());
        assert!(Holes::parse("[[standin]]\nwhy = \"no entry\"\n").is_err());
        // What a stand-in passes sp on to (native/lift-frame-exact-irq-reach).
        let hs = Holes::parse(
            "[[standin]]\nentry = 0x030016c5\nwhy = \"w\"\ncode = \"\"\nsp_to = [0x08057f7d]\n",
        )
        .unwrap();
        assert_eq!(hs.sp_to.get(&0x030016c5), Some(&vec![0x08057f7d]));
        assert!(
            Holes::parse("[[standin]]\nentry = 1\nwhy = \"w\"\ncode = \"\"\nsp_to = 2\n").is_err()
        );
        assert_eq!(h.skip_fn_flow, None);
        let h = Holes::parse("skip_fn_flow = \"too slow\"\n").unwrap();
        assert_eq!(h.skip_fn_flow.as_deref(), Some("too slow"));
        assert!(Holes::parse("skip_fn_flow = true\n").is_err());
        // The allocators (native/fnref-heap-sites): a list of keys.
        let h = Holes::parse("allocators = [0x08000291, 0x080002ed]\n").unwrap();
        assert_eq!(h.allocators, BTreeSet::from([0x0800_0291, 0x0800_02ed]));
        assert!(Holes::parse("allocators = 3\n").is_err());
    }

    #[test]
    fn pure_ops_print_as_rust() {
        let v = ValueId;
        let expr = |op: &Op| super::expr(op, &super::v, &super::v);
        assert_eq!(expr(&Op::Const(0x1234)), "0x1234u32");
        assert_eq!(
            expr(&Op::Bin(BinOp::Sub, v(1), v(2))),
            "v1.wrapping_sub(v2)"
        );
        assert_eq!(expr(&Op::TestBit { v: v(3), n: 31 }), "(v3 >> 31) & 1 != 0");
        assert_eq!(
            expr(&Op::Shift {
                kind: ShiftType::Asr,
                v: v(4),
                amount: v(5)
            }),
            "prim::shift(ShiftType::Asr, v4, v5, false).0"
        );
    }

    /// A `for`'s body that still scales its variable, by name or a `let`
    /// of it, counts; one that only adds to it or names it as an index
    /// doesn't (native/lift-for-index).
    #[test]
    fn counter_arith_finds_a_scaled_variable() {
        assert!(counter_arith("    let v3: u32 = r4 << 2;\n", 4));
        assert!(counter_arith(
            "    let v1: u32 = r4;\n    x = (v1 << 1).wrapping_add(v1);\n",
            4
        ));
        assert!(counter_arith(
            "    x = 0x64u32.wrapping_mul(r8).wrapping_add(0x20244ec);\n",
            8
        ));
        assert!(!counter_arith(
            "    x = r14 << 2;\n    y = r4.wrapping_add(0x1);\n",
            4
        ));
        assert!(!counter_arith(
            "    g.get(Ref::<[u16; 12]>::new(r6).idx(r4));\n",
            4
        ));
    }
}
