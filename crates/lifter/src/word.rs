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
