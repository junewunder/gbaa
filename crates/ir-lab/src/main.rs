//! `ir-lab`: the experiment's front end (docs/research/ir-loop.md).
// A prototype, to be read once and thrown away or rewritten.
#![allow(
    dead_code,
    static_mut_refs,
    clippy::type_complexity,
    clippy::needless_range_loop,
    clippy::enum_variant_names,
    clippy::wrong_self_convention
)]

mod build;
mod check;
mod edit;
mod emit;
mod facts;
mod frame;
mod infer;
mod lab;
mod learned;
mod mem;
mod native;
mod plant;
mod print;
mod prove;
mod real;
mod run;
mod score;
mod shape;
mod simp;
mod spots;
mod stack;
mod tree;
mod value;
mod world;

use std::collections::BTreeMap;
use world::World;

pub fn lower(w: &World, facts: &tree::Facts, k: u32) -> Result<value::Fun, String> {
    let mut f = build::build(w, k)?;
    let r = simp::Rules {
        w,
        narrow: Box::new(|f, v| facts.narrow(f, v)),
    };
    frame::resolve(w, &mut f, &r, &facts.sizes(k))?;
    if edit::apply(&mut f, facts)? {
        r.run(&mut f);
    }
    r.induction(&mut f);
    match frame::holes(&f) {
        Some(h) => Err(h),
        None => Ok(f),
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let home = std::env::var("HOME").unwrap();
    // Another game: `LAB_ROM`, `LAB_NAMES`, `LAB_DIR` (its own scratch).
    let var = |n: &str, or: String| std::env::var(n).unwrap_or(or);
    let rom = var(
        "LAB_ROM",
        format!("{home}/ROMs/gba/Pokemon - Emerald Version.gba"),
    );
    let names = var(
        "LAB_NAMES",
        format!("{home}/.local/share/gbaa/names/pokeemerald.toml"),
    );
    let dir = var("LAB_DIR", "out/lab".into());
    let mut facts = tree::Facts::default();
    if a[0] != "bits"
        && let Ok(s) = std::fs::read_to_string(if a.iter().any(|x| x == "--untyped") {
            format!("{dir}/bits.u.txt")
        } else {
            format!("{dir}/bits.txt")
        })
    {
        facts.bits = s
            .lines()
            .filter_map(|l| {
                let (k, b) = l.split_once(' ')?;
                Some((
                    u32::from_str_radix(k, 16).ok()?,
                    u32::from_str_radix(b, 16).ok()?,
                ))
            })
            .collect();
    }
    let typed = !a.iter().any(|x| x == "--untyped");
    let w = World::load(&rom, &names, typed);
    let mut w = w;
    w.bits = facts.bits.clone();
    match a[0].as_str() {
        "value" => {
            for n in a[1..].iter().filter(|x| !x.starts_with("--")) {
                match lower(&w, &facts, w.find(n).expect("name")) {
                    Ok(f) => println!("{}", f.text(&|k| w.name(k))),
                    Err(e) => println!("{n}: {e}"),
                }
            }
        }
        "survey" => {
            use rayon::prelude::*;
            let ks: Vec<u32> = w.funcs.keys().copied().collect();
            let rs: Vec<_> = ks
                .par_iter()
                .map(|&k| {
                    (
                        k,
                        std::panic::catch_unwind(|| lower(&w, &facts, k))
                            .unwrap_or(Err("panicked".into()))
                            .err(),
                    )
                })
                .collect();
            let mut by: BTreeMap<String, Vec<u32>> = BTreeMap::new();
            for (k, r) in &rs {
                by.entry(r.clone().unwrap_or("converted".into()))
                    .or_default()
                    .push(*k);
            }
            let mut by: Vec<_> = by.into_iter().collect();
            by.sort_by_key(|x| std::cmp::Reverse(x.1.len()));
            for (r, ks) in by.iter().take(40) {
                let n: Vec<String> = ks
                    .iter()
                    .take(4)
                    .map(|&k| w.name(k).unwrap_or(format!("{k:#x}")))
                    .collect();
                println!("{:6} {r}  ({})", ks.len(), n.join(", "));
            }
        }
        // A mGBA state's memory, as the checks' base: `base STATE OUT`.
        "base" => {
            let mut m = runtime::Machine::new(w.rom, runtime::platform::Headless);
            m.load_mgba_state(&std::fs::read(&a[1]).unwrap()).unwrap();
            let mut out = vec![];
            for (s, n) in mem::REGIONS {
                out.extend((s..s + n).map(|x| m.bus.read8(x)));
            }
            std::fs::write(&a[2], out).unwrap();
        }
        // `check RUNS [NAME... | all | sample N]`: the value level.
        "check" | "tree" => {
            use rayon::prelude::*;
            let runs: usize = a[1].parse().unwrap();
            let base = base(&w);
            let ks: Vec<u32> = pick(&w, &a[2..]);
            let base = std::sync::Mutex::new(base);
            let rs: Vec<(u32, Result<check::Verdict, String>)> = ks
                .par_iter()
                .map_init(
                    || base.lock().unwrap().clone(),
                    |m, &k| {
                        let r = lower(&w, &facts, k).and_then(|f| {
                            if a[0] == "check" {
                                return Ok(check::check(&w, &f, m, runs, 1, &mut |c, m, i| {
                                    c.values(m, i)
                                }));
                            }
                            let p = std::panic::catch_unwind(|| tree::program(&w, &f, &facts))
                                .unwrap_or(Err("panicked".into()))?
                                .0;
                            Ok(check::check(&w, &f, m, runs, 1, &mut |c, m, i| {
                                c.tree(m, i, &p)
                            }))
                        });
                        (k, r)
                    },
                )
                .collect();
            report(&w, &rs);
        }
        // Which bits each function's result can have, to a fixed point:
        // `bits OUT`.
        "bits" => {
            use rayon::prelude::*;
            let mut facts = facts;
            loop {
                let new: BTreeMap<u32, u32> = w
                    .funcs
                    .par_iter()
                    .filter(|(k, _)| w.sigs[k].ret == 1)
                    .filter_map(|(&k, _)| {
                        let f = std::panic::catch_unwind(|| lower(&w, &facts, k))
                            .ok()?
                            .ok()?;
                        let m = simp::maybe_bits(&f, &|f, v| facts.narrow(f, v));
                        let b = f
                            .live_blocks()
                            .filter_map(|b| {
                                if let value::Term::Ret(r) = &f.blocks[b].term {
                                    r.first()
                                } else {
                                    None
                                }
                            })
                            .fold(0, |s, &v| s | m[v]);
                        (b != !0).then_some((k, b))
                    })
                    .collect();
                println!(
                    "{} known, {} of them 0 or 1",
                    new.len(),
                    new.values().filter(|b| **b <= 1).count()
                );
                if new == facts.bits {
                    break;
                }
                facts.bits = new;
            }
            std::fs::write(
                &a[1],
                facts
                    .bits
                    .iter()
                    .map(|(k, b)| format!("{k:x} {b:x}\n"))
                    .collect::<String>(),
            )
            .unwrap();
        }
        // `score NAME...|all|sample N`, against out/lift-emerald.
        "score" => {
            use rayon::prelude::*;
            let new: BTreeMap<String, String> = pick(&w, &a[1..])
                .par_iter()
                .filter_map(|&k| {
                    let f = lower(&w, &facts, k).ok()?;
                    let (p, _) = tree::program(&w, &f, &facts).ok()?;
                    Some((w.name(k)?, print::rust(&w, &facts, &f, &p, None)))
                })
                .collect();
            score::score(
                &new,
                std::path::Path::new("out/lift-emerald"),
                &std::path::Path::new(&home).join(".local/share/gbaa/src/pokeemerald"),
            );
        }
        "stack" => {
            use rayon::prelude::*;
            let ks: Vec<u32> = w.funcs.keys().copied().collect();
            let rs: Vec<_> = ks
                .par_iter()
                .map(|&k| {
                    (
                        k,
                        std::panic::catch_unwind(|| lower(&w, &facts, k))
                            .unwrap_or(Err("panicked".into())),
                    )
                })
                .collect();
            let c = stack::count(&w, &rs);
            // Before: those whose own blocks touch r13.
            let uses = w
                .funcs
                .values()
                .filter(|f| f.blocks.values().any(|b| w.touches_sp(b)))
                .count();
            println!("{} functions, {uses} use r13 in the machine code", rs.len());
            for (k, n) in &c.need {
                println!("{n:6} {k}");
            }
            println!("{} objects, {} of guessed size", c.objects, c.guessed);
            for (k, n) in &c.why {
                println!("{n:6} {k}");
            }
            let mut e: Vec<_> = c.failed.iter().collect();
            e.sort_by_key(|x| std::cmp::Reverse(x.1));
            for (k, n) in e.iter().take(12) {
                println!("{n:6} {k}");
            }
        }
        // `rust RUNS NAME...|all|sample N`: the printed Rust, compiled and
        // run beside the ARM code.
        "rust" => {
            use rayon::prelude::*;
            let runs: usize = a[1].parse().unwrap();
            let base = base(&w);
            let ks = pick(&w, &a[2..]);
            let ps: Vec<_> = ks
                .par_iter()
                .filter_map(|&k| {
                    let f = lower(&w, &facts, k).ok()?;
                    let (p, _) = tree::program(&w, &f, &facts).ok()?;
                    Some((f, p))
                })
                .collect();
            native::check(&w, &facts, &ps, base, runs);
        }
        // `prove BYTES`: the value level against the machine code as first
        // read, for every loop-free function that small.
        "prove" => {
            use rayon::prelude::*;
            let max: u32 = a[1].parse().unwrap();
            let ks: Vec<u32> = w
                .funcs
                .iter()
                .filter(|(_, f)| f.blocks.values().map(|b| b.end - (b.key & !1)).sum::<u32>() < max)
                .map(|x| *x.0)
                .collect();
            let rs: Vec<(u32, String)> = ks
                .par_iter()
                .map(|&k| {
                    let r = (|| {
                        let raw = build::build(&w, k)?;
                        let f = lower(&w, &facts, k).map_err(|_| "not converted")?;
                        if !f.objs.is_empty() {
                            return Err("has a stack object".to_string());
                        }
                        let q = prove::ask(&w, &facts, &raw, &f)?;
                        Ok(match prove::solve(&q, &format!("{k:x}"), 10) {
                            Some(true) => "PROVED".to_string(),
                            Some(false) => "CAN DIFFER".into(),
                            None => "no answer in 10 s".into(),
                        })
                    })();
                    (k, r.unwrap_or_else(|e| e))
                })
                .collect();
            let mut by: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
            for (k, r) in &rs {
                by.entry(r).or_default().push(*k);
            }
            println!("{} functions under {max} bytes", rs.len());
            for (r, ks) in by {
                println!(
                    "{:6} {r} ({})",
                    ks.len(),
                    ks.iter()
                        .take(if r == "CAN DIFFER" { 60 } else { 6 })
                        .map(|&k| w.name(k).unwrap_or(format!("{k:#x}")))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
        }
        // `plant N RUNS`: that many functions, each with one mistake.
        "plant" => {
            use rayon::prelude::*;
            let n: usize = a[1].parse().unwrap();
            let runs: usize = a[2].parse().unwrap();
            let base = std::sync::Mutex::new(base(&w));
            let ks: Vec<u32> = w.funcs.keys().copied().collect();
            let rs: Vec<(u32, &str, &str)> = (0..n as u64)
                .into_par_iter()
                .map_init(
                    || base.lock().unwrap().clone(),
                    |m, i| {
                        let mut r = check::Rng(0x9e37_79b9_7f4a_7c15u64.wrapping_mul(i + 1));
                        r.next();
                        let k = r.one(&ks);
                        let good = lower(&w, &facts, k).ok()?;
                        let v = check::check(&w, &good, m, runs, 1, &mut |c, m, i| c.values(m, i));
                        if v.wrong.is_some() || v.runs == 0 {
                            return None;
                        }
                        let mut bad = good.clone();
                        let say = plant::plant(&mut bad, &mut r)?;
                        let run = |m: &mut mem::Mem, n: usize, s: u64| {
                            check::check(&w, &good, m, n, s, &mut |c, m, i| {
                                check::Checker::with(c, &bad).values(m, i)
                            })
                            .wrong
                            .is_some()
                        };
                        if run(m, runs, 1) {
                            return Some((k, say, "caught"));
                        }
                        if let Some(p) = prove::ask(&w, &facts, &good, &bad)
                            .ok()
                            .and_then(|q| prove::solve(&q, &format!("p{i}"), 10))
                        {
                            return Some((
                                k,
                                say,
                                if p {
                                    "changes nothing (proved)"
                                } else {
                                    "MISSED (solver)"
                                },
                            ));
                        }
                        Some((
                            k,
                            say,
                            if run(m, 4000, 99) {
                                "MISSED (more runs)"
                            } else {
                                "unknown"
                            },
                        ))
                    },
                )
                .flatten()
                .collect();
            let mut by: BTreeMap<(&str, &str), usize> = BTreeMap::new();
            for r in &rs {
                *by.entry((r.2, "all")).or_default() += 1;
                *by.entry((r.2, r.1)).or_default() += 1;
            }
            println!(
                "{} mistakes in as many functions, {runs} runs each",
                rs.len()
            );
            for ((a, b), n) in by {
                println!("{n:6} {a}: {b}");
            }
            for r in rs
                .iter()
                .filter(|r| r.2 != "caught" && !r.2.starts_with("changes"))
            {
                println!(
                    "{} {} {}",
                    r.2,
                    w.name(r.0).unwrap_or(format!("{:#x}", r.0)),
                    r.1
                );
            }
        }
        "lie" => lab::lie(&w, &facts, a[1].parse().unwrap(), a[2].parse().unwrap()),
        "loop" | "spots" | "dossier" => lab::main(w, facts, &a),
        // `real [--lift DIR] [--out DIR] [--name N] [--not FILE] [--count]
        // [--plant NAME] [--bounds] NAME...|src/FILE.c|N|all`: a copy of
        // a lift with those functions in the new style.
        "real" => real::main(&w, &facts, &a[1..]),
        "print" => {
            for n in a[1..].iter().filter(|x| !x.starts_with("--")) {
                let k = w.find(n).expect("name");
                match lower(&w, &facts, k)
                    .and_then(|f| tree::program(&w, &f, &facts).map(|p| (f, p)))
                {
                    Ok((f, (p, _))) => println!("{}", print::rust(&w, &facts, &f, &p, None)),
                    Err(e) => println!("{n}: {e}"),
                }
            }
        }
        _ => panic!("value|survey|base|check"),
    }
}

fn base(w: &World) -> mem::Mem {
    let mut m = mem::Mem::new(w.rom);
    let Ok(d) = std::fs::read(std::env::var("LAB_DIR").unwrap_or("out/lab".into()) + "/base.bin")
    else {
        eprintln!("no base.bin (ir-lab base): memory starts as zeros");
        return m;
    };
    let mut at = 0;
    for r in &mut m.ram {
        let n = r.len();
        r.copy_from_slice(&d[at..at + n]);
        at += n;
    }
    m
}

fn pick(w: &World, a: &[String]) -> Vec<u32> {
    let a: Vec<&String> = a.iter().filter(|x| !x.starts_with("--")).collect();
    match a[0].as_str() {
        "all" => w.funcs.keys().copied().collect(),
        "sample" => {
            let n: usize = a[1].parse().unwrap();
            let mut r = check::Rng(20261230);
            let mut ks: Vec<(u32, u32)> = w.funcs.keys().map(|&k| (r.next(), k)).collect();
            ks.sort();
            ks.into_iter().take(n).map(|x| x.1).collect()
        }
        _ => a
            .iter()
            .map(|n| w.find(n).unwrap_or_else(|| panic!("{n}?")))
            .collect(),
    }
}

fn report(w: &World, rs: &[(u32, Result<check::Verdict, String>)]) {
    let (mut ok, mut none, mut bad, mut un, mut runs) = (0, 0, 0, 0, 0);
    for (k, r) in rs {
        let n = w.name(*k).unwrap_or(format!("{k:#x}"));
        match r {
            Err(_) => un += 1,
            Ok(v) => {
                runs += v.runs;
                if let Some(d) = &v.wrong {
                    bad += 1;
                    println!("WRONG {n}: {d}");
                } else if v.runs == 0 {
                    none += 1;
                    println!("none  {n}: {:?}", v.skips);
                } else {
                    ok += 1;
                    if rs.len() < 40 {
                        println!(
                            "ok    {n}: {} runs, {} skipped {:?}",
                            v.runs, v.skipped, v.skips
                        );
                    }
                }
            }
        }
    }
    println!(
        "{} functions: {ok} agree, {bad} differ, {none} no run compared, {un} not converted; {runs} runs",
        rs.len()
    );
}
