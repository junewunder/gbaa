//! `gbaa-read`: reads a game.
//!
//! ```text
//! gbaa-read facts ROM --facts DIR [--names DIR]
//! ```
//!
//! `facts` checks a folder of facts files (`docs/facts-file.md`): what in
//! them can't be read, with where, and what says otherwise than someone
//! trusted more. It fails if anything can't be read.
//!
//! `--names` is where the names files are, `$GBAA_DATA/names` if left out.

use codegen::names::{SourceMap, files_for, sha1_hex};
use lifter::facts::{Facts, file::Doc};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "gbaa-read facts ROM --facts DIR [--names DIR]";

struct Args {
    words: Vec<String>,
    facts: Option<PathBuf>,
    names: PathBuf,
}

fn args() -> Result<Args, String> {
    let data = std::env::var("GBAA_DATA").map(PathBuf::from).or_else(|_| {
        let home = std::env::var("HOME").map_err(|_| "no $HOME")?;
        Ok::<_, String>(PathBuf::from(home).join(".local/share/gbaa"))
    })?;
    let mut a = Args {
        words: vec![],
        facts: None,
        names: data.join("names"),
    };
    let mut it = std::env::args().skip(1);
    while let Some(w) = it.next() {
        let mut dir = || it.next().map(PathBuf::from).ok_or(format!("{w} DIR"));
        match w.as_str() {
            "--facts" => a.facts = Some(dir()?),
            "--names" => a.names = dir()?,
            _ if w.starts_with("--") => return Err(format!("no option {w}\n{USAGE}")),
            _ => a.words.push(w),
        }
    }
    Ok(a)
}

fn run() -> Result<bool, String> {
    let a = args()?;
    let words: Vec<&str> = a.words.iter().map(String::as_str).collect();
    let (["facts", rom], Some(dir)) = (&words[..], &a.facts) else {
        return Err(USAGE.into());
    };
    if !dir.is_dir() {
        return Err(format!("{}: no such folder", dir.display()));
    }
    let err = |e: std::io::Error| e.to_string();
    let sha = sha1_hex(&std::fs::read(rom).map_err(|e| format!("{rom}: {e}"))?);
    let doc = Doc::folder(dir, &sha).map_err(err)?;
    let mut texts = Vec::new();
    for p in files_for(&a.names, &sha).map_err(err)? {
        texts.push(std::fs::read_to_string(&p).map_err(err)?);
    }
    texts.push(doc.layouts(&sha));
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let map = SourceMap::from_texts(&sha, &texts)?;
    let mut facts = Facts::default();
    let wrong = doc.tell(&map, &mut facts);
    for w in &wrong {
        println!("{w}");
    }
    for c in facts.clashes() {
        println!("{c}");
    }
    println!(
        "{} types, {} names, {} that can't be read, {} contradicted",
        facts.types().count(),
        facts.names().count(),
        wrong.len(),
        facts.clashes().count()
    );
    Ok(wrong.is_empty())
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
