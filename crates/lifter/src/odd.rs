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

use crate::frame::lacks;
use crate::game::Game;
use crate::value::{At, Fun, Par, Sig, Why};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// Who has to take what, and who to give what.
#[derive(Default)]
struct Asked {
    takes: BTreeSet<(u32, At)>,
    gives: BTreeSet<(u32, At)>,
}

impl Asked {
    fn of(g: &Game, f: &Fun) -> Asked {
        let mut a = Asked::default();
        a.gives.extend(f.spoils.iter().map(|&r| (f.key, r)));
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
    fn or(mut self, other: Asked) -> Asked {
        self.takes.extend(other.takes);
        self.gives.extend(other.gives);
        self
    }
}

/// Has each function of `fs` get what it needs, and give what it changes, by
/// its signature and those of whom it calls; `first` are the same before any
/// rule.
pub fn grant(g: &mut Game, fs: &[&Fun], first: &mut BTreeMap<u32, Sig>) {
    let all = (fs.par_iter().map(|f| Asked::of(g, f))).reduce(Asked::default, Asked::or);
    for (k, at) in all.takes {
        for s in [first.get_mut(&k), g.sigs.get_mut(&k)] {
            let Some(s) = s.filter(|s| s.takes(at).is_none()) else {
                continue;
            };
            let name = match at == At::arg(s.params.len()) {
                true => format!("a{}", s.params.len()),
                false => at.to_string(),
            };
            s.params.push(Par { name, at, bits: !0 });
        }
    }
    for (k, at) in all.gives {
        for s in [first.get_mut(&k), g.sigs.get_mut(&k)] {
            if let Some(s) = s.filter(|s| !s.gives.contains(&at)) {
                s.gives.push(at);
                s.gives.sort();
            }
        }
    }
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
    let all = |at: Vec<At>| match at.is_empty() {
        true => "nothing".to_string(),
        false => at.iter().map(At::to_string).collect::<Vec<_>>().join(", "),
    };
    let takes = all(s.params.iter().map(|p| p.at).collect());
    (!plain(s)).then(|| format!("// in: {takes}; out: {}", all(s.gives.clone())))
}
