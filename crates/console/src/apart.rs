//! References to memory that no array of ours has in one piece.

use crate::memory::{ld8, ld16, ld32, st8, st16, st32};
use crate::{EWRAM, Machine, Work, rom, theirs};
use guest::{Game, RAM};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;

thread_local! {
    /// Where the work RAM of the console that runs here is.
    static HERE: Cell<usize> = const { Cell::new(0) };
    static APART: RefCell<Apart> = RefCell::default();
}
pub fn here(ram: &Work) {
    HERE.set(ram.as_ptr().addr());
}

#[unsafe(no_mangle)]
fn gbaa_in_one(a: *const u8, b: *const u8, bytes: usize) -> bool {
    let all = |m: Range<usize>| {
        [a, b]
            .iter()
            .all(|p| m.contains(&p.addr()) && p.addr() + bytes <= m.end)
    };
    let (ram, rom) = (HERE.get(), rom().as_ptr_range());
    all(ram..ram + EWRAM) || all(ram + EWRAM..ram + RAM) || all(rom.start.addr()..rom.end.addr())
}

/// What was read where no memory has it all at once. Printed code may hold
/// references to some of these while it asks for the next,
/// `g[p].list[g[q].i]`, but only out of a `&Game`: nobody has one where there
/// is a `&mut Game`.
#[derive(Default)]
struct Apart(HashMap<Vec<u32>, *mut [u32]>);
impl Apart {
    /// Somewhere that has `all` and stays as it is until they are freed. What
    /// is asked for over and over is there once.
    fn hold(&mut self, all: Vec<u32>) -> *mut u8 {
        let new = |all: &Vec<u32>| Box::into_raw(all.clone().into_boxed_slice());
        self.0.entry(all).or_insert_with_key(new).cast()
    }
}
/// Frees what was read so far.
pub fn forget(_: &mut Game) {
    APART.with_borrow_mut(|a| {
        // SAFETY: each is from `into_raw`, once. There is no `&Game`, so no
        // reference.
        let free = |p| drop(unsafe { Box::from_raw(p) });
        if !a.0.is_empty() {
            std::mem::take(&mut a.0).into_values().for_each(free);
        }
    });
}

/// Whether one of these is a pin of the cartridge's: its clock.
fn has_pins(o: usize, n: usize) -> bool {
    o < runtime::gpio::CONTROL as usize + 2 && o + n > runtime::gpio::DATA as usize
}

#[unsafe(no_mangle)]
fn gbaa_far(g: &Game, a: u32, n: usize) -> *const u8 {
    let o = (a & 0x1FF_FFFF) as usize;
    match a >> 24 {
        8..=0xD if o + n <= rom().len() && !has_pins(o, n) => rom()[o..].as_ptr(),
        // A null pointer's: the BIOS, which reads as its last opcode.
        0 if a as usize + n <= 0x4000 => {
            // SAFETY: as in `theirs`, and only looked at.
            let latch = unsafe { (*g.host.cast::<Machine>()).bios_latch };
            let all = vec![latch.rotate_right(8 * (a & 3)); n.div_ceil(4)];
            APART.with_borrow_mut(|a| a.hold(all))
        }
        // Past the end of a memory the next begins, or the same again.
        _ => {
            let mut all = vec![0u32; n.div_ceil(4)];
            for i in 0..n {
                let at = a.wrapping_add(i as u32);
                // A device's register does something when it is read.
                if !matches!(at, 0..0x4000 | 0x200_0000..0x400_0000 | 0x500_0000..0xE00_0000) {
                    panic!(
                        "{n} bytes at {a:#010x}: at {at:#010x} the program has no memory to read at once"
                    );
                }
                // SAFETY: as in `theirs`.
                let x = ld8(unsafe { &mut *g.host.cast::<Machine>() }, at) as u8;
                all[i / 4] |= u32::from(x) << (8 * (i % 4));
            }
            APART.with_borrow_mut(|a| a.hold(all))
        }
    }
}

#[unsafe(no_mangle)]
fn gbaa_far_mut(g: &mut Game, a: u32, n: usize) -> *mut u8 {
    // What neither the BIOS nor the cartridge takes is lost, but for its pins.
    let o = (a & 0x1FF_FFFF) as usize;
    if !(a < 0x4000 || matches!(a >> 24, 8..=0xD) && !has_pins(o, n)) {
        panic!("{n} bytes at {a:#010x}, to write at once: not all of them are in work RAM");
    }
    forget(g);
    let was = gbaa_far(g, a, n);
    // SAFETY: there are `n` bytes, and room for as many.
    let mut all = vec![0u32; n.div_ceil(4)];
    unsafe {
        all.as_mut_ptr()
            .cast::<u8>()
            .copy_from_nonoverlapping(was, n)
    };
    // One of its own, which nobody else looks at while it is written.
    forget(g);
    APART.with_borrow_mut(|a| a.hold(all))
}

#[unsafe(no_mangle)]
fn gbaa_load(g: &mut Game, a: u32, n: u32) -> u32 {
    let g = theirs(g);
    match n {
        1 => ld8(g, a),
        // Off their alignment both come back turned, a half as a word.
        2 => ld16(g, a & !1).rotate_right(8 * (a & 1)),
        _ => ld32(g, a & !3).rotate_right(8 * (a & 3)),
    }
}

#[unsafe(no_mangle)]
fn gbaa_store(g: &mut Game, a: u32, n: u32, x: u32) {
    let g = theirs(g);
    match n {
        1 => st8(g, a, x),
        2 => st16(g, a & !1, x),
        _ => st32(g, a & !3, x),
    }
}
