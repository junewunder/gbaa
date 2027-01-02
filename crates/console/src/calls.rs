//! Calls by an address.

use crate::memory::{ld8, st8, st32};
use crate::{Machine, apart, rom, theirs};
use guest::{Entry, Exit, Function, Game, R0, R1, R2, R3, Regs};
use runtime::hw::flash::{self, Routine};
use std::collections::HashMap;

/// Every function of a game by its address, without the bit that says Thumb.
pub struct Calls {
    all: HashMap<u32, Result<Function, &'static str>>,
    /// Those in the cartridge by how they start.
    starts: HashMap<[u8; START], Vec<u32>>,
}

/// Bytes that tell most functions apart, and those that tell which of some
/// that start the same it is.
const START: usize = 16;
const MOST: usize = 512;

impl Calls {
    /// Those of a later list stand in for an earlier's.
    pub fn new(all: &[&[Entry]], missing: &[(u32, &'static str)]) -> Self {
        let missing = missing.iter().map(|&(k, why)| (k & !1, Err(why)));
        let all = all.iter().flat_map(|l| l.iter());
        let all: HashMap<_, _> = missing.chain(all.map(|&(k, f)| (k & !1, Ok(f)))).collect();
        let mut starts: HashMap<_, Vec<u32>> = HashMap::new();
        for &k in all.keys() {
            if let Some(start) = in_rom(k).and_then(|b| b.first_chunk()) {
                starts.entry(*start).or_default().push(k);
            }
        }
        starts.values_mut().for_each(|all| all.sort());
        Calls { all, starts }
    }
}

fn in_rom(a: u32) -> Option<&'static [u8]> {
    matches!(a >> 24, 8 | 9).then(|| rom().get((a & 0x1FF_FFFF) as usize..))?
}

/// A game runs some of its code from RAM, where it is faster, and copies it
/// there from the cartridge: the function that what is at `f` is a copy of.
/// Of two that start the same it is the one that goes on the same for longer.
fn copied(m: &Machine, f: u32) -> Option<u32> {
    let o = crate::memory::ram_at(f & !1)?;
    let here = &m.ram[o..m.ram.len().min(o + MOST)];
    let same = |k: &u32| {
        let there = in_rom(*k).into_iter().flatten();
        here.iter().zip(there).take_while(|(a, b)| a == b).count()
    };
    let all = m.calls.starts.get(here.first_chunk::<START>()?)?;
    all.iter()
        .copied()
        .max_by_key(|k| (same(k), std::cmp::Reverse(*k)))
}

#[unsafe(no_mangle)]
fn gbaa_enter(f: u32, r: &mut Regs, g: &mut Game) -> Result<(), Exit> {
    apart::forget(g);
    let m = theirs(g);
    let mut known = m.calls.all.get(&(f & !1));
    if known.is_none() {
        known = copied(m, f).and_then(|k| m.calls.all.get(&k));
    }
    match known.copied() {
        Some(Ok(f)) => f(r, g),
        Some(Err(why)) => panic!("a call of {f:#010x}, which isn't printed: {why}"),
        None if flash(m, f, r) => Ok(()),
        None => panic!("a call of {f:#010x}, where no function is known"),
    }
}

#[unsafe(no_mangle)]
fn gbaa_call(f: u32, args: &[u32], g: &mut Game) -> Result<u32, Exit> {
    let regs: Vec<_> = [R0, R1, R2, R3]
        .into_iter()
        .zip(args.iter().copied())
        .collect();
    let sp = g.sp;
    for (i, &x) in args.iter().skip(4).enumerate() {
        st32(theirs(g), sp + 4 * i as u32, x);
    }
    let mut r = Regs::new(f, &regs);
    gbaa_enter(f, &mut r, g)?;
    Ok(r.get(R0).unwrap_or(u32::from_le_bytes(guest::JUNK)))
}

/// The flash library copies its routines to the stack and calls them there.
/// Known by their bytes, they are done on the chip; whether that is what was
/// at `f`.
fn flash(m: &mut Machine, f: u32, r: &mut Regs) -> bool {
    let bytes = |m: &mut Machine, at: u32, n: usize| -> Vec<u8> {
        let at = (0..n).map(|i| at.wrapping_add(i as u32));
        at.map(|a| ld8(m, a) as u8).collect()
    };
    if !matches!(f >> 24, 2 | 3) {
        return false;
    }
    let Some(known) = flash::recognise(&bytes(m, f & !1, flash::MAX_LEN)) else {
        return false;
    };
    let chip = |x: u32| matches!(x >> 24, 0xE | 0xF);
    let (src, dst, n) = (r.takes(R0), r.takes(R1), r.takes(R2) as usize);
    let r0 = match known.routine {
        Routine::ReadByte if chip(src) => flash::read_byte(&m.hw.save, src) as u32,
        Routine::ReadByte => ld8(m, src),
        Routine::Read => {
            let mut b = vec![0; n];
            match chip(src) {
                true => flash::read(&m.hw.save, src, &mut b),
                false => b = bytes(m, src, n),
            }
            (0..n).for_each(|i| st8(m, dst.wrapping_add(i as u32), b[i] as u32));
            src
        }
        // 0, or `dst`'s address of the first byte that differs.
        Routine::Verify => {
            let (s, d) = (bytes(m, src, n), bytes(m, dst, n));
            let at = match (chip(src), chip(dst)) {
                (_, true) => flash::verify(&m.hw.save, &s, dst).checked_sub(dst),
                (true, false) => flash::verify(&m.hw.save, &d, src).checked_sub(src),
                _ => (0..n).position(|i| s[i] != d[i]).map(|i| i as u32),
            };
            at.map_or(0, |i| dst.wrapping_add(i))
        }
    };
    r.gives(&[(R0, r0)]);
    true
}
