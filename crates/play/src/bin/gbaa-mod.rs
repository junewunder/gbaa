//! What a modder of a lifted game runs, from the folder holding the
//! lifted crate in `lift/`:
//!
//! ```text
//! gbaa-mod cut FUNCTION...   copy functions to mod/src/ to edit
//! gbaa-mod build             build the game with mod/'s functions in place
//! ```
//!
//! The lifter isn't needed: see `play::cuts`. The build goes to `.built/`.
use play::cuts;
use std::{env, fs, path::Path, process::Command, process::ExitCode};

fn build() -> Result<(), String> {
    let (lift, attempt, built) = (Path::new("lift"), Path::new("mod"), Path::new(".built"));
    let edits = if attempt.join("replace.toml").exists() {
        cuts::read(lift, attempt)?
    } else {
        Vec::new()
    };
    let dir = built.join("crate");
    cuts::copy(lift, &dir, edits, &|main| Ok(main.into()))?;
    for file in ["Cargo.toml", "Cargo.lock"] {
        let text = fs::read(lift.join(file)).map_err(|e| format!("lift/{file}: {e}"))?;
        cuts::put(&dir.join(file), &text)?;
    }
    let done = Command::new("cargo")
        .env("RUSTUP_AUTO_INSTALL", "0")
        .args(["build", "-q", "--release", "--offline", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(built.join("target"))
        .status()
        .map_err(|e| format!("cargo: {e}"))?;
    done.success().then_some(()).ok_or(done.to_string())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let said = match args.split_first() {
        Some((command, names)) if command == "cut" && !names.is_empty() => {
            cuts::cut(Path::new("lift"), Path::new("mod"), names)
        }
        Some((command, [])) if command == "build" => build().map(|()| String::new()),
        _ => Err("usage: gbaa-mod cut FUNCTION... | gbaa-mod build".into()),
    };
    match said {
        Ok(said) => {
            print!("{said}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
