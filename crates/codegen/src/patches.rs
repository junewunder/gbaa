//! The instructions of RAM copies the code patches, for the native lift
//! (native/lift-patched-iwram-loops). m4a's IWRAM mixer as RHH builds it
//! (Emerald Imperium, Emerald Rogue) stamps instructions into its own
//! loops: the compressed-sample decoder's two stores (forward or reverse)
//! over a pair of `mov r0, r0`, and one of three templates into the
//! interpolation loop's slots, picked by the pitch step. Lifted as the
//! ROM's bytes, the slots run as no-ops.
//!
//! [`seen`] runs the ROM in the interpreter (as [`crate::variants`] does
//! for the recompiler) and notes each instruction of a copy that runs
//! with bytes other than the copy's. Where every one of them stays inside
//! its block ([`mergeable`]), the lift builds the instruction as all of
//! them, the one IWRAM holds running ([`crate::func::Ctx::patched`]):
//! so a site patched in the middle of its function, or by its caller,
//! runs as patched. Bytes no run saw there stop the game. One that may
//! leave its block or change the mode is a hard hole of the lift.

use analysis::discovery::Overlay;
use analysis::ir::build::Builder;
use analysis::ir::{Exit, Op};
use armv4t::decode::{Instr, decode_arm, decode_thumb};
use armv4t::sem::arm::execute;
use runtime::Machine;
use runtime::platform::Headless;
use std::collections::{BTreeMap, BTreeSet};

/// Frames the native lift runs a ROM for to see the code it patches: the
/// recompiler's run ([`crate::variants::FRAMES`]).
pub const FRAMES: u32 = crate::variants::FRAMES;

/// Run `rom` for `frames` frames with no input and give, by address, the
/// words (halfwords in Thumb) each instruction of `copies` ran with other
/// than the copy's own, and whether it ran in Thumb. Stops early at a
/// fault.
pub fn seen(rom: &[u8], copies: &[Overlay], frames: u32) -> BTreeMap<u32, (bool, BTreeSet<u32>)> {
    let mut out: BTreeMap<u32, (bool, BTreeSet<u32>)> = BTreeMap::new();
    if copies.is_empty() || frames == 0 {
        return out;
    }
    let ours = |a: u32, n: u32| -> Option<u32> {
        let o = copies
            .iter()
            .find(|o| (o.dst..o.dst + o.len).contains(&a) && a + n <= o.dst + o.len)?;
        let at = (o.src - analysis::program::ROM_BASE + (a - o.dst)) as usize;
        let b = rom.get(at..at + n as usize)?;
        Some(b.iter().rev().fold(0, |x, &y| x << 8 | y as u32))
    };
    let rom: &'static [u8] = Box::leak(rom.to_vec().into_boxed_slice());
    let mut m = Box::new(Machine::new(rom, Headless));
    for _ in 0..frames {
        m.sched.frame_ended = false;
        while !m.sched.frame_ended && m.fault.is_none() {
            if m.sched.halted {
                m.idle();
                continue;
            }
            m.take_irq();
            let pc = m.cpu.pc;
            // ROM code (most of it) isn't a copy's.
            if pc >> 24 == 2 || pc >> 24 == 3 {
                let thumb = m.cpu.thumb();
                let n = if thumb { 2 } else { 4 };
                if let Some(w) = ours(pc, n) {
                    let now = if thumb {
                        m.bus.read16(pc) as u32
                    } else {
                        m.bus.read32(pc)
                    };
                    if now != w {
                        let e = out.entry(pc).or_insert((thumb, BTreeSet::new()));
                        e.0 = thumb;
                        e.1.insert(now);
                    }
                }
            }
            m.step();
        }
        if m.fault.is_some() {
            break;
        }
    }
    out
}

/// Whether the instruction at `at` may run as each of `words` (its image's
/// and those seen there) in its place ([`crate::func::Ctx::patched`]):
/// none may leave the block (a branch, a write of pc, a BIOS call, an
/// undefined instruction) or write the CPSR, so the block's exits are
/// the same whichever runs. `Err` says why not.
pub fn mergeable(at: u32, thumb: bool, words: &[u32]) -> Result<(), String> {
    for &w in words {
        let instr = if thumb {
            decode_thumb(w as u16, at)
        } else {
            decode_arm(w, at)
        };
        // A Thumb `bl`'s halves are one instruction of two halfwords.
        if matches!(instr, Instr::ThumbBlHi { .. } | Instr::ThumbBlLo { .. }) {
            return Err(format!("{w:#x} is half a Thumb bl"));
        }
        let mut b = Builder::new(at, thumb);
        b.begin_insn(at);
        execute(&mut b, at, thumb, instr);
        let next = at + if thumb { 2 } else { 4 };
        let block = b.finish(next);
        let leaves = block.insts.iter().any(|i| match i.op {
            Op::Exit(Exit::Fallthrough(a)) => a != next,
            Op::Exit(_) | Op::SetCpsr { .. } | Op::SetSpsr { .. } | Op::SetUserReg(..) => true,
            _ => false,
        });
        if leaves {
            let text = instr.text(thumb);
            return Err(format!(
                "{w:#x} ({text}) may leave its block or change the CPU's state"
            ));
        }
    }
    Ok(())
}
