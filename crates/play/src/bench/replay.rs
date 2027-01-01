//! `compare-lift --replay NEW`: the new lifter's build beside today's, all
//! of RAM after every frame, from the same presses. Goes with the bridge.
//!
//! C copies what it never set: a struct's padding, a name past its end mark.
//! That is whatever was on the stack before, which the two builds use
//! differently, so some bytes differ with nothing wrong. Those are told from
//! a fault by a third build, the new one with [`JUNK`] in every new
//! function's locals as it starts (`guest`'s `fill`): where a byte differs
//! from today's it has to hold junk there, and something else without it.
//! Only the locals changed, so it came from one that nobody set. Any other
//! byte that differs fails the check, as does one that junk changed to
//! something else: that was worked out from a local nobody set.
//!
//! The stack itself isn't compared, from the lowest the ROM's run had it.
use super::{
    Value, edit,
    runner::{self, Runner},
};
use crate::game::Sound;
use codegen::names::SourceMap;
use guest::JUNK;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

/// Who is known to leave such bytes: game-derived, so private.
const LEFT: &str = "mods/emerald/leftovers.toml";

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
    pub fn load() -> Result<Self, String> {
        if !Path::new(LEFT).is_file() {
            return Ok(Self::default());
        }
        let text = crate::book::read(Path::new(LEFT))?;
        toml::from_slice(&text).map_err(|e| format!("{LEFT}: {e}"))
    }
    fn from(&self, a: u32) -> Option<&str> {
        let of = |l: &&Left| (l.start..l.end).contains(&a);
        self.leftover.iter().find(of).map(|l| &*l.from)
    }
}

/// A frame, and a byte in it: today's, the new build's, the filled one's.
type Seen = (usize, [u8; 3]);

/// How a byte differs, and since when.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Byte {
    first: Seen,
    /// Where junk didn't explain it.
    wrong: Option<Seen>,
}

/// The bytes that differ, by address.
pub type Bytes = BTreeMap<u32, Byte>;

/// Whether what a byte holds in the three builds is a local's that nobody set.
fn left([_, new, filled]: [u8; 3]) -> bool {
    new != filled && JUNK.contains(&filled)
}

/// Adds what differs in frame `n`.
fn compare(bytes: &mut Bytes, n: usize, today: &[u8], new: &[u8], filled: &[u8]) {
    const PAGE: usize = 256;
    let pages = today.chunks(PAGE).zip(new.chunks(PAGE));
    for (p, ((t, w), f)) in pages.zip(filled.chunks(PAGE)).enumerate() {
        if t == w && w == f {
            continue;
        }
        for (i, ((&t, &w), &f)) in t.iter().zip(w).zip(f).enumerate() {
            // Where only the filled build has junk, both had the same there.
            if t == w && (w == f || left([t, w, f])) {
                continue;
            }
            let seen = (n, [t, w, f]);
            let b = bytes.entry(runner::address(p * PAGE + i)).or_insert(Byte {
                first: seen,
                wrong: None,
            });
            if !left(seen.1) {
                b.wrong.get_or_insert(seen);
            }
        }
    }
}

/// The two builds, in one case.
pub struct Replay {
    hosts: [(&'static str, Runner); 2],
    bytes: Bytes,
    /// What else went differently first: a picture, a sound, a stop.
    wrong: Option<String>,
}

impl Replay {
    pub fn start(bins: &Bins, save: &[u8], dir: &Path) -> Result<Self, String> {
        let host = |name: &'static str, bin: &Path| {
            let log = dir.join(format!("{name}.log"));
            let log = fs::File::create(log).map_err(|e| e.to_string())?;
            let host = Runner::lift(bin, save, Some(log));
            host.map(|h| (name, h)).map_err(|e| format!("{name}: {e}"))
        };
        Ok(Self {
            hosts: [host("new", &bins.new)?, host("filled", &bins.filled)?],
            bytes: Bytes::new(),
            wrong: None,
        })
    }

    pub fn edit(&mut self, map: &SourceMap, set: &BTreeMap<String, Value>) -> Result<(), String> {
        self.hosts
            .iter_mut()
            .try_for_each(|h| edit(&mut h.1, map, set))
    }

    /// Frame `n`, which today's build has played with the same `keys`.
    /// Nothing more is looked at once a picture or a sound differs.
    pub fn frame(&mut self, n: usize, keys: Option<u16>, today: &Runner, sound: &Sound) {
        if self.wrong.is_some() {
            return;
        }
        for (name, host) in &mut self.hosts {
            if let Some(k) = keys
                && let Err(e) = host.play(&[k])
            {
                self.wrong = Some(format!("the {name} build stops in frame {n}: {e}"));
                return;
            }
            let same = host.take_sound().is_some_and(|s| s == *sound);
            let what = match host.picture() == today.picture() {
                false => "picture",
                true if !same => "sound",
                true => continue,
            };
            self.wrong = Some(format!("the {name} build's {what} differs in frame {n}"));
            return;
        }
        let [a, b, c] = [today, &self.hosts[0].1, &self.hosts[1].1].map(Runner::ram);
        compare(&mut self.bytes, n, a, b, c);
    }

    /// Today's build stopped.
    pub fn stop(&mut self, n: usize) {
        let why = || format!("today's build stops in frame {n}: nothing to compare with");
        self.wrong.get_or_insert_with(why);
    }

    /// The bytes that differ below the stack, whose lowest address was
    /// `low_sp`, and what is wrong, if anything.
    pub fn end(mut self, low_sp: u32) -> (Bytes, Option<String>) {
        self.bytes.split_off(&low_sp);
        let wrong = self.bytes.iter().find_map(|(a, b)| Some((a, b.wrong?)));
        let wrong = wrong.map(|(a, (n, [t, w, f]))| {
            format!(
                "{a:#010x} in frame {n} is {t:#04x} in today's build, {w:#04x} in the new one \
                 and {f:#04x} where locals are junk: not a local that nobody set"
            )
        });
        (self.bytes, self.wrong.or(wrong))
    }
}

/// All the cases' bytes, a line for each run of them from one place.
pub fn report(cases: &BTreeMap<u32, (usize, bool)>, known: &Known, map: &SourceMap) -> String {
    let (wrong, named) = (
        cases.values().filter(|c| c.1).count(),
        cases.keys().filter(|a| known.from(**a).is_some()).count(),
    );
    let mut out = format!(
        "replay: {} bytes of RAM differ from today's build, {} a local's that nobody set ({named} by a known store), {wrong} wrong\n",
        cases.len(),
        cases.len() - wrong,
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
            (true, _) => "WRONG",
            (_, Some(from)) => from,
            _ => "store not known",
        };
        let _ = writeln!(
            out,
            "  {a:#010x} {} bytes, {at}, in {} cases: {from}",
            end - a,
            c.0
        );
    }
    out
}

/// Adds one case's to all: how many cases have each, and if any has it wrong.
pub fn add(all: &mut BTreeMap<u32, (usize, bool)>, case: &Bytes) {
    for (&a, b) in case {
        let of = all.entry(a).or_default();
        *of = (of.0 + 1, of.1 | b.wrong.is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const J: u8 = JUNK[2];

    fn found(today: u8, new: u8, filled: u8) -> Option<bool> {
        let (mut a, mut b, mut c) = (vec![7; 600], vec![7; 600], vec![7; 600]);
        (a[300], b[300], c[300]) = (today, new, filled);
        let mut bytes = Bytes::new();
        compare(&mut bytes, 1, &a, &b, &c);
        assert!(bytes.keys().all(|&k| k == 0x0200_0000 + 300));
        bytes.values().next().map(|b| b.wrong.is_some())
    }

    #[test]
    fn only_junk_explains_a_byte() {
        assert_eq!(found(1, 1, 1), None);
        assert_eq!(found(1, 2, J), Some(false));
        // It doesn't come from a local: junk in them changes nothing.
        assert_eq!(found(1, 2, 2), Some(true));
        // It had that before there was junk.
        assert_eq!(found(1, J, J), Some(true));
        // It is worked out from a local that nobody set.
        assert_eq!(found(1, 2, 3), Some(true));
        assert_eq!(found(1, 1, 3), Some(true));
        // Both had the same by chance.
        assert_eq!(found(1, 1, J), None);
    }

    #[test]
    fn a_byte_wrong_in_one_frame_is_wrong() {
        let mut bytes = Bytes::new();
        compare(&mut bytes, 1, &[1], &[2], &[J]);
        compare(&mut bytes, 2, &[1], &[2], &[2]);
        compare(&mut bytes, 3, &[1], &[2], &[J]);
        let b = bytes[&0x0200_0000];
        assert_eq!((b.first.0, b.wrong), (1, Some((2, [1, 2, 2]))));
        let mut all = BTreeMap::new();
        add(&mut all, &bytes);
        add(
            &mut all,
            &BTreeMap::from([(0x0200_0000, Byte { wrong: None, ..b })]),
        );
        assert_eq!(all[&0x0200_0000], (2, true));
        let known = Known::default();
        let said = report(&all, &known, &SourceMap::default());
        assert!(
            said.contains("0 a local's that nobody set (0 by a known store), 1 wrong"),
            "{said}"
        );
        assert!(
            said.contains("0x02000000 1 bytes, no variable, in 2 cases: WRONG"),
            "{said}"
        );
    }

    #[test]
    fn bytes_of_one_store_are_one_line() {
        let all = [0, 1, 2, 5].map(|a| (0x0200_0010 + a, (1, false)));
        let known: Known = toml::from_str(
            "[[leftover]]\nstart = 0x02000010\nend = 0x02000012\nfrom = \"copy's local\"\n",
        )
        .unwrap();
        let said = report(&all.into(), &known, &SourceMap::default());
        let lines: Vec<&str> = said.lines().collect();
        assert!(lines[0].contains("4 bytes") && lines[0].contains("(2 by a known store), 0 wrong"));
        assert!(lines[1].contains("0x02000010 2 bytes") && lines[1].ends_with("copy's local"));
        assert!(lines[2].contains("0x02000012 1 bytes") && lines[2].ends_with("not known"));
        assert!(lines[3].contains("0x02000015 1 bytes"));
    }
}
