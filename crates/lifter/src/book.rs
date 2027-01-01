//! A whole game printed. Several sessions read one game at once and mostly
//! ask again about what hasn't changed: the factory's cache keeps it
//! ([`crate::kept`]), so only the first to ask after an edit waits for it.

use crate::check::Level;
use crate::game::Game;
use crate::lift::{lift, text};
use crate::print::Text;
use crate::verdicts::{RUNS, Rests, rests, shelf};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// One function, printed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    pub key: u32,
    /// Its address, without the Thumb bit.
    pub at: u32,
    pub name: String,
    /// Its text, or a remark that says why there is none.
    pub text: String,
    /// What the things it uses are for ([`crate::print::Text::uses`]).
    pub uses: BTreeSet<String>,
    /// What the check's verdict on it goes by.
    pub rests: Rests,
}

/// Every function of a game, in the order of their addresses.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Book {
    /// Where the verdicts on them are ([`crate::verdicts::shelf`]).
    pub shelf: String,
    /// What those go by that is no part of their keys.
    pub words: crate::view::Words,
    pub pages: Vec<Page>,
}

impl Book {
    pub fn print(g: &Game) -> Book {
        let keys: Vec<u32> = g.blocks.keys().copied().collect();
        let mut of = rests(g, &keys, Level::Tree);
        let rest: Vec<Rests> = keys.iter().map(|k| of.remove(k).unwrap()).collect();
        let page = |(&k, rests): (&u32, Rests)| {
            let name = g.sigs[&k].name.clone();
            let print = match lift(g, k) {
                Ok(l) => text(g, &l),
                Err(e) => Text {
                    text: format!("// {name}: not converted: {e}\n"),
                    uses: BTreeSet::new(),
                    globals: BTreeSet::new(),
                    faults: BTreeSet::new(),
                },
            };
            Page {
                key: k,
                at: k & !1,
                name,
                text: print.text,
                uses: print.uses,
                rests,
            }
        };
        Book {
            shelf: shelf(g, RUNS),
            words: g.devices.words.clone(),
            pages: keys.par_iter().zip(rest).map(page).collect(),
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn book() -> Book {
        let page = |at, name: &str, text: &str| Page {
            key: at,
            at,
            name: name.into(),
            text: text.into(),
            uses: ["Actor: who acts".to_string()].into(),
            rests: Rests {
                key: Err("not asked".into()),
                others: Default::default(),
            },
        };
        Book {
            words: Default::default(),
            shelf: String::new(),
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
