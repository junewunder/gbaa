//! Where the deterministic side is stuck: what it had to print raw, guess or
//! label, each by the code address it comes from, so that two runs' lists
//! can be compared.

use crate::shape::{walk_all, walk_place};
use crate::tree::{Facts, Maker, Prog, S};
use crate::value::{Fun, Op, To, V, W};
use crate::world::World;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Spot {
    pub f: u32,
    pub kind: &'static str,
    /// A code address, a stack offset or a count.
    pub at: i64,
    pub say: String,
}

fn term(f: &Fun, v: V) -> String {
    match &f.ops[v] {
        Op::Param(n) => f
            .sig
            .params
            .get(*n)
            .map(|p| p.name.clone())
            .unwrap_or(format!("arg{n}")),
        Op::Const(c) => format!("{c:#x}"),
        _ => format!("v{v}"),
    }
}

pub fn of(w: &World, facts: &Facts, f: &Fun, p: &Prog) -> Vec<Spot> {
    let m = Maker::new(
        w,
        f,
        facts,
        crate::simp::maybe_bits(f, &|f, v| facts.narrow(f, v)),
    );
    let live = f.live();
    let mut out = vec![];
    let mut push = |kind, at: i64, say: String| {
        out.push(Spot {
            f: f.key,
            kind,
            at,
            say,
        })
    };
    for b in f.live_blocks() {
        for &e in &f.blocks[b].effs {
            let at = f.at.get(&e).copied().unwrap_or(0) as i64;
            let (wd, a, store) = match f.ops[e] {
                Op::Load(wd, a) => (wd, a, false),
                Op::Store(wd, a, _) => (wd, a, true),
                Op::Call(To::Ptr(t), ref args) => {
                    if m.arity(e, t).is_none() && !args.is_empty() {
                        push(
                            "args",
                            at,
                            format!(
                                "v{e} = call *{} with {} arguments: how many are real?",
                                term(f, t),
                                args.len()
                            ),
                        );
                    }
                    continue;
                }
                _ => continue,
            };
            // The hardware's registers have names everywhere.
            if f.konst(a)
                .is_some_and(|c| c >> 24 == 4 || c >> 24 == 5 || c >> 24 == 7)
            {
                continue;
            }
            if m.typed_access(e, wd, a, &live) {
                continue;
            }
            let (terms, c, sp) = m.parts(a);
            let mut s: Vec<String> = terms
                .iter()
                .map(|&(v, k)| {
                    if k == 1 {
                        term(f, v)
                    } else {
                        format!("{}*{k}", term(f, v))
                    }
                })
                .collect();
            if let Some(o) = sp {
                s.insert(0, format!("&stack[{o}]"));
            }
            if c != 0 || s.is_empty() {
                s.push(format!("{c:#x}"));
            }
            push(
                "raw",
                at,
                format!(
                    "{} u{} at {}",
                    if store { "store" } else { "load" },
                    8 * wd.bytes(),
                    s.join(" + ")
                ),
            );
        }
    }
    for o in f.objs.iter().filter(|o| o.guess) {
        push(
            "stack",
            o.off as i64,
            format!("stack object at {}: {} bytes is a guess", o.off, o.size),
        );
    }
    let mut n = 0;
    fn labels(s: &[S], n: &mut i64) {
        for s in s {
            match s {
                S::Block(_, a) => {
                    *n += 1;
                    labels(a, n);
                }
                S::If(_, a, b) => {
                    labels(a, n);
                    labels(b, n);
                }
                S::Loop(_, a) | S::While(_, _, a) | S::For(_, _, _, _, a) => labels(a, n),
                S::Match(_, c, d) => {
                    c.iter().for_each(|c| labels(&c.1, n));
                    labels(d, n);
                }
                _ => {}
            }
        }
    }
    labels(&p.body, &mut n);
    for i in 0..n {
        push(
            "label",
            i,
            "a labelled block: code several ways jump to".into(),
        );
    }
    let _ = (
        walk_all as fn(&[S], &mut dyn FnMut(&crate::tree::X)),
        walk_place as fn(&crate::tree::Place, &mut dyn FnMut(&crate::tree::X)),
        W::B,
    );
    let mut seen = BTreeSet::new();
    out.retain(|s| seen.insert((s.kind, s.at)));
    out
}
