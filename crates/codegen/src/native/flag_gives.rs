//! The flags a function gives back to its callers (unit
//! `native/imperium-stops-302`): hand-written code may return a condition
//! in N, Z, C or V and have its caller test it after the `bl`. The
//! Pokémon hacks' m4a mixer clears its decode buffer with a routine whose
//! last `subs`/`ands` leaves Z set, and stores 0 to the channel's status
//! with `strbeq` after the call: with the caller's own Z kept (a lifted
//! call leaves the caller's flags as they were, [`super::live`]), the
//! channel never stopped and the next clears grew until they wiped
//! IntrMain's literal pool.
//!
//! A callee gives back the flags it writes in its own code that some
//! direct call's return site reads before writing them: its returns set
//! `Game::gave_f`, and those calls take them into the caller's locals,
//! as [`super::FnPrinter::take_given`] does for r4-r11. Compiled code
//! never reads a flag across a call, so only such code gives any.
//!
//! The read is looked for from the return site along the caller's own
//! blocks (static jumps only) to its first call or return, and counts
//! only where something kept takes the flag's value: a register, a
//! store, an exit, or a guard of one; not a write of a flag only (a
//! `lsls r0, r0, #0` that keeps C as it was). A callee that writes a
//! flag only in its own callees isn't seen to give it.

use super::Code;
use crate::func::{Ctx, Func, Plan, exits};
use analysis::ir::{Inst, Op};
use armv4t::sem::PsrMask;
use std::collections::{BTreeMap, BTreeSet};

/// How many (block, flags written) states the search from one return
/// site visits at most.
const VISITS: usize = 64;

/// By callee, the flags (bit [`armv4t::sem::Flag::index`]) it gives back
/// to its direct callers. Stand-ins give none, and their callers take
/// none.
pub(super) fn givers(codes: &[Code], standin: impl Fn(u32) -> bool) -> BTreeMap<u32, u8> {
    let mut writes: BTreeMap<u32, u8> = BTreeMap::new();
    for c in codes {
        for f in &c.funcs {
            let m = f
                .blocks
                .values()
                .flat_map(|gb| &gb.block.insts)
                .fold(0, |m, i| m | written(&i.op));
            writes.insert(f.entry, m);
        }
    }
    let mut out: BTreeMap<u32, u8> = BTreeMap::new();
    for c in codes {
        for f in &c.funcs {
            if standin(f.entry) {
                continue;
            }
            for gb in f.blocks.values() {
                for x in exits(&c.ctx, gb) {
                    let Plan::Call { target, ret } = x.plan else {
                        continue;
                    };
                    if standin(target) || !f.blocks.contains_key(&ret) {
                        continue;
                    }
                    let w = writes.get(&target).copied().unwrap_or(0);
                    if w == 0 {
                        continue;
                    }
                    let m = w & read_from(&c.ctx, f, ret);
                    if m != 0 {
                        *out.entry(target).or_default() |= m;
                    }
                }
            }
        }
    }
    out
}

/// The flags `op` writes, unguarded or not.
fn written(op: &Op) -> u8 {
    match *op {
        Op::SetFlag(fl, _) => 1 << fl.index(),
        Op::SetCpsr { mask, .. } if mask.contains(PsrMask::FLAGS) => 0xf,
        _ => 0,
    }
}

/// The flags code from block `start` of `f` may read before writing
/// them, up to its first call or return.
pub(super) fn read_from(ctx: &Ctx, f: &Func, start: u32) -> u8 {
    let mut read = 0u8;
    let mut work = vec![(start, 0u8)];
    let mut seen = BTreeSet::new();
    while let Some((k, mut done)) = work.pop() {
        if seen.len() >= VISITS || !seen.insert((k, done)) {
            continue;
        }
        let Some(gb) = f.blocks.get(&k) else {
            continue;
        };
        let insts = &gb.block.insts;
        let needed = needed(insts);
        let xs = exits(ctx, gb);
        for (i, inst) in insts.iter().enumerate() {
            match inst.op {
                Op::GetFlag(fl) if needed[i] => read |= (1 << fl.index()) & !done,
                Op::GetCpsr | Op::GetSpsr => read |= 0xf & !done,
                ref op if inst.guard.is_none() => done |= written(op),
                _ => {}
            }
            let Some(x) = xs.iter().find(|x| x.index == i) else {
                continue;
            };
            if let Plan::Static(t) | Plan::Rekey(t) = x.plan {
                work.push((t, done));
            }
            if inst.guard.is_none() {
                break;
            }
        }
    }
    read
}

/// By inst, whether something kept takes its value: through pure values
/// to a register, a store, an exit or the CPSR, or a guard of one. A flag
/// write alone keeps nothing.
fn needed(insts: &[Inst]) -> Vec<bool> {
    let mut needed = vec![false; insts.len()];
    for (i, inst) in insts.iter().enumerate().rev() {
        let root = matches!(
            inst.op,
            Op::SetReg(..)
                | Op::SetUserReg(..)
                | Op::Store { .. }
                | Op::Exit(_)
                | Op::SetCpsr { .. }
                | Op::SetSpsr { .. }
        );
        if root || (needed[i] && !matches!(inst.op, Op::SetFlag(..))) {
            for x in inst.op.operands().into_iter().chain(inst.guard) {
                needed[x.index()] = true;
            }
        }
    }
    needed
}
