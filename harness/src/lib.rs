//! gbaa's factory on wfactory 2: what a unit's payload says, the checks it
//! makes of it, and the pieces of the session tools that read the repo.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub mod commands;
mod generated;
pub mod lookup;
pub mod memory;
pub mod mods;

use serde::{Deserialize, Deserializer, Serialize};
use wf::{Check, MustRunTests, Run, RunCheck, SignedDuration};

pub const GIB: u64 = 1 << 30;

/// The heading in an issue's body whose TOML block is its [`Rule`].
pub const GATE_HEADING: &str = "## Gate";

/// The [`Rule`] an issue's body gives under [`GATE_HEADING`], in the first
/// ```toml block after it: `crates`, `routes` and an optional `[pret_gate]`.
pub fn rule_in_issue(body: &str) -> Result<Rule, String> {
    let mut lines = body.lines().skip_while(|line| line.trim() != GATE_HEADING);
    if lines.next().is_none() {
        return Err(format!(
            "the issue has no `{GATE_HEADING}` section saying what the gate runs"
        ));
    }
    let mut lines = lines.skip_while(|line| line.trim() != "```toml");
    if lines.next().is_none() {
        return Err(format!(
            "the issue's `{GATE_HEADING}` section has no ```toml block"
        ));
    }
    let block: Vec<&str> = lines.take_while(|line| line.trim() != "```").collect();
    toml::from_str(&block.join("\n"))
        .map_err(|error| format!("the issue's `{GATE_HEADING}` block: {error}"))
}

/// A unit's payload: which crates it changes, what the pret-score gate
/// asks of Emerald, and which games' native routes must keep passing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// The crates whose fmt, clippy and tests the gate runs.
    pub crates: Vec<String>,
    /// `gbaa pret-gate`'s demand on Emerald, or none for a unit that
    /// changes nothing pret-score reads.
    pub pret_gate: Option<PretGate>,
    /// The games whose native route (`gbaa native-route`) the gate runs.
    #[serde(deserialize_with = "routes")]
    pub routes: Vec<Game>,
}

/// A unit's routes. Metroid's lift doesn't run yet, so none can ask for its
/// route.
fn routes<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<Game>, D::Error> {
    let routes = Vec::<Game>::deserialize(from)?;
    if routes.contains(&Game::Metroid) {
        return Err(serde::de::Error::custom(
            "routes: metroid has no native route until its lift runs. Write \"kirby-nightmare\" in its place",
        ));
    }
    Ok(routes)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PretGate {
    pub need: Need,
    /// The leftover kinds measured (pret-gate's `--kind`); empty: all.
    #[serde(default)]
    pub kinds: Vec<String>,
    /// The other kinds that may rise past pret-gate's margin, each with the
    /// reason (its `--accept`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub accept: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Need {
    /// Emerald's count must fall: a readability rule.
    Fall,
    /// Emerald's count must not rise: a tool or a fix beside the rules.
    Hold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Game {
    Metroid,
    #[serde(rename = "kirby-nightmare")]
    Kirby,
    Emerald,
}

impl Game {
    pub fn name(self) -> &'static str {
        match self {
            Game::Metroid => "metroid",
            Game::Kirby => "kirby-nightmare",
            Game::Emerald => "emerald",
        }
    }

    /// The ROM's file name in the ROM folder (crates/pret-score/games.toml).
    pub fn rom(self) -> &'static str {
        match self {
            Game::Metroid => "Metroid - Zero Mission (USA).gba",
            Game::Kirby => "Kirby - Nightmare in Dream Land.gba",
            Game::Emerald => "Pokemon - Emerald Version.gba",
        }
    }

    /// `GBAA_GEN_NEED_GB` for its lift's build: GB it needs free beyond the
    /// 3 GB `build-recompiled` keeps back. Emerald's crate build peaks at
    /// about 7.1 GB.
    fn gen_need_gib(self) -> u64 {
        match self {
            Game::Metroid | Game::Kirby => 4,
            Game::Emerald => 7,
        }
    }

    /// A small game's route: 6 minutes on quack. Emerald's: lift 22 minutes,
    /// play build 7, route 2, up to an hour behind a queue.
    fn route_minutes(self) -> i64 {
        match self {
            Game::Metroid | Game::Kirby => 20,
            Game::Emerald => 90,
        }
    }

    pub fn parse(text: &str) -> Result<Game, String> {
        match text {
            "metroid" => Ok(Game::Metroid),
            "kirby-nightmare" => Ok(Game::Kirby),
            "emerald" => Ok(Game::Emerald),
            other => Err(format!(
                "no game {other:?}: gbaa's factory knows emerald, kirby-nightmare and metroid"
            )),
        }
    }
}

pub fn check(name: &str, command: &[&str], minutes: i64, memory_gib: u64) -> RunCheck {
    RunCheck {
        name: name.to_owned(),
        command: command.iter().map(|word| (*word).to_owned()).collect(),
        time_limit: SignedDuration::from_mins(minutes),
        memory_max: Some(memory_gib * GIB),
        memory_needed: None,
        slots: Vec::new(),
        keyed: None,
        red_at_base: None,
        must_run_tests: MustRunTests::Never,
    }
}

/// A check that waits for `needed_gib` free and holds one of the machine's
/// `heavy` slots (`~/.config/wf/machine.toml` says how many).
fn heavy(name: &str, command: &[&str], minutes: i64, memory_gib: u64, needed_gib: u64) -> RunCheck {
    RunCheck {
        memory_needed: Some(needed_gib * GIB),
        slots: vec![String::from("heavy")],
        ..check(name, command, minutes, memory_gib)
    }
}

fn locked(cargo: &[&str], packages: &[String]) -> Vec<String> {
    let mut words: Vec<String> = ["scripts/build-lock", "cargo"]
        .iter()
        .chain(cargo)
        .map(|word| (*word).to_owned())
        .collect();
    for name in packages {
        words.push(String::from("-p"));
        words.push(name.clone());
    }
    words
}

pub fn crate_checks(crates: &[String]) -> Vec<RunCheck> {
    let mut clippy = locked(&["clippy", "-q", "--all-targets"], crates);
    clippy.extend(["--", "-D", "warnings"].map(String::from));
    vec![
        // Without the build lock, which keeps rustup from installing.
        check(
            "fmt",
            &["env", "RUSTUP_AUTO_INSTALL=0", "cargo", "fmt", "--check"],
            5,
            2,
        ),
        RunCheck {
            command: clippy,
            ..check("clippy", &[], 30, 8)
        },
        RunCheck {
            command: locked(&["test", "-q"], crates),
            must_run_tests: MustRunTests::Always,
            ..check("tests", &[], 30, 8)
        },
    ]
}

/// The repo is public and wf merges a first head without `gbaa check`, so
/// every unit looks for private strings itself, whatever its crates. Seconds.
pub fn leak_check() -> RunCheck {
    RunCheck {
        command: locked(&["test", "-q"], &[String::from("leak-check")]),
        must_run_tests: MustRunTests::Always,
        ..check("leak-check", &[], 10, 4)
    }
}

/// Compare HEAD to its base, reusing matching lifts and clean summaries.
pub fn pret_gate_check(gate: &PretGate) -> RunCheck {
    let mut command = vec!["gbaa", "pret-gate", "--need"];
    command.push(match gate.need {
        Need::Fall => "fall",
        Need::Hold => "hold",
    });
    for kind in &gate.kinds {
        command.push("--kind");
        command.push(kind);
    }
    let accepts: Vec<String> = gate
        .accept
        .iter()
        .map(|(kind, why)| format!("{kind}={why}"))
        .collect();
    for accept in &accepts {
        command.push("--accept");
        command.push(accept);
    }
    heavy("pret-gate", &command, 90, 8, 4)
}

pub fn route_check(game: Game) -> RunCheck {
    let need = game.gen_need_gib().to_string();
    heavy(
        &format!("{} route", game.name()),
        &["gbaa", "native-route", game.name(), &need],
        game.route_minutes(),
        8,
        game.gen_need_gib() + 3,
    )
}

/// `gbaa compare-lift`: the playthrough cases, on Emerald's lift and on the
/// ROM, all of RAM compared. It builds the lift twice more, with a host of its
/// own and with junk in its locals, so it needs what Emerald's route does.
pub fn compare_lift_check() -> RunCheck {
    heavy(
        "compare-lift",
        &["gbaa", "compare-lift"],
        Game::Emerald.route_minutes(),
        16,
        Game::Emerald.gen_need_gib() + 3,
    )
}

/// The crates that decide what a lift does when it runs, and what it is seen
/// to do.
const LIFTED_BY: [&str; 10] = [
    "analysis",
    "armv4t",
    "codegen",
    "console",
    "guest",
    "guest-macros",
    "lifter",
    "native-host",
    "native-record",
    "runtime",
];

/// When a unit's gate and landing play the cases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plays {
    Always,
    /// Only its work tree can say ([`commands::cases_changed`]), and the
    /// factory looks before it asks for the check: a check waits for its slot
    /// and memory before its command can look at anything.
    IfCasesChanged,
    Never,
}

/// A change to what makes the lift always plays the cases, one to `play` if
/// it changed a case or the comparison.
pub fn plays(rule: &Rule) -> Plays {
    let names = |some: &[&str]| rule.crates.iter().any(|name| some.contains(&name.as_str()));
    if names(&LIFTED_BY) {
        Plays::Always
    } else if names(&["play"]) {
        Plays::IfCasesChanged
    } else {
        Plays::Never
    }
}

fn playthroughs(rule: &Rule, cases_changed: bool) -> Option<RunCheck> {
    match plays(rule) {
        Plays::IfCasesChanged if !cases_changed => Some(cases_unchanged_check()),
        Plays::Always | Plays::IfCasesChanged => Some(compare_lift_check()),
        Plays::Never => None,
    }
}

/// `gbaa cases-unchanged`: stands in for the playthrough cases when they are
/// left out, with no slot to wait for. wf can merge what others pushed to the
/// pull request's branch after the factory looked, and gates that head with
/// the checks chosen before. This looks at the head itself. Where it fails, wf
/// has the repair's checks chosen anew, on the merged tree.
pub fn cases_unchanged_check() -> RunCheck {
    check("cases-unchanged", &["gbaa", "cases-unchanged"], 5, 2)
}

/// The checks a session may run and the gate runs, cheap ones first:
/// Kirby before the pret gate, then the playthrough cases, and Emerald's
/// route last. `cases_changed` counts only for [`Plays::IfCasesChanged`]; a
/// session, which may yet change a case, is given the checks with it true.
pub fn unit_checks(rule: &Rule, cases_changed: bool) -> Vec<RunCheck> {
    let mut checks = crate_checks(&rule.crates);
    checks.push(leak_check());
    if rule.routes.contains(&Game::Kirby) {
        checks.push(route_check(Game::Kirby));
    }
    if let Some(gate) = &rule.pret_gate {
        checks.push(pret_gate_check(gate));
    }
    checks.extend(playthroughs(rule, cases_changed));
    if rule.routes.contains(&Game::Emerald) {
        checks.push(route_check(Game::Emerald));
    }
    checks
}

/// The checks of a repair pushed after the pull request has opened: `gbaa
/// check`, then pret-gate and the playthrough cases again. wf doesn't run
/// them on the first head, so [`unit_checks`] must hold what every change
/// has to pass.
pub fn landing_checks(rule: &Rule, cases_changed: bool) -> Vec<Check> {
    let mut landing = vec![Check::Run(gbaa_check())];
    if let Some(gate) = &rule.pret_gate {
        landing.push(Check::Run(pret_gate_check(gate)));
    }
    landing.extend(playthroughs(rule, cases_changed).map(Check::Run));
    landing
}

/// `gbaa check`, the merge gate: about 15 minutes, its native check's
/// builds peaking near 7 GB.
pub fn gbaa_check() -> RunCheck {
    heavy("check", &["gbaa", "check"], 45, 14, 7)
}

/// A lift a session starts and works on beside: `gbaa lift` into
/// out/lift-<game>, which `gbaa pret-score` then reads in seconds.
pub fn lift_job(game: Game, roms: &Path) -> Run {
    let rom = roms.join(game.rom());
    Run {
        name: format!("lift {}", game.name()),
        command: vec![
            String::from("gbaa"),
            String::from("lift"),
            rom.to_string_lossy().into_owned(),
            format!("out/lift-{}", game.name()),
            String::from("--name"),
            game.name().to_owned(),
        ],
        time_limit: SignedDuration::from_mins(game.route_minutes()),
        memory_max: Some(16 * GIB),
        memory_needed: Some((game.gen_need_gib() + 3) * GIB),
        slots: vec![String::from("heavy")],
    }
}

/// What a unit's session may start: both lifts and the playthrough cases,
/// whatever its gate runs.
pub fn session_jobs(roms: &Path) -> Vec<Run> {
    let mut jobs = vec![lift_job(Game::Emerald, roms), lift_job(Game::Metroid, roms)];
    jobs.push(as_job(compare_lift_check()));
    jobs
}

/// Score both games at the branch tip, reusing matching generated crates.
pub fn pret_score_ci() -> RunCheck {
    heavy("pret-score", &["gbaa", "pret-score-ci"], 60, 8, 4)
}

/// The heavy commands a session june started may run as jobs, so they
/// wait for the machine's memory and `heavy` slot beside the lanes' instead
/// of taking it from them: the two lifts, the playthrough cases, the merge
/// gate, both native routes, the pret-score gate on Emerald holding, and
/// the pret-score measure.
pub fn operator_jobs(roms: &Path) -> Vec<Run> {
    let mut jobs = session_jobs(roms);
    let hold = PretGate {
        need: Need::Hold,
        kinds: Vec::new(),
        accept: BTreeMap::new(),
    };
    jobs.extend(
        [
            gbaa_check(),
            route_check(Game::Kirby),
            route_check(Game::Emerald),
            pret_gate_check(&hold),
            pret_score_ci(),
        ]
        .into_iter()
        .map(as_job),
    );
    jobs
}

/// A check run as a job: the same command and limits, with no verdict.
fn as_job(check: RunCheck) -> Run {
    Run {
        name: check.name,
        command: check.command,
        time_limit: check.time_limit,
        memory_max: check.memory_max,
        memory_needed: check.memory_needed,
        slots: check.slots,
    }
}

pub fn roms_dir() -> PathBuf {
    std::env::var_os("GBAA_ROMS")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join("ROMs/gba")))
        .unwrap_or_else(|| PathBuf::from("ROMs/gba"))
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("GBAA_DATA")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".local/share/gbaa")))
        .unwrap_or_else(|| PathBuf::from(".local/share/gbaa"))
}

/// One function's definition from C sources: a line at column 0 that names
/// it before its `(` and is not a declaration, to the `}` at column 0.
pub fn c_function(sources: &[(String, String)], name: &str) -> Option<String> {
    let starts = |line: &str| {
        !line.starts_with([' ', '\t', '#', '/', '*'])
            && !line.trim_end().ends_with(';')
            && line.split('(').next().is_some_and(|before| {
                before
                    .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .any(|word| word == name)
            })
    };
    sources
        .iter()
        .find_map(|(file, text)| block_from(text, starts, file))
}

fn block_from(text: &str, starts: impl Fn(&str) -> bool, file: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let first = lines.iter().position(|line| starts(line))?;
    let last = lines[first..]
        .iter()
        .position(|line| *line == "}")
        .map(|n| first + n)?;
    Some(format!(
        "{file}:{}\n{}\n",
        first + 1,
        lines[first..=last].join("\n")
    ))
}

/// Every file under `dir` with this extension, path and text, sorted by
/// path.
pub fn read_sources(dir: &Path, extension: &str) -> Result<Vec<(String, String)>, String> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(here) = stack.pop() {
        let entries = std::fs::read_dir(&here)
            .map_err(|error| format!("cannot read {}: {error}", here.display()))?;
        for entry in entries {
            let path = entry
                .map_err(|error| format!("cannot read {}: {error}", here.display()))?
                .path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == extension) {
                let text = std::fs::read_to_string(&path)
                    .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
                found.push((path.to_string_lossy().into_owned(), text));
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Metroid is held out of the readable work: its functions are scored,
/// never read while a rule is designed (decision of 2026-11-28).
pub fn refuse_held_out(lift: &str) -> Result<(), String> {
    if lift.to_lowercase().contains("metroid") {
        return Err(String::from(
            "Metroid is held out: its lift is scored by pret-score, never read while designing a rule (docs/factory.md, Goal). Read Emerald's functions instead.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(checks: &[RunCheck]) -> Vec<&str> {
        checks.iter().map(|check| check.name.as_str()).collect()
    }

    fn rule() -> Rule {
        Rule {
            crates: vec![String::from("codegen")],
            pret_gate: Some(PretGate {
                need: Need::Fall,
                kinds: vec![String::from("sp_arith")],
                accept: BTreeMap::new(),
            }),
            routes: vec![Game::Emerald, Game::Kirby],
        }
    }

    #[test]
    fn lift_jobs_use_the_route_name_for_the_crate_and_its_private_inputs() {
        for game in [Game::Emerald, Game::Metroid] {
            let job = lift_job(game, Path::new("/roms"));
            let args = &job.command;
            assert_eq!(args[3], format!("out/lift-{}", game.name()));
            let flags: Vec<_> = args[4..].iter().map(std::ffi::OsString::from).collect();
            assert_eq!(
                commands::lift_name(Path::new(&args[2]), &flags),
                game.name()
            );
        }
    }

    #[test]
    fn operator_jobs_are_the_heavy_commands_by_their_lane_names() {
        let jobs = operator_jobs(Path::new("/roms"));
        let names: Vec<&str> = jobs.iter().map(|job| job.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "lift emerald",
                "lift metroid",
                "compare-lift",
                "check",
                "kirby-nightmare route",
                "emerald route",
                "pret-gate",
                "pret-score",
            ]
        );
        assert!(jobs.iter().all(|job| job.slots == ["heavy"]));
    }

    #[test]
    fn a_rule_runs_cheap_checks_first_and_emeralds_route_last() {
        let checks = unit_checks(&rule(), false);
        assert_eq!(
            names(&checks),
            [
                "fmt",
                "clippy",
                "tests",
                "leak-check",
                "kirby-nightmare route",
                "pret-gate",
                "compare-lift",
                "emerald route"
            ]
        );
        assert_eq!(
            checks[5].command,
            ["gbaa", "pret-gate", "--need", "fall", "--kind", "sp_arith"]
        );
        assert_eq!(checks[7].command, ["gbaa", "native-route", "emerald", "7"]);
        assert_eq!(checks[7].memory_needed, Some(10 * GIB));
        assert_eq!(checks[7].slots, ["heavy"]);
    }

    #[test]
    fn a_tool_outside_codegen_runs_no_route() {
        let tool = Rule {
            crates: vec![String::from("pret-score")],
            pret_gate: Some(PretGate {
                need: Need::Hold,
                kinds: Vec::new(),
                accept: BTreeMap::new(),
            }),
            routes: Vec::new(),
        };
        let checks = unit_checks(&tool, true);
        assert_eq!(
            names(&checks),
            ["fmt", "clippy", "tests", "leak-check", "pret-gate"]
        );
        assert_eq!(
            checks[1].command,
            [
                "scripts/build-lock",
                "cargo",
                "clippy",
                "-q",
                "--all-targets",
                "-p",
                "pret-score",
                "--",
                "-D",
                "warnings"
            ]
        );
        assert_eq!(landing_checks(&tool, true).len(), 2);
    }

    #[test]
    fn the_cases_are_played_by_units_that_can_break_them() {
        let played = |crates: &[&str], cases_changed: bool| {
            let rule = Rule {
                crates: crates.iter().map(|name| (*name).to_owned()).collect(),
                pret_gate: None,
                routes: Vec::new(),
            };
            let of = |checks: Vec<RunCheck>| {
                let looks = checks.contains(&cases_unchanged_check());
                let only_looks = !cases_changed && crates == ["play"];
                assert_eq!(looks, only_looks);
                let mut found = checks.into_iter().filter(|c| c.name == "compare-lift");
                found.next().map(|check| {
                    assert_eq!(check.slots, ["heavy"]);
                    check.command.join(" ")
                })
            };
            let gate = of(unit_checks(&rule, cases_changed));
            let landing =
                landing_checks(&rule, cases_changed)
                    .into_iter()
                    .filter_map(|c| match c {
                        Check::Run(run) => Some(run),
                        Check::MayChange(_) => None,
                    });
            assert_eq!(gate, of(landing.collect()));
            gate
        };
        let always = Some(String::from("gbaa compare-lift"));
        for name in LIFTED_BY {
            assert_eq!(played(&[name], false), always);
        }
        assert_eq!(played(&["play", "codegen"], false), always);
        assert_eq!(played(&["play"], true), always);
        assert_eq!(played(&["play"], false), None);
        assert_eq!(played(&["pret-score", "interp"], true), None);
    }

    #[test]
    fn the_payload_reads_as_json_and_refuses_a_field_it_does_not_know() {
        let read: Rule = serde_json::from_value(serde_json::json!({
            "crates": ["codegen"],
            "pret_gate": {"need": "fall", "kinds": ["sp_arith"]},
            "routes": ["emerald", "kirby-nightmare"]
        }))
        .unwrap();
        assert_eq!(read, rule());
        assert!(
            serde_json::from_value::<Rule>(serde_json::json!({
                "crates": [], "pret_gate": null, "routes": [], "unit": "readable/x"
            }))
            .is_err()
        );
    }

    #[test]
    fn a_c_definition_is_found_and_its_declaration_skipped() {
        let c = vec![(
            String::from("src/sprite.c"),
            String::from(
                "void AnimateSprites(void);\nstatic void AnimateSpritesX(void)\n{\n}\nvoid AnimateSprites(void)\n{\n    u8 i;\n}\n",
            ),
        )];
        assert_eq!(
            c_function(&c, "AnimateSprites").unwrap(),
            "src/sprite.c:5\nvoid AnimateSprites(void)\n{\n    u8 i;\n}\n"
        );
    }

    #[test]
    fn metroids_lift_is_refused_by_name() {
        assert!(refuse_held_out("out/lift-metroid").is_err());
        assert!(refuse_held_out("out/lift-emerald-b").is_ok());
    }

    #[test]
    fn an_issues_gate_block_is_its_rule() {
        let body = "Make loops read as for.\n\n## Gate\n\nWhat the gate runs:\n\n```toml\ncrates = [\"codegen\"]\nroutes = [\"kirby-nightmare\", \"emerald\"]\n\n[pret_gate]\nneed = \"fall\"\nkinds = [\"loops\"]\n```\n\nMore words.\n";
        assert_eq!(
            rule_in_issue(body).unwrap(),
            Rule {
                crates: vec![String::from("codegen")],
                pret_gate: Some(PretGate {
                    need: Need::Fall,
                    kinds: vec![String::from("loops")],
                    accept: BTreeMap::new(),
                }),
                routes: vec![Game::Kirby, Game::Emerald],
            }
        );
        let gone = rule_in_issue(&body.replace("kirby-nightmare", "metroid")).unwrap_err();
        assert!(gone.contains("Write \"kirby-nightmare\""), "{gone}");
        let tool = "## Gate\n```toml\ncrates = [\"armv4t\"]\nroutes = []\n```\n";
        assert_eq!(rule_in_issue(tool).unwrap().pret_gate, None);
    }

    #[test]
    fn a_rise_the_card_accepts_reaches_pret_gate_with_its_reason() {
        let body = "## Gate\n```toml\ncrates = []\nroutes = []\n\n[pret_gate]\nneed = \"fall\"\nkinds = [\"loops\"]\n\n[pret_gate.accept]\ncasts = \"C casts here too\"\n```\n";
        let gate = rule_in_issue(body).unwrap().pret_gate.unwrap();
        assert_eq!(
            pret_gate_check(&gate).command[4..],
            ["--kind", "loops", "--accept", "casts=C casts here too"]
        );
    }

    #[test]
    fn an_issue_without_a_usable_gate_says_why() {
        assert!(
            rule_in_issue("no gate here")
                .unwrap_err()
                .contains("no `## Gate`")
        );
        assert!(
            rule_in_issue("## Gate\ncodegen")
                .unwrap_err()
                .contains("no ```toml")
        );
        assert!(
            rule_in_issue("## Gate\n```toml\ncrates = [\"codegen\"]\nroute = []\n```").is_err()
        );
    }
}
