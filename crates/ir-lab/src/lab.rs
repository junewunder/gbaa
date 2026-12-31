//! The loop: rules and inference to a fixed point, someone's facts, the
//! same again; and what each closed.

use crate::facts::Doc;
use crate::infer::{self, What};
use crate::spots::{self, Spot};
use crate::tree::{Facts, Prog};
use crate::value::Fun;
use crate::world::World;
use crate::{check, print, tree};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

pub struct St {
    pub w: World,
    pub facts: Facts,
    pub doc: Doc,
}

pub struct Out {
    pub f: Fun,
    pub p: Prog,
    pub text: String,
    pub spots: Vec<Spot>,
}

impl St {
    pub fn new(base: &World, bits: &Facts, doc: Doc) -> St {
        let mut facts = Facts {
            bits: bits.bits.clone(),
            ..Facts::default()
        };
        doc.into_facts(&mut facts);
        St {
            w: base.with(&doc),
            facts,
            doc,
        }
    }
    pub fn funs(&self) -> BTreeMap<u32, Fun> {
        let ks: Vec<u32> = self.w.funcs.keys().copied().collect();
        ks.par_iter()
            .filter_map(|&k| Some((k, quiet(|| crate::lower(&self.w, &self.facts, k))?)))
            .collect()
    }
    /// Inference to a fixed point; the rounds it took and what it found.
    pub fn settle(&mut self, base: &World, slots: bool) -> usize {
        let mut found = 0;
        for round in 0..12 {
            let fs: Vec<Fun> = self.funs().into_values().collect();
            let new = infer::round(&self.w, &self.facts, &fs);
            let mut d = if round == 0 {
                crate::learned::layouts(&self.w, &self.facts, &fs)
            } else {
                Doc::default()
            };
            let mut fields = 0;
            let mut slot = 0;
            for (k, t) in new {
                match k {
                    What::Param(f, i) => {
                        if self.doc.params.contains_key(&(f, i)) {
                            continue;
                        }
                        let n = self.w.sigs[&f]
                            .params
                            .get(i)
                            .map(|p| p.name.clone())
                            .unwrap_or(format!("a{i}"));
                        d.params.insert((f, i), (n, t));
                    }
                    What::Ret(f) => {
                        d.rets.insert(f, t);
                    }
                    What::Global(a) => {
                        d.globals.insert(a, (format!("g_{a:08x}"), t));
                    }
                    What::Field(s, o) => {
                        if let Some(x) = self
                            .doc
                            .structs
                            .get_mut(&s)
                            .and_then(|s| s.1.iter_mut().find(|f| f.0 == o && f.1 == "u32"))
                        {
                            x.1 = t;
                            fields += 1;
                        }
                    }
                    What::Case(k, i, c) => {
                        if !self.doc.cases.contains_key(&(k, i, c)) {
                            d.cases.insert((k, i, c), t);
                        }
                    }
                    What::Slot(s) => {
                        if slots && self.facts.slot_args.insert(s, t.parse().unwrap()).is_none() {
                            slot += 1;
                        }
                    }
                }
            }
            let n = d.count() + fields + slot;
            if n == 0 {
                break;
            }
            found += n;
            let slot_args = std::mem::take(&mut self.facts.slot_args);
            let doc = std::mem::take(&mut self.doc).over(&d);
            *self = St::new(base, &self.facts, doc);
            self.facts.slot_args = slot_args;
        }
        found
    }
    pub fn out(&self) -> BTreeMap<u32, Out> {
        self.funs()
            .into_par_iter()
            .filter_map(|(k, f)| {
                let p = quiet(|| tree::program(&self.w, &f, &self.facts))?.0;
                let text = quiet(|| Ok(print::rust(&self.w, &self.facts, &f, &p, None)))?;
                let spots = spots::of(&self.w, &self.facts, &f, &p);
                Some((k, Out { f, p, text, spots }))
            })
            .collect()
    }
}

fn quiet<T>(f: impl FnOnce() -> Result<T, String>) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .ok()?
        .ok()
}

/// Those of `ks` whose program disagrees with the ARM code.
pub fn wrong(st: &St, ks: &[u32], runs: usize, base: &crate::mem::Mem) -> BTreeMap<u32, String> {
    let m = std::sync::Mutex::new(base.clone());
    ks.par_iter()
        .map_init(
            || m.lock().unwrap().clone(),
            |m, &k| {
                let r = crate::lower(&st.w, &st.facts, k).and_then(|f| {
                    let p = tree::program(&st.w, &f, &st.facts)?.0;
                    Ok(check::check(&st.w, &f, m, runs, 7, &mut |c, m, i| {
                        c.tree(m, i, &p)
                    }))
                });
                match r {
                    Err(e) => Some((k, format!("not converted: {e}"))),
                    Ok(v) => v.wrong.map(|d| (k, d)),
                }
            },
        )
        .flatten()
        .collect()
}

pub fn kinds(o: &BTreeMap<u32, Out>, ks: Option<&BTreeSet<u32>>) -> BTreeMap<&'static str, usize> {
    let mut m = BTreeMap::new();
    for (k, o) in o {
        if ks.is_none_or(|s| s.contains(k)) {
            for s in &o.spots {
                *m.entry(s.kind).or_default() += 1;
            }
        }
    }
    m
}

fn opt<'a>(a: &'a [String], n: &str) -> Option<&'a String> {
    a.iter().position(|x| x == n).and_then(|i| a.get(i + 1))
}

fn read(w: &World, p: &str) -> Doc {
    let (d, bad) = Doc::parse(
        &std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{p}: {e}")),
        &|n| w.find(n),
    );
    for b in bad {
        println!("UNREAD {b}");
    }
    d
}

/// `spots NAME..`, `spots --files`, `loop GROUP FACTS`, `dossier GROUP OUT`.
pub fn main(w: World, bits: Facts, a: &[String]) {
    let mut st0 = St::new(&w, &bits, Doc::default());
    let t = std::time::Instant::now();
    let n = st0.settle(&w, true);
    println!("inference alone: {n} types in {:.0?}", t.elapsed());
    let o0 = st0.out();
    println!("before, whole game: {:?}", kinds(&o0, None));
    let group = |p: &str| -> BTreeSet<u32> {
        std::fs::read_to_string(p)
            .unwrap()
            .split_whitespace()
            .map(|n| w.find(n).unwrap_or_else(|| panic!("{n}?")))
            .collect()
    };
    let name = |k: u32| w.name(k).unwrap_or(format!("f_{k:08x}"));
    match a[0].as_str() {
        "spots" if a.iter().any(|x| x == "--files") => {
            let mut by: BTreeMap<String, Vec<u32>> = BTreeMap::new();
            for (k, i) in &w.alias.functions {
                if let Some(s) = &i.src
                    && w.funcs.contains_key(k)
                {
                    by.entry(s.clone()).or_default().push(*k);
                }
            }
            let mut r: Vec<_> = by
                .into_iter()
                .filter(|x| (20..=40).contains(&x.1.len()))
                .map(|(s, k)| {
                    (
                        k.iter()
                            .filter_map(|k| o0.get(k))
                            .map(|o| o.spots.len())
                            .sum::<usize>(),
                        k,
                        s,
                    )
                })
                .collect();
            r.sort_by_key(|a| std::cmp::Reverse(a.0));
            for (n, k, s) in r.iter().take(30) {
                println!(
                    "{n:5} {:3} {s} {:?}",
                    k.len(),
                    kinds(&o0, Some(&k.iter().copied().collect()))
                );
            }
        }
        // Every raw access of the game, by its shape.
        "spots" if a.iter().any(|x| x == "--sample") => {
            let mut r = check::Rng(9);
            let mut all: Vec<(u32, &Spot)> = o0
                .values()
                .flat_map(|o| &o.spots)
                .filter(|s| s.kind != "label")
                .map(|s| (r.next(), s))
                .collect();
            all.sort_by_key(|x| x.0);
            for (_, s) in all.iter().take(120) {
                println!("{} {:#x} in {}: {}", s.kind, s.at, name(s.f), s.say);
            }
        }
        // Every program with what was inferred, against the ARM code:
        // `spots --check RUNS`.
        "spots" if a.iter().any(|x| x == "--check") => {
            let ks: Vec<u32> = o0.keys().copied().collect();
            let bad = wrong(
                &st0,
                &ks,
                a.last().unwrap().parse().unwrap(),
                &crate::base(&w),
            );
            for (k, d) in &bad {
                println!("WRONG {}: {d}", name(*k));
            }
            println!("{} functions, {} differ", ks.len(), bad.len());
        }
        "spots" => {
            for k in crate::pick(&w, &a[1..]) {
                if let Some(o) = o0.get(&k) {
                    println!("{}", o.text);
                    for s in &o.spots {
                        println!("  {} {:#x}: {}", s.kind, s.at, s.say);
                    }
                }
            }
        }
        // Every function as it prints with the facts of FILE (or none):
        // `spots`' text, for a tool to cut up: `dump OUT [FACTS]`.
        "dump" => {
            let st;
            let o = if let Some(p) = a.get(2).filter(|x| !x.starts_with("--")) {
                let mut s = St::new(&w, &bits, read(&w, p));
                s.settle(&w, true);
                st = s;
                &st.out()
            } else {
                &o0
            };
            let mut t = String::new();
            for (k, o) in o {
                t.push_str(&format!("@@ {k:08x}\n{}\n", o.text));
            }
            std::fs::write(&a[1], t).unwrap();
        }
        // What an LLM reads: a folder with the group's programs, values and
        // spots.
        "dossier" => {
            let g = group(&a[1]);
            let mut t = String::new();
            for k in &g {
                let Some(o) = o0.get(k) else { continue };
                t.push_str(&format!("==== {} ====\n", name(*k)));
                let form = opt(a, "--form").map(String::as_str).unwrap_or("both");
                if form != "values" {
                    t.push_str(&format!(
                        "-- program\n{}-- variables: {}\n\n",
                        o.text,
                        print::table(&st0.w, &st0.facts, &o.f, &o.p)
                    ));
                }
                if form != "program" {
                    t.push_str(&format!("-- values\n{}\n", o.f.text(&|k| w.name(k))));
                }
                t.push_str("-- stuck\n");
                for s in &o.spots {
                    t.push_str(&format!(
                        "{} {}: {}\n",
                        s.kind,
                        if s.kind == "raw" || s.kind == "args" {
                            format!("{:#x}", s.at)
                        } else {
                            s.at.to_string()
                        },
                        s.say
                    ));
                }
                t.push('\n');
            }
            std::fs::write(&a[2], t).unwrap();
            println!("group before: {:?}", kinds(&o0, Some(&g)));
        }
        _ => {
            let g = group(&a[1]);
            println!("group before: {:?}", kinds(&o0, Some(&g)));
            let doc = read(&w, &a[2]);
            let trust = a.iter().any(|x| x == "--trust");
            let (doc, dropped) = if trust {
                (doc, 0)
            } else {
                accept(&w, &bits, &st0, &o0, doc, &name)
            };
            if let Some(p) = opt(a, "--kept") {
                std::fs::write(p, doc.lines(&name).join("\n")).unwrap();
            }
            println!("{} facts kept, {dropped} dropped", doc.count());
            // The facts, with nothing carried on from them.
            let direct = St::new(&w, &bits, doc.clone().over(&st0.doc));
            let o1 = direct.out();
            let mut all = St::new(&w, &bits, doc.clone());
            let n = all.settle(&w, true);
            let o2 = all.out();
            println!("inference with them: {n} types");
            let set = |o: &BTreeMap<u32, Out>| -> BTreeSet<(u32, &'static str, i64)> {
                o.values()
                    .flat_map(|o| o.spots.iter().map(|s| (s.f, s.kind, s.at)))
                    .collect()
            };
            let (s0, s1, s2) = (set(&o0), set(&o1), set(&o2));
            let about = doc.about();
            let mut c: BTreeMap<(&str, &str), usize> = BTreeMap::new();
            for s in s0.difference(&s2) {
                let wh = if g.contains(&s.0) {
                    "in the group"
                } else {
                    "outside it"
                };
                let how = match (s1.contains(s), about.contains(&s.0)) {
                    (false, true) => "1 by the facts, in a function they name",
                    (false, false) => "2 by the facts, in a function they don't name",
                    (true, true) => "3 by inference from them, in a function they name",
                    (true, false) => "4 by inference from them, in a function they don't name",
                };
                *c.entry((wh, how)).or_default() += 1;
            }
            for (k, n) in &c {
                println!("{n:5} closed {} {}", k.0, k.1);
            }
            println!("{:5} opened", s2.difference(&s0).count());
            println!("group after:  {:?}", kinds(&o2, Some(&g)));
            println!("after, whole game: {:?}", kinds(&o2, None));
            if let Some(p) = opt(a, "--settled") {
                std::fs::write(p, all.doc.lines(&name).join("\n")).unwrap();
                std::fs::write(format!("{p}.before"), st0.doc.lines(&name).join("\n")).unwrap();
            }
            let changed: Vec<u32> = o2
                .iter()
                .filter(|(k, o)| o0.get(k).is_none_or(|b| b.text != o.text))
                .map(|x| *x.0)
                .collect();
            let base = crate::base(&w);
            let bad = if trust {
                BTreeMap::new()
            } else {
                wrong(&all, &changed, 40, &base)
            };
            let was = wrong(&st0, &bad.keys().copied().collect::<Vec<_>>(), 1000, &base);
            println!(
                "{} functions print another way ({} outside the group), {} of them now differ from the ARM code",
                changed.len(),
                changed.iter().filter(|k| !g.contains(k)).count(),
                bad.keys().filter(|k| !was.contains_key(k)).count()
            );
            for (k, d) in bad.iter().filter(|x| !was.contains_key(x.0)) {
                println!("WRONG {}: {d}", name(*k));
            }
            // Each fact alone: what it closes that it doesn't name.
            if a.iter().any(|x| x == "--each") {
                let lines = doc.lines(&name);
                let mut far = 0;
                // A name closes nothing.
                let mut try_: Vec<usize> = (0..lines.len())
                    .filter(|&i| !lines[i].starts_with("name ") && !lines[i].starts_with("func "))
                    .collect();
                println!(
                    "{} of {} facts are names",
                    lines.len() - try_.len(),
                    lines.len()
                );
                let mut r = check::Rng(5);
                try_.sort_by_cached_key(|_| r.next());
                let n: usize = opt(a, "--each")
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(usize::MAX);
                for &i in try_.iter().take(n) {
                    let l = &lines[i];
                    let rest: Vec<&str> = lines
                        .iter()
                        .enumerate()
                        .filter(|x| x.0 != i)
                        .map(|x| x.1.as_str())
                        .collect();
                    let less = Doc::parse(&rest.join("\n"), &|n| w.find(n)).0;
                    let own = Doc::parse(l, &|n| w.find(n)).0.about();
                    let mut st = St::new(&w, &bits, less);
                    st.settle(&w, true);
                    let s = set(&st.out());
                    let lost: Vec<_> = s0.difference(&s2).filter(|x| s.contains(x)).collect();
                    let other = lost.iter().filter(|x| !own.contains(&x.0)).count();
                    far += (other > 0) as usize;
                    println!(
                        "FACT {:4} closed, {other:4} in other functions: {}",
                        lost.len(),
                        l.replace('\n', ";")
                    );
                }
                println!(
                    "{far} of {} facts tried close something in a function they don't name",
                    try_.len().min(n)
                );
            }
            if let Some(p) = opt(a, "--out") {
                let mut t = String::new();
                for k in &g {
                    if let (Some(x), Some(y)) = (o0.get(k), o2.get(k)) {
                        t.push_str(&format!(
                            "// ==== {} before\n{}\n// ==== after\n{}\n",
                            name(*k),
                            x.text,
                            y.text
                        ));
                        for s in &y.spots {
                            t.push_str(&format!("// stuck: {} {:#x}: {}\n", s.kind, s.at, s.say));
                        }
                    }
                }
                std::fs::write(p, t).unwrap();
            }
        }
    }
}

/// The facts that hold: a function that agreed and no longer does drops
/// the facts to blame.
fn accept(
    w: &World,
    bits: &Facts,
    st0: &St,
    o0: &BTreeMap<u32, Out>,
    doc: Doc,
    name: &dyn Fn(u32) -> String,
) -> (Doc, usize) {
    let base = crate::base(w);
    let mut lines = doc.lines(name);
    let parse = |l: &[String]| Doc::parse(&l.join("\n"), &|n| w.find(n)).0;
    let mut dropped = 0;
    let bad = |l: &[String], ks: Option<&[u32]>| -> BTreeMap<u32, String> {
        let st = St::new(w, bits, parse(l).over(&st0.doc));
        let ks: Vec<u32> = match ks {
            Some(k) => k.to_vec(),
            None => {
                let o = st.out();
                o0.iter()
                    .filter(|(k, b)| o.get(k).is_none_or(|o| o.text != b.text))
                    .map(|x| *x.0)
                    .collect()
            }
        };
        let mut b = wrong(&st, &ks, 40, &base);
        let was = wrong(st0, &b.keys().copied().collect::<Vec<_>>(), 1000, &base);
        b.retain(|k, _| !was.contains_key(k));
        b
    };
    for _ in 0..20 {
        let b = bad(&lines, None);
        let Some((&k, d)) = b.iter().next() else {
            break;
        };
        // The one fact without which it agrees; else every one about it.
        let one = (0..lines.len()).find(|&i| {
            let mut l = lines.clone();
            l.remove(i);
            bad(&l, Some(&[k])).is_empty()
        });
        match one {
            Some(i) => {
                println!("DROPPED {} ({}: {d})", lines[i].replace('\n', ";"), name(k));
                lines.remove(i);
                dropped += 1;
            }
            None => {
                let n = lines.len();
                lines.retain(|l| !Doc::parse(l, &|n| w.find(n)).0.about().contains(&k));
                println!("DROPPED {} facts about {} ({d})", n - lines.len(), name(k));
                dropped += n - lines.len();
                if n == lines.len() {
                    break;
                }
            }
        }
    }
    (parse(&lines), dropped)
}

/// As [`wrong`], with inputs made from what was known before (`was`): a
/// fact doesn't get to choose what it is tried on.
fn wrong_as(
    was: &St,
    o0: &BTreeMap<u32, Out>,
    st: &St,
    ks: &[u32],
    runs: usize,
    base: &crate::mem::Mem,
) -> bool {
    ks.iter().any(|&k| {
        let mut m = base.clone();
        let Ok((f, p)) = crate::lower(&st.w, &st.facts, k).and_then(|f| {
            let p = tree::program(&st.w, &f, &st.facts)?.0;
            Ok((f, p))
        }) else {
            return true;
        };
        check::check(&was.w, &o0[&k].f, &mut m, runs, 7, &mut |c, m, i| {
            c.with(&f).of(&st.w).tree(m, i, &p)
        })
        .wrong
        .is_some()
    })
}

/// `lie N RUNS`: facts that are wrong, one at a time, on functions that
/// agree; what the function and up to four callers then do.
pub fn lie(w: &World, bits: &Facts, n: usize, runs: usize) {
    use crate::value::{Op, To};
    let st0 = St::new(w, bits, Doc::default());
    let o0 = st0.out();
    let mut callers: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for (k, o) in &o0 {
        for op in &o.f.ops {
            if let Op::Call(To::Fn(c), _) = op {
                callers.entry(*c).or_default().insert(*k);
            }
        }
    }
    let ks: Vec<u32> = o0.keys().copied().collect();
    let structs: Vec<&String> = w
        .names
        .types
        .iter()
        .filter(|t| t.1.kind == "struct" && t.1.fields.len() > 3 && t.0.starts_with("struct "))
        .map(|t| t.0)
        .collect();
    let base = crate::base(w);
    let mut r = check::Rng(77);
    let mut by: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    let mut done = 0;
    while done < n {
        let k = r.one(&ks);
        let f = &o0[&k].f;
        let mut d = Doc::default();
        let kind = r.below(6);
        let say = match kind {
            0 | 1 if !f.sig.params.is_empty() => {
                let i = r.below(f.sig.params.len());
                let p = &f.sig.params[i];
                let ptr = p.ty.starts_with("struct ") && p.ty.ends_with('*');
                if kind == 0 && ptr {
                    d.params
                        .insert((k, i), (p.name.clone(), format!("{} *", r.one(&structs))));
                    "a parameter points to another struct"
                } else {
                    let t = match p.ty.as_str() {
                        "u16" => ["u8", "s16"][r.below(2)],
                        "s16" => ["u16", "s8"][r.below(2)],
                        "u8" => ["s8", "u8"][0],
                        "u32" | "s32" => ["u8", "u16"][r.below(2)],
                        _ => continue,
                    };
                    d.params.insert((k, i), (p.name.clone(), t.into()));
                    "a parameter's width or sign"
                }
            }
            2 if f.sig.ret == 1 => {
                let t = match f.sig.ret_ty.as_str() {
                    "u16" | "u32" | "s32" => "u8",
                    "s16" => "u16",
                    "u8" => "s8",
                    _ => continue,
                };
                d.rets.insert(k, t.into());
                "a result's width or sign"
            }
            3 if !f.objs.is_empty() => {
                let o = &f.objs[r.below(f.objs.len())];
                if o.size < 8 {
                    continue;
                }
                let s = (o.size / 2) & !3;
                d.locals.insert((k, o.off), (s, format!("u32[{}]", s / 4)));
                "a stack object half its size"
            }
            4 => {
                let live = f.live();
                let vs: Vec<(usize, usize)> = f
                    .ops
                    .iter()
                    .enumerate()
                    .filter(|x| live[x.0])
                    .filter_map(|(v, o)| {
                        if let Op::Call(To::Ptr(_), a) = o {
                            (!a.is_empty()).then_some((v, a.len()))
                        } else {
                            None
                        }
                    })
                    .collect();
                if vs.is_empty() {
                    continue;
                }
                let (v, n) = r.one(&vs);
                d.args.insert((k, v as u32), n - 1);
                "a call's last argument left out"
            }
            5 => {
                let live = f.live();
                let vs: Vec<usize> = (0..f.ops.len())
                    .filter(|&v| {
                        live[v]
                            && matches!(
                                f.ops[v],
                                Op::Load(crate::value::W::W, _) | Op::Call(To::Fn(_), _)
                            )
                    })
                    .collect();
                if vs.is_empty() {
                    continue;
                }
                d.values
                    .insert((k, r.one(&vs)), format!("{} *", r.one(&structs)));
                "a value points to a struct it doesn't"
            }
            _ => continue,
        };
        let st = St::new(w, bits, d);
        let mut near: Vec<u32> = vec![k];
        near.extend(
            callers
                .get(&k)
                .into_iter()
                .flatten()
                .filter(|c| **c != k)
                .take(4),
        );
        let changed: Vec<u32> = near
            .iter()
            .copied()
            .filter(|c| {
                let t = quiet(|| crate::lower(&st.w, &st.facts, *c)).and_then(|f| {
                    let p = quiet(|| tree::program(&st.w, &f, &st.facts))?.0;
                    quiet(|| Ok(print::rust(&st.w, &st.facts, &f, &p, None)))
                });
                o0.get(c).is_some_and(|o| t.as_deref() != Some(&o.text))
            })
            .collect();
        if changed.is_empty() {
            *by.entry(("0 changes no function's text", say)).or_default() += 1;
            done += 1;
            continue;
        }
        if !wrong(&st0, &changed, 400, &base).is_empty() {
            continue;
        }
        let count = |st: &St| -> usize {
            changed
                .iter()
                .filter_map(|&c| {
                    let f = quiet(|| crate::lower(&st.w, &st.facts, c))?;
                    let p = quiet(|| tree::program(&st.w, &f, &st.facts))?.0;
                    Some(spots::of(&st.w, &st.facts, &f, &p).len())
                })
                .sum()
        };
        let how = if wrong_as(&st0, &o0, &st, &changed, runs, &base) {
            "1 caught"
        } else if wrong_as(&st0, &o0, &st, &changed, 2000, &base) {
            "2 missed: more runs differ"
        } else if count(&st) > count(&st0) {
            "3 same behaviour, but opens stuck spots"
        } else {
            "4 same behaviour, no sign of it"
        };
        *by.entry((how, say)).or_default() += 1;
        done += 1;
    }
    for ((a, b), n) in by {
        println!("{n:5} {a}: {b}");
    }
}
