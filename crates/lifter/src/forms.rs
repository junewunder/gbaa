//! Which functions a build takes from here and which stay in today's form,
//! for as long as there are two lifters. Only what the check holds right is
//! taken, leaning on no more than what the decompilation or a person says.

use crate::check::{Level, Said, all};
use crate::game::Game;
use crate::mem::Mem;
use crate::value::{Fun, Op, To};
use rayon::prelude::*;

/// Why a function stays as it is.
pub type Why = String;

/// What is said of one function.
pub struct Form {
    pub k: u32,
    /// `None` if it is taken.
    pub stays: Option<Why>,
    /// What the check didn't see of one that is taken. Should a build with it
    /// go wrong, these are the first to look at.
    pub unseen: Vec<&'static str>,
}

pub fn forms(g: &Game, ks: &[u32], runs: usize) -> Vec<Form> {
    let said = all(g, ks, Level::Tree, runs, &Mem::new(g.rom));
    (said.par_iter().map(|(k, s)| form(g, *k, s))).collect()
}

fn form(g: &Game, k: u32, s: &Said) -> Form {
    let stays = |why: String| Form {
        k,
        stays: Some(why),
        unseen: vec![],
    };
    let v = match s {
        Said::NotConverted(e) => return stays(format!("not converted: {e}")),
        Said::NoRun(_) => return stays("no run to compare".into()),
        Said::Differs(_) => return stays("differs".into()),
        Said::AgreesIf(v) if !v.sure => return stays("agrees only if a guess is right".into()),
        Said::AgreesIf(v) | Said::Agrees(v) => v,
    };
    if v.rests.iter().any(|r| r.1 == "differs") {
        return stays("calls one that differs".into());
    }
    if g.values[&k].as_ref().is_ok_and(unpacks) {
        return stays("takes as long as its place in the cartridge says".into());
    }
    let printed = crate::lift::lift(g, k).map(|l| crate::lift::text(g, &l));
    if !printed.is_ok_and(|t| t.faults.is_empty()) {
        return stays("its print isn't what was checked".into());
    }
    let unseen = [
        (!v.unreached.is_empty(), "code no run reached"),
        (v.runs == 0 && v.ends, "no run to its end"),
        (v.spent, "stopped early"),
    ];
    Form {
        k,
        stays: None,
        unseen: unseen.iter().filter(|x| x.0).map(|x| x.1).collect(),
    }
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
