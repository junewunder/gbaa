//! What the lifter prints of some made-up functions
//! (`crates/lifter/src/tests.rs`), with what they name written out by hand.

use super::console::{Exit, Game, call};
use guest::{Arr, At as _, Console as _, Ptr, at, func, stack, uninit};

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

pub const D_02000100: Ptr<Actor> = Ptr::at(0x0200_0100);
const D_02000120: Ptr<u32> = Ptr::at(0x0200_0120);
const D_02000124: Ptr<u32> = Ptr::at(0x0200_0124);
const D_02000128: Ptr<u32> = Ptr::at(0x0200_0128);
const D_0200012c: Ptr<u32> = Ptr::at(0x0200_012c);
const D_02000204: Ptr<u32> = Ptr::at(0x0200_0204);

pub mod functions {
    pub mod f_0800013e {
        pub const AT: u32 = 0x0800_013f;
    }
}

// ----

#[stack(0x8)]
pub fn f_080000d0(g: &mut Game) -> Result<(), Exit> {
    g[D_02000120] = f_08000104(D_02000100, g) as u32;
    f_08000120(D_02000100, 3, g);
    g[D_02000124] = f_0800013e(4, g);
    let v1: u32 = f_08000162(g); // 0x080000ee-r0
    g[D_02000128] = v1;
    g[D_0200012c] = f_0800018c(v1, uninit(), uninit(), uninit(), g)?;
    Ok(())
}

pub fn f_08000104(a0: Ptr<Actor>, g: &mut Game) -> bool {
    let v1: u32 = g[a0.u32(0x10)]; // 0x08000104-r1
    let v2: i16 = v1.i16(0x3c).load(g) + 1; // 0x0800010e-r2
    v1.i16(0x3c).store(v2, g);
    if v2 <= 5 {
        return false;
    }
    v1.u16(0x3c).store(0, g);
    true
}

pub fn f_08000120(who: Ptr<Actor>, a1: u32, g: &mut Game) {
    let health: u32 = g[who].health as u32 - a1; // 0x08000124-r2
    g[who].health = health as i16;
    if health as i32 <= 0 {
        g[who].state = DYING;
        let friend: Ptr<Actor> = g[who].friend; // 0x08000130-r1
        if friend != Ptr::NULL {
            g[friend].state = DYING;
            g[who].friend = Ptr::NULL;
        }
    }
}

pub fn f_0800013e(a0: u32, g: &mut Game) -> u32 {
    if a0 as i32 <= 0 {
        return 0;
    }
    let mut v1: u32 = 0; // 0x0800015a-r0
    let mut i: i32 = 0; // 0x0800014c-join-r1
    loop {
        v1 += at(0x080001b2).nth(i, 4).u16(0).load(g) as u32;
        i += 1;
        if a0 as i32 <= i {
            break;
        }
    }
    v1
}

#[stack(0xc)]
pub fn f_08000162(g: &mut Game) -> u32 {
    let buf: Ptr<Arr<u32, 2>> = g.local(0); // stack.0xc
    g[buf][0] = 7;
    g[buf][1] = 9;
    f_08000182(buf.first(), g);
    g[buf][0] | g[buf][1] << 8
}

pub fn f_08000182(a0: Ptr<u32>, g: &mut Game) {
    let v1: u32 = a0.load(g); // 0x08000182-r1
    a0.store(a0.add(1).load(g), g);
    a0.add(1).store(v1, g);
}

#[stack(0x4)]
pub fn f_0800018c(a0: u32, a1: u32, a2: u32, a3: u32, g: &mut Game) -> Result<u32, Exit> {
    g[D_02000204] = func!(f_0800013e);
    let v1: u32 = g[D_02000204]; // 0x08000194-r1
    call(v1, &[2], g)
}
