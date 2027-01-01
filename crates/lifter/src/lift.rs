//! A function through the levels, and a whole game to where no rule has
//! more to say.

use crate::facts::Type;
use crate::game::Game;
use crate::tree::{self, Prog};
use crate::value::{Fun, Op, Sig, Term, To};
use crate::{build, frame, infer, print, simp};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// The function at `k` as values.
pub fn values(g: &Game, k: u32) -> Result<&Fun, String> {
    let f = g.values.get(&k).ok_or("not settled")?.as_ref()?;
    match frame::holes(g, f) {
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
pub struct Lifted<'a> {
    pub values: &'a Fun,
    pub tree: Prog,
}

pub fn lift(g: &Game, k: u32) -> Result<Lifted<'_>, String> {
    safely(|| {
        let values = values(g, k)?;
        let tree = tree::program(g, values)?;
        Ok(Lifted { values, tree })
    })
}

pub fn text(g: &Game, l: &Lifted<'_>) -> String {
    print::rust(g, l.values, &l.tree, None)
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

/// What one function's lift depends on in another: how it is called and
/// what its arguments and result are.
fn face(g: &Game, k: u32) -> (Sig, Option<u32>, Vec<Option<Type>>) {
    let s = g.sigs[&k].clone();
    let types = (0..s.params.len()).map(|n| g.param(k, n).cloned());
    let types = types.chain([g.returns(k).cloned()]).collect();
    (s, g.bits.get(&k).copied(), types)
}

impl Game {
    /// Runs the rules that carry what one function shows to the others,
    /// until nothing is new. Gives the rounds it took.
    pub fn settle(&mut self) -> usize {
        let keys: Vec<u32> = self.blocks.keys().copied().collect();
        let mut redo = keys.clone();
        for round in 1..=40 {
            let done: Vec<(u32, Result<Fun, String>)> = (redo.par_iter())
                .map(|&k| (k, safely(|| settled(self, k))))
                .collect();
            self.values.extend(done);
            let before: BTreeMap<u32, _> = keys.iter().map(|&k| (k, face(self, k))).collect();
            let values = std::mem::take(&mut self.values);
            let fs: Vec<&Fun> = values.values().flatten().collect();
            let said: Vec<(u32, (Vec<bool>, u32))> =
                fs.par_iter().map(|f| (f.key, own(self, f))).collect();
            let new = infer::round(self, &fs);
            for (k, (read, b)) in said {
                let s = self.sigs.get_mut(&k).unwrap();
                if s.ret == 1 && b != !0 {
                    self.bits.insert(k, b);
                } else {
                    self.bits.remove(&k);
                }
                for (p, r) in s.params.iter_mut().zip(read) {
                    p.read = r;
                }
                // Nobody said how many it takes: as many as it looks at.
                if !s.given {
                    while s.params.pop_if(|p| !p.read).is_some() {}
                }
            }
            let moved: BTreeSet<u32> = (keys.iter().copied())
                .filter(|&k| before[&k] != face(self, k))
                .collect();
            let calls = |f: &Fun| {
                let mut ops = f.ops.iter();
                ops.any(|o| matches!(o, Op::Call(To::Fn(k), _) if moved.contains(k)))
            };
            redo = (values.iter())
                .filter(|(k, f)| moved.contains(k) || f.as_ref().map_or(!moved.is_empty(), calls))
                .map(|(&k, _)| k)
                .collect();
            self.values = values;
            if new == 0 && redo.is_empty() {
                return round;
            }
        }
        40
    }
}
