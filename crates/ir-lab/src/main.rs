//! `ir-lab`: the experiment's front end (docs/research/ir-loop.md).
mod build;
mod check;
mod frame;
mod mem;
mod simp;
mod value;
mod world;

use std::collections::BTreeMap;
use world::World;

pub fn lower(w: &World, k: u32) -> Result<value::Fun, String> {
    let mut f = build::build(w, k)?;
    let r = simp::Rules { w, narrow: Box::new(|_| !0) };
    frame::resolve(w, &mut f, &r, &BTreeMap::new())?;
    r.induction(&mut f);
    match frame::holes(&f) {
        Some(h) => Err(h),
        None => Ok(f),
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let home = std::env::var("HOME").unwrap();
    let rom = format!("{home}/ROMs/gba/Pokemon - Emerald Version.gba");
    let names = format!("{home}/.local/share/gbaa/names/pokeemerald.toml");
    let typed = !a.iter().any(|x| x == "--untyped");
    let w = World::load(&rom, Some(&names), typed);
    match a[0].as_str() {
        "value" => {
            for n in a[1..].iter().filter(|x| !x.starts_with("--")) {
                match lower(&w, w.find(n).expect("name")) {
                    Ok(f) => println!("{}", f.text(&|k| w.name(k))),
                    Err(e) => println!("{n}: {e}"),
                }
            }
        }
        "survey" => {
            use rayon::prelude::*;
            let ks: Vec<u32> = w.funcs.keys().copied().collect();
            let rs: Vec<_> = ks.par_iter().map(|&k| (k, std::panic::catch_unwind(|| lower(&w, k)).unwrap_or(Err("panicked".into())).err())).collect();
            let mut by: BTreeMap<String, Vec<u32>> = BTreeMap::new();
            for (k, r) in &rs {
                by.entry(r.clone().unwrap_or("converted".into())).or_default().push(*k);
            }
            let mut by: Vec<_> = by.into_iter().collect();
            by.sort_by_key(|x| std::cmp::Reverse(x.1.len()));
            for (r, ks) in by.iter().take(40) {
                let n: Vec<String> = ks.iter().take(4).map(|&k| w.name(k).unwrap_or(format!("{k:#x}"))).collect();
                println!("{:6} {r}  ({})", ks.len(), n.join(", "));
            }
        }
        // A mGBA state's memory, as the checks' base: `base STATE OUT`.
        "base" => {
            let mut m = runtime::Machine::new(w.rom, runtime::platform::Headless::default());
            m.load_mgba_state(&std::fs::read(&a[1]).unwrap()).unwrap();
            let mut out = vec![];
            for (s, n) in mem::REGIONS {
                out.extend((s..s + n).map(|x| m.bus.read8(x)));
            }
            std::fs::write(&a[2], out).unwrap();
        }
        // `check RUNS [NAME... | all | sample N]`: the value level.
        "check" => {
            use rayon::prelude::*;
            let runs: usize = a[1].parse().unwrap();
            let base = base(&w);
            let ks: Vec<u32> = pick(&w, &a[2..]);
            let rs: Vec<(u32, Result<check::Verdict, String>)> = ks
                .par_iter()
                .map_init(
                    || base.clone(),
                    |m, &k| {
                        let r = lower(&w, k).map(|f| check::check(&w, &f, m, runs, 1, &mut |c, m, i| c.values(m, i)));
                        (k, r)
                    },
                )
                .collect();
            report(&w, &rs);
        }
        _ => panic!("value|survey|base|check"),
    }
}

fn base(w: &World) -> mem::Mem {
    let mut m = mem::Mem::new(w.rom);
    let d = std::fs::read("out/lab/base.bin").expect("out/lab/base.bin (ir-lab base)");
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
        _ => a.iter().map(|n| w.find(n).unwrap_or_else(|| panic!("{n}?"))).collect(),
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
                        println!("ok    {n}: {} runs, {} skipped {:?}", v.runs, v.skipped, v.skips);
                    }
                }
            }
        }
    }
    println!("{} functions: {ok} agree, {bad} differ, {none} no run compared, {un} not converted; {runs} runs", rs.len());
}
