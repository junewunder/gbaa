//! What the check says of each function, kept by the factory's cache
//! ([`crate::kept`]), so that an edit has only those checked again that it
//! changed something for. A verdict decides whether a function gets the new
//! form: one that is out of date lets wrong code through.
//!
//! What is kept is what [`check::one`] says: a function's own verdict, with
//! nothing in it of what is the matter with others. That is added each time
//! ([`check::told`]). It is the same whoever asks, for which functions, and
//! on however many threads ([`crate::mem::Mem::begin`]).
//!
//! **What one goes by** is a [`Whole`] and a [`View`], which are all that the
//! check is given, and the code that does it; its key is the hash of both, as
//! they are, and of that code ([`crate::view`] says why nothing is left out).
//! The whole is the same for all of a game, so it is in the name of their
//! shelf ([`shelf`]), with the code and the number of runs: then no page of
//! another one is ever looked at.
//!
//! And it goes by which words hold devices' addresses, of those it asked for.
//! They are kept with it ([`Kept`]). Where one is otherwise now, it isn't
//! good, and another is made under the key that comes after ([`nth`]).

use crate::book::Book;
use crate::check::{self, Level, Others, Said};
use crate::game::Game;
use crate::kept::{self, Key};
use crate::mem::Mem;
use crate::view::{View, Whole, Words, holds};
use crate::views::{self, Kept};
use codegen::pass_cache::factory;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

/// How many runs a verdict that heads a print starts with; the check adds
/// what it steers.
pub const RUNS: usize = 16;

/// What is put in it, in one word. Lengths count: the standard library puts
/// them before whatever has one.
#[derive(Default)]
pub struct Digest(blake3::Hasher);

impl Hasher for Digest {
    fn write(&mut self, b: &[u8]) {
        self.0.update(b);
    }
    fn finish(&self) -> u64 {
        unreachable!("a key is more than that")
    }
}

/// The key of a thing.
pub fn of(x: &impl Hash) -> Key {
    let mut h = Digest::default();
    x.hash(&mut h);
    *h.0.finalize().as_bytes()
}

/// What a function's verdict goes by, or why it isn't converted, and those
/// it is told with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rests {
    pub key: Result<Key, String>,
    pub others: Others,
}

/// What each of `ks` rests on.
pub fn rests(g: &Game, ks: &[u32], level: Level) -> BTreeMap<u32, Rests> {
    let mut others = views::others(g, ks);
    let keys: Vec<_> = ks
        .par_iter()
        .map(|&k| (k, views::at(g, k, level).map(|v: View| of(&v))))
        .collect();
    let with = |(k, key)| {
        let others = others.remove(&k).unwrap_or_default();
        (k, Rests { key, others })
    };
    keys.into_iter().map(with).collect()
}

/// Where the verdicts on this game are kept, with all that every one of them
/// goes by.
pub fn shelf(g: &Game, runs: usize) -> String {
    let w: Whole = views::whole(g);
    format!("verdicts/{}", name(&of(&(env!("CHECK_VERSION"), runs, w))))
}

/// A key as text.
pub fn name(k: &Key) -> String {
    k.iter().map(|b| format!("{b:02x}")).collect()
}

/// The key of the verdict that is made where `n` were kept under `k` and none
/// of them is good any more.
fn nth(k: &Key, n: usize) -> Key {
    match n {
        0 => *k,
        n => of(&(k, n)),
    }
}

/// The verdicts on `ks`, of which `who` says what they rest on, from `shelf`.
/// `make` checks those that aren't there.
pub fn said<'a>(
    shelf: &str,
    words: &Words,
    ks: &[u32],
    who: &dyn Fn(u32) -> &'a Rests,
    make: kept::Make<u32, Kept>,
) -> Result<Vec<(u32, Said)>, String> {
    let mut todo: BTreeSet<u32> = ks.iter().copied().collect();
    todo.extend(ks.iter().flat_map(|&k| who(k).others.all()));
    let mut said: BTreeMap<u32, Said> = BTreeMap::new();
    todo.retain(|&k| match &who(k).key {
        Ok(_) => true,
        Err(e) => {
            said.insert(k, Said::NotConverted(e.clone()));
            false
        }
    });
    for n in 0.. {
        let key = |k: u32| nth(who(k).key.as_ref().unwrap(), n);
        let want: Vec<Key> = todo.iter().map(|&k| key(k)).collect();
        let of: BTreeMap<Key, u32> = todo.iter().map(|&k| (key(k), k)).collect();
        let have = kept::get(shelf, &want, kept::Few::Make, &mut |new| {
            let ks: Vec<u32> = new.iter().map(|k| of[k]).collect();
            make(&ks)
        })?;
        for (key, kept) in have {
            if holds(&kept.asked, words) {
                let k = of[&key];
                todo.remove(&k);
                said.insert(k, kept.said);
            }
        }
        if todo.is_empty() {
            break;
        }
    }
    let told = |&k: &u32| (k, check::told(k, &who(k).others, &said));
    Ok(ks.iter().map(told).collect())
}

/// [`views::all`], with only those checked that nobody has checked yet.
pub fn all(g: &Game, ks: &[u32], level: Level, runs: usize) -> Vec<(u32, Said)> {
    let base = Mem::new(g.rom);
    if factory().is_none() {
        return views::all(g, ks, level, runs, &base);
    }
    let mut rest = rests(g, ks, level);
    let others: BTreeSet<u32> = rest.values().flat_map(|r| r.others.all()).collect();
    let more: Vec<u32> = others
        .into_iter()
        .filter(|k| !rest.contains_key(k))
        .collect();
    rest.extend(rests(g, &more, level));
    let mut make = |ks: &[u32]| Ok(views::each(g, ks, level, runs, &base));
    said(
        &shelf(g, runs),
        &g.devices.words,
        ks,
        &|k| &rest[&k],
        &mut make,
    )
    .expect("a check doesn't fail")
}

/// Puts its verdict on top of each of the pages `at`, and checks no others.
/// `load` gives the game, if `g` isn't it yet and something has to be
/// checked.
pub fn head(
    b: &mut Book,
    at: &[usize],
    g: &mut Option<Game>,
    load: impl FnOnce() -> Result<Game, String>,
) -> Result<(), String> {
    let by: BTreeMap<u32, usize> = (b.pages.iter().enumerate())
        .map(|(i, p)| (p.key, i))
        .collect();
    let ks: BTreeSet<u32> = at.iter().map(|&i| b.pages[i].key).collect();
    let ks: Vec<u32> = ks.into_iter().collect();
    let mut load = Some(load);
    let mut make = |ks: &[u32]| {
        let g = match g {
            Some(g) => g,
            None => g.insert(load.take().ok_or("no game")?()?),
        };
        let t = std::time::Instant::now();
        let said = views::each(g, ks, Level::Tree, RUNS, &Mem::new(g.rom));
        eprintln!("checked {} functions in {:.1?}", ks.len(), t.elapsed());
        Ok(said)
    };
    let name =
        |k: u32| (by.get(&k)).map_or(format!("f_{:08x}", k & !1), |&i| b.pages[i].name.clone());
    let heads: Vec<(usize, String)> = said(
        &b.shelf,
        &b.words,
        &ks,
        &|k| &b.pages[by[&k]].rests,
        &mut make,
    )?
    .into_iter()
    // One that isn't converted says so itself.
    .filter(|(_, s)| !matches!(s, Said::NotConverted(_)))
    .map(|(k, s)| (by[&k], s.line(&name).replace('\n', " ")))
    .collect();
    for (i, h) in heads {
        b.pages[i].text.insert_str(0, &format!("// {h}\n"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
