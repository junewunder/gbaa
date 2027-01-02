//! All of RAM in a playthrough case, after every frame: the lift's against
//! the ROM's in the interpreter, from the same presses. A store that is lost
//! shows here where no picture ever does.
//!
//! C copies what it never set: a struct's padding, a name past its end mark.
//! That is whatever was on the stack before, so some bytes differ with
//! nothing wrong. Two more runs tell those from a fault: the ROM, with
//! [`JUNK`] in the stack that each `sub sp` opens ([`Opens`]), and the lift
//! built with the same in every frame of its functions (`guest`'s `fill`).
//! Where a byte of the lift isn't the ROM's or changes with the junk:
//!
//! - One that the ROM has with junk and without is set. The lift has to have
//!   the ROM's, with junk and without: else it lost a store, also where it
//!   has the right byte by chance.
//! - One that is junk in the ROM nobody set there. In the lift it is the
//!   same byte of junk, and nobody set it there either; or no junk reaches
//!   it. Then the lift set it where the ROM doesn't, by too wide a store or
//!   too long a copy, and it is told as not proven.
//! - One that junk changed to something else was worked out from a local
//!   nobody set, and fails.
//!
//! Both take their interrupts where a lift does (`Timing::Native`), or a
//! frame could end in the middle of a loop on one side only. Left out are the
//! stacks, from the lowest the ROM's run had one to [`STACKS_END`], the video
//! memory (the pictures are compared) and the saves.
use super::{
    Value, edit,
    runner::{self, Runner},
};
use crate::game::{Game, Pad, Sound};
use armv4t::decode::{AluOp, Instr, Reg, decode_arm, decode_thumb};
use codegen::names::SourceMap;
use guest::JUNK;
use runtime::debug::{Access, Debugger, Watch};
use serde::Deserialize;
use std::{collections::BTreeMap, fmt::Write as _, fs, path::Path};

/// Bytes that are known to be copied from where nobody set them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Left {
    start: u32,
    end: u32,
    /// The local, and the store that copies it here.
    from: String,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Known {
    #[serde(default)]
    leftover: Vec<Left>,
}

impl Known {
    /// Who is known to leave such bytes in `game`: game-derived, so private.
    pub fn load(game: &str) -> Result<Self, String> {
        let left = Path::new("mods").join(game).join("leftovers.toml");
        if !left.is_file() {
            return Ok(Self::default());
        }
        let text = crate::book::read(&left)?;
        toml::from_slice(&text).map_err(|e| format!("{}: {e}", left.display()))
    }
    fn from(&self, a: u32) -> Option<&str> {
        let of = |l: &&Left| (l.start..l.end).contains(&a);
        self.leftover.iter().find(of).map(|l| &*l.from)
    }
}

/// Where the stacks end: above are the words the BIOS and its handler share.
const STACKS_END: u32 = 0x0300_7ff0;

/// A byte: the lift's, the filled one's, the ROM's, the filled ROM's.
type Held = [u8; 4];

/// A frame, and a byte in it.
type Seen = (usize, Held);

/// What a byte is that isn't the ROM's or changes with junk, what matters
/// most last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Is {
    /// From a local that nobody set, here and in the ROM.
    Left,
    /// From one in the ROM, and not the ROM's: nothing shows what it is here.
    Unproven,
    Wrong,
}

impl Is {
    /// Junk goes by where it was in the local, not where it is now.
    fn of([lift, filled, rom, with]: Held) -> Is {
        match () {
            _ if rom == with || !JUNK.contains(&with) => Is::Wrong,
            _ if filled == with => Is::Left,
            _ if filled != lift => Is::Wrong,
            _ => Is::Unproven,
        }
    }
}

/// How a byte differs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Byte {
    /// It was never another than the ROM's: only the filled build shows it.
    chance: bool,
    /// The worst that it was, and the first time it was wrong.
    is: Is,
    wrong: Option<Seen>,
}

/// The bytes that differ, by address.
pub type Bytes = BTreeMap<u32, Byte>;

/// Adds what differs in frame `n`, of the RAM of each in [`Held`]'s order.
fn compare(bytes: &mut Bytes, n: usize, all: [&[u8]; 4]) {
    const PAGE: usize = 256;
    for p in (0..all[0].len()).step_by(PAGE) {
        let [lift, filled, rom, _] = all.map(|ram| &ram[p..ram.len().min(p + PAGE)]);
        if lift == rom && filled == rom {
            continue;
        }
        for i in p..p + rom.len() {
            let held = all.map(|ram| ram[i]);
            if held[0] == held[2] && held[1] == held[2] {
                continue;
            }
            let is = Is::of(held);
            let b = bytes.entry(runner::address(i)).or_insert(Byte {
                chance: true,
                is,
                wrong: None,
            });
            b.chance &= held[0] == held[2];
            b.is = b.is.max(is);
            if is == Is::Wrong {
                b.wrong.get_or_insert((n, held));
            }
        }
    }
}

/// Puts [`JUNK`] in what an instruction opens of the stack: one that only
/// lowers sp, not one that stores there as it does.
#[derive(Default)]
pub struct Opens {
    /// pc, sp and the cpsr, before the instruction that runs.
    was: [u32; 3],
}

impl Watch for Opens {
    fn access(&mut self, _: Access) {}
}

impl Debugger<Pad> for Opens {
    fn before(&mut self, g: &mut Game) {
        self.was = [g.cpu.pc, g.cpu.r[13], g.cpu.cpsr];
    }
    fn watching(&self) -> bool {
        false
    }
    fn after(&mut self, g: &mut Game) {
        let ([pc, from, cpsr], to) = (self.was, g.cpu.r[13]);
        let mode = |cpsr: u32| cpsr & 0x1f;
        if to >= from || to < 0x0300_0000 || from > STACKS_END || mode(cpsr) != mode(g.cpu.cpsr) {
            return;
        }
        let instr = match cpsr & armv4t::interp::T_BIT != 0 {
            true => decode_thumb(g.bus.read16(pc & !1), pc & !1),
            false => decode_arm(g.bus.read32(pc & !3), pc & !3),
        };
        let Instr::Alu { rd, op, .. } = instr else {
            return;
        };
        if rd == Reg::Sp && matches!(op, AluOp::Sub | AluOp::Add) {
            for a in to..from {
                g.bus.write8(a, JUNK[a as usize % 4]);
            }
        }
    }
}

/// The lift and the ROM with junk in their locals, beside them in one case.
pub struct Ram {
    filled: Runner,
    /// The ROM, with junk in what it opens of its stack.
    with: Runner,
    bytes: Bytes,
    /// Nothing more is looked at once a picture, a sound or a stop shows that
    /// one went another way, and how, if it was one of these two.
    over: bool,
    wrong: Option<(usize, String)>,
}

impl Ram {
    pub fn start(filled: &Path, rom: Box<Game>, save: &[u8], log: &Path) -> Result<Self, String> {
        let log = fs::File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
        let filled = Runner::lift(filled, save, Some(log));
        Ok(Self {
            filled: filled.map_err(|e| format!("the lift with junk in its locals: {e}"))?,
            with: Runner::C(rom),
            bytes: Bytes::new(),
            over: false,
            wrong: None,
        })
    }

    pub fn edit(&mut self, map: &SourceMap, set: &BTreeMap<String, Value>) -> Result<(), String> {
        edit(&mut self.filled, map, set)?;
        edit(&mut self.with, map, set)
    }

    /// Frame `n`, which the lift and the ROM have played with the same `keys`.
    pub fn frame(&mut self, n: usize, keys: Option<u16>, [lift, rom]: [(&Runner, &Sound); 2]) {
        // What the lift does wrong there is the case's own failure.
        self.over |= lift.0.picture() != rom.0.picture() || lift.1 != rom.1;
        if self.over {
            return;
        }
        if let Err(why) = self.beside(n, keys, [lift, rom]) {
            self.over = true;
            self.wrong = Some((n, format!("{why} in frame {n}")));
        }
    }

    fn beside(
        &mut self,
        n: usize,
        keys: Option<u16>,
        [lift, rom]: [(&Runner, &Sound); 2],
    ) -> Result<(), String> {
        let (Runner::C(with), Runner::C(was)) = (&mut self.with, rom.0) else {
            unreachable!()
        };
        if let Some(k) = keys {
            with.bus.io.set_keys(k);
        }
        with.platform.keys = keys.unwrap_or(0);
        with.run_frame_debug(&mut Opens::default());
        let sound = with.platform.sound.as_mut().map(std::mem::take);
        let same = with.platform.picture[..] == was.platform.picture[..];
        if with.fault.is_some() || !same || sound.as_ref() != Some(rom.1) {
            return Err("the ROM goes another way with junk in its locals".into());
        }
        let name = "the lift with junk in its locals";
        if let Some(k) = keys {
            let played = self.filled.play(&[k]);
            played.map_err(|e| format!("{name} stops ({e})"))?;
        }
        if self.filled.picture() != rom.0.picture() {
            return Err(format!("{name} draws another picture"));
        }
        if self.filled.take_sound().as_ref() != Some(rom.1) {
            return Err(format!("{name} makes another sound"));
        }
        let ram = |g: &Game| [&g.bus.ewram[..], &g.bus.iwram[..]].concat();
        let (was, with) = (ram(was), ram(with));
        compare(
            &mut self.bytes,
            n,
            [lift.0.ram(), self.filled.ram(), &was, &with],
        );
        Ok(())
    }

    /// The bytes that differ outside the stacks, whose lowest address was
    /// `low_sp`, and what is wrong first, if anything, and in which frame.
    pub fn end(mut self, low_sp: u32) -> (Bytes, Option<(usize, String)>) {
        self.bytes.retain(|&a, _| a < low_sp || a >= STACKS_END);
        let wrong = first_wrong(&self.bytes).into_iter().chain(self.wrong);
        let wrong = wrong.min_by_key(|w| w.0);
        (self.bytes, wrong)
    }
}

/// The byte that is wrong first.
fn first_wrong(bytes: &Bytes) -> Option<(usize, String)> {
    let wrong = bytes.iter().filter_map(|(a, b)| Some((a, b.wrong?)));
    let (a, (n, [l, f, r, w])) = wrong.min_by_key(|w| w.1.0)?;
    let why = format!(
        "{a:#010x} in frame {n} is {l:#04x} in the lift and {f:#04x} there with junk in \
         locals, {r:#04x} in the ROM and {w:#04x} there with junk"
    );
    Some((n, why))
}

/// A byte of some cases: how many have it, the worst it is in any, and
/// whether in all it was the ROM's by chance.
type Of = (usize, Is, bool);

/// All the cases' bytes, a line for each run of them from one place.
pub fn report(cases: &BTreeMap<u32, Of>, known: &Known, map: &SourceMap) -> String {
    let count = |of: &dyn Fn(u32, &Of) -> bool| cases.iter().filter(|c| of(*c.0, c.1)).count();
    let of = |is: Is| count(&|_, c| c.1 == is);
    let chance = count(&|_, c| c.2);
    let named = count(&|a, c| c.1 == Is::Left && known.from(a).is_some());
    let mut out = format!(
        "RAM: {} bytes aren't the ROM's and {chance} could be others: {} a local's that nobody \
         set, the ROM neither ({named} by a known store), {} not proven, {} wrong\n",
        cases.len() - chance,
        of(Is::Left),
        of(Is::Unproven),
        of(Is::Wrong),
    );
    let mut all = cases.iter().peekable();
    while let Some((&a, c)) = all.next() {
        let (mut end, from) = (a + 1, known.from(a));
        while all
            .next_if(|(b, d)| **b == end && *d == c && known.from(end) == from)
            .is_some()
        {
            end += 1;
        }
        let at = match map.data.range(..=a).next_back() {
            Some((s, d)) if d.size.is_some_and(|n| u64::from(a - s) < n) => {
                format!("{}+{:#x}", d.name, a - s)
            }
            _ => "no variable".into(),
        };
        let from = match (c.1, from) {
            (Is::Wrong, _) => "WRONG",
            (Is::Unproven, _) => {
                "the ROM leaves it unset, and junk didn't reach it in the lift: not proven"
            }
            (Is::Left, Some(from)) => from,
            (Is::Left, None) => "store not known",
        };
        let now = if c.2 { ", the ROM's by chance" } else { "" };
        let _ = writeln!(
            out,
            "  {a:#010x} {} bytes, {at}, in {} cases{now}: {from}",
            end - a,
            c.0
        );
    }
    out
}

/// Adds one case's to all.
pub fn add(all: &mut BTreeMap<u32, Of>, case: &Bytes) {
    for (&a, b) in case {
        let of = all.entry(a).or_insert((0, Is::Left, true));
        *of = (of.0 + 1, of.1.max(b.is), of.2 & b.chance);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const J: u8 = JUNK[2];
    const AT: usize = 302;

    /// What a byte is that each has so, and whether it is the ROM's by chance.
    fn found(held: Held) -> Option<(Is, bool)> {
        let all = held.map(|b| {
            let mut ram = vec![7; 600];
            ram[AT] = b;
            ram
        });
        let mut bytes = Bytes::new();
        compare(&mut bytes, 1, [0, 1, 2, 3].map(|i| &all[i][..]));
        assert!(bytes.keys().all(|&k| k == 0x0200_0000 + AT as u32));
        let b = bytes.values().next()?;
        assert_eq!(b.wrong.is_some(), b.is == Is::Wrong);
        Some((b.is, b.chance))
    }

    #[test]
    fn the_rom_tells_what_a_byte_is() {
        use Is::*;
        assert_eq!(found([1, 1, 1, 1]), None);
        assert_eq!(found([1, 1, 1, J]), None);
        // Nobody sets it, here or there. A local of no frame is junk in both
        // builds.
        assert_eq!(found([2, J, 1, J]), Some((Left, false)));
        assert_eq!(found([1, J, 1, J]), Some((Left, true)));
        assert_eq!(found([J, J, 1, J]), Some((Left, false)));
        // The ROM sets it: the lift lost that, also where nothing shows.
        assert_eq!(found([2, J, 1, 1]), Some((Wrong, false)));
        assert_eq!(found([1, J, 1, 1]), Some((Wrong, true)));
        assert_eq!(found([2, 2, 1, 1]), Some((Wrong, false)));
        // The ROM stores what is the same as junk.
        assert_eq!(found([2, J, J, J]), Some((Wrong, false)));
        // Another of junk's bytes is from elsewhere.
        assert_eq!(found([2, J, 1, JUNK[1]]), Some((Wrong, false)));
        // No junk comes: a store is too wide.
        assert_eq!(found([2, 2, 1, J]), Some((Unproven, false)));
        // It is worked out from a local that nobody set.
        assert_eq!(found([2, 3, 1, 3]), Some((Wrong, false)));
        assert_eq!(found([1, 3, 1, 3]), Some((Wrong, true)));
    }

    /// The ROM sets half of a local and copies all of it. Of a lift that
    /// loses the store, the half that was set is found.
    #[test]
    fn a_lost_store_is_found() {
        let code: [u32; 8] = [
            0xe24d_d008, // sub sp, sp, #8
            0xe3a0_1007, // mov r1, #7
            0xe1cd_10b0, // strh r1, [sp]
            0xe59d_2000, // ldr r2, [sp]
            0xe3a0_3403, // mov r3, #0x03000000
            0xe583_2000, // str r2, [r3]
            0xe92d_0002, // push {r1}
            0xeaff_fffe, // b .
        ];
        let mut rom: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
        rom.resize(0x200, 0);
        let mut g = crate::game::boot(rom);
        let sp = g.cpu.r[13];
        g.run_frame_debug(&mut Opens::default());
        assert!(g.fault.is_none());
        let rom = &g.bus.iwram[..4];
        assert_eq!(rom, [7, 0, JUNK[2], JUNK[3]]);
        // What a push opens it also sets.
        assert_eq!(g.cpu.r[13], sp - 12);
        assert_eq!(g.bus.read32(sp - 12), 7);
        assert_eq!(g.bus.read32(sp - 4), u32::from_le_bytes(JUNK));
        let (was, stale) = ([7, 0, 1, 2], [3, 4, 5, 6]);
        let wrong = |lift: [u8; 4], filled: [u8; 4]| {
            let mut bytes = Bytes::new();
            compare(&mut bytes, 1, [&lift, &filled, &was, rom]);
            let wrong = bytes.values().map(|b| b.wrong.is_some());
            wrong.collect::<Vec<_>>()
        };
        let set = [7, 0, JUNK[2], JUNK[3]];
        assert_eq!(wrong([7, 0, 5, 6], set), [false, false]);
        assert_eq!(wrong(stale, JUNK), [true, true, false, false]);
        // Also where what was there before is what should have been stored.
        assert_eq!(wrong(was, JUNK), [true, true, false, false]);
    }

    #[test]
    fn a_byte_wrong_in_one_frame_is_wrong() {
        let j = JUNK[0];
        let mut bytes = Bytes::new();
        compare(&mut bytes, 1, [&[2], &[j], &[1], &[j]]);
        compare(&mut bytes, 2, [&[2], &[2], &[1], &[1]]);
        compare(&mut bytes, 3, [&[2], &[j], &[1], &[j]]);
        let b = bytes[&0x0200_0000];
        assert_eq!(b.wrong, Some((2, [2, 2, 1, 1])));
        // What is wrong first is told, not what comes first in memory.
        compare(&mut bytes, 1, [&[1, 2], &[j, 2], &[1, 1], &[j, 1]]);
        assert_eq!(first_wrong(&bytes).unwrap().0, 1);
        bytes.remove(&0x0200_0001);
        assert_eq!(first_wrong(&bytes).unwrap().0, 2);
        let mut all = BTreeMap::new();
        add(&mut all, &bytes);
        let fine = Byte {
            is: Is::Left,
            wrong: None,
            ..b
        };
        add(&mut all, &BTreeMap::from([(0x0200_0000, fine)]));
        assert_eq!(all[&0x0200_0000], (2, Is::Wrong, false));
        let said = report(&all, &Known::default(), &SourceMap::default());
        assert!(said.contains("RAM: 1 bytes aren't the ROM's"), "{said}");
        assert!(said.contains("store), 0 not proven, 1 wrong"), "{said}");
        let line = "0x02000000 1 bytes, no variable, in 2 cases: WRONG";
        assert!(said.contains(line), "{said}");
    }

    #[test]
    fn bytes_of_one_store_are_one_line() {
        use Is::*;
        let is = [(0, Left), (1, Left), (2, Left), (5, Left), (7, Unproven)];
        let all = is.map(|(a, is)| (0x0200_0010 + a, (1, is, a == 5)));
        let known: Known = toml::from_str(
            "[[leftover]]\nstart = 0x02000010\nend = 0x02000012\nfrom = \"copy's local\"\n\
             [[leftover]]\nstart = 0x02000017\nend = 0x02000018\nfrom = \"another's\"\n",
        )
        .unwrap();
        let said = report(&all.into(), &known, &SourceMap::default());
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!(
            lines[0],
            "RAM: 4 bytes aren't the ROM's and 1 could be others: 4 a local's that nobody set, \
             the ROM neither (2 by a known store), 1 not proven, 0 wrong"
        );
        assert!(lines[1].contains("0x02000010 2 bytes") && lines[1].ends_with("copy's local"));
        assert!(lines[2].contains("0x02000012 1 bytes") && lines[2].ends_with("not known"));
        assert!(lines[3].contains("0x02000015 1 bytes") && lines[3].contains("by chance"));
        assert!(lines[4].contains("0x02000017 1 bytes") && lines[4].ends_with("not proven"));
    }
}
