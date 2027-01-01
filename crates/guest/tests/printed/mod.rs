//! What the lifter prints of some made-up functions
//! (`crates/lifter/src/tests.rs`), with what they name written out by hand.

use guest::{At as _, Addr as _, Arr, Place, Ptr, at, call, func, uninit};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Actor {
    pub f0: u32,
    pub health: i16,
    pub state: u8,
    pub f7: u8,
    pub friend: Ptr<Actor>,
    pub fc: Arr<u32, 2>,
}
const _: () = assert!(size_of::<Actor>() == 20);
pub const DYING: u8 = 2;

pub const D_02000100: Place<Actor> = Place::at(0x0200_0100);
const D_02000120: Place<u32> = Place::at(0x0200_0120);
const D_02000124: Place<u32> = Place::at(0x0200_0124);
const D_02000128: Place<u32> = Place::at(0x0200_0128);
const D_0200012c: Place<u32> = Place::at(0x0200_012c);
const D_02000204: Place<u32> = Place::at(0x0200_0204);

mod functions {
    pub mod f_0800013e {
        pub const AT: u32 = 0x0800_013f;
    }
}
fn call(f: u32, a: &[u32]) -> u32 {
    match f {
        functions::f_0800013e::AT => f_0800013e(a[0]),
        _ => panic!("no function at {f:#x}"),
    }
}

// ----

pub fn f_080000d0() {
    *D_02000120 = f_08000104(D_02000100.ptr()) as u32;
    f_08000120(D_02000100.ptr(), 3);
    *D_02000124 = f_0800013e(4);
    let v1: u32 = f_08000162(); // 0x080000ee-r0
    *D_02000128 = v1;
    *D_0200012c = f_0800018c(v1, uninit(), uninit(), uninit());
}

pub fn f_08000104(a0: Ptr<Actor>) -> bool {
    let v1: u32 = *a0.u32(0x10); // 0x08000104-r1
    let v2: i16 = *v1.i16(0x3c) + 1; // 0x0800010e-r2
    *v1.i16(0x3c) = v2;
    if v2 <= 5 {
        return false;
    }
    *v1.u16(0x3c) = 0;
    true
}

pub fn f_08000120(mut who: Ptr<Actor>, a1: u32) {
    let health: u32 = who.health as u32 - a1; // 0x08000124-r2
    who.health = health as i16;
    if health as i32 <= 0 {
        who.state = DYING;
        let mut friend: Ptr<Actor> = who.friend; // 0x08000130-r1
        if friend != Ptr::NULL {
            friend.state = DYING;
            who.friend = Ptr::NULL;
        }
    }
}

pub fn f_0800013e(a0: u32) -> u32 {
    if a0 as i32 <= 0 {
        return 0;
    }
    let mut v1: u32 = 0; // 0x0800015a-r0
    let mut i: i32 = 0; // 0x0800014c-join-r1
    loop {
        v1 += *at(0x080001b2).nth(i, 4).u16(0) as u32;
        i += 1;
        if a0 as i32 <= i {
            break;
        }
    }
    v1
}

pub fn f_08000162() -> u32 {
    let mut buf: Arr<u32, 2> = uninit(); // stack.0xc
    buf[0] = 7;
    buf[1] = 9;
    f_08000182(buf.first());
    buf[0] | buf[1] << 8
}

pub fn f_08000182(mut a0: Ptr<u32>) {
    let v1: u32 = *a0; // 0x08000182-r1
    *a0 = *a0.add(1);
    *a0.add(1) = v1;
}

pub fn f_0800018c(a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    *D_02000204 = func!(f_0800013e);
    let v1: u32 = *D_02000204; // 0x08000194-r1
    call!(v1, 2)
}
