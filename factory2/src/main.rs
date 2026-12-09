use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use wf::{
    Ask, Check, ClaudeCode, Cx, Factory, Findings, Outcome, PermissionMode, PrepareTree,
    PreviousAttempt, PreviousRefusal, Refusal, RunCheck, Said, SessionTool, SignedDuration, Stop,
    Task, ToolScope, Value, Verdict, json,
};

const RULES: &str = include_str!("rules.md");
const GIB: u64 = 1 << 30;
const DEFAULT_MODEL: &str = "opus";
const LINKED_FROM_CHECKOUT: [&str; 2] = ["mods", "docs/machines.private.md"];
const ROUNDS: usize = 3;
/// The recipes a unit session runs or looks up (the first batch's logs, and
/// the commands the cards and rules.md name), out of `just --list`'s 190:
/// the rest are other groups' (assets, audio, deck, mods, fleet and the old
/// tracker's writes), there for a session that runs `just --list` itself.
const RECIPES: [&str; 20] = [
    "show",
    "decisions",
    "find",
    "check",
    "lift",
    "lift-check",
    "lift-metrics",
    "lift-find",
    "first-stop",
    "build-recompiled",
    "recompile",
    "unit",
    "native-check",
    "holes",
    "dis",
    "pret-score",
    "pret-score-ci",
    "pret-gate",
    "native-route",
    "capped",
];

fn main() -> ExitCode {
    let model = std::env::var("GBAA_FACTORY_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_owned());
    Factory::new("gbaa")
        .program("rule", rule)
        .program("tooling", tooling)
        .worker(
            ClaudeCode::new(&model)
                .permission_mode(PermissionMode::Auto)
                .settings("factory/auto-mode.json"),
        )
        .env("CARGO_BUILD_JOBS", "6")
        .prepare(link_in)
        .tool(SessionTool {
            name: String::from("unit"),
            description: String::from(
                "Show one of gbaa's units by its id, such as readable/c-params: its card, notes, needs and the decisions that apply",
            ),
            input_schema: json!({
                "type": "object",
                "properties": { "id": { "type": "string", "description": "The unit's id, group/slug" } },
                "required": ["id"],
                "additionalProperties": false
            }),
            call: show_unit,
        })
        .tool(SessionTool {
            name: String::from("decisions"),
            description: String::from(
                "Find the owner's and agents' decisions in gbaa's tracker by words, each with its reason",
            ),
            input_schema: json!({
                "type": "object",
                "properties": { "words": { "type": "string", "description": "Words to look for" } },
                "required": ["words"],
                "additionalProperties": false
            }),
            call: find_decisions,
        })
        .main()
}

fn link_in(tree: &PrepareTree<'_>) -> Result<(), String> {
    for path in LINKED_FROM_CHECKOUT {
        let from = tree.checkout.join(path);
        if from.exists() {
            symlink(&from, &tree.tree.join(path))?;
        }
    }
    let target = tree.kept.join("target");
    std::fs::create_dir_all(&target)
        .map_err(|error| format!("cannot create {}: {error}", target.display()))?;
    symlink(&target, &tree.tree.join("target"))
}

fn symlink(from: &Path, to: &Path) -> Result<(), String> {
    if to.symlink_metadata().is_ok() {
        if std::fs::read_link(to).is_ok_and(|already| already == from) {
            return Ok(());
        }
        return Err(format!(
            "{} is already there and is not a link to {}",
            to.display(),
            from.display()
        ));
    }
    std::os::unix::fs::symlink(from, to).map_err(|error| {
        format!(
            "cannot link {} to {}: {error}",
            to.display(),
            from.display()
        )
    })
}

fn checkout_of(tree: &Path) -> Result<PathBuf, String> {
    let common = run_in(
        tree,
        &[
            "git",
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
        ],
    )?;
    Path::new(common.trim())
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| format!("{} has no checkout above its git folder", tree.display()))
}

fn run_in(dir: &Path, command: &[&str]) -> Result<String, String> {
    let Some((program, args)) = command.split_first() else {
        return Err(String::from("no command"));
    };
    let output = Command::new(program)
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|error| format!("{}: {error}", command.join(" ")))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "{} in {}: {}",
            command.join(" "),
            dir.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn show_unit(scope: &ToolScope<'_>, arguments: &Value) -> Result<String, String> {
    let id = arguments["id"]
        .as_str()
        .ok_or("unit takes id, a unit's id such as readable/c-params")?;
    run_in(&checkout_of(scope.workspace)?, &["just", "show", id])
}

fn find_decisions(scope: &ToolScope<'_>, arguments: &Value) -> Result<String, String> {
    let words = arguments["words"]
        .as_str()
        .ok_or("decisions takes words, the words to look for")?;
    let mut command = vec!["just", "decisions"];
    command.extend(words.split_whitespace());
    run_in(&checkout_of(scope.workspace)?, &command)
}

/// What a kind of task is checked with when its body doesn't say.
struct Kind {
    /// The files it may change.
    may_change: &'static [&'static str],
    /// `just pret-gate`'s arguments.
    pret_gate: &'static [&'static str],
    /// The games whose native route it must keep (`just native-route`).
    routes: &'static [&'static str],
}

/// A readability rule: Emerald's leftovers fall, and both games' lifts
/// build and route (every readable card's "Done when").
const RULE: Kind = Kind {
    may_change: &[
        "crates/**",
        "docs/**",
        "memory/**",
        "justfile",
        "units/**",
        "c/**",
        "agb/**",
    ],
    pret_gate: &[],
    routes: &["metroid", "emerald"],
};

/// A tool: what it measures is its own, so Emerald's leftovers must only
/// not rise, and no route by default.
const TOOLING: Kind = Kind {
    may_change: &[
        "crates/**",
        "docs/**",
        "memory/**",
        "justfile",
        "scripts/**",
    ],
    pret_gate: &["--need", "hold"],
    routes: &[],
};

/// A game's native route check (`just native-route GAME NEED`).
struct Route {
    game: &'static str,
    /// The lift build's `GBAA_GEN_NEED_GB`: GB it needs free beyond the
    /// 3 GB `build-recompiled` keeps back.
    gen_need_gib: u64,
    minutes: i64,
}

/// Metroid: lift, three builds and the route in 6 minutes on quack
/// (memory/metroid-native-route-run.md), its build within
/// `build-recompiled`'s default need. Emerald: `just lift` 22 minutes on
/// quack (memory/lift-cost-corpus.md), 34 plus a 7-minute play build and a
/// 2-minute route on sparkle (memory/metroid-native-route-run.md), up to an
/// hour with a queue (memory/emerald-native-route-run.md); its crate build
/// peaks at about 7.1 GB, so GBAA_GEN_NEED_GB=7 (task 2's third attempt).
const ROUTES: [Route; 2] = [
    Route {
        game: "metroid",
        gen_need_gib: 4,
        minutes: 20,
    },
    Route {
        game: "emerald",
        gen_need_gib: 7,
        minutes: 90,
    },
];

struct Unit {
    id: String,
    crates: Vec<String>,
    pret_gate: Option<Vec<String>>,
    routes: Vec<&'static Route>,
}

/// The unit a task's body names, `unit: <group>/<slug>`, and what its
/// other lines change from its kind's checks: `crates: a b` (default
/// codegen), `pret-gate: <its arguments>` or `pret-gate: none`, and
/// `routes: emerald metroid` or `routes: none`.
fn unit_of(body: &str, kind: &Kind) -> Result<Unit, String> {
    let field = |name: &str| {
        body.lines()
            .find_map(|line| line.strip_prefix(name).map(|rest| rest.trim().to_owned()))
    };
    let words = |text: String| -> Vec<String> {
        if text == "none" {
            Vec::new()
        } else {
            text.split_whitespace().map(String::from).collect()
        }
    };
    let id = field("unit:")
        .ok_or("the task's body names no unit: its first line is `unit: <group>/<slug>`")?;
    let crates = field("crates:")
        .map(|list| list.split_whitespace().map(String::from).collect())
        .unwrap_or_else(|| vec![String::from("codegen")]);
    let pret_gate = match field("pret-gate:") {
        Some(text) if text == "none" => None,
        Some(text) => Some(words(text)),
        None => Some(
            kind.pret_gate
                .iter()
                .map(|word| (*word).to_owned())
                .collect(),
        ),
    };
    let games = field("routes:")
        .map(words)
        .unwrap_or_else(|| kind.routes.iter().map(|game| (*game).to_owned()).collect());
    let mut routes = Vec::new();
    for game in games {
        let route = ROUTES
            .iter()
            .find(|route| route.game == game)
            .ok_or_else(|| {
                format!(
                    "routes: names {game}, which has no native route check (there are {})",
                    ROUTES.map(|route| route.game).join(", ")
                )
            })?;
        routes.push(route);
    }
    Ok(Unit {
        id,
        crates,
        pret_gate,
        routes,
    })
}

fn check(name: &str, command: &[&str], minutes: i64, memory_gib: u64) -> RunCheck {
    RunCheck {
        name: name.to_owned(),
        command: command.iter().map(|word| (*word).to_owned()).collect(),
        time_limit: SignedDuration::from_mins(minutes),
        memory_max: Some(memory_gib * GIB),
        memory_needed: None,
    }
}

/// A heavy check: started only when `needed_gib` is available beyond the
/// harness's reserve, and run as a factory job, so gbaa's `{{cap}}` makes
/// no scope of its own and the heavy tools count the job's cap as theirs
/// (crates/analysis/src/cap.rs): what they hold stays in the job's cap and
/// its peak. `build-recompiled` still builds in a scope of its own, sized
/// from what is free.
fn heavy(name: &str, command: &[&str], minutes: i64, memory_gib: u64, needed_gib: u64) -> RunCheck {
    let mut words = vec!["env", "FACTORY_CAPPED_IN=wf2"];
    words.extend(command);
    RunCheck {
        memory_needed: Some(needed_gib * GIB),
        ..check(name, &words, minutes, memory_gib)
    }
}

fn locked(cargo: &[&str]) -> Vec<String> {
    ["scripts/build-lock", "cargo"]
        .iter()
        .chain(cargo)
        .map(|word| (*word).to_owned())
        .collect()
}

fn crate_checks(crates: &[String]) -> Vec<RunCheck> {
    let mut packages = Vec::new();
    for name in crates {
        packages.push(String::from("-p"));
        packages.push(name.clone());
    }
    let with = |head: &[&str], tail: &[&str]| -> Vec<String> {
        let mut words: Vec<&str> = head.to_vec();
        words.extend(packages.iter().map(String::as_str));
        words.extend(tail);
        locked(&words)
    };
    vec![
        check("fmt", &["cargo", "fmt", "--check"], 5, 2),
        RunCheck {
            command: with(
                &["clippy", "-q", "--all-targets"],
                &["--", "-D", "warnings"],
            ),
            ..check("clippy", &[], 30, 8)
        },
        RunCheck {
            command: with(&["test", "-q"], &[]),
            ..check("tests", &[], 30, 8)
        },
    ]
}

/// `just pret-gate`: both games lifted afresh at HEAD (about 30 minutes),
/// the base from its cache by commit or measured too (60), or longer while
/// another lane measures that base under its lock. The lift's peak is
/// Emerald's 3.0 GB with Metroid's beside it (memory/lift-cost-corpus.md);
/// the cap is the clippy and tests checks', since it builds pret-score and
/// codegen first.
fn pret_gate_check(arguments: &[String]) -> RunCheck {
    let mut command = vec!["just", "pret-gate"];
    command.extend(arguments.iter().map(String::as_str));
    heavy("pret-gate", &command, 90, 8, 4)
}

/// `just native-route GAME NEED`: the lift's build is the heavy part, in
/// its own scope, and refuses to start below NEED + 3 GB free, which the
/// harness's 3 GB reserve matches. In the job itself: the lift (Emerald's
/// 3.0 GB), gbaa-recompile and route-check, whose recipes cap them at 8 GB;
/// both games' routes in one job peaked at 4.3 GB
/// (memory/metroid-native-route-run.md).
fn route_check(route: &Route) -> RunCheck {
    let need = route.gen_need_gib.to_string();
    heavy(
        &format!("{} route", route.game),
        &["just", "native-route", route.game, &need],
        route.minutes,
        8,
        route.gen_need_gib,
    )
}

/// The checks a session may run, in the gate's order: cheap ones first,
/// Metroid's 6-minute route before the 30-minute pret-gate, Emerald's route
/// last.
fn unit_checks(unit: &Unit) -> Vec<RunCheck> {
    let mut checks = crate_checks(&unit.crates);
    let (emerald, others): (Vec<&Route>, Vec<&Route>) = unit
        .routes
        .iter()
        .partition(|route| route.game == "emerald");
    checks.extend(others.into_iter().map(route_check));
    if let Some(arguments) = &unit.pret_gate {
        checks.push(pret_gate_check(arguments));
    }
    checks.extend(emerald.into_iter().map(route_check));
    checks
}

/// The lander's checks on the rebased commit: `just check`, then pret-gate
/// again, so the numbers are the rebased commit's. When the rebase left the
/// commit as it was, the harness reuses the gate's pass of the same check
/// on it, and pret-gate's own cache has that commit and its base anyway.
/// `just check`'s generated builds refuse below 7 GB free
/// (`build-recompiled`'s default need).
fn landing_checks(unit: &Unit) -> Vec<Check> {
    let mut landing = vec![Check::Run(RunCheck {
        command: vec![String::from("just"), String::from("check")],
        memory_needed: Some(4 * GIB),
        ..check("just check", &[], 45, 14)
    })];
    if let Some(arguments) = &unit.pret_gate {
        landing.push(Check::Run(pret_gate_check(arguments)));
    }
    landing
}

fn rule(cx: &mut Cx<'_>, task: &Task) -> Result<Outcome, Stop> {
    work(cx, task, &RULE)
}

fn tooling(cx: &mut Cx<'_>, task: &Task) -> Result<Outcome, Stop> {
    work(cx, task, &TOOLING)
}

fn work(cx: &mut Cx<'_>, task: &Task, kind: &Kind) -> Result<Outcome, Stop> {
    let unit = unit_of(&task.body, kind).map_err(|why| Stop::GatherFailed {
        name: String::from("card.md"),
        why,
    })?;
    let may_run = unit_checks(&unit);
    let mut gate = vec![Check::may_change(kind.may_change.iter().copied())?];
    gate.extend(may_run.iter().cloned().map(Check::Run));
    let landing = landing_checks(&unit);
    let workspace = cx.workspace()?;
    let card = cx.gather(&workspace, "card.md", |workspace| {
        let checkout = checkout_of(&workspace.path)?;
        let shown = run_in(&checkout, &["just", "show", &unit.id])?;
        Ok::<_, String>(format!("# The unit\n\n```\n{shown}```\n"))
    })?;
    let rules = cx.gather(&workspace, "factory.md", |workspace| {
        let recipes = run_in(&workspace.path, &["just", "--list"])?;
        let games = std::fs::read_to_string(workspace.path.join(GAMES))
            .map_err(|error| format!("{GAMES}: {error}"))?;
        Ok::<_, String>(format!(
            "{RULES}\n# The games pret-score scores ({GAMES})\n\n```\n{}```\n\n# The recipes a unit uses (of `just --list`)\n\n```\n{}```\n",
            games_table(&games),
            unit_recipes(&recipes)
        ))
    })?;
    let read_first = vec![card, rules];
    let mut feedback = match cx.previous_refusal()? {
        Some(previous) => refused(&previous),
        None => match cx.previous_attempt()? {
            Some(previous) => left_before(&previous),
            None => String::new(),
        },
    };
    for _ in 0..ROUNDS {
        let ask = Ask {
            prompt: format!(
                "Work gbaa's unit {} ({}). Its card is in card.md and how to work it in factory.md: read them first. The gate checks it with: {}.{feedback}",
                task.title,
                unit.id,
                may_run
                    .iter()
                    .map(|check| check.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            time_limit: SignedDuration::from_mins(150),
            memory_max: Some(16 * GIB),
            memory_needed: None,
            may_run: may_run.clone(),
            read_first: read_first.clone(),
        };
        let candidate = match cx.session(&workspace, &ask)? {
            Said::Done { candidate, .. } => candidate,
            Said::Cant { why } => return Ok(Outcome::Cant { why }),
            Said::Needs { question } => return Ok(Outcome::Needs { question }),
            Said::HandsBack { why } => return Ok(Outcome::HandedBack { why }),
            Said::Silent => {
                return Ok(Outcome::HandedBack {
                    why: String::from("the session ended without submitting"),
                });
            }
            Said::Lost { how } => return Ok(Outcome::HandedBack { why: how }),
        };
        match cx.check(&workspace, &candidate, &gate)? {
            Verdict::Pass(checked) => {
                return Ok(Outcome::HandedOff(
                    cx.hand_off(&workspace, checked, &landing)?,
                ));
            }
            Verdict::Fail(findings) => feedback = failed(&findings),
            Verdict::NoVerdict { check, why } => {
                return Ok(Outcome::HandedBack {
                    why: format!("{check} gave no verdict: {why}"),
                });
            }
        }
    }
    Ok(Outcome::Needs {
        question: format!("{ROUNDS} rounds did not pass the gate"),
    })
}

const GAMES: &str = "crates/pret-score/games.toml";

/// games.toml's games, a line each with what sessions went to it for: the
/// ROM's file name, the lift's folder, the holes and names files.
fn games_table(toml: &str) -> String {
    let mut table = String::new();
    let mut game: Vec<(String, String)> = Vec::new();
    let mut flush = |game: &mut Vec<(String, String)>| {
        let field = |key: &str| {
            game.iter()
                .find(|(name, _)| name == key)
                .map_or("", |(_, value)| value.as_str())
                .to_owned()
        };
        if !game.is_empty() {
            table.push_str(&format!(
                "{}: rom \"{}\" (in ~/ROMs/gba), lift {}, holes {}, names $GBAA_DATA/{}\n",
                field("name"),
                field("rom"),
                field("lift"),
                field("holes"),
                field("map")
            ));
        }
        game.clear();
    };
    for line in toml.lines() {
        if line.trim() == "[[game]]" {
            flush(&mut game);
        } else if let Some((key, value)) = line.split_once('=')
            && !line.trim_start().starts_with('#')
        {
            let value = value.trim().trim_matches('"');
            game.push((key.trim().to_owned(), value.to_owned()));
        }
    }
    flush(&mut game);
    table
}

/// `just --list`'s lines for [`RECIPES`] only.
fn unit_recipes(list: &str) -> String {
    list.lines()
        .filter(|line| {
            line.split_whitespace()
                .next()
                .is_some_and(|name| RECIPES.contains(&name))
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

/// How the last attempt ended and where its work is, for a task with no
/// refused candidate (that one's refusal says it).
fn left_before(previous: &PreviousAttempt) -> String {
    let ended = match previous.said {
        "done" => "submitted done",
        "hands_back" => "handed the task back",
        "needs" => "asked the owner",
        "cant" => "said it can't be done",
        "silent" => "ended without submitting",
        "lost" => "was lost",
        other => other,
    };
    let mut feedback = format!(
        "\n\nThis is not the first attempt: attempt {} {ended}",
        previous.attempt
    );
    if previous.text.trim().is_empty() {
        feedback.push('.');
    } else {
        feedback.push_str(&format!(", saying:\n\n{}\n", quoted(previous.text.trim())));
    }
    let kept = previous.kept.as_deref().map_or_else(String::new, |commit| {
        format!(
            " (its work was kept as {})",
            &commit[..commit.len().min(12)]
        )
    });
    feedback.push_str(&format!(
        "\nThis branch holds what earlier attempts' work was kept{kept}: `git log origin/main..HEAD` lists it (nothing listed: none was) and `git diff origin/main...HEAD` shows it. Start from it: check what the text above says against the code, and measure again, since numbers from before don't count."
    ));
    feedback
}

fn quoted(text: &str) -> String {
    text.lines()
        .map(|line| {
            if line.is_empty() {
                String::from(">\n")
            } else {
                format!("> {line}\n")
            }
        })
        .collect()
}

fn refused(previous: &PreviousRefusal) -> String {
    let mut feedback = format!(
        "\n\nThe last try passed the gate but not the landing ({} refused): {}.",
        previous.refusals,
        previous.refusal.describe()
    );
    match &previous.refusal {
        Refusal::Conflict { .. } => feedback.push_str(
            "\nThe work tree holds that try. Rebase it onto origin/main (`git fetch && git rebase origin/main`), settle the conflicts, and measure again.",
        ),
        Refusal::Failed(findings) => {
            feedback.push_str(&format!("\n{}", findings.output_tail));
        }
        _ => {}
    }
    feedback
}

fn failed(findings: &Findings) -> String {
    format!(
        "\n\nYour last submit did not pass the gate: the check {} failed ({}):\n{}\nThe work tree still holds your work: fix it and submit again.",
        findings.check, findings.why, findings.output_tail
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_table_has_each_games_rom_and_lift() {
        let toml = "# a comment = no\n[[game]]\nname = \"emerald\"\nlift = \"out/lift-emerald\"\nmap = \"names/e.toml\"\nrom = \"E.gba\"\nholes = \"mods/emerald/holes.toml\"\n\n[[game]]\nname = \"metroid\"\nrom = \"M.gba\"\n";
        assert_eq!(
            games_table(toml),
            "emerald: rom \"E.gba\" (in ~/ROMs/gba), lift out/lift-emerald, holes mods/emerald/holes.toml, names $GBAA_DATA/names/e.toml\n\
             metroid: rom \"M.gba\" (in ~/ROMs/gba), lift , holes , names $GBAA_DATA/\n"
        );
    }

    #[test]
    fn unit_recipes_keeps_only_the_listed_ones() {
        let list = "Available recipes:\n    lift rom out=\"\" *flags # Lifts\n    lift-mod-run x # no\n    # emerald-tas # no\n    pret-score *args # scores\n";
        assert_eq!(
            unit_recipes(list),
            "    lift rom out=\"\" *flags # Lifts\n    pret-score *args # scores\n"
        );
    }

    fn names(checks: &[RunCheck]) -> Vec<&str> {
        checks.iter().map(|check| check.name.as_str()).collect()
    }

    #[test]
    fn a_rule_falls_over_every_kind_and_keeps_both_routes() {
        let unit = unit_of("unit: readable/x\n", &RULE).unwrap();
        assert_eq!(unit.crates, ["codegen"]);
        assert_eq!(unit.pret_gate, Some(Vec::new()));
        let checks = unit_checks(&unit);
        assert_eq!(
            names(&checks),
            [
                "fmt",
                "clippy",
                "tests",
                "metroid route",
                "pret-gate",
                "emerald route"
            ]
        );
        let emerald = &checks[5];
        assert_eq!(
            emerald.command,
            [
                "env",
                "FACTORY_CAPPED_IN=wf2",
                "just",
                "native-route",
                "emerald",
                "7"
            ]
        );
        assert_eq!(emerald.memory_needed, Some(7 * GIB));
        assert_eq!(checks[4].command[2..], ["just", "pret-gate"]);
    }

    #[test]
    fn a_tool_holds_emerald_and_routes_nothing() {
        let unit = unit_of("unit: tools/x\ncrates: pret-score\n", &TOOLING).unwrap();
        let checks = unit_checks(&unit);
        assert_eq!(names(&checks), ["fmt", "clippy", "tests", "pret-gate"]);
        assert_eq!(
            checks[3].command[2..],
            ["just", "pret-gate", "--need", "hold"]
        );
    }

    #[test]
    fn the_body_names_its_measure_and_routes() {
        let body =
            "unit: readable/x\npret-gate: --kind labels --kind compiler_shapes\nroutes: metroid\n";
        let checks = unit_checks(&unit_of(body, &RULE).unwrap());
        assert_eq!(
            names(&checks),
            ["fmt", "clippy", "tests", "metroid route", "pret-gate"]
        );
        assert_eq!(
            checks[4].command[2..],
            [
                "just",
                "pret-gate",
                "--kind",
                "labels",
                "--kind",
                "compiler_shapes"
            ]
        );
        let none = unit_of("unit: readable/x\npret-gate: none\nroutes: none\n", &RULE).unwrap();
        assert_eq!(names(&unit_checks(&none)), ["fmt", "clippy", "tests"]);
        assert_eq!(landing_checks(&none).len(), 1);
        assert!(unit_of("unit: readable/x\nroutes: kirby\n", &RULE).is_err());
        assert!(unit_of("crates: codegen\n", &RULE).is_err());
    }

    #[test]
    fn the_landing_runs_the_gates_pret_gate_as_it_is() {
        let unit = unit_of("unit: readable/x\npret-gate: --kind sp_arith\n", &RULE).unwrap();
        let gate = unit_checks(&unit);
        let at_gate = gate.iter().find(|check| check.name == "pret-gate").unwrap();
        let Some(Check::Run(at_landing)) = landing_checks(&unit).pop() else {
            panic!("no pret-gate at landing");
        };
        assert_eq!(
            (&at_landing.name, &at_landing.command),
            (&at_gate.name, &at_gate.command)
        );
    }

    #[test]
    fn the_next_attempt_hears_how_the_last_ended_and_where_its_work_is() {
        let previous = PreviousAttempt {
            attempt: 3,
            said: "hands_back",
            text: String::from("The code is written.\n\nEmerald's route is left."),
            kept: Some(String::from("0123456789abcdef0123")),
        };
        let told = left_before(&previous);
        assert!(told.contains("attempt 3 handed the task back, saying:\n\n> The code is written.\n>\n> Emerald's route is left.\n"));
        assert!(told.contains("kept as 0123456789ab"));
        assert!(told.contains("`git diff origin/main...HEAD`"));
        let silent = PreviousAttempt {
            said: "silent",
            text: String::new(),
            kept: None,
            ..previous
        };
        assert!(
            left_before(&silent).contains("attempt 3 ended without submitting.\nThis branch holds")
        );
    }
}
