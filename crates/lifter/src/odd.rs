//! What a function takes and gives in places that C has no word for: r4-r11,
//! r12 and the flags, more of r0-r3 than its prototype says, and more than
//! one result. Code written by hand does all of it, and so do the compiler's
//! own helpers, which a name alone says too little of.
//!
//! Nobody guesses who does. A function that reads a register as it came takes
//! it, and who calls it passes what is there; one that goes by what a call
//! left has it given by who was called. Each may ask for more in turn, so the
//! two go round with the other rules ([`crate::lift`]) until nobody asks.
//!
//! Only what something live reads is asked for. What a function put by on the
//! stack to give it back is not what it takes: a local of C that nothing set
//! is in such a register, and has what was there before.

use crate::facts::Spot;
use crate::frame::lacks;
use crate::game::Game;
use crate::unset::{How, Use};
use crate::value::{At, Fun, Op, Par, Sig, To, V, Why};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// Who has to take what, and who to give what.
#[derive(Default)]
pub struct Asked {
    takes: BTreeSet<(u32, At)>,
    gives: BTreeSet<(u32, At)>,
}

impl Asked {
    fn of(g: &Game, f: &Fun) -> Asked {
        let mut a = Asked::default();
        // Who writes one by hand keeps what C does, whatever the code it
        // stands for does to its saved registers.
        if !g.is_by_hand(f.key) {
            a.gives.extend(f.spoils.iter().map(|&r| (f.key, r)));
        }
        for (why, _) in lacks(g, f) {
            match why {
                Why::Came(At::Reg(13..)) => {}
                Why::Came(at) => _ = a.takes.insert((f.key, at)),
                Why::Left(Some(k), at) => _ = a.gives.insert((k, at)),
                _ => {}
            }
        }
        a
    }
    pub fn or(mut self, other: Asked) -> Asked {
        self.takes.extend(other.takes);
        self.gives.extend(other.gives);
        self
    }
}

/// What `f` makes something of though only a call left it there, and nobody
/// has said so yet: it is another result of who was called. C may have a local
/// there that not every way sets, and the machine reads what was left either
/// way. To ask only once every rule is through: until then a function may look
/// as if it read what it doesn't ([`Game::settle`]).
pub fn left(g: &Game, f: &Fun) -> Asked {
    let all = crate::unset::junk(g, f);
    // Where a way leaves such a result as it came, what came is what it gives.
    let as_it_came = |u: &Use| match (u.how, u.why) {
        (How::Back(n), Why::Came(at)) => {
            let known = at == At::Reg(0) && f.sig.given;
            (!known && f.sig.gives.get(n) == Some(&at)).then_some((f.key, at))
        }
        _ => None,
    };
    // Who says for sure that it gives none is told ([`crate::astray`]).
    let guess = |u: &&Use| match u.why {
        Why::Mute(k) => !g.facts.settled(&Spot::Returns(k & !1)),
        _ => true,
    };
    let mut gives: BTreeSet<(u32, At)> = all.iter().filter(guess).filter_map(Use::of).collect();
    if g.silent(f) {
        gives.insert((f.key, At::Reg(0)));
    }
    Asked {
        takes: all.iter().filter_map(as_it_came).collect(),
        gives,
    }
}

/// Has each function of `fs` get what it needs, and give what it changes, by
/// its signature and those of whom it calls; `first` are the same before any
/// rule.
pub fn grant(g: &mut Game, fs: &[&Fun], first: &mut BTreeMap<u32, Sig>) {
    let all = (fs.par_iter().map(|f| Asked::of(g, f))).reduce(Asked::default, Asked::or);
    give(g, &all, first);
}

/// Has each of these functions take and give what is asked. Gives those that
/// didn't.
pub fn give(g: &mut Game, all: &Asked, first: &mut BTreeMap<u32, Sig>) -> BTreeSet<u32> {
    let mut new = BTreeSet::new();
    for &(k, at) in &all.takes {
        for s in [first.get_mut(&k), g.sigs.get_mut(&k)] {
            let Some(s) = s.filter(|s| s.takes(at).is_none()) else {
                continue;
            };
            let name = match at == At::arg(s.params.len()) {
                true => format!("a{}", s.params.len()),
                false => at.to_string(),
            };
            s.params.push(Par { name, at, bits: !0 });
            new.insert(k);
        }
    }
    for &(k, at) in &all.gives {
        for s in [first.get_mut(&k), g.sigs.get_mut(&k)] {
            if let Some(s) = s.filter(|s| !s.gives.contains(&at)) {
                s.gives.push(at);
                s.gives.sort();
                new.insert(k);
            }
        }
    }
    new
}

/// The registers of r4-r11 that functions ask their callers for though nobody
/// has anything to pass: each caller by name has in it what it came with, all
/// the way up to one that is called through a pointer, or by the machine.
/// Such a register is a local that not every way sets, so none of them takes
/// it any more ([`Game::nobodys`]). One that a function reads and doesn't put
/// by it was given, whoever calls it. And one that turned out not to matter
/// (a field set in it, and the rest of it, too) is nobody's to pass.
pub fn unpassed(g: &mut Game, first: &mut BTreeMap<u32, Sig>) -> BTreeSet<u32> {
    type Place = (u32, At);
    let asked = |p: &&Par| matches!(p.at, At::Reg(4..=11));
    let mut all: BTreeSet<Place> = (g.sigs.iter())
        .flat_map(|(&k, s)| s.params.iter().filter(asked).map(move |p| (k, p.at)))
        .collect();
    if all.is_empty() {
        return BTreeSet::new();
    }
    // What is passed, and what only hands on what came: from whom to whom.
    let (mut passed, mut on) = (BTreeSet::new(), BTreeSet::<(Place, Place)>::new());
    for (k, f) in &g.values {
        let Ok(f) = f else {
            // It shows nothing of what it passes.
            let to = g.blocks.get(k).map(|f| crate::callers::goes(g, f));
            let to: BTreeSet<u32> = to.into_iter().flatten().collect();
            passed.extend(all.iter().filter(|p| to.contains(&p.0)));
            continue;
        };
        let live = f.live();
        for v in (0..f.ops.len()).filter(|&v| live[v]) {
            let Op::Call(To::Fn(to), args) = &f.ops[v] else {
                continue;
            };
            for (p, &a) in g.sigs[to].params.iter().zip(args).filter(|p| asked(&p.0)) {
                match f.ops[a] {
                    Op::Param(n) => _ = on.insert(((f.key, f.sig.params[n].at), (*to, p.at))),
                    Op::Entry(r) => _ = on.insert(((f.key, At::Reg(r)), (*to, p.at))),
                    Op::Undef(_) => {}
                    _ => _ = passed.insert((*to, p.at)),
                }
            }
        }
    }
    // What came in r0-r3 is an argument like any other.
    passed.extend(on.iter().filter(|o| !all.contains(&o.0)).map(|o| o.1));
    while let Some(&(_, to)) = (on.iter()).find(|o| passed.contains(&o.0) && !passed.contains(&o.1))
    {
        passed.insert(to);
    }
    let unread = |p: &Place| {
        !g.sigs[&p.0]
            .takes(p.1)
            .is_some_and(|n| g.sigs[&p.0].params[n].read())
    };
    all.retain(|p| !passed.contains(p) || unread(p));
    // Of these, those that are its own, or are only handed on to one's own.
    let own = |p @ &(k, at): &Place| match &g.values[&k] {
        Ok(f) => unread(p) || f.saves.contains(&at) || !reads(f, at),
        Err(_) => false,
    };
    all.retain(own);
    while let Some(&(p, _)) = (on.iter()).find(|(p, to)| {
        let puts_by = |f: &Fun| f.saves.contains(&p.1);
        all.contains(p)
            && !unread(p)
            && !passed.contains(to)
            && !all.contains(to)
            && !g.values[&p.0].as_ref().is_ok_and(puts_by)
    }) {
        all.remove(&p);
    }
    for (k, at) in &all {
        for s in [first.get_mut(k), g.sigs.get_mut(k)].into_iter().flatten() {
            s.params.retain(|p| p.at != *at);
        }
    }
    g.nobodys.extend(all.iter().copied());
    all.into_iter().map(|p| p.0).collect()
}

/// Whether `f` does more with what it was given at `at` than hand it on to a
/// function called by name.
fn reads(f: &Fun, at: At) -> bool {
    let live = f.live();
    let its = |v: V| matches!(f.ops[v], Op::Param(n) if f.sig.params[n].at == at);
    let more = |o: &Op| !matches!(o, Op::Call(To::Fn(_), _)) && o.any_use(its);
    (0..f.ops.len()).any(|v| live[v] && more(&f.ops[v]))
        || (f.live_blocks()).any(|b| f.blocks[b].term.uses().into_iter().any(its))
}

/// Whether C has a word for all that it takes and gives.
pub fn plain(s: &Sig) -> bool {
    let all = s.params.iter().enumerate();
    all.into_iter().all(|(n, p)| p.at == At::arg(n))
        && matches!(s.gives[..], [] | [At::Reg(0)] | [At::Reg(0), At::Reg(1)])
}

/// Where such a function finds what it takes and leaves what it gives, each
/// in its turn, for over its print.
pub fn line(s: &Sig) -> Option<String> {
    (!plain(s)).then(|| format!("// {}", places(s)))
}

/// Where a function finds what it takes and leaves what it gives.
pub fn places(s: &Sig) -> String {
    let all = |at: Vec<At>| match at.is_empty() {
        true => "nothing".to_string(),
        false => at.iter().map(At::to_string).collect::<Vec<_>>().join(", "),
    };
    let takes = all(s.params.iter().map(|p| p.at).collect());
    format!("in: {takes}; out: {}", all(s.gives.clone()))
}
