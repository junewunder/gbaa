//! ```text
//! gbaa-read facts ROM --facts DIR
//! gbaa-read print ROM [NAME..] [--facts DIR] [--values]
//! gbaa-read near ROM NAME [--facts DIR] [--count N]
//! gbaa-read stuck ROM [NAME..] [--facts DIR] [--count N]
//! gbaa-read forms ROM [NAME..] --out FILE [--facts DIR] [--runs N] [--holes FILE] [--text FILE]
//! gbaa-read crate ROM [NAME..] --out DIR [--facts DIR] [--hand FILE] [--name NAME]
//! gbaa-read bridge ROM --forms FILE --out DIR [--facts DIR] [--holes FILE]
//! gbaa-read check ROM [NAME..] [--facts DIR] [--level values|tree] [--runs N] [--unreached]
//! gbaa-read text ROM [NAME..] --out FILE [--facts DIR] [--runs N]
//! gbaa-read faults ROM [NAME..] [--facts DIR] [--runs N] [--count N]
//! ```
//!
//! `facts` checks a folder of facts files (`docs/facts-file.md`): what in
//! them can't be read, with where, and what says otherwise than someone
//! trusted more. It fails if anything can't be read.
//!
//! `print` prints functions, by name or address (all, if none is named).
//! What the facts say their structs, fields and globals are for comes first.
//! `near` prints a function
//! and its neighbours in the ROM (40 in all), each with the lines that call
//! it. The printed game is kept (see below), so only the
//! first to ask after an edit waits for that. On top of each function is what
//! `check` says of it: only those shown are checked, and what was said of them
//! is kept too. `stuck` lists the things whose type
//! would clear most, each with what is read and written through it. `check` runs functions (all,
//! if none is named) beside the ARM code, and says of each that it agrees,
//! agrees if a fact its code doesn't show is right (and which), differs, had
//! no run that could be compared, or wasn't converted. A print that says
//! something else than what was run is a fault too: a name that stands for
//! two things in one function, a place that is elsewhere by its types.
//! The line says how many runs that rests on, whether any got to the end, and
//! which functions it calls don't agree themselves; those that just agree
//! are only counted, unless 20 or fewer are named.
//! What the runs don't get to isn't checked: it counts the functions with
//! such code, or a way out of a branch that none took, and `--unreached` lists where. `faults` says how good that is:
//! it puts faults of the kinds a lifter makes into functions, `--count` of
//! each kind, and counts those `check` lets pass.
//!
//! `crate` writes functions (all, if none is named) as a Rust crate that
//! says what they name (`whole.rs`), and lists what they call that isn't in
//! it; and around it the program that plays the game (`program.rs`).
//! `--hand` has functions written by hand in Rust, for those of a print's
//! that no print can have; `--name` is the program's name. It is the game's code: keep it in `out/`.
//!
//! `text` has the compiler build what `crate` writes and runs each function of
//! it beside the tree that `check` holds to the ARM code, on the same inputs
//! (`text.rs`). FILE gets a line a function: its address, a digest of its
//! print, and `same`,
//! `differs: why` or `unseen: why`. The crates it builds are in
//! `out/text/`.
//!
//! `forms` checks functions and writes which of them a build can take from
//! here, a line each, and why the rest stay in today's form (`forms.rs`).
//! `--holes` is the game's holes file, which says what that form passes, and
//! `--text` what `text` wrote: a function whose text differs stays, and one
//! whose print is no longer the one that was run. The list starts with a
//! digest of the facts it was made with, and each that is taken has the
//! digest of the print that was run, or `unrun` without `--text`.
//!
//! `bridge` writes the crate of those that `forms` took, with what a lift of
//! today's (`gbaa-lift --replace DIR/standins.toml`) needs to call them
//! (`bridge.rs`; `scripts/lift`). It checks them again, and says which of the
//! list no longer pass and why, also those whose print is another than the
//! one that was run, or that nobody ran: those stay in today's form. `--holes`
//! is as for `forms`. The facts are those in `facts/` beside the list, if nothing
//! else is said; a list made without any is refused where there are some, and
//! the other way round.
//!
//! `--names DIR` is where the names files are, `$GBAA_DATA/names` if left
//! out.
//!
//! # What is kept
//!
//! `just read ARGS` builds this and runs it, from any work tree of a checkout
//! that has the factory, and then nothing is worked out twice: the factory's
//! cache has it, for everyone, and who asks for what someone is making waits
//! for it. Without a factory all is computed, and `--no-cache` does that too.
//!
//! - What a command gives, for the same program, ROM, names, facts and
//!   options. (Not `text`, which goes by what the compiler builds, nor
//!   `print --values`.)
//! - The printed game, for the same program, ROM, names and facts.
//! - What `check` says of a function, for the same function and the same
//!   check: an edit of a rule, of the printer or of a fact has only those
//!   functions checked again that come out otherwise (`verdicts.rs`,
//!   `view.rs`).
//! - Where a ROM's code is (`gbaa-lift`'s too).
//!
//! Each file says what its key has and why that is all.

use codegen::names::{files_for, sha1_hex};
use lifter::check::{Level, Said};
use lifter::forms::{Form, Told, print_of};
use lifter::game::Game;
use lifter::lift::{lift, text, values};
use lifter::{
    book::{Book, Page},
    faults,
    kept::{self, Few, Key},
    mem::Mem,
    stuck, verdicts,
    whole::Crate,
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "gbaa-read facts|print|near|stuck|check|text|faults|forms|crate|bridge ROM [NAME..] [--facts DIR] [--no-cache], or --help";

struct Args {
    words: Vec<String>,
    facts: Option<PathBuf>,
    names: PathBuf,
    values: bool,
    count: usize,
    level: Level,
    runs: Option<usize>,
    unreached: bool,
    out: Option<PathBuf>,
    forms: Option<PathBuf>,
    holes: Option<PathBuf>,
    text: Option<PathBuf>,
    hand: Option<PathBuf>,
    name: String,
}

impl Args {
    fn runs(&self) -> usize {
        self.runs.unwrap_or(40)
    }
}

fn args(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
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
        runs: None,
        unreached: false,
        out: None,
        forms: None,
        holes: None,
        text: None,
        hand: None,
        name: lifter::program::NAME.into(),
    };
    while let Some(w) = it.next() {
        let mut next = || it.next().ok_or(format!("{w} what?"));
        let number = |s: String| s.parse().map_err(|_| format!("{s} is no number"));
        match w.as_str() {
            "--facts" => a.facts = Some(next()?.into()),
            "--out" => a.out = Some(next()?.into()),
            "--forms" => a.forms = Some(next()?.into()),
            "--text" => a.text = Some(next()?.into()),
            "--holes" => a.holes = Some(next()?.into()),
            "--hand" => a.hand = Some(next()?.into()),
            "--name" => a.name = next()?,
            "--names" => a.names = next()?.into(),
            "--values" => a.values = true,
            "--help" => {
                let doc = include_str!("main.rs").lines();
                for l in doc.map_while(|l| l.strip_prefix("//!")) {
                    println!("{}", l.strip_prefix(' ').unwrap_or(l));
                }
                std::process::exit(0);
            }
            "--no-cache" => codegen::pass_cache::off(),
            "--unreached" => a.unreached = true,
            "--count" => a.count = number(next()?)?,
            "--runs" => a.runs = Some(number(next()?)?),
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

fn game(rom: &Path, a: &Args) -> Result<Game, String> {
    let t = std::time::Instant::now();
    let mut g = Game::load(rom, &a.names, a.facts.as_deref())?;
    let loaded = t.elapsed();
    let rounds = g.settle();
    let lost = lifter::astray::astray(&g);
    g.wrong.extend(lost);
    eprintln!(
        "read in {loaded:.1?}, settled after {rounds} rounds, {:.1?}",
        t.elapsed()
    );
    Ok(g)
}

fn facts(g: &Game, to: &mut String) -> bool {
    for w in &g.wrong {
        let _ = writeln!(to, "{w}");
    }
    for c in g.facts.clashes() {
        let _ = writeln!(to, "{c}");
    }
    let theirs = lifter::astray::theirs(g);
    for c in &theirs {
        let _ = writeln!(to, "{c}");
    }
    let _ = writeln!(
        to,
        "{} types, {} names, {} that can't be read, {} contradicted",
        g.facts.types().count(),
        g.facts.names().count(),
        g.wrong.len(),
        g.facts.clashes().count() + theirs.len()
    );
    g.wrong.is_empty()
}

/// All that this program makes anything of, in one word: itself, the ROM,
/// the names and the facts.
fn given(rom: &Path, a: &Args) -> Result<Key, String> {
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
    let mut all = vec![];
    all.push(read(&std::env::current_exe().map_err(|e| e.to_string())?)?);
    let game = read(rom)?;
    let sha = sha1_hex(&game);
    all.push(game.clone());
    for f in files_for(&a.names, &sha).map_err(|e| e.to_string())? {
        all.push(read(&f)?);
    }
    if let Some(d) = &a.facts {
        let d = std::fs::read_dir(d).map_err(|e| e.to_string())?;
        let mut d: Vec<PathBuf> = d.filter_map(|e| Some(e.ok()?.path())).collect();
        d.retain(|p| p.extension().is_some_and(|e| e == "toml"));
        d.sort();
        for f in d {
            // What is wrong in one is told with its name.
            all.push(
                f.file_name()
                    .unwrap_or_default()
                    .as_encoded_bytes()
                    .to_vec(),
            );
            all.push(read(&f)?);
        }
    }
    Ok(verdicts::of(&all))
}

/// What a command gives: what it says, whether all is well, and its files.
/// Where it writes them to is `{out}` in what it says.
#[derive(Default, Serialize, Deserialize)]
struct Output {
    said: String,
    fine: bool,
    files: BTreeMap<String, String>,
}

/// The files a command is given besides the game: what is in each.
struct Beside {
    holes: Option<String>,
    text: Option<String>,
    forms: Option<String>,
    /// Which facts there are ([`lifter::forms::facts_of`]).
    facts: String,
}

impl Beside {
    fn read(a: &Args) -> Result<Beside, String> {
        let of = |p: &Option<PathBuf>| {
            let Some(p) = p else { return Ok(None) };
            let t = std::fs::read_to_string(p);
            t.map(Some).map_err(|e| format!("{}: {e}", p.display()))
        };
        Ok(Beside {
            holes: of(&a.holes)?,
            text: of(&a.text)?,
            forms: of(&a.forms)?,
            facts: lifter::forms::facts_of(a.facts.as_deref()).map_err(|e| e.to_string())?,
        })
    }
}

/// What a command gives goes by: what the game does (`game`, by [`given`]),
/// the command with its names and options, and the files it is given.
fn asks(a: &Args, game: Key, b: &Beside) -> Key {
    let Args {
        words,
        // In `game`; `b` has which files they are.
        facts: _,
        names: _,
        // No command that is kept.
        values: _,
        count,
        level,
        runs,
        unreached,
        // Not in what is kept: where a file is is put in when it is shown.
        out: _,
        // What is in them is in `b`.
        forms: _,
        holes: _,
        text: _,
        // Goes as it is beside what is kept.
        hand: _,
        name,
    } = a;
    let Beside {
        holes,
        text,
        forms,
        facts,
    } = b;
    // Where the ROM is doesn't count; it is in `game`.
    let asked = (
        &words[..1],
        &words[2..],
        count,
        level,
        runs,
        unreached,
        name,
    );
    verdicts::of(&(game, asked, holes, text, forms, facts, guest()))
}

/// What `make` gives for what `key` asks ([`asks`]), kept for as long as that
/// stays the same.
fn output(key: Key, make: impl FnOnce() -> Result<Output, String>) -> Result<Output, String> {
    let shelf = format!("outputs/{}", verdicts::name(&key));
    let mut make = Some(make);
    let mut all = kept::get(&shelf, &[key], Few::Wait, &mut |_| {
        Ok(vec![make.take().ok_or("it couldn't be kept")?()?])
    })?;
    all.remove(&key).ok_or("no output".into())
}

/// The game, if it is still what `key` was made of.
fn same_game(rom: &Path, a: &Args, key: Key) -> Result<Game, String> {
    let g = game(rom, a)?;
    // Someone edited the facts while they were read.
    if given(rom, a)? != key {
        return Err("the facts changed meanwhile: ask again".into());
    }
    Ok(g)
}

/// The whole game printed, kept for as long as nothing it is made of
/// changes, with what the check says on top of each page that `shown` picks.
fn book(
    rom: &Path,
    a: &Args,
    shown: impl FnOnce(&Book) -> Result<Vec<usize>, String>,
) -> Result<(Book, Vec<usize>), String> {
    let key = given(rom, a)?;
    let mut g = None;
    let shelf = format!("printed/{}", verdicts::name(&key));
    let mut b = kept::get(&shelf, &[key], Few::Wait, &mut |_| {
        let g = g.insert(same_game(rom, a, key)?);
        let t = std::time::Instant::now();
        let b = Book::print(g);
        eprintln!("printed in {:.1?}", t.elapsed());
        Ok(vec![b])
    })?;
    let mut b = b.remove(&key).ok_or("no book")?;
    let at = shown(&b)?;
    verdicts::head(&mut b, &at, &mut g, || same_game(rom, a, key))?;
    Ok((b, at))
}

/// What the things these functions use are for, once for them all.
fn uses<'a>(pages: impl Iterator<Item = &'a Page>) {
    let all: BTreeSet<&String> = pages.flat_map(|p| &p.uses).collect();
    for u in &all {
        println!("// {u}");
    }
    if !all.is_empty() {
        println!();
    }
}

/// The `count` pages around page `i`.
fn around(b: &Book, i: usize, count: usize) -> Vec<usize> {
    let from = i.saturating_sub(count / 2);
    let from = from.min(b.pages.len().saturating_sub(count));
    (from..b.pages.len()).take(count).collect()
}

fn near(b: &Book, at: &[usize]) {
    let calls = b.calls();
    let pages = || at.iter().map(|&i| &b.pages[i]);
    uses(pages());
    for p in pages() {
        println!("// {:#010x}", p.at);
        print!("{}", p.text);
        let lines = &calls[p.name.as_str()];
        if lines.is_empty() {
            println!("// called by nothing seen: through a pointer, or never");
        }
        for (who, l) in lines.iter().take(12) {
            println!("// called by {who}: {l}");
        }
        if lines.len() > 12 {
            println!("// and {} more", lines.len() - 12);
        }
        println!();
    }
}

/// What to find out next: the things with no type that most hangs on.
fn stuck(g: &Game, ks: &[u32], count: usize, to: &mut String) {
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
    let _ = writeln!(
        to,
        "{total} places have no type; {} things would clear them",
        by.len()
    );
    for (a, u) in by.iter().take(count) {
        let _ = write!(
            to,
            "{:6} in {:4} functions: {a}",
            u.count,
            u.functions.len()
        );
        if !u.strides.is_empty() {
            let _ = write!(to, "; elements of {:x?}", u.strides);
        }
        let _ = writeln!(to);
        let at: Vec<String> = (u.at.iter().take(48))
            .map(|(o, w)| {
                let w: Vec<String> = w.iter().map(|w| format!("u{}", 8 * w)).collect();
                let sign = if *o < 0 { "-" } else { "" };
                format!("{sign}{:#x} {}", o.unsigned_abs(), w.join("/"))
            })
            .collect();
        if !at.is_empty() {
            let _ = writeln!(to, "         {}", at.join(", "));
        }
    }
}

/// Where a print says something else than the tree, which is what was run:
/// a name that stands for two things, or a place that is elsewhere by the
/// types declared.
fn misprints(g: &Game, ks: &[u32], to: &mut String) -> bool {
    let of = |&k: &u32| {
        let two = lift(g, k).map_or(Default::default(), |l| text(g, &l).faults);
        two.into_iter().map(move |t| (k, t))
    };
    let all: Vec<(u32, String)> = ks.par_iter().flat_map_iter(of).collect();
    for (k, t) in &all {
        let _ = writeln!(to, "{:#010x} {}: {t}", k & !1, name(g, *k));
    }
    all.is_empty()
}

fn check(g: &Game, ks: &[u32], a: &Args, to: &mut String) -> bool {
    let mut n = [0; 5];
    let (mut partly, mut short, mut resting) = (0, 0, 0);
    let few = ks.len() <= 20;
    for (k, s) in verdicts::all(g, ks, a.level, a.runs()) {
        let (i, v) = match &s {
            Said::Agrees(v) => (0, Some(v)),
            Said::AgreesIf(v) => (4, Some(v)),
            Said::Differs(_) => (1, None),
            Said::NoRun(_) => (2, None),
            Said::NotConverted(_) => (3, None),
        };
        n[i] += 1;
        let part = v.is_some_and(|v| !v.whole());
        partly += part as usize;
        short += v.is_some_and(|v| v.runs == 0 && v.ends) as usize;
        resting += v.is_some_and(|v| !v.rests.is_empty()) as usize;
        if few || i > 0 || a.unreached && part {
            let _ = writeln!(
                to,
                "{:#010x} {}: {}",
                k & !1,
                name(g, k),
                s.line(&|k| name(g, k))
            );
        }
    }
    let how = if a.unreached || partly == 0 || few {
        ""
    } else {
        " (--unreached lists it)"
    };
    let _ = writeln!(
        to,
        "of those that agree, {partly} have code no compared run reached or a way out of a branch none took{how}, {short} an end none got to, and {resting} call one that doesn't agree itself"
    );
    let _ = writeln!(
        to,
        "{} functions: {} agree, {} agree if a fact is right, {} differ, {} had no run to compare, {} not converted",
        ks.len(),
        n[0],
        n[4],
        n[1],
        n[2],
        n[3]
    );
    n[1] == 0
}

/// What a holes file of today's lift says of places in the code.
fn holes(t: &str) -> Result<Told, String> {
    let t: toml::Table = t.parse().map_err(|e| format!("--holes: {e}"))?;
    let all = |kind: &str| t.get(kind).and_then(|t| t.as_array()).into_iter().flatten();
    let at = |a: &toml::Value| Some(a.as_integer()? as u32);
    let sites = all("takes").filter_map(|t| t.get("sites")?.as_array());
    Ok(Told {
        passes: sites.flatten().filter_map(at).collect(),
        open: all("open_bus").filter_map(|t| at(t.get("at")?)).collect(),
        standins: (all("standin"))
            .filter_map(|t| {
                let code = t.get("code").and_then(|c| c.as_str());
                Some((at(t.get("entry")?)?, code.and_then(lifter::forms::reads_of)))
            })
            .collect(),
        lr: (all("standin").filter(|t| t.get("lr").and_then(|x| x.as_bool()) == Some(true)))
            .filter_map(|t| at(t.get("entry")?))
            .collect(),
        ..Told::default()
    })
}

/// The lines of the file, and what it says of them in `to`.
fn forms(g: &Game, ks: &[u32], a: &Args, b: &Beside, to: &mut String) -> Result<String, String> {
    let mut told = b.holes.as_deref().map_or(Ok(Told::default()), holes)?;
    if let Some(text) = &b.text {
        told.read_text(text).map_err(|e| format!("--text: {e}"))?;
    }
    let all = lifter::forms::forms(g, ks, a.runs.unwrap_or(lifter::forms::RUNS), &told);
    let line = |f: &Form| {
        let how = lifter::forms::how(f);
        format!("{:#010x} {}: {how}\n", f.k & !1, name(g, f.k))
    };
    let mut text = format!("{}{}\n", lifter::forms::FACTS, b.facts);
    text.extend(all.iter().map(line));
    let stay = all.iter().filter_map(|x| x.stays.as_ref());
    for (why, n) in lifter::forms::counts(stay.clone()) {
        let _ = writeln!(to, "{n:6} {why}");
    }
    let stay = stay.count();
    let unseen = all
        .iter()
        .flat_map(|x| &x.unseen)
        .map(|u| format!("new, but {u}"));
    let unseen: Vec<String> = unseen.collect();
    for (why, n) in lifter::forms::counts(unseen.iter()) {
        let _ = writeln!(to, "{n:6} {why}");
    }
    if !unseen.iter().any(|u| u.contains(lifter::forms::ENDLESS)) {
        let _ = writeln!(
            to,
            "       no loop on what only time changes of the kind looked for"
        );
    }
    let _ = writeln!(
        to,
        "{} of {} functions in the new form, {stay} in today's",
        ks.len() - stay,
        ks.len()
    );
    Ok(text)
}

/// The print itself: whether none of it differs from its trees.
fn check_text(mut g: Game, ks: &[u32], a: &Args, rom: &Path, to: &Path) -> Result<bool, String> {
    let root = root();
    let sha = sha1_hex(g.rom);
    let dir = root.join("out/text").join(&sha[..8]);
    lifter::text::make(&mut g, ks, &dir)?;
    let names: BTreeMap<String, String> = (ks.iter())
        .map(|&k| (format!("{:#010x}", k & !1), name(&g, k)))
        .collect();
    let prints: BTreeMap<String, String> = (ks.par_iter())
        .filter_map(|&k| Some((format!("{:#010x}", k & !1), print_of(&g, k)?)))
        .collect();
    // The program has one of its own.
    drop(g);
    let mut cargo = std::process::Command::new(root.join("scripts/build-lock"));
    cargo.arg("cargo");
    let asked = lifter::text::Asked {
        rom,
        names: &a.names,
        facts: a.facts.as_deref(),
        runs: a.runs(),
        to,
    };
    lifter::text::run(&dir, cargo, "release", &asked)?;
    let said = std::fs::read_to_string(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let mut n: BTreeMap<&str, usize> = BTreeMap::new();
    for l in said.lines() {
        let (k, v) = l.split_once(' ').unwrap_or((l, ""));
        let how = v.split([' ', ':']).next().unwrap_or("");
        *n.entry(how).or_default() += 1;
        if how == "differs" {
            println!("{k} {}: {v}", names.get(k).map_or("", |n| n));
        }
    }
    println!("{} functions printed: {n:?}", said.lines().count());
    // Each with the print it is said of.
    let of = |l: &str| {
        let (k, v) = l.split_once(' ')?;
        Some(format!("{k} {} {v}\n", prints.get(k)?))
    };
    let of = said
        .lines()
        .map(|l| of(l).ok_or(format!("of no print: {l}")));
    std::fs::write(to, of.collect::<Result<String, _>>()?)
        .map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(!n.contains_key("differs"))
}

/// How many faults of each kind the check lets pass.
fn faults(g: &Game, ks: &[u32], a: &Args, to: &mut String) {
    let rs = faults::all(g, ks, a.count, a.runs(), &Mem::new(g.rom));
    for (f, k, _) in rs.iter().filter(|r| r.2) {
        let _ = writeln!(to, "{:#010x} {}: {} passes", k & !1, name(g, *k), f.name());
    }
    for f in faults::ALL {
        let of: Vec<bool> = rs.iter().filter(|r| r.0 == f).map(|r| r.2).collect();
        let pass = of.iter().filter(|p| **p).count();
        let _ = writeln!(to, "{pass:4} of {:4} pass: {}", of.len(), f.name());
    }
}

fn run() -> Result<bool, String> {
    let mut a = args(std::env::args().skip(1))?;
    codegen::pass_cache::look(&root());
    // A game's facts are beside its list.
    if a.facts.is_none() {
        let by = |list: &PathBuf| list.with_file_name("facts");
        a.facts = a.forms.as_ref().map(by).filter(|d| d.is_dir());
    }
    let [what, rom, rest @ ..] = &a.words[..] else {
        return Err(USAGE.into());
    };
    if let Some(d) = a.facts.as_ref().filter(|d| !d.is_dir()) {
        return Err(format!("{}: no such folder", d.display()));
    }
    let path = Path::new(rom);
    if matches!(what.as_str(), "print" | "near") && !a.values {
        let near_one = what == "near";
        if near_one && rest.len() != 1 {
            return Err(USAGE.into());
        }
        let (b, at) = book(path, &a, |b| {
            let find = |n: &String| b.find(n).ok_or(format!("no function {n}"));
            let at = rest.iter().map(find).collect::<Result<Vec<usize>, _>>()?;
            Ok(match at[..] {
                [] => (0..b.pages.len()).collect(),
                [i] if near_one => around(b, i, a.count),
                _ => at,
            })
        })?;
        if near_one {
            near(&b, &at);
        } else {
            uses(at.iter().map(|&i| &b.pages[i]));
            for i in at {
                println!("// {:#010x}", b.pages[i].at);
                println!("{}", b.pages[i].text);
            }
        }
        return Ok(true);
    }
    if what == "text" {
        let g = game(path, &a)?;
        let to = a.out.as_ref().ok_or("text: no --out FILE")?;
        let ks = asked(&g, rest)?;
        return check_text(g, &ks, &a, path, to);
    }
    if what == "print" {
        let g = game(path, &a)?;
        for k in asked(&g, rest)? {
            match values(&g, k) {
                Ok(f) => println!("{}", f.text(&|k| g.name(k))),
                Err(e) => println!("// {}: not converted: {e}", name(&g, k)),
            }
        }
        return Ok(true);
    }
    let needs = match what.as_str() {
        "facts" | "stuck" | "check" | "faults" => None,
        "forms" => Some("forms: no --out FILE"),
        "crate" => Some("crate: no --out DIR"),
        "bridge" => Some("bridge: no --out DIR"),
        _ => return Err(USAGE.into()),
    };
    let out = needs.map(|e| a.out.as_ref().ok_or(e)).transpose()?;
    if matches!(what.as_str(), "facts" | "bridge") && !rest.is_empty() {
        return Err(USAGE.into());
    }
    let b = Beside::read(&a)?;
    let key = given(path, &a)?;
    let all = output(asks(&a, key, &b), || {
        let mut g = same_game(path, &a, key)?;
        let ks = asked(&g, rest)?;
        make(what, &mut g, &ks, &a, &b)
    })?;
    if let Some(out) = out {
        let say = |e: std::io::Error| format!("{}: {e}", out.display());
        match what == "forms" {
            true => std::fs::write(out, &all.files[""]).map_err(say)?,
            false => lifter::whole::write(&all.files, out)?,
        }
        if what == "crate" {
            let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
            let none = || Ok(lifter::program::NO_HANDS.into());
            let hand = a.hand.as_deref().map_or_else(none, read)?;
            lifter::whole::put(&out.join("src/hand.rs"), &hand)?;
            lifter::whole::put(&out.join("rom.gba"), &read(path)?)?;
        }
    }
    let at = |p: Option<&PathBuf>| p.map_or(String::new(), |p| p.display().to_string());
    let said = all.said.replace("{forms}", &at(a.forms.as_ref()));
    print!("{}", said.replace("{out}", &at(out)));
    Ok(all.fine)
}

/// The functions named, or all.
fn asked(g: &Game, names: &[String]) -> Result<Vec<u32>, String> {
    let find = |n: &String| g.find(n).ok_or(format!("no function {n}"));
    match names {
        [] => Ok(g.blocks.keys().copied().collect()),
        all => all.iter().map(find).collect(),
    }
}

fn make(what: &str, g: &mut Game, ks: &[u32], a: &Args, b: &Beside) -> Result<Output, String> {
    let (mut said, mut files) = (String::new(), BTreeMap::new());
    let to = &mut said;
    let mut fine = true;
    match what {
        "facts" => fine = facts(g, to),
        "stuck" => stuck(g, ks, a.count, to),
        "check" => {
            // Both, whatever the first says.
            fine = a.level == Level::Values || misprints(g, ks, to);
            fine &= check(g, ks, a, to);
        }
        "crate" => {
            let c = lifter::whole::whole(g, ks, &guest())?;
            missing(g, &c, ks.len(), to);
            files = lifter::program::program(g, c, &root().join("crates"), &a.name).files;
        }
        "bridge" => {
            let told = b.holes.as_deref().map_or(Ok(Told::default()), holes)?;
            let ks = taken(g, b, &told, to)?;
            let c = lifter::bridge::bridge(g, &ks, &guest(), &told.lr)?;
            missing(g, &c, ks.len(), to);
            unknown(g, to);
            files = c.files;
        }
        "forms" => files = [(String::new(), forms(g, ks, a, b, to)?)].into(),
        "faults" => faults(g, ks, a, to),
        _ => return Err(USAGE.into()),
    }
    Ok(Output { said, fine, files })
}

/// The checkout this was built in.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The crate that what we print is written in, beside this one.
fn guest() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../guest")
}

/// What a crate calls that isn't in it.
fn missing(g: &Game, c: &Crate, of: usize, to: &mut String) {
    for (k, why) in &c.missing {
        let _ = writeln!(to, "{}: {why}", name(g, *k));
    }
    let _ = writeln!(
        to,
        "{} of {of} functions in {{out}}; they call {} that aren't",
        c.calls.len(),
        c.missing.len()
    );
}

/// The tables of functions with entries that are none we know of: who calls
/// one stops the program.
fn unknown(g: &Game, to: &mut String) {
    for (at, none) in lifter::callers::holes(g) {
        let word = |a: &u32| g.word(*a).unwrap_or(0);
        let all: Vec<String> = none.iter().map(|a| format!("{:#010x}", word(a))).collect();
        let n = match all.len() {
            1 => "1 entry that is".to_string(),
            n => format!("{n} entries that are"),
        };
        let _ = writeln!(
            to,
            "the table at {at:#010x} has {n} no function known: {}",
            all.join(", ")
        );
    }
}

/// The functions that the list `forms` wrote takes, without those that no
/// longer pass, each of which is told of. Where the list is is `{forms}`.
fn taken(g: &Game, b: &Beside, told: &Told, to: &mut String) -> Result<Vec<u32>, String> {
    let list = b.forms.as_ref().ok_or("bridge: no --forms FILE")?;
    let say = |e: String| format!("--forms: {e}");
    let (made, list) = lifter::forms::listed(list).map_err(say)?;
    let (facts, none) = (&b.facts, lifter::forms::NO_FACTS);
    if (made == none) != (facts == none) {
        return Err(say(format!(
            "it was made with facts {made}, and here they are {facts}: make it anew"
        )));
    }
    if made != facts {
        let _ = writeln!(
            to,
            "the facts were changed after the list was made: it is checked with them as they are"
        );
    }
    let (take, not) = lifter::forms::still(g, &list, told);
    for (k, why) in &not {
        let _ = writeln!(
            to,
            "left out, though {{forms}} takes it: {:#010x} {}: {why}",
            k & !1,
            name(g, *k)
        );
    }
    let _ = writeln!(
        to,
        "{} of the {} functions listed still pass",
        take.len(),
        list.len()
    );
    Ok(take)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whatever_a_command_goes_by_makes_another_key() {
        let key = |line: &str, game: u8, change: fn(&mut Beside)| {
            let mut b = Beside {
                holes: None,
                text: None,
                forms: Some("facts: none\n".into()),
                facts: "none".into(),
            };
            change(&mut b);
            let a = args(line.split(' ').map(String::from)).unwrap();
            asks(&a, [game; 32], &b)
        };
        const SAME: fn(&mut Beside) = |_| {};
        let is = key("bridge a.gba --out x --forms l", 0, SAME);
        // Where things are is no matter, what is in them is.
        assert_eq!(key("bridge b.gba --forms m --out y", 0, SAME), is);
        let others = [
            key("forms a.gba", 0, SAME),
            key("bridge a.gba f", 0, SAME),
            key("bridge a.gba --runs 40", 0, SAME),
            key("bridge a.gba --runs 41", 0, SAME),
            key("bridge a.gba --count 3", 0, SAME),
            key("bridge a.gba --level values", 0, SAME),
            key("bridge a.gba --unreached", 0, SAME),
            key("bridge a.gba", 1, SAME),
            key("bridge a.gba", 0, |b| b.holes = Some(String::new())),
            key("bridge a.gba", 0, |b| b.text = Some(String::new())),
            key("bridge a.gba", 0, |b| b.forms = None),
            // Its first line, and its others.
            key("bridge a.gba", 0, |b| b.forms = Some("facts: x\n".into())),
            key("bridge a.gba", 0, |b| {
                b.forms.as_mut().unwrap().push_str("0x08000000 f: new\n")
            }),
            key("bridge a.gba", 0, |b| b.facts = "x".into()),
        ];
        let all: BTreeSet<Key> = others.into_iter().chain([is]).collect();
        assert_eq!(all.len(), 15);
    }
}
