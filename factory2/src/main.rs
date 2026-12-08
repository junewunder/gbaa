use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use wf::{
    Ask, Check, ClaudeCode, Cx, Factory, Findings, Outcome, PermissionMode, PrepareTree,
    PreviousRefusal, Refusal, RunCheck, Said, SessionTool, SignedDuration, Stop, Task, ToolScope,
    Value, Verdict, json,
};

const RULES: &str = include_str!("rules.md");
const GIB: u64 = 1 << 30;
const DEFAULT_MODEL: &str = "sonnet";
const LINKED_FROM_CHECKOUT: [&str; 2] = ["mods", "docs/machines.private.md"];
const ROUNDS: usize = 3;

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

struct Unit {
    id: String,
    crates: Vec<String>,
}

fn unit_of(task: &Task) -> Result<Unit, Stop> {
    let field = |name: &str| {
        task.body
            .lines()
            .find_map(|line| line.strip_prefix(name).map(|rest| rest.trim().to_owned()))
    };
    let id = field("unit:").ok_or_else(|| Stop::GatherFailed {
        name: String::from("card.md"),
        why: String::from(
            "the task's body names no unit: its first line is `unit: <group>/<slug>`",
        ),
    })?;
    let crates = field("crates:")
        .map(|list| list.split_whitespace().map(String::from).collect())
        .unwrap_or_else(|| vec![String::from("codegen")]);
    Ok(Unit { id, crates })
}

fn check(name: &str, command: &[&str], minutes: i64, memory_gib: u64) -> RunCheck {
    RunCheck {
        name: name.to_owned(),
        command: command.iter().map(|word| (*word).to_owned()).collect(),
        time_limit: SignedDuration::from_mins(minutes),
        memory_max: Some(memory_gib * GIB),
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

fn rule(cx: &mut Cx<'_>, task: &Task) -> Result<Outcome, Stop> {
    let may_change = [
        "crates/**",
        "docs/**",
        "memory/**",
        "justfile",
        "units/**",
        "c/**",
        "agb/**",
    ];
    work(cx, task, &may_change)
}

fn tooling(cx: &mut Cx<'_>, task: &Task) -> Result<Outcome, Stop> {
    let may_change = [
        "crates/**",
        "docs/**",
        "memory/**",
        "justfile",
        "scripts/**",
    ];
    work(cx, task, &may_change)
}

fn work(cx: &mut Cx<'_>, task: &Task, may_change: &[&str]) -> Result<Outcome, Stop> {
    let unit = unit_of(task)?;
    let may_run = crate_checks(&unit.crates);
    let mut gate = vec![Check::may_change(may_change.iter().copied())?];
    gate.extend(may_run.iter().cloned().map(Check::Run));
    let landing = [Check::Run(RunCheck {
        command: vec![String::from("just"), String::from("check")],
        ..check("just check", &[], 45, 14)
    })];
    let workspace = cx.workspace()?;
    let card = cx.gather(&workspace, "card.md", |workspace| {
        let checkout = checkout_of(&workspace.path)?;
        let shown = run_in(&checkout, &["just", "show", &unit.id])?;
        Ok::<_, String>(format!("# The unit\n\n```\n{shown}```\n"))
    })?;
    let rules = cx.gather(&workspace, "factory.md", |workspace| {
        let recipes = run_in(&workspace.path, &["just", "--list"])?;
        let mut text = format!("{RULES}\n# The recipes (`just --list`)\n\n```\n{recipes}```\n");
        for note in [
            "memory/MEMORY.md",
            "memory/emerald-native-route-run.md",
            "memory/metroid-native-route-run.md",
        ] {
            let content = std::fs::read_to_string(workspace.path.join(note))
                .map_err(|error| format!("{note}: {error}"))?;
            text.push_str(&format!("\n# {note}\n\n{content}\n"));
        }
        Ok::<_, String>(text)
    })?;
    let mut feedback = match cx.previous_refusal()? {
        Some(previous) => refused(&previous),
        None => String::new(),
    };
    for _ in 0..ROUNDS {
        let ask = Ask {
            prompt: format!(
                "Work gbaa's unit {} ({}). Its card is in card.md and how to work it in factory.md: read both first.{feedback}",
                task.title, unit.id
            ),
            time_limit: SignedDuration::from_mins(150),
            memory_max: Some(16 * GIB),
            may_run: may_run.clone(),
            read_first: vec![card.clone(), rules.clone()],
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
