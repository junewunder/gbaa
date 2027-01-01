//! Which functions a build takes from here and which stay in today's form,
//! for as long as there are two lifters. Only what the check holds right,
//! without leaning on anything, is taken.

use crate::check::{Level, Said, all};
use crate::game::Game;
use crate::mem::Mem;
use crate::value::{Fun, Op, To};
use rayon::prelude::*;

/// Why a function stays as it is.
pub type Why = String;

/// Each of `ks`: `None` if it is taken.
pub fn forms(g: &Game, ks: &[u32], runs: usize) -> Vec<(u32, Option<Why>)> {
    let said = all(g, ks, Level::Tree, runs, &Mem::new(g.rom));
    said.par_iter().map(|(k, s)| (*k, why(g, *k, s))).collect()
}

fn why(g: &Game, k: u32, s: &Said) -> Option<Why> {
    Some(match s {
        Said::NotConverted(e) => format!("not converted: {e}"),
        Said::NoRun(_) => "no run to compare".into(),
        Said::Differs(_) => "differs".into(),
        Said::AgreesIf(_) => "agrees only if a fact is right".into(),
        Said::Agrees(v) if v.rests.iter().any(|r| r.1 == "differs") => {
            "calls one that differs".into()
        }
        Said::Agrees(_) if g.values[&k].as_ref().is_ok_and(unpacks) => {
            "takes as long as its place in the cartridge says".into()
        }
        Said::Agrees(_) => {
            let printed = crate::lift::lift(g, k).map(|l| crate::lift::text(g, &l));
            if printed.is_ok_and(|t| t.faults.is_empty()) {
                return None;
            }
            "its print isn't what was checked".into()
        }
    })
}

/// Whether how long it takes goes by where it is: the BIOS unpacks from a
/// cartridge at the pace its caller's place sets.
fn unpacks(f: &Fun) -> bool {
    let mut all = f.live_blocks().flat_map(|b| &f.blocks[b].effs);
    all.any(|&e| matches!(f.ops[e], Op::Call(To::Swi(0x11 | 0x12), _)))
}

/// How many stay for each reason, the most first. What a reason says of one
/// function alone (a register, an address) is left out.
pub fn counts<'a>(all: impl Iterator<Item = &'a Why>) -> Vec<(String, usize)> {
    let mut n = std::collections::BTreeMap::new();
    for w in all {
        let word = |w: &str| match w.contains(|c: char| c.is_ascii_digit()) {
            true => "..".to_string(),
            false => w.to_string(),
        };
        let kind: Vec<String> = w.split(' ').map(word).collect();
        *n.entry(kind.join(" ")).or_default() += 1;
    }
    let mut n: Vec<_> = n.into_iter().collect();
    n.sort_by_key(|x| std::cmp::Reverse(x.1));
    n
}
