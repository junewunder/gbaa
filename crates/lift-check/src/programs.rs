//! The programs (`programs.toml`), and a ROM with a fault in it.

use serde::Deserialize;
use std::collections::BTreeMap;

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
}

impl Program {
    /// What the check says of it. One that is known to fail must fail as
    /// known: else its mark is out of date.
    pub fn verdict(&self, passed: Result<(), String>) -> Verdict {
        match (&self.known, passed) {
            (None, Ok(())) => Verdict::Passed,
            (None, Err(why)) => Verdict::Failed(why),
            (Some(known), Err(why)) if why.contains(known) => Verdict::Known(why),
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
        };
        let stop = || Err("panic=a call of 0x0, which isn't printed: why".to_string());
        let known = program(Some("isn't printed: why"));
        assert!(matches!(known.verdict(stop()), Verdict::Known(_)));
        for went in [Ok(()), Err("frame 2: EWRAM".into())] {
            assert!(matches!(known.verdict(went), Verdict::Failed(_)));
        }
        assert_eq!(program(None).verdict(Ok(())), Verdict::Passed);
        assert!(matches!(program(None).verdict(stop()), Verdict::Failed(_)));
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
