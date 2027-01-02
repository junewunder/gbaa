//! References to memory that no array of ours has in one piece.

use crate::memory::{ld8, ld16, ld32, lost, st8, st16, st32};
use crate::{EWRAM, Machine, Work, rom, theirs};
use guest::{Game, RAM};
use runtime::bus::nowhere;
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
struct Apart {
    read: HashMap<Vec<u32>, *mut [u32]>,
    /// What takes a write that is lost: no later read finds it.
    written: Option<*mut [u32]>,
}
impl Apart {
    /// Somewhere that has `all` and stays as it is until they are freed. What
    /// is asked for over and over is there once.
    fn hold(&mut self, all: Vec<u32>) -> *mut u8 {
        let new = |all: &Vec<u32>| Box::into_raw(all.clone().into_boxed_slice());
        self.read.entry(all).or_insert_with_key(new).cast()
    }
}
/// Frees what was read so far.
pub fn forget(_: &mut Game) {
    APART.with_borrow_mut(|a| {
        // SAFETY: each is from `into_raw`, once. There is no `&Game`, so no
        // reference.
        let free = |p| drop(unsafe { Box::from_raw(p) });
        a.written.take().into_iter().for_each(free);
        if !a.read.is_empty() {
            std::mem::take(&mut a.read).into_values().for_each(free);
        }
    });
}

/// Whether one of these is a pin of the cartridge's: its clock.
fn has_pins(o: usize, n: usize) -> bool {
    o < runtime::gpio::CONTROL as usize + 2 && o + n > runtime::gpio::DATA as usize
}

#[unsafe(no_mangle)]
fn gbaa_far(g: &Game, a: u32, n: usize) -> *const u8 {
    if nowhere(a) {
        native_host::nowhere(a);
    }
    far(g, a, n)
}

fn far(g: &Game, a: u32, n: usize) -> *const u8 {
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
                // A device's register does something when it is read, and the
                // save may.
                if matches!(at >> 24, 4 | 0xE | 0xF) {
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
    // What the BIOS, no memory or the cartridge has to take is lost, but for
    // the cartridge's pins.
    let o = (a & 0x1FF_FFFF) as usize;
    let end = a.wrapping_add(n as u32 - 1);
    if !(lost(a) && lost(end) || matches!(a >> 24, 8..=0xD) && !has_pins(o, n)) {
        panic!("{n} bytes at {a:#010x}, to write at once: not all of them are in work RAM");
    }
    forget(g);
    let was = far(g, a, n);
    // SAFETY: there are `n` bytes, and room for as many.
    let mut all = vec![0u32; n.div_ceil(4)];
    unsafe {
        all.as_mut_ptr()
            .cast::<u8>()
            .copy_from_nonoverlapping(was, n)
    };
    // One of its own, which nobody else looks at while it is written.
    forget(g);
    let all = Box::into_raw(all.into_boxed_slice());
    APART.with_borrow_mut(|a| a.written = Some(all));
    all.cast()
}

#[unsafe(no_mangle)]
fn gbaa_load(g: &mut Game, a: u32, n: u32) -> u32 {
    if nowhere(a) {
        native_host::nowhere(a);
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    /// A struct that is not in one memory as a whole is what is at each of
    /// its bytes, and a register or a pin in it stops the program.
    #[test]
    fn past_the_end_of_a_memory_is_what_is_there() {
        let mut m = crate::tests::machine();
        m.bios_latch = 0x0102_0304;
        st16(&mut m, 0x0300_0000, 0x0100);
        st16(&mut m, 0x0300_7FFE, 0xFFFE);
        let mut g = m.game(0);
        let bytes = |p: *const u8, n| unsafe { std::slice::from_raw_parts(p, n) }.to_vec();
        for n in [2, 4, 7744, 0x4000] {
            let all = bytes(gbaa_far(&g, 0, n), n);
            assert!((0..n).all(|i| all[i] == 4 - i as u8 % 4));
            assert_eq!(bytes(gbaa_far_mut(&mut g, 0, n), n), all);
        }
        assert_eq!(bytes(gbaa_far(&g, 0x0800_0100, 8), 8), [7; 8]);
        assert_eq!(bytes(gbaa_far(&g, 0x0800_01FE, 2), 2), [7; 2]);
        assert_eq!(bytes(gbaa_far(&g, 0x0300_7FFE, 4), 4), [0xFE, 0xFF, 0, 1]);
        let mut stops = |a: u32, n: usize, write: bool| {
            catch_unwind(AssertUnwindSafe(|| match write {
                true => _ = gbaa_far_mut(&mut g, a, n),
                false => _ = gbaa_far(&g, a, n),
            }))
            .is_err()
        };
        assert!(stops(0x0400_0000, 4, false) && stops(0x03FF_FFFC, 8, false));
        assert!(stops(0x0300_7FFE, 4, true) && stops(0x0800_00C4, 2, true));
        assert!(!stops(0x0800_0100, 8, true));
    }

    /// Each read stays while those after it are asked for, once each, until
    /// no one can hold them.
    #[test]
    fn what_is_held_stays() {
        let mut m = crate::tests::machine();
        for i in 0..0x4000u32 {
            st16(&mut m, 0x0600_0000 + 2 * i, i);
        }
        let mut g = m.game(0);
        let at = |a: u32| unsafe { &*gbaa_far(&g, a, 4).cast::<[u8; 4]>() };
        let held = [at(0x0600_0010), at(0x0600_0020), at(0x0600_0030)];
        (0..300).for_each(|i| _ = at(0x0600_0000 + 4 * (i % 9)));
        assert_eq!(held.map(|l| l[0]), [0x08, 0x10, 0x18]);
        let kept = || APART.with_borrow(|a| a.read.len());
        assert_eq!(kept(), 10);
        // One more is found without a look at all those before it.
        let start = std::time::Instant::now();
        (0..0x2000).for_each(|i| _ = at(0x0600_0000 + 4 * i));
        assert_eq!(kept(), 0x2000);
        assert!(start.elapsed().as_secs() < 1, "{:?}", start.elapsed());
        forget(&mut g);
        assert_eq!(kept(), 0);
    }
}
