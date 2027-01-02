//! The programs (`programs.toml`), and a ROM with a fault in it.

use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

/// From the repo root.
pub const FILE: &str = "crates/lift-check/programs.toml";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Program {
    pub rom: String,
    pub route: String,
    pub plant: u32,
    /// A folder with what is written by hand for it: `hand.rs`, and what
    /// its callers must know of it in `facts.toml`.
    pub hand: Option<String>,
    /// Why it fails for now: words of its failure.
    pub known: Option<String>,
    /// The functions that the lifter can't convert for now, by their
    /// addresses, odd for Thumb code.
    #[serde(default)]
    pub missing: BTreeSet<u32>,
}

impl Program {
    /// What the check says of it. One that is known to fail must fail as
    /// known: else its mark is out of date. So are functions that can't be
    /// converted: just those that it names may be `missing`.
    pub fn verdict(&self, passed: Result<(), String>, missing: &BTreeMap<u32, String>) -> Verdict {
        let as_marked = match &passed {
            Ok(()) => self.known.is_none(),
            Err(why) => self.known.as_ref().is_some_and(|known| why.contains(known)),
        };
        if as_marked {
            if let Some((at, why)) = missing.iter().find(|(at, _)| !self.missing.contains(at)) {
                return Verdict::Failed(format!("{at:#010x} isn't converted: {why}"));
            }
            if let Some(at) = self.missing.iter().find(|at| !missing.contains_key(at)) {
                return Verdict::Failed(format!(
                    "{at:#010x} is converted: take it out of `missing` in {FILE}"
                ));
            }
        }
        match (&self.known, passed) {
            (None, Ok(())) => Verdict::Passed,
            (None, Err(why)) => Verdict::Failed(why),
            (Some(_), Err(why)) if as_marked => Verdict::Known(why),
            (Some(_), Err(why)) => Verdict::Failed(format!("not its known failure: {why}")),
            (Some(_), Ok(())) => Verdict::Failed(format!("passes: take its `known` out of {FILE}")),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Passed,
    Known(String),
    Failed(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    program: BTreeMap<String, Program>,
}

pub fn programs(text: &str) -> Result<BTreeMap<String, Program>, String> {
    let file: File = toml::from_str(text).map_err(|e| e.to_string())?;
    Ok(file.program)
}

/// The functions that weren't converted, by their addresses, and why: a
/// lift's report starts with them, `0xADDRESS NAME: WHY`.
pub fn missing(report: &str) -> BTreeMap<u32, String> {
    let one = |l: &str| {
        let (at, rest) = l.strip_prefix("0x")?.split_once(' ')?;
        let why = rest.split_once(": ")?.1.to_string();
        Some((u32::from_str_radix(at, 16).ok()?, why))
    };
    report.lines().map_while(one).collect()
}

/// What does nothing, in Thumb and in ARM code.
const THUMB_NOP: u16 = 0x46C0;
const ARM_NOP: u32 = 0xE1A0_0000;

/// Takes the store at `at` out of a ROM: a Thumb one's address is odd.
pub fn without_store(rom: &mut [u8], at: u32) -> Result<(), String> {
    let no_store = || format!("no store at {at:#010x}");
    let from = (at & !1).checked_sub(0x0800_0000).ok_or_else(no_store)? as usize;
    let code = rom.get_mut(from..).ok_or_else(no_store)?;
    if at & 1 != 0 {
        let op = code.first_chunk_mut::<2>().ok_or_else(no_store)?;
        if thumb_store(u16::from_le_bytes(*op)) {
            *op = THUMB_NOP.to_le_bytes();
            return Ok(());
        }
    } else if at.is_multiple_of(4) {
        let op = code.first_chunk_mut::<4>().ok_or_else(no_store)?;
        if arm_store(u32::from_le_bytes(*op)) {
            *op = ARM_NOP.to_le_bytes();
            return Ok(());
        }
    }
    Err(no_store())
}

fn thumb_store(op: u16) -> bool {
    // By a register; then a word, a byte and a halfword by a number, and a
    // word by sp.
    matches!(op >> 9, 0b010_1000..=0b010_1010)
        || matches!(op >> 11, 0b0_1100 | 0b0_1110 | 0b1_0000 | 0b1_0010)
}

/// One that is always run.
fn arm_store(op: u32) -> bool {
    let word_or_byte = op & 0x0C10_0000 == 0x0400_0000;
    let half = op & 0x0E10_00F0 == 0x0000_00B0;
    op >> 28 == 0xE && (word_or_byte || half)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn the_file_reads_and_its_routes_are_there() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let all = programs(&std::fs::read_to_string(root.join(FILE)).unwrap()).unwrap();
        for (name, p) in &all {
            assert!(root.join(&p.route).is_file(), "{name}: no {}", p.route);
            if let Some(hand) = &p.hand {
                for of in ["hand.rs", "facts.toml"] {
                    assert!(root.join(hand).join(of).exists(), "{name}: no {hand}/{of}");
                }
            }
            let stem = Path::new(&p.rom).file_stem().unwrap().to_string_lossy();
            assert_eq!(stem, *name);
        }
        assert!(programs("[program.a]\nrom = \"a.gba\"\nroute = \"r\"\nbars = {}\n").is_err());
    }

    #[test]
    fn a_known_failure_must_be_that_one() {
        let program = |known: Option<&str>| Program {
            rom: "a.gba".into(),
            route: "a.toml".into(),
            plant: 0,
            hand: None,
            known: known.map(String::from),
            missing: BTreeSet::new(),
        };
        let all = BTreeMap::new();
        let stop = || Err("panic=a call of 0x0, which isn't printed: why".to_string());
        let known = program(Some("isn't printed: why"));
        assert!(matches!(known.verdict(stop(), &all), Verdict::Known(_)));
        for went in [Ok(()), Err("frame 2: EWRAM".into())] {
            assert!(matches!(known.verdict(went, &all), Verdict::Failed(_)));
        }
        assert_eq!(program(None).verdict(Ok(()), &all), Verdict::Passed);
        assert!(matches!(
            program(None).verdict(stop(), &all),
            Verdict::Failed(_)
        ));
    }

    #[test]
    fn only_the_functions_it_names_may_be_missing() {
        let program = |known: &str| {
            let text = format!(
                "[program.a]\nrom = \"a.gba\"\nroute = \"r\"\nplant = 1\nmissing = [0x08000181]\n{known}"
            );
            programs(&text).unwrap().remove("a").unwrap()
        };
        let of = |all: &[u32]| all.iter().map(|at| (*at, "why".to_string())).collect();
        let why = |verdict| match verdict {
            Verdict::Failed(why) => why,
            other => panic!("{other:?}"),
        };
        let stop = || Err("stops".to_string());
        let (passes, known) = (program(""), program("known = \"stops\""));
        assert_eq!(passes.verdict(Ok(()), &of(&[0x0800_0181])), Verdict::Passed);
        let named = of(&[0x0800_0181]);
        assert!(matches!(known.verdict(stop(), &named), Verdict::Known(_)));
        for (program, went) in [(&passes, Ok(())), (&known, stop())] {
            let another = why(program.verdict(went.clone(), &of(&[0x0800_0181, 0x0800_0191])));
            assert_eq!(another, "0x08000191 isn't converted: why");
            assert!(why(program.verdict(went, &of(&[]))).contains("0x08000181 is converted"));
        }
        // What went wrong comes first: it may have printed nothing.
        assert_eq!(why(passes.verdict(stop(), &of(&[]))), "stops");
    }

    #[test]
    fn a_report_says_what_is_missing() {
        let report = "0x08000180 f_08000180: doesn't give sp back\n\
                      0x080001a5 main: needs r14: as it came\n\n5 of 7 functions\n0x1 x: y\n";
        let all = missing(report);
        assert_eq!(all.len(), 2);
        assert_eq!(all[&0x0800_01a5], "needs r14: as it came");
    }

    #[test]
    fn a_store_goes_and_nothing_else_does() {
        // strh r0, [r1]; ldrh r0, [r1]; then ARM: strh r2, [r0];
        // str r9, [r4, #4], whose lower half is a Thumb store too; ldr r2, [r0].
        let code = [
            0x08, 0x80, 0x08, 0x88, 0xB0, 0x20, 0xC0, 0xE1, 0x04, 0x90, 0x84, 0xE5, 0, 0x20, 0x90,
            0xE5,
        ];
        let without = |at| {
            let mut rom = code;
            without_store(&mut rom, at).map(|()| rom)
        };
        let mut want = code;
        want[..2].copy_from_slice(&[0xC0, 0x46]);
        assert_eq!(without(0x0800_0001).unwrap(), want);
        for at in [4, 8] {
            let mut want = code;
            want[at..at + 4].copy_from_slice(&[0, 0, 0xA0, 0xE1]);
            assert_eq!(without(0x0800_0000 + at as u32).unwrap(), want);
        }
        for no_store in [
            0x0800_0000,
            0x0800_0003,
            0x0800_000C,
            0x0800_0010,
            0x0300_0000,
        ] {
            assert!(without(no_store).is_err(), "{no_store:#x}");
        }
    }
}
