//! What the check says of each function, kept by the factory's cache
//! ([`crate::kept`]), so that an edit has only those checked again that it
//! changed something for. A verdict decides whether a function gets the new
//! form: one that is out of date lets wrong code through.
//!
//! What is kept is what [`check::alone`] says: a function's own verdict, with
//! nothing in it of what is the matter with others. That is added each time
//! ([`check::told`]). It is the same whoever asks, for which functions, and
//! on however many threads ([`crate::mem::Mem::begin`]).
//!
//! **What one goes by, and how each is in its key.** Of all functions, in
//! the name of their shelf ([`shelf`]):
//!
//! - how a check is done: [`CHECK`] and [`THEIRS`], the sources that do it,
//!   with the compiler, its flags and every dependency's version, as
//!   `build.rs` found them;
//! - the level and the number of runs;
//! - the ROM, all of it: callees run for real, and what is loaded is there;
//! - which addresses are functions, where each has its result and what
//!   registers it keeps, which ones divide, and the words of RAM that hold
//!   a device's address: a pointer may lead to any of them.
//!
//! Of one function, in its own key ([`key`]), everything that the check asks
//! the other levels for, as they answered:
//!
//! - its values, the same before any rule was at them, and what is worked
//!   out of both beforehand ([`check::Checker::made`]: its stretches of code,
//!   waits, frame, roles of its words, numbers worth trying);
//! - at [`Level::Tree`] its tree, and of each place in that how big what it
//!   is in is, and whether the print has a reference there;
//! - of it and those it calls by name: the signature, the same by the code
//!   alone, the bits given back, the types of arguments and result with what
//!   they point to, and whether it is converted;
//! - where a callee isn't converted but has values, which are then tried
//!   ([`check`]'s `shown`), all of this of that one too;
//! - what is written in the facts that it may have to take on trust, as the
//!   verdict says it, and who says so;
//! - what it is known to be given: devices, memory, narrow words;
//! - how much of its frame its callees get at.
//!
//! Names that are only for the reader aren't in it: a name alone changes no
//! verdict. A test holds the sources of the check to this: what they ask of
//! a file that isn't one of them has to be listed there.

use crate::book::Book;
use crate::check::{self, Checker, Level, Others, Said, Trust};
use crate::facts::{By, Type};
use crate::game::Game;
use crate::kept::{self, Key};
use crate::mem::Mem;
use crate::tree::{K, Local, Place, Prog};
use crate::value::{Fun, Par, Sig};
use codegen::pass_cache::factory;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{Result as Wrote, Write};

// Which ones: `build.rs` reads them.
#[cfg(test)]
include!("verdicts/sources.rs");

/// How many runs a verdict that heads a print starts with; the check adds
/// what it steers.
pub const RUNS: usize = 16;

/// What is written to it, in one word.
#[derive(Default)]
pub struct Digest(blake3::Hasher);

impl Write for Digest {
    fn write_str(&mut self, s: &str) -> Wrote {
        self.0.update(s.as_bytes());
        Ok(())
    }
}

impl Digest {
    /// Where one thing ends counts too.
    pub fn bytes(&mut self, b: &[u8]) {
        self.0.update(&(b.len() as u64).to_le_bytes());
        self.0.update(b);
    }
    pub fn key(&self) -> Key {
        *self.0.finalize().as_bytes()
    }
}

/// What a function's verdict goes by, or why it isn't converted, and those
/// it is told with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rests {
    pub key: Result<Key, String>,
    pub others: Others,
}

fn sig(s: &Sig, out: &mut dyn Write) -> Wrote {
    let Sig {
        name: _,
        params,
        ret,
        given,
    } = s;
    for Par { name: _, bits } in params {
        write!(out, "{bits:x},")?;
    }
    write!(out, "{ret}{given};")
}

/// The values of `f`.
pub(crate) fn values(f: &Fun, out: &mut dyn Write) -> Wrote {
    let Fun {
        key,
        sig: s,
        ops,
        blocks,
        objs,
        frame,
        at,
        // What a fact may call them, and what is said of the lift.
        origin: _,
        fired: _,
        small: _,
        by_hand,
        assumed: _,
    } = f;
    sig(s, out)?;
    write!(
        out,
        "{key:x}{ops:?}{blocks:?}{objs:?}{frame:?}{at:?}{by_hand}"
    )
}

/// The tree, and what its places are in.
fn tree(g: &Game, p: &Prog, out: &mut dyn Write) -> Wrote {
    let Prog {
        key,
        name: _,
        vars,
        objs,
        lent,
        even,
        frame,
        ret,
        body,
        nparams,
        moved,
    } = p;
    for v in vars {
        let Local {
            name: _,
            t,
            param,
            from: _,
            origins: _,
        } = v;
        write!(out, "{t:?}{param:?},")?;
    }
    for (_, at, t) in objs {
        write!(out, "{at}{t:?},")?;
    }
    write!(
        out,
        "{key:x}{lent:?}{even:?}{frame}{ret:?}{body:?}{nparams}{moved:?}"
    )?;
    for s in &moved.unless {
        write!(out, "{:?}", check::in_memory(g, s))?;
    }
    let mut wrote = Ok(());
    let mut place = |at: &Place| {
        let (size, by) = (
            crate::run::size(g, p, at),
            crate::run::referred(g, p, at) as u8,
        );
        wrote = wrote.and_then(|()| write!(out, "{size:x}:{by},"));
    };
    crate::shape::stores(body, &mut place);
    crate::shape::walk_all(body, &mut |x| {
        if let K::Read(at) | K::Addr(at) = &x.k {
            place(at);
        }
    });
    wrote
}

fn ty(g: &Game, t: Option<&Type>, out: &mut dyn Write) -> Wrote {
    let to = t.and_then(Type::to);
    let size = to.map(|t| g.size(t));
    write!(out, "{t:?}{size:x?}{:x?};", to.map(|t| g.objects(t)))
}

/// What is asked of `k` by who calls it, or checks it.
fn face(g: &Game, k: u32, out: &mut dyn Write) -> Wrote {
    write!(out, "\n{k:x} ")?;
    let (s, code) = (g.sigs.get(&k), g.code.get(&k));
    for s in [s, code].into_iter().flatten() {
        sig(s, out)?;
    }
    let n = |s: Option<&Sig>| s.map_or(0, |s| s.params.len());
    for n in 0..n(s).max(n(code)) {
        ty(g, g.param(k, n), out)?;
    }
    ty(g, g.returns(k), out)?;
    let converted = crate::lift::values(g, k).is_ok();
    write!(out, "{:x?}{}{converted}", g.bits.get(&k), g.unread(k))
}

/// What a run of `f` beside the ARM code goes by, whatever is beside it.
fn runs(g: &Game, f: &Fun, out: &mut dyn Write) -> Wrote {
    values(f, out)?;
    Checker::new(g, f, &BTreeSet::new(), None).made(out)?;
    write!(out, "{:?}", crate::frame::lent(g, f))?;
    for n in 0..g.sigs.get(&f.key).map_or(0, |s| s.params.len()) {
        let at = (f.key, n);
        let (borne, memory) = (g.borne.contains(&at), g.memory.given(f.key, n));
        write!(out, "{borne}{memory}{:x?},", g.devices.params.get(&at))?;
    }
    face(g, f.key, out)?;
    check::named(f).try_for_each(|k| face(g, k, out))
}

/// The key of `k`'s verdict.
fn key(g: &Game, k: u32, level: Level) -> Result<Key, String> {
    let mut out = Digest::default();
    let wrote = match level {
        Level::Values => runs(g, crate::lift::values(g, k)?, &mut out),
        Level::Tree => {
            let l = crate::lift::lift(g, k)?;
            runs(g, l.values, &mut out).and_then(|()| tree(g, &l.tree, &mut out))
        }
    };
    let f = crate::lift::values(g, k)?;
    let mut more = || -> Wrote {
        for t in Trust::all(g, f) {
            let by = t.by(g);
            let who = (by.written(), by.of_ours(), by >= By::Decompilation);
            write!(out, "{t:?}{}{who:?}", t.say(g))?;
        }
        for c in check::named(f).filter(|c| *c != k) {
            if crate::lift::values(g, c).is_err()
                && let Some(Ok(f)) = g.values.get(&c)
            {
                write!(out, "{:?}", crate::frame::missing(g, f))?;
                runs(g, f, &mut out)?;
            }
        }
        Ok(())
    };
    wrote.and_then(|()| more()).expect("nothing can fail here");
    Ok(out.key())
}

/// What each of `ks` rests on.
pub fn rests(g: &Game, ks: &[u32], level: Level) -> BTreeMap<u32, Rests> {
    let mut others = check::others(g, ks);
    let keys: Vec<_> = ks.par_iter().map(|&k| (k, key(g, k, level))).collect();
    let of = |(k, key)| {
        let others = others.remove(&k).unwrap_or_default();
        (k, Rests { key, others })
    };
    keys.into_iter().map(of).collect()
}

/// Where the verdicts on this game are kept, with all that every one of them
/// goes by.
pub fn shelf(g: &Game, level: Level, runs: usize) -> String {
    let mut out = Digest::default();
    out.bytes(env!("CHECK_VERSION").as_bytes());
    out.bytes(format!("{level:?} {runs}").as_bytes());
    out.bytes(g.rom);
    let mut all = || -> Wrote {
        for &k in g.sigs.keys() {
            let has = g.blocks.contains_key(&k);
            write!(out, "{k:x}{has}{}{:?}", g.result(k), g.kept(k))?;
        }
        write!(out, "{:x?}{:x?}", g.divides, g.devices.words)
    };
    all().expect("nothing can fail here");
    format!("verdicts/{}", name(&out.key()))
}

/// A key as text.
pub fn name(k: &Key) -> String {
    k.iter().map(|b| format!("{b:02x}")).collect()
}

/// The verdicts on `ks`, of which `who` says what they rest on, from `shelf`.
/// `make` checks those that aren't there.
pub fn said<'a>(
    shelf: &str,
    ks: &[u32],
    who: &dyn Fn(u32) -> &'a Rests,
    make: &mut dyn FnMut(&[u32]) -> Result<Vec<Said>, String>,
) -> Result<Vec<(u32, Said)>, String> {
    let mut todo: BTreeSet<u32> = ks.iter().copied().collect();
    todo.extend(ks.iter().flat_map(|&k| who(k).others.all()));
    let of: BTreeMap<Key, u32> = (todo.iter())
        .filter_map(|&k| Some((*who(k).key.as_ref().ok()?, k)))
        .collect();
    let want: Vec<Key> = (todo.iter())
        .filter_map(|&k| who(k).key.as_ref().ok().copied())
        .collect();
    let have = kept::get(shelf, &want, &mut |new| {
        let ks: Vec<u32> = new.iter().map(|k| of[k]).collect();
        make(&ks)
    })?;
    let said = |k: u32| match &who(k).key {
        Ok(key) => have[key].clone(),
        Err(e) => Said::NotConverted(e.clone()),
    };
    let said: BTreeMap<u32, Said> = todo.into_iter().map(|k| (k, said(k))).collect();
    let told = |&k: &u32| (k, check::told(k, &who(k).others, &said));
    Ok(ks.iter().map(told).collect())
}

/// [`check::all`], with only those checked that nobody has checked yet.
pub fn all(g: &Game, ks: &[u32], level: Level, runs: usize) -> Vec<(u32, Said)> {
    let base = Mem::new(g.rom);
    if factory().is_none() {
        return check::all(g, ks, level, runs, &base);
    }
    let mut rest = rests(g, ks, level);
    let others: BTreeSet<u32> = rest.values().flat_map(|r| r.others.all()).collect();
    let more: Vec<u32> = others
        .into_iter()
        .filter(|k| !rest.contains_key(k))
        .collect();
    rest.extend(rests(g, &more, level));
    let mut make = |ks: &[u32]| Ok(check::alone(g, ks, level, runs, &base));
    said(&shelf(g, level, runs), ks, &|k| &rest[&k], &mut make).expect("a check doesn't fail")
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
        let said = check::alone(g, ks, Level::Tree, RUNS, &Mem::new(g.rom));
        eprintln!("checked {} functions in {:.1?}", ks.len(), t.elapsed());
        Ok(said)
    };
    let name =
        |k: u32| (by.get(&k)).map_or(format!("f_{:08x}", k & !1), |&i| b.pages[i].name.clone());
    let heads: Vec<(usize, String)> = said(&b.shelf, &ks, &|k| &b.pages[by[&k]].rests, &mut make)?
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
