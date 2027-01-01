//! ```text
//! gbaa-read facts ROM --facts DIR
//! gbaa-read print ROM [NAME..] [--facts DIR] [--values]
//! gbaa-read near ROM NAME [--facts DIR] [--count N]
//! gbaa-read stuck ROM [NAME..] [--facts DIR] [--count N]
//! gbaa-read check ROM [NAME..] [--facts DIR] [--level values|tree] [--runs N]
//! ```
//!
//! `facts` checks a folder of facts files (`docs/facts-file.md`): what in
//! them can't be read, with where, and what says otherwise than someone
//! trusted more. It fails if anything can't be read.
//!
//! `print` prints functions, by name or address (all, if none is named).
//! `near` prints a function
//! and its neighbours in the ROM (40 in all), each with the lines that call
//! it. `stuck` lists the things whose type
//! would clear most, each with what is read and written through it. `check` runs functions (all,
//! if none is named) beside the ARM code, and says of each that it agrees,
//! differs, had no run that could be compared, or wasn't converted.
//!
//! `--names DIR` is where the names files are, `$GBAA_DATA/names` if left
//! out.

use lifter::check::{Level, Said, all};
use lifter::game::Game;
use lifter::lift::{lift, text, values};
use lifter::{mem::Mem, print, stuck};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "gbaa-read facts|print|near|stuck|check ROM [NAME..] [--facts DIR]";

struct Args {
    words: Vec<String>,
    facts: Option<PathBuf>,
    names: PathBuf,
    values: bool,
    count: usize,
    level: Level,
    runs: usize,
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
        values: false,
        count: 40,
        level: Level::Tree,
        runs: 40,
    };
    let mut it = std::env::args().skip(1);
    while let Some(w) = it.next() {
        let mut next = || it.next().ok_or(format!("{w} what?"));
        let number = |s: String| s.parse().map_err(|_| format!("{s} is no number"));
        match w.as_str() {
            "--facts" => a.facts = Some(next()?.into()),
            "--names" => a.names = next()?.into(),
            "--values" => a.values = true,
            "--count" => a.count = number(next()?)?,
            "--runs" => a.runs = number(next()?)?,
            "--level" => {
                a.level = match next()?.as_str() {
                    "values" => Level::Values,
                    "tree" => Level::Tree,
                    l => return Err(format!("no level {l}")),
                }
            }
            _ if w.starts_with("--") => return Err(format!("no option {w}\n{USAGE}")),
            _ => a.words.push(w),
        }
    }
    Ok(a)
}

fn name(g: &Game, k: u32) -> String {
    g.name(k).unwrap_or(format!("f_{:08x}", k & !1))
}

fn facts(g: &Game) -> bool {
    for w in &g.wrong {
        println!("{w}");
    }
    for c in g.facts.clashes() {
        println!("{c}");
    }
    println!(
        "{} types, {} names, {} that can't be read, {} contradicted",
        g.facts.types().count(),
        g.facts.names().count(),
        g.wrong.len(),
        g.facts.clashes().count()
    );
    g.wrong.is_empty()
}

/// Every line that calls each function, by the function called.
fn callers(g: &Game, of: &BTreeSet<u32>) -> BTreeMap<u32, Vec<String>> {
    let all: Vec<(u32, String)> = (g.blocks.par_iter())
        .filter_map(|(&k, _)| Some((k, text(g, &lift(g, k).ok()?))))
        .flat_map_iter(|(k, t)| {
            let who = name(g, k);
            let call = |l: &str| {
                let hit = of.iter().filter(|&&c| {
                    let n = format!("{}(", print::safe(&name(g, c)));
                    l.match_indices(&n)
                        .any(|(i, _)| !l[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_'))
                });
                hit.map(|&c| (c, format!("{who}: {}", l.trim())))
                    .collect::<Vec<_>>()
            };
            // Not the function's own first line.
            t.lines().skip(1).flat_map(call).collect::<Vec<_>>()
        })
        .collect();
    let mut by: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    for (k, l) in all {
        by.entry(k).or_default().push(l);
    }
    by
}

fn near(g: &Game, k: u32, count: usize) {
    let keys: Vec<u32> = g.blocks.keys().copied().collect();
    let i = keys.iter().position(|&x| x == k).unwrap();
    let from = i
        .saturating_sub(count / 2)
        .min(keys.len().saturating_sub(count));
    let set: BTreeSet<u32> = keys.iter().skip(from).take(count).copied().collect();
    let calls = callers(g, &set);
    for &k in &set {
        show(g, k, false);
        let lines = calls.get(&k).map_or(&[][..], |v| v);
        for l in lines.iter().take(12) {
            println!("// called by {l}");
        }
        if lines.len() > 12 {
            println!("// and {} more", lines.len() - 12);
        }
        println!();
    }
}

fn show(g: &Game, k: u32, as_values: bool) {
    print!("{}", shown(g, k, as_values));
}

fn shown(g: &Game, k: u32, as_values: bool) -> String {
    let head = format!("// {:#010x}\n", k & !1);
    let r = if as_values {
        values(g, k).map(|f| f.text(&|k| g.name(k)))
    } else {
        lift(g, k).map(|l| text(g, &l))
    };
    match r {
        Ok(t) => head + &t,
        Err(e) => format!("{head}// {}: not converted: {e}\n", name(g, k)),
    }
}

/// What to find out next: the things with no type that most hangs on.
fn stuck(g: &Game, ks: &[u32], count: usize) {
    let each: Vec<_> = (ks.par_iter())
        .filter_map(|&k| Some(stuck::of(g, values(g, k).ok()?)))
        .collect();
    let mut by: BTreeMap<stuck::Ask, stuck::Uses> = BTreeMap::new();
    for (a, u) in each.into_iter().flatten() {
        by.entry(a).or_default().add(u);
    }
    let total: usize = by.values().map(|u| u.count).sum();
    let mut by: Vec<_> = by.into_iter().collect();
    by.sort_by_key(|x| std::cmp::Reverse(x.1.count));
    println!(
        "{total} places have no type; {} things would clear them",
        by.len()
    );
    for (a, u) in by.iter().take(count) {
        print!("{:6} in {:4} functions: {a}", u.count, u.functions.len());
        if !u.strides.is_empty() {
            print!("; elements of {:x?}", u.strides);
        }
        println!();
        let at: Vec<String> = (u.at.iter().take(48))
            .map(|(o, w)| {
                let w: Vec<String> = w.iter().map(|w| format!("u{}", 8 * w)).collect();
                let sign = if *o < 0 { "-" } else { "" };
                format!("{sign}{:#x} {}", o.unsigned_abs(), w.join("/"))
            })
            .collect();
        if !at.is_empty() {
            println!("         {}", at.join(", "));
        }
    }
}

fn check(g: &Game, ks: &[u32], a: &Args) -> bool {
    let mut n = [0; 4];
    let rs = all(g, ks, a.level, a.runs, &Mem::new(g.rom));
    for (k, s) in rs {
        let (i, say) = match s {
            Said::Agrees(_) => (0, String::new()),
            Said::Differs(d) => (1, format!("differs: {d}")),
            Said::NoRun(w) => (2, format!("no run compared: {w}")),
            Said::NotConverted(w) => (3, format!("not converted: {w}")),
        };
        n[i] += 1;
        if i > 0 {
            println!("{:#010x} {}: {say}", k & !1, name(g, k));
        }
    }
    println!(
        "{} functions: {} agree, {} differ, {} had no run to compare, {} not converted",
        ks.len(),
        n[0],
        n[1],
        n[2],
        n[3]
    );
    n[1] == 0
}

fn run() -> Result<bool, String> {
    let a = args()?;
    let [what, rom, rest @ ..] = &a.words[..] else {
        return Err(USAGE.into());
    };
    if let Some(d) = a.facts.as_ref().filter(|d| !d.is_dir()) {
        return Err(format!("{}: no such folder", d.display()));
    }
    let t = std::time::Instant::now();
    let mut g = Game::load(Path::new(rom), &a.names, a.facts.as_deref())?;
    let loaded = t.elapsed();
    let rounds = g.settle();
    eprintln!(
        "read in {loaded:.1?}, settled after {rounds} rounds, {:.1?}",
        t.elapsed()
    );
    let find = |n: &String| g.find(n).ok_or(format!("no function {n}"));
    let ks = rest.iter().map(find).collect::<Result<Vec<u32>, _>>()?;
    let every = || match &ks[..] {
        [] => g.blocks.keys().copied().collect(),
        ks => ks.to_vec(),
    };
    Ok(match (what.as_str(), &ks[..]) {
        ("facts", []) => facts(&g),
        ("print", _) => {
            let ks: Vec<u32> = every();
            let all: Vec<String> = ks.par_iter().map(|&k| shown(&g, k, a.values)).collect();
            all.iter().for_each(|t| print!("{t}"));
            true
        }
        ("near", [k]) => {
            near(&g, *k, a.count);
            true
        }
        ("stuck", _) => {
            stuck(&g, &every(), a.count);
            true
        }
        ("check", _) => check(&g, &every(), &a),
        _ => return Err(USAGE.into()),
    })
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
