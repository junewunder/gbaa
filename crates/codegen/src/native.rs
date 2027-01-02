// Condemned: the new lifter (crates/lifter) replaces this; issue #185 deletes it. Only fix bugs.
//! The stage-A lifter (`docs/native-port-design.md`, sections 1-6, stage
//! A; unit `native/lift-stage-a`): a whole program printed from the IR as
//! plain Rust over byte RAM and the hardware library, with no `Machine`,
//! no CPU, no cycles.
//!
//! **Map.** This file holds the module list, the prelude's text and the
//! notes a printed line can carry; the lifter is in the modules under
//! `native/`. Those marked † are parts of one whole, split so that changes
//! to different parts don't meet in one file: each starts `use super::*`,
//! and this file imports each one's names for the rest, so an item is
//! found from any of them wherever it lives. In the order a lift runs
//! (how a concern owned elsewhere works is that module's doc):
//!
//! 1. The prelude: [`PRELUDE`] (`native/prelude.rs`, hand-written, in
//!    every lifted crate) and [`prelude`], which swaps in
//!    `native/prelude_packed.rs` at `--layout packed`; `BIOS`, the
//!    `swi`s it has.
//! 2. `holes` †, the holes file and the lift's output: [`Holes`]
//!    (stand-ins, jump targets, `[[copy]]`s as [`SeenCopy`], names, the
//!    planted controls' and old behaviours' flags), [`Hole`], [`Lifted`].
//! 3. `driver` †: [`lift`], in its order: discovery's gaps decoded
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
//!    the [`metrics`]. What it calls: `contexts` † (each context's `Code`,
//!    shapes and block edges, and what contexts pass each other),
//!    `addr_flow` † (the function-address flow, dense IDs, callee sets),
//!    `report` † (`Soft` and the report's texts), `fn_check_text` † (the
//!    function check's crate).
//! 4. `FnPrinter`, one function's Rust, its methods by concern:
//!    - `printer` †: `print` (signature, locals, the block loop, and
//!      `unpack`: the extended entry's registers its code reads as they
//!      came) and the passes over the printed text;
//!    - `entry` †: the entries and wrappers above the body (`entries`),
//!      signatures from a [`Shape`] (`plain`, `ret_ty`, `tuple`, `lhs`,
//!      `args`), and the passes over every function's entries
//!      ([`no_result`], [`one_entry`]);
//!    - `facts` †: `dead_writes` (liveness: the writes left out, and those
//!      only their block reads, printed as `let`s that `reg` reads), field
//!      types and bases, `redundant_banks`;
//!    - `structure` †: the structuring plan's blocks, labels, arms and
//!      `switch` trees; `loops` †: its loops that print as `for`;
//!    - `stmts` †: `block` (a block's IR as statements: memory accesses,
//!      typed fields via `typed_as`, `bank_sp(g, r13)` before I/O stores
//!      but where the bank already holds it; `used` drops what nothing
//!      printed needs);
//!    - `accesses` †: where each access goes and its address's text;
//!      `count` tallies each for the metrics; `dead_addresses`;
//!    - `exprs` †: IR to Rust (`expr`, `konst`, `pure`, `v`, `flag`,
//!      `shift`), and which values print inside their use; `families` †:
//!      constants by name; `words` †: the names a text reads and writes;
//!    - `slots` †: stack locals (`local`, `declare_locals`, `flush`) and
//!      their text (`local_addr`, `local_read`, `local_write`);
//!    - `calls` †: `goto`, `fall_into`, `call`, `call_then`, `tail`, `ret`,
//!      `call_fn`, division; `exit_code` †: `exit` (branches, calls by
//!      value, `swi`, idle and spin loops) and `dyn_targets` (a jump by
//!      value's known targets).
//! 5. `tests`: the tests of the parts marked †.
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
//!   ([`crate::plan`], as the play build's structured codegen has it; unit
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

mod accesses;
mod addr_flow;
pub mod aligned;
pub mod arm_values;
pub mod banks;
pub mod bitfields;
pub mod bounds;
mod calls;
pub mod casts;
mod chains;
pub mod clones;
pub mod collapse;
pub mod cond;
mod contexts;
pub mod counted;
pub mod cut;
mod driver;
mod entry;
mod exit_code;
mod exprs;
mod facts;
mod families;
pub mod field_base;
pub mod fields;
pub mod find_field;
pub mod find_route;
pub mod flag_gives;
pub mod fn_check_names;
mod fn_check_text;
pub mod fnref;
pub mod fold;
pub mod frame;
pub mod globals;
pub mod heap;
pub mod helpers;
mod holes;
pub mod indent;
pub mod joins;
pub mod lent_types;
pub mod lift_check;
pub mod live;
pub mod local_names;
pub mod longjmp;
mod loops;
pub mod metrics;
pub mod modules;
pub mod named;
pub mod narrow;
pub mod param_copies;
pub mod pass_cache;
pub mod pc_marks;
mod printer;
pub mod protos;
pub mod proven_types;
pub mod ref_binds;
pub mod ref_params;
pub mod ref_results;
pub mod reg_facts;
pub mod reg_split;
mod regions;
mod report;
pub mod rom_data;
pub mod shape;
pub mod signed;
mod slots;
mod stack_cursor;
mod stmts;
mod structure;
pub mod switch;
mod syntax;
mod temps;
pub mod text_statics;
pub mod unread;
pub mod value_names;
mod words;
pub mod writes;

#[cfg(test)]
mod tests;

use accesses::*;
pub use addr_flow::*;
use calls::*;
pub(crate) use contexts::*;
pub use driver::*;
use entry::*;
use exit_code::*;
use exprs::*;
use facts::*;
use families::*;
use fn_check_text::*;
pub use holes::*;
use loops::*;
use printer::*;
use report::*;
use slots::*;
use structure::*;
pub(crate) use words::*;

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
fn is_line_note(l: &str) -> bool {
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
