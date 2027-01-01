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

/// How far an Emerald kind the gate wasn't asked about may rise when it was
/// asked about others. The rules that landed raised another kind by 91 at
/// most (ptr_copies, from early returns; then stack_slots +59 and
/// decl_then_assign +54, the rest +50 or less), but for one that copied
/// epilogues and raised sp_arith by 5,422: a rise to accept by name. The
/// change this margin is for, locals passed as `&local`, raised casts by
/// 324 to 349 and code_addr_values by 231 to 343.
pub const SIDE_MARGIN: u64 = 100;

/// The kinds that say a type is wrong or missing. They are small (22 and
/// 1,044 on Emerald), so [`SIDE_MARGIN`] would hide a real loss.
pub const TYPE_KINDS: [&str; 2] = ["untyped_ptrs", "wrong_types"];

/// How far one of [`TYPE_KINDS`] may rise. The rules that landed left both
/// alone or moved them by 4 or 5 down, but for one untraced untyped_ptrs
/// +35; `&local` raised wrong_types by 106 to 111.
pub const TYPE_MARGIN: u64 = 5;

/// The rise allowed in a kind the gate wasn't asked about.
pub fn margin(kind: &str) -> u64 {
    if TYPE_KINDS.contains(&kind) {
        TYPE_MARGIN
    } else {
        SIDE_MARGIN
    }
}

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
        } else if !head.kinds.contains_key(kind) {
            line.push_str(&format!(", {kind} not counted any more"));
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

/// One game's total before and after, and the kinds in it.
pub type Total = (u64, u64, Vec<String>);

/// Emerald's and Metroid's [`totals`]. With none asked for, each is taken over
/// its own kinds: one that Emerald stopped counting is still Metroid's.
pub fn both(
    base: &BTreeMap<String, Counts>,
    head: &BTreeMap<String, Counts>,
    kinds: &[String],
) -> Result<(Total, Total), String> {
    let of = |game: &str| {
        let none = |at: &str| format!("{at} summary has no game {game}");
        let b = base.get(game).ok_or_else(|| none("base"))?;
        let h = head.get(game).ok_or_else(|| none("HEAD"))?;
        totals(&b.kinds, &h.kinds, kinds)
    };
    Ok((of(TUNED)?, of(HELD_OUT)?))
}

/// What is to be said of a game whose list of functions in the new lifter's
/// form (`mods/GAME/forms.txt`) is `now` and was `was`, if that isn't the
/// same: both sides are given the list as it is now.
pub fn list_changed(game: &str, was: Option<&str>, now: Option<&str>) -> Option<String> {
    let new = |l: Option<&str>| match l {
        Some(l) => {
            let new = l.lines().filter_map(|l| l.split_once(": "));
            let new = new.filter(|(_, how)| how.starts_with("new")).count();
            format!("{new} functions in the new form")
        }
        None => "no list".into(),
    };
    (was != now).then(|| {
        format!(
            "mods/{game}/forms.txt CHANGED ({} -> {}): both sides were given the new one, so these numbers don't show what that does",
            new(was),
            new(now)
        )
    })
}

/// The same of the facts files beside that list, `n` of which changed.
pub fn facts_changed(game: &str, n: usize) -> Option<String> {
    let files = if n == 1 { "file" } else { "files" };
    (n != 0).then(|| {
        format!(
            "mods/{game}/facts CHANGED ({n} {files} of it): both sides were given the new ones, so these numbers don't show what that does"
        )
    })
}

/// What happened to the Emerald kinds the gate wasn't asked about.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Side {
    /// Each kind that rose past its margin, unaccepted: any fails the gate.
    pub over: Vec<Rise>,
    /// Each kind whose rise the card accepted, however it moved, and why.
    pub accepted: Vec<(Rise, String)>,
}

/// One kind's count at the base and at HEAD.
#[derive(Debug, PartialEq, Eq)]
pub struct Rise {
    pub kind: String,
    pub base: u64,
    pub head: u64,
}

impl Rise {
    /// `casts +332`.
    fn short(&self) -> String {
        format!(
            "{} {}{}",
            self.kind,
            sign(self.head, self.base),
            self.head.abs_diff(self.base)
        )
    }
}

impl Side {
    /// The row's `over` field: `casts +332; wrong_types +108`.
    fn over_field(&self) -> String {
        let over: Vec<String> = self.over.iter().map(Rise::short).collect();
        over.join("; ")
    }

    /// The row's `accepted` field: `casts +332 (why)`.
    fn accepted_field(&self) -> String {
        let accepted: Vec<String> = self
            .accepted
            .iter()
            .map(|(rise, why)| format!("{} ({why})", rise.short()))
            .collect();
        accepted.join("; ")
    }
}

/// `KIND=REASON`, a rise accepted on the command line. The reason must say
/// something; its whitespace is made single spaces, so it fits in a row.
pub fn parse_accept(s: &str) -> Option<(String, String)> {
    let (kind, why) = s.split_once('=')?;
    let why = why.split_whitespace().collect::<Vec<_>>().join(" ");
    (!kind.is_empty() && !why.is_empty()).then(|| (kind.to_string(), why))
}

/// Emerald's kinds outside `chosen`, against their margins. With none
/// chosen every kind is in the total already, so there are no others. A
/// kind the base's pret-score didn't count yet isn't compared. An accepted
/// kind that isn't one of the others is a mistake in the card.
pub fn side_effects(
    base: &BTreeMap<String, u64>,
    head: &BTreeMap<String, u64>,
    chosen: &[String],
    accept: &BTreeMap<String, String>,
) -> Result<Side, String> {
    if chosen.is_empty() && !accept.is_empty() {
        return Err("--accept needs a --kind: without one only the total is judged".into());
    }
    if let Some(kind) = accept.keys().find(|k| chosen.contains(k)) {
        return Err(format!(
            "--accept {kind}: the gate is asked about {kind} itself"
        ));
    }
    if let Some(kind) = accept.keys().find(|k| !head.contains_key(*k)) {
        return Err(format!("--accept {kind}: HEAD's summary has no such kind"));
    }
    let mut side = Side::default();
    if chosen.is_empty() {
        return Ok(side);
    }
    for (kind, &before) in base {
        let Some(&after) = head.get(kind) else {
            continue;
        };
        if chosen.contains(kind) {
            continue;
        }
        let rise = Rise {
            kind: kind.clone(),
            base: before,
            head: after,
        };
        if let Some(why) = accept.get(kind) {
            side.accepted.push((rise, why.clone()));
        } else if after.saturating_sub(before) > margin(kind) {
            side.over.push(rise);
        }
    }
    Ok(side)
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
    side: &Side,
) -> Verdict {
    let (eb, eh) = emerald;
    let (mb, mh) = metroid;
    // Dropping a match can lower every total without improving any function.
    let (before, after) = matched;
    let moved = match need {
        Need::Fall => eh < eb,
        Need::Hold => eh <= eb,
    };
    let pass = moved && after >= before && side.over.is_empty();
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
    if after < before {
        message += &format!(". Emerald matched fewer functions to C ({before} -> {after})");
    }
    for rise in &side.over {
        message += &format!(
            ". Emerald's {} ROSE BY {} ({} -> {}), more than the {} allowed beside {kinds}",
            rise.kind,
            rise.head - rise.base,
            rise.base,
            rise.head,
            margin(&rise.kind)
        );
    }
    if !side.accepted.is_empty() {
        message += &format!(". Accepted: {}", side.accepted_field());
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

/// The row file's header, tab-separated like its rows. A file begun under
/// an older header gets this one again above the first row that needs it.
pub const ROW_HEADER: &str = "time\ttask\tattempt\tcommit\tbase\tkinds\tneed\temerald_base\temerald_head\tmetroid_base\tmetroid_head\tverdict\tmetroid_flag\tover\taccepted";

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
    pub side: &'a Side,
}

impl Row<'_> {
    pub fn line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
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
            self.side.over_field(),
            self.side.accepted_field(),
        )
    }
}

/// Whether [`ROW_HEADER`] must go above the next row of a file holding
/// `rows`: the last header in it is another one, or there is none.
pub fn needs_header(rows: &str) -> bool {
    rows.lines().rfind(|l| l.starts_with("time\t")) != Some(ROW_HEADER)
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

/// The same games and paths the scorer reads, from the measured revision.
pub fn outside_inputs(games_toml: &str) -> Result<Vec<crate::Game>, String> {
    toml::from_str::<crate::Games>(games_toml)
        .map(|games| games.game)
        .map_err(|e| e.to_string())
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
    fn a_kind_emerald_stopped_counting_is_still_metroids() {
        let of = |kinds: [&[(&str, u64)]; 2]| {
            let [e, m] = kinds.map(|k| Counts {
                matched: 1,
                kinds: map(k),
            });
            BTreeMap::from([(TUNED.to_string(), e), (HELD_OUT.to_string(), m)])
        };
        let base = of([&[("casts", 9), ("off", 2)], &[("casts", 3), ("off", 5)]]);
        let head = of([&[("casts", 8)], &[("casts", 3), ("off", 5000)]]);
        let (emerald, metroid) = both(&base, &head, &[]).unwrap();
        assert_eq!(emerald, (9, 8, vec!["casts".into()]));
        assert_eq!(metroid, (8, 5003, vec!["casts".into(), "off".into()]));
        let (_, metroid) = both(&base, &head, &["casts".into()]).unwrap();
        assert_eq!((metroid.0, metroid.1), (3, 3));
    }

    #[test]
    fn another_list_is_told_of() {
        let list = "0x08000000 A: new\n0x08000010 B: new (x)\n0x08000020 C: not\n";
        assert_eq!(list_changed("g", Some(list), Some(list)), None);
        assert_eq!(list_changed("g", None, None), None);
        let said = list_changed("g", None, Some(list)).unwrap();
        assert!(
            said.contains("(no list -> 2 functions in the new form)"),
            "{said}"
        );
        // As many, but others.
        let other = list
            .replace(" A: new", " A: not")
            .replace(" C: not", " C: new");
        assert!(list_changed("g", Some(list), Some(&other)).is_some());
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
                &Side::default(),
            );
            assert!(!v.pass);
            assert!(
                v.message.starts_with("FAIL")
                    && v.message.contains("matched fewer functions to C (2 -> 1)"),
                "{}",
                v.message
            );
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
        assert!(
            verdict(
                Need::Fall,
                (10, 9),
                (5, 5),
                (2, 2),
                100,
                "all",
                &Side::default()
            )
            .pass
        );
        assert!(
            !verdict(
                Need::Fall,
                (10, 10),
                (5, 5),
                (2, 2),
                100,
                "all",
                &Side::default()
            )
            .pass
        );
        assert!(
            verdict(
                Need::Hold,
                (10, 10),
                (5, 5),
                (2, 2),
                100,
                "all",
                &Side::default()
            )
            .pass
        );
        assert!(
            !verdict(
                Need::Hold,
                (10, 11),
                (5, 5),
                (2, 2),
                100,
                "all",
                &Side::default()
            )
            .pass
        );
    }

    #[test]
    fn a_metroid_rise_flags_but_never_fails() {
        let v = verdict(
            Need::Fall,
            (10, 9),
            (500, 601),
            (2, 2),
            100,
            "all",
            &Side::default(),
        );
        assert!(v.pass);
        assert!(v.metroid_flag);
        assert!(v.message.contains("METROID ROSE BY 101"), "{}", v.message);
        let v = verdict(
            Need::Fall,
            (10, 9),
            (500, 600),
            (2, 2),
            100,
            "all",
            &Side::default(),
        );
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
            &Side::default(),
        );
        assert_eq!(
            v.message,
            "FAIL: Emerald's leftovers (casts+stack_slots) 140 at the base, 141 at HEAD (+1; must fall); Metroid, held out, 39 -> 30 (-9)"
        );
    }

    #[test]
    fn a_row_has_every_column() {
        let v = verdict(
            Need::Fall,
            (10, 9),
            (500, 700),
            (2, 2),
            100,
            "all",
            &Side::default(),
        );
        let side = Side {
            over: vec![rise("wrong_types", 22, 130), rise("casts", 10, 342)],
            accepted: vec![(rise("raw_addr", 9, 5), "a named reason".into())],
        };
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
            side: &side,
        }
        .line();
        assert_eq!(row.split('\t').count(), ROW_HEADER.split('\t').count());
        assert!(
            row.ends_with(
                "\tpass\tROSE +200\twrong_types +108; casts +332\traw_addr -4 (a named reason)"
            ),
            "{row}"
        );
    }

    fn rise(kind: &str, base: u64, head: u64) -> Rise {
        Rise {
            kind: kind.into(),
            base,
            head,
        }
    }

    /// The verdict on stack_slots falling 10 -> 9 beside `kind` moving.
    fn beside(need: Need, kind: &str, by: (u64, u64), accept: &[(&str, &str)]) -> Verdict {
        let accept = accept
            .iter()
            .map(|(k, why)| (k.to_string(), why.to_string()))
            .collect();
        let side = side_effects(
            &map(&[("stack_slots", 10), (kind, by.0)]),
            &map(&[("stack_slots", 9), (kind, by.1)]),
            &["stack_slots".into()],
            &accept,
        )
        .unwrap();
        verdict(need, (10, 9), (5, 5), (2, 2), 100, "stack_slots", &side)
    }

    #[test]
    fn another_kind_may_rise_by_its_margin_and_no_more() {
        for need in [Need::Fall, Need::Hold] {
            for (kind, most) in [
                ("casts", SIDE_MARGIN),
                ("wrong_types", TYPE_MARGIN),
                ("untyped_ptrs", TYPE_MARGIN),
            ] {
                assert!(beside(need, kind, (22, 22 + most), &[]).pass, "{kind}");
                assert!(beside(need, kind, (5000, 0), &[]).pass, "{kind}");
                let v = beside(need, kind, (22, 23 + most), &[]);
                assert!(!v.pass, "{kind}");
                let want = format!(
                    ". Emerald's {kind} ROSE BY {} (22 -> {}), more than the {most} allowed beside stack_slots",
                    most + 1,
                    23 + most
                );
                assert!(
                    v.message.starts_with("FAIL") && v.message.ends_with(&want),
                    "{}",
                    v.message
                );
            }
        }
    }

    #[test]
    fn an_accepted_rise_passes_with_its_reason_and_covers_only_its_kind() {
        let why = [("casts", "the C casts here too")];
        let v = beside(Need::Fall, "casts", (100, 432), &why);
        assert!(v.pass);
        assert!(
            v.message
                .ends_with(". Accepted: casts +332 (the C casts here too)"),
            "{}",
            v.message
        );
        let accept = BTreeMap::from([("casts".to_string(), "why".to_string())]);
        let side = side_effects(
            &map(&[("casts", 0), ("goto", 9), ("wrong_types", 22)]),
            &map(&[("casts", 332), ("goto", 1), ("wrong_types", 130)]),
            &["goto".into()],
            &accept,
        )
        .unwrap();
        assert_eq!(side.over, [rise("wrong_types", 22, 130)]);
        assert_eq!(side.accepted, [(rise("casts", 0, 332), "why".into())]);
    }

    #[test]
    fn an_accept_that_covers_nothing_is_refused() {
        let kinds = map(&[("casts", 1), ("goto", 1)]);
        let run = |chosen: &[String], kind: &str| {
            let accept = BTreeMap::from([(kind.to_string(), "why".to_string())]);
            side_effects(&kinds, &kinds, chosen, &accept)
        };
        assert!(run(&["goto".into()], "casts").is_ok());
        assert!(run(&["goto".into()], "goto").is_err());
        assert!(run(&["goto".into()], "cats").is_err());
        assert!(run(&[], "casts").is_err());
    }

    #[test]
    fn only_a_chosen_kind_brings_the_margins() {
        let base = map(&[("casts", 0), ("goto", 900)]);
        let head = map(&[("casts", 500), ("goto", 1), ("new_kind", 700)]);
        let none = BTreeMap::new();
        assert_eq!(
            side_effects(&base, &head, &[], &none).unwrap(),
            Side::default()
        );
        // new_kind isn't in the base, so it can't have risen.
        let side = side_effects(&base, &head, &["goto".into()], &none).unwrap();
        assert_eq!(side.over, [rise("casts", 0, 500)]);
    }

    #[test]
    fn an_accept_names_a_kind_and_a_reason_on_one_line() {
        assert_eq!(
            parse_accept("casts=x = y,\n\tas C does"),
            Some(("casts".into(), "x = y, as C does".into()))
        );
        for bad in ["casts", "casts=", "casts= \t", "=why"] {
            assert_eq!(parse_accept(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_file_with_an_older_header_gets_the_new_one_once() {
        let old = "time\ttask\tverdict\n2026\t1\tpass\n";
        assert!(needs_header(""));
        assert!(needs_header(old));
        assert!(!needs_header(&format!("{old}{ROW_HEADER}\n2026\t1\n")));
    }

    #[test]
    fn the_fingerprint_sees_where_bytes_split() {
        let a = fingerprint([b"ab".as_slice(), b"c".as_slice()]);
        let b = fingerprint([b"a".as_slice(), b"bc".as_slice()]);
        assert_ne!(a, b);
        assert_eq!(a, fingerprint([b"ab".as_slice(), b"c".as_slice()]));
    }

    #[test]
    fn outside_inputs_are_the_games_the_scorer_reads() {
        let games = outside_inputs(include_str!("../games.toml")).unwrap();
        assert_eq!(games[0].name, TUNED);
        assert_eq!(games[1].name, HELD_OUT);
        for g in games {
            assert!(
                !g.holes.is_empty()
                    && !g.rom.is_empty()
                    && !g.map.is_empty()
                    && !g.decomp.is_empty()
            );
        }
    }
}
