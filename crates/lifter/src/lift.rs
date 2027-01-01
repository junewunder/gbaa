//! A function through the levels, and a whole game to where no rule has
//! more to say.

use crate::game::Game;
use crate::tree::{self, Prog};
use crate::value::{Fun, Op, Term};
use crate::{build, frame, infer, print, simp};
use rayon::prelude::*;
use std::collections::BTreeMap;

/// The function at `k` as values.
pub fn values(g: &Game, k: u32) -> Result<Fun, String> {
    let f = settled(g, k)?;
    match frame::holes(g, &f) {
        Some(h) => Err(h),
        None => Ok(f),
    }
}

/// The same with the holes left in: a value nothing defines is still there.
fn settled(g: &Game, k: u32) -> Result<Fun, String> {
    let mut f = build::build(g, k)?;
    let r = simp::Rules { w: g };
    let sizes = (g.facts.stack(k & !1))
        .filter_map(|(o, t)| Some((-(o as i32), g.size(t.ty.as_ref()?))))
        .collect();
    frame::resolve(g, &mut f, &r, &sizes)?;
    r.induction(&mut f);
    Ok(f)
}

/// The values, or why not, a panic in a rule included.
fn safely<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let f = std::panic::AssertUnwindSafe(f);
    std::panic::catch_unwind(f).unwrap_or(Err("a rule panicked".into()))
}

/// A function through every level.
pub struct Lifted {
    pub values: Fun,
    pub tree: Prog,
}

pub fn lift(g: &Game, k: u32) -> Result<Lifted, String> {
    safely(|| {
        let values = values(g, k)?;
        let tree = tree::program(g, &values)?;
        Ok(Lifted { values, tree })
    })
}

pub fn text(g: &Game, l: &Lifted) -> String {
    print::rust(g, &l.values, &l.tree, None)
}

/// What one function's values say of itself: the arguments it looks at and
/// the bits of its result.
fn own(g: &Game, f: &Fun) -> (Vec<bool>, u32) {
    let live = f.live();
    let mut read = vec![false; f.sig.params.len()];
    for v in (0..f.ops.len()).filter(|&v| live[v]) {
        if let Op::Param(n) = f.ops[v]
            && let Some(r) = read.get_mut(n)
        {
            *r = true;
        }
    }
    let m = simp::maybe_bits(f, &|f, v| g.narrow(f, v));
    let bits = f.live_blocks().fold(0, |s, b| match &f.blocks[b].term {
        Term::Ret(r) => s | r.first().map_or(0, |&v| m[v]),
        _ => s,
    });
    (read, bits)
}

impl Game {
    /// Runs the rules that carry what one function shows to the others,
    /// until nothing is new. Gives the rounds it took.
    pub fn settle(&mut self) -> usize {
        let keys: Vec<u32> = self.blocks.keys().copied().collect();
        for round in 1..=12 {
            let fs: Vec<Fun> = (keys.par_iter())
                .filter_map(|&k| safely(|| settled(self, k)).ok())
                .collect();
            let said: Vec<(u32, (Vec<bool>, u32))> =
                fs.par_iter().map(|f| (f.key, own(self, f))).collect();
            let mut new = infer::round(self, &fs);
            let mut bits = BTreeMap::new();
            for (k, (read, b)) in said {
                let s = self.sigs.get_mut(&k).unwrap();
                if s.ret == 1 && b != !0 {
                    bits.insert(k, b);
                }
                for (p, r) in s.params.iter_mut().zip(read) {
                    new += (p.read != r) as usize;
                    p.read = r;
                }
                // Nobody said how many it takes: as many as it looks at.
                if !s.given {
                    while s.params.pop_if(|p| !p.read).is_some() {}
                }
            }
            new += (self.bits != bits) as usize;
            self.bits = bits;
            if new == 0 {
                return round;
            }
        }
        12
    }
}
