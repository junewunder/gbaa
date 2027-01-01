//! `pret-gate [--kind KIND]... [--accept KIND=REASON]...
//! [--need fall|hold] [--metroid-flag N] [--base REV] [--data DIR] [--roms DIR]`: the pret-score gate a check
//! runs in a work tree (`gbaa pret-gate` in the harness, or `just pret-gate`;
//! the arithmetic is `pret_score::gate`).
//!
//! Measures Emerald's and Metroid's leftovers at HEAD (what `just
//! pret-score-ci` runs: pret-score and gbaa-lift built under the build
//! lock, then `pret-score --lift` under a 6 GB cap: both lifted afresh,
//! then scored), and gets the base's, the merge-base of
//! HEAD and origin/main (or REV), from a cache keyed by commit:
//! `$GBAA_DATA/pret-score-cache/<commit>/summary.toml`. A clean HEAD's
//! measurement goes into the cache too, so after a landing the new main
//! tip is the commit just measured and the next base hits. On a miss the
//! base is measured in a work tree of its own,
//! `$GBAA_DATA/pret-score-cache/base-tree` (its own `target`, `mods` linked
//! to the measuring tree's), one base at a time. If the external inputs change
//! the gate measures the games again. The factory shares the generated
//! crates with native routes through GBAA_LIFT_WRAPPER.
//!
//! Compares each game's total over KINDs (default: every leftover kind both
//! summaries count). Emerald's must fall (`--need fall`, the default: a
//! readability rule's unit) or not rise (`--need hold`: a unit whose card
//! measures something else, such as a native route or a build), with at
//! least as many functions matched to C either way. With a KIND given, no
//! other Emerald kind may rise by more than its margin
//! (`pret_score::gate::margin`), so clutter can't pass by moving from one
//! kind to another. `--accept KIND=REASON` lets that other kind rise, and
//! the row records the change and the reason. Metroid is held out: never a
//! failure, but a rise of more than N (default 100) is flagged in the row
//! for the owner. Each game's total is over its own kinds. Both sides are
//! given the list of functions in the new lifter's form that `mods` has now:
//! if it isn't the one on that repository's main, the message says so.
//!
//! Prints one tab-separated row and appends it to
//! `$WF_STATE_DIR/kept/pret-score-gate.tsv` (task and attempt from
//! `WF_TASK` and `WF_ATTEMPT`), or to `out/pret-score-gate.tsv` with task
//! and attempt empty when `WF_STATE_DIR` is unset. Exits 0 when Emerald
//! moved as needed, 1 when it didn't (the message names both games'
//! numbers and each kind that rose too far), 75 when a ROM is missing (it couldn't run here: not a verdict,
//! as `just unit`'s 75 and the harness's), 2 on misuse
//! or an error.

use pret_score::gate::{self, HELD_OUT, METROID_FLAG, Need, ROW_HEADER, Row, TUNED};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const GAMES: &str = "crates/pret-score/games.toml";

#[derive(Debug)]
enum Stop {
    /// A ROM is missing: no verdict (75).
    CouldNotRun(String),
    Error(String),
}

impl From<String> for Stop {
    fn from(e: String) -> Stop {
        Stop::Error(e)
    }
}

struct Args {
    kinds: Vec<String>,
    /// The other kinds that may rise past their margins, and why.
    accept: BTreeMap<String, String>,
    need: Need,
    metroid_flag: u64,
    base: Option<String>,
    data: PathBuf,
    roms: Option<PathBuf>,
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: pret-gate [--kind KIND]... [--accept KIND=REASON]... [--need fall|hold] [--metroid-flag N] [--base REV] [--data DIR] [--roms DIR]"
    );
    ExitCode::from(2)
}

fn parse() -> Option<Args> {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let mut a = Args {
        kinds: vec![],
        accept: BTreeMap::new(),
        need: Need::Fall,
        metroid_flag: METROID_FLAG,
        base: None,
        data: std::env::var_os("GBAA_DATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share/gbaa")),
        roms: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let v = it.next()?;
        match flag.as_str() {
            "--kind" => a.kinds.push(v),
            "--accept" => a.accept.extend([gate::parse_accept(&v)?]),
            "--need" => a.need = Need::parse(&v)?,
            "--metroid-flag" => a.metroid_flag = v.parse().ok()?,
            "--base" => a.base = Some(v),
            "--data" => a.data = PathBuf::from(v),
            "--roms" => a.roms = Some(PathBuf::from(v)),
            _ => return None,
        }
    }
    Some(a)
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
    } else {
        Err(format!(
            "git {} in {}: {}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&o.stderr).trim()
        ))
    }
}

/// The commit covers tracked code, config and the repository's maps. Count
/// every other file read by the lifter and scorer before trusting a summary.
/// An absent optional file and a present empty one must differ.
fn fingerprint(games_toml: &str, tree: &Path, a: &Args) -> Result<String, Stop> {
    let roms = a.roms.clone().unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("ROMs/gba")
    });
    let mut files = std::collections::BTreeSet::new();
    for game in gate::outside_inputs(games_toml)? {
        let rom = roms.join(game.rom);
        if !rom.is_file() {
            return Err(Stop::CouldNotRun(format!(
                "no {} ROM at {}",
                game.name,
                rom.display()
            )));
        }
        files.insert(rom);
        if !game.holes.is_empty() && tree.join(&game.holes).is_file() {
            files.insert(tree.join(game.holes));
        }
        files.extend(pret_score::forms_files(tree, &game.name)?);
        files.insert(a.data.join(game.map));
        files.extend(pret_score::c_files(&a.data.join(game.decomp).join("src"))?);
    }
    let names = a.data.join("names");
    if names.is_dir() {
        for entry in fs::read_dir(&names).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().is_some_and(|e| e == "toml") {
                files.insert(path);
            }
        }
    }
    for table in codegen::text::Table::all() {
        let path = a.data.join(&table.table);
        if path.is_file() {
            files.insert(path);
        }
    }
    let mut parts = Vec::new();
    for path in files {
        parts.push(
            path.strip_prefix(tree)
                .unwrap_or(&path)
                .as_os_str()
                .as_encoded_bytes()
                .to_vec(),
        );
        parts.push(fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?);
    }
    // A/B experiments must not read or replace the default score.
    for (name, value) in std::env::vars_os().collect::<std::collections::BTreeMap<_, _>>() {
        if name.as_encoded_bytes().starts_with(b"GBAA_")
            && !matches!(
                name.to_str(),
                Some(
                    "GBAA_LIFT_STATE" | "GBAA_LIFT_WRAPPER" | "GBAA_LIFT_TIMINGS" | "GBAA_BUILT_BY"
                )
            )
        {
            parts.push(name.into_encoded_bytes());
            parts.push(value.into_encoded_bytes());
        }
    }
    Ok(gate::fingerprint(parts.iter().map(Vec::as_slice)))
}

/// The cached summary of `commit`, when its fingerprint matches.
fn cached(cache: &Path, commit: &str, fp: &str) -> Option<String> {
    let dir = cache.join(commit);
    let have = fs::read_to_string(dir.join("fingerprint")).ok()?;
    (have.trim() == fp)
        .then(|| fs::read_to_string(dir.join("summary.toml")).ok())
        .flatten()
}

fn store(cache: &Path, commit: &str, fp: &str, summary: &str) -> Result<(), String> {
    let tmp = cache.join(format!("{commit}.tmp{}", std::process::id()));
    let dir = cache.join(commit);
    let w = |p: PathBuf, t: &str| fs::write(&p, t).map_err(|e| format!("{}: {e}", p.display()));
    fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    w(tmp.join("summary.toml"), summary)?;
    w(tmp.join("fingerprint"), fp)?;
    let _ = fs::remove_dir_all(&dir);
    fs::rename(&tmp, &dir).map_err(|e| format!("{}: {e}", dir.display()))
}

/// What `just pret-score-ci --out OUT` runs, in `tree`, without just:
/// pret-score and gbaa-lift built under the build lock
/// (`scripts/build-lock`, 6 jobs), then `pret-score --lift` under a 6 GB
/// memory cap of its own (none when FACTORY_CAPPED_IN says the caller's
/// scope caps it, or off Linux). Gives the summary's text.
fn measure(tree: &Path, out: &Path, a: &Args) -> Result<String, Stop> {
    let _ = fs::remove_dir_all(out);
    // As the harness's own builds of this tree, or each undoes the other's.
    let built_by = std::env::var_os("GBAA_BUILT_BY")
        .map(PathBuf::from)
        .filter(|path| path != tree && fs::canonicalize(path).ok() == fs::canonicalize(tree).ok());
    let build = |words: &[&str]| {
        let mut build = Command::new(tree.join("scripts/build-lock"));
        build
            .current_dir(tree)
            .env("CARGO_BUILD_JOBS", "6")
            .arg("cargo");
        if let Some(path) = &built_by {
            build.arg("--config").arg(path.join(".cargo/config.toml"));
        }
        let built = build
            .arg("build")
            .arg("--manifest-path")
            .arg(built_by.as_deref().unwrap_or(tree).join("Cargo.toml"))
            .args(["-q", "--release"])
            .args(words)
            .status()
            .map_err(|e| format!("building pret-score in {}: {e}", tree.display()))?;
        match built.success() {
            true => Ok(()),
            false => Err(Stop::Error(format!(
                "building {} in {} failed ({built})",
                words.join(" "),
                tree.display()
            ))),
        }
    };
    let both = ["--bin", "pret-score", "--bin", "gbaa-lift"];
    build(&[&["-p", "pret-score", "-p", "codegen"], &both[..]].concat())?;
    if [TUNED, HELD_OUT]
        .iter()
        .any(|g| pret_score::forms(tree, g).is_some())
    {
        build(&["-p", "lifter", "--bin", "gbaa-read"])?;
    }
    let score = tree.join("target/release/pret-score");
    let uncapped = std::env::var_os("FACTORY_CAPPED_IN").is_some_and(|v| !v.is_empty())
        || !cfg!(target_os = "linux");
    let mut cmd = if uncapped {
        Command::new(&score)
    } else {
        let mut scope = Command::new("systemd-run");
        scope
            .args(["--user", "--scope", "-q", "-p", "MemorySwapMax=0", "-p"])
            .arg("MemoryMax=6G")
            .arg(&score);
        scope
    };
    cmd.current_dir(tree)
        .env("GBAA_DATA", &a.data)
        .arg("--data")
        .arg(&a.data)
        .args(["--lift", "--only", TUNED, "--only", HELD_OUT, "--out"])
        .arg(out);
    if let Some(r) = &a.roms {
        cmd.arg("--roms").arg(r);
    }
    println!(
        "pret-gate: measuring {} (pret-score --lift)",
        tree.display()
    );
    let st = cmd
        .status()
        .map_err(|e| format!("pret-score --lift: {e}"))?;
    if st.code() == Some(79) {
        return Err(Stop::CouldNotRun(format!(
            "pret-score-ci couldn't run in {}: a ROM is missing",
            tree.display()
        )));
    }
    if !st.success() {
        return Err(Stop::Error(format!(
            "pret-score --lift in {} failed ({st})",
            tree.display()
        )));
    }
    let p = out.join("summary.toml");
    Ok(fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?)
}

/// The base's summary: cached, or measured in the base tree under the
/// cache's lock (one base at a time; a waiter finds it cached after).
fn base_summary(here: &Path, base: &str, cache: &Path, a: &Args) -> Result<String, Stop> {
    let games = git(here, &["show", &format!("{base}:{GAMES}")])?;
    let fp = fingerprint(&games, here, a)?;
    if let Some(s) = cached(cache, base, &fp) {
        println!("pret-gate: the base {base} is cached");
        return Ok(s);
    }
    let lock_path = cache.join("base.lock");
    let lock = File::create(&lock_path).map_err(|e| format!("{}: {e}", lock_path.display()))?;
    lock.lock()
        .map_err(|e| format!("{}: {e}", lock_path.display()))?;
    if let Some(s) = cached(cache, base, &fp) {
        return Ok(s);
    }
    let tree = cache.join("base-tree");
    if tree.join(".git").exists() {
        git(&tree, &["checkout", "-q", "--detach", "--force", base])?;
    } else {
        git(here, &["worktree", "prune"])?;
        let t = tree.to_string_lossy().into_owned();
        git(here, &["worktree", "add", "-q", "--detach", &t, base])?;
    }
    link_mods(here, &tree)?;
    let out = cache.join(format!("{base}.out"));
    let summary = measure(&tree, &out, a)?;
    store(cache, base, &fp, &summary)?;
    let _ = fs::remove_dir_all(&out);
    Ok(summary)
}

/// The base tree outlives the tree that made it, and each tree may have a
/// `mods` of its own: the link follows the one that measures.
fn link_mods(here: &Path, tree: &Path) -> Result<(), String> {
    let mods = tree.join("mods");
    let io = |e: std::io::Error| format!("{}: {e}", mods.display());
    if fs::symlink_metadata(&mods).is_ok_and(|m| m.is_symlink()) {
        fs::remove_file(&mods).map_err(io)?;
    }
    match fs::canonicalize(here.join("mods")) {
        Ok(from) if fs::symlink_metadata(&mods).is_err() => {
            std::os::unix::fs::symlink(from, &mods).map_err(io)
        }
        _ => Ok(()),
    }
}

/// What is to be said of `game`'s list of functions in the new lifter's form
/// and of the facts beside it: they are in `mods`, whose own merge-base with
/// its origin/main is the base's.
fn list(here: &Path, game: &str) -> Vec<String> {
    let mods = here.join("mods");
    let now = fs::read_to_string(mods.join(game).join("forms.txt")).ok();
    let base = git(&mods, &["rev-parse", "--show-toplevel"])
        // A folder that is no repository of its own is in this one.
        .and_then(
            |top| match fs::canonicalize(&mods).ok() == Some(top.into()) {
                true => git(&mods, &["merge-base", "HEAD", "origin/main"]),
                false => Err("mods is no repository".into()),
            },
        );
    let said = base.and_then(|base| {
        let at = format!("{game}/forms.txt");
        let was = match git(&mods, &["ls-tree", "--name-only", &base, &at])?.is_empty() {
            true => None,
            false => Some(git(&mods, &["show", &format!("{base}:{at}")])?),
        };
        let list = gate::list_changed(game, was.as_deref(), now.as_deref().map(str::trim));
        // Without a list nobody reads them.
        let facts = match now {
            Some(_) => gate::facts_changed(game, facts(&mods, &base, game)?),
            None => None,
        };
        Ok(list.into_iter().chain(facts).collect())
    });
    said.unwrap_or_else(|why| {
        let say = |_| {
            format!("whether mods/{game}/forms.txt or the facts beside it changed isn't known ({why}): both sides were given these")
        };
        now.map(say).into_iter().collect()
    })
}

/// How many of `game`'s facts files aren't as they are at `base`.
fn facts(mods: &Path, base: &str, game: &str) -> Result<usize, String> {
    let dir = format!("{game}/facts");
    let is = |f: &str| f.ends_with(".toml");
    let mut now = BTreeSet::new();
    for f in fs::read_dir(mods.join(&dir)).into_iter().flatten() {
        let f = f.map_err(|e| format!("{dir}: {e}"))?.file_name();
        let at = format!("{dir}/{}", f.to_string_lossy());
        if is(&at) {
            now.insert((git(mods, &["hash-object", "--", &at])?, at));
        }
    }
    // MODE blob HASH\tPATH
    let was = git(mods, &["ls-tree", base, &format!("{dir}/")])?;
    let was = was.lines().filter_map(|l| {
        let (of, at) = l.split_once('\t')?;
        is(at).then_some((of.rsplit(' ').next()?.to_string(), at.to_string()))
    });
    let changed = was.collect::<BTreeSet<_>>();
    let changed = changed.symmetric_difference(&now);
    Ok(changed.map(|(_, at)| at).collect::<BTreeSet<_>>().len())
}

fn now() -> String {
    Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn append_row(line: &str) -> Result<PathBuf, String> {
    let dir = match std::env::var_os("WF_STATE_DIR") {
        Some(s) => PathBuf::from(s).join("kept"),
        None => PathBuf::from("out"),
    };
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let p = dir.join("pret-score-gate.tsv");
    let old = match fs::read_to_string(&p) {
        Ok(rows) => rows,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", p.display())),
    };
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&p)
        .map_err(|e| format!("{}: {e}", p.display()))?;
    let mut text = String::new();
    if gate::needs_header(&old) {
        text += ROW_HEADER;
        text += "\n";
    }
    text += line;
    text += "\n";
    f.write_all(text.as_bytes())
        .map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(p)
}

fn run(a: &Args) -> Result<bool, Stop> {
    let here = PathBuf::from(git(Path::new("."), &["rev-parse", "--show-toplevel"])?);
    let head = git(&here, &["rev-parse", "HEAD"])?;
    let dirty = !git(&here, &["status", "--porcelain"])?.is_empty();
    let base = match &a.base {
        Some(r) => git(&here, &["rev-parse", &format!("{r}^{{commit}}")])?,
        None => git(&here, &["merge-base", "HEAD", "origin/main"])?,
    };
    let cache = a.data.join("pret-score-cache");
    fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;

    let games = fs::read_to_string(here.join(GAMES)).map_err(|e| format!("{GAMES}: {e}"))?;
    let fp = fingerprint(&games, &here, a)?;
    let head_summary = match (!dirty).then(|| cached(&cache, &head, &fp)).flatten() {
        Some(s) => {
            println!("pret-gate: HEAD {head} is cached");
            s
        }
        None => {
            let s = measure(&here, &here.join("out/pret-gate/head"), a)?;
            if dirty {
                println!("pret-gate: HEAD has changes not committed: not cached");
            } else {
                store(&cache, &head, &fp, &s)?;
            }
            s
        }
    };
    let base_summary = if base == head && !dirty {
        head_summary.clone()
    } else {
        base_summary(&here, &base, &cache, a)?
    };

    let b = gate::kind_totals(&base_summary).map_err(|e| format!("the base's summary: {e}"))?;
    let h = gate::kind_totals(&head_summary).map_err(|e| format!("HEAD's summary: {e}"))?;
    for game in [TUNED, HELD_OUT] {
        let before = b
            .get(game)
            .ok_or(format!("base summary has no game {game}"))?;
        let after = h
            .get(game)
            .ok_or(format!("HEAD summary has no game {game}"))?;
        println!("{}", gate::changes(game, before, after));
    }
    let ((eb, eh, kinds), (mb, mh, _)) = gate::both(&b, &h, &a.kinds)?;
    let side = gate::side_effects(&b[TUNED].kinds, &h[TUNED].kinds, &a.kinds, &a.accept)?;
    let kinds = if a.kinds.is_empty() {
        String::from("all")
    } else {
        kinds.join("+")
    };
    let mut v = gate::verdict(
        a.need,
        (eb, eh),
        (mb, mh),
        (b[TUNED].matched, h[TUNED].matched),
        a.metroid_flag,
        &kinds,
        &side,
    );
    for said in [TUNED, HELD_OUT].iter().flat_map(|g| list(&here, g)) {
        v.message += &format!(". {said}");
    }
    let task = std::env::var("WF_TASK").unwrap_or_default();
    let attempt = std::env::var("WF_ATTEMPT").unwrap_or_default();
    let commit = if dirty { format!("{head}-dirty") } else { head };
    let line = Row {
        time: &now(),
        task: &task,
        attempt: &attempt,
        commit: &commit,
        base: &base,
        kinds: &kinds,
        need: a.need,
        emerald: (eb, eh),
        metroid: (mb, mh),
        verdict: &v,
        side: &side,
    }
    .line();
    let p = append_row(&line)?;
    println!("{ROW_HEADER}\n{line}");
    println!("pret-gate: {} (row in {})", v.message, p.display());
    Ok(v.pass)
}

fn main() -> ExitCode {
    let Some(a) = parse() else {
        return usage();
    };
    match run(&a) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(Stop::CouldNotRun(e)) => {
            eprintln!("pret-gate: {e}");
            ExitCode::from(75)
        }
        Err(Stop::Error(e)) => {
            eprintln!("pret-gate: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_base_reads_the_mods_of_the_tree_that_measures() {
        let dir = std::env::temp_dir().join(format!("pret-gate-mods-{}", std::process::id()));
        let base = dir.join("base");
        fs::create_dir_all(&base).unwrap();
        for unit in ["one", "two"] {
            let here = dir.join(unit);
            fs::create_dir_all(here.join("mods")).unwrap();
            fs::write(here.join("mods/holes.toml"), unit).unwrap();
            link_mods(&here, &base).unwrap();
            assert_eq!(
                fs::read_to_string(base.join("mods/holes.toml")).unwrap(),
                unit
            );
            fs::remove_dir_all(here).unwrap();
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_list_is_held_against_the_one_on_mods_main() {
        let here = std::env::temp_dir().join(format!("pret-gate-list-{}", std::process::id()));
        let mods = here.join("mods");
        fs::create_dir_all(mods.join("g")).unwrap();
        assert!(list(&here, "g").is_empty());
        let put = |text: &str| fs::write(mods.join("g/forms.txt"), text).unwrap();
        put("0x08000000 A: new\n");
        assert!(list(&here, "g")[0].contains("isn't known"));
        for args in [
            &["init", "-q"][..],
            &["add", "."],
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "a",
            ],
            &["update-ref", "refs/remotes/origin/main", "HEAD"],
        ] {
            git(&mods, args).unwrap();
        }
        assert!(list(&here, "g").is_empty());
        put("0x08000000 A: new\n0x08000010 B: new\n");
        assert!(list(&here, "g")[0].contains("CHANGED (1 "));
        // The facts beside it: one more, which git needn't know, another
        // than on main, and one that is gone. No other file is one.
        put("0x08000000 A: new\n");
        fs::create_dir_all(mods.join("g/facts")).unwrap();
        let fact = |f: &str, text: &str| fs::write(mods.join("g/facts").join(f), text).unwrap();
        fact("notes.md", "a");
        assert!(list(&here, "g").is_empty());
        fact("a.toml", "a");
        fact("b.toml", "b");
        let said = list(&here, "g");
        assert!(said.len() == 1 && said[0].contains("2 files"), "{said:?}");
        let commit = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "b",
        ];
        for args in [
            &["add", "."][..],
            &commit,
            &["update-ref", "refs/remotes/origin/main", "HEAD"],
        ] {
            git(&mods, args).unwrap();
        }
        assert!(list(&here, "g").is_empty());
        fact("a.toml", "other");
        assert!(list(&here, "g")[0].contains("1 file "));
        fs::remove_file(mods.join("g/facts/b.toml")).unwrap();
        assert!(list(&here, "g")[0].contains("2 files"));
        fs::remove_dir_all(here).unwrap();
    }

    #[test]
    fn changes_outside_git_invalidate_a_summary() {
        let dir = std::env::temp_dir().join(format!("pret-gate-inputs-{}", std::process::id()));
        let args = Args {
            kinds: vec![],
            accept: BTreeMap::new(),
            need: Need::Hold,
            metroid_flag: METROID_FLAG,
            base: None,
            data: dir.join("data"),
            roms: Some(dir.join("roms")),
        };
        let games = r#"
[[game]]
name = "test"
rom = "test.gba"
lift = "out/lift-test"
holes = "mods/test/holes.toml"
map = "names/test.toml"
decomp = "test"
"#;
        let inputs = [
            "roms/test.gba",
            "mods/test/holes.toml",
            "mods/test/forms.txt",
            "mods/test/facts/a.toml",
            "data/names/test.toml",
            "data/names/extra.toml",
            "data/test/src/example.c",
        ];
        for file in inputs {
            let path = dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "original").unwrap();
        }
        let expected = fingerprint(games, &dir, &args).unwrap();
        for file in inputs {
            fs::write(dir.join(file), "changed").unwrap();
            assert_ne!(fingerprint(games, &dir, &args).unwrap(), expected, "{file}");
            fs::write(dir.join(file), "original").unwrap();
        }
        fs::remove_file(dir.join("roms/test.gba")).unwrap();
        assert!(matches!(
            fingerprint(games, &dir, &args),
            Err(Stop::CouldNotRun(_))
        ));
        fs::remove_dir_all(dir).unwrap();
    }
}
