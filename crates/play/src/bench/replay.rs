//! `compare-lift --replay NEW`: the new lifter's build beside today's, all
//! of RAM after every frame, from the same presses. Goes with the bridge.
//!
//! C copies what it never set: a struct's padding, a name past its end mark.
//! That is whatever was on the stack before, which the two builds use
//! differently, so some bytes differ with nothing wrong. The ROM tells those
//! from a fault: it runs in the interpreter once more with [`JUNK`] in the
//! stack that each `sub sp` opens ([`Opens`]), and the new build with the
//! same in every new function's locals as it starts (`guest`'s `fill`).
//! Where a byte differs from today's build or changes with the junk:
//!
//! - One that the ROM has with junk and without is set. The new build has to
//!   have the ROM's, with junk and without: else it lost a store, also where
//!   it has the right byte by chance.
//! - One that is junk in the ROM nobody set there. In the new build it is the
//!   same byte of junk, and nobody set it there either; or no junk reaches
//!   it. Then a function in today's form, which gets none, had the local; or
//!   the new build set it where the ROM doesn't, by too wide a store or too
//!   long a copy. That it is not the ROM's then proves neither, and is told.
//! - One that junk changed to something else was worked out from a local
//!   nobody set, and fails.
//!
//! Left out are the stacks, from the lowest the ROM's run had one to
//! [`STACKS_END`], and the video memory (the pictures are compared). The save
//! chip is compared whole in each frame, as a picture is.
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
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

/// The programs, built: the new lift's, and the one whose locals are junk.
pub struct Bins {
    pub new: PathBuf,
    pub filled: PathBuf,
}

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

/// A byte: today's, the new build's, the filled one's, the ROM's, the filled
/// ROM's.
type Held = [u8; 5];

/// A frame, and a byte in it.
type Seen = (usize, Held);

/// What a byte is that differs from today's, what matters most last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Is {
    /// The ROM's.
    Roms,
    /// From a local that nobody set, here and in the ROM.
    Left,
    /// From one in the ROM, and not the ROM's: nothing shows what it is here.
    Unproven,
    Wrong,
}

impl Is {
    /// Junk goes by where it was in the local, not where it is now.
    fn of([_, new, filled, rom, with]: Held) -> Is {
        if rom == with {
            return match new == rom && filled == rom {
                true => Is::Roms,
                false => Is::Wrong,
            };
        }
        match () {
            _ if !JUNK.contains(&with) || new == with => Is::Wrong,
            _ if filled == with => Is::Left,
            _ if filled != new => Is::Wrong,
            _ if new == rom => Is::Roms,
            _ => Is::Unproven,
        }
    }
}

/// How a byte differs, and since when.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Byte {
    first: Seen,
    /// It was never another than today's: only the filled build shows it.
    chance: bool,
    /// The worst that it was, and the first time it was wrong.
    is: Is,
    wrong: Option<Seen>,
}

/// The bytes that differ, by address.
pub type Bytes = BTreeMap<u32, Byte>;

/// Adds what differs in frame `n`, of the RAM of each in [`Held`]'s order.
fn compare(bytes: &mut Bytes, n: usize, all: [&[u8]; 5]) {
    const PAGE: usize = 256;
    for p in (0..all[0].len()).step_by(PAGE) {
        let [t, w, f, ..] = all.map(|ram| &ram[p..ram.len().min(p + PAGE)]);
        if t == w && w == f {
            continue;
        }
        for i in p..p + t.len() {
            let held = all.map(|ram| ram[i]);
            if held[0] == held[1] && held[1] == held[2] {
                continue;
            }
            let (t, w) = (held[0], held[1]);
            let (a, seen) = (runner::address(i), (n, held));
            let b = bytes.entry(a).or_insert(Byte {
                first: seen,
                chance: true,
                is: Is::Roms,
                wrong: None,
            });
            b.chance &= t == w;
            let is = Is::of(seen.1);
            b.is = b.is.max(is);
            if is == Is::Wrong {
                b.wrong.get_or_insert(seen);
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

/// The two builds and the filled ROM, in one case.
pub struct Replay {
    /// The ROM, with junk in what it opens of its stack.
    rom: Runner,
    hosts: [(&'static str, Runner); 2],
    bytes: Bytes,
    /// What else went differently first, a picture, a sound, the save chip or
    /// a stop, and in which frame.
    wrong: Option<(usize, String)>,
}

impl Replay {
    pub fn start(bins: &Bins, rom: Box<Game>, save: &[u8], dir: &Path) -> Result<Self, String> {
        let host = |name: &'static str, bin: &Path| {
            let log = dir.join(format!("{name}.log"));
            let log = fs::File::create(log).map_err(|e| e.to_string())?;
            let host = Runner::lift(bin, save, Some(log));
            host.map(|h| (name, h)).map_err(|e| format!("{name}: {e}"))
        };
        Ok(Self {
            rom: Runner::C(rom),
            hosts: [host("new", &bins.new)?, host("filled", &bins.filled)?],
            bytes: Bytes::new(),
            wrong: None,
        })
    }

    pub fn edit(&mut self, map: &SourceMap, set: &BTreeMap<String, Value>) -> Result<(), String> {
        self.hosts
            .iter_mut()
            .try_for_each(|h| edit(&mut h.1, map, set))?;
        edit(&mut self.rom, map, set)
    }

    pub fn write_chip(&mut self, at: usize, value: u8) -> Result<(), String> {
        for (_, host) in &mut self.hosts {
            host.write_chip(at, value)?;
        }
        self.rom.write_chip(at, value)
    }

    /// Frame `n`, which today's build and the ROM have played with the same
    /// `keys`.
    /// Nothing more is looked at once one of them differs.
    pub fn frame(&mut self, n: usize, keys: Option<u16>, [today, plain]: [(&Runner, &Sound); 2]) {
        if self.wrong.is_some() {
            return;
        }
        for (name, host) in &mut self.hosts {
            if let Some(k) = keys
                && let Err(e) = host.play(&[k])
            {
                self.wrong = Some((n, format!("the {name} build stops in frame {n}: {e}")));
                return;
            }
            let same = host.take_sound().is_some_and(|s| s == *today.1);
            let what = match host.picture() == today.0.picture() {
                false => "picture",
                true if !same => "sound",
                true if host.chip() != today.0.chip() => "save chip",
                true => continue,
            };
            self.wrong = Some((n, format!("the {name} build's {what} differs in frame {n}")));
            return;
        }
        let (Runner::C(rom), Runner::C(was)) = (&mut self.rom, plain.0) else {
            unreachable!()
        };
        if let Some(k) = keys {
            rom.bus.io.set_keys(k);
        }
        rom.platform.keys = keys.unwrap_or(0);
        rom.run_frame_debug(&mut Opens::default());
        let sound = rom.platform.sound.as_mut().map(std::mem::take);
        let same = rom.platform.picture[..] == was.platform.picture[..];
        if rom.fault.is_some() || !same || sound.as_ref() != Some(plain.1) {
            let why = "the ROM goes another way with junk in its locals";
            self.wrong = Some((n, format!("{why}, in frame {n}")));
            return;
        }
        let ram = |g: &Game| [&g.bus.ewram[..], &g.bus.iwram[..]].concat();
        let (was, with) = (ram(was), ram(rom));
        let [a, b, c] = [today.0, &self.hosts[0].1, &self.hosts[1].1].map(Runner::ram);
        compare(&mut self.bytes, n, [a, b, c, &was, &with]);
    }

    /// Today's build stopped.
    pub fn stop(&mut self, n: usize) {
        let why = "nothing to compare with";
        let why = || (n, format!("today's build stops in frame {n}: {why}"));
        self.wrong.get_or_insert_with(why);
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
    let (a, (n, [t, w, f, r, j])) = wrong.min_by_key(|w| w.1.0)?;
    let why = format!(
        "{a:#010x} in frame {n} is {t:#04x} in today's build, {w:#04x} in the new one \
         and {f:#04x} there with junk in locals, {r:#04x} in the ROM and {j:#04x} there \
         with junk"
    );
    Some((n, why))
}

/// A byte of some cases: how many have it, the worst it is in any, and
/// whether in all it was today's by chance.
type Of = (usize, Is, bool);

/// All the cases' bytes, a line for each run of them from one place.
pub fn report(cases: &BTreeMap<u32, Of>, known: &Known, map: &SourceMap) -> String {
    let count = |of: &dyn Fn(u32, &Of) -> bool| cases.iter().filter(|c| of(*c.0, c.1)).count();
    let of = |is: Is| count(&|_, c| c.1 == is);
    let chance = count(&|_, c| c.2 && c.1 != Is::Wrong);
    let named = count(&|a, c| c.1 == Is::Left && known.from(a).is_some());
    let mut out = format!(
        "replay: {} bytes of RAM differ from today's build and {chance} could: {} the ROM's, \
         {} a local's that nobody set, the ROM neither ({named} by a known store), {} not \
         proven, {} wrong\n",
        cases.len() - chance,
        of(Is::Roms),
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
                "the ROM leaves it unset, and junk didn't reach it in the new build: not proven"
            }
            (Is::Roms, _) => "the ROM's",
            (Is::Left, Some(from)) => from,
            (Is::Left, None) => "store not known",
        };
        let now = if c.2 { ", today's by chance" } else { "" };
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
        let of = all.entry(a).or_insert((0, Is::Roms, true));
        *of = (of.0 + 1, of.1.max(b.is), of.2 & b.chance);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const J: u8 = JUNK[2];
    const AT: usize = 302;

    /// What a byte is that each has so, and whether it is today's by chance.
    fn found(held: Held) -> Option<(Is, bool)> {
        let all = held.map(|b| {
            let mut ram = vec![7; 600];
            ram[AT] = b;
            ram
        });
        let mut bytes = Bytes::new();
        compare(&mut bytes, 1, [0, 1, 2, 3, 4].map(|i| &all[i][..]));
        assert!(bytes.keys().all(|&k| k == 0x0200_0000 + AT as u32));
        let b = bytes.values().next()?;
        assert_eq!(b.wrong.is_some(), b.is == Is::Wrong);
        Some((b.is, b.chance))
    }

    #[test]
    fn the_rom_tells_what_a_byte_is() {
        use Is::*;
        assert_eq!(found([1, 1, 1, 1, 1]), None);
        assert_eq!(found([1, 1, 1, 1, J]), None);
        // Nobody sets it, here or there.
        assert_eq!(found([1, 2, J, 1, J]), Some((Left, false)));
        assert_eq!(found([1, 1, J, 1, J]), Some((Left, true)));
        // The ROM sets it: the new build lost that, also where nothing shows.
        assert_eq!(found([1, 2, J, 1, 1]), Some((Wrong, false)));
        assert_eq!(found([1, 1, J, 1, 1]), Some((Wrong, true)));
        assert_eq!(found([1, 2, J, 2, 2]), Some((Wrong, false)));
        assert_eq!(found([1, 2, 2, 1, 1]), Some((Wrong, false)));
        // The ROM stores what is the same as junk.
        assert_eq!(found([J, 2, J, J, J]), Some((Wrong, false)));
        // Another of junk's bytes is from elsewhere.
        assert_eq!(found([1, 2, J, 1, JUNK[1]]), Some((Wrong, false)));
        // The ROM's, and not today's; or what both had on the stack.
        assert_eq!(found([1, 2, 2, 2, 2]), Some((Roms, false)));
        assert_eq!(found([1, 2, 2, 2, J]), Some((Roms, false)));
        // No junk comes: today's form had the local, or a store is too wide.
        assert_eq!(found([1, 2, 2, 1, J]), Some((Unproven, false)));
        assert_eq!(found([1, 0, 0, 1, J]), Some((Unproven, false)));
        // It had that before there was junk.
        assert_eq!(found([1, J, J, 1, J]), Some((Wrong, false)));
        // It is worked out from a local that nobody set.
        assert_eq!(found([1, 2, 3, 1, 3]), Some((Wrong, false)));
        assert_eq!(found([1, 1, 3, 1, 3]), Some((Wrong, true)));
        assert_eq!(found([1, 2, 2, 2, 3]), Some((Wrong, false)));
    }

    /// The ROM sets half of a local and copies all of it. Of a build that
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
        let (today, was) = ([7, 0, 1, 2], [3, 4, 5, 6]);
        let wrong = |new: [u8; 4], filled: [u8; 4]| {
            let mut bytes = Bytes::new();
            compare(&mut bytes, 1, [&today, &new, &filled, &today, rom]);
            bytes
                .values()
                .map(|b| b.wrong.is_some())
                .collect::<Vec<_>>()
        };
        let set = [7, 0, JUNK[2], JUNK[3]];
        assert_eq!(wrong([7, 0, 5, 6], set), [false, false]);
        assert_eq!(wrong(was, JUNK), [true, true, false, false]);
        // Also where what was there before is what should have been stored.
        assert_eq!(wrong(today, JUNK), [true, true, false, false]);
    }

    #[test]
    fn a_byte_wrong_in_one_frame_is_wrong() {
        let j = JUNK[0];
        let mut bytes = Bytes::new();
        compare(&mut bytes, 1, [&[1], &[2], &[j], &[1], &[j]]);
        compare(&mut bytes, 2, [&[1], &[2], &[2], &[1], &[1]]);
        compare(&mut bytes, 3, [&[1], &[2], &[j], &[1], &[j]]);
        let b = bytes[&0x0200_0000];
        assert_eq!((b.first.0, b.wrong), (1, Some((2, [1, 2, 2, 1, 1]))));
        // What is wrong first is told, not what comes first in memory.
        compare(&mut bytes, 1, [&[1, 1], &[1, 2], &[j, 2], &[1, 1], &[j, 1]]);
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
        let known = Known::default();
        let said = report(&all, &known, &SourceMap::default());
        assert!(
            said.contains("1 bytes of RAM differ")
                && said.contains("known store), 0 not proven, 1 wrong"),
            "{said}"
        );
        assert!(
            said.contains("0x02000000 1 bytes, no variable, in 2 cases: WRONG"),
            "{said}"
        );
    }

    #[test]
    fn bytes_of_one_store_are_one_line() {
        use Is::*;
        let is = [
            (0, Left),
            (1, Left),
            (2, Left),
            (5, Left),
            (6, Roms),
            (7, Unproven),
        ];
        let all = is.map(|(a, is)| (0x0200_0010 + a, (1, is, a == 5)));
        let known: Known = toml::from_str(
            "[[leftover]]\nstart = 0x02000010\nend = 0x02000012\nfrom = \"copy's local\"\n\
             [[leftover]]\nstart = 0x02000016\nend = 0x02000018\nfrom = \"another's\"\n",
        )
        .unwrap();
        let said = report(&all.into(), &known, &SourceMap::default());
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!(
            lines[0],
            "replay: 5 bytes of RAM differ from today's build and 1 could: 1 the ROM's, \
             4 a local's that nobody set, the ROM neither (2 by a known store), 1 not proven, \
             0 wrong"
        );
        assert!(lines[1].contains("0x02000010 2 bytes") && lines[1].ends_with("copy's local"));
        assert!(lines[2].contains("0x02000012 1 bytes") && lines[2].ends_with("not known"));
        assert!(lines[3].contains("0x02000015 1 bytes") && lines[3].contains("by chance"));
        assert!(lines[4].contains("0x02000016 1 bytes") && lines[4].ends_with(": the ROM's"));
        assert!(lines[5].contains("0x02000017 1 bytes") && lines[5].ends_with("not proven"));
    }
}
