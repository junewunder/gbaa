//! What the check says of each function, for the head of its print, kept on
//! disk. Checking a whole game takes minutes, so only those that are shown
//! are checked, and only what a verdict rests on makes a new one.

use crate::book::{Book, replace};
use crate::check::{Level, all};
use crate::game::Game;
use crate::mem::Mem;
use crate::value::{Op, To};
use codegen::names::sha1_hex;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

/// How many runs a verdict starts with; the check adds what it steers.
const RUNS: usize = 16;
/// How many verdicts are kept of earlier edits, which someone may undo or
/// another session may still have.
const KEPT: usize = 60_000;

/// What ends a whole line of the file.
const END: &str = " ;";

/// What a verdict on `k` comes from but for those it calls: its values, its
/// print, what was said of how it and they are called.
fn own(g: &Game, k: u32, text: &str) -> String {
    let mut s = String::from(text);
    let mut face = |k: u32| {
        let f = k & !1;
        let sig = g.sigs.get(&k);
        let _ = write!(s, "{k:x} {sig:?} {:?} {}", g.bits.get(&k), g.unread(k));
        let of = |p| (g.facts.said(&p)).map(|t| (t.by, t.is.clone()));
        let n = sig.map_or(0, |s| s.params.len());
        for n in 0..n {
            // A made-up callee fills as much as its pointers point to.
            let size = g.param(k, n).and_then(|t| t.to()).map(|t| g.size(t));
            let borne = g.borne.contains(&(k, n));
            let said = of(crate::facts::Spot::Param(f, n));
            let devices = g.devices.params.get(&(k, n));
            let _ = write!(s, "{said:?} {size:?} {borne} {devices:?}");
        }
        let (ret, takes) = (of(crate::facts::Spot::Returns(f)), g.facts.takes(f));
        let _ = write!(s, "{ret:?} {takes:?}");
    };
    face(k);
    let f = crate::lift::values(g, k);
    if let Ok(f) = f {
        calls(f).into_iter().for_each(&mut face);
    }
    match f {
        Ok(f) => {
            for at in f.at.values() {
                if let Some(n) = g.facts.passes(*at) {
                    let _ = write!(s, "{at:x} passes {n}");
                }
            }
            for (o, t) in g.facts.stack(k & !1) {
                let _ = write!(s, "stack {o:x} {t:?}");
            }
            // How far what it lends gets, through any number of calls.
            let _ = write!(s, "{:?} {:?}", crate::frame::lent(g, f), g.devices.words);
            s + &f.text(&|_| None)
        }
        Err(e) => s + &e,
    }
}

fn calls(f: &crate::value::Fun) -> BTreeSet<u32> {
    let to = |o: &Op| match o {
        Op::Call(To::Fn(k), _) => Some(*k),
        _ => None,
    };
    f.ops.iter().filter_map(to).collect()
}

/// What each function's verdict goes by, all of it, in one word: a kept one
/// is good for the same.
pub(crate) fn rests(g: &Game, b: &Book) -> BTreeMap<u32, String> {
    let keys: Vec<u32> = g.blocks.keys().copied().collect();
    let own: BTreeMap<u32, String> = (keys.par_iter().zip(&b.pages))
        .map(|(&k, p)| (k, sha1_hex(own(g, k, &p.text).as_bytes())))
        .collect();
    let givers = crate::check::givers(g, &keys);
    // Whether those it calls are right is in its verdict, and whether those
    // are whose arguments it takes for all there are: each goes by those it
    // calls in turn.
    let with = |k: &u32, each: &BTreeMap<u32, String>, callers: bool| {
        let mut who = crate::lift::values(g, *k).map_or(BTreeSet::new(), calls);
        if callers {
            who.extend(givers.get(k).into_iter().flatten().map(|c| c.0));
        }
        let all = std::iter::once(k).chain(&who);
        let s: String = all.filter_map(|k| each.get(k)).cloned().collect();
        (*k, sha1_hex(s.as_bytes()))
    };
    let one: BTreeMap<u32, String> = (keys.par_iter()).map(|k| with(k, &own, false)).collect();
    (keys.par_iter()).map(|k| with(k, &one, true)).collect()
}

/// Puts its verdict on top of each of the pages `at`, and checks no others.
/// `dir` keeps them, for `key`: a ROM and a build of this program. `load`
/// gives the game, if `g` isn't it yet and something has to be checked.
pub fn head(
    b: &mut Book,
    at: &[usize],
    (dir, key): (&Path, &str),
    g: &mut Option<Game>,
    load: impl FnOnce() -> Result<Game, String>,
) -> Result<(), String> {
    let old = std::fs::read_to_string(dir.join(key)).unwrap_or_default();
    let mut known: BTreeMap<String, String> = (old.lines())
        // What a crash cut off has no end.
        .filter_map(|l| l.strip_suffix(END)?.split_once(' '))
        .map(|(k, l)| (k.to_string(), l.to_string()))
        .collect();
    let of = |i: &usize| b.pages[*i].rests.as_deref();
    let new = at
        .iter()
        .filter(|i| of(i).is_some_and(|r| !known.contains_key(r)));
    let new: BTreeSet<usize> = new.copied().collect();
    if !new.is_empty() {
        let t = std::time::Instant::now();
        let g = match g {
            Some(g) => g,
            None => g.insert(load()?),
        };
        let name = |k: u32| g.name(k).unwrap_or(format!("f_{:08x}", k & !1));
        let keys: Vec<u32> = g.blocks.keys().copied().collect();
        let ks: Vec<u32> = new.iter().map(|&i| keys[i]).collect();
        let said = all(g, &ks, Level::Tree, RUNS, &Mem::new(g.rom));
        for (i, (_, s)) in new.iter().zip(said) {
            let line = s.line(&name).replace('\n', " ");
            known.insert(of(i).unwrap().to_string(), line);
        }
        let now: BTreeSet<&str> = b.pages.iter().filter_map(|p| p.rests.as_deref()).collect();
        let few = known.len() <= KEPT;
        let keep = known.iter().filter(|k| few || now.contains(k.0.as_str()));
        let text: String = keep.map(|(k, l)| format!("{k} {l}{END}\n")).collect();
        replace(dir, key, &text);
        eprintln!("checked {} functions in {:.1?}", new.len(), t.elapsed());
    }
    let heads: BTreeMap<usize, String> = (at.iter())
        // One that isn't converted says so itself.
        .filter_map(|i| Some((*i, known[of(i)?].clone())))
        .collect();
    for (i, h) in heads {
        b.pages[i].text.insert_str(0, &format!("// {h}\n"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lift::tests::settled;

    /// The heads of the two functions of `lift::tests`, and how many
    /// verdicts are kept after.
    fn heads(dir: &Path, facts: &str) -> (Vec<String>, usize) {
        let g = settled(facts);
        let mut b = Book::print(&g);
        let all: Vec<usize> = (0..b.pages.len()).collect();
        head(&mut b, &all, (dir, "k"), &mut Some(g), || {
            Err("had it".into())
        })
        .unwrap();
        let first = |p: &crate::book::Page| p.text.lines().next().unwrap().to_string();
        let kept = std::fs::read_to_string(dir.join("k")).unwrap();
        (b.pages.iter().map(first).collect(), kept.lines().count())
    }

    #[test]
    fn only_what_is_shown_is_checked_and_the_game_is_only_asked_for_then() {
        let dir = std::env::temp_dir().join(format!("gbaa-shown-{}", std::process::id()));
        let b = Book::print(&settled(""));
        let heads = |at: &[usize], load: fn() -> Result<Game, String>| {
            let mut b = b.clone();
            head(&mut b, at, (&dir, "k"), &mut None, load).unwrap();
            let pages = b.pages.iter().enumerate();
            let with = pages.filter(|(_, p)| p.text.starts_with("// agrees"));
            with.map(|x| x.0).collect::<Vec<_>>()
        };
        let last = b.pages.len() - 1;
        assert_eq!(heads(&[last], || Ok(settled(""))), [last]);
        assert_eq!(heads(&[last], || panic!("checked again")), [last]);
        let all: Vec<usize> = (0..=last).collect();
        assert!(heads(&all, || Ok(settled(""))).len() > 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_verdict_is_made_again_only_when_what_it_rests_on_changes() {
        let dir = std::env::temp_dir().join(format!("gbaa-verdicts-{}", std::process::id()));
        let (first, n) = heads(&dir, "");
        assert!(
            first.iter().any(|l| l.starts_with("// agrees")),
            "{first:?}"
        );
        assert_eq!(heads(&dir, ""), (first.clone(), n));
        // A global neither mentions: nothing to do.
        let other = "[global.0x03001000]\nname = { is = \"x\", by = \"person\" }";
        assert_eq!(heads(&dir, other), (first, n));
        // What `get` gives is its caller's business too.
        let narrow = "[function.0x08000024]\nreturns = { is = \"u8\", by = \"person\" }";
        let (now, more) = heads(&dir, narrow);
        // And its caller's: whether that one is right is in its verdict.
        assert_eq!(more, n + 3);
        assert!(now.iter().any(|l| l.contains("agrees if")), "{now:?}");
        // How big a thing it is given a pointer to is, too.
        let size = |n: u32| {
            format!(
                "[struct.A]\nsize = {{ is = {n}, by = \"person\" }}\n[function.0x08000024]\n\
                 param.0.type = {{ is = \"struct A *\", by = \"person\" }}"
            )
        };
        let (_, small) = heads(&dir, &size(8));
        let (_, big) = heads(&dir, &size(64));
        assert!(small > more && big > small);
        // A line cut off is no verdict.
        let (at, whole) = (dir.join("k"), heads(&dir, ""));
        let text = std::fs::read_to_string(&at).unwrap();
        let cut: String = (text.lines())
            .map(|l| format!("{}\n", &l[..l.len().min(47)]))
            .collect();
        std::fs::write(&at, cut).unwrap();
        assert_eq!(heads(&dir, "").0, whole.0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
