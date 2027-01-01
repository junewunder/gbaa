//! A whole game printed, kept on disk. Several sessions read one game at
//! once and mostly ask again about what hasn't changed: only the first to
//! ask after an edit waits for it.

use crate::game::Game;
use crate::lift::{lift, text};
use crate::print::Text;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// One function, printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// Its address, without the Thumb bit.
    pub at: u32,
    pub name: String,
    /// Its text, or a remark that says why there is none.
    pub text: String,
    /// What the things it uses are for ([`crate::print::Text::uses`]).
    pub uses: BTreeSet<String>,
    /// What the check's verdict on it goes by ([`crate::verdicts`]), if it is
    /// converted.
    pub rests: Option<String>,
}

/// Every function of a game, in the order of their addresses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Book {
    pub pages: Vec<Page>,
}

const PAGE: char = '\u{c}';
const USE: char = '\u{b}';

impl Book {
    pub fn print(g: &Game) -> Book {
        let page = |&k: &u32| {
            let name = g.sigs[&k].name.clone();
            let l = lift(g, k);
            let converted = l.is_ok();
            let print = match l {
                Ok(l) => text(g, &l),
                Err(e) => Text {
                    text: format!("// {name}: not converted: {e}\n"),
                    uses: BTreeSet::new(),
                    faults: BTreeSet::new(),
                },
            };
            let page = Page {
                at: k & !1,
                name,
                text: print.text,
                uses: print.uses,
                rests: None,
            };
            (page, converted)
        };
        let keys: Vec<u32> = g.blocks.keys().copied().collect();
        let (pages, converted): (Vec<Page>, Vec<bool>) = keys.par_iter().map(page).unzip();
        let mut b = Book { pages };
        let mut of = crate::verdicts::rests(g, &b);
        for (k, (p, converted)) in keys.iter().zip(b.pages.iter_mut().zip(converted)) {
            p.rests = of.remove(k).filter(|_| converted);
        }
        b
    }

    fn write(&self) -> String {
        let page = |p: &Page| {
            let uses: String = p.uses.iter().map(|u| format!("{USE}{u}")).collect();
            let rests = p.rests.as_deref().unwrap_or("-");
            format!("{PAGE}{:08x} {} {rests}\n{}{uses}", p.at, p.name, p.text)
        };
        self.pages.iter().map(page).collect()
    }

    fn read(s: &str) -> Option<Book> {
        let page = |p: &str| {
            let (head, text) = p.split_once('\n')?;
            let (at, name) = head.split_once(' ')?;
            let (name, rests) = name.rsplit_once(' ')?;
            let mut parts = text.split(USE).map(String::from);
            Some(Page {
                at: u32::from_str_radix(at, 16).ok()?,
                name: name.into(),
                text: parts.next()?,
                uses: parts.collect(),
                rests: (rests != "-").then(|| rests.into()),
            })
        };
        let pages = s.split(PAGE).skip(1).map(page).collect::<Option<_>>()?;
        Some(Book { pages })
    }

    /// The book for `key`, from `dir` or made by `print` and left there.
    pub fn kept(
        dir: &Path,
        key: &str,
        print: impl FnOnce() -> Result<Book, String>,
    ) -> Result<Book, String> {
        let at = dir.join(key);
        if let Some(b) = std::fs::read_to_string(&at)
            .ok()
            .and_then(|s| Book::read(&s))
        {
            return Ok(b);
        }
        let b = print()?;
        replace(dir, key, &b.write());
        Ok(b)
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        let hex = name.strip_prefix("0x").or_else(|| name.strip_prefix("f_"));
        match hex.and_then(|h| u32::from_str_radix(h, 16).ok()) {
            Some(a) => self.pages.binary_search_by_key(&(a & !1), |p| p.at).ok(),
            None => self.pages.iter().position(|p| p.name == name),
        }
    }

    /// The lines that call each function or take its address, by its name,
    /// each with who has it.
    pub fn calls(&self) -> BTreeMap<&str, Vec<(&str, &str)>> {
        let mut by: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
        for p in &self.pages {
            by.entry(&p.name).or_default();
        }
        for p in &self.pages {
            // Not a function's own first line.
            let code = p.text.lines().skip_while(|l| !l.starts_with("pub fn"));
            for l in code.skip(1) {
                let mut seen = Vec::new();
                for (i, _) in l.match_indices('(') {
                    let word = |c: char| c == '_' || c.is_alphanumeric();
                    let from = l[..i].rfind(|c| !word(c)).map_or(0, |n| n + 1);
                    // `func!(a)` hands `a` to whoever calls it later.
                    let n = match l[..i].ends_with("func!") {
                        true => l[i + 1..].split(|c| !word(c)).next().unwrap_or(""),
                        false => &l[from..i],
                    };
                    if !seen.contains(&n)
                        && let Some(v) = by.get_mut(n)
                    {
                        seen.push(n);
                        v.push((&p.name, l.trim()));
                    }
                }
            }
        }
        by
    }
}

/// Writes `key` in `dir`, whole or not at all: others read it meanwhile. A
/// disk that is full costs only the time.
pub(crate) fn replace(dir: &Path, key: &str, text: &str) {
    let part = dir.join(format!("{key}.{}", std::process::id()));
    let kept = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&part, text))
        .and_then(|()| std::fs::rename(&part, dir.join(key)));
    if kept.is_ok() {
        sweep(dir);
    }
}

/// Leaves the newest files.
fn sweep(dir: &Path) {
    let Ok(all) = std::fs::read_dir(dir) else {
        return;
    };
    let mut all: Vec<(std::time::SystemTime, PathBuf)> = all
        .filter_map(|e| {
            let e = e.ok()?;
            Some((e.metadata().ok()?.modified().ok()?, e.path()))
        })
        .collect();
    all.sort();
    let old = all.len().saturating_sub(40);
    for (_, p) in all.into_iter().take(old) {
        // Another session may have swept it already.
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book() -> Book {
        let page = |at, name: &str, text: &str| Page {
            at,
            name: name.into(),
            text: text.into(),
            uses: ["Actor: who acts".to_string()].into(),
            rests: (at != 24).then(|| format!("r{at}")),
        };
        Book {
            pages: vec![
                page(
                    8,
                    "a",
                    "pub fn a() {\n    a_b(1);\n    b(b(2));\n    x = func!(a);\n}\n",
                ),
                page(16, "b", "pub fn b(x: u32) -> u32 {\n    x\n}\n"),
                page(24, "c", "// c: not converted: b(1)\n"),
            ],
        }
    }

    #[test]
    fn a_book_reads_back_and_is_printed_once() {
        let b = book();
        assert_eq!(Book::read(&b.write()).unwrap(), b);
        let dir = std::env::temp_dir().join(format!("gbaa-book-{}", std::process::id()));
        assert_eq!(Book::kept(&dir, "k", || Ok(book())).unwrap(), b);
        let again = Book::kept(&dir, "k", || Err("printed twice".into()));
        assert_eq!(again.unwrap(), b);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_line_that_calls_is_found_once_and_by_the_whole_name() {
        let b = book();
        let calls = b.calls();
        assert_eq!(calls["b"], [("a", "b(b(2));")]);
        assert_eq!(calls["a"], [("a", "x = func!(a);")]);
        assert!(calls["c"].is_empty());
        assert_eq!(
            (b.find("0x11"), b.find("c"), b.find("f_00000008")),
            (Some(1), Some(2), Some(0))
        );
    }
}
