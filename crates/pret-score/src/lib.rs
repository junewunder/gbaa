//! The lift scored against pret (native/lift-pret-score): for each game of
//! `games.toml`, its lift (`gbaa-read crate`: `metrics.toml` and the printed
//! functions) beside what the pret names map it was lifted with offers and
//! the decomp's C; one table, a row per measure, a column per game.
//! `just pret-score`.
//!
//! The rows, each the lift's number(s) / what the map offers: the functions
//! written of the game's; those printed under a name of the map's
//! `[functions]`; their lines of the decomp's C lines (every `src/**/*.c`);
//! results against the map's prototypes ([`results`],
//! native/lift-returns-read): of the functions with a `proto` that print
//! under its name, how many give back what C does (none for `void`, one
//! value otherwise); and the built lift's run (`[run]`, which `just lift`
//! writes; `not run` without it). Then what the print has that C hasn't
//! ([`leftovers`]).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// One game of `games.toml`.
#[derive(Clone, Debug, Deserialize)]
pub struct Game {
    pub name: String,
    pub lift: String,
    pub map: String,
    pub decomp: String,
    #[serde(default)]
    pub note: String,
    /// The ROM's file name in the ROMs folder, for `--lift`.
    #[serde(default)]
    pub rom: String,
}

#[derive(Debug, Deserialize)]
pub struct Games {
    pub game: Vec<Game>,
}

/// Every `.c` file under `dir`, sorted.
pub fn c_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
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

/// What the names map offers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    /// `[functions]` rows.
    pub functions: u64,
    /// The decomp's C lines (every `src/**/*.c`).
    pub c_lines: u64,
}

/// How many functions with the most leftovers of a kind the summary keeps.
pub const WORST: usize = 20;

/// The printed functions' results against the map's prototypes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Results {
    /// Functions with a prototype printed under its name.
    pub found: u64,
    /// Of those, `void` ones, and those printed giving back nothing.
    pub void: u64,
    pub void_agree: u64,
    /// Those returning one value (a 64-bit one is two registers: left
    /// out), and those printed giving back one register.
    pub one: u64,
    pub one_agree: u64,
}

/// How many of r0-r3 a printed signature's return type gives back: `()` or
/// `!` none, `u32` one, `u64` two, a tuple its length; a `Result`'s `Ok`
/// type.
fn returned(ty: &str) -> Option<u64> {
    let t = ty.trim();
    let t = t
        .strip_prefix("Result<")
        .and_then(|t| t.strip_suffix(", Exit>"))
        .unwrap_or(t);
    match t {
        "()" | "!" => Some(0),
        "u32" | "u16" | "u8" | "i32" | "i16" | "i8" | "bool" => Some(1),
        "u64" | "i64" => Some(2),
        _ if t.starts_with("Ptr<") => Some(1),
        _ if t.starts_with('(') => Some(t.split(',').count() as u64),
        _ => None,
    }
}

/// The results of each function of the map that has a `proto`, as
/// printed under its name in `files`, scored against the prototype.
pub fn results<'a>(map: &str, files: impl IntoIterator<Item = &'a str>) -> Result<Results, String> {
    let t: toml::Table = map.parse().map_err(|e| format!("{e}"))?;
    // Each prototype's return type, by function name; a name given twice
    // is left out.
    let mut protos: BTreeMap<String, Option<String>> = BTreeMap::new();
    for row in t
        .get("functions")
        .and_then(|v| v.as_table())
        .into_iter()
        .flat_map(|f| f.values())
    {
        let (Some(name), Some(proto)) = (
            row.get("name").and_then(|v| v.as_str()),
            row.get("proto").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        let Some(head) = proto.split_once('(').map(|(h, _)| h) else {
            continue;
        };
        let ret = head
            .trim_end()
            .strip_suffix(name)
            .map(|r| r.trim().to_string());
        protos
            .entry(name.to_string())
            .and_modify(|v| *v = None)
            .or_insert(ret);
    }
    let mut seen: BTreeMap<&str, u64> = BTreeMap::new();
    for t in files {
        for l in t.lines() {
            let Some(n) = fn_start(l) else { continue };
            if !protos.contains_key(n) || seen.contains_key(n) {
                continue;
            }
            let l = head(l);
            if l.contains(") {") && !l.contains(") -> ") {
                seen.insert(n, 0);
                continue;
            }
            let Some(ty) = l
                .split_once(") -> ")
                .map(|(_, r)| r.trim_end().trim_end_matches('{'))
                .map(|r| r.split(" { ").next().unwrap_or(r))
            else {
                continue;
            };
            if let Some(k) = returned(ty) {
                seen.insert(n, k);
            }
        }
    }
    let mut r = Results::default();
    for (n, k) in seen {
        let Some(Some(ret)) = protos.get(n) else {
            continue;
        };
        r.found += 1;
        if ret == "void" {
            r.void += 1;
            r.void_agree += u64::from(k == 0);
        } else if !ret.contains("64") {
            r.one += 1;
            r.one_agree += u64::from(k == 1);
        }
    }
    Ok(r)
}

/// One game's score, as `summary.toml` keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Score {
    pub name: String,
    pub note: String,
    /// The lift's metrics (`metrics.toml`'s top level: the game's
    /// `functions`, and those `written`).
    pub lift: BTreeMap<String, u64>,
    /// The lines of its functions' files.
    pub lines: u64,
    /// The functions printed under a name of the map's.
    pub functions_named: u64,
    pub offer: Offer,
    /// The built lift's run ([`codegen::first_stop::Run::summary`]),
    /// empty when it wasn't run.
    pub run: String,
    /// Results against the prototypes (missing from a summary written
    /// before they were scored).
    #[serde(default)]
    pub results: Results,
    /// Machine leftovers against pret's C ([`leftovers`]; missing from a
    /// summary written before they were counted).
    #[serde(default)]
    pub leftovers: leftovers::Leftovers,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub commit: String,
    pub game: Vec<Score>,
}

/// The names map's offer (its TOML text) and the decomp's C lines.
pub fn offer(map: &str, c_lines: u64) -> Result<Offer, String> {
    let t: toml::Table = map.parse().map_err(|e| format!("{e}"))?;
    let len = |k: &str| {
        t.get(k)
            .and_then(|v| v.as_table())
            .map_or(0, |t| t.len() as u64)
    };
    Ok(Offer {
        functions: len("functions"),
        c_lines,
    })
}

/// The lines of every `.c` file under `dir`, recursively.
pub fn c_lines(dir: &Path) -> Result<u64, String> {
    let mut n = 0;
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for e in rd {
        let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
        let p = e.path();
        let ty = e.file_type().map_err(|e| format!("{}: {e}", p.display()))?;
        if ty.is_dir() {
            n += c_lines(&p)?;
        } else if ty.is_file() && p.extension().is_some_and(|x| x == "c") {
            let b = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            n += b.iter().filter(|&&c| c == b'\n').count() as u64;
        }
    }
    Ok(n)
}

/// The top level of a lift's `metrics.toml`: its whole-number metrics.
pub fn metrics(text: &str) -> Result<BTreeMap<String, u64>, String> {
    let t: toml::Table = text.parse().map_err(|e| format!("{e}"))?;
    Ok(t.iter()
        .filter_map(|(k, v)| Some((k.clone(), u64::try_from(v.as_integer()?).ok()?)))
        .collect())
}

/// How many of `names` the map's `[functions]` have.
pub fn functions_named<'a>(
    map: &str,
    names: impl IntoIterator<Item = &'a str>,
) -> Result<u64, String> {
    let t: toml::Table = map.parse().map_err(|e| format!("{e}"))?;
    let rows = t.get("functions").and_then(|v| v.as_table());
    let of_map: BTreeSet<&str> = (rows.into_iter().flat_map(|f| f.values()))
        .filter_map(|row| row.get("name")?.as_str())
        .collect();
    let named: BTreeSet<&str> = names.into_iter().filter(|n| of_map.contains(n)).collect();
    Ok(named.len() as u64)
}

/// The identifier `s` starts with.
fn ident(s: &str) -> &str {
    let end = s
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(s.len());
    &s[..end]
}

/// A `fn` line without the note of its parameters' names in C.
fn head(l: &str) -> &str {
    l.split_once("{ // ")
        .map_or(l, |(h, _)| &l[..h.len() + 1])
        .trim_end()
}

/// What people give the lifter for a game, in a checkout at `tree`, each with
/// its option: what they say of it, and the functions written by hand.
pub fn given(tree: &Path, game: &str) -> Vec<(&'static str, PathBuf)> {
    let given = [("--facts", "facts"), ("--hand", "hand.rs")];
    let at = |(flag, file)| (flag, Path::new("mods").join(game).join(file));
    let mut given: Vec<_> = given.map(at).into();
    given.retain(|(_, at)| tree.join(at).exists());
    given
}

/// The files of [`given`]: those of a folder that are read.
pub fn given_files(tree: &Path, game: &str) -> Result<Vec<PathBuf>, String> {
    let mut all = vec![];
    for (_, at) in given(tree, game) {
        let at = tree.join(at);
        if !at.is_dir() {
            all.push(at);
            continue;
        }
        let say = |e: std::io::Error| format!("{}: {e}", at.display());
        for f in std::fs::read_dir(&at).map_err(say)? {
            let f = f.map_err(say)?.path();
            if f.extension().is_some_and(|x| x == "toml") {
                all.push(f);
            }
        }
    }
    Ok(all)
}

/// The text of each of the lift's functions' files at `dir`, by name.
pub fn sources(dir: &Path) -> Result<Vec<String>, String> {
    let dir = dir.join("game/src/code");
    let files = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut files: Vec<_> = files.filter_map(|e| e.ok().map(|e| e.path())).collect();
    files.retain(|p| p.extension().is_some_and(|x| x == "rs"));
    files.sort();
    let read =
        |p: &PathBuf| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    files.iter().map(read).collect()
}

/// A top-level `fn`'s name, if `l` starts one.
fn fn_start(l: &str) -> Option<&str> {
    let r = l
        .strip_prefix("pub fn ")
        .or_else(|| l.strip_prefix("fn "))?;
    Some(ident(r)).filter(|n| !n.is_empty())
}

/// The printed functions of a lift's source files, each with its body's
/// lines (the `fn` line and the closing `}` left out).
pub fn lift_functions<'a>(files: impl IntoIterator<Item = &'a str>) -> Vec<(String, Vec<&'a str>)> {
    let mut out = Vec::new();
    for t in files {
        let mut cur: Option<(String, Vec<&'a str>)> = None;
        for l in t.lines() {
            if let Some(n) = fn_start(l) {
                out.extend(cur.take());
                if head(l).ends_with('{') {
                    cur = Some((n.to_string(), Vec::new()));
                }
                continue;
            }
            let Some((_, body)) = cur.as_mut() else {
                continue;
            };
            if l == "}" {
                out.extend(cur.take());
                continue;
            }
            body.push(l);
        }
        out.extend(cur.take());
    }
    out
}

/// The `fn` lines of the printed functions, by name.
pub fn lift_heads<'a>(files: impl IntoIterator<Item = &'a str>) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for t in files {
        for l in t.lines() {
            let Some(n) = fn_start(l) else { continue };
            out.entry(n.to_string())
                .or_insert_with(|| head(l).to_string());
        }
    }
    out
}

/// `n` with its change from `was` in brackets, when there is a `was`.
fn with(n: u64, was: Option<u64>) -> String {
    match was {
        Some(w) if w == n => format!("{n} (0)"),
        Some(w) => format!("{n} ({:+})", n as i64 - w as i64),
        None => n.to_string(),
    }
}

fn pct(n: u64, of: u64) -> String {
    if of == 0 {
        String::new()
    } else {
        format!(" ({:.1}%)", 100.0 * n as f64 / of as f64)
    }
}

/// The table: a row per measure, a column per game, each cell the lift's
/// number(s) / what the map offers; `against`'s numbers' changes in
/// brackets. Then each game's note, and the leftovers.
pub fn table(now: &Summary, against: Option<&Summary>) -> String {
    type Row = (&'static str, fn(&Score, Option<&Score>) -> String);
    let rows: [Row; 5] = [
        ("functions written / the game's", |s, w| {
            let n = get(s, "written");
            format!(
                "{} / {}{}",
                with(n, w.map(|w| get(w, "written"))),
                get(s, "functions"),
                pct(n, get(s, "functions"))
            )
        }),
        ("functions named / map's functions", |s, w| {
            format!(
                "{} / {}{}",
                with(s.functions_named, w.map(|w| w.functions_named)),
                s.offer.functions,
                pct(s.functions_named, s.offer.functions)
            )
        }),
        ("lines / decomp's C lines", |s, w| {
            format!(
                "{} / {} ({:.2}x)",
                with(s.lines, w.map(|w| w.lines)),
                s.offer.c_lines,
                s.lines as f64 / s.offer.c_lines.max(1) as f64
            )
        }),
        ("results void, one / prototypes", |s, w| {
            let r = &s.results;
            let w = w.map(|w| &w.results);
            format!(
                "{} of {}, {} of {} / {}{}",
                with(r.void_agree, w.map(|w| w.void_agree)),
                r.void,
                with(r.one_agree, w.map(|w| w.one_agree)),
                r.one,
                r.found,
                pct(r.void_agree + r.one_agree, r.void + r.one)
            )
        }),
        ("built and run", |s, _| {
            if s.run.is_empty() {
                "not run".into()
            } else {
                s.run.clone()
            }
        }),
    ];
    let mut cells: Vec<Vec<String>> = vec![
        std::iter::once("measure".to_string())
            .chain(now.game.iter().map(|g| g.name.clone()))
            .collect(),
    ];
    for (label, f) in rows {
        let mut r = vec![label.to_string()];
        for g in &now.game {
            let was = against.and_then(|a| a.game.iter().find(|w| w.name == g.name));
            r.push(f(g, was));
        }
        cells.push(r);
    }
    let mut t = columns(&cells);
    for g in &now.game {
        if !g.note.is_empty() {
            t += &format!("\n{}: {}\n", g.name, g.note);
        } else {
            t += &format!("\n{}:\n", g.name);
        }
    }
    t += &leftover_table(now, against);
    t
}

/// `x` with its change from `was` in brackets, when there is a `was`.
fn with_f(x: f64, was: Option<f64>) -> String {
    match was {
        Some(w) => format!("{x} ({:+})", x - w),
        None => format!("{x}"),
    }
}

/// The leftovers' table ([`leftovers`]): a row per kind, a column per
/// game, each cell the median and 90th percentile of a function's
/// leftovers and their total; `against`'s changes in brackets. Then, per
/// game and kind, the [`WORST`] functions with the most, each with its
/// count in the lift and in C.
pub fn leftover_table(now: &Summary, against: Option<&Summary>) -> String {
    let was = |g: &Score| against.and_then(|a| a.game.iter().find(|w| w.name == g.name));
    let mut cells: Vec<Vec<String>> = vec![
        std::iter::once("leftovers against C: median, p90, total".to_string())
            .chain(now.game.iter().map(|g| g.name.clone()))
            .collect(),
    ];
    let mut r = vec!["functions counted (named in both)".to_string()];
    for g in &now.game {
        r.push(with(
            g.leftovers.functions,
            was(g).map(|w| w.leftovers.functions),
        ));
    }
    cells.push(r);
    for (k, label) in leftovers::KINDS.iter().zip(leftovers::KIND_LABELS) {
        let mut r = vec![label.to_string()];
        for g in &now.game {
            let Some(s) = g.leftovers.kinds.get(*k) else {
                r.push("not counted".into());
                continue;
            };
            let w = was(g).and_then(|w| w.leftovers.kinds.get(*k));
            r.push(format!(
                "{}, {}, {}",
                with_f(s.median, w.map(|w| w.median)),
                with_f(s.p90, w.map(|w| w.p90)),
                with(s.total, w.map(|w| w.total)),
            ));
        }
        cells.push(r);
    }
    let mut t = String::from("\n");
    t += &columns(&cells);
    for g in &now.game {
        t += &format!(
            "\n{}: the {WORST} functions with the most leftovers of each kind (lift-C):\n",
            g.name
        );
        for k in leftovers::KINDS {
            let Some(s) = g.leftovers.kinds.get(k) else {
                continue;
            };
            let list: Vec<String> = s
                .worst
                .iter()
                .map(|w| format!("{} {}-{}", w.name, w.lift, w.c))
                .collect();
            t += &format!("  {k} ({} fns with any):\n", s.fns_with);
            t += &wrap(&list.join(", "), 96, "    ");
        }
    }
    t
}

/// The leftovers in one line, each game's total and median per kind
/// (`kind total/median`): the last line printed, a CI step's evidence.
pub fn leftover_line(now: &Summary) -> String {
    let games: Vec<String> = now
        .game
        .iter()
        .map(|g| {
            let kinds: Vec<String> = leftovers::KINDS
                .iter()
                .filter_map(|k| Some((k, g.leftovers.kinds.get(*k)?)))
                .map(|(k, s)| format!("{k} {}/{}", s.total, s.median))
                .collect();
            format!(
                "{} ({} fns) {}",
                g.name,
                g.leftovers.functions,
                kinds.join(" ")
            )
        })
        .collect();
    format!(
        "pret-score {}: leftovers total/median: {}\n",
        now.commit,
        games.join("; ")
    )
}

/// `s` wrapped at `width` after commas, each line indented by `indent`.
fn wrap(s: &str, width: usize, indent: &str) -> String {
    let mut out = String::new();
    let mut line = String::new();
    for w in s.split(' ') {
        if !line.is_empty() && line.len() + 1 + w.len() > width {
            out += indent;
            out += &line;
            out += "\n";
            line.clear();
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line += w;
    }
    if !line.is_empty() {
        out += indent;
        out += &line;
        out += "\n";
    }
    out
}

/// Rows of cells as columns, each padded to its widest.
fn columns(cells: &[Vec<String>]) -> String {
    let cols = cells[0].len();
    let width: Vec<usize> = (0..cols)
        .map(|c| {
            cells
                .iter()
                .map(|r| r[c].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut t = String::new();
    for r in cells {
        let line: Vec<String> = r
            .iter()
            .zip(&width)
            .map(|(c, w)| format!("{c:<w$}"))
            .collect();
        t += line.join("  ").trim_end();
        t += "\n";
    }
    t
}

fn get(s: &Score, k: &str) -> u64 {
    s.lift.get(k).copied().unwrap_or(0)
}

pub mod gate;
pub mod kinds;
pub mod leftovers;
mod nesting;

#[cfg(test)]
mod tests;
