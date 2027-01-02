//! References to memory that no array of ours has in one piece.

use crate::memory::{cart, eeprom_at, ld8, ld16, ld32, ram_at, st8, st16, st32};
use crate::{EWRAM, Machine, rom, theirs};
use guest::{Game, RAM, To};
use runtime::bus::{BIOS_SIZE, nowhere};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};

thread_local! {
    /// The console that runs here.
    static HERE: Cell<*mut Machine> = const { Cell::new(std::ptr::null_mut()) };
    static APART: RefCell<Apart> = RefCell::default();
}
pub fn here(m: &mut Machine) {
    HERE.set(m);
}

/// What was read where no memory has it all at once. Printed code may hold
/// references to some of these while it asks for the next,
/// `g[p].list[g[q].i]`, but only out of a `&Game`: nobody has one where there
/// is a `&mut Game`.
#[derive(Default)]
struct Apart {
    read: HashMap<(u32, Vec<u32>), *mut [u32]>,
    /// What takes writes that are lost: no later read finds them.
    written: Vec<*mut [u32]>,
    /// Where each of these is, how long it is, and its address.
    of: BTreeMap<usize, (usize, u32)>,
}
impl Apart {
    /// Somewhere that has `all`, which is at `a`, and stays as it is until
    /// they are freed. What is asked for over and over is there once.
    fn hold(&mut self, a: u32, all: Vec<u32>) -> *mut u8 {
        let new = |(_, all): &(u32, Vec<u32>)| Box::into_raw(all.clone().into_boxed_slice());
        let at = *self.read.entry((a, all)).or_insert_with_key(new);
        self.is_of(at, a);
        at.cast()
    }
    fn is_of(&mut self, at: *mut [u32], a: u32) {
        self.of.insert(at.cast::<u8>().addr(), (4 * at.len(), a));
    }
    /// The address of what is at `p`, in one of them.
    fn address(&self, p: usize) -> Option<u32> {
        let (&from, &(n, a)) = self.of.range(..=p).next_back()?;
        (p - from < n).then(|| a.wrapping_add((p - from) as u32))
    }
}
/// Frees what was read so far.
pub fn forget(_: &mut Game) {
    APART.with_borrow_mut(|a| {
        // SAFETY: each is from `into_raw`, once. There is no `&Game`, so no
        // reference.
        let free = |p| drop(unsafe { Box::from_raw(p) });
        if !a.of.is_empty() {
            let all = std::mem::take(a);
            all.read.into_values().chain(all.written).for_each(free);
        }
    });
}

/// Whether one of these is a pin of the cartridge's: its clock.
fn has_pins(o: usize, n: usize) -> bool {
    o < runtime::gpio::CONTROL as usize + 2 && o + n > runtime::gpio::DATA as usize
}

#[unsafe(no_mangle)]
fn gbaa_far(g: &Game, a: u32, n: usize, to: To) -> *const u8 {
    far(g.host.cast(), a, n, to, false)
}

/// Whether some of `n` bytes at `a` are the EEPROM's.
fn has_eeprom(m: &Machine, a: u32, n: usize) -> bool {
    eeprom_at(m, a) || eeprom_at(m, a.wrapping_add(n as u32 - 1))
}

/// Counts what is for nobody.
fn count(m: &Machine, a: u32, n: u32, write: bool) {
    if cart(m).lost(a, n, write) {
        native_host::nowhere(a, n);
    }
}

fn far(m: *mut Machine, a: u32, n: usize, to: To, write: bool) -> *const u8 {
    // SAFETY: as in `theirs`, and only looked at.
    let here = unsafe { &*m };
    count(here, a, n as u32, write);
    let o = (a & 0x1FF_FFFF) as usize;
    let lies = to.lies(a, n);
    let in_rom = matches!(a >> 24, 8..=0xD)
        && o + n <= rom().len()
        && !has_pins(o, n)
        && !has_eeprom(here, a, n);
    if lies && in_rom {
        return rom()[o..].as_ptr();
    }
    let all = match to {
        // As the CPU loads it: two bytes with their sign at an odd address
        // are the one there, with its.
        To::Signed if n == 2 && !lies => vec![load(m, a, 1) as u8 as i8 as u32],
        To::Signed | To::Unsigned => {
            let x = load(m, a, n as u32);
            assert!(n != 2 || x >> 16 == 0, "{}", guest::turned(a, x));
            vec![x]
        }
        To::Many(_) => many(m, a, n, lies),
    };
    APART.with_borrow_mut(|h| h.hold(a, all))
}

/// What is at each of the `n` bytes at `a`.
fn many(m: *mut Machine, a: u32, n: usize, lies: bool) -> Vec<u32> {
    let end = a.wrapping_add(n as u32 - 1);
    let bios = end < BIOS_SIZE as u32;
    let gone = |a| nowhere(a) && a >= BIOS_SIZE as u32;
    // Off its alignment a word comes turned, and a byte of it doesn't: who
    // has the reference isn't known to ask for one or the other. It is the
    // same where there is no memory, and in the BIOS, which reads as its last
    // opcode over and over.
    let same = a <= end && (bios && a.is_multiple_of(2) || gone(a) && gone(end));
    assert!(
        lies || same,
        "{n} bytes at {a:#010x}, off their alignment: what is there goes by how it is loaded"
    );
    let mut all = vec![0u32; n.div_ceil(4)];
    for i in 0..n {
        let at = a.wrapping_add(i as u32);
        // A wider load of the save is one byte of it, repeated.
        assert!(
            !matches!(at >> 24, 0xE | 0xF),
            "{n} bytes at {a:#010x}: at {at:#010x} is the save, which goes by how it is loaded"
        );
        // SAFETY: as in `load`.
        assert!(
            !eeprom_at(unsafe { &*m }, at),
            "{n} bytes at {a:#010x}: at {at:#010x} is the EEPROM, which goes by how it is loaded"
        );
        all[i / 4] |= load(m, at, 1) << (8 * (i % 4));
    }
    all
}

#[unsafe(no_mangle)]
fn gbaa_far_mut(g: &mut Game, a: u32, n: usize, to: To) -> *mut u8 {
    forget(g);
    far_mut(g.host.cast(), a, n, to)
}

fn far_mut(m: *mut Machine, a: u32, n: usize, to: To) -> *mut u8 {
    // What the BIOS, no memory or the cartridge has to take is lost, but for
    // the cartridge's pins. Elsewhere what a store does goes by its size: of a
    // byte the palette and VRAM take two, and OAM none.
    let o = (a & 0x1FF_FFFF) as usize;
    let end = a.wrapping_add(n as u32 - 1);
    // SAFETY: as in `far`.
    let eeprom = has_eeprom(unsafe { &*m }, a, n);
    assert!(
        nowhere(a) && nowhere(end) || matches!(a >> 24, 8..=0xD) && !has_pins(o, n) && !eeprom,
        "{n} bytes at {a:#010x}, to write at once: not all of them are in work RAM"
    );
    let was = far(m, a, n, to, true);
    // SAFETY: there are `n` bytes, and room for as many.
    let mut all = vec![0u32; n.div_ceil(4)];
    unsafe {
        all.as_mut_ptr()
            .cast::<u8>()
            .copy_from_nonoverlapping(was, n)
    };
    // One of its own, which nobody else looks at while it is written.
    let all = Box::into_raw(all.into_boxed_slice());
    APART.with_borrow_mut(|h| {
        h.written.push(all);
        h.is_of(all, a);
    });
    all.cast()
}

/// An index past a table's end. Of a table in another copy of a memory than
/// its first this finds the address in the first, which has the same around
/// it but at that memory's ends.
#[unsafe(no_mangle)]
fn gbaa_past(first: *mut u8, off: isize, n: usize, to: To, write: bool) -> *mut u8 {
    let m = HERE.get();
    assert!(!m.is_null(), "a table of no console");
    // SAFETY: `here`'s, whose game runs.
    let ram = unsafe { (*m).ram.start() };
    let rom = rom().as_ptr();
    let all = [
        (ram.addr(), EWRAM, 0x0200_0000),
        (ram.addr() + EWRAM, RAM - EWRAM, 0x0300_0000),
        (rom.addr(), crate::rom().len(), 0x0800_0000),
    ];
    let p = first.addr();
    let has = all.iter().find(|m| (m.0..m.0 + m.1).contains(&p));
    if let Some(&(from, size, start)) = has
        && let Some(o) = (p - from).checked_add_signed(off)
        && o + n <= size
        && !(write && start == 0x0800_0000)
    {
        return first.wrapping_offset(off);
    }
    let a = has.map(|m| m.2 + (p - m.0) as u32);
    let a = a.or_else(|| APART.with_borrow(|h| h.address(p)));
    let Some(a) = a.map(|a| a.wrapping_add(off as u32)) else {
        panic!("{off} bytes from a table's start, which is no address of the program's");
    };
    match ram_at(a) {
        Some(o) if to.lies(a, n) && (o < EWRAM) == (o + n <= EWRAM) && o + n <= RAM => {
            ram.wrapping_add(o)
        }
        _ if write => far_mut(m, a, n, to),
        _ => far(m, a, n, to, false).cast_mut(),
    }
}

#[unsafe(no_mangle)]
fn gbaa_load(g: &mut Game, a: u32, n: u32) -> u32 {
    let m = theirs(g);
    count(m, a, n, false);
    load(m, a, n)
}

fn load(m: *mut Machine, a: u32, n: u32) -> u32 {
    // SAFETY: as in `theirs`, and nothing of the game's is changed.
    let m = unsafe { &mut *m };
    match n {
        1 => ld8(m, a),
        // Off their alignment both come back turned, a half as a word.
        2 => ld16(m, a & !1).rotate_right(8 * (a & 1)),
        _ => ld32(m, a & !3).rotate_right(8 * (a & 3)),
    }
}

#[unsafe(no_mangle)]
fn gbaa_store(g: &mut Game, a: u32, n: u32, x: u32) {
    let g = theirs(g);
    count(g, a, n, true);
    match n {
        1 => st8(g, a, x),
        2 => st16(g, a & !1, x),
        _ => st32(g, a & !3, x),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::tests::interpreted;
    use guest::{Arr, Ptr};
    use std::panic::{AssertUnwindSafe, catch_unwind};

    /// A struct of halves.
    const SOME: To = To::Many(2);

    fn stops(f: impl FnOnce()) -> bool {
        catch_unwind(AssertUnwindSafe(f)).is_err()
    }

    /// A struct that is not in one memory as a whole is what is at each of
    /// its bytes, a device's too: no register here does anything when it is
    /// read. One with the save in it, which gives a wider load its byte
    /// repeated, stops the program, and so does one to write with a pin.
    #[test]
    fn past_the_end_of_a_memory_is_what_is_there() {
        let mut m = crate::tests::machine();
        m.bios_latch = 0x0102_0304;
        st16(&mut m, 0x0300_0000, 0x0100);
        st16(&mut m, 0x0300_7FFE, 0xFFFE);
        let mut g = m.game(0);
        let bytes = |p: *const u8, n| unsafe { std::slice::from_raw_parts(p, n) }.to_vec();
        for n in [2, 4, 7744, 0x4000] {
            let all = bytes(gbaa_far(&g, 0, n, SOME), n);
            assert!((0..n).all(|i| all[i] == 4 - i as u8 % 4));
            assert_eq!(bytes(gbaa_far_mut(&mut g, 0, n, SOME), n), all);
        }
        assert_eq!(bytes(gbaa_far(&g, 0x0800_0100, 8, SOME), 8), [7; 8]);
        assert_eq!(bytes(gbaa_far(&g, 0x0800_01FE, 2, SOME), 2), [7; 2]);
        assert_eq!(
            bytes(gbaa_far(&g, 0x0300_7FFE, 4, SOME), 4),
            [0xFE, 0xFF, 0, 1]
        );
        st16(theirs(&mut g), 0x0400_0008, 0x1234);
        assert_eq!(
            bytes(gbaa_far(&g, 0x0400_0006, 4, SOME), 4)[2..],
            [0x34, 0x12]
        );
        let wild = |a: u32, n: usize| stops(|| _ = gbaa_far(&g, a, n, SOME));
        assert!(wild(0x0E00_0000, 4) && wild(0x0DFF_FFFC, 8));
        let mut wild = |a: u32, n: usize| stops(|| _ = gbaa_far_mut(&mut g, a, n, SOME));
        assert!(wild(0x0300_7FFE, 4) && wild(0x0800_00C4, 2));
        // What a store does there goes by its size.
        assert!(wild(0x0400_0000, 4) && wild(0x0500_0000, 4));
        assert!(wild(0x0600_0000, 4) && wild(0x0700_0000, 4));
        assert!(!wild(0x0800_0100, 8));
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Thing {
        word: u32,
        half: u16,
        signed: i16,
        bytes: Arr<u8, 4>,
    }

    /// Off its alignment what a struct's fields give is what the interpreter
    /// loads, where that is the same whoever loads it, and a number's always.
    #[test]
    fn off_its_alignment_is_as_the_interpreter_has_it() {
        let mut m = crate::tests::machine();
        m.bios_latch = 0xE55E_C002;
        let theirs = |a| interpreted(runtime::Timing::Native, 0xE55E_C002, a);
        let signed = |a: u32, x: u32| match a & 1 {
            0 => x as i16,
            _ => x as i8 as i16,
        };
        // The BIOS's last opcode as a pointer, and the null pointer's.
        for a in (0xE55E_C000..0xE55E_C008).chain([0, 2, 0x3FF2, 0xFFFF_FFF1]) {
            let mut g = m.game(0);
            let p = Ptr::<Thing>::at(a);
            for written in [false, true] {
                let x = &g[p];
                assert_eq!(x.word, theirs(a)[2], "at {a:#x}, {written}");
                assert_eq!(x.half as u32, theirs(a + 4)[1], "at {a:#x}");
                assert_eq!(x.signed, signed(a, theirs(a + 6)[1]), "at {a:#x}");
                for i in 0..4 {
                    assert_eq!(x.bytes[i] as u32, theirs(a + 8 + i)[0], "at {a:#x}");
                }
                g[p].word = 5;
                g[p].bytes[3u8] = 6;
            }
        }
        // The cartridge has 7 all over, but for its end.
        for a in [1, 2, 3, 0x0800_01FD, 0x0800_01FF, 0x0800_0301, 0x0886_1552] {
            let g = m.game(0);
            let x = theirs(a);
            assert_eq!(g[Ptr::<u32>::at(a)], x[2], "at {a:#x}");
            assert_eq!(g[Ptr::<Ptr<u8>>::at(a)].addr(), x[2], "at {a:#x}");
            // What is turned past a half's 16 bits is no half.
            if x[1] >> 16 == 0 {
                assert_eq!(g[Ptr::<u16>::at(a)] as u32, x[1], "at {a:#x}");
                assert_eq!(Ptr::<u16>::at(a).load(&mut m.game(0)) as u32, x[1]);
            } else {
                assert!(stops(|| _ = g[Ptr::<u16>::at(a)]), "at {a:#x}");
                let mut g = m.game(0);
                assert!(stops(|| _ = Ptr::<u16>::at(a).load(&mut g)), "at {a:#x}");
            }
            assert_eq!(g[Ptr::<i16>::at(a)], signed(a, x[1]), "at {a:#x}");
        }
        st32(&mut m, 0x0200_0100, 0x8899_AABB);
        st32(&mut m, 0x0600_0100, 0x8899_AABB);
        st8(&mut m, 0x0E00_0000, 0x12);
        let mut g = m.game(0);
        for a in [0x0200_0101, 0x0600_0101] {
            assert_eq!(g[Ptr::<u32>::at(a)], 0xBB88_99AA);
            assert_eq!(g[Ptr::<i16>::at(a)], 0xAAu8 as i8 as i16);
        }
        // Here a word comes turned and a byte doesn't.
        for a in [
            0x0200_0102,
            0x0600_0102,
            0x0800_0102,
            0x0E00_0002,
            0x3FFE,
            1,
        ] {
            assert!(stops(|| _ = g[Ptr::<Thing>::at(a)].word), "at {a:#x}");
        }
        for a in [0x0200_0102, 0x0600_0102] {
            assert!(stops(|| g[Ptr::<u32>::at(a)] = 1), "at {a:#x}");
        }
    }

    /// Behind the largest cartridge the EEPROM has its last addresses, where a
    /// half is its answer and anything else the cartridge's.
    #[test]
    fn a_reference_to_the_eeprom_is_to_no_cartridge() {
        let big = vec![7u8; 32 << 20].leak();
        let mut m = crate::tests::machine();
        m.hw.save = runtime::save::Save::new(runtime::save::Kind::Eeprom);
        crate::tests::CART.set(big);
        let mut g = m.game(0);
        for a in [0x0DFF_FF00, 0x0DFF_FFFE] {
            assert_eq!(Ptr::<u16>::at(a).load(&mut g), 1);
            assert_eq!(g[Ptr::<u16>::at(a)], 1, "at {a:#x}");
            assert!(stops(|| g[Ptr::<u16>::at(a)] = 0), "at {a:#x}");
        }
        assert_eq!(g[Ptr::<u16>::at(0x0DFF_FEFE)], 0x0707);
        assert_eq!(g[Ptr::<u16>::at(0x09FF_FF00)], 0x0707);
        assert!(stops(|| _ = g[Ptr::<[u16; 2]>::at(0x0DFF_FEFE)]));
    }

    /// An index past all of the memory that a table is in is what the machine
    /// has there.
    #[test]
    fn past_a_tables_memory_is_what_is_there() {
        let mut m = crate::tests::machine();
        m.bios_latch = 0xE55E_C002;
        st16(&mut m, 0x0200_0000, 0x1111);
        st16(&mut m, 0x0300_0010, 0x2222);
        st16(&mut m, 0x0600_0010, 0x3333);
        st16(&mut m, 0x0400_0008, 0x1234);
        let (ram, rom) = (0x0203_FF00, 0x0800_0100);
        let to = |from: u32, a: u32| a.wrapping_sub(from) as i32 / 2;
        let mut g = m.game(0);
        let t = Ptr::<Arr<u16, 2>>::at(ram);
        for from in [ram, rom, 0, 0xE55E_C000] {
            let t = Ptr::<Arr<u16, 2>>::at(from);
            let all = [
                (0x0200_0000, 0x1111),
                (0x0204_0000, 0x1111),
                (0x0300_0010, 0x2222),
                (0x0600_0010, 0x3333),
                (0x0400_0008, 0x1234),
                (0x0800_01FE, 0x0707),
                (0x0800_0300, 0x0180),
                (0x1000_0000, 0),
                (4, 0xC002),
                (6, 0xE55E),
            ];
            for (a, x) in all {
                assert_eq!(g[t][to(from, a)], x, "{a:#x} from {from:#x}");
            }
        }
        g[t][to(ram, 0x0300_0010)] = 5;
        g[t][to(ram, 0x0204_0000)] += 1;
        for a in [0, 0x0800_0100, 0x1000_0000] {
            g[t][to(ram, a)] = 9;
        }
        assert!(stops(|| g[t][to(ram, 0x0600_0010)] = 5));
        assert!(stops(|| g[t][to(ram, 0x0E00_0000)] = 5));
        assert_eq!(
            (g[t][to(ram, 0x0300_0010)], g[t][to(ram, 0x0200_0000)]),
            (5, 0x1112)
        );
        assert_eq!(
            (g[t][to(ram, 0)], g[t][to(ram, 0x0800_0100)]),
            (0xC002, 0x0707)
        );
        // One that is no table of the program's.
        assert!(stops(|| _ = Arr([1u16, 2])[7]));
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
        let at = |a: u32| unsafe { &*gbaa_far(&g, a, 4, SOME).cast::<[u8; 4]>() };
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
