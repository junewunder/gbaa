//! `pret-score [--games FILE] [--data DIR] [--out DIR] [--against DIR]
//! [--from DIR] [--only NAME]...`: each game's lift
//! scored against what its pret names map offers and against pret's C
//! (crates/pret-score; `just pret-score`). Reads the lifts as they are
//! (lift them first: `just lift`, or `just pret-score-ci`), writes
//! OUT/summary.toml (OUT defaults to `out/pret-score/<git short
//! hash>[-dirty]`) and prints the table, with changes from `--against`
//! DIR's summary in brackets (by default the last run's: the newest other
//! summary beside OUT). `--from DIR` reads nothing else and prints DIR's
//! summary. `--lift` first lifts each game afresh, all at once
//! (`scripts/lift ROMS/<rom> <lift> --holes <holes> --name <name>`, ROMS from `--roms DIR`, default `~/ROMs/gba`; its output in
//! `<lift>.log`), with no build: the group's CI (`just pret-score-ci`).
//! A ROM missing there exits 79: it couldn't run here.

use pret_score::{
    Games, Score, Summary, c_files, c_lines, fn_lines, functions_named, leftovers, lift_functions,
    metrics, offer,
};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!(
        "usage: pret-score [--games FILE] [--data DIR] [--out DIR] [--against DIR] [--from DIR] [--only NAME]... [--lift [--roms DIR]]"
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
    let mut lift_metrics = metrics(&mtext)?;
    if let Some(n) = lift_metrics.get_mut("lines") {
        *n = pret_score::all_lines(lift, *n)?;
    }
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
    let files = pret_score::sources(lift)?;
    let results = pret_score::results(&map, files.iter().map(String::as_str))?;
    let fns = fn_lines(files.iter().map(String::as_str));
    let heads = pret_score::lift_heads(files.iter().map(String::as_str));
    let lifted: Vec<leftovers::Func> = lift_functions(files.iter().map(String::as_str))
        .into_iter()
        .map(|(n, b)| leftovers::Func {
            head: heads.get(&n).cloned().unwrap_or_default(),
            name: n,
            body: b.join("\n"),
            file: String::new(),
        })
        .collect();
    let mut c = Vec::new();
    let mut sources = pret_score::kinds::Sources::new();
    let root = data.join(&g.decomp);
    for f in c_files(&root.join("src"))? {
        let text = read(&f)?;
        // The path the line notes give: from the decomp's root.
        let rel = f
            .strip_prefix(&root)
            .unwrap_or(&f)
            .to_string_lossy()
            .into_owned();
        c.extend(leftovers::c_definitions(&text, &rel));
        sources.insert(rel, text.lines().map(str::to_string).collect());
    }
    let mut leftovers = leftovers::score(&lifted, &c, &sources);
    let new_form = pret_score::new_form(lift);
    if new_form {
        let not = |k: &str| pret_score::KINDS_NOT_IN_NEW.contains(&k);
        leftovers.kinds.retain(|k, _| !not(k));
    }
    let noted = fns.len() as u64;
    let (median, worst) = match new_form {
        true => (0.0, vec![]),
        false => pret_score::worst(fns),
    };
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
        new_form,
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
        // The factory shares the generated crate with native-route. Standalone
        // runs (including just) keep invoking the checked-out lifter directly.
        let mut cmd = if let Some(wrapper) = std::env::var_os("GBAA_LIFT_WRAPPER") {
            let mut cmd = std::process::Command::new(wrapper);
            if let Some(state) = std::env::var_os("GBAA_LIFT_STATE") {
                cmd.arg("--state-dir").arg(state);
            }
            cmd.arg("score-lift");
            cmd
        } else {
            std::process::Command::new("scripts/lift")
        };
        cmd.arg(roms.join(&g.rom)).arg(&g.lift);
        if !g.holes.is_empty() && Path::new(&g.holes).exists() {
            cmd.arg("--holes").arg(&g.holes);
        }
        if let Some(list) = pret_score::forms(Path::new("."), &g.name) {
            cmd.arg("--forms").arg(list);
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
    let (mut out, mut against, mut from) = (None, None, None);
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
            "--roms" => roms = PathBuf::from(v),
            _ => return usage(),
        }
    }
    let commit = analysis::stamp::commit();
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
    ExitCode::SUCCESS
}
