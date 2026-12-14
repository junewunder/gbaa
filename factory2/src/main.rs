use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use gbaa_factory::{
    Game, Rule, c_function, data_dir, landing_checks, lift_job, lifted_function, pret_score_ci,
    read_sources, refuse_held_out, roms_dir, unit_checks,
};
use wf::{
    Ask, Check, ClaudeCode, Cx, Factory, Findings, Hand, Judged, NewUnit, Outcome, PermissionMode,
    PreviousAttempt, PreviousRefusal, Refusal, ReviewAsk, Reviewed, Said, SessionTool,
    SignedDuration, Stop, ToolFn, ToolScope, Unit, UnitState, Value, Verdict, json,
};

const RULES: &str = include_str!("rules.md");
const DEFAULT_MODEL: &str = "opus";
const LINKED_FROM_CHECKOUT: [&str; 2] = ["mods", "docs/machines.private.md"];
const ROUNDS: usize = 3;
const CHANGE: &str = "change";
const MEASURE: &str = "measure";
const GAMES: &str = "crates/pret-score/games.toml";

fn main() -> ExitCode {
    let model = std::env::var("GBAA_FACTORY_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_owned());
    Factory::new("gbaa")
        .program(CHANGE, change)
        .program(MEASURE, measure)
        .every(
            "nightly-pret-score",
            SignedDuration::from_hours(1),
            file_nightly_measure,
        )
        .worker(ClaudeCode::new(&model).permission_mode(PermissionMode::Auto))
        .env("CARGO_BUILD_JOBS", "6")
        .env("FACTORY_CAPPED_IN", "wf")
        .prepare(link_in)
        .ground_rules(RULES)
        .tool(SessionTool {
            name: String::from("lifted_function"),
            description: String::from(
                "Print one function from a lift (default out/lift-emerald) and, beside it, pret's C for the same function, by its name such as AnimateSprites",
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "The function's name, as pret's C and the lift both call it" },
                    "lift": { "type": "string", "description": "A lift's folder in this work tree, such as out/lift-emerald-b; default out/lift-emerald" }
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            call: ToolFn::OnUnit(show_lifted_function),
        })
        .tool(SessionTool {
            name: String::from("disassemble"),
            description: String::from(
                "Disassemble a game's ROM at an address (gbaa-dis): the game by name, so no ROM path is needed",
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "game": { "type": "string", "enum": ["emerald", "metroid"] },
                    "address": { "type": "string", "description": "A ROM address such as 0x08033d04" },
                    "length": { "type": "string", "description": "Bytes to disassemble, such as 0x60" },
                    "arm": { "type": "boolean", "description": "ARM code instead of Thumb" }
                },
                "required": ["game", "address", "length"],
                "additionalProperties": false
            }),
            call: ToolFn::OnUnit(disassemble),
        })
        .tool(SessionTool {
            name: String::from("view_image"),
            description: String::from(
                "Make a smaller copy of an image (a route check's PNG, a screenshot) to Read instead of the original, and give its path",
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "The image, relative to the work tree" },
                    "max": { "type": "integer", "description": "The longest side in pixels; default 1568" }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
            call: ToolFn::OnUnit(view_image),
        })
        .main()
}

fn link_in(tree: &wf::PrepareTree<'_>) -> Result<(), String> {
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

fn run_in(dir: &Path, command: &[&str]) -> Result<String, String> {
    let Some((program, args)) = command.split_first() else {
        return Err(String::from("no command"));
    };
    let output = Command::new(program)
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|error| format!("{}: {error}", command.join(" ")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() {
        Ok(stdout)
    } else {
        Err(format!(
            "{} failed ({}): {}{}",
            command.join(" "),
            output.status,
            stdout,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn text_argument<'a>(arguments: &'a Value, name: &str, tool: &str) -> Result<&'a str, String> {
    arguments[name]
        .as_str()
        .ok_or_else(|| format!("{tool} takes {name}"))
}

fn in_tree(workspace: &Path, relative: &str) -> Result<PathBuf, String> {
    if Path::new(relative).is_absolute() || relative.split('/').any(|part| part == "..") {
        return Err(format!(
            "{relative} is not a path inside the work tree: give it relative to the work tree"
        ));
    }
    Ok(workspace.join(relative))
}

fn show_lifted_function(scope: &ToolScope<'_>, arguments: &Value) -> Result<String, String> {
    let name = text_argument(arguments, "name", "lifted_function")?;
    let lift = arguments["lift"].as_str().unwrap_or("out/lift-emerald");
    refuse_held_out(lift)?;
    let lift_src = in_tree(scope.workspace, lift)?.join("src");
    let lifted = lifted_function(&read_sources(&lift_src, "rs")?, name).ok_or_else(|| {
        format!(
            "{lift} has no `pub fn {name}(`: lift Emerald first (the job `lift emerald`), or check the name against pret's"
        )
    })?;
    let decomp = data_dir().join("src/pokeemerald/src");
    let c = match read_sources(&decomp, "c") {
        Ok(sources) => c_function(&sources, name).unwrap_or_else(|| {
            format!(
                "pret's C under {} has no definition of {name}\n",
                decomp.display()
            )
        }),
        Err(why) => format!("pret's C could not be read: {why}\n"),
    };
    Ok(format!("# The lift\n\n{lifted}\n# pret's C\n\n{c}"))
}

fn disassemble(scope: &ToolScope<'_>, arguments: &Value) -> Result<String, String> {
    let game = Game::parse(text_argument(arguments, "game", "disassemble")?)?;
    let address = text_argument(arguments, "address", "disassemble")?;
    let length = text_argument(arguments, "length", "disassemble")?;
    let rom = roms_dir().join(game.rom());
    let rom = rom.to_string_lossy();
    let mut command = vec!["just", "dis", &rom, address, length];
    if arguments["arm"].as_bool() == Some(true) {
        command.push("--arm");
    }
    run_in(scope.workspace, &command)
}

fn view_image(scope: &ToolScope<'_>, arguments: &Value) -> Result<String, String> {
    let path = text_argument(arguments, "path", "view_image")?;
    let max = arguments["max"].as_u64().unwrap_or(1568);
    let from = in_tree(scope.workspace, path)?;
    let stem = from
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("image"));
    let to_dir = scope.workspace.join("out/view");
    std::fs::create_dir_all(&to_dir)
        .map_err(|error| format!("cannot create {}: {error}", to_dir.display()))?;
    let to = to_dir.join(format!("{stem}-{max}.png"));
    run_in(
        scope.workspace,
        &[
            "magick",
            &from.to_string_lossy(),
            "-resize",
            &format!("{max}x{max}>"),
            &to.to_string_lossy(),
        ],
    )?;
    Ok(format!("Read {} instead of {path}.", to.display()))
}

fn change(cx: &mut Cx<'_>, unit: &Unit) -> Result<Outcome, Stop> {
    let rule: Rule = unit.payload()?;
    let may_run = unit_checks(&rule);
    let gate: Vec<Check> = may_run.iter().cloned().map(Check::Run).collect();
    let landing = landing_checks(&rule);
    let roms = roms_dir();
    let may_start = [Game::Emerald, Game::Metroid]
        .into_iter()
        .map(|game| lift_job(game, &roms))
        .collect::<Vec<_>>();
    let workspace = cx.workspace()?;
    let card = cx.gather(&workspace, "card.md", |_| {
        Ok::<_, String>(format!(
            "# {}\n\n{}\n\n# What the gate runs\n\n{}\n",
            unit.title,
            unit.body,
            may_run
                .iter()
                .map(|check| format!("- {}: `{}`", check.name, check.command.join(" ")))
                .collect::<Vec<_>>()
                .join("\n")
        ))
    })?;
    let games = cx.gather(&workspace, "games.md", |workspace| {
        let toml = std::fs::read_to_string(workspace.path.join(GAMES))
            .map_err(|error| format!("{GAMES}: {error}"))?;
        Ok::<_, String>(format!(
            "# The games ({GAMES})\n\nROMs are in {}.\n\n```toml\n{toml}```\n",
            roms.display()
        ))
    })?;
    let read_first = vec![card, games];
    let mut feedback = match cx.previous_refusal()? {
        Some(previous) => refused(&previous),
        None => match cx.previous_attempt()? {
            Some(previous) => left_before(&previous),
            None => String::new(),
        },
    };
    let mut continues = None;
    for _ in 0..ROUNDS {
        let ask = Ask {
            prompt: format!(
                "Work gbaa's unit \"{}\". card.md says what it is and what the gate runs; games.md where each game's ROM, lift and names are. The ground rules say how to work it here.{feedback}",
                unit.title
            ),
            time_limit: SignedDuration::from_mins(150),
            memory_max: Some(16 * gbaa_factory::GIB),
            memory_needed: None,
            slots: Vec::new(),
            may_run: may_run.clone(),
            may_start: may_start.clone(),
            read_first: read_first.clone(),
            worker: None,
            continues: continues.take(),
            silent_after: None,
        };
        let (candidate, session) = match cx.session_until_settled(&workspace, &ask, 3)? {
            Said::Done {
                candidate, session, ..
            } => (candidate, session),
            Said::Cant { why, .. } => return Ok(Outcome::Cant { why }),
            Said::Needs { question, .. } => return Ok(Outcome::Needs { question }),
            Said::HandsBack { why, .. } | Said::Waits { report: why, .. } => {
                return Ok(Outcome::HandedBack { why });
            }
            Said::Silent => {
                return Ok(Outcome::HandedBack {
                    why: String::from("the session ended without submitting"),
                });
            }
            Said::Lost { how } => return Ok(Outcome::HandedBack { why: how }),
        };
        continues = Some(session);
        match cx.check(&workspace, &candidate, &gate)? {
            Verdict::Pass(checked) => {
                match cx.review(&workspace, &candidate, &review_ask(unit))? {
                    Reviewed::Pass { .. } => {
                        return Ok(Outcome::HandedOff(
                            cx.hand_off(&workspace, checked, &landing)?,
                        ));
                    }
                    Reviewed::Fix { findings } => {
                        feedback = format!(
                            "\n\nYour work passed the gate, and then a reviewer read the change and asks for these fixes:\n{findings}\nFix what is real, say in your report why you left any, and submit again."
                        );
                    }
                    Reviewed::NoVerdict { why } => {
                        return Ok(Outcome::HandedBack {
                            why: format!("the review gave no verdict: {why}"),
                        });
                    }
                }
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
        question: format!(
            "\"{}\" did not pass the gate and the review in {ROUNDS} rounds. Its work is kept on its branch; the last round's findings are in its log.",
            unit.title
        ),
    })
}

fn review_ask(unit: &Unit) -> ReviewAsk {
    ReviewAsk {
        prompt: format!(
            "Review a change to gbaa, a GBA recompiler and lifter, for the unit below. It has passed its checks (fmt, clippy, tests, the pret-score gate and the native routes it names); judge what they cannot: bugs, a case the change gets wrong that no check covers, and overfitting. The readable work's rules are general lifter rules: a rule written for one Emerald function, or one that matches Emerald's names or addresses, is overfitting (docs/factory.md, Goal). A check, bar or golden changed to make the change pass is a fix to ask for.\n\n# The unit\n\n{}\n\n{}",
            unit.title, unit.body
        ),
        read_first: Vec::new(),
        time_limit: SignedDuration::from_mins(30),
        worker: None,
    }
}

fn measure(cx: &mut Cx<'_>, _unit: &Unit) -> Result<Outcome, Stop> {
    let workspace = cx.workspace_at_tip()?;
    let measured = cx.measure(&workspace, &[pret_score_ci()])?;
    let said: Vec<String> = measured
        .iter()
        .map(|one| {
            let verdict = match &one.judged {
                Judged::Pass => String::from("measured"),
                Judged::Fail { why, .. } => format!("failed ({why})"),
                Judged::NoVerdict { why } => format!("no verdict ({why})"),
            };
            let tail = one.output_tail.as_deref().unwrap_or("");
            format!("{} {verdict} at {}\n{tail}", one.check, one.commit)
        })
        .collect();
    Ok(Outcome::Finished {
        note: said.join("\n"),
    })
}

fn file_nightly_measure(hand: &mut Hand<'_>) -> Result<(), String> {
    let now = hand.now();
    let day = now.strftime("%Y-%m-%d").to_string();
    let key = format!("pret-score {day}");
    let units = hand
        .tracker()
        .list(None)
        .map_err(|error| error.to_string())?;
    if units.iter().any(|unit| {
        unit.kind == MEASURE && !matches!(unit.state, UnitState::Done | UnitState::Dropped)
    }) {
        return Ok(());
    }
    hand.tracker()
        .ensure(
            &key,
            &NewUnit {
                title: &format!("Measure pret-score on main ({day})"),
                body: "Lift Emerald and Metroid afresh at main's tip and score them against pret (`just pret-score-ci`).",
                kind: MEASURE,
                priority: -10,
                ..NewUnit::default()
            },
            now,
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn left_before(previous: &PreviousAttempt) -> String {
    let ended = match previous.said {
        "done" => "submitted done",
        "hands_back" => "handed the unit back",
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
    feedback.push_str(
        "\nThis branch holds what earlier attempts' work was kept: `git log origin/main..HEAD` lists it and `git diff origin/main...HEAD` shows it. Start from it: check what the text above says against the code, and measure again, since numbers from before don't count.",
    );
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
