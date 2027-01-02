//! The game's functions, and what its ROM alone says of who uses them.

use analysis::discovery::{discover, overlays};
use std::collections::{BTreeMap, BTreeSet};

const ROM: u32 = 0x0800_0000;
const IWRAM: u32 = 0x0300_0000;
const IWRAM_SIZE: usize = 0x8000;
/// How long a table of functions can be.
const TABLE: u32 = 0x400;
/// No function.
pub const NONE: u16 = u16::MAX;

/// Functions go by their place in address order.
pub struct Program {
    pub rom: &'static [u8],
    /// Each function's first address, without the Thumb bit.
    pub starts: Vec<u32>,
    /// The function of each halfword of code in ROM, and in IWRAM, where
    /// the game copies some.
    in_rom: Vec<u16>,
    in_iwram: Vec<u16>,
    /// Where a copy of a function in IWRAM starts.
    copies: BTreeSet<u32>,
    /// Functions whose code calls each function.
    pub callers: BTreeMap<u16, BTreeSet<u16>>,
    /// ROM addresses outside any code that hold each function's address.
    pub pointers: BTreeMap<u16, Vec<u32>>,
    /// Data that code has the address of beside it, and the functions.
    data: BTreeMap<u32, BTreeSet<u16>>,
}

impl Program {
    pub fn read(rom: &'static [u8]) -> Result<Program, String> {
        let found = discover(rom.to_vec());
        let copies = overlays(rom, &found);
        // With the code that only a veneer jumps to, and what runs as a copy.
        let veneers = found.funcs.keys().filter_map(|key| veneer(rom, key & !1));
        let copied = copies.iter().flat_map(|copy| {
            let all = copy.disc.funcs.keys();
            all.map(|key| copy.rom_addr(key & !1))
        });
        let starts: BTreeSet<u32> = found
            .funcs
            .keys()
            .map(|key| key & !1)
            .chain(veneers)
            .chain(copied)
            .filter(|at| at >> 24 == ROM >> 24)
            .collect();
        let end = found
            .code
            .iter()
            .filter(|(at, _)| *at >> 24 == ROM >> 24)
            .map(|(at, code)| at + code.size)
            .max()
            .ok_or("no code in the ROM")?;
        let mut program = Program::new(rom, starts.into_iter().collect(), end)?;
        for copy in copies {
            for at in (0..copy.len).step_by(2) {
                let to = copy.dst + at;
                let slot = (to - IWRAM) as usize / 2;
                program.in_iwram[slot] = program.at(copy.src + at);
            }
            program
                .copies
                .extend(copy.disc.funcs.keys().map(|k| k & !1));
        }
        for (&at, code) in &found.code {
            if let Some(to) = code.thumb.then(|| call(rom, at)).flatten()
                && let Some(callee) = program.starting(to)
            {
                let by = program.at(at);
                program.callers.entry(callee).or_default().insert(by);
            }
        }
        let code: BTreeSet<u32> = found.code.keys().map(|at| at & !3).collect();
        for (i, word) in rom.as_chunks::<4>().0.iter().enumerate() {
            let (at, word) = (ROM + 4 * i as u32, u32::from_le_bytes(*word));
            if code.contains(&at) {
                continue;
            }
            if word & 1 == 1
                && let Some(f) = program.starting(word & !1)
            {
                program.pointers.entry(f).or_default().push(at);
            }
            if at < end && word >= end && ((word - ROM) as usize) < rom.len() {
                let user = program.at(at);
                program.data.entry(word).or_default().insert(user);
            }
        }
        Ok(program)
    }

    /// A program with these functions, in address order, whose code ends at
    /// `end`. A function's code goes on to the next one's.
    pub fn new(rom: &'static [u8], starts: Vec<u32>, end: u32) -> Result<Program, String> {
        if starts.len() >= usize::from(NONE) {
            return Err(format!("{} functions are too many", starts.len()));
        }
        let mut in_rom = vec![NONE; (end - ROM) as usize / 2];
        for (i, &at) in starts.iter().enumerate() {
            let to = starts.get(i + 1).copied().unwrap_or(end);
            in_rom[(at - ROM) as usize / 2..(to - ROM) as usize / 2].fill(i as u16);
        }
        Ok(Program {
            rom,
            starts,
            in_rom,
            in_iwram: vec![NONE; IWRAM_SIZE / 2],
            copies: BTreeSet::new(),
            callers: BTreeMap::new(),
            pointers: BTreeMap::new(),
            data: BTreeMap::new(),
        })
    }

    /// The function whose code is at `pc`, or [`NONE`].
    pub fn at(&self, pc: u32) -> u16 {
        let code = match pc >> 24 {
            8 => &self.in_rom,
            3 => &self.in_iwram,
            _ => return NONE,
        };
        let slot = (pc & 0x00ff_ffff) as usize / 2;
        code.get(slot).copied().unwrap_or(NONE)
    }

    /// Whether `f`'s first instruction is at `pc`.
    pub fn starts_at(&self, f: u16, pc: u32) -> bool {
        self.starts[usize::from(f)] == pc || pc >> 24 == 3 && self.copies.contains(&pc)
    }

    /// The function that starts at `at`.
    pub fn starting(&self, at: u32) -> Option<u16> {
        self.starts.binary_search(&at).ok().map(|i| i as u16)
    }

    /// The functions whose code calls `f`, or has beside it `f`'s address or
    /// that of a table with it: the nearest data before it that code names.
    pub fn users(&self, f: u16) -> BTreeSet<u16> {
        let mut all = self.callers.get(&f).cloned().unwrap_or_default();
        for &at in self.pointers.get(&f).into_iter().flatten() {
            all.insert(self.at(at));
            if let Some((table, users)) = self.data.range(..=at).next_back()
                && at - table < TABLE
            {
                all.extend(users);
            }
        }
        all.retain(|user| *user != f && *user != NONE);
        all
    }

    /// The nearest functions that `known` knows, from `f` by its users, and
    /// how many steps away they are.
    pub fn nearest(&self, f: u16, known: impl Fn(u16) -> bool) -> Option<(usize, Vec<u16>)> {
        let mut seen = BTreeSet::from([f]);
        let mut now = vec![f];
        for steps in 1.. {
            let users: BTreeSet<u16> = now.iter().flat_map(|f| self.users(*f)).collect();
            now = users.into_iter().filter(|f| seen.insert(*f)).collect();
            let found: Vec<u16> = now.iter().copied().filter(|f| known(*f)).collect();
            if !found.is_empty() {
                return Some((steps, found));
            }
            if now.is_empty() {
                break;
            }
        }
        None
    }

    pub fn address(&self, f: u16) -> u32 {
        self.starts[usize::from(f)]
    }

    pub fn word(&self, at: u32) -> Option<u32> {
        let at = at.checked_sub(ROM)? as usize;
        let bytes = self.rom.get(at..at + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    }
}

/// Where the veneer at `at` goes, the linker's way from Thumb to ARM code:
/// `bx pc`, a `nop`, and the jump.
fn veneer(rom: &[u8], at: u32) -> Option<u32> {
    let from = at.checked_sub(ROM)? as usize;
    let bytes: [u8; 8] = rom.get(from..from + 8)?.try_into().ok()?;
    let [a, b, c, d, e, f, g, jump] = bytes;
    if [a, b, c, d] != [0x78, 0x47, 0xc0, 0x46] || jump != 0xea {
        return None;
    }
    let offset = i32::from_le_bytes([0, e, f, g]) >> 6;
    Some((at + 12).wrapping_add_signed(offset))
}

/// Where the Thumb `bl` at `at` goes, if there is one.
fn call(rom: &[u8], at: u32) -> Option<u32> {
    let half = |at: u32| {
        let at = (at - ROM) as usize;
        let bytes = rom.get(at..at + 2)?;
        Some(u32::from(u16::from_le_bytes(bytes.try_into().ok()?)))
    };
    let (high, low) = (half(at)?, half(at + 2)?);
    if high >> 11 != 0b11110 || low >> 11 != 0b11111 {
        return None;
    }
    let offset = ((high & 0x7ff) << 21) as i32 >> 9 | ((low & 0x7ff) << 1) as i32;
    Some((at + 4).wrapping_add_signed(offset))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_goes_forward_or_back() {
        // bl +0xfc from 0x08000000, bl to itself from 0x08000004.
        let rom = [0x00, 0xf0, 0x7e, 0xf8, 0xff, 0xf7, 0xfe, 0xff, 0, 0];
        assert_eq!(call(&rom, ROM), Some(ROM + 0x100));
        assert_eq!(call(&rom, ROM + 4), Some(ROM + 4));
        assert_eq!(call(&rom, ROM + 2), None);
        assert_eq!(call(&rom, ROM + 8), None);
    }

    #[test]
    fn a_veneer_leads_to_arm_code() {
        // bx pc; nop; b back by 0x10 words.
        let rom = [0x78, 0x47, 0xc0, 0x46, 0xee, 0xff, 0xff, 0xea];
        assert_eq!(veneer(&rom, ROM), Some(ROM + 4 + 8 - 0x48));
        assert_eq!(veneer(&rom[..6], ROM), None);
        assert_eq!(veneer(&[0; 8], ROM), None);
    }

    #[test]
    fn the_nearest_user_that_is_known_is_found_past_others() {
        let mut p = Program::new(&[], (0..5).map(|i| ROM + 4 * i).collect(), ROM + 20).unwrap();
        // 3 calls 2, whose address is beside 1's code, which 0 calls.
        p.callers = BTreeMap::from([(2, BTreeSet::from([3, 2])), (1, BTreeSet::from([0]))]);
        p.pointers = BTreeMap::from([(2, vec![ROM + 6, ROM + 0x100])]);
        // 4 has the address of a table with 3's.
        p.pointers.insert(3, vec![ROM + 0x208]);
        p.data = BTreeMap::from([(ROM + 0x200, BTreeSet::from([4]))]);
        assert_eq!(p.users(3), BTreeSet::from([4]));
        p.pointers.insert(4, vec![ROM + 0x200 + TABLE]);
        assert_eq!(p.users(2), BTreeSet::from([1, 3]));
        assert_eq!(p.nearest(2, |f| f == 0), Some((2, vec![0])));
        assert_eq!(p.nearest(2, |f| f == 2), None);
        assert_eq!(p.nearest(4, |_| true), None, "past the table");
    }

    #[test]
    fn code_belongs_to_the_function_before_it() {
        let p = Program::new(&[], vec![ROM + 4, ROM + 0x10], ROM + 0x20).unwrap();
        assert_eq!(p.at(ROM), NONE);
        assert_eq!([4, 0xe, 0x10, 0x1e].map(|at| p.at(ROM + at)), [0, 0, 1, 1]);
        assert_eq!(p.at(ROM + 0x20), NONE);
        assert!(p.starts_at(1, ROM + 0x10) && !p.starts_at(1, ROM + 0x12));
    }
}
