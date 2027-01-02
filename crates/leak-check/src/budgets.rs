//! Size budgets for docs (`docs/budgets.toml`): the repo's other text
//! check, beside the leak check. A plan doc that every factory session
//! reads must stay a plan; when a unit appends its results to one, the
//! doc grows into a log that each later session pays to read. Each listed
//! doc has a maximum size in bytes, not lines: a line budget was met by
//! packing a unit's results into one 4,800-character line. Over it, the
//! check names the doc and says where results belong instead.
//!
//! The same file limits condemned code, by lines: what is being replaced
//! may only shrink until its issue deletes it. It fails over its limit,
//! and also well under it ([`SLACK`]), so the limit follows it down.

use serde::Deserialize;
use std::path::Path;

/// `docs/budgets.toml`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budgets {
    pub doc: Vec<Budget>,
    #[serde(default)]
    pub condemned: Vec<Condemned>,
}

/// One doc's budget: its path from the repo root and its most bytes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub path: String,
    pub max_bytes: usize,
}

/// Code that is being replaced: its folders and files from the repo root,
/// counted together, their most lines, where new code goes instead, and
/// the issue that deletes it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Condemned {
    pub paths: Vec<String>,
    pub max_lines: usize,
    pub instead: String,
    pub deleted_by: String,
}

/// The lines a condemned entry's limit leaves for bug fixes when it is set.
pub const ROOM: usize = 200;

/// How far under its limit condemned code may be before the limit must
/// come down: a small deletion needn't touch `docs/budgets.toml`.
pub const SLACK: usize = 2 * ROOM;

/// Parse a budgets file.
pub fn parse(text: &str) -> Result<Budgets, String> {
    toml::from_str(text).map_err(|e| e.to_string())
}

/// The message for a doc over its budget.
pub fn over(path: &str, bytes: usize, max: usize) -> String {
    format!(
        "{path}: {bytes} bytes, budget {max}: move results to the tracker, or raise the budget with a reason"
    )
}

/// Every problem with `budgets` against the files under `root`: a doc
/// over its budget, or one that isn't there (a renamed doc must take its
/// budget with it).
pub fn check(root: &Path, budgets: &Budgets) -> Vec<String> {
    let mut problems = Vec::new();
    for b in &budgets.doc {
        match std::fs::read_to_string(root.join(&b.path)) {
            Ok(t) => {
                if t.len() > b.max_bytes {
                    problems.push(over(&b.path, t.len(), b.max_bytes));
                }
            }
            Err(e) => problems.push(format!(
                "{}: {e} (docs/budgets.toml lists it: fix the path or drop the entry)",
                b.path
            )),
        }
    }
    problems.extend(budgets.condemned.iter().filter_map(|c| condemned(root, c)));
    problems
}

/// The problem with one condemned entry, if it has one.
fn condemned(root: &Path, c: &Condemned) -> Option<String> {
    let mut lines = 0;
    for p in &c.paths {
        match count_lines(&root.join(p)) {
            Ok(n) => lines += n,
            Err(e) => {
                return Some(format!(
                    "{p}: {e} (docs/budgets.toml lists it as condemned: if it is deleted, drop it there)"
                ));
            }
        }
    }
    let (name, max) = (c.paths.join(" + "), c.max_lines);
    if lines > max {
        Some(format!(
            "{name}: {lines} lines, limit {max}: this code is condemned ({} deletes it) and may not grow: put it in {}, or fix the bug in fewer lines",
            c.deleted_by, c.instead
        ))
    } else if lines + SLACK < max {
        Some(format!(
            "{name}: {lines} lines, limit {max}: it shrank, so lower its max_lines in docs/budgets.toml to {}",
            lines + ROOM
        ))
    } else {
        None
    }
}

/// The lines of the file at `path`, or of every file under it.
fn count_lines(path: &Path) -> std::io::Result<usize> {
    if !path.is_dir() {
        return Ok(String::from_utf8_lossy(&std::fs::read(path)?)
            .lines()
            .count());
    }
    let mut lines = 0;
    for entry in std::fs::read_dir(path)? {
        lines += count_lines(&entry?.path())?;
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(files: &[(&str, &str)]) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "gbaa-budgets-{}-{}",
            std::process::id(),
            files.len()
        ));
        let _ = std::fs::remove_dir_all(&d);
        for (p, t) in files {
            let f = d.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, t).unwrap();
        }
        d
    }

    #[test]
    fn a_doc_over_its_budget_is_named() {
        let d = dir(&[("docs/a.md", "1\n2\n3\n"), ("docs/b.md", "1\n2\n")]);
        let b = parse(
            "[[doc]]\npath = \"docs/a.md\"\nmax_bytes = 4\n\n\
             [[doc]]\npath = \"docs/b.md\"\nmax_bytes = 4\n",
        )
        .unwrap();
        assert_eq!(
            check(&d, &b),
            vec![
                "docs/a.md: 6 bytes, budget 4: move results to the tracker, or raise the budget with a reason"
            ]
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_missing_doc_is_a_problem() {
        let d = dir(&[]);
        let b = parse("[[doc]]\npath = \"docs/gone.md\"\nmax_bytes = 10\n").unwrap();
        let p = check(&d, &b);
        assert_eq!(p.len(), 1);
        assert!(p[0].starts_with("docs/gone.md: "), "{p:?}");
    }

    #[test]
    fn condemned_code_may_neither_grow_nor_leave_its_limit_behind() {
        let d = dir(&[
            ("src/old.rs", "1\n2\n"),
            ("src/old/a.rs", "3\n"),
            ("src/old/deep/b.rs", "4\n5\n"),
        ]);
        let problems = |path: &str, max: usize| {
            let b = parse(&format!(
                "doc = []\n[[condemned]]\npaths = [\"src/old.rs\", \"{path}\"]\n\
                 max_lines = {max}\ninstead = \"the new one\"\ndeleted_by = \"#7\"\n"
            ))
            .unwrap();
            check(&d, &b)
        };
        assert_eq!(
            problems("src/old", 4),
            vec![
                "src/old.rs + src/old: 5 lines, limit 4: this code is condemned (#7 deletes it) and may not grow: put it in the new one, or fix the bug in fewer lines"
            ]
        );
        assert!(problems("src/old", 5).is_empty());
        assert!(problems("src/old", 5 + SLACK).is_empty());
        assert_eq!(
            problems("src/old", 6 + SLACK),
            vec![
                "src/old.rs + src/old: 5 lines, limit 406: it shrank, so lower its max_lines in docs/budgets.toml to 205"
            ]
        );
        let gone = problems("src/gone", 5);
        assert_eq!(gone.len(), 1);
        assert!(gone[0].starts_with("src/gone: "), "{gone:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn unknown_fields_are_refused() {
        assert!(parse("[[doc]]\npath = \"a\"\nmax = 1\n").is_err());
    }
}
