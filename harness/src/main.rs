mod audio;
mod pass_cache;
mod play;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use gbaa_factory::commands::{self, Done, Failed, Repo};
use gbaa_factory::lookup;
use gbaa_factory::mods::{self, Half, Landing};
use gbaa_factory::{
    GATE_HEADING, Game, Plays, Rule, c_function, compare_lift_check, data_dir, landing_checks,
    operator_jobs, plays, pret_score_ci, read_sources, refuse_held_out, roms_dir, rule_in_issue,
    session_jobs, unit_checks,
};
use serde::{Deserialize, Serialize};
use wf::clap::{Arg, ArgAction, ArgMatches, Command as Cli};
use wf::{
    Ask, BaseMoved, Check, Checkout, ClaudeCode, Codex, Cx, Factory, Findings, FixGate, Gh, Hand,
    IssueQueue, IssueRef, Judged, LabelFilter, LabelsFrom, LaneKind, MergeMethod, Merges, NewUnit,
    Outcome, PermissionMode, PreviousAttempt, PreviousRefusal, PullRequest, Rebase, Refusal,
    ReviewAsk, Reviewed, RunCheck, Said, SessionTool, SignedDuration, Stop, TakeFailed, Took,
    ToolFn, Unit, UnitState, Value, Verdict, WordsFrom, WorkerChoice, Workspace, json,
};

const RULES: &str = include_str!("rules.md");
const UNIT_RULES: &str = include_str!("unit.md");
const DEFAULT_MODEL: &str = "opus";
const DEFAULT_CODEX_MODEL: &str = "gpt-6.3-astra";
const LINKED_FROM_CHECKOUT: [&str; 1] = ["docs/machines.private.md"];
const ROUNDS: usize = 3;
/// The workers' names. Claude has one besides being the default, so that a
/// review can ask for it while `--use-worker codex` moves the sessions.
const CLAUDE: &str = "claude";
const CODEX: &str = "codex";
const CHANGE: &str = "change";
const MEASURE: &str = "measure";
const GAMES: &str = "crates/pret-score/games.toml";
/// The label that admits an issue to the factory. Only june and
/// collaborators can set labels on the public repo.
const READY: &str = "wf-ready";

/// gbaa's work comes from its GitHub issues labelled `wf-ready`, each a
/// `change` unit whose `## Gate` block says what the gate runs.
const QUEUE: IssueQueue = IssueQueue {
    label: READY,
    kind: CHANGE,
    repository: wf::github_repository,
    prerequisites: None,
    holds: None,
};

/// The commit status the factory posts on a head whose checks and review
/// passed. gbaa has no CI, so without it no pull request ever merges.
const STATUS: &str = "gbaa/factory";

/// The repo is public: only people who can push have their words read by a
/// session, and only their label admits an issue.
fn github() -> Gh {
    Gh {
        words_from: WordsFrom::WhoCanPush,
        labels_from: LabelsFrom::WhoMayApprove,
        ..Gh::on(wf::SystemClock)
    }
}

/// A lane takes the nightly measure first, from wf's own queue (the only
/// units there without the issue label), then a `wf-ready` issue.
fn take_work(take: &mut wf::Take<'_>) -> Result<Took, TakeFailed> {
    let measured = take.queued(&LabelFilter::not([READY]))?;
    if let Took::Claimed(_) = measured {
        return Ok(measured);
    }
    LaneKind::issues("issues", QUEUE).take(take)
}

fn main() -> ExitCode {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--pass-cache")) {
        return pass_cache::serve();
    }
    let model = std::env::var("GBAA_FACTORY_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_owned());
    let codex_model = std::env::var("GBAA_FACTORY_CODEX_MODEL")
        .unwrap_or_else(|_| DEFAULT_CODEX_MODEL.to_owned());
    // harness/auto-mode.json: what june approved for sessions to run in auto
    // mode, each with the date and the question it answered.
    let claude = ClaudeCode::new(&model)
        .permission_mode(PermissionMode::Auto)
        .settings("harness/auto-mode.json");
    let mut factory = Factory::new("gbaa")
        .built_from("harness/Cargo.toml", env!("CARGO_BIN_NAME"))
        .builds_kept_unused(SignedDuration::from_hours(24))
        .gh(github())
        .tells_a_session_what_it_still_holds()
        .tells_a_session_when_its_job_ended()
        .tells_a_session_of_a_failure_a_pipe_hid()
        .tells_the_person_when_tools_are_missing()
        // The first kind is what `up --lanes N` runs; the issue lane beside
        // it is there for `status`'s listing of the issues and their holds.
        .lane("work", take_work)
        .issue_lane("issues", QUEUE)
        .every("issue-needs", SignedDuration::from_mins(1), |hand| {
            hand.issue_needs(QUEUE)
        })
        .pull_requests(SignedDuration::from_mins(2))
        .program(CHANGE, change)
        .program(MEASURE, measure)
        .every(
            "nightly-pret-score",
            SignedDuration::from_hours(1),
            file_nightly_measure,
        )
        .worker(claude.clone())
        .named_worker(CLAUDE, claude)
        // Off until a run is told `settings set --use-worker codex`.
        .named_worker(CODEX, Codex::new(&codex_model))
        .env("CARGO_BUILD_JOBS", "6")
        .env("FACTORY_CAPPED_IN", "wf")
        .env("PATH", &path_with_this_binary())
        .prepare(link_in)
        .ground_rules(RULES)
        .tool(play::tool())
        .tool(SessionTool {
            name: String::from("lifted_function"),
            description: String::from(
                "One of Emerald's functions as this checkout's lifter prints it, with what the check against the ARM code says of it (or why it isn't converted) and, below, pret's C for the same function. No lift is needed: after an edit of the lifter the first call builds it and prints the game, which takes a while",
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "The function's name, such as AnimateSprites, as lift_grep gives it (of several with one name in C, all but one have their address added), or its address, such as 0x080069c0" }
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            call: ToolFn::Anywhere(show_lifted_function),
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
            call: ToolFn::Anywhere(disassemble),
        })
        .tool(SessionTool {
            name: String::from("view_image"),
            description: String::from(
                "Make a smaller copy of an image (a route check's PNG, a screenshot) to Read instead of the original, and give its path",
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "The image, relative to the repo's top (the work tree or checkout)" },
                    "max": { "type": "integer", "description": "The longest side in pixels; default 1568" }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
            call: ToolFn::Anywhere(view_image),
        })
        .tool(SessionTool {
            name: String::from("lift_grep"),
            description: String::from(
                "Search Emerald as this checkout's lifter prints it for the lines holding a text, such as a field, a constant or a name: function:line and the line, for lifted_function to show. Plain text, not a regex. No lift is needed: after an edit of the lifter the first call builds it and prints the game, which takes a while",
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "The text the lines hold" },
                    "max": { "type": "integer", "description": "Lines to show at most; default 100" }
                },
                "required": ["pattern"],
                "additionalProperties": false
            }),
            call: ToolFn::Anywhere(lift_grep),
        })
        .tool(SessionTool {
            name: String::from("rust_item"),
            description: String::from(
                "Find a Rust item by name under crates/ (or another folder): every fn, struct, enum, trait, type, const, mod, macro and impl of that name, with its doc comment, as file:start-end and its text, so no grep -n and sed -n ranges are needed. An impl comes as its range only (ask for the method by name); an item over 300 lines as its range and first lines, to Read by offset",
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "The item's name, such as successors or NativeFn" },
                    "under": { "type": "string", "description": "The folder searched, relative to the checkout's top; default crates" }
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            call: ToolFn::Anywhere(rust_item),
        })
        .tool(SessionTool {
            name: String::from("lift_bars"),
            description: String::from(
                "One program's tables in crates/codegen/lift-check.toml: its settings and its bars ([program.NAME] and [program.NAME.*]). With no name, the programs it has",
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "program": { "type": "string", "description": "The program, such as native-spike or affine" }
                },
                "additionalProperties": false
            }),
            call: ToolFn::Anywhere(lift_bars),
        })
        .tool(SessionTool {
            name: String::from("names"),
            description: String::from(
                "Look a name, address or value up in a names map under $GBAA_DATA/names (default pokeemerald.toml): the lines that mention it, case ignored, each under its table. Refuses Metroid's map",
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "A name, address or value, such as a function name or 0x08000248" },
                    "map": { "type": "string", "description": "The map's file under $GBAA_DATA/names; default pokeemerald.toml" },
                    "max": { "type": "integer", "description": "Lines to show at most; default 60" }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
            call: ToolFn::Anywhere(names),
        });
    for check in gbaa_factory::crate_checks(&[]) {
        factory = factory.operator_check(
            wf::OperatorCheck::from(check)
                .covers(["crates/**", "Cargo.toml", "Cargo.lock"])
                .expect("workspace paths"),
        );
    }
    let mut harness = gbaa_factory::check(
        "harness-tests",
        &[
            "scripts/build-lock",
            "cargo",
            "test",
            "-q",
            "--manifest-path",
            "harness/Cargo.toml",
        ],
        30,
        8,
    );
    harness.must_run_tests = wf::MustRunTests::Always;
    factory = factory.operator_check(
        wf::OperatorCheck::from(harness)
            .covers(["harness/**"])
            .expect("harness paths"),
    );
    factory = factory.operator_check(
        wf::OperatorCheck::from(gbaa_factory::check(
            "audio-suite",
            &["gbaa", "audio-suite"],
            20,
            8,
        ))
        .covers([
            "crates/runtime/src/sound.rs",
            "crates/runtime/src/sound/**",
            "crates/desktop/src/capture.rs",
            "harness/src/audio.rs",
        ])
        .expect("sound paths"),
    );
    factory = factory.operator_check(
        wf::OperatorCheck::from(compare_lift_check())
            .covers([
                "crates/analysis/**",
                "crates/codegen/**",
                "crates/runtime/**",
                "crates/play/cases/**",
            ])
            .expect("playthrough paths"),
    );
    for job in operator_jobs(&roms_dir()) {
        factory = factory.operator_job(job);
    }
    for (command, run) in own_commands() {
        factory = factory.command(command, run);
    }
    factory.main(wf::revision!())
}

/// PATH with this binary's folder first, for the checks, jobs and sessions
/// the factory starts: they run `gbaa check`, `gbaa lift` and the rest.
fn path_with_this_binary() -> String {
    let path = std::env::var("PATH").unwrap_or_default();
    match std::env::current_exe() {
        Ok(exe) => match exe.parent() {
            Some(dir) if path.is_empty() => dir.to_string_lossy().into_owned(),
            Some(dir) => format!("{}:{path}", dir.display()),
            None => path,
        },
        Err(_) => path,
    }
}

/// Words passed on to the tool as given, `--` and switches included.
fn passed_on(help: &'static str) -> Arg {
    Arg::new("args")
        .help(help)
        .num_args(0..)
        .trailing_var_arg(true)
        .allow_hyphen_values(true)
        .value_parser(wf::clap::value_parser!(std::ffi::OsString))
        .action(ArgAction::Append)
}

type OwnRun = fn(&ArgMatches, &mut Hand<'_>) -> wf::anyhow::Result<()>;

fn audio_command(mgba: bool) -> Cli {
    let path = wf::clap::value_parser!(PathBuf);
    let frames = Arg::new("frames").value_parser(wf::clap::value_parser!(usize));
    if mgba {
        Cli::new("mgba-audio-diff")
            .about("Compare FIFO and PSG samples with mGBA, optionally from a state")
            .arg(Arg::new("rom").required(true).value_parser(path.clone()))
            .arg(frames.required(true))
            .arg(Arg::new("state").value_parser(path))
    } else {
        Cli::new("audio-check")
            .about("Recompile a ROM and check its sound against the interpreter")
            .arg(Arg::new("rom").required(true).value_parser(path))
            .arg(frames.default_value("600"))
    }
}

fn audio_run(mgba: bool, matches: &ArgMatches, hand: &mut Hand<'_>) -> wf::anyhow::Result<()> {
    let rom = from_here(matches.get_one::<PathBuf>("rom").expect("required"));
    let frames = *matches
        .get_one::<usize>("frames")
        .expect("required or default");
    let state = if mgba {
        matches.get_one::<PathBuf>("state").map(|p| from_here(p))
    } else {
        None
    };
    finish(
        if mgba {
            "mgba-audio-diff"
        } else {
            "audio-check"
        },
        audio::check(&repo(hand)?, &rom, frames, mgba, state.as_deref()),
    )
}

fn own_commands() -> Vec<(Cli, OwnRun)> {
    vec![
        (
            Cli::new("audio-suite")
                .about("Compare the agb sound programs with mGBA from the first VBlank")
                .arg(Arg::new("program").value_parser(["psg-square","psg-wave-noise","direct-sound"]))
                .arg(Arg::new("frames").requires("program").value_parser(wf::clap::value_parser!(usize))),
            |m,hand| finish("audio-suite",audio::suite(&repo(hand)?,m.get_one::<String>("program").map(String::as_str),m.get_one::<usize>("frames").copied())),
        ),
        (audio_command(true), |m, hand| audio_run(true, m, hand)),
        (audio_command(false), |m, hand| audio_run(false, m, hand)),
        (
            Cli::new("play").about("Play, branch, trace and replay games. Run gbaa play for usage.")
                .disable_help_flag(true).arg(passed_on("gbaa-play arguments")),
            |matches, hand| {
                let output = play::run(&repo(hand)?, &os_args(matches)).map_err(wf::anyhow::Error::msg)?;
                print!("{output}");
                Ok(())
            },
        ),
        (
            Cli::new("check").about(
                "The merge gate, as `just check`: the no_std builds, rebuildable, fmt, clippy -D warnings, the tests, then the native check (needs `just c-tests`' ROMs). The lander runs it",
            ),
            |_, hand| finish("check", commands::check(&repo(hand)?)),
        ),
        (
            Cli::new("native-check").about(
                "The merge gate's last step alone: a lifted program against its play build, every frame, and two planted faults caught",
            ),
            |_, hand| finish("native-check", commands::native_check(&repo(hand)?)),
        ),
        (
            Cli::new("score-lift").about("Supply pret-score with a cached lift using the tools it built").hide(true).arg(passed_on("gbaa-lift arguments")),
            |matches, hand| {
                let mut repo = repo(hand)?;
                repo.uncapped = true;
                finish("score-lift", commands::score_lift(&repo, &os_args(matches)))
            },
        ),
        (
            Cli::new("lift")
                .about(
                    "Lift ROM to OUT (default out/lift-<name>) with its holes, helpers, protos and bars files, build it (guest-pc) and record where it stops. FLAGS go to gbaa-lift (--name NAME names the lift). Heavy; GBAA_GEN_NEED_GB (default 4) is what its build needs free beyond 3 GB",
                )
                .arg(Arg::new("rom").required(true).value_parser(wf::clap::value_parser!(PathBuf)))
                .arg(
                    Arg::new("out")
                        .help("The lift's folder; default out/lift-<name>")
                        .value_parser(wf::clap::value_parser!(PathBuf)),
                )
                .arg(passed_on("FLAGS for gbaa-lift")),
            |matches, hand| {
                let repo = repo(hand)?;
                let rom = from_here(matches.get_one::<PathBuf>("rom").expect("required"));
                let out = matches.get_one::<PathBuf>("out");
                let flags = os_args(matches);
                finish(
                    "lift",
                    commands::lift(&repo, &rom, out.map(PathBuf::as_path), &flags, commands::gen_need_gib()),
                )
            },
        ),
        (
            Cli::new("native-route")
                .about(
                    "Check a native lift against the play build with route-check --native, reusing matching generated crates. Exit 75 for a missing ROM or too little RAM.",
                )
                .arg(Arg::new("name").required(true))
                .arg(
                    Arg::new("need")
                        .help("GB the lift's build needs free beyond 3 GB (Emerald's: 7)")
                        .default_value("4")
                        .value_parser(wf::clap::value_parser!(u64)),
                ),
            |matches, hand| {
                let name = matches.get_one::<String>("name").expect("required");
                let need = *matches.get_one::<u64>("need").expect("defaulted");
                finish("native-route", commands::native_route(&repo(hand)?, name, need))
            },
        ),
        (
            Cli::new("compare-lift")
                .about(
                    "Play every case of crates/play/cases/emerald on Emerald's lift (from the lift cache) and on the ROM. Fails when a passing case breaks or a known failure changes. Exit 75 for a missing ROM or save, or too little RAM.",
                )
                .arg(passed_on("gbaa-play compare-lift's arguments: --score, --coverage, --jobs N, --look, CASE…")),
            |matches, hand| {
                finish("compare-lift", commands::compare_lift(&repo(hand)?, &os_args(matches)))
            },
        ),
        (
            Cli::new("cases-unchanged").about(
                "Fail if a file under crates/play/cases differs from the merge-base with origin/main. A gate that leaves compare-lift out runs it on the head it judges.",
            ),
            |_, hand| finish("cases-unchanged", commands::cases_unchanged(&repo(hand)?)),
        ),
        (
            Cli::new("replay")
                .about(
                    "Play every case on Emerald in the new lifter's form beside today's form and the ROM, and compare all of RAM (both lifts from the lift cache). Fails on a byte that differs from today's and isn't the ROM's, unless the ROM leaves it unset. Exit 75 for a missing ROM or save, or too little RAM.",
                )
                .arg(passed_on("gbaa-play compare-lift's arguments: --jobs N, CASE…")),
            |matches, hand| finish("replay", commands::replay(&repo(hand)?, &os_args(matches))),
        ),
        (
            Cli::new("pret-gate")
                .about(
                    "Compare Emerald's leftovers at HEAD with the merge-base with origin/main. Reuse matching lifts and clean summaries.",
                )
                .arg(passed_on("pret-gate's arguments: --need fall|hold, --kind KIND, …")),
            |matches, hand| finish("pret-gate", commands::pret_gate(&repo(hand)?, &os_args(matches))),
        ),
        (
            Cli::new("pret-score")
                .about("The lifts in out/lift-<name> scored against pret (pret-score's doc). About 15 s")
                .arg(passed_on("pret-score's arguments: --only NAME, …")),
            |matches, hand| finish("pret-score", commands::pret_score(&repo(hand)?, &os_args(matches))),
        ),
        (
            Cli::new("pret-score-ci")
                .about(
                    "Score Emerald and Metroid against pret, reusing matching lifts. Exit 79 when a ROM is missing.",
                )
                .arg(passed_on("pret-score's arguments")),
            |matches, hand| {
                finish("pret-score-ci", commands::pret_score_ci(&repo(hand)?, &os_args(matches)))
            },
        ),
        (
            Cli::new("lift-metrics")
                .about(
                    "The lift's metrics against lift-check.toml's bars, nothing built (gbaa-lift-check --metrics-only). About 15 s",
                )
                .arg(passed_on("--only NAME, --metric REGEX, --lower-bars")),
            |matches, hand| {
                finish("lift-metrics", commands::lift_metrics(&repo(hand)?, &os_args(matches)))
            },
        ),
        (
            Cli::new("land-mods")
                .about(
                    "Push the mods half of a unit whose public half has landed, when the factory could not. Without BRANCH: list those",
                )
                .arg(Arg::new("branch")),
            |matches, hand| land_mods(hand, matches.get_one::<String>("branch")),
        ),
        (
            Cli::new("memory")
                .about(
                    "Rebuild memory/MEMORY.md, the memory files' index, from their frontmatter (title, hook, open: true). --check: only say whether it is current (exit 1 if not)",
                )
                .arg(Arg::new("check").long("check").action(ArgAction::SetTrue)),
            |matches, hand| memory_index(hand.root()?, matches.get_flag("check")),
        ),
    ]
}

fn land_mods(hand: &Hand<'_>, branch: Option<&String>) -> wf::anyhow::Result<()> {
    let root = hand.root()?;
    let Some(branch) = branch else {
        let owed = mods::owed(root).map_err(wf::anyhow::Error::msg)?;
        if owed.is_empty() {
            println!("no unit's mods half is owed");
        }
        for branch in owed {
            println!("{branch}");
        }
        return Ok(());
    };
    match mods::land_owed(root, hand.state_dir(), branch).map_err(wf::anyhow::Error::msg)? {
        Landing::Pushed { commit } => println!("landed {commit} on the mods repo's main"),
        Landing::Nothing => println!("the mods repo's main already holds it"),
        Landing::Failed { why } => wf::anyhow::bail!("{branch} did not land: {why}"),
    }
    Ok(())
}

fn memory_index(root: &Path, check: bool) -> wf::anyhow::Result<()> {
    let dir = root.join("memory");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.ends_with(".md") && name != "MEMORY.md" {
            files.push((name, std::fs::read_to_string(&path)?));
        }
    }
    files.sort();
    let want = gbaa_factory::memory::index(&files);
    let at = dir.join("MEMORY.md");
    let have = std::fs::read_to_string(&at).unwrap_or_default();
    if have == want {
        println!("memory/MEMORY.md is current");
    } else if check {
        eprintln!("memory/MEMORY.md is out of date: `gbaa memory` rebuilds it");
        std::process::exit(1);
    } else {
        std::fs::write(&at, want)?;
        println!("rebuilt memory/MEMORY.md");
    }
    Ok(())
}

fn repo(hand: &Hand<'_>) -> wf::anyhow::Result<Repo> {
    let mut repo = Repo::at(hand.root()?);
    repo.state_dir = hand.state_dir().to_owned();
    Ok(repo)
}

fn os_args(matches: &ArgMatches) -> Vec<std::ffi::OsString> {
    matches
        .get_many::<std::ffi::OsString>("args")
        .map(|words| words.cloned().collect())
        .unwrap_or_default()
}

/// A path given on the command line, from where it was run.
fn from_here(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Ends the process with the failed step's own exit code, so a 75 (could
/// not run here) reaches the harness as one.
fn finish(name: &str, done: Done) -> wf::anyhow::Result<()> {
    match done {
        Ok(()) => Ok(()),
        Err(Failed { code, why }) => {
            eprintln!("gbaa {name}: {why}");
            std::process::exit(if code == 0 { 1 } else { code })
        }
    }
}

fn link_in(tree: &wf::PrepareTree<'_>) -> Result<(), String> {
    let mods = (!mods::give_own_tree(tree.checkout, tree.tree)?).then_some(mods::MODS);
    for path in LINKED_FROM_CHECKOUT.into_iter().chain(mods) {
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
            "{relative} is not a path inside the checkout: give it relative to its top"
        ));
    }
    Ok(workspace.join(relative))
}

fn show_lifted_function(checkout: &Checkout<'_>, arguments: &Value) -> Result<String, String> {
    let name = text_argument(arguments, "name", "lifted_function")?;
    let lifted = emerald_print(checkout, &[name])?;
    let c = pret_c(&lifted).unwrap_or_else(|why| format!("{why}\n"));
    Ok(format!("# The lift\n\n{lifted}\n# pret's C\n\n{c}"))
}

/// pret's C for the function that `print` starts with: several files may have
/// one of its name, so by its address.
fn pret_c(print: &str) -> Result<String, String> {
    let read = |path: PathBuf| {
        std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let at = lookup::address(print).ok_or("the print has no function")?;
    let map = read(data_dir().join("names/pokeemerald.toml"))?;
    let (name, file) =
        lookup::in_c(&map, at).ok_or_else(|| format!("no C file is known for {at:#010x}"))?;
    let source = read(data_dir().join("src/pokeemerald").join(&file))?;
    let none = || format!("{file} has no definition of {name}: it may be made by a macro");
    c_function(&[(file.clone(), source)], &name).ok_or_else(none)
}

/// This checkout's `bin` of `package`, built. If nothing it is made of has
/// changed since the last build here was asked for, it is taken as it is: a
/// build that finds nothing to do waits for a slot all the same
/// (`scripts/build-lock`), behind the lanes' builds.
fn built(checkout: &Checkout<'_>, package: &str, bin: &str) -> Result<PathBuf, String> {
    let repo = Repo::at(checkout.root);
    let at = repo.bin(bin);
    // What cargo doesn't list among a program's sources.
    let crates = std::fs::read_dir(checkout.root.join("crates"));
    let manifests = [
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        ".cargo/config.toml",
    ];
    let manifests: Vec<PathBuf> = (manifests.iter().map(|file| checkout.root.join(file)))
        .chain(
            (crates.into_iter().flatten())
                .filter_map(|dir| Some(dir.ok()?.path().join("Cargo.toml"))),
        )
        .filter(|file| file.exists())
        .collect();
    if lookup::unchanged_since_asked(&at, &manifests) {
        return Ok(at);
    }
    let asked = std::time::SystemTime::now();
    // The MCP server's stdin and stdout are its protocol: the build gets
    // neither, and its errors come back to the session.
    let built = repo
        .cargo(&["build", "-q", "--release", "-p", package, "--bin", bin])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("building {bin}: {error}"))?;
    if !built.status.success() {
        return Err(format!(
            "building {bin} failed ({}):\n{}",
            built.status,
            String::from_utf8_lossy(&built.stderr).trim()
        ));
    }
    lookup::asked_for(&at, asked).map_err(|error| format!("{}: {error}", at.display()))?;
    Ok(at)
}

/// Emerald's functions of these names, or all, as the lifter prints them.
fn emerald_print(checkout: &Checkout<'_>, names: &[&str]) -> Result<String, String> {
    let read = built(checkout, "lifter", "gbaa-read")?;
    let (read, rom) = (read.to_string_lossy(), roms_dir().join(Game::Emerald.rom()));
    let rom = rom.to_string_lossy();
    let mut command = vec![read.as_ref(), "print", &rom];
    command.extend(names);
    let facts = "mods/emerald/facts";
    if checkout.root.join(facts).is_dir() {
        command.extend(["--facts", facts]);
    }
    run_in(checkout.root, &command)
}

fn disassemble(checkout: &Checkout<'_>, arguments: &Value) -> Result<String, String> {
    let game = Game::parse(text_argument(arguments, "game", "disassemble")?)?;
    let address = text_argument(arguments, "address", "disassemble")?;
    let length = text_argument(arguments, "length", "disassemble")?;
    let rom = roms_dir().join(game.rom());
    let rom = rom.to_string_lossy();
    let dis = built(checkout, "codegen", "gbaa-dis")?;
    let dis = dis.to_string_lossy();
    let mut command = vec![dis.as_ref(), &rom, address, length];
    if arguments["arm"].as_bool() == Some(true) {
        command.push("--arm");
    }
    run_in(checkout.root, &command)
}

/// Sources under `dir`, named relative to the checkout's top, skipping
/// build output.
fn sources_under(
    checkout: &Checkout<'_>,
    dir: &Path,
    extension: &str,
) -> Result<Vec<(String, String)>, String> {
    let top = format!("{}/", checkout.root.display());
    Ok(read_sources(dir, extension)?
        .into_iter()
        .filter(|(file, _)| !file.contains("/target/") && !file.to_lowercase().contains("metroid"))
        .map(|(file, text)| {
            (
                file.strip_prefix(&top).map(str::to_owned).unwrap_or(file),
                text,
            )
        })
        .collect())
}

fn lift_grep(checkout: &Checkout<'_>, arguments: &Value) -> Result<String, String> {
    let pattern = text_argument(arguments, "pattern", "lift_grep")?;
    if pattern.is_empty() {
        return Err(String::from("lift_grep takes a pattern that is not empty"));
    }
    let max = arguments["max"].as_u64().unwrap_or(100) as usize;
    let print = emerald_print(checkout, &[])?;
    Ok(lookup::grep(&lookup::functions(&print), pattern, max))
}

fn rust_item(checkout: &Checkout<'_>, arguments: &Value) -> Result<String, String> {
    let name = text_argument(arguments, "name", "rust_item")?;
    let under = arguments["under"].as_str().unwrap_or("crates");
    // mods/ and out/ hold game-derived code, Metroid's among it: it is
    // held out, so rust_item reads gbaa's own crates only.
    if !["crates", "harness", "c"]
        .iter()
        .any(|top| under == *top || under.starts_with(&format!("{top}/")))
    {
        return Err(format!(
            "rust_item reads gbaa's own code: give `under` as crates, harness or c, or a folder in one, not {under}; lifted_function and lift_grep read a game"
        ));
    }
    refuse_held_out(under)?;
    let sources = sources_under(checkout, &in_tree(checkout.root, under)?, "rs")?;
    Ok(lookup::rust_item(&sources, name, 300))
}

const LIFT_CHECK: &str = "crates/codegen/lift-check.toml";

fn lift_bars(checkout: &Checkout<'_>, arguments: &Value) -> Result<String, String> {
    let text = std::fs::read_to_string(checkout.root.join(LIFT_CHECK))
        .map_err(|error| format!("{LIFT_CHECK}: {error}"))?;
    let programs = || {
        text.lines()
            .filter_map(|line| line.trim().strip_prefix("[program.")?.strip_suffix(']'))
            .filter(|name| !name.contains('.'))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match arguments["program"].as_str() {
        None => Ok(format!("{LIFT_CHECK}'s programs: {}", programs())),
        Some(program) => {
            lookup::toml_tables(&text, &format!("program.{program}")).ok_or_else(|| {
                format!(
                    "{LIFT_CHECK} has no program {program}; its programs: {}",
                    programs()
                )
            })
        }
    }
}

fn names(_: &Checkout<'_>, arguments: &Value) -> Result<String, String> {
    let query = text_argument(arguments, "query", "names")?;
    let map = arguments["map"].as_str().unwrap_or("pokeemerald.toml");
    refuse_held_out(map)?;
    if map.starts_with("mzm") {
        refuse_held_out("metroid")?;
    }
    if map.contains('/') {
        return Err(format!(
            "{map}: give a map's file name under $GBAA_DATA/names, such as pokeemerald.toml"
        ));
    }
    let max = arguments["max"].as_u64().unwrap_or(60) as usize;
    let path = data_dir().join("names").join(map);
    let text =
        std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(lookup::names(&text, query, max))
}

fn view_image(checkout: &Checkout<'_>, arguments: &Value) -> Result<String, String> {
    let path = text_argument(arguments, "path", "view_image")?;
    let max = arguments["max"].as_u64().unwrap_or(1568);
    let from = in_tree(checkout.root, path)?;
    let stem = from
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("image"));
    let to_dir = checkout.root.join("out/view");
    std::fs::create_dir_all(&to_dir)
        .map_err(|error| format!("cannot create {}: {error}", to_dir.display()))?;
    let to = to_dir.join(format!("{stem}-{max}.png"));
    run_in(
        checkout.root,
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
    let at: IssueRef = unit.payload()?;
    save_mods_left_before(cx);
    let mut workspace = cx.workspace()?;
    if cx.observe_unless_begun_without(&workspace, "mods owed", false, |tree| {
        mods::is_owed(&tree.path)
    })? {
        return land_mods_half(
            cx,
            &workspace,
            &at,
            "The public half landed in an earlier attempt",
        );
    }
    // The issue as it stood when the attempt began: its card and its gate.
    let gh = cx.gh().clone();
    let issue: Issue = cx.observe(&workspace, "issue", |tree| issue_view(&gh, &tree.path, &at))?;
    let body = issue.body.as_str();
    let rule = match rule_in_issue(body) {
        Ok(rule) => rule,
        Err(why) => {
            return Ok(Outcome::Needs {
                question: format!(
                    "{} can't be worked: {why}. Give it a `{GATE_HEADING}` section (harness/README.md, Units, shows one) and requeue it.",
                    at.key()
                ),
            });
        }
    };
    let may_run = unit_checks(&rule, true);
    let roms = roms_dir();
    let may_start = session_jobs(&roms);
    // A saved branch can predate the harness and even the scoring tool.
    // Rebase before gathering inputs or spending a lift on an old base.
    // A taken unit now gets its own work tree too; only a workspace an
    // older wf recorded in a session's checkout is held, and left alone.
    let mut conflict = None;
    if workspace.held_by.is_none() && workspace.head != workspace.base {
        match cx.rebase_onto_tip(&workspace)? {
            Rebase::Onto { head, onto } => {
                workspace.head = head;
                workspace.base = onto;
            }
            Rebase::Conflict { onto } => conflict = Some(onto),
        }
    }
    let card = cx.gather(&workspace, "card.md", |_| {
        Ok::<_, String>(format!(
            "# {} ({})\n\n{}\n{}\n# What the gate runs\n\n{}\n",
            unit.title,
            at.key(),
            body,
            discussion(&issue),
            may_run
                .iter()
                .map(|check| {
                    let conditional = check.name == compare_lift_check().name
                        && plays(&rule) == Plays::IfCasesChanged;
                    let when = if conditional { ONLY_FOR_CASES } else { "" };
                    format!("- {}: `{}`{when}", check.name, check.command.join(" "))
                })
                .collect::<Vec<_>>()
                .join("\n")
        ))
    })?;
    let games = cx.gather(&workspace, "games.md", |workspace| {
        let toml = std::fs::read_to_string(workspace.path.join(GAMES))
            .map_err(|error| format!("{GAMES}: {error}"))?;
        Ok::<_, String>(format!(
            "# The games ({GAMES})\n\nROMs are in {}.\n\n```toml\n{toml}```\n\n{}\n{}",
            roms.display(),
            lifts_here(&workspace.path),
            MAINS_SCORE,
        ))
    })?;
    let how = cx.gather(&workspace, "unit.md", |_| {
        Ok::<_, String>(UNIT_RULES.to_owned())
    })?;
    let read_first = vec![how, card, games];
    let mut feedback = match cx.previous_refusal()? {
        Some(previous) => refused(&previous),
        None => match cx.previous_attempt()? {
            Some(previous) => left_before(&previous),
            None => String::new(),
        },
    };
    if let Some(onto) = conflict {
        feedback.push_str(&format!(
            "\n\nThe harness tried to rebase the saved work onto {onto} and hit a conflict. It aborted the rebase. Run `git rebase {onto}` and resolve the conflicts before measuring."
        ));
    }
    let mut continues = None;
    let mut reviews = Reviews::None;
    // The mods tree the last review read.
    let mut mods_reviewed: Option<String> = None;
    let title = format!("{} ({})", unit.title, at.key());
    for _ in 0..ROUNDS {
        let ask = Ask {
            prompt: format!(
                "Work gbaa's unit \"{}\". unit.md says how a unit is worked, card.md what this one is and what the gate runs, and games.md where each game's ROM, lift and names are.{feedback}",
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
            may_prove: Vec::new(),
            asks_once_for: Vec::new(),
        };
        let mut said = cx.session_until_settled(&workspace, &ask, 3)?;
        // The lane's tree may go with the attempt, and mods/ in it.
        if let Said::Cant { why: words, .. }
        | Said::Needs {
            question: words, ..
        }
        | Said::HandsBack { why: words, .. }
        | Said::Waits { report: words, .. } = &mut said
        {
            let quoted =
                cx.observe_unless_begun_without(&workspace, "mods saved", false, |tree| {
                    mods::save_and_screen(&tree.path, &title, words)
                })?;
            if quoted {
                *words = String::from(WORDS_WITHHELD);
            }
        } else if !matches!(said, Said::Done { .. }) {
            cx.observe_unless_begun_without(&workspace, "mods saved", false, |tree| {
                mods::save_and_screen(&tree.path, &title, "")
            })?;
        }
        let (candidate, session, report) = match said {
            Said::Done {
                candidate,
                session,
                report,
                ..
            } => (candidate, session, report),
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
        let private = match mods_half(cx, &workspace, &title, &report)? {
            Ok(private) => private,
            Err(why) => {
                feedback = format!("\n\nYour last submit can't go on yet: {why}");
                continue;
            }
        };
        let changed = cases_changed(cx, &workspace, &rule)?;
        let gate: Vec<Check> = unit_checks(&rule, changed)
            .into_iter()
            .map(Check::Run)
            .collect();
        let gate = private.checks(&gate);
        match cx.check(&workspace, &candidate, &gate)? {
            Verdict::Pass(checked) => {
                let judge = next_judge(cx, &workspace, reviews)?
                    .for_mods(private.tree(), mods_reviewed.as_deref());
                let reviewed = match judge.review(unit) {
                    Some(ask) => cx.review(&workspace, &candidate, &private.shown_in(ask))?,
                    None => Reviewed::Pass {
                        report: String::new(),
                    },
                };
                match reviewed {
                    Reviewed::Pass { .. } => {
                        if private.0.is_some() {
                            // Before anything public: the other half must be
                            // able to follow.
                            let half: Half = cx.observe(&workspace, "mods to land", |tree| {
                                mods::ready_to_land(&tree.path, &title)
                            })?;
                            if let Half::Stuck { why } = half {
                                feedback = format!(
                                    "\n\nYour work passed the gate and the review, but its half in mods/ can't land, so neither half did: {why}"
                                );
                                continue;
                            }
                            if !cx.observe(&workspace, "public changes", |tree| {
                                mods::public_changed(&tree.path)
                            })? {
                                return land_mods_half(
                                    cx,
                                    &workspace,
                                    &at,
                                    "The change is wholly in the private mods repo",
                                );
                            }
                        }
                        let status = Check::Run(RunCheck::posts_status(
                            &at.repo,
                            STATUS,
                            "The factory's gate and review passed",
                        ));
                        if let Some(ended) = cx.check_reviewed(
                            &workspace,
                            &candidate,
                            std::slice::from_ref(&status),
                        )? {
                            return Ok(ended);
                        }
                        let pr = PullRequest {
                            title: unit.title.clone(),
                            body: format!("Closes {}\n\n{report}{}", at.key(), judge.note()),
                            merges: Merges::Factory,
                            method: MergeMethod::Rebase,
                            fix: Ask {
                                prompt: format!(
                                    "Work gbaa's unit \"{}\" again: its pull request needs a fix. unit.md says how a unit is worked and card.md what this one is.",
                                    unit.title
                                ),
                                continues: None,
                                ..ask.clone()
                            },
                            review: Some(judge.of_a_landing_fix(unit)),
                            gate: landing_checks(&rule, changed),
                            after_review: vec![status],
                            rounds: 3,
                            base_moved: BaseMoved::MergesAsChecked,
                            conflict_rounds: wf::CONFLICT_ROUNDS,
                            resolvers: Vec::new(),
                            remarks_send_it_back: true,
                        };
                        let (title, rule) = (title.clone(), rule.clone());
                        cx.gate_fixes_with(move |cx, workspace, _, _| {
                            let private = match mods_half(cx, workspace, &title, "")? {
                                Ok(private) => private,
                                Err(why) => return Ok(Err(why)),
                            };
                            // The fix may have changed a case.
                            let changed = cases_changed(cx, workspace, &rule)?;
                            Ok(Ok(FixGate {
                                checks: private.checks(&landing_checks(&rule, changed)),
                                told_to_the_reviewer: private.told(),
                            }))
                        });
                        let ended = cx.land_by_pull_request(&workspace, checked, &pr)?;
                        let Outcome::Landed(_) = &ended else {
                            return Ok(ended);
                        };
                        let landing = cx.observe_unless_begun_without(
                            &workspace,
                            "mods landing",
                            Landing::Nothing,
                            |tree| Ok::<_, String>(mods::land(&tree.path)),
                        )?;
                        return Ok(match landing {
                            Landing::Failed { why } => {
                                not_followed(&workspace, "The public half landed", &why)
                            }
                            Landing::Nothing | Landing::Pushed { .. } => ended,
                        });
                    }
                    Reviewed::Fix { findings } => {
                        reviews = reviews.and(judge);
                        mods_reviewed = private.tree().map(str::to_owned);
                        feedback = format!(
                            "\n\nYour work passed the gate, and then a reviewer read the change and asks for these fixes:\n{findings}\nFix what is real, say in your report why you left any, and submit again."
                        );
                    }
                    // Not offered: `review_ask` leaves another_approach out.
                    Reviewed::AnotherApproach { why, .. } => {
                        return Ok(Outcome::HandedBack { why });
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

/// What the card says of the playthrough cases to a unit whose gate may
/// leave them out.
const ONLY_FOR_CASES: &str = ", only if a file under `crates/play/cases` changed: otherwise the gate runs `gbaa cases-unchanged` instead, and running it here only waits for the `heavy` slot";

/// Whether the finished work changed a playthrough case, looked up only for a
/// unit whose checks depend on it. An attempt begun before the factory looked
/// plays them.
fn cases_changed(cx: &mut Cx<'_>, workspace: &Workspace, rule: &Rule) -> Result<bool, Stop> {
    if plays(rule) != Plays::IfCasesChanged {
        return Ok(false);
    }
    cx.observe_unless_begun_without(workspace, "cases changed", true, |tree| {
        commands::cases_changed(&Repo::at(&tree.path)).map_err(|failed| failed.why)
    })
}

/// A unit's half in the mods repo with the diff its reviewer reads, or none.
struct Private(Option<(String, wf::Gathered)>);

/// A unit's ending can become a comment on its public pull request.
const WORDS_WITHHELD: &str = "The session's words repeat lines or file names of the private mods repo, so they are not given here. They are in the session's transcript.";

const READ_MODS_DIFF: &str = "This change has a second half in the private mods repo, checked out at mods/: its diff is .wf-gathered/mods.diff. Judge both halves together. The public half goes to a public repo, so ask for a fix if it repeats game-derived text of the private one. Quote none of the private diff in your findings; name the file and line.";

impl Private {
    /// The checks, so that wf reuses a pass only with the same mods tree.
    fn checks(&self, checks: &[Check]) -> Vec<Check> {
        match &self.0 {
            Some((tree, _)) => mods::keyed(checks, tree),
            None => checks.to_vec(),
        }
    }

    fn tree(&self) -> Option<&str> {
        self.0.as_ref().map(|(tree, _)| tree.as_str())
    }

    fn told(&self) -> Option<String> {
        self.0.is_some().then(|| READ_MODS_DIFF.to_owned())
    }

    fn shown_in(&self, mut ask: ReviewAsk) -> ReviewAsk {
        if let Some((_, diff)) = &self.0 {
            ask.prompt = format!("{}\n\n{READ_MODS_DIFF}", ask.prompt);
            ask.read_first.push(diff.clone());
        }
        ask
    }
}

/// Commits a finished session's edits in mods/ and puts them on the mods
/// repo's main, or says what the session has to do first.
fn mods_half(
    cx: &mut Cx<'_>,
    workspace: &Workspace,
    title: &str,
    report: &str,
) -> Result<Result<Private, String>, Stop> {
    let half = cx.observe_unless_begun_without(workspace, "mods", Half::Unchanged, |tree| {
        mods::ready(&tree.path, title)
    })?;
    let (base, head, tree) = match half {
        Half::Unchanged => return Ok(Ok(Private(None))),
        Half::Stuck { why } => return Ok(Err(why)),
        Half::Ready { base, head, tree } => (base, head, tree),
    };
    let quoted: bool = cx.observe(workspace, "mods quoted", |at| {
        let screen = mods::Screen::of(&at.path, &base, &head)?;
        Ok::<_, String>(mods::unquote_commits(&at.path, &screen)? || screen.finds(report))
    })?;
    if quoted {
        return Ok(Err(String::from(
            "your report repeats lines of your change to mods/, or names a file there that the public repo does not. The report goes into a public commit message and pull request, and mods/ is private. The harness took back any commit that repeats it; the changes are still in the work tree. Submit again with a report that quotes nothing from mods/, neither code nor comments nor file names.",
        )));
    }
    let diff = cx.gather(workspace, "mods.diff", |at| {
        mods::diff(&at.path, &base, &head)
    })?;
    Ok(Ok(Private(Some((tree, diff)))))
}

/// Lands the mods half when no pull request stands for the unit: it has no
/// public half, or that landed before.
fn land_mods_half(
    cx: &mut Cx<'_>,
    workspace: &Workspace,
    at: &IssueRef,
    public: &str,
) -> Result<Outcome, Stop> {
    let landing: Landing = cx.observe(workspace, "mods landing", |tree| {
        Ok::<_, String>(mods::land(&tree.path))
    })?;
    if let Landing::Failed { why } = landing {
        return Ok(not_followed(workspace, public, &why));
    }
    // No merged pull request closes it, and an open one would be taken again.
    let gh = cx.gh().clone();
    cx.observe(workspace, "issue closed", |tree| {
        gh.run(
            &tree.path,
            &["issue", "close", &at.number.to_string(), "--repo", &at.repo],
        )
        .map(drop)
    })?;
    Ok(Outcome::finished(format!(
        "{public}; the mods half is on the mods repo's main."
    )))
}

fn not_followed(workspace: &Workspace, public: &str, why: &str) -> Outcome {
    // `why` can name private files, and a unit's ending may be shown on
    // GitHub: it stays in the lane's log and in the journal.
    eprintln!(
        "gbaa: the mods half of {} did not land: {why}",
        workspace.branch
    );
    Outcome::Needs {
        question: format!(
            "{public}, but this unit's half in the private mods repo did NOT land. It is kept there on the local branch {}. {}",
            workspace.branch,
            mods::how_to_finish(&workspace.branch)
        ),
    }
}

/// Taking the unit's branch again removes an earlier attempt's tree, with any
/// edit in its mods/ that was not committed.
fn save_mods_left_before(cx: &Cx<'_>) {
    for attempt in 1..cx.attempt() {
        let tree = cx
            .state_dir()
            .join(format!("work/unit-{}-a{attempt}", cx.unit()));
        if let Err(why) =
            mods::save_and_screen(&tree, &format!("Work left by attempt {attempt}"), "")
        {
            eprintln!("gbaa: {}: {why}", tree.display());
        }
    }
}

/// Which lifts this work tree holds and how old they are, so a session
/// need not look for one in other trees.
fn lifts_here(tree: &Path) -> String {
    let mut out = String::from("# Lifts in this work tree\n\n");
    for game in [Game::Emerald, Game::Metroid] {
        let lift = format!("out/lift-{}", game.name());
        // report.txt is written whole by every lift; src/ only when a
        // file comes or goes.
        let age = std::fs::metadata(tree.join(&lift).join("report.txt"))
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|when| when.elapsed().ok());
        out.push_str(&match age {
            Some(age) => format!(
                "- {lift}: lifted {} minutes before this unit's attempt began\n",
                age.as_secs() / 60
            ),
            None => format!(
                "- {lift}: none; the job `lift {}` writes it. Don't read another tree's\n",
                game.name()
            ),
        });
    }
    out
}

/// Where a session's before comes from: four sessions lifted main
/// themselves to get it.
const MAINS_SCORE: &str = "# Main's pret-score, before your change\n\nThe pret-score gate (`gbaa pret-gate`) prints Emerald's count at the merge-base with origin/main beside yours, from its cache by commit: don't lift main yourself to get it.\n";

/// What a unit reads of its issue: the body holds the card and the gate,
/// the comments june's later word on it.
#[derive(Serialize, Deserialize)]
struct Issue {
    body: String,
    comments: Vec<(String, String)>,
}

/// The issue as those who can push to the repo wrote it: a stranger's
/// comment is left out, and a body a stranger edited last is refused.
fn issue_view(gh: &Gh, root: &Path, at: &IssueRef) -> Result<Issue, String> {
    let seen = issue_reading::seen(gh, root, at)?;
    if !seen.trusted.text(&seen.answer.id) {
        return Err(format!(
            "{}'s text was written or last edited by an account that cannot push to the repo",
            at.key()
        ));
    }
    let comments = seen
        .answer
        .comments
        .iter()
        .filter(|said| seen.trusted.comment(&said.id))
        .map(|said| {
            let by = said.comment.author.clone();
            (
                by.unwrap_or_else(|| String::from("someone")),
                said.comment.body.clone(),
            )
        })
        .collect();
    Ok(Issue {
        body: seen.answer.body.clone(),
        comments,
    })
}

/// The issue's comments, oldest first, for the card.
fn discussion(issue: &Issue) -> String {
    if issue.comments.is_empty() {
        return String::new();
    }
    let mut out = String::from("\n# The issue's comments\n");
    for (author, body) in &issue.comments {
        out.push_str(&format!("\n{author} wrote:\n\n{}\n", quoted(body.trim())));
    }
    out
}

const STAYS_IN_SCOPE: &str = "Judge only what this change does against what the unit asks. Ask for a fix only when the change is wrong, breaks something that worked, or misses what the unit asks, and ask for the smallest one. Don't ask for more cases, refactors, tests or docs than the unit calls for. If you find nothing of that kind, pass it.";

/// Who judges a change once the gate has passed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Judge {
    Claude,
    /// The first review of an attempt. Codex almost never accepts a change it
    /// sent back and keeps widening what it asks for: in wfactory it passed 1
    /// of 41 fixes where Claude passed 64 of 100, and small changes grew to
    /// 2,000 lines. So it reads a change once, and Claude judges the fixes.
    CodexOnce,
    /// Codex asked for a fix and Claude still can't review.
    GateAlone,
    /// An attempt whose review began before Claude had a name of its own.
    /// It has to ask what it asked then, or wf can't resume it.
    AsBegun,
}

/// The reviews an attempt has had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reviews {
    None,
    WithoutCodex,
    WithCodex,
}

impl Reviews {
    fn and(self, judge: Judge) -> Reviews {
        match (self, judge) {
            (Reviews::WithCodex, _) | (_, Judge::CodexOnce) => Reviews::WithCodex,
            _ => Reviews::WithoutCodex,
        }
    }
}

impl Judge {
    /// Who judges when Codex's turn at the first review is past or its plan is
    /// held.
    fn new(claude_can: bool, codex_has_reviewed: bool) -> Judge {
        match (claude_can, codex_has_reviewed) {
            (true, _) => Judge::Claude,
            (false, false) => Judge::CodexOnce,
            (false, true) => Judge::GateAlone,
        }
    }

    /// The gate can't judge a mods half that no review has read as it now is:
    /// Claude reads it, once its plan allows.
    fn for_mods(self, tree: Option<&str>, reviewed: Option<&str>) -> Judge {
        match self {
            Judge::GateAlone if tree.is_some() && tree != reviewed => Judge::Claude,
            judge => judge,
        }
    }

    fn review(self, unit: &Unit) -> Option<ReviewAsk> {
        let ask = review_ask(unit);
        match self {
            Judge::Claude => Some(ReviewAsk {
                worker: Some(WorkerChoice::named(CLAUDE)),
                ..ask
            }),
            Judge::CodexOnce => Some(ReviewAsk {
                worker: Some(WorkerChoice::named(CODEX)),
                asks_what_else: false,
                prompt: format!("{}\n\n{STAYS_IN_SCOPE}", ask.prompt),
                ..ask
            }),
            Judge::GateAlone => None,
            Judge::AsBegun => Some(ask),
        }
    }

    /// The review of a fix made while the pull request lands. wf may repeat
    /// it, so it is Claude's, and waits for Claude's plan if that is held.
    fn of_a_landing_fix(self, unit: &Unit) -> ReviewAsk {
        match self {
            Judge::AsBegun => review_ask(unit),
            _ => ReviewAsk {
                worker: Some(WorkerChoice::named(CLAUDE)),
                ..review_ask(unit)
            },
        }
    }

    fn note(self) -> &'static str {
        match self {
            Judge::Claude | Judge::AsBegun => "",
            Judge::CodexOnce => "\n\nCodex reviewed this change.",
            Judge::GateAlone => {
                "\n\nCodex reviewed this change and asked for a fix. Claude's plan was held, so the gate alone judged that fix: Codex reviews a change once."
            }
        }
    }
}

fn next_judge(cx: &mut Cx<'_>, workspace: &Workspace, reviews: Reviews) -> Result<Judge, Stop> {
    // Codex reads the change first, unless its plan is held. An attempt whose
    // review began before that was so goes on as it began.
    if reviews == Reviews::None
        && !cx.went_on_without_observing(&format!("plan_pause:{CODEX}"))?
        && cx
            .plan_pause(workspace, &WorkerChoice::named(CODEX))?
            .is_none()
    {
        return Ok(Judge::CodexOnce);
    }
    if cx.went_on_without_observing(&format!("plan_pause:{CLAUDE}"))? {
        return Ok(Judge::AsBegun);
    }
    // With both held, or on a run that works on Claude, the review waits for
    // Claude's plan like any session.
    let claude_can = cx
        .plan_pause(workspace, &WorkerChoice::named(CLAUDE))?
        .is_none()
        || cx
            .plan_pause(workspace, &WorkerChoice::default())?
            .is_some();
    Ok(Judge::new(claude_can, reviews == Reviews::WithCodex))
}

fn review_ask(unit: &Unit) -> ReviewAsk {
    ReviewAsk {
        prompt: format!(
            "Review a change to gbaa, a GBA recompiler and lifter, for the unit below. It has passed its checks (fmt, clippy, tests, the pret-score gate and the native routes it names); judge what they cannot: bugs, a case the change gets wrong that no check covers, and overfitting. The readable work's rules are general lifter rules: a rule written for one Emerald function, or one that matches Emerald's names or addresses, is overfitting (docs/factory.md, Goal). For a readability change, identify the concrete source construct recovered and look for lost effects, fewer functions scored or a cost moved into another category. Ask for a fix if a check, bar or golden was weakened to pass. For a documented side effect, verify the cause and the evidence required by docs/native-stage-b.md.\n\n# The unit\n\n{}\n\n{}",
            unit.title, unit.body
        ),
        read_first: Vec::new(),
        time_limit: SignedDuration::from_mins(30),
        worker: None,
        asks_what_else: true,
        another_approach: None,
    }
}

fn measure(cx: &mut Cx<'_>, _unit: &Unit) -> Result<Outcome, Stop> {
    let workspace = cx.workspace_at_tip()?;
    let measured = cx.measure(&workspace, &[pret_score_ci(), compare_lift_check()])?;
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
    Ok(Outcome::finished(said.join("\n")))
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
                body: "Lift Emerald and Metroid at main's tip, score them against pret (`gbaa pret-score-ci`) and count the playthrough cases that pass (`gbaa compare-lift`).",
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
            "\nCheck the saved work against origin/main and measure again after resolving any conflicts.",
        ),
        Refusal::Failed(findings) => {
            feedback.push_str(&format!("\n{}", findings.output()));
        }
        _ => {}
    }
    feedback
}

fn failed(findings: &Findings) -> String {
    format!(
        "\n\nYour last submit did not pass the gate: the check {} failed ({}):\n{}\nThe work tree still holds your work: fix it and submit again.",
        findings.check,
        findings.why,
        findings.output()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_reviews_every_round_it_can() {
        assert_eq!(Judge::new(true, false), Judge::Claude);
        assert_eq!(Judge::new(true, true), Judge::Claude);
    }

    #[test]
    fn codex_reviews_a_change_once() {
        assert_eq!(Judge::new(false, false), Judge::CodexOnce);
        assert_eq!(Judge::new(false, true), Judge::GateAlone);
    }

    #[test]
    fn the_gate_alone_never_judges_a_mods_half_no_review_has_read() {
        let gate = Judge::GateAlone;
        assert_eq!(gate.for_mods(Some("new"), None), Judge::Claude);
        assert_eq!(gate.for_mods(Some("new"), Some("old")), Judge::Claude);
        assert_eq!(gate.for_mods(Some("old"), Some("old")), Judge::GateAlone);
        assert_eq!(gate.for_mods(None, Some("old")), Judge::GateAlone);
        assert_eq!(
            Judge::CodexOnce.for_mods(Some("new"), None),
            Judge::CodexOnce
        );
    }

    #[test]
    fn a_review_by_codex_is_remembered_through_the_later_ones() {
        let first = Reviews::None.and(Judge::CodexOnce);
        assert_eq!(first, Reviews::WithCodex);
        assert_eq!(first.and(Judge::Claude), Reviews::WithCodex);
        assert_eq!(Reviews::None.and(Judge::Claude), Reviews::WithoutCodex);
        assert_eq!(Reviews::None.and(Judge::AsBegun), Reviews::WithoutCodex);
    }
}
