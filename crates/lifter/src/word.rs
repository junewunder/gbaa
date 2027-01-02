//! What is done with words, whoever does it: the rules, the tree and the
//! runs of the check. Apart from them, because every verdict rests on this
//! file and on few of theirs ([`crate::verdicts`]).

use crate::value::{Bin, Rel};
use codegen::types::Ty;

/// A value's Rust type. A value's *word* is its extension to 32 bits.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum T {
    Bool,
    U8,
    U16,
    U32,
    I8,
    I16,
    I32,
    Ptr(Ty),
    /// So many words at once: what a function gives that gives more than one
    /// thing.
    Words(u8),
}

impl T {
    pub fn bits(&self) -> u8 {
        match self {
            T::Bool => 1,
            T::U8 | T::I8 => 8,
            T::U16 | T::I16 => 16,
            _ => 32,
        }
    }
    pub fn signed(&self) -> bool {
        matches!(self, T::I8 | T::I16 | T::I32)
    }
    pub fn of(t: &Ty) -> Option<T> {
        Some(match t {
            Ty::U8 => T::U8,
            Ty::U16 => T::U16,
            Ty::U32 => T::U32,
            Ty::I8 => T::I8,
            Ty::I16 => T::I16,
            Ty::I32 => T::I32,
            Ty::Ptr(t) => T::Ptr((**t).clone()),
            _ => return None,
        })
    }
    pub fn int(bits: u8, signed: bool) -> T {
        match (bits, signed) {
            (8, false) => T::U8,
            (8, true) => T::I8,
            (16, false) => T::U16,
            (16, true) => T::I16,
            (_, false) => T::U32,
            (_, true) => T::I32,
        }
    }
    /// The word of this type's value whose low bits are `x`'s.
    pub fn wrap(&self, x: u32) -> u32 {
        match self {
            T::Bool => (x != 0) as u32,
            T::U8 => x as u8 as u32,
            T::U16 => x as u16 as u32,
            T::I8 => x as i8 as i32 as u32,
            T::I16 => x as i16 as i32 as u32,
            _ => x,
        }
    }
}

/// Whether `v` can be the address of something in RAM or ROM.
pub fn pointer(v: u32) -> bool {
    (0x0200_0000..0x0a00_0000).contains(&v)
}

pub fn mask(n: u8) -> u32 {
    if n >= 32 { !0 } else { (1 << n) - 1 }
}

pub fn eval_bin(o: Bin, a: u32, b: u32) -> Option<u32> {
    Some(match o {
        Bin::Add => a.wrapping_add(b),
        Bin::Sub => a.wrapping_sub(b),
        Bin::Mul => a.wrapping_mul(b),
        Bin::And => a & b,
        Bin::Or => a | b,
        Bin::Xor => a ^ b,
        // As the ARM's shifts by a register: the low byte, 32 and over
        // shifts everything out.
        Bin::Shl => {
            if b & 0xff < 32 {
                a << (b & 0xff)
            } else {
                0
            }
        }
        Bin::Shr => {
            if b & 0xff < 32 {
                a >> (b & 0xff)
            } else {
                0
            }
        }
        Bin::Sar => ((a as i32) >> (b & 0xff).min(31)) as u32,
        Bin::Ror => a.rotate_right(b & 31),
        Bin::SDiv if b != 0 => (a as i32).wrapping_div(b as i32) as u32,
        Bin::UDiv if b != 0 => a / b,
        Bin::SRem if b != 0 => (a as i32).wrapping_rem(b as i32) as u32,
        Bin::URem if b != 0 => a % b,
        Bin::MulHiU => ((a as u64 * b as u64) >> 32) as u32,
        Bin::MulHiS => ((a as i32 as i64 * b as i32 as i64) >> 32) as u32,
        _ => return None,
    })
}

/// How many of r0-r3 a BIOS call reads, and whether it gives something in r0
/// (GBATEK). `None`: there is no such call, or nobody says.
pub fn bios_takes(n: u8) -> Option<(usize, bool)> {
    Some(match n {
        // It starts the program anew, or waits.
        0 | 2 | 3 | 5 | 0x26 => (0, false),
        1 => (1, false),
        4 => (2, false),
        0x06 | 0x07 | 0x0a => (2, true),
        0x08 | 0x09 => (1, true),
        0x0b | 0x0c | 0x0e | 0x10 | 0x27 => (3, false),
        0x0d => (0, true),
        0x0f => (4, false),
        0x11..=0x18 => (2, false),
        0x19..=0x1b | 0x2a => (1, false),
        0x1c..=0x1e | 0x28 | 0x29 => (0, false),
        0x1f => (3, true),
        0x25 => (2, true),
        _ => return None,
    })
}

/// Which of r0-r3 BIOS call `n` changes, a bit for each, as the interpreter's
/// BIOS does (crates/runtime, `bios.rs`). All else it leaves as it is. That r2
/// is counted down by the two that fill in matrices may not be what the real
/// BIOS does: it is said to put r2 back after every call.
pub fn bios_changes(n: u8) -> u8 {
    match n {
        0x09..=0x0d | 0x11 | 0x12 | 0x2a => 0b1011,
        0x0e | 0x0f => 0b0111,
        0x05 | 0x10 | 0x13..=0x18 => 0b0011,
        0x04 | 0x08 | 0x1f | 0x25 => 0b0001,
        _ => 0,
    }
}

/// Whether BIOS call `n` does nothing where it is to read the BIOS itself, so
/// that its r3, no argument, may be left as it was.
pub fn bios_declines(n: u8) -> bool {
    matches!(n, 0x0b | 0x0c | 0x11 | 0x12)
}

/// Whether BIOS call `n` divides, and if so which of r0 and r1 by the other.
pub fn bios_divides(n: u8) -> Option<(usize, usize)> {
    match n {
        6 => Some((0, 1)),
        7 => Some((1, 0)),
        _ => None,
    }
}

/// What the BIOS leaves in r0, r1 and r3 where it divides `a` by `b`.
pub fn bios_divided(a: u32, b: u32) -> Option<[u32; 3]> {
    let q = eval_bin(Bin::SDiv, a, b)?;
    Some([q, eval_bin(Bin::SRem, a, b)?, (q as i32).unsigned_abs()])
}

pub fn eval_rel(o: Rel, a: u32, b: u32) -> bool {
    match o {
        Rel::Eq => a == b,
        Rel::Ne => a != b,
        Rel::Ult => a < b,
        Rel::Ule => a <= b,
        Rel::Slt => (a as i32) < b as i32,
        Rel::Sle => (a as i32) <= b as i32,
    }
}
