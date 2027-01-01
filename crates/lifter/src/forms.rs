//! Which functions a build takes from here and which stay in today's form,
//! for as long as there are two lifters. Only what the check holds right is
//! taken, leaning on no more than what the decompilation or a person says.

use crate::check::{Level, Said, all, by_pointer};
use crate::game::Game;
use crate::mem::Mem;
use crate::value::{Fun, Op, To};
use codegen::func::{Plan, exits};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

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

/// Each of `ks`. `sites` are the calls through a pointer that the holes file
/// of today's lift gives a register to pass.
pub fn forms(g: &Game, ks: &[u32], runs: usize, sites: &BTreeSet<u32>) -> Vec<Form> {
    let said = all(g, ks, Level::Tree, runs, &Mem::new(g.rom));
    let hands = hands_on(g, sites);
    let gives = gives_more(g);
    let one = |(k, s): &(u32, Said)| {
        let why = match (hands.contains(k), gives.contains(k)) {
            (true, _) => Some("is between a register and who reads it as it came"),
            (_, true) => Some("is called for more than a result in r0"),
            _ => None,
        };
        form(g, *k, s, why)
    };
    said.par_iter().map(one).collect()
}

/// The functions that may call one which reads a register as its caller left
/// it, or call one of these. Today's form passes the register all the way
/// down; what is made here passes arguments only.
fn hands_on(g: &Game, sites: &BTreeSet<u32>) -> BTreeSet<u32> {
    let mut of: BTreeMap<u32, Vec<u32>> = Default::default();
    let mut todo = vec![];
    for (&k, f) in &g.values {
        let Ok(f) = f else { continue };
        let live = f.live();
        let mut ops = f.ops.iter().zip(&live);
        let passes = |at: u32| sites.contains(&at) || sites.contains(&(at + 2));
        if ops.any(|(o, &live)| live && matches!(o, Op::Entry(4..=11)))
            || by_pointer(f).any(|c| passes(c.0))
        {
            todo.push(k);
        }
        for &e in f.live_blocks().flat_map(|b| &f.blocks[b].effs) {
            if let Op::Call(To::Fn(c), _) = f.ops[e] {
                of.entry(c).or_default().push(k);
            }
        }
    }
    let mut out = BTreeSet::new();
    while let Some(k) = todo.pop() {
        if out.insert(k) {
            todo.extend(of.get(&k).into_iter().flatten());
        }
    }
    out
}

/// The functions that code written by hand calls for what they leave in other
/// registers than r0, which is all that one made here gives: whatever is
/// called where something reads what nobody defines.
fn gives_more(g: &Game) -> BTreeSet<u32> {
    let odd = |k: u32| {
        let why = crate::lift::values(g, k).err();
        why.is_some_and(|e| e.contains("Undef(") || e.contains("nothing defines"))
    };
    let all = g.blocks.iter().filter(|b| odd(*b.0));
    let ends = all.flat_map(|(_, f)| f.blocks.values().flat_map(|b| exits(g.ctx, b)));
    ends.filter_map(|e| match e.plan {
        Plan::Call { target, .. } | Plan::Static(target) => Some(target),
        _ => None,
    })
    .collect()
}

fn form(g: &Game, k: u32, s: &Said, needs: Option<&str>) -> Form {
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
    if let Some(why) = needs {
        return stays(why.into());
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
    let mut n = BTreeMap::new();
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
