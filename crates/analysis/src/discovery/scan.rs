//! The ROM pointer scan (decision 5d): every four-byte window that
//! points into ROM, outside code and tables found already, is a candidate
//! function start, Thumb if the word is odd and ARM if it is 4-aligned.
//!
//! **Validation** ([`validate`]) decodes forward from the candidate,
//! following fallthrough and direct branches, as Ghidra's
//! `checkValidSubroutine` does (`docs/research/discovery-prior-art.md`). It
//! must reach a return (a pop through sp, `bx lr`, a `bx rN` through the
//! `mov rN, lr` it opens with, as m4a's command routines do), an indirect jump
//! after a few instructions (a switch whose cases hold the returns), or,
//! after a `push {…, lr}`, loop forever with every path closed (a task run
//! as a coroutine),
//! without running into a known literal pool or table, out of ROM, or into
//! code found already other than at one of its instruction starts in the
//! same instruction set. A body that only runs into a function start
//! found already validates if code loads the candidate or a table holds it
//! next to a known start (m4a's `ply_patt`, a branch into `ply_goto`), and so does one
//! opening with `push {…, lr}` whose only way on is an indirect jump after a
//! `bl` (a task that calls its setup, then switches on its state). Undefined instructions, lone halves of a Thumb
//! `bl`, BIOS calls that don't exist, long runs of one word, instructions
//! no game runs (user-bank `ldm`, an `ldm` or `stm` of no registers), Thumb shifts by 32 (a ROM pointer's
//! upper half), a Thumb `bx` to a register last set by a shift left
//! ([`shifted_bx`]) or through the value it had on entry ([`entry_bx`]),
//! and a first instruction that is
//! conditional or pops fail it. An ARM body must be mostly unconditional.
//! Then the value-set analysis from the candidate must return with sp
//! where it started: data decoded as code usually pops its caller's frame.
//!
//! An ARM candidate heading an embedded GBA program (the Nintendo logo
//! after its first word, [`embedded_image`]) isn't one: that code runs
//! from where it is loaded, often another GBA.
//!
//! **Ranking.** A `push {…, lr}` prologue only ranks candidates: it scores
//! 4, being loaded from a literal pool by code found, sitting next to a
//! known function start in a table (or beside another Thumb pointer, two
//! words from one: a table of structs of two function pointers and a word
//! of data; or in a column of starts, one record of two to eight words
//! from one and two from another: [`column`]; or in a run of Thumb
//! pointers whose base code loads: [`based`]) or being a constant getter (pool
//! loads, then `bx lr`: [`getter`]) scores 2, and more than one word
//! pointing there scores 1. Only aligned references count toward
//! [`MIN_SCORE`]. Below that threshold, take an isolated aligned pointer
//! to a leaf (a callback in a static struct), or an unaligned pointer near
//! another function pointer (a bytecode stream). Both need a function
//! boundary and strict validation, even after calls. A batch takes
//! candidates best first and drops any whose body overlaps one taken
//! already, other than at a shared instruction start.
//!
//! A candidate at an instruction start of code found already (reached by
//! `b`, never as a function) is taken only if code loads its address from
//! a pool and the code before it doesn't run into it: other words pointing
//! into a function's middle are usually unresolved jump tables or data.

use std::collections::{BTreeMap, HashMap, HashSet};

use rayon::prelude::*;

use armv4t::decode::{Cond, Instr, Reg};

use super::View;
use crate::program::{Insn, Program, ROM_BASE};
use crate::vsa::exec::writes_pc;
use crate::vsa::func::{Ctl, classify};

/// The most instructions a candidate's body may have.
pub const BODY_MAX: usize = 16_384;

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Stats {
    /// Scan batches run.
    pub batches: usize,
    /// Distinct candidate targets, over all batches.
    pub candidates: usize,
    /// Candidates that passed validation, over all batches.
    pub valid: usize,
    /// Candidates taken as function starts.
    pub accepted: usize,
}

/// One candidate start.
#[derive(Clone, Copy, Debug, Default)]
struct Cand {
    /// Aligned words pointing at it.
    refs: u32,
    /// An unaligned reference near a pointer to a known function.
    script: bool,
    /// One of them is a literal-pool word that code loads.
    pooled: bool,
    /// One of them is next to a word holding a function start found
    /// already: an entry of a table of function pointers.
    table: bool,
}

/// A candidate's instructions, as (address, size).
type Body = Vec<(u32, u32)>;

/// Look up to half a KiB each way for another command with a function
/// operand. The two operands must occupy disjoint bytes.
const SCRIPT_RADIUS: u32 = 512;

/// The lowest score for ordinary aligned-pointer validation.
pub const MIN_SCORE: u32 = 2;

/// The candidates to take next, in interworking form; empty when the scan
/// has nothing more. A candidate that failed in an earlier batch is tried
/// again: code found since can change the answer.
pub fn batch(
    prog: &Program,
    view: &View,
    far: &(dyn Fn(u32, bool) -> crate::vsa::func::Bl + Sync),
    stats: &mut Stats,
) -> Vec<u32> {
    stats.batches += 1;
    let mut cands: BTreeMap<u32, Cand> = BTreeMap::new();
    // The ROM addresses code loads from a literal pool: a table's base.
    let loaded: HashSet<u32> = view.pools.iter().filter_map(|&p| prog.read(p, 4)).collect();
    let mut known = Vec::new();
    let mut scripts = Vec::new();
    for (offset, bytes) in prog.rom().windows(4).enumerate() {
        let w = u32::from_le_bytes(bytes.try_into().unwrap());
        if !prog.in_rom(w & !1) || w & 3 == 2 {
            continue;
        }
        let at = ROM_BASE + offset as u32;
        if (at & !1..at + 4)
            .step_by(2)
            .any(|h| view.insn_at(h).is_some() || view.in_table(h))
        {
            continue;
        }
        let pool = view.pools.contains(&(at & !3)) || view.pools.contains(&((at + 3) & !3));
        if view.funcs.contains(&w) && !pool {
            known.push(at);
        }
        if view.roots.contains(&w) {
            continue;
        }
        if !at.is_multiple_of(4) {
            if !pool {
                scripts.push((at, w));
            }
            continue;
        }
        let c = cands.entry(w).or_default();
        c.refs += 1;
        c.pooled |= pool;
        let start_at = |b: u32| prog.read(b, 4).is_some_and(|v| view.funcs.contains(&v));
        // Next to a start, or a pair of Thumb pointers two words from one:
        // a table of structs that each hold two function pointers and a
        // word of data (c/fnptr's sObjOps), where a leaf with no push has
        // no other evidence.
        let thumb_ptr = |b: u32| {
            prog.read(b, 4)
                .is_some_and(|v| v & 1 != 0 && prog.in_rom(v & !1))
        };
        c.table |= start_at(at.wrapping_sub(4))
            || start_at(at + 4)
            || ((thumb_ptr(at.wrapping_sub(4)) || thumb_ptr(at + 4))
                && (start_at(at.wrapping_sub(8)) || start_at(at + 8)))
            || column(at, &start_at)
            || based(at, &loaded, &thumb_ptr);
    }
    for (at, w) in scripts {
        let i = known.partition_point(|&p| p < at - SCRIPT_RADIUS);
        if known[i..]
            .iter()
            .take_while(|&&p| p <= at + SCRIPT_RADIUS)
            .any(|&p| p.abs_diff(at) >= 4)
        {
            cands.entry(w).or_default().script = true;
        }
    }
    stats.candidates += cands.len();

    // (score, candidate, body)
    let mut ranked: Vec<(u32, u32, Body)> = cands
        .par_iter()
        .filter_map(|(&w, c)| {
            let (a, thumb) = (w & !1, w & 1 != 0);
            if !thumb && embedded_image(prog, a) {
                return None;
            }
            let push = prog.decode(a, thumb).is_some_and(|i| is_push_lr(&i));
            let score = 4 * push as u32
                + 2 * (c.pooled || c.table || getter(prog, a, thumb)) as u32
                + (c.refs > 1) as u32;
            let weak = c.refs == 0 || score < MIN_SCORE;
            // A zero halfword (lsl r0, r0, #0) or Thumb nop (mov r8, r8)
            // can pad the next word-aligned entry. Don't claim its body.
            if weak && thumb && skip_padding(prog, a) != a {
                return None;
            }
            if weak
                && (view.insn_at(a).is_some()
                    || !(boundary(prog, view, a)
                        || (c.script && previous_body(prog, view, a, thumb))))
            {
                return None;
            }
            let body = match view.insn_at(a) {
                Some((s, _, t))
                    if s == a && t == thumb && c.pooled && !falls_into(prog, view, a) =>
                {
                    vec![]
                }
                Some(_) => return None,
                None => match validate(prog, view, a, thumb, weak) {
                    Some((b, own)) if own || c.pooled || c.table => b,
                    _ => return None,
                },
            };
            // Without stream evidence the extra rule is for leaf callbacks.
            // A call may have its own prologue scheduled after the first
            // instruction, so don't infer such an entry from a lone word.
            if weak
                && !c.script
                && body.iter().any(|&(p, _)| {
                    prog.decode(p, thumb)
                        .is_some_and(|i| i.bl.is_some() || is_push_lr(&i))
                })
            {
                return None;
            }
            if !balanced(prog, a, thumb, far) {
                return None;
            }
            Some((if weak { 1 } else { score }, w, body))
        })
        .collect();
    stats.valid += ranked.len();
    ranked.sort_by(|x, y| y.0.cmp(&x.0).then(x.1.cmp(&y.1)));

    // Bodies taken so far, by halfword: (instruction set, instruction
    // start). Two bodies may share instructions (a tail branch into the
    // other), but nothing else, and a start inside a body taken already
    // isn't taken.
    let mut taken: HashMap<u32, (bool, bool)> = HashMap::new();
    let mut out = Vec::new();
    let log = std::env::var_os("GBAA_DISC_LOG").is_some();
    for (score, w, body) in ranked {
        let (start, thumb) = (w & !1, w & 1 != 0);
        if taken.contains_key(&start) {
            continue;
        }
        let clash = body.iter().any(|&(a, n)| {
            (a..a + n).step_by(2).any(|h| {
                taken
                    .get(&h)
                    .is_some_and(|&(t, s)| t != thumb || s != (h == a))
            })
        });
        if clash {
            continue;
        }
        for &(a, n) in &body {
            for h in (a..a + n).step_by(2) {
                taken.insert(h, (thumb, h == a));
            }
        }
        if log {
            let c = cands[&w];
            eprintln!(
                "scan: take 0x{w:08x}, score {score}, body {}, refs {} pooled {} table {}",
                body.len(),
                c.refs,
                c.pooled,
                c.table
            );
        }
        out.push(w);
    }
    stats.accepted += out.len();
    out
}

/// The record sizes [`column`] tries, in words: a table of structs of two
/// words or more. One word is the neighbour rule's; two words is the pair
/// rule's only where the record's other word is a Thumb pointer too, so
/// records of a handler and a word of data need the column: WarioWare's
/// tables of empty `bx lr` callbacks (0x083db40c: 0x0809dd55 and
/// 0x0809dd59 between two starts found by their pushes).
const COLUMN_STRIDES: std::ops::RangeInclusive<u32> = 2..=8;

/// Whether the word at `at` sits in a column of known function starts: one
/// record of some size ([`COLUMN_STRIDES`], in words) away from one and
/// two records away from another, on the same side or one on each side.
/// A table of structs each holding a handler and data
/// (`native/mirror-past-frame-99`: Amazing Mirror's intro sequences,
/// records of four words whose leaf handlers have no push).
fn column(at: u32, start_at: &dyn Fn(u32) -> bool) -> bool {
    COLUMN_STRIDES.map(|n| n * 4).any(|s| {
        let (b1, b2) = (at.wrapping_sub(s), at.wrapping_sub(2 * s));
        let (a1, a2) = (at + s, at + 2 * s);
        (start_at(a1) && (start_at(a2) || start_at(b1))) || (start_at(b1) && start_at(b2))
    })
}

/// The most words [`based`] walks back to a table's base.
const BASED_MAX: u32 = 64;

/// Whether the word at `at` is in a run of two or more Thumb pointers
/// whose first word's address code loads from a literal pool: a table of
/// function pointers indexed from its base (c/list's `kActs` as modern GCC
/// builds it, `ldr r3, [r3, r0]` from the table's address, its leaves with
/// no push and no start found beside them).
fn based(at: u32, loaded: &HashSet<u32>, thumb_ptr: &dyn Fn(u32) -> bool) -> bool {
    if !thumb_ptr(at) {
        return false;
    }
    let mut b = at;
    for _ in 0..BASED_MAX {
        if loaded.contains(&b) && (b != at || thumb_ptr(at + 4)) {
            return true;
        }
        let prev = b.wrapping_sub(4);
        if !thumb_ptr(prev) {
            return false;
        }
        b = prev;
    }
    false
}

/// The highest BIOS call number.
const BIOS_MAX: u32 = 0x2a;
/// More identical instructions in a row than this is data.
const REPEAT_MAX: u32 = 16;

/// Whether `i` ends a run of more than [`REPEAT_MAX`] identical words.
fn repeated(prog: &Program, i: &Insn) -> bool {
    let n = if i.thumb { 2 } else { 4 };
    let Some(w) = prog.read(i.addr, n) else {
        return false;
    };
    (1..=REPEAT_MAX).all(|k| prog.read(i.addr.wrapping_sub(k * n), n) == Some(w))
}

/// Instructions games don't run outside the BIOS and exception handlers,
/// or that make no sense: user-bank or SPSR-restoring `ldm`/`stm`, one
/// with an empty register list (an ARM7TDMI moves r15 alone and the base
/// by 0x40; no compiler or assembler writes it, and the Thumb halfwords
/// 0xc000 to 0xcf00 are text bytes: Emerald's string at 0x085ef6a1, loaded
/// from a pool, ran through `ldmia r4!, {}` to a pop of pc), pc
/// written by an ALU op other than `mov`, `add` or `sub`, and writeback
/// to pc.
fn implausible(i: &Instr) -> bool {
    use armv4t::decode::{AluOp, Index};
    match *i {
        Instr::Block {
            psr,
            rn,
            writeback,
            regs,
            ..
        } => psr || regs == 0 || (rn == Reg::Pc && writeback),
        Instr::Alu {
            op, rd: Reg::Pc, ..
        } => !op.is_compare() && !matches!(op, AluOp::Mov | AluOp::Add | AluOp::Sub),
        Instr::Load { addr, .. } | Instr::Store { addr, .. } => {
            addr.rn == Reg::Pc
                && matches!(
                    addr.index,
                    Index::Post { .. } | Index::Pre { writeback: true }
                )
        }
        _ => false,
    }
}

/// Whether `i` is a Thumb `lsrs`/`asrs` by 32 (the shift field's 0): a
/// compiler writes `movs rd, #0` or `asrs rd, rm, #31` for those, and
/// `lsrs`'s halfwords 0x0800 to 0x083f are the upper halves of pointers
/// into ROM's first 4 MB, so a body holding one is most likely a table of
/// pointers. A word pointing into byte-aligned data (a script, a
/// string) is odd half the time, and often loaded from a pool.
fn shift_32(i: &Instr) -> bool {
    use armv4t::decode::{AluOp, Operand2, Shift};
    matches!(
        *i,
        Instr::Alu {
            op: AluOp::Mov,
            op2: Operand2::Reg {
                shift: Shift::Lsr(32) | Shift::Asr(32),
                ..
            },
            ..
        }
    )
}

/// A script can be the only reference to a function which calls the
/// helper immediately before it. Try decoding one intervening body from
/// the end of known code. Use it only as boundary evidence.
fn previous_body(prog: &Program, view: &View, a: u32, thumb: bool) -> bool {
    let i = view.code.partition_point(|c| c.0 < a);
    let Some(&(p, n, t)) = view.code[..i].last() else {
        return false;
    };
    if t != thumb || a - p > 1024 || p + n >= a || falls_into(prog, view, p + n) {
        return false;
    }
    let mut start = skip_padding(prog, p + n);
    while start < a && view.pools.contains(&start) {
        start += 4;
    }
    if start >= a {
        return false;
    }
    let Some((body, true)) = validate(prog, view, start, thumb, true) else {
        return false;
    };
    let mut end = start;
    for (at, size) in body {
        end = end.max(at + size);
        if let Some((_, e)) = prog
            .decode(at, thumb)
            .and_then(|i| crate::vsa::func::pool_read(&i))
        {
            end = end.max(e);
        }
    }
    end == a || skip_padding(prog, end) == a
}

fn skip_padding(prog: &Program, end: u32) -> u32 {
    if end % 4 == 2 && matches!(prog.read(end, 2), Some(0 | 0x46c0)) {
        end + 2
    } else {
        end
    }
}

/// A known pool end or a terminating instruction, allowing one
/// halfword of padding to align the next function.
fn boundary(prog: &Program, view: &View, a: u32) -> bool {
    if view.pools.contains(&(a - 4)) {
        return true;
    }
    let end = if skip_padding(prog, a - 2) == a && view.insn_at(a - 2).is_none() {
        a - 2
    } else {
        a
    };
    view.insn_at(end - 2).is_some_and(|(p, n, _)| p + n == end) && !falls_into(prog, view, end)
}

/// Whether code found already runs straight into `a`: the instruction
/// ending there continues to the next one. A function reached before
/// only by `b` starts after an unconditional branch, a return or data.
fn falls_into(prog: &Program, view: &View, a: u32) -> bool {
    let Some((p, n, thumb)) = view.insn_at(a.wrapping_sub(2)) else {
        return false;
    };
    if p + n != a {
        return false;
    }
    let Some(i) = prog.decode(p, thumb) else {
        return false;
    };
    let ends = i.instr.cond() == Cond::Al
        && (matches!(i.instr, Instr::Branch { link: false, .. })
            || (i.bl.is_none() && writes_pc(&i.instr) && classify(prog, &i) != Ctl::Call));
    !ends
}

/// Whether the value-set analysis from `a` returns with sp where it was
/// on entry, wherever it knows sp: a function doesn't pop its caller's
/// frame (the far-jump rule's test, turned around), and data decoded as
/// code usually does. An analysis that hits the step cap fails.
fn balanced(
    prog: &Program,
    a: u32,
    thumb: bool,
    far: &dyn Fn(u32, bool) -> crate::vsa::func::Bl,
) -> bool {
    let r =
        crate::vsa::func::analyze_capped(prog, a, thumb, &mut |t, th| far(t, th), super::STEP_CAP);
    !r.capped && r.ret_sp.iter().all(|o| o.is_none_or(|o| o == 0))
}

/// The most instructions a getter has before its `bx lr`.
const GETTER_MAX: usize = 3;

/// Whether `a` starts a constant getter: up to [`GETTER_MAX`] word loads
/// from a pool after it and moves or shifts of an immediate or of a
/// register set already, into r0 to r3 and setting r0, then `bx lr`.
/// Rust leaves many (`FnOnce::call_once` shims, agb's section-end
/// getters) reached only through a vtable or a static in RAM. One pool
/// load at least: `movs r0, #0; bx lr` ends many a function.
fn getter(prog: &Program, a: u32, thumb: bool) -> bool {
    use armv4t::decode::{AluOp, MemSize, Operand2, Shift};
    let low = |r: Reg| (r as u32) < 4;
    // r0..r3 written so far, as bits.
    let mut set = 0u32;
    let mut at = a;
    let mut pool = u32::MAX;
    for _ in 0..=GETTER_MAX {
        let Some(i) = prog.decode(at, thumb) else {
            return false;
        };
        if i.instr.cond() != Cond::Al {
            return false;
        }
        let rd = match i.instr {
            Instr::Bx { rm: Reg::Lr, .. } => {
                return set & 1 != 0 && pool != u32::MAX && pool >= i.next();
            }
            Instr::Load {
                size: MemSize::Word,
                rd,
                ..
            } => {
                let Some((p, _)) = crate::vsa::func::pool_read(&i) else {
                    return false;
                };
                pool = pool.min(p);
                rd
            }
            Instr::Alu {
                op: AluOp::Mov,
                rd,
                op2,
                ..
            } => {
                let ok = match op2 {
                    Operand2::Imm { .. } => true,
                    Operand2::Reg { rm, shift } => {
                        low(rm) && set & 1 << rm as u32 != 0 && !matches!(shift, Shift::Rrx)
                    }
                    Operand2::RegShiftReg { .. } => false,
                };
                if !ok {
                    return false;
                }
                rd
            }
            _ => return false,
        };
        if !low(rd) {
            return false;
        }
        set |= 1 << rd as u32;
        at = i.next();
    }
    false
}

/// Thumb `push {…, lr}` or ARM `stmdb sp!, {…, lr}`.
fn is_push_lr(i: &Insn) -> bool {
    matches!(
        i.instr,
        Instr::Block { load: false, rn: Reg::Sp, writeback: true, regs, cond: Cond::Al, .. }
            if regs & 1 << 14 != 0
    )
}

/// The register `i` copies lr into, if it is an unconditional `mov rN, lr`
/// (rN not sp, lr or pc): m4a's command routines (`ply_*`, called through
/// the `MPlayJumpTable` m4a copies to RAM) open with `mov r12, lr`, call a
/// shared helper with `bl` and return with `bx r12`.
fn saved_lr(i: &Insn) -> Option<Reg> {
    use armv4t::decode::{AluOp, Operand2, Shift};
    match i.instr {
        Instr::Alu {
            op: AluOp::Mov,
            rd,
            op2:
                Operand2::Reg {
                    rm: Reg::Lr,
                    shift: Shift::Lsl(0),
                },
            cond: Cond::Al,
            ..
        } if !matches!(rd, Reg::Sp | Reg::Lr | Reg::Pc) => Some(rd),
        _ => None,
    }
}

/// Decode forward from `start`: the body's instructions as (address,
/// size), if it validates, and whether it ends on its own: a body that
/// reaches no return or jump of its own but runs straight into a function
/// start found already validates too, and the caller decides (modern GCC
/// schedules the `push` a few instructions in, so a stray word pointing
/// at the push becomes a start inside the true function).
///
/// A path that continues after a `bl` is soft: the `bl` may be a far jump
/// or a call that never returns, so what follows may be a literal pool. A
/// conflict on a soft path only ends that path, and soft instructions are
/// left out of the body. Strict validation keeps those paths hard.
fn validate(
    prog: &Program,
    view: &View,
    start: u32,
    thumb: bool,
    strict: bool,
) -> Option<(Body, bool)> {
    // address -> (size, soft)
    let mut seen: BTreeMap<u32, (u32, bool)> = BTreeMap::new();
    let mut work = vec![(start, false)];
    let mut ends = false;
    let mut jumps = false;
    // An indirect jump on a soft path (after a `bl`).
    let mut soft_jump = false;
    // A hard path ran into a function start found already.
    let mut into = false;
    let mut halves: HashSet<u32> = HashSet::new();
    // Pool words the body's own pc-relative loads read.
    let mut pools: HashSet<u32> = HashSet::new();
    // Every path, soft ones too, ended by coming back to an instruction
    // of the body: no return, jump, bad decode or code found already.
    let mut closed = true;
    // The register a body opening `mov rN, lr` keeps its return address
    // in ([`saved_lr`]).
    let kept = prog.decode(start, thumb).and_then(|i| saved_lr(&i));
    while let Some((a, soft)) = work.pop() {
        if let Some(&(_, s)) = seen.get(&a) {
            if s && !soft {
                // Reached on a hard path too: decode it again as hard.
                seen.remove(&a);
            } else {
                continue;
            }
        }
        if seen.len() >= BODY_MAX {
            return None;
        }
        match decode(prog, view, a, thumb, a == start, &halves) {
            // Running into code found already ends this path, but doesn't
            // count as reaching a return.
            Step::Known => {
                into |= !soft && view.funcs.contains(&(a | thumb as u32));
                closed = false;
                continue;
            }
            Step::Bad if soft => {
                closed = false;
                continue;
            }
            Step::Bad => return None,
            Step::Insn(i) => {
                seen.insert(a, (i.size, soft));
                if i.size == 4 && thumb {
                    halves.insert(a + 2);
                }
                if let Some((p, e)) = crate::vsa::func::pool_read(&i) {
                    pools.extend((p & !1..e).step_by(2));
                }
                let next = i.next();
                let cond = i.instr.cond() != Cond::Al;
                if let Some(t) = i.bl {
                    if !prog.in_rom(t) {
                        if !soft {
                            return None;
                        }
                        closed = false;
                    }
                    work.push((next, !strict));
                } else if let Instr::Branch { target, .. } = i.instr {
                    if !prog.in_rom(target) {
                        if soft {
                            closed = false;
                            continue;
                        }
                        return None;
                    }
                    work.push((target, soft));
                    if cond {
                        work.push((next, soft));
                    }
                } else if writes_pc(&i.instr) {
                    if thumb && (shifted_bx(prog, start, &i) || entry_bx(prog, start, &i)) {
                        if !soft {
                            return None;
                        }
                        closed = false;
                        continue;
                    }
                    closed = false;
                    // Only a pop through sp counts as returning: `ldm rN,
                    // {…, pc}` is how ARM-decoded text often ends.
                    let pop = !matches!(i.instr, Instr::Block { rn, .. } if rn != Reg::Sp);
                    // An indirect jump ends the body too: a switch whose
                    // cases hold every return.
                    match classify(prog, &i) {
                        Ctl::Return if pop => ends = true,
                        // `bx rN` through the opening copy of lr returns,
                        // soft or not: a body that keeps lr in a register
                        // expects its `bl`s to come back.
                        Ctl::Jump
                            if kept.is_some()
                                && matches!(i.instr, Instr::Bx { rm, .. } if Some(rm) == kept) =>
                        {
                            ends = true
                        }
                        Ctl::Jump if !soft => jumps = true,
                        Ctl::Jump => soft_jump = true,
                        Ctl::Return => {}
                        Ctl::Call => work.push((next, !strict)),
                    }
                    if cond {
                        work.push((next, soft));
                    }
                } else {
                    work.push((next, soft));
                }
            }
        }
    }
    let hard: Vec<(u32, u32)> = seen
        .iter()
        .filter(|(_, (_, soft))| !soft)
        .map(|(&a, &(n, _))| (a, n))
        .collect();
    // A body entered mid-instruction, or running through its own pool, is
    // broken.
    let broken = |&(a, n): &(u32, u32)| {
        halves.contains(&a) || (a..a + n).step_by(2).any(|h| pools.contains(&h))
    };
    if hard.iter().any(broken) {
        return None;
    }
    // ARM code is mostly unconditional; ARM-decoded data mostly isn't.
    if !thumb {
        let al = hard
            .iter()
            .filter(|&&(a, _)| {
                prog.decode(a, false)
                    .is_some_and(|i| i.instr.cond() == Cond::Al)
            })
            .count();
        if 2 * al < hard.len() {
            return None;
        }
    }
    // An indirect jump stands in for a return only after a few
    // instructions: data has short runs ending in one. So does a body
    // that never leaves itself, if it opens with `push {…, lr}`: a task
    // run as a coroutine (Kirby: Nightmare in Dream Land's game states,
    // each an endless loop that yields every frame, listed in a table of
    // pointers). Its soft instructions count: that every path closed says the
    // calls come back, and a task may open with one (0x08098fd0).
    let endless = closed
        && seen.len() >= JUMP_BODY_MIN
        && prog.decode(start, thumb).is_some_and(|i| is_push_lr(&i));
    let own = ends || (jumps && hard.len() >= JUMP_BODY_MIN) || endless;
    // A body opening with `push {…, lr}` whose only way on is a switch
    // after a call: Nightmare's game-state tasks call a setup, then switch
    // on a state byte into cases that loop and yield (0x08034a89). The
    // switch is soft, so the body isn't its own: it validates for a
    // candidate code loads from a pool or a table holds, as `into` does.
    let late = soft_jump
        && hard.len() >= JUMP_BODY_MIN
        && prog.decode(start, thumb).is_some_and(|i| is_push_lr(&i));
    (own || into || late).then_some((hard, own))
}

/// Whether `i` is a Thumb `bx rM` whose rM was last set, in the straight
/// run of instructions before it (back to `start`), by a shift left by an
/// immediate: a jump into ARM state to an address made only by a shift.
/// No switch does that (a switch's targets come from a table or an add);
/// data does: Emerald Rogue's battle-script pointer 0x0826c5e7, loaded for
/// its script pusher and taken for a Thumb start, ends in `lsls r1, r1, #6`
/// a few instructions before `bx r1`. Anything in the run that may write
/// rM some other way, or may branch, ends the search with no.
fn shifted_bx(prog: &Program, start: u32, i: &Insn) -> bool {
    use armv4t::decode::{AluOp, Operand2, Shift};
    let Instr::Bx { rm, .. } = i.instr else {
        return false;
    };
    let mut a = i.addr;
    while a >= start + 2 {
        a -= 2;
        let Some(p) = prog.decode(a, true) else {
            return false;
        };
        if p.size != 2 {
            return false;
        }
        match p.instr {
            Instr::Alu {
                op: AluOp::Tst | AluOp::Teq | AluOp::Cmp | AluOp::Cmn,
                ..
            } => {}
            Instr::Alu { rd, op, op2, .. } if rd == rm => {
                return op == AluOp::Mov
                    && matches!(op2, Operand2::Reg { shift: Shift::Lsl(n), .. } if n > 0);
            }
            Instr::Alu { .. } => {}
            Instr::Store { addr, .. } if addr.rn != rm => {}
            Instr::Load { rd, addr, .. } if rd != rm && addr.rn != rm => {}
            Instr::Block {
                load: false, rn, ..
            } if rn != rm => {}
            _ => return false,
        }
    }
    false
}

/// Whether `i` is a Thumb `bx rM` (rM not lr) that a straight run of
/// instructions from `start`, one at least, reaches without writing rM: a
/// jump through the value rM had on entry. A compiler's Thumb code jumps
/// through a register it loaded or computed (a switch, `_call_via_rN`
/// called with `bl`); data does this: Emerald's battle-script pointer
/// 0x082db591, loaded for its script pusher, decodes as four instructions
/// and `bx r2`; its movement-action bytes at 0x0850dbaf, listed beside
/// Thumb pointers, as sixteen and `bx r8`. A `bx rM` at `start` itself (a
/// lone `_call_via_rN`) isn't a run. Anything in the run that may write rM,
/// or may branch, ends the search with no.
fn entry_bx(prog: &Program, start: u32, i: &Insn) -> bool {
    let Instr::Bx { rm, .. } = i.instr else {
        return false;
    };
    if rm == Reg::Lr || i.addr <= start {
        return false;
    }
    let mut a = start;
    while a < i.addr {
        let Some(p) = prog.decode(a, true) else {
            return false;
        };
        if p.size != 2 || p.bl.is_some() || writes_pc(&p.instr) {
            return false;
        }
        let writes = match p.instr {
            Instr::Alu { op, rd, .. } => !op.is_compare() && rd == rm,
            Instr::Mul { rd, .. } => rd == rm,
            Instr::Load { rd, addr, .. } => rd == rm || addr.rn == rm,
            Instr::Store { addr, .. } => addr.rn == rm,
            Instr::Block { load, rn, regs, .. } => rn == rm || (load && regs & 1 << rm as u32 != 0),
            _ => true,
        };
        if writes {
            return false;
        }
        a = p.next();
    }
    a == i.addr
}

/// Whether the ARM candidate at `a` heads an embedded GBA program: the
/// 156 bytes after its first word are the Nintendo logo, as at 0x08000004
/// in the ROM's own header. Such a program runs from where it is loaded,
/// not from here: a multiboot image the game sends down the link cable
/// (Emerald's Berry fix program at 0x089a6550) at 0x02000000 on another
/// GBA, its code jumping to EWRAM where this ROM has no code; Metroid: Zero
/// Mission's classic NES game (0x08754bd0) from the copy its launcher
/// makes, which the stage-A lift leaves out.
fn embedded_image(prog: &Program, a: u32) -> bool {
    const LOGO: u32 = 156;
    let rom = prog.rom();
    let (h, o) = (4usize, (a - ROM_BASE + 4) as usize);
    let n = LOGO as usize;
    o > h && o + n <= rom.len() && rom[h..h + n] == rom[o..o + n]
}

/// The fewest instructions a body ending in an indirect jump needs.
const JUMP_BODY_MIN: usize = 4;

enum Step {
    Insn(Insn),
    /// Code found already, at one of its instruction starts.
    Known,
    /// Not code.
    Bad,
}

/// Decode one instruction of a candidate's body at `a`.
fn decode(
    prog: &Program,
    view: &View,
    a: u32,
    thumb: bool,
    first: bool,
    halves: &HashSet<u32>,
) -> Step {
    let known = |a: u32| match view.insn_at(a) {
        Some((s, _, t)) if s == a && t == thumb => Some(true),
        Some(_) => None,
        None if prog.is_data(a) || !prog.in_rom(a) => None,
        None => Some(false),
    };
    match known(a) {
        Some(true) => return Step::Known,
        None => return Step::Bad,
        Some(false) if halves.contains(&a) => return Step::Bad,
        Some(false) => {}
    }
    let Some(i) = prog.decode(a, thumb) else {
        return Step::Bad;
    };
    if i.size == 4 && thumb && known(a + 2) != Some(false) {
        return Step::Bad;
    }
    let bad = match i.instr {
        Instr::Undefined { .. } => true,
        Instr::ThumbBlHi { .. } | Instr::ThumbBlLo { .. } => i.bl.is_none(),
        // The BIOS has calls 0 to 0x2a.
        Instr::Swi { comment, .. } => {
            (if thumb { comment } else { comment >> 16 }) & 0xff > BIOS_MAX
        }
        _ => false,
    };
    // Code starts unconditionally and doesn't start by popping its
    // caller's frame, and data is often a run of one value (Ghidra's
    // repeated-instruction rule).
    let pops = matches!(
        i.instr,
        Instr::Block {
            load: true,
            rn: Reg::Sp,
            ..
        }
    );
    if bad
        || (first && (i.instr.cond() != Cond::Al || pops))
        || repeated(prog, &i)
        || implausible(&i.instr)
        || (thumb && shift_32(&i.instr))
    {
        return Step::Bad;
    }
    Step::Insn(i)
}
