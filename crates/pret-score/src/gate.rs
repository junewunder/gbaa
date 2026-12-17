//! The pret-score gate (`pret-gate`, `just pret-gate`): Emerald's leftovers
//! at HEAD against the base's (the merge-base with origin/main), with
//! Metroid, held out, logged beside them. This module is the arithmetic:
//! the totals out of two `summary.toml`s, the verdict, the row and the
//! fingerprint of what a cached measurement depended on outside the commit.
//! The binary (`src/bin/pret-gate.rs`) measures, caches and writes the row.

use std::collections::BTreeMap;

/// The game whose leftovers must move the way the gate asks.
pub const TUNED: &str = "emerald";
/// The game held out: logged, flagged when it rises a lot, never failed on.
pub const HELD_OUT: &str = "metroid";

/// How far Metroid's total may rise before the row flags it, by default.
/// The readable group's units logged Metroid's side effects per kind: the
/// largest rise was +82 (casts, from named narrow and signed compares), the
/// rest +25 or less (casts, untyped pointers, unnamed numbers, compiler
/// shapes); a rule's own effect on Metroid ran from -12 to -4,400. A rise
/// past 100 is more than any rule's side effect so far.
pub const METROID_FLAG: u64 = 100;

/// Which way Emerald's total must move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// Strictly fewer leftovers than the base: a readability rule's unit.
    Fall,
    /// No more than the base: a unit whose card measures something else (a
    /// native route, a build, a tool) and must not make Emerald read worse.
    Hold,
}

impl Need {
    pub fn parse(s: &str) -> Option<Need> {
        match s {
            "fall" => Some(Need::Fall),
            "hold" => Some(Need::Hold),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Need::Fall => "fall",
            Need::Hold => "hold",
        }
    }
}

/// A total only covers the functions matched to the C by name.
#[derive(Debug, PartialEq, Eq)]
pub struct Counts {
    pub matched: u64,
    pub kinds: BTreeMap<String, u64>,
}

/// Each game's leftovers per kind (`[game.leftovers.kinds.<kind>] total`)
/// out of a pret-score `summary.toml`. Read as plain TOML, so a summary
/// written by an older pret-score (a base commit's) reads too.
pub fn kind_totals(summary: &str) -> Result<BTreeMap<String, Counts>, String> {
    let t: toml::Table = summary.parse().map_err(|e| format!("{e}"))?;
    let mut out = BTreeMap::new();
    let games = t
        .get("game")
        .and_then(|g| g.as_array())
        .ok_or("no [[game]] tables")?;
    for g in games {
        let name = g
            .get("name")
            .and_then(|n| n.as_str())
            .ok_or("a [[game]] without a name")?;
        let mut kinds = BTreeMap::new();
        if let Some(ks) = g
            .get("leftovers")
            .and_then(|l| l.get("kinds"))
            .and_then(|k| k.as_table())
        {
            for (kind, score) in ks {
                let total = score
                    .get("total")
                    .and_then(|t| t.as_integer())
                    .ok_or(format!("{name}: {kind} has no total"))?;
                kinds.insert(kind.clone(), total as u64);
            }
        }
        let matched = g
            .get("leftovers")
            .and_then(|l| l.get("functions"))
            .and_then(|f| f.as_integer())
            .and_then(|n| u64::try_from(n).ok())
            .ok_or(format!("{name}: no valid count of functions matched to C"))?;
        out.insert(name.to_string(), Counts { matched, kinds });
    }
    Ok(out)
}

/// Include side effects even on a cache hit, where the full score table
/// isn't printed. Keep Metroid aggregate-only.
pub fn changes(game: &str, base: &Counts, head: &Counts) -> String {
    let mut line = format!(
        "{game}: functions matched to C {} -> {}",
        base.matched, head.matched
    );
    for (kind, before) in &base.kinds {
        if let Some(after) = head.kinds.get(kind)
            && after != before
        {
            line.push_str(&format!(
                ", {kind} {}{}",
                sign(*after, *before),
                after.abs_diff(*before)
            ));
        }
    }
    line
}

/// One game's total over `kinds`, or over every kind both summaries have
/// when `kinds` is empty (a kind the base's pret-score didn't count yet
/// isn't compared). Gives the kinds summed.
pub fn totals(
    base: &BTreeMap<String, u64>,
    head: &BTreeMap<String, u64>,
    kinds: &[String],
) -> Result<(u64, u64, Vec<String>), String> {
    let chosen: Vec<String> = if kinds.is_empty() {
        base.keys()
            .filter(|k| head.contains_key(*k))
            .cloned()
            .collect()
    } else {
        kinds.to_vec()
    };
    if chosen.is_empty() {
        return Err("no leftover kind both summaries count".into());
    }
    let mut b = 0;
    let mut h = 0;
    for k in &chosen {
        b += base
            .get(k)
            .ok_or(format!("the base's summary has no kind {k}"))?;
        h += head
            .get(k)
            .ok_or(format!("HEAD's summary has no kind {k}"))?;
    }
    Ok((b, h, chosen))
}

/// The gate's verdict on two measurements.
#[derive(Debug, PartialEq, Eq)]
pub struct Verdict {
    pub pass: bool,
    /// Metroid rose by more than the flag's threshold.
    pub metroid_flag: bool,
    /// One line naming both games' numbers.
    pub message: String,
}

pub fn verdict(
    need: Need,
    emerald: (u64, u64),
    metroid: (u64, u64),
    matched: (u64, u64),
    metroid_flag: u64,
    kinds: &str,
) -> Verdict {
    let (eb, eh) = emerald;
    let (mb, mh) = metroid;
    // Dropping a match can lower every total without improving any function.
    let (before, after) = matched;
    let pass = match need {
        Need::Fall => eh < eb && after >= before,
        Need::Hold => eh <= eb,
    };
    let rose = mh.saturating_sub(mb);
    let flag = rose > metroid_flag;
    let ask = match need {
        Need::Fall => "must fall",
        Need::Hold => "must not rise",
    };
    let mut message = format!(
        "{}: Emerald's leftovers ({kinds}) {eb} at the base, {eh} at HEAD ({}{}; {ask}); Metroid, held out, {mb} -> {mh} ({}{})",
        if pass { "pass" } else { "FAIL" },
        sign(eh, eb),
        eh.abs_diff(eb),
        sign(mh, mb),
        mh.abs_diff(mb),
    );
    if need == Need::Fall && after < before {
        message += &format!(". Emerald matched fewer functions to C ({before} -> {after})");
    }
    if flag {
        message += &format!(". METROID ROSE BY {rose}, more than {metroid_flag}: tell the owner");
    }
    Verdict {
        pass,
        metroid_flag: flag,
        message,
    }
}

fn sign(now: u64, was: u64) -> &'static str {
    if now >= was { "+" } else { "-" }
}

/// The row file's header, tab-separated like its rows.
pub const ROW_HEADER: &str = "time\ttask\tattempt\tcommit\tbase\tkinds\tneed\temerald_base\temerald_head\tmetroid_base\tmetroid_head\tverdict\tmetroid_flag";

/// The fields of one row, in [`ROW_HEADER`]'s order.
pub struct Row<'a> {
    pub time: &'a str,
    pub task: &'a str,
    pub attempt: &'a str,
    pub commit: &'a str,
    pub base: &'a str,
    pub kinds: &'a str,
    pub need: Need,
    pub emerald: (u64, u64),
    pub metroid: (u64, u64),
    pub verdict: &'a Verdict,
}

impl Row<'_> {
    pub fn line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.time,
            self.task,
            self.attempt,
            self.commit,
            self.base,
            self.kinds,
            self.need.word(),
            self.emerald.0,
            self.emerald.1,
            self.metroid.0,
            self.metroid.1,
            if self.verdict.pass { "pass" } else { "fail" },
            if self.verdict.metroid_flag {
                format!("ROSE +{}", self.metroid.1 - self.metroid.0)
            } else {
                String::new()
            },
        )
    }
}

/// FNV-1a over `parts`, each with its length first: the fingerprint of
/// what a measurement read outside the commit (the holes files in mods/,
/// the names maps in $GBAA_DATA). A cached measurement with another
/// fingerprint is measured again.
pub fn fingerprint<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for p in parts {
        eat(&(p.len() as u64).to_le_bytes());
        eat(p);
    }
    format!("{h:016x}")
}

/// `games.toml`'s inputs outside the commit, per game: (holes, map).
pub fn outside_inputs(games_toml: &str) -> Result<Vec<(String, String, String)>, String> {
    let t: toml::Table = games_toml.parse().map_err(|e| format!("{e}"))?;
    let games = t
        .get("game")
        .and_then(|g| g.as_array())
        .ok_or("no [[game]] tables")?;
    Ok(games
        .iter()
        .map(|g| {
            let s = |k: &str| {
                g.get(k)
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string()
            };
            (s("name"), s("holes"), s("map"))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUMMARY: &str = r#"
commit = "abc"

[[game]]
name = "emerald"
functions = 3

[game.leftovers]
functions = 2

[game.leftovers.kinds.casts]
total = 100
median = 2.0

[game.leftovers.kinds.stack_slots]
total = 40

[[game]]
name = "metroid"

[game.leftovers]
functions = 1

[game.leftovers.kinds.casts]
total = 30

[game.leftovers.kinds.stack_slots]
total = 9
"#;

    fn map(kv: &[(&str, u64)]) -> BTreeMap<String, u64> {
        kv.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    #[test]
    fn reads_each_games_kind_totals() {
        let t = kind_totals(SUMMARY).unwrap();
        assert_eq!(
            t["emerald"].kinds,
            map(&[("casts", 100), ("stack_slots", 40)])
        );
        assert_eq!(
            t["metroid"].kinds,
            map(&[("casts", 30), ("stack_slots", 9)])
        );
    }

    #[test]
    fn losing_matches_cannot_win_a_readability_gate() {
        let base = kind_totals(SUMMARY).unwrap();
        let head = kind_totals(
            &SUMMARY
                .replace("functions = 2", "functions = 1")
                .replace("total = 100", "total = 90")
                .replace("total = 40", "total = 41"),
        )
        .unwrap();
        let (b, h) = (&base[TUNED], &head[TUNED]);
        assert_eq!(
            changes(TUNED, b, h),
            "emerald: functions matched to C 2 -> 1, casts -10, stack_slots +1"
        );
        for need in [Need::Fall, Need::Hold] {
            let v = verdict(
                need,
                (100, 90),
                (30, 30),
                (b.matched, h.matched),
                100,
                "casts",
            );
            assert_eq!(v.pass, need == Need::Hold);
            assert_eq!(v.message.starts_with("FAIL"), !v.pass);
        }
        assert!(kind_totals(&SUMMARY.replace("functions = 2", "functions = -1")).is_err());
    }

    #[test]
    fn totals_compare_only_the_kinds_both_count() {
        let base = map(&[("casts", 100), ("stack_slots", 40)]);
        let head = map(&[("casts", 90), ("stack_slots", 41), ("new_kind", 500)]);
        assert_eq!(
            totals(&base, &head, &[]).unwrap(),
            (140, 131, vec!["casts".into(), "stack_slots".into()])
        );
        assert_eq!(
            totals(&base, &head, &["stack_slots".into()]).unwrap(),
            (40, 41, vec!["stack_slots".into()])
        );
        assert!(totals(&base, &head, &["new_kind".into()]).is_err());
    }

    #[test]
    fn fall_needs_fewer_and_hold_allows_equal() {
        assert!(verdict(Need::Fall, (10, 9), (5, 5), (2, 2), 100, "all").pass);
        assert!(!verdict(Need::Fall, (10, 10), (5, 5), (2, 2), 100, "all").pass);
        assert!(verdict(Need::Hold, (10, 10), (5, 5), (2, 2), 100, "all").pass);
        assert!(!verdict(Need::Hold, (10, 11), (5, 5), (2, 2), 100, "all").pass);
    }

    #[test]
    fn a_metroid_rise_flags_but_never_fails() {
        let v = verdict(Need::Fall, (10, 9), (500, 601), (2, 2), 100, "all");
        assert!(v.pass);
        assert!(v.metroid_flag);
        assert!(v.message.contains("METROID ROSE BY 101"), "{}", v.message);
        let v = verdict(Need::Fall, (10, 9), (500, 600), (2, 2), 100, "all");
        assert!(!v.metroid_flag);
    }

    #[test]
    fn the_failure_names_both_games_numbers() {
        let v = verdict(
            Need::Fall,
            (140, 141),
            (39, 30),
            (2, 2),
            100,
            "casts+stack_slots",
        );
        assert_eq!(
            v.message,
            "FAIL: Emerald's leftovers (casts+stack_slots) 140 at the base, 141 at HEAD (+1; must fall); Metroid, held out, 39 -> 30 (-9)"
        );
    }

    #[test]
    fn a_row_has_every_column() {
        let v = verdict(Need::Fall, (10, 9), (500, 700), (2, 2), 100, "all");
        let row = Row {
            time: "2026-12-08T00:00:00Z",
            task: "3",
            attempt: "2",
            commit: "head",
            base: "base",
            kinds: "all",
            need: Need::Fall,
            emerald: (10, 9),
            metroid: (500, 700),
            verdict: &v,
        }
        .line();
        assert_eq!(row.split('\t').count(), ROW_HEADER.split('\t').count());
        assert!(row.ends_with("\tpass\tROSE +200"), "{row}");
    }

    #[test]
    fn the_fingerprint_sees_where_bytes_split() {
        let a = fingerprint([b"ab".as_slice(), b"c".as_slice()]);
        let b = fingerprint([b"a".as_slice(), b"bc".as_slice()]);
        assert_ne!(a, b);
        assert_eq!(a, fingerprint([b"ab".as_slice(), b"c".as_slice()]));
    }

    #[test]
    fn outside_inputs_are_each_games_holes_and_map() {
        let g = "[[game]]\nname = \"emerald\"\nlift = \"x\"\nholes = \"mods/emerald/holes.toml\"\nmap = \"names/e.toml\"\n";
        assert_eq!(
            outside_inputs(g).unwrap(),
            vec![(
                "emerald".to_string(),
                "mods/emerald/holes.toml".to_string(),
                "names/e.toml".to_string()
            )]
        );
    }
}
