//! Printed functions are Rust that runs.

use console::Game;
use guest::{
    Arr, At, Console, Part, Ptr, bits, div, mul_hi, ptr, rem, shl, shr, uninit, with_bits,
};
use printed::{Actor, D_02000100, DYING};

#[allow(unused, non_upper_case_globals, clippy::all)]
#[rustfmt::skip]
mod printed;

/// A console with one device: a word at 0x04000000 that counts its loads.
mod console {
    use super::printed::{f_0800013e, functions};
    use guest::{RAM, Ram};
    use std::cell::Cell;

    #[derive(Debug)]
    pub struct Exit;
    pub struct Game {
        ram: Vec<u32>,
        sp: u32,
        pub device: u32,
    }
    guest::game!(Game);

    #[repr(align(4))]
    struct Rom([u8; 0x200]);
    /// 10, 20, 30 and 40, a word each, at 0x080001b2, and a byte at 0x080001a1.
    static ROM: Rom = {
        let mut rom = [0; 0x200];
        let mut i = 0;
        while i < 4 {
            rom[0x1b2 + 4 * i] = 10 * (i as u8 + 1);
            i += 1;
        }
        rom[0x1a1] = 0x94;
        Rom(rom)
    };

    impl guest::Console for Game {
        fn rom() -> &'static [u8] {
            &ROM.0
        }
        fn ram(&self) -> &Ram {
            // SAFETY: as many bytes.
            unsafe { &*self.ram.as_ptr().cast() }
        }
        fn ram_mut(&mut self) -> &mut Ram {
            // SAFETY: as above.
            unsafe { &mut *self.ram.as_mut_ptr().cast() }
        }
        fn far(&self, a: u32, n: usize) -> *const u8 {
            ROM.0[(a - 0x0800_0000) as usize..][..n].as_ptr()
        }
        fn far_mut(&mut self, a: u32, _: usize) -> *mut u8 {
            panic!("no struct to write at {a:#x}")
        }
        fn load(&mut self, a: u32, n: u32) -> u32 {
            if a == 0x0400_0000 {
                self.device += 1;
                return self.device;
            }
            // As the CPU has it: off its alignment it comes turned.
            let at = a & !(n - 1);
            let byte = |a: u32| match a >> 24 {
                2 => self.ram().0[a as usize % 0x4_0000],
                _ => ROM.0[(a - 0x0800_0000) as usize],
            };
            let x = (0..n).fold(0, |x, i| x | (byte(at + i) as u32) << (8 * i));
            x.rotate_right(8 * (a & (n - 1)))
        }
        fn store(&mut self, a: u32, _: u32, x: u32) {
            assert_eq!(a, 0x0400_0000);
            self.device = x;
        }
        fn sp(&mut self) -> &mut u32 {
            &mut self.sp
        }
        type Exit = Exit;
        fn idle(&mut self) -> Result<(), Exit> {
            Err(Exit)
        }
        fn waited(&mut self) -> Result<(), Exit> {
            Ok(())
        }
        fn spin(&mut self, _: u32) -> Result<(), Exit> {
            Err(Exit)
        }
    }

    thread_local!(static RAM_AT: Cell<usize> = const { Cell::new(0) });
    #[unsafe(no_mangle)]
    fn gbaa_in_one(a: *const u8, b: *const u8, bytes: usize) -> bool {
        let ram = RAM_AT.get();
        let all = ram..ram + RAM + 1;
        all.contains(&a.addr()) && all.contains(&b.addr()) && all.contains(&(b.addr() + bytes))
    }

    pub fn new() -> Game {
        let g = Game {
            ram: vec![0; RAM / 4],
            sp: 0x0300_7f00,
            device: 0,
        };
        RAM_AT.set(g.ram.as_ptr().addr());
        g
    }

    pub fn call(f: u32, a: &[u32], g: &mut Game) -> Result<u32, Exit> {
        match f {
            functions::f_0800013e::AT => Ok(f_0800013e(a[0], g)),
            _ => panic!("no function at {f:#x}"),
        }
    }
}

#[test]
fn words() {
    assert_eq!(mul_hi(0x8000_0000u32, 6), 3);
    assert_eq!(mul_hi(-0x8000_0000i32, 6), -3);
    let p = Ptr::<Actor>::at(0x100);
    assert_eq!(p.add(-1).addr(), 0x100 - 20);
    assert_eq!(p.u16(-4).addr(), 0xfc);
    assert_eq!((-0x10i32).nth(3u8, 8), 8);
    assert!(p.cast::<u8>().add(4i8) > Ptr::at(0x103));
    let t = Arr([1u8, 2, 3]);
    assert_eq!((t[2], t[0u8]), (3, 1));
    // Nothing that does by chance.
    assert!(uninit::<u16>() != 0 && uninit::<Arr<u8, 5>>()[4] != 0);
    assert!(!uninit::<bool>());
    // As the ARM shifts and its routines divide.
    assert_eq!(
        (shl(1u32, 31), shl(1u32, 32), shl(3u8, 7u8)),
        (1 << 31, 0, 0x80)
    );
    assert_eq!((shr(-8i32, 1), shr(-8i32, 99), shr(!0u32, 32)), (-4, -1, 0));
    assert_eq!(
        (div(7, -2), div(7, 0), div(i32::MIN, -1)),
        (-3, 0, i32::MIN)
    );
    assert_eq!((rem(7, -2), rem(7u32, 0), rem(i32::MIN, -1)), (1, 0, 0));
}

/// An index goes past a table's end as far as the memory it is in does.
#[test]
fn past_a_table() {
    let p = Ptr::<Arr<u16, 2>>::at(0x0200_0100);
    let mut g = console::new();
    g[p.cast::<u16>().add(-3)] = 7;
    g[p][5] = 9;
    assert_eq!((g[p][-3], g[p.cast::<u16>().add(5)]), (7, 9));
    assert_eq!(ptr!(p[-3]).addr(), 0x0200_00fa);
    for wild in [0x10_0000, -0x81] {
        let all = std::panic::AssertUnwindSafe(&g);
        assert!(std::panic::catch_unwind(|| all[p][wild]).is_err());
    }
}

/// Where the parts of a struct are, and what is anywhere.
#[test]
fn addresses() {
    let p = Ptr::<Actor>::at(0x0200_0100);
    assert_eq!(ptr!(p.friend).addr(), 0x0200_0108);
    let mut g = console::new();
    g[p].state = 1;
    assert_eq!(ptr!(p.fc[g[p].state]).addr(), 0x0200_0110);
    let all = Ptr::<Arr<Actor, 4>>::at(0x0200_0100);
    assert_eq!(ptr!(all[2].fc[-1]).addr(), 0x0200_0100 + 40 + 8);
    // RAM is there again every 256 KB, and a store there is one.
    Ptr::<u16>::at(0x0204_0104).store(0xfffe, &mut g);
    assert_eq!(g[p].health, -2);
    assert_eq!(p.load(&mut g).health, -2);
    let device = Ptr::<u16>::at(0x0400_0000);
    device.store(7, &mut g);
    assert_eq!((device.load(&mut g), device.load(&mut g)), (8, 9));
}

/// Four bytes are where they are, a word off a multiple of 4 is as the CPU
/// has it.
#[test]
fn bytes_are_no_word() {
    let mut g = console::new();
    let at = Ptr::<Arr<u8, 4>>::at(0x0800_01b3);
    assert_eq!(at.load(&mut g), Arr([0, 0, 0, 20]));
    assert_eq!(at.cast::<u32>().load(&mut g), 10 << 24);
}

/// Two bytes at an odd address: the one there, with its sign or none.
#[test]
fn a_half_at_an_odd_address() {
    let mut g = console::new();
    let ram = Ptr::<Arr<u8, 4>>::at(0x0200_0100);
    g[ram] = Arr([1, 0x85, 3, 4]);
    for (at, byte) in [(0x0200_0101, 0x85u8), (0x0200_0103, 4), (0x0800_01a1, 0x94)] {
        assert_eq!(at.u16(0).load(&mut g), byte as u16, "{at:#x}");
        assert_eq!(at.i16(0).load(&mut g), byte as i8 as i16, "{at:#x}");
    }
}

/// No reference is to where its type can't lie, in the cartridge or in RAM.
#[test]
fn off_its_alignment_is_no_reference() {
    for at in [0x0800_01b2, 0x0200_0100] {
        let g = console::new();
        assert_eq!(
            g[Ptr::<u16>::at(at)] as u8,
            if at >> 24 == 8 { 10 } else { 0 }
        );
        let odd = std::panic::AssertUnwindSafe(|| g[Ptr::<u16>::at(at + 1)]);
        assert!(std::panic::catch_unwind(odd).is_err());
    }
}

/// Fields over one another, and bits of a unit.
#[test]
fn shared_bytes() {
    #[repr(C)]
    struct Any {
        half: Part<u16, 2>,
        bytes: Part<Arr<u8, 4>, 0>,
        all: [u32; 2],
    }
    let mut x = Any {
        half: uninit(),
        bytes: uninit(),
        all: [0x1122_3344, 5],
    };
    assert_eq!((size_of::<Any>(), *x.half, x.bytes[0]), (8, 0x1122, 0x44));
    *x.half = 0xaabb;
    x.bytes[1] = 7;
    assert_eq!(x.all, [0xaabb_0744, 5]);
    let p = Ptr::<Any>::at(0x100);
    assert_eq!(ptr!(*p.half).addr(), 0x102);
    assert_eq!(ptr!(p.bytes[3]).addr(), 0x103);
    assert_eq!((bits(0xabcdu16, 4, 8), bits(!0u32, 0, 32)), (0xbc, !0));
    assert_eq!(with_bits(0xffffu16, 4, 3, 0x1au32), 0xffaf);
    assert_eq!(with_bits(0u8, 7, 1, true), 0x80);
}

/// The compiled print run from its start: what the ARM code's comments say
/// it does, it does.
#[test]
fn what_is_printed_runs() {
    let mut g = console::new();
    let g: &mut Game = &mut g;
    let (friend, counter) = (Ptr::<Actor>::at(0x0200_1000), 0x0200_2000u32);
    let who = D_02000100;
    g[who].health = 3;
    g[who].friend = friend;
    g[who.u32(0x10)] = counter;
    g[counter.i16(0x3c)] = 4;
    g[friend].state = 1;
    printed::f_080000d0(g).unwrap();
    // Counted to 5, not yet over.
    assert_eq!((g[counter.i16(0x3c)], g[0x0200_0120u32.u32(0)]), (5, 0));
    // Its health is gone, and with it its friend.
    assert_eq!((g[who].health, g[who].state), (0, DYING));
    assert_eq!(g[friend].state, DYING);
    assert!(g[who].friend == Ptr::NULL);
    // The table's sum, the swapped words, the sum of two.
    let sums = [0x124, 0x128, 0x12c].map(|o| g[0x0200_0000u32.u32(o)]);
    assert_eq!(sums, [100, 0x709, 30]);
    printed::f_080000d0(g).unwrap();
    assert_eq!((g[counter.i16(0x3c)], g[0x0200_0120u32.u32(0)]), (0, 1));
    // Its stack is given back, and the local was where the machine has it:
    // under the 8 bytes of its caller's and the 4 of its own return address.
    assert_eq!(*g.sp(), 0x0300_7f00);
    let buf = Ptr::<[u32; 2]>::at(0x0300_7f00 - 8 - 12);
    assert_eq!(g[buf], [9, 7]);
}
