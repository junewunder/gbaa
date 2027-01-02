//! What a game's holes file (`mods/<game>/holes.toml`) says about its RAM:
//! the ranges the native check doesn't compare byte for byte. The file's
//! other tables are the lifter's.

use crate::native::{Only, Skip};
use serde::Deserialize;
use std::path::Path;

#[derive(Deserialize)]
struct Tables {
    #[serde(default)]
    stack: Vec<Range>,
    #[serde(default)]
    garbage: Vec<Range>,
    #[serde(default)]
    copy: Vec<Copied>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Range {
    start: u32,
    end: u32,
    why: String,
}

/// The lifter reads the rest of a `[[copy]]`: its roots, and why.
#[derive(Deserialize)]
struct Copied {
    src: u32,
    dst: u32,
    len: u32,
}

/// The ranges a holes file names.
#[derive(Debug, Default)]
pub struct Ram {
    /// `[[stack]]`: a stack outside IWRAM (a task switcher's), skipped
    /// whole as IWRAM's stack is below its lowest sp.
    pub stacks: Vec<Skip>,
    /// `[[garbage]]`: RAM in EWRAM or IWRAM that the game writes and never
    /// reads (a struct's padding a whole-struct copy fills from the
    /// stack), whose bytes may differ without the program being wrong.
    pub garbage: Vec<Skip>,
    /// `[[copy]]`'s destinations: code the game copies to RAM itself (by
    /// DMA, its own loop). The native program runs it as Rust and never
    /// writes the bytes. The lifter refuses one that overlaps a static
    /// copy, so none is skipped twice. The whole copy is skipped.
    pub copies: Vec<Skip>,
}

impl Ram {
    /// The ranges of `text`, the holes file `file`'s.
    pub fn parse(text: &str, file: &Path) -> Result<Ram, String> {
        let t: Tables = toml::from_str(text).map_err(|e| e.to_string())?;
        let file = file.display();
        for (kind, r) in
            (t.stack.iter().map(|r| ("stack", r))).chain(t.garbage.iter().map(|r| ("garbage", r)))
        {
            if r.start >= r.end {
                return Err(format!(
                    "{kind}: {:#010x} not below {:#010x}",
                    r.start, r.end
                ));
            }
        }
        for g in &t.garbage {
            let inside = |lo, hi| g.start >= lo && g.end <= hi;
            if !inside(0x0200_0000, 0x0204_0000) && !inside(0x0300_0000, 0x0300_8000) {
                return Err(format!(
                    "garbage: {:#010x}..{:#010x} isn't inside EWRAM or IWRAM",
                    g.start, g.end
                ));
            }
        }
        let skips = |ranges: Vec<Range>, what: &str| {
            let skip = |r: Range| Skip {
                start: r.start,
                end: r.end,
                why: format!("{what}: {}", r.why),
                only: None,
            };
            ranges.into_iter().map(skip).collect()
        };
        let copied = |c: Copied| Skip {
            start: c.dst,
            end: c.dst.saturating_add(c.len),
            why: format!(
                "code the game copies from ROM {:#010x} ({file}'s [[copy]])",
                c.src
            ),
            only: None,
        };
        Ok(Ram {
            stacks: skips(
                t.stack,
                &format!("a stack outside IWRAM ({file}'s [[stack]])"),
            ),
            garbage: skips(
                t.garbage,
                &format!("garbage the game never reads ({file}'s [[garbage]])"),
            ),
            copies: t.copy.into_iter().map(copied).collect(),
        })
    }
}

/// A table of `leftovers.toml`, which says more for `gbaa-play compare-lift`.
#[derive(Deserialize)]
struct Left {
    #[serde(default)]
    returns: Vec<Returns>,
    #[serde(default)]
    register: Vec<Register>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Register {
    start: u32,
    end: u32,
    from: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Returns {
    start: u32,
    end: u32,
    lift: u32,
    why: String,
}

/// What the text of a game's `leftovers.toml` lets pass: where its task
/// switcher keeps the places tasks go on at, and the one word that the native
/// program has there for all of them (`[[returns]]`), and what a function
/// stores of a register that it never set (`[[register]]`).
pub fn left(text: &str) -> Result<Vec<Skip>, String> {
    let all: Left = toml::from_str(text).map_err(|e| e.to_string())?;
    let returns = all.returns.into_iter();
    let returns = returns.map(|r| (r.start, r.end, r.why, Only::GoesOn(r.lift)));
    let registers = all.register.into_iter();
    let registers = registers.map(|r| {
        let why = format!("a register that nobody set: {}", r.from);
        (r.start, r.end, why, Only::Junk)
    });
    let skip = |(start, end, why, only)| {
        if start >= end {
            return Err(format!("{start:#010x} not below {end:#010x}"));
        }
        let only = Some(only);
        Ok(Skip {
            start,
            end,
            why,
            only,
        })
    };
    returns.chain(registers).map(skip).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ram(text: &str) -> Result<Ram, String> {
        Ram::parse(text, Path::new("mods/x/holes.toml"))
    }

    #[test]
    fn reads_the_ranges_and_leaves_the_lifters_tables() {
        let r = ram("skip_fn_flow = \"why\"\n\
             [[jump]]\nat = 0x10\ntargets = [0x20]\nwhy = \"x\"\n\
             [[garbage]]\nstart = 0x02020000\nend = 0x02020002\nwhy = \"padding\"\n")
        .unwrap();
        assert!(r.stacks.is_empty() && r.copies.is_empty());
        let g = &r.garbage[0];
        assert_eq!((g.start, g.end), (0x0202_0000, 0x0202_0002));
        assert!(g.why.contains("mods/x/holes.toml") && g.why.ends_with("padding"));
    }

    #[test]
    fn refuses_a_range_that_is_none() {
        for bad in [
            "[[stack]]\nstart = 0x10\nend = 0x10\nwhy = \"x\"\n",
            "[[stack]]\nstart = 0x10\nwhy = \"x\"\n",
            "[[stack]]\nstart = 0x10\nend = 0x20\n",
            "[[garbage]]\nstart = 0x08000000\nend = 0x08000002\nwhy = \"x\"\n",
            "[[garbage]]\nstart = 0x0203fffe\nend = 0x03000002\nwhy = \"x\"\n",
            "[[garbage]]\nstart = 0x02000002\nend = 0x02000002\nwhy = \"x\"\n",
            "[[copy]]\nsrc = 0x08000104\nwhy = \"x\"\n",
        ] {
            assert!(ram(bad).is_err(), "{bad}");
        }
    }
}
