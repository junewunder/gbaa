//! Experiment D: over a whole game, which functions still need the stack
//! pointer once saved registers, spills and arguments are values, and why.

use crate::frame::{Escape, escapes};
use crate::value::{Fun, Op, To};
use crate::world::World;
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Count {
    /// By what they need: nothing, objects of known size, objects of
    /// guessed size, not converted.
    pub need: BTreeMap<&'static str, usize>,
    /// Functions by why an object stays in memory.
    pub why: BTreeMap<&'static str, usize>,
    pub objects: usize,
    pub guessed: usize,
    pub failed: BTreeMap<String, usize>,
}

fn why(w: &World, f: &Fun, e: &Escape) -> &'static str {
    match e {
        Escape::Arg(To::Fn(k), n) => {
            let t = w
                .sigs
                .get(k)
                .and_then(|s| s.params.get(*n))
                .map(|p| p.ty.as_str())
                .unwrap_or("");
            if t.starts_with("void") {
                "passed as void * (memcpy, SetMonData)"
            } else if t.is_empty() {
                "passed to a function with no prototype"
            } else {
                "passed as a typed pointer"
            }
        }
        Escape::Arg(To::Swi(_), _) => "passed to the BIOS",
        Escape::Arg(..) => "passed through a function pointer",
        Escape::Stored => "its address is stored",
        Escape::Computed => {
            let _ = f;
            "indexed at run time"
        }
    }
}

pub fn count(w: &World, rs: &[(u32, Result<Fun, String>)]) -> Count {
    let mut c = Count::default();
    for (_, r) in rs {
        let f = match r {
            Ok(f) => f,
            Err(e) => {
                *c.need.entry("4 not converted").or_default() += 1;
                *c.failed.entry(e.clone()).or_default() += 1;
                continue;
            }
        };
        let used: Vec<_> = {
            let live = f.live();
            let at: Vec<i32> = f
                .ops
                .iter()
                .enumerate()
                .filter(|(v, _)| live[*v])
                .filter_map(|(_, o)| if let Op::Sp(o) = o { Some(*o) } else { None })
                .collect();
            f.objs
                .iter()
                .filter(|b| {
                    at.iter()
                        .any(|o| (b.off..b.off + b.size as i32).contains(o))
                })
                .collect()
        };
        c.objects += used.len();
        c.guessed += used.iter().filter(|o| o.guess).count();
        let k = if used.is_empty() {
            "1 no stack memory at all"
        } else if used.iter().any(|o| o.guess) {
            "3 locals with an address, a size guessed"
        } else {
            "2 locals with an address, sizes known"
        };
        *c.need.entry(k).or_default() += 1;
        let mut ws: Vec<&'static str> = escapes(f)
            .values()
            .flatten()
            .map(|e| why(w, f, e))
            .collect();
        ws.sort();
        ws.dedup();
        for x in ws {
            *c.why.entry(x).or_default() += 1;
        }
    }
    c
}
