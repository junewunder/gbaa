//! Keep the emulator in the target checkout, including when a lane edits it.
use gbaa_factory::commands::Repo;
use std::ffi::OsString;
use std::process::Command;
use wf::{Checkout, SessionTool, ToolFn, Value, json};

pub fn tool() -> SessionTool {
    SessionTool {
        name: "play".into(),
        description: "Play and inspect a game. Pass argv as separate strings. ['games'] lists starts, ['start','walk','emerald','rustboro'] creates step 0, ['go','walk','--keys','down:40','--writes','gSaveBlock1Ptr->pos.y'] saves pictures and reports writers. Branch with --from STEP. Use ask for memory or calls, code for function differences, compare for a sampled mGBA comparison, route for checkpoint TOML, log for history. [] gives full help.".into(),
        input_schema: json!({"type":"object","properties":{"args":{"type":"array","items":{"type":"string"}}},"required":["args"],"additionalProperties":false}),
        call: ToolFn::Anywhere(session),
    }
}

fn session(tree: &Checkout<'_>, args: &Value) -> Result<String, String> {
    let args: Vec<String> =
        serde_json::from_value(args["args"].clone()).map_err(|e| e.to_string())?;
    run(
        &Repo::at(tree.root),
        &args.into_iter().map(Into::into).collect::<Vec<_>>(),
    )
}

// The server owns stdio. Keep the build and the game's output off it.
fn capture(cmd: &mut Command) -> Result<String, String> {
    let output = cmd.output().map_err(|e| format!("{cmd:?}: {e}"))?;
    let out = String::from_utf8_lossy(&output.stdout);
    if output.status.success() {
        Ok(out.into_owned())
    } else {
        Err(format!(
            "{cmd:?} ({}): {out}{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ))
    }
}

pub fn run(repo: &Repo, args: &[OsString]) -> Result<String, String> {
    let mut build = repo.cargo(&["build", "-q", "--release", "-p", "play"]);
    if args
        .first()
        .is_some_and(|arg| arg == "compare" || arg == "route")
    {
        capture(&mut repo.plain("scripts/fetch-mgba.sh"))?;
        build.args(["-p", "mgba-dump"]);
    }
    capture(&mut build)?;
    capture(repo.plain(repo.bin("gbaa-play")).args(args))
}
