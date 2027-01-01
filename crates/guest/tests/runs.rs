//! Printed functions are Rust that runs.
#![cfg(target_os = "linux")]

use guest::{Arr, At, Part, Ptr, at, bits, mul_hi, uninit, with_bits};
use printed::{Actor, D_02000100, DYING};

#[allow(unused, const_item_mutation, non_upper_case_globals, clippy::all)]
#[rustfmt::skip]
mod printed;

#[test]
fn words() {
    assert_eq!(mul_hi(0x8000_0000u32, 6), 3);
    assert_eq!(mul_hi(-0x8000_0000i32, 6), -3);
    let p = Ptr::<Actor>::at(0x100);
    assert_eq!(p.add(-1).addr(), 0x100 - 20);
    assert_eq!(p.u16(-4).ptr().addr(), 0xfc);
    assert_eq!((-0x10i32).nth(3u8, 8), 8);
    assert!(p.cast::<u8>().add(4i8) > Ptr::at(0x103));
    let t = Arr([1u8, 2, 3]);
    assert_eq!((t[2], t[0u8], uninit::<u16>()), (3, 1, 0));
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
        half: unsafe { std::mem::zeroed() },
        bytes: unsafe { std::mem::zeroed() },
        all: [0x1122_3344, 5],
    };
    assert_eq!((size_of::<Any>(), *x.half, x.bytes[0]), (8, 0x1122, 0x44));
    *x.half = 0xaabb;
    x.bytes[1] = 7;
    assert_eq!(x.all, [0xaabb_0744, 5]);
    assert_eq!((bits(0xabcdu16, 4, 8), bits(!0u32, 0, 32)), (0xbc, !0));
    assert_eq!(with_bits(0xffffu16, 4, 3, 0x1au32), 0xffaf);
    assert_eq!(with_bits(0u8, 7, 1, true), 0x80);
    // Past the end of a table, as C's code goes.
    let t = [Arr([1u16, 2]), Arr([3, 4])];
    assert_eq!((t[0][3u8], t[1][-1]), (4, 2));
}

/// Runs `f` as the game would be: the ROM and its work RAM at their own
/// addresses, and a stack below 4 GB.
mod low {
    use std::ffi::{c_int, c_long, c_void};
    use std::ptr::null_mut;

    unsafe extern "C" {
        fn mmap(at: *mut c_void, n: usize, p: c_int, f: c_int, fd: c_int, o: c_long)
        -> *mut c_void;
        fn pthread_attr_init(a: *mut c_void) -> c_int;
        fn pthread_attr_setstack(a: *mut c_void, at: *mut c_void, n: usize) -> c_int;
        fn pthread_create(
            t: *mut usize,
            a: *const c_void,
            f: extern "C" fn(*mut c_void) -> *mut c_void,
            x: *mut c_void,
        ) -> c_int;
        fn pthread_join(t: usize, r: *mut *mut c_void) -> c_int;
    }

    /// `n` bytes of zeros at `at`, where nothing else is.
    fn map(at: usize, n: usize) {
        // Private, anonymous, at this address or not at all; to read and write.
        let p = unsafe { mmap(at as *mut c_void, n, 3, 0x10_0022, -1, 0) };
        assert_eq!(p as usize, at, "no memory at {at:#x}");
    }

    pub fn run(f: extern "C" fn(*mut c_void) -> *mut c_void) {
        const STACK: (usize, usize) = (0x1000_0000, 0x10_0000);
        map(0x0200_0000, 0x4_0000);
        map(0x0800_0000, 0x1_0000);
        map(STACK.0, STACK.1);
        let mut attr = [0u64; 16];
        let attr = attr.as_mut_ptr().cast();
        let (mut thread, mut bad) = (0, null_mut());
        // SAFETY: the thread has the stack to itself and is waited for.
        unsafe {
            assert_eq!(pthread_attr_init(attr), 0);
            assert_eq!(
                pthread_attr_setstack(attr, STACK.0 as *mut c_void, STACK.1),
                0
            );
            assert_eq!(pthread_create(&mut thread, attr, f, null_mut()), 0);
            assert_eq!(pthread_join(thread, &mut bad), 0);
        }
        assert!(bad.is_null(), "the printed code panicked");
    }
}

/// The compiled print run from its start: what the ARM code's comments say
/// it does, it does.
#[test]
fn what_is_printed_runs() {
    extern "C" fn run(_: *mut std::ffi::c_void) -> *mut std::ffi::c_void {
        let done = std::panic::catch_unwind(|| {
            let (mut friend, counter) = (Ptr::<Actor>::at(0x0200_1000), 0x0200_2000u32);
            let mut who = D_02000100.ptr();
            who.health = 3;
            who.friend = friend;
            *who.u32(0x10) = counter;
            *counter.i16(0x3c) = 4;
            friend.state = 1;
            for (i, x) in [10, 20, 30, 40].into_iter().enumerate() {
                *at(0x0800_01b2).nth(i as u32, 4).u16(0) = x;
            }
            printed::f_080000d0();
            // Counted to 5, not yet over.
            assert_eq!((*counter.i16(0x3c), *0x0200_0120u32.u32(0)), (5, 0));
            // Its health is gone, and with it its friend.
            assert_eq!((who.health, who.state), (0, DYING));
            assert_eq!(friend.state, DYING);
            assert!(who.friend == Ptr::NULL);
            // The table's sum, the swapped words, the sum of two.
            let sums = [0x124, 0x128, 0x12c].map(|o| *0x0200_0000u32.u32(o));
            assert_eq!(sums, [100, 0x709, 30]);
            printed::f_080000d0();
            assert_eq!((*counter.i16(0x3c), *0x0200_0120u32.u32(0)), (0, 1));
        });
        done.is_err() as usize as *mut _
    }
    low::run(run);
}
