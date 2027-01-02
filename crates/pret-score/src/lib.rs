//! The lift scored against pret (native/lift-pret-score): for each game of
//! `games.toml`, its lift's numbers (`metrics.toml`, `report.txt`, the
//! printed source) beside what the pret names map it was lifted with
//! offers (`[functions]`, `[lines]`, `[locals]`, `[values]`) and the
//! decomp's C lines; one table, a row per measure, a column per game.
//! `just pret-score`.
//!
//! The rows, each the lift's number(s) / what the map offers:
//! functions named (`report.txt`'s count) of the map's `[functions]`;
//! `lines` of the decomp's C lines (every `src/**/*.c`); `line_notes` of
//! `[lines]`' rows; `locals_named` + `locals_noted` of `[locals]`'
//! variables; `values_named` of `[values]`' names; `named_field_accesses`
//! of the computed accesses (it plus `computed_unknown_unnamed`);
//! `text_statics` and `texts_left`; `loops_for` and `loops_not_for`;
//! `fn_words_proven` of the fn words; the pointer parameters the lift
//! proves a type of with no names file's type (`proven_types_agree`,
//! `_disagree`, `_unproven`: their accesses all fields of the
//! prototype's DWARF type or not, or none; native/lift-proven-pointer-
//! types, the share agreeing of all three); the built lift's run (`[run]`, which
//! `just lift` writes; `not run` without it). And one direct measure from
//! the printed source ([`fn_lines`]): each function's printed lines (not
//! blank, not a comment) per distinct `// file:line` note in it; the
//! median over the functions with a note, and under the table the
//! [`WORST`] by name (an `x_<key>` entry named by its one-line wrapper).
//! And results against the map's prototypes ([`results`],
//! native/lift-returns-read): of the functions with a `proto` that print
//! under its name, how many give back what C does (none for `void`, one
//! value otherwise), and how many give back several registers or the
//! four-register form.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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
    /// Its stand-ins for `--lift` (none when empty or missing).
    #[serde(default)]
    pub holes: String,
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
    /// `[lines]` rows.
    pub lines: u64,
    /// Variables of `[locals]`, every function's.
    pub locals: u64,
    /// Names of `[values]`, every family's.
    pub values: u64,
    /// The decomp's C lines (every `src/**/*.c`).
    pub c_lines: u64,
}

/// A function's printed lines against the source lines its notes name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FnLines {
    pub name: String,
    /// Its printed lines: not blank, not a comment.
    pub lines: u64,
    /// The distinct `// file:line` notes in it.
    pub source_lines: u64,
}

impl FnLines {
    pub fn ratio(&self) -> f64 {
        self.lines as f64 / self.source_lines as f64
    }
}

/// How many worst functions the summary keeps.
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
    /// Printed giving back two or three registers, and all four (the
    /// four-register form).
    pub several: u64,
    pub four: u64,
}

/// How many of r0-r3 a printed signature's return type gives back: `()` or
/// `!` none, `u32` one, a tuple its length, `[u32; 4]` four; a `Result`'s
/// `Ok` type.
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
        "[u32; 4]" => Some(4),
        _ if t.starts_with('(') && t.ends_with(')') => Some(t.split(',').count() as u64),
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
        match k {
            2 | 3 => r.several += 1,
            4 => r.four += 1,
            _ => {}
        }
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
    /// The lift's metrics (`metrics.toml`'s top level).
    pub lift: BTreeMap<String, u64>,
    /// `report.txt`'s "N of M functions named".
    pub functions_named: u64,
    pub functions: u64,
    pub offer: Offer,
    /// The built lift's run ([`codegen::first_stop::Run::summary`]),
    /// empty when it wasn't run.
    pub run: String,
    /// Functions with a line note.
    pub fns_noted: u64,
    /// The median of their lines per source line.
    pub median: f64,
    /// The [`WORST`] highest, worst first.
    pub worst: Vec<FnLines>,
    /// Results against the prototypes (missing from a summary written
    /// before they were scored).
    #[serde(default)]
    pub results: Results,
    /// Machine leftovers against pret's C ([`leftovers`]; missing from a
    /// summary written before they were counted).
    #[serde(default)]
    pub leftovers: leftovers::Leftovers,
    /// Whether functions of the new lifter's are in it, of which not all can
    /// be counted ([`NOT_IN_NEW`], [`KINDS_NOT_IN_NEW`]).
    #[serde(default)]
    pub new_form: bool,
}

/// The rows that a build with functions of the new lifter's (`scripts/lift`)
/// has no number for. All but the last are what today's lifter counts as it
/// writes, so only the functions it still has are in them ([`all_lines`] counts
/// the lines anew). The last goes by
/// the notes of source lines (`// file:line`), which the new form hasn't.
const NOT_IN_NEW: [&str; 9] = [
    "line notes / [lines]",
    "locals named + noted / [locals]",
    "values_named / [values] names",
    "named fields / computed accesses",
    "texts: statics, left",
    "loops: for, loop",
    "fn words proven / all",
    "proven ptr types: agree/not/none",
    "lines per source line (median)",
];

/// The kind of leftovers it has none for: a name is off its line by the same
/// notes.
pub const KINDS_NOT_IN_NEW: [&str; 1] = ["names_off_line"];

/// What stands for a number there.
const NOT_COUNTED: &str = "not counted";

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
    let locals = t.get("locals").and_then(|v| v.as_table()).map_or(0, |l| {
        l.values()
            .filter_map(|v| v.as_array())
            .map(|a| a.len() as u64)
            .sum()
    });
    let values = t.get("values").and_then(|v| v.as_table()).map_or(0, |vs| {
        vs.values()
            .filter_map(|f| f.get("names").and_then(|n| n.as_array()))
            .map(|a| a.len() as u64)
            .sum()
    });
    Ok(Offer {
        functions: len("functions"),
        lines: len("lines"),
        locals,
        values,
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

/// `report.txt`'s `names (gbaa-lift --names): N of M functions named`.
pub fn functions_named(report: &str) -> Option<(u64, u64)> {
    let l = report
        .lines()
        .find_map(|l| l.strip_prefix("names (gbaa-lift --names): "))?;
    let (n, rest) = l.split_once(" of ")?;
    let m = rest.split_once(" functions named")?.0;
    Some((n.parse().ok()?, m.parse().ok()?))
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

/// The list of a game's functions in the new lifter's form, if it has one: it
/// is built with them then (`scripts/lift`).
pub fn forms(tree: &Path, game: &str) -> Option<PathBuf> {
    let list = Path::new("mods").join(game).join("forms.txt");
    tree.join(&list).is_file().then_some(list)
}

/// All that a build with that list goes by there: the list, and the facts
/// beside it.
pub fn forms_files(tree: &Path, game: &str) -> Result<Vec<PathBuf>, String> {
    let Some(list) = forms(tree, game) else {
        return Ok(vec![]);
    };
    let dir = tree.join(list.with_file_name("facts"));
    let mut all = vec![tree.join(list)];
    if dir.is_dir() {
        let say = |e: std::io::Error| format!("{}: {e}", dir.display());
        for f in std::fs::read_dir(&dir).map_err(say)? {
            all.push(f.map_err(say)?.path());
        }
        all.retain(|p| p.extension().is_some_and(|x| x == "toml" || x == "txt"));
    }
    Ok(all)
}

/// Whether functions of the new lifter's are in the lift at `dir`.
pub fn new_form(dir: &Path) -> bool {
    dir.join("src/bridge.rs").is_file()
}

/// The source of a lift at `dir`. With functions of the new lifter's in it
/// (`scripts/lift`), theirs is in `DIR/game`, and it has only a stand-in for
/// each, which is left out. Goes with the bridge.
pub fn sources(dir: &Path) -> Result<Vec<String>, String> {
    let mut out = files(&dir.join("src"))?;
    if new_form(dir) {
        out.iter_mut().for_each(|t| *t = without_standins(t));
        out.extend(files(&dir.join("game/src/code"))?);
    }
    Ok(out)
}

/// The text of each `.rs` file in `dir`, by name.
fn files(dir: &Path) -> Result<Vec<String>, String> {
    let files = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut files: Vec<_> = files.filter_map(|e| e.ok().map(|e| e.path())).collect();
    files.retain(|p| p.extension().is_some_and(|x| x == "rs"));
    files.sort();
    let read =
        |p: &PathBuf| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    files.iter().map(read).collect()
}

/// The lines of the lift at `dir`, of which today's lifter counted `counted`:
/// with functions of the new lifter's in it, theirs are in place of their
/// stand-ins. Goes with the bridge.
pub fn all_lines(dir: &Path, counted: u64) -> Result<u64, String> {
    if !new_form(dir) {
        return Ok(counted);
    }
    let lines = |t: &[String]| t.iter().map(|t| t.lines().count() as u64).sum::<u64>();
    let with = files(&dir.join("src"))?;
    let without: Vec<String> = with.iter().map(|t| without_standins(t)).collect();
    let standins = lines(&with) - lines(&without);
    let new = lines(&files(&dir.join("game/src/code"))?);
    Ok(counted.saturating_sub(standins) + new)
}

fn without_standins(text: &str) -> String {
    let (mut out, mut one) = (String::new(), String::new());
    for l in text.lines() {
        if fn_start(l).is_some() {
            out += &std::mem::take(&mut one);
        }
        one += l;
        one.push('\n');
        if l == "}" {
            let own = std::mem::take(&mut one);
            if !own.contains("\n    crate::bridge::enter(") {
                out += &own;
            }
        }
    }
    out + &one
}

/// A top-level `fn`'s name, if `l` starts one.
fn fn_start(l: &str) -> Option<&str> {
    let r = l
        .strip_prefix("pub fn ")
        .or_else(|| l.strip_prefix("fn "))?;
    Some(ident(r)).filter(|n| !n.is_empty())
}

/// An `x_<key>` or `a_<key>` entry's name.
fn is_entry(n: &str) -> bool {
    (n.starts_with("x_") || n.starts_with("a_"))
        && n.len() == 10
        && n[2..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// The entries' names as a reader sees them: an `x_<key>` entry by the
/// function its one-line wrapper calls or is called by.
fn entry_names<'a>(files: impl IntoIterator<Item = &'a str>) -> BTreeMap<String, String> {
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for t in files {
        for l in t.lines() {
            let Some(a) = fn_start(l) else { continue };
            let Some(body) = l.trim_end().strip_suffix(" }") else {
                continue;
            };
            let Some(b) = body.rsplit_once("{ ").map(|(_, b)| ident(b)) else {
                continue;
            };
            match (is_entry(a), is_entry(b)) {
                (true, false) if !b.is_empty() => names.insert(a.to_string(), b.to_string()),
                (false, true) => names.insert(b.to_string(), a.to_string()),
                _ => None,
            };
        }
    }
    names
}

/// The printed functions of a lift's source files, each named as a reader
/// sees it ([`entry_names`]), with its body's lines (the `fn` line and the
/// closing `}` left out); one-line functions (wrappers) left out.
pub fn lift_functions<'a>(
    files: impl IntoIterator<Item = &'a str> + Clone,
) -> Vec<(String, Vec<&'a str>)> {
    let names = entry_names(files.clone());
    let mut out = Vec::new();
    for t in files {
        let mut cur: Option<(String, Vec<&'a str>)> = None;
        for l in t.lines() {
            if let Some(n) = fn_start(l) {
                out.extend(cur.take());
                if head(l).ends_with('{') {
                    let name = names.get(n).cloned().unwrap_or_else(|| n.to_string());
                    cur = Some((name, Vec::new()));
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

/// The `fn` lines of the printed functions, by the name
/// [`lift_functions`] gives them: a function named by its one-line
/// wrapper has the wrapper's (the signature a caller sees).
pub fn lift_heads<'a>(files: impl IntoIterator<Item = &'a str>) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for t in files {
        for l in t.lines() {
            let Some(n) = fn_start(l) else { continue };
            if is_entry(n) {
                continue;
            }
            let wrapper = !head(l).ends_with('{');
            if wrapper || !out.contains_key(n) {
                out.insert(n.to_string(), head(l).to_string());
            }
        }
    }
    out
}

/// Whether a printed line is a source line's comment:
/// `// c/switch/main.c:42`, one word ending in `:<line>`.
fn is_line_note(l: &str) -> bool {
    l.trim_start()
        .strip_prefix("// ")
        .filter(|r| !r.contains(char::is_whitespace))
        .and_then(|r| r.rsplit_once(':'))
        .is_some_and(|(f, n)| {
            !f.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
        })
}

/// The printed functions of a lift's source files, named as
/// [`lift_functions`] names them, with their printed lines and the source
/// lines their notes name; those with no note left out.
pub fn fn_lines<'a>(files: impl IntoIterator<Item = &'a str> + Clone) -> Vec<FnLines> {
    let mut out = Vec::new();
    for (name, body) in lift_functions(files) {
        let mut lines = 0;
        let mut notes = std::collections::BTreeSet::new();
        for l in body {
            let s = l.trim();
            if is_line_note(l) {
                notes.insert(&s[3..]);
            } else if !s.is_empty() && !s.starts_with("//") {
                lines += 1;
            }
        }
        if !notes.is_empty() {
            out.push(FnLines {
                name,
                lines,
                source_lines: notes.len() as u64,
            });
        }
    }
    out
}

/// The median ratio and the [`WORST`] functions, worst first (ties by name).
pub fn worst(mut fns: Vec<FnLines>) -> (f64, Vec<FnLines>) {
    if fns.is_empty() {
        return (0.0, vec![]);
    }
    fns.sort_by(|a, b| {
        b.ratio()
            .total_cmp(&a.ratio())
            .then_with(|| a.name.cmp(&b.name))
    });
    let n = fns.len();
    let median = if n % 2 == 1 {
        fns[n / 2].ratio()
    } else {
        (fns[n / 2 - 1].ratio() + fns[n / 2].ratio()) / 2.0
    };
    fns.truncate(WORST);
    (median, fns)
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
/// brackets. Then each game's note and its worst functions.
pub fn table(now: &Summary, against: Option<&Summary>) -> String {
    type Row = (&'static str, fn(&Score, Option<&Score>) -> String);
    let rows: [Row; 14] = [
        ("functions named / map's functions", |s, w| {
            format!(
                "{} / {}{}",
                with(s.functions_named, w.map(|w| w.functions_named)),
                s.offer.functions,
                pct(s.functions_named, s.offer.functions)
            )
        }),
        ("lines / decomp's C lines", |s, w| {
            let l = get(s, "lines");
            format!(
                "{} / {} ({:.2}x)",
                with(l, w.map(|w| get(w, "lines"))),
                s.offer.c_lines,
                l as f64 / s.offer.c_lines.max(1) as f64
            )
        }),
        ("line notes / [lines]", |s, w| {
            let n = get(s, "line_notes");
            format!(
                "{} / {}{}",
                with(n, w.map(|w| get(w, "line_notes"))),
                s.offer.lines,
                pct(n, s.offer.lines)
            )
        }),
        ("locals named + noted / [locals]", |s, w| {
            let (a, b) = (get(s, "locals_named"), get(s, "locals_noted"));
            format!(
                "{} + {} / {}{}",
                with(a, w.map(|w| get(w, "locals_named"))),
                with(b, w.map(|w| get(w, "locals_noted"))),
                s.offer.locals,
                pct(a, s.offer.locals)
            )
        }),
        ("values_named / [values] names", |s, w| {
            let n = get(s, "values_named");
            format!(
                "{} / {}",
                with(n, w.map(|w| get(w, "values_named"))),
                s.offer.values
            )
        }),
        ("named fields / computed accesses", |s, w| {
            let (a, b) = (
                get(s, "named_field_accesses"),
                get(s, "computed_unknown_unnamed"),
            );
            format!(
                "{} / {}{}",
                with(a, w.map(|w| get(w, "named_field_accesses"))),
                a + b,
                pct(a, a + b)
            )
        }),
        ("texts: statics, left", |s, w| {
            format!(
                "{}, {}",
                with(get(s, "text_statics"), w.map(|w| get(w, "text_statics"))),
                with(get(s, "texts_left"), w.map(|w| get(w, "texts_left")))
            )
        }),
        ("loops: for, loop", |s, w| {
            format!(
                "{}, {}",
                with(get(s, "loops_for"), w.map(|w| get(w, "loops_for"))),
                with(get(s, "loops_not_for"), w.map(|w| get(w, "loops_not_for")))
            )
        }),
        ("fn words proven / all", |s, w| {
            let (a, b) = (get(s, "fn_words_proven"), get(s, "fn_words_not_proven"));
            format!(
                "{} / {}{}",
                with(a, w.map(|w| get(w, "fn_words_proven"))),
                a + b,
                pct(a, a + b)
            )
        }),
        ("proven ptr types: agree/not/none", |s, w| {
            let k = [
                "proven_types_agree",
                "proven_types_disagree",
                "proven_types_unproven",
            ];
            let [a, d, u] = k.map(|k| with(get(s, k), w.map(|w| get(w, k))));
            let all: u64 = k.iter().map(|k| get(s, k)).sum();
            format!("{a}, {d}, {u}{}", pct(get(s, k[0]), all))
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
        ("results: several registers, four", |s, w| {
            let w = w.map(|w| &w.results);
            format!(
                "{}, {}",
                with(s.results.several, w.map(|w| w.several)),
                with(s.results.four, w.map(|w| w.four))
            )
        }),
        ("lines per source line (median)", |s, w| {
            let mut t = format!("{:.2} of {} fns", s.median, s.fns_noted);
            if let Some(w) = w {
                t += &format!(" ({:+.2})", s.median - w.median);
            }
            t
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
            r.push(match g.new_form && NOT_IN_NEW.contains(&label) {
                true => NOT_COUNTED.into(),
                false => f(g, was),
            });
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
        if g.worst.is_empty() {
            continue;
        }
        t += &format!(
            "  the {} with the most lines per source line:\n",
            g.worst.len()
        );
        for f in &g.worst {
            t += &format!(
                "    {:.1}  {} ({} lines, {} source lines)\n",
                f.ratio(),
                f.name,
                f.lines,
                f.source_lines
            );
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
                r.push(NOT_COUNTED.into());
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
