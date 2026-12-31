//! The printed Rust in the real build (docs/research/ir-real-build.md):
//! which of a lift's functions the new style can replace, the text of
//! each, the calls both ways, and a copy of the lift with them in it.

mod lifted;
mod print;

use crate::shape::walk_all;
use crate::tree::{Callee, Facts, K, Maker, Prog, S, T, X};
use crate::value::Fun;
use crate::world::World;
use codegen::types::Ty;
use lifted::Old;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

/// How to call a function.
#[derive(Clone, Debug)]
pub struct Sig {
    pub params: Vec<T>,
    pub ret: Option<T>,
    /// It can stop the program: its result is a `Result`.
    pub stops: bool,
}

struct New {
    f: Fun,
    p: Prog,
    spins: BTreeMap<usize, u32>,
}

fn quiet<R>(f: impl FnOnce() -> Result<R, String>) -> Result<R, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(Err("panicked".into()))
}

/// Where a branch at guest address `at` goes (Thumb).
fn target(w: &World, at: u32) -> Option<u32> {
    let word = w.rom_word(at & !3)?;
    let h = if at & 2 != 0 {
        word >> 16
    } else {
        word & 0xffff
    };
    let pc = at.wrapping_add(4);
    match h >> 12 {
        0xd if h >> 8 & 15 < 14 => Some(pc.wrapping_add((h as u8 as i8 as i32 * 2) as u32)),
        0xe if h >> 11 & 1 == 0 => Some(pc.wrapping_add((((h << 21) as i32) >> 20) as u32)),
        _ => None,
    }
}

/// The stack a function's first instructions take (Thumb): what they push,
/// and what they move sp down by.
fn frame(w: &World, k: u32) -> u32 {
    let mut n = 0u32;
    let mut c = [None; 16];
    let half = |a: u32| w.rom_word(a & !3).map(|x| x >> (8 * (a & 2)) & 0xffff);
    for i in 0..40 {
        let a = (k & !1) + 2 * i;
        let Some(h) = half(a) else { break };
        match h {
            _ if h & 0xfe00 == 0xb400 => n += 4 * (h & 0x1ff).count_ones(),
            _ if h & 0xff80 == 0xb080 => n += 4 * (h & 0x7f),
            _ if h & 0xf800 == 0x4800 => {
                c[(h >> 8 & 7) as usize] = w.rom_word(((a + 4) & !3) + 4 * (h & 0xff));
            }
            _ if h & 0xff87 == 0x4485 => {
                n = n.wrapping_sub(c[(h >> 3 & 15) as usize].unwrap_or(0));
            }
            // A branch, a call or a return: past the prologue.
            _ if h >> 12 >= 0xd || h & 0xff00 == 0x4700 || h & 0xfe00 == 0xbc00 => break,
            _ => {}
        }
    }
    n
}

fn labels(s: &[S], out: &mut BTreeSet<usize>) {
    for s in s {
        match s {
            S::Loop(l, a) | S::While(l, _, a) | S::For(l, _, _, _, a) => {
                out.insert(*l);
                labels(a, out);
            }
            S::Block(_, a) => labels(a, out),
            S::If(_, a, b) => {
                labels(a, out);
                labels(b, out);
            }
            S::Match(_, c, d) => {
                c.iter().for_each(|c| labels(&c.1, out));
                labels(d, out);
            }
            _ => {}
        }
    }
}

/// The new form of `o`, or why it has none.
fn one(w: &World, facts: &Facts, o: &Old) -> Result<New, String> {
    if let Some(b) = o.bar {
        return Err(b.into());
    }
    // Hand-written assembly passes registers C has no parameter for.
    if o.source.is_empty() {
        return Err("no C file: assembly, or a library's".into());
    }
    if !w.funcs.contains_key(&o.key) {
        return Err("not a function here".into());
    }
    let s = &w.sigs[&o.key];
    if s.ret == 2 {
        return Err("returns two words".into());
    }
    if s.params.iter().any(|p| p.ty.contains("...")) {
        return Err("takes any number of arguments".into());
    }
    let f = quiet(|| crate::lower(w, facts, o.key)).map_err(|_| "ir-lab doesn't convert it")?;
    let (p, _) =
        quiet(|| crate::tree::program(w, &f, facts)).map_err(|_| "ir-lab doesn't convert it")?;
    if let Some((r, _)) = o
        .params
        .iter()
        .find(|(r, t)| *r >= p.nparams && t != "[u32; 4]")
    {
        return Err(if *r < 4 {
            "today's form takes a register C doesn't pass".into()
        } else {
            "today's form takes stack C doesn't pass".into()
        });
    }
    if p.ret.is_none() && o.ret != "()" && o.read {
        return Err("a caller reads a result C doesn't give".into());
    }
    if p.ret.is_some() && o.ret == "()" && o.read {
        return Err("its result is not r0".into());
    }
    // Its waits, each at a loop's back edge.
    let mut spins = BTreeMap::new();
    let mut ls = BTreeSet::new();
    labels(&p.body, &mut ls);
    for &at in &o.spins {
        let to = target(w, at).ok_or("a wait that is no branch")?;
        let l = ls
            .iter()
            .find(|&&l| f.blocks.get(l).is_some_and(|b| b.at & !1 == to))
            .copied()
            // It goes to the loop's step: the innermost loop it is in.
            .or_else(|| inner(&f, &ls, at))
            .ok_or("a wait whose loop is gone")?;
        spins.entry(l).or_insert(at);
    }
    Ok(New { f, p, spins })
}

/// The innermost of the loops `ls` that the instruction at `at` is in.
fn inner(f: &Fun, ls: &BTreeSet<usize>, at: u32) -> Option<usize> {
    let b = f
        .live_blocks()
        .filter(|&b| f.blocks[b].at & !1 <= at)
        .max_by_key(|&b| f.blocks[b].at)?;
    let (idom, num) = crate::tree::dominators(f.blocks.len(), &|b| f.blocks[b].term.succs());
    let preds = f.preds();
    let over = |h: usize, mut b: usize| {
        while b != h && b != 0 && num[b] != usize::MAX {
            b = idom[b];
        }
        b == h
    };
    ls.iter()
        .filter_map(|&h| {
            let mut body = BTreeSet::from([h]);
            let mut todo: Vec<usize> = preds
                .get(h)?
                .iter()
                .copied()
                .filter(|&u| over(h, u))
                .collect();
            while let Some(x) = todo.pop() {
                if body.insert(x) {
                    todo.extend(&preds[x]);
                }
            }
            body.contains(&b).then_some((body.len(), h))
        })
        .min()
        .map(|x| x.1)
}

fn callees(p: &Prog) -> (BTreeSet<u32>, bool) {
    let (mut v, mut ptr) = (BTreeSet::new(), false);
    walk_all(&p.body, &mut |x| match &x.k {
        K::Call(Callee::Fn(k), _) => {
            v.insert(*k);
        }
        K::Call(Callee::Ptr(_), _) => ptr = true,
        _ => {}
    });
    (v, ptr)
}

/// The most arguments a call in it passes.
fn most_args(p: &Prog) -> usize {
    let mut n = 0;
    walk_all(&p.body, &mut |x| {
        if let K::Call(_, a) = &x.k {
            n = n.max(a.len());
        }
    });
    n
}

/// A wrong number planted in a function: its first of more than 1.
fn plant(s: &mut [S]) -> Option<(u32, u32)> {
    let mut done = None;
    crate::shape::change(s, &mut |x: &mut X| {
        if done.is_none()
            && let K::Int(c) = &mut x.k
            && *c > 1
            && *c < 0x1_0000
        {
            done = Some((*c, *c + 1));
            *c += 1;
        }
    });
    done
}

pub struct Opts {
    pub lift: String,
    pub out: String,
    pub crate_name: String,
    /// Functions, C files (`src/task.c`), a number, or `all`.
    pub want: Vec<String>,
    pub not: BTreeSet<u32>,
    pub count: bool,
    /// Both forms of each function, and which runs chosen as it starts
    /// (`$IR_OFF` names a file of those to run in today's form).
    pub switch: bool,
    pub plant: Option<String>,
    pub bounds: bool,
}

pub fn main(w: &World, facts: &Facts, a: &[String]) {
    let mut o = Opts {
        lift: "out/lift-emerald".into(),
        out: "out/ir-real/crate".into(),
        crate_name: "ir".into(),
        want: vec![],
        not: BTreeSet::new(),
        count: false,
        switch: false,
        plant: None,
        bounds: false,
    };
    let mut i = a.iter();
    while let Some(x) = i.next() {
        match x.as_str() {
            "--lift" => o.lift = i.next().unwrap().clone(),
            "--out" => o.out = i.next().unwrap().clone(),
            "--name" => o.crate_name = i.next().unwrap().clone(),
            "--not" => {
                let t = std::fs::read_to_string(i.next().unwrap()).unwrap();
                for l in t.lines().filter_map(|l| l.split_whitespace().next()) {
                    o.not.extend(w.find(l));
                }
            }
            "--count" => o.count = true,
            "--switch" => o.switch = true,
            "--plant" => o.plant = i.next().cloned(),
            "--bounds" => o.bounds = true,
            _ => o.want.push(x.clone()),
        }
    }
    build(w, facts, &o);
}

fn build(w: &World, facts: &Facts, o: &Opts) {
    let (old, files) = lifted::read(Path::new(&o.lift), &|n| w.find(n), &|k| {
        w.sigs.get(&k).map_or(vec![], |s| {
            s.params.iter().map(|p| p.name.clone()).collect()
        })
    });
    // Named functions and files need no other's form.
    let few = o
        .want
        .iter()
        .all(|x| x != "all" && x.parse::<usize>().is_err());
    let ks: Vec<u32> = old
        .keys()
        .copied()
        .filter(|k| {
            !few || o
                .want
                .iter()
                .any(|x| w.find(x) == Some(*k) || *x == old[k].source)
        })
        .collect();
    let all: Vec<(u32, Result<New, String>)> = ks
        .par_iter()
        .map(|&k| (k, one(w, facts, &old[&k])))
        .collect();
    let mut no: BTreeMap<u32, String> = BTreeMap::new();
    let mut new: BTreeMap<u32, New> = BTreeMap::new();
    for (k, r) in all {
        match r {
            Ok(n) => {
                new.insert(k, n);
            }
            Err(e) => {
                no.insert(k, e);
            }
        }
    }
    for k in &o.not {
        if new.remove(k).is_some() {
            no.insert(*k, "left out by name".into());
        }
    }
    let mut full: BTreeMap<u32, String> = BTreeMap::new();
    {
        // One name each, a name two functions share with its address.
        let mut seen: BTreeMap<String, u32> = BTreeMap::new();
        let data = w.names.data.iter().map(|(k, d)| (*k, d.name.clone()));
        let named = old.iter().map(|(k, o)| (*k, o.name.clone())).chain(data);
        for (k, n) in named {
            let n = crate::print::safe(&n.replace('.', "_"));
            if seen.contains_key(&n) {
                full.insert(k, format!("{n}_{k:08x}"));
            } else {
                seen.insert(n.clone(), k);
                full.insert(k, n);
            }
        }
    }
    // Names a local can't have: a constant's in scope, or a function's.
    let taken: BTreeSet<String> = full.values().cloned().collect();
    let used: BTreeSet<String> = full.values().cloned().collect();
    let name = |k: u32| {
        full.get(&k).cloned().unwrap_or_else(|| {
            w.name(k).map_or(format!("D_{k:08x}"), |n| {
                let n = n.replace('.', "_");
                if used.contains(&n) {
                    format!("{n}_{k:08x}")
                } else {
                    n
                }
            })
        })
    };
    // Which of them: a function whose callee can't be called can't be new.
    let maker_sig = |k: u32, f: &Fun| {
        let m = Maker::new(w, f, facts, vec![]);
        let n = w.sigs.get(&k).map_or(0, |s| s.params.len());
        Sig {
            params: (0..n).map(|i| m.param_t(k, i)).collect(),
            ret: (w.sigs.get(&k).is_some_and(|s| s.ret > 0)).then(|| m.ret_t(k)),
            stops: old[&k].stops,
        }
    };
    let any = &new.values().next().expect("no function converts").f;
    let mut sigs: BTreeMap<u32, Sig> = BTreeMap::new();
    let mut deaf: BTreeMap<u32, &str> = BTreeMap::new();
    for (k, f) in &old {
        if !w.sigs.contains_key(k) || !w.funcs.contains_key(k) {
            continue;
        }
        let s = maker_sig(*k, any);
        // Can new code call it as it is?
        let odd = |t: &str| {
            !matches!(t, "u32" | "[u32; 4]") && !t.starts_with("Ref<") && !t.starts_with("Lent<")
        };
        let why =
            if f.params.iter().any(|p| odd(&p.1)) || f.params.iter().any(|p| p.0 == usize::MAX) {
                Some("a callee with a parameter of its own kind")
            } else if w.sigs[k].ret == 2 {
                Some("a callee that returns two words")
            } else if w.sigs[k].params.iter().any(|p| p.ty.contains("...")) {
                Some("a callee with any number of arguments")
            } else if s.ret.is_some() && f.ret == "()" {
                Some("a callee whose result is not r0")
            } else if !(f.ret == "()"
                || f.ret == "u32"
                || f.ret == "[u32; 4]"
                || f.ret.starts_with("Ref<")
                || f.ret.starts_with("(u32"))
            {
                Some("a callee with a result of its own kind")
            } else {
                None
            };
        if let Some(y) = why {
            deaf.insert(*k, y);
        }
        sigs.insert(*k, s);
    }
    for (k, n) in &new {
        sigs.insert(
            *k,
            Sig {
                params: n.p.vars[..n.p.nparams]
                    .iter()
                    .map(|v| v.t.clone())
                    .collect(),
                ret: n.p.ret.clone(),
                stops: false,
            },
        );
    }
    // To a fixed point: `stops` from callees, functions dropped for theirs.
    let calls: BTreeMap<u32, (BTreeSet<u32>, bool)> =
        new.iter().map(|(k, n)| (*k, callees(&n.p))).collect();
    loop {
        let mut drop = vec![];
        for k in new.keys() {
            let (c, _) = &calls[k];
            if let Some(d) = c
                .iter()
                .find(|c| !new.contains_key(c) && deaf.contains_key(c))
            {
                drop.push((*k, deaf[d].to_string()));
            } else if c.iter().any(|c| !sigs.contains_key(c)) {
                drop.push((*k, "a callee the lift doesn't have".into()));
            }
        }
        if drop.is_empty() {
            break;
        }
        for (k, y) in drop {
            new.remove(&k);
            no.insert(k, y);
            sigs.insert(k, maker_sig(k, &new.values().next().unwrap().f));
        }
    }
    let eligible = new.len();
    // The ones asked for.
    let mut take: BTreeSet<u32> = BTreeSet::new();
    for x in &o.want {
        if x == "all" {
            take.extend(new.keys());
        } else if let Ok(n) = x.parse::<usize>() {
            // Spread over the game: every so many.
            let step = (new.len() / n).max(1);
            take.extend(new.keys().step_by(step));
        } else if x.contains('/') {
            take.extend(new.keys().filter(|k| old[k].source == *x));
        } else {
            let k = w.find(x).unwrap_or_else(|| panic!("{x}?"));
            match new.contains_key(&k) {
                true => {
                    take.insert(k);
                }
                false => println!("{x}: {}", no.get(&k).map_or("?", |s| s)),
            }
        }
    }
    let mut mods: BTreeMap<u32, (String, BTreeSet<u32>, BTreeSet<u32>)>;
    loop {
        let gone: Vec<u32> = new.keys().filter(|k| !take.contains(k)).copied().collect();
        for k in &gone {
            sigs.insert(*k, maker_sig(*k, any_of(&new)));
        }
        for k in new.keys().filter(|k| take.contains(k)) {
            sigs.get_mut(k).unwrap().stops = false;
        }
        loop {
            let mut more = vec![];
            for k in &take {
                let (c, ptr) = &calls[k];
                if !sigs[k].stops
                    && (*ptr || !new[k].spins.is_empty() || c.iter().any(|c| sigs[c].stops))
                {
                    more.push(*k);
                }
            }
            if more.is_empty() {
                break;
            }
            for k in more {
                sigs.get_mut(&k).unwrap().stops = true;
            }
        }
        // What today's form can't say to its callers.
        let quiet: Vec<u32> = take
            .iter()
            .filter(|k| sigs[k].stops && !old[k].stops)
            .copied()
            .collect();
        for k in &quiet {
            no.insert(*k, "can stop where today's form can't".into());
            take.remove(k);
        }
        if !quiet.is_empty() {
            continue;
        }
        let short = std::sync::atomic::AtomicUsize::new(0);
        let planted = o.plant.as_ref().map(|n| w.find(n).expect("plant"));
        let texts: Vec<(u32, Result<_, String>)> = take
            .iter()
            .collect::<Vec<_>>()
            .into_par_iter()
            .enumerate()
            .map(|(i, k)| {
                let n = &new[k];
                let mut bad = None;
                if planted == Some(*k) {
                    let mut p = Prog {
                        key: n.p.key,
                        name: n.p.name.clone(),
                        vars: n.p.vars.clone(),
                        objs: n.p.objs.clone(),
                        ret: n.p.ret.clone(),
                        body: n.p.body.clone(),
                        nparams: n.p.nparams,
                    };
                    println!("planted in {}: {:?}", name(*k), plant(&mut p.body));
                    bad = Some(p);
                }
                let p = bad.as_ref().unwrap_or(&n.p);
                let frame = match old[k].sp {
                    lifted::Sp::Moved => frame(w, *k),
                    // Room for the arguments it passes on the stack.
                    _ if most_args(&n.p) > 4 => frame(w, *k),
                    _ => 0,
                };
                let r = quiet_text(|| {
                    let r = print::Real::new(
                        w, facts, &n.f, p, &sigs, &name, &n.spins, o.bounds, frame, &taken,
                    );
                    let mut first = if o.count {
                        format!("    hit({i});\n")
                    } else {
                        String::new()
                    };
                    if o.switch {
                        let a: Vec<&str> = r.r.vars[..p.nparams]
                            .iter()
                            .map(|s| s.as_str())
                            .chain(["g"])
                            .collect();
                        first += &format!(
                            "    if off({i}) {{ return crate::ir::was::{}({}); }}\n",
                            name(*k),
                            a.join(", ")
                        );
                    }
                    let t = r.function(&name(*k), &first);
                    if r.short.get() {
                        short.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    match r.why.take() {
                        Some(e) => Err(e),
                        None => Ok((t, r.calls.take(), r.data.take())),
                    }
                });
                (*k, r)
            })
            .collect();
        mods = BTreeMap::new();
        let mut again = false;
        for (k, r) in texts {
            match r {
                Ok(t) => {
                    mods.insert(k, t);
                }
                Err(e) => {
                    no.insert(k, e);
                    take.remove(&k);
                    again = true;
                }
            }
        }
        if !again {
            println!(
                "{} leave out an argument in a call, passed as 0",
                short.into_inner()
            );
            break;
        }
    }
    report(w, o, &old, &no, &take, &sigs, eligible);
    write(w, facts, o, &old, files, &new, &take, &sigs, &mods, &name);
}

fn any_of(new: &BTreeMap<u32, New>) -> &Fun {
    &new.values().next().unwrap().f
}

fn quiet_text<R>(f: impl FnOnce() -> Result<R, String>) -> Result<R, String> {
    quiet(f)
}

fn report(
    w: &World,
    o: &Opts,
    old: &BTreeMap<u32, Old>,
    no: &BTreeMap<u32, String>,
    take: &BTreeSet<u32>,
    sigs: &BTreeMap<u32, Sig>,
    eligible: usize,
) {
    std::fs::create_dir_all(&o.out).unwrap();
    let mut by: BTreeMap<&str, usize> = BTreeMap::new();
    let mut t = String::new();
    for (k, y) in no {
        *by.entry(y).or_default() += 1;
        let _ = writeln!(t, "{} {k:08x} {y}", w.name(*k).unwrap_or_default());
    }
    std::fs::write(format!("{}/not.txt", o.out), t).unwrap();
    println!(
        "{} lifted functions, {eligible} the new style has a form for, {} replaced ({} can stop)",
        old.len(),
        take.len(),
        take.iter().filter(|k| sigs[k].stops).count()
    );
    let mut by: Vec<_> = by.into_iter().collect();
    by.sort_by_key(|x| std::cmp::Reverse(x.1));
    for (y, n) in by {
        println!("{n:6} {y}");
    }
}

/// The module a C file's functions go in.
fn module(o: &Old) -> String {
    let s = o.source.trim_start_matches("src/");
    let s = s.rsplit_once('.').map_or(s, |x| x.0);
    let s: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() {
        format!("m_{:08x}", o.key & !0xffff)
    } else {
        format!("{s}_c")
    }
}

/// A new function called from today's code: today's name and types.
fn inward(
    o: &Old,
    s: &Sig,
    r: &crate::print::Printer,
    path: &str,
    switch: Option<usize>,
) -> String {
    let mut ps = vec!["g: &mut Game".to_string(), format!("sp: {}", o.sp_ty)];
    let mut lent = vec![];
    let mut args = vec!["0".to_string(); s.params.len()];
    for (i, (reg, ty)) in o.params.iter().enumerate() {
        ps.push(format!("a{i}: {ty}"));
        if ty == "[u32; 4]" {
            for (j, a) in args.iter_mut().take(4).enumerate() {
                *a = format!("a{i}[{j}]");
            }
            continue;
        }
        let v = if ty.starts_with("Lent<") {
            lent.push(i);
            format!("l{i}.at")
        } else if ty.starts_with("Ref<") {
            format!("a{i}.addr()")
        } else {
            format!("a{i}")
        };
        args[*reg] = v;
    }
    let ret = match o.stops {
        true => format!("Result<{}, Exit>", o.ret),
        false => o.ret.clone(),
    };
    let mut t = match o.regs {
        false => format!("pub fn {}({}) -> {ret} {{\n", o.name, ps.join(", ")),
        true => {
            let l: Vec<String> = (0..o.params.len()).map(|i| format!("a{i}")).collect();
            let r: Vec<String> = o
                .params
                .iter()
                .map(|p| match p.1.as_str() {
                    "[u32; 4]" => "[s.r[0], s.r[1], s.r[2], s.r[3]]".into(),
                    t if t.starts_with("Ref<") => format!("Ref::new(s.r[{}])", p.0),
                    _ => format!("s.r[{}]", p.0),
                })
                .collect();
            format!(
                "pub fn x_{:08x}(g: &mut Game, s: Regs) -> {ret} {{\n    let (sp, {}) = (s.r[13], {});\n",
                o.key,
                l.join(", "),
                r.join(", ")
            )
        }
    };
    if let Some(i) = switch {
        let a: Vec<String> = (0..o.params.len()).map(|i| format!(", a{i}")).collect();
        if o.regs {
            let _ = writeln!(
                t,
                "    if crate::ir::support::off({i}) {{ return was_x_{:08x}(g, s); }}",
                o.key
            );
        } else {
            let _ = writeln!(
                t,
                "    if crate::ir::support::off({i}) {{ return was_{}(g, sp{}); }}",
                o.name,
                a.concat()
            );
        }
    }
    // In here only: today's modules have a `Ptr` and a `Word` of their own.
    t.push_str("    use crate::ir::{support::*, types::*};\n");
    if o.sp_ty != "u32" {
        t.push_str("    let sp = sp.addr();\n");
    }
    // Those today's form reads from the stack itself.
    for (i, a) in args.iter_mut().enumerate().skip(4) {
        if !o.params.iter().any(|p| p.0 == i) {
            *a = format!("s{i}");
            let _ = writeln!(
                t,
                "    let s{i} = ld32(g, sp.wrapping_add({:#x}));",
                4 * (i - 4)
            );
        }
    }
    let mut a: Vec<String> = args
        .iter()
        .zip(&s.params)
        .map(|(a, t)| match t {
            T::U32 => a.clone(),
            t => format!("<{}>::w({a})", r.t(t)),
        })
        .collect();
    a.push("g".into());
    for (n, i) in lent.iter().enumerate() {
        let before: Vec<String> = lent[..n].iter().map(|j| format!("&l{j}")).collect();
        let _ = writeln!(
            t,
            "    let (sp, l{i}) = lend_in(g, sp, a{i}, &[{}]);",
            before.join(", ")
        );
    }
    let _ = writeln!(t, "    let was = std::mem::replace(&mut g.frame, sp);");
    let _ = writeln!(t, "    let r = {path}({});", a.join(", "));
    let _ = writeln!(t, "    g.frame = was;");
    for i in &lent {
        let _ = writeln!(t, "    l{i}.back(g, a{i});");
    }
    let q = match (s.stops, o.stops) {
        (true, _) => "r?",
        _ => "r",
    };
    let v = match (&s.ret, o.ret.as_str()) {
        (_, "()") => format!("{{ {q}; }}"),
        (Some(_), "[u32; 4]") => format!("[{q}.u(), 0, 0, 0]"),
        (None, "[u32; 4]") => format!("{{ {q}; [0; 4] }}"),
        (Some(_), "u32") => format!("{q}.u()"),
        (Some(_), t) if t.starts_with("Ref<") => format!("Ref::new({q}.u())"),
        (Some(_), t) => {
            let n = t.matches("u32").count();
            format!("({q}.u(){})", ", 0".repeat(n - 1))
        }
        (None, "u32") => format!("{{ {q}; 0 }}"),
        (None, t) if t.starts_with("Ref<") => format!("{{ {q}; Ref::new(0) }}"),
        (None, t) => {
            let n = t.matches("u32").count();
            format!("{{ {q}; ({}) }}", vec!["0"; n].join(", "))
        }
    };
    let _ = writeln!(t, "    {}", if o.stops { format!("Ok({v})") } else { v });
    t.push_str("}\n");
    t
}

/// Today's function called from new code: C's name and types.
fn outward(o: &Old, s: &Sig, r: &crate::print::Printer, name: &str, was: &str) -> String {
    let mut ps: Vec<String> = s
        .params
        .iter()
        .enumerate()
        .map(|(i, t)| format!("a{i}: {}", r.t(t)))
        .collect();
    ps.push("g: &mut Game".into());
    let mut t = String::new();
    let rt = s.ret.as_ref().map_or("()".to_string(), |t| r.t(t));
    let ret = if s.stops {
        format!("Result<{rt}, Exit>")
    } else {
        rt.clone()
    };
    let _ = writeln!(t, "pub fn {name}({}) -> {ret} {{", ps.join(", "));
    let _ = writeln!(t, "    let sp = g.frame;");
    // Where C puts them, for a callee that reads them there.
    if (4..s.params.len()).any(|i| !o.params.iter().any(|p| p.0 == i)) {
        for i in 4..s.params.len() {
            let _ = writeln!(t, "    crate::st32(g, sp + {:#x}, a{i}.u());", 4 * (i - 4));
        }
    }
    let sp = if o.sp_ty == "u32" {
        "sp"
    } else {
        "Ref::new(sp)"
    };
    let mut a = vec!["g".to_string(), sp.into()];
    let mut lent = vec![];
    for (i, (reg, ty)) in o.params.iter().enumerate() {
        if ty == "[u32; 4]" {
            let r = (0..4).map(|j| {
                if j < s.params.len() {
                    format!("a{j}.u()")
                } else {
                    "0".into()
                }
            });
            a.push(format!("[{}]", r.collect::<Vec<_>>().join(", ")));
            continue;
        }
        let v = if *reg < s.params.len() {
            format!("a{reg}.u()")
        } else {
            // A register C doesn't pass: what was in it is unknown.
            "0".into()
        };
        a.push(if ty.starts_with("Lent<") {
            let _ = writeln!(t, "    let mut b{i} = lend_out(g, {v});");
            lent.push((i, v));
            format!("Lent::of(&mut b{i}.now, 0)")
        } else if ty.starts_with("Ref<") {
            format!("Ref::new({v})")
        } else {
            v
        });
    }
    let _ = writeln!(
        t,
        "    let r = {};",
        match o.regs {
            true => format!(
                "crate::{was}x_{:08x}(g, crate::Regs::call(sp, [{}]))",
                o.key,
                (0..4)
                    .map(|i| match i < s.params.len() {
                        true => format!("a{i}.u()"),
                        false => "0".into(),
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            false => format!("crate::{was}{}({})", o.name, a.join(", ")),
        }
    );
    if o.stops && !s.stops {
        t.push_str("    let Ok(r) = r else { panic!(\"stopped where the new form can't\") };\n");
    }
    for (i, _) in &lent {
        let _ = writeln!(t, "    b{i}.back(g);");
    }
    let q = if s.stops { "r?" } else { "r" };
    let v = match (&s.ret, o.ret.as_str()) {
        (None, _) => format!("{{ {q}; }}"),
        (Some(_), "u32") => format!("<{rt}>::w({q})"),
        (Some(_), "[u32; 4]") => format!("<{rt}>::w({q}[0])"),
        (Some(_), t) if t.starts_with("Ref<") => format!("<{rt}>::w({q}.addr())"),
        (Some(_), _) => format!("<{rt}>::w({q}.0)"),
    };
    let _ = writeln!(t, "    {}", if s.stops { format!("Ok({v})") } else { v });
    t.push_str("}\n");
    t
}

fn put(p: &Path, t: &str) {
    if std::fs::read_to_string(p).is_ok_and(|x| x == t) {
        return;
    }
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, t).unwrap();
}

#[allow(clippy::too_many_arguments)]
fn write(
    w: &World,
    facts: &Facts,
    o: &Opts,
    old: &BTreeMap<u32, Old>,
    mut files: BTreeMap<String, String>,
    new: &BTreeMap<u32, New>,
    take: &BTreeSet<u32>,
    sigs: &BTreeMap<u32, Sig>,
    mods: &BTreeMap<u32, (String, BTreeSet<u32>, BTreeSet<u32>)>,
    name: &dyn Fn(u32) -> String,
) {
    let n0 = &new[take.iter().next().expect("nothing to replace")];
    let r = crate::print::Printer::new(w, facts, &n0.f, &n0.p);
    let maker = Maker::new(w, &n0.f, facts, vec![]);
    let mut types: BTreeSet<String> = BTreeSet::new();
    let ty = |t: &T, types: &mut BTreeSet<String>| {
        if let T::Ptr(t) = t {
            crate::emit::named(w, t, types);
        }
    };
    let mut by: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for k in take {
        by.entry(module(&old[k])).or_default().push(*k);
        let p = &new[k].p;
        for v in &p.vars {
            ty(&v.t, &mut types);
        }
        for o in &p.objs {
            crate::emit::named(w, &o.2, &mut types);
        }
        print::places(&p.body, &mut |p| crate::emit::named(w, &p.ty, &mut types));
        walk_all(&p.body, &mut |x| {
            ty(&x.t, &mut types);
            if let K::Read(p) | K::Addr(p) = &x.k {
                crate::emit::named(w, &p.ty, &mut types);
            }
        });
    }
    let mut ir: BTreeMap<String, String> = BTreeMap::new();
    let (mut data, mut out) = (BTreeSet::new(), BTreeSet::new());
    for (m, ks) in &by {
        let (mut funs, mut dats) = (BTreeSet::new(), BTreeSet::new());
        for k in ks {
            funs.extend(mods[k].1.iter().filter(|c| !ks.contains(c)));
            dats.extend(&mods[k].2);
        }
        let src = &old[&ks[0]].source;
        let mut t = format!(
            "//! {}\n#![allow(warnings, arithmetic_overflow, overflowing_literals, unconditional_panic)]\nuse crate::ir::support::*;\nuse crate::ir::types::*;\n",
            if src.is_empty() {
                "No C file known."
            } else {
                src
            }
        );
        let list = |v: Vec<String>| v.join(", ");
        if !dats.is_empty() {
            let _ = writeln!(
                t,
                "use crate::ir::data::{{{}}};",
                list(dats.iter().map(|d| name(*d)).collect())
            );
        }
        let mut from: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for c in funs {
            let m = if take.contains(&c) {
                module(&old[&c])
            } else {
                "old".into()
            };
            from.entry(m).or_default().push(name(c));
            if !take.contains(&c) {
                out.insert(c);
            }
        }
        for (m, v) in from {
            let _ = writeln!(t, "use crate::ir::{m}::{{{}}};", list(v));
        }
        data.extend(dats);
        for k in ks {
            let _ = write!(t, "\n{}", mods[k].0);
        }
        ir.insert(format!("{m}.rs"), t);
    }
    // The data.
    let mut t = String::from(
        "//! The game's data, by C's names.\n#![allow(warnings)]\nuse crate::ir::support::*;\nuse crate::ir::types::*;\n",
    );
    for a in &data {
        let d = maker.datum(*a).map_or(Ty::U8, |d| d.1);
        crate::emit::named(w, &d, &mut types);
        let _ = writeln!(
            t,
            "pub const {}: Ptr<{}> = Ptr::at({a:#x});",
            name(*a),
            r.ty(&d)
        );
    }
    ir.insert("data.rs".into(), t);
    // Functions' addresses, for `func!`.
    let mut t = String::from("//! Functions' addresses.\n#![allow(warnings)]\n");
    let addressed: BTreeSet<u32> = mods.values().flat_map(|m| m.1.iter().copied()).collect();
    for k in &addressed {
        let _ = writeln!(t, "pub const {}: u32 = {k:#x};", name(*k));
    }
    ir.insert("at.rs".into(), t);
    let mut t = String::from(
        "//! Today's functions the new ones call.\n#![allow(warnings)]\nuse crate::ir::support::*;\nuse crate::ir::types::*;\nuse crate::{Lent, Ref, t};\n",
    );
    for k in &out {
        let Some(s) = sigs.get(k) else { continue };
        for p in s.params.iter().chain(&s.ret) {
            ty(p, &mut types);
        }
        t.push_str(&outward(&old[k], s, &r, &name(*k), ""));
    }
    ir.insert("old.rs".into(), t);
    if o.switch {
        let mut t = String::from(
            "//! Today's form of each new function.\n#![allow(warnings)]\nuse crate::ir::support::*;\nuse crate::ir::types::*;\nuse crate::{Lent, Ref, t};\n",
        );
        for k in take {
            t.push_str(&outward(&old[k], &sigs[k], &r, &name(*k), "was_"));
        }
        ir.insert("was.rs".into(), t);
    }
    let mut t = String::from("//! C's structs.\n#![allow(warnings)]\nuse crate::ir::support::*;\n");
    for n in &types {
        t.push_str(&crate::emit::typedef(w, &r, n).replace(
            "#[repr(C)] #[derive(Clone, Copy)]",
            "#[repr(C, packed)] #[derive(Clone, Copy)]",
        ));
    }
    ir.insert("types.rs".into(), t);
    ir.insert("support.rs".into(), include_str!("support.rs.txt").into());
    let mut t = String::from(
        "//! The new-style functions (docs/research/ir-real-build.md).\npub mod support;\npub mod types;\npub mod data;\npub mod at;\npub mod old;\n",
    );
    if o.switch {
        t.push_str("pub mod was;\n");
    }
    for m in by.keys() {
        let _ = writeln!(t, "pub mod {m};");
    }
    let _ = writeln!(
        t,
        "/// The functions `hit` counts, in its order.\npub static NAMES: &[&str] = &[{}];",
        take.iter()
            .map(|k| format!("{:?}", name(*k)))
            .collect::<Vec<_>>()
            .join(", ")
    );
    ir.insert("mod.rs".into(), t);
    // The lift with today's bodies taken out.
    let mut edits: BTreeMap<&str, Vec<(std::ops::Range<usize>, String)>> = BTreeMap::new();
    for (i, k) in take.iter().enumerate() {
        let switch = o.switch.then_some(i);
        let o = &old[k];
        let path = format!("crate::ir::{}::{}", module(o), name(*k));
        let mut t = inward(o, &sigs[k], &r, &path, switch);
        if switch.is_some() {
            let f = if o.regs {
                format!("x_{:08x}", o.key)
            } else {
                o.name.clone()
            };
            t += &files[&o.file][o.at.clone()].replacen(
                &format!("pub fn {f}("),
                &format!("pub fn was_{f}("),
                1,
            );
        }
        edits.entry(&o.file).or_default().push((o.at.clone(), t));
    }
    for (f, mut e) in edits {
        e.sort_by_key(|x| std::cmp::Reverse(x.0.start));
        let t = files.get_mut(f).unwrap();
        for (r, x) in e {
            t.replace_range(r, &x);
        }
    }
    // A stub that refuses, as no caller names a saved register it reads: C
    // gives that register no meaning, so any value does.
    for k in take.iter().filter(|k| old[k].regs) {
        let stub = format!("let _ = (g, sp, a); panic!(\"{k:#010x} takes ");
        for t in files.values_mut() {
            if let Some(i) = t.find(&stub) {
                let end = i + t[i..].find('\n').unwrap();
                t.replace_range(i..end, &format!("x_{k:08x}(g, Regs::call(sp, a)) }}"));
            }
        }
    }
    let m = files.get_mut("main.rs").unwrap();
    let field = "pub struct Game {\n";
    assert!(m.contains(field));
    *m = m.replacen(field, "pub struct Game {\n    /// sp for the new-style functions, which pass none (`ir::support`).\n    pub frame: u32,\n", 1);
    let init = "ram: Ram::zeroed(),\n";
    assert!(m.contains(init));
    *m = m.replacen(
        init,
        "ram: Ram::zeroed(),\n            frame: 0x0300_7F00,\n",
        1,
    );
    let lent = "    fn cells(b: &'a [std::cell::Cell<u8>]";
    assert!(m.contains(lent));
    *m = m.replacen(
        lent,
        &format!("    /// All of the local, and where in it this points (`ir::support`).\n    pub fn whole(self) -> (&'a [std::cell::Cell<u8>], i32) {{ (self.b, self.at) }}\n\n{lent}"),
        1,
    );
    m.push_str("\nmod ir;\n");
    let dir = Path::new(&o.out);
    let src = dir.join("src");
    std::fs::create_dir_all(src.join("ir")).unwrap();
    for e in std::fs::read_dir(src.join("ir")).unwrap().flatten() {
        if !ir.contains_key(e.file_name().to_str().unwrap()) {
            std::fs::remove_file(e.path()).unwrap();
        }
    }
    for (n, t) in &files {
        put(&src.join(n), t);
    }
    for (n, t) in &ir {
        put(&src.join("ir").join(n), t);
    }
    for f in ["build.rs", "pcs.txt", "Cargo.toml"] {
        let t = std::fs::read_to_string(Path::new(&o.lift).join(f)).unwrap();
        let t = if f == "Cargo.toml" {
            t.replace(
                "gbaa-native-emerald",
                &format!("gbaa-native-{}", o.crate_name),
            )
        } else {
            t
        };
        put(&dir.join(f), &t);
    }
    if !dir.join("rom.gba").exists() {
        std::fs::copy(Path::new(&o.lift).join("rom.gba"), dir.join("rom.gba")).unwrap();
    }
    let lines: usize = by
        .keys()
        .map(|m| ir[&format!("{m}.rs")].lines().count())
        .sum();
    println!(
        "{} modules, {lines} lines, {} of today's functions called; in {}",
        by.len(),
        out.len(),
        o.out
    );
}
