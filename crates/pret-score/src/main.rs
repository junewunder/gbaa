//! `pret-score [--games FILE] [--data DIR] [--out DIR] [--against DIR]
//! [--from DIR] [--only NAME]... [--write-doc FILE]`: each game's lift
//! scored against what its pret names map offers and against pret's C
//! (crates/pret-score; `just pret-score`). Reads the lifts as they are
//! (lift them first: `just lift`, or `just pret-score-ci`), writes
//! OUT/summary.toml (OUT defaults to `out/pret-score/<git short
//! hash>[-dirty]`) and prints the table, with changes from `--against`
//! DIR's summary in brackets (by default the last run's: the newest other
//! summary beside OUT). `--from DIR` reads nothing else and prints DIR's
//! summary. `--write-doc FILE` also writes the table as a generated
//! numbers file. `--lift` first lifts each game afresh, all at once
//! (`target/release/gbaa-lift ROMS/<rom> <lift> --holes <holes> --name
//! <name>`, ROMS from `--roms DIR`, default `~/ROMs/gba`; its output in
//! `<lift>.log`), with no build: the group's CI (`just pret-score-ci`).
//! A ROM missing there exits 79: it couldn't run here.

use pret_score::{
    Games, Score, Summary, c_lines, fn_lines, functions_named, leftovers, lift_functions, metrics,
    offer,
};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!(
        "usage: pret-score [--games FILE] [--data DIR] [--out DIR] [--against DIR] [--from DIR] [--only NAME]... [--write-doc FILE] [--lift [--roms DIR]]"
    );
    ExitCode::from(2)
}

fn read(p: &Path) -> Result<String, String> {
    std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn read_summary(dir: &Path) -> Result<Summary, String> {
    let p = dir.join("summary.toml");
    toml::from_str(&read(&p)?).map_err(|e| format!("{}: {e}", p.display()))
}

fn score(g: &pret_score::Game, data: &Path) -> Result<Score, String> {
    let lift = Path::new(&g.lift);
    let mtext = read(&lift.join("metrics.toml"))?;
    let lift_metrics = metrics(&mtext)?;
    let report = read(&lift.join("report.txt"))?;
    let (named, functions) = functions_named(&report).ok_or(format!(
        "{}: no `names (gbaa-lift --names): N of M functions named` line: lifted without a names map?",
        lift.join("report.txt").display()
    ))?;
    let run = codegen::native::first_stop::Run::read(&mtext)?
        .map(|r| r.summary())
        .unwrap_or_default();
    let c = c_lines(&data.join(&g.decomp).join("src"))?;
    let map = read(&data.join(&g.map))?;
    let offer = offer(&map, c)?;
    let src = lift.join("src");
    let mut files = Vec::new();
    let mut names: Vec<PathBuf> = std::fs::read_dir(&src)
        .map_err(|e| format!("{}: {e}", src.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .collect();
    names.sort();
    for p in &names {
        files.push(read(p)?);
    }
    let results = pret_score::results(&map, files.iter().map(String::as_str))?;
    let fns = fn_lines(files.iter().map(String::as_str));
    let lifted: Vec<(String, String)> = lift_functions(files.iter().map(String::as_str))
        .into_iter()
        .map(|(n, b)| (n, b.join("\n")))
        .collect();
    let mut c = Vec::new();
    for f in c_files(&data.join(&g.decomp).join("src"))? {
        c.extend(leftovers::c_functions(&read(&f)?));
    }
    let leftovers = leftovers::score(&lifted, &c);
    let noted = fns.len() as u64;
    let (median, worst) = pret_score::worst(fns);
    Ok(Score {
        name: g.name.clone(),
        note: g.note.clone(),
        lift: lift_metrics,
        functions_named: named,
        functions,
        offer,
        run,
        fns_noted: noted,
        median,
        worst,
        results,
        leftovers,
    })
}

/// Each game lifted afresh into its `lift` folder, all at once, each
/// one's output in `<lift>.log`.
fn lift_all(games: &[&pret_score::Game], roms: &Path) -> Result<(), String> {
    let mut running = Vec::new();
    for g in games {
        if g.rom.is_empty() {
            return Err(format!("{}: no `rom` in games.toml", g.name));
        }
        let log = format!("{}.log", g.lift.trim_end_matches('/'));
        if let Some(d) = Path::new(&log).parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let f = std::fs::File::create(&log).map_err(|e| format!("{log}: {e}"))?;
        let mut cmd = std::process::Command::new("target/release/gbaa-lift");
        cmd.arg(roms.join(&g.rom)).arg(&g.lift);
        if !g.holes.is_empty() && Path::new(&g.holes).exists() {
            cmd.arg("--holes").arg(&g.holes);
        }
        cmd.arg("--name").arg(&g.name);
        let err = f.try_clone().map_err(|e| format!("{log}: {e}"))?;
        let child = cmd
            .stdout(f)
            .stderr(err)
            .spawn()
            .map_err(|e| format!("target/release/gbaa-lift: {e}"))?;
        println!("pret-score: lifting {} into {} (log {log})", g.name, g.lift);
        running.push((g.name.clone(), log, child));
    }
    let mut failed = Vec::new();
    for (name, log, mut child) in running {
        let st = child.wait().map_err(|e| format!("{name}: {e}"))?;
        if !st.success() {
            failed.push(format!("{name} ({st}; {log})"));
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!("the lift failed: {}", failed.join(", ")))
    }
}

/// Every `.c` file under `dir`, sorted.
fn c_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for e in rd {
        let p = e.map_err(|e| format!("{}: {e}", dir.display()))?.path();
        if p.is_dir() {
            out.extend(c_files(&p)?);
        } else if p.extension().is_some_and(|x| x == "c") {
            out.push(p);
        }
    }
    out.sort();
    Ok(out)
}

/// The last run beside `out`: the newest other folder of `out`'s parent
/// with a summary.toml.
fn last_run(out: &Path) -> Option<PathBuf> {
    let parent = out.parent()?;
    std::fs::read_dir(parent)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.file_name() != out.file_name())
        .filter_map(|p| {
            let t = std::fs::metadata(p.join("summary.toml"))
                .ok()?
                .modified()
                .ok()?;
            Some((t, p))
        })
        .max()
        .map(|(_, p)| p)
}

fn main() -> ExitCode {
    let mut games = PathBuf::from("crates/pret-score/games.toml");
    let mut data = std::env::var_os("GBAA_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share/gbaa")
        });
    let (mut out, mut against, mut from, mut doc) = (None, None, None, None);
    let mut only: Vec<String> = Vec::new();
    let mut lift = false;
    let mut roms = PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("ROMs/gba");
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        if a == "--lift" {
            lift = true;
            continue;
        }
        let Some(v) = it.next() else {
            return usage();
        };
        match a.as_str() {
            "--games" => games = PathBuf::from(v),
            "--data" => data = PathBuf::from(v),
            "--out" => out = Some(PathBuf::from(v)),
            "--against" => against = Some(PathBuf::from(v)),
            "--from" => from = Some(PathBuf::from(v)),
            "--only" => only.push(v),
            "--write-doc" => doc = Some(v),
            "--roms" => roms = PathBuf::from(v),
            _ => return usage(),
        }
    }
    let commit = analysis::numbers_doc::commit();
    let out = out.unwrap_or_else(|| PathBuf::from("out/pret-score").join(&commit));
    if against.is_none() && from.is_none() {
        against = last_run(&out);
    }
    let was = match against.as_deref().map(read_summary).transpose() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("pret-score: --against: {e}");
            return ExitCode::FAILURE;
        }
    };
    let summary = if let Some(f) = &from {
        match read_summary(f) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("pret-score: --from: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        let list: Games = match read(&games)
            .and_then(|t| toml::from_str(&t).map_err(|e| format!("{}: {e}", games.display())))
        {
            Ok(g) => g,
            Err(e) => {
                eprintln!("pret-score: {e}");
                return ExitCode::FAILURE;
            }
        };
        let mut s = Summary {
            commit,
            game: vec![],
        };
        let games: Vec<&pret_score::Game> = list
            .game
            .iter()
            .filter(|g| only.is_empty() || only.contains(&g.name))
            .collect();
        // A ROM this machine lacks: it couldn't run, no verdict (exit 79,
        // a CI step's "didn't run").
        if lift
            && let Some(g) = games
                .iter()
                .find(|g| !g.rom.is_empty() && !roms.join(&g.rom).is_file())
        {
            eprintln!(
                "pret-score: --lift couldn't run here: no {} ROM at {}",
                g.name,
                roms.join(&g.rom).display()
            );
            return ExitCode::from(79);
        }
        if lift && let Err(e) = lift_all(&games, &roms) {
            eprintln!("pret-score: --lift: {e}");
            return ExitCode::FAILURE;
        }
        for g in games {
            match score(g, &data) {
                Ok(sc) => s.game.push(sc),
                Err(e) => {
                    eprintln!("pret-score: {}: {e}", g.name);
                    return ExitCode::FAILURE;
                }
            }
        }
        let dir = out;
        let p = dir.join("summary.toml");
        if let Err(e) = std::fs::create_dir_all(&dir)
            .map_err(|e| e.to_string())
            .and_then(|_| toml::to_string(&s).map_err(|e| e.to_string()))
            .and_then(|t| std::fs::write(&p, t).map_err(|e| e.to_string()))
        {
            eprintln!("pret-score: {}: {e}", p.display());
            return ExitCode::FAILURE;
        }
        println!("pret-score: {} (commit {})", p.display(), s.commit);
        s
    };
    if let Some(a) = &against {
        println!("against {}:", a.display());
    }
    let table = pret_score::table(&summary, was.as_ref());
    print!("{table}");
    print!("{}", pret_score::leftover_line(&summary));
    if let Some(path) = &doc {
        let mut notes = vec![format!(
            "Each game's lift scored against pret (`crates/pret-score`'s module doc says what each \
             measure is; the leftovers, `crates/pret-score/src/leftovers.rs`), at the lift's \
             commit `{}`. Metroid is held out: reported, never tuned to (docs/factory.md, Goal).",
            summary.commit
        )];
        if let (Some(a), Some(w)) = (&against, &was) {
            notes.push(format!(
                "Changes in brackets are against {} (commit `{}`).",
                a.display(),
                w.commit
            ));
        }
        let text = analysis::numbers_doc::render(
            "pret-score",
            &format!("just pret-score --write-doc {path}"),
            &analysis::numbers_doc::date(std::time::SystemTime::now()),
            &analysis::numbers_doc::commit(),
            &notes,
            &table,
        );
        if let Err(e) = analysis::numbers_doc::write(path, &text) {
            eprintln!("pret-score: --write-doc: {e}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
