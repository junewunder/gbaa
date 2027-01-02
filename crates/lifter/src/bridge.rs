//! The functions of a crate of ours ([`crate::whole`]) in a game that
//! today's lifter (`codegen::native`) builds, which keeps the rest. All that
//! knows of both is made here, and goes with that lifter (#179, #185).
//!
//! Theirs to ours: each of ours is a stand-in to them (`gbaa-lift --replace
//! standins.toml`), the function of their calls and of pointers alike, in
//! the one shape they have for it: the stack's lowest address and r0 to r3.
//! Ours to theirs: through their table of all functions, in the same shape.
//! Further arguments are on the stack, where the machine has them.
//!
//! A stand-in of theirs may read where its caller goes on (`lr = true` in the
//! holes file): a task switcher keeps it as where the task is. No print has
//! that address, so it is found by where in the print the call is, which Rust
//! knows ([`returns`]).

use crate::game::Game;
use crate::print::func_name;
use crate::prog::{Callee, K};
use crate::whole::{Crate, Face, of_word, whole, word};
use codegen::func::{Plan, exits};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

/// Their side: a module of their crate.
pub(crate) const THEIRS: &str = include_str!("bridge/theirs.rs.txt");

/// The functions `ks` of `g` as a crate, with what their lift takes in to
/// call them: `standins.toml`, and `bridge.rs`, a module for it. `lr`: those
/// of theirs that read where their caller goes on.
pub fn bridge(g: &mut Game, ks: &[u32], guest: &Path, lr: &BTreeSet<u32>) -> Result<Crate, String> {
    let mut c = whole(g, ks, guest)?;
    returns(g, &mut c, lr)?;
    let mut entries = String::from(
        "//! Each function as the machine calls it: with r0 to r3, and the rest of its\n\
         //! arguments up from the stack's lowest address.\n\nuse crate::game::*;\n\n\
         /// What r0 to r3 have after a function that changes them where C says\n\
         /// nothing of them, and where nobody passes one: who reads it gets\n\
         /// nothing that would do by chance.\n\
         pub const JUNK: [u32; 4] = [0xbad0_0bad, 0xbad1_1bad, 0xbad2_2bad, 0xbad3_3bad];\n",
    );
    let mut standins = String::new();
    let changed = crate::left::changed(g);
    for (&k, calls) in &c.calls {
        entries += &entry(g, k, changed[&k]);
        // Their table keeps what it is told of.
        let theirs: Vec<String> = (calls.iter().filter(|k| c.missing.contains_key(k)))
            .map(|k| format!("{k:#010x}"))
            .collect();
        let calls = match theirs.is_empty() {
            true => String::new(),
            false => format!("    // Calls {}.\n", theirs.join(", ")),
        };
        let _ = write!(
            standins,
            "[[standin]]\nentry = {k:#010x}\nwhy = \"the new lifter's\"\ncode = '''\n\
             pub fn f_{k:08x}(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {{\n\
             {calls}    crate::bridge::enter(g, sp, a, game::entries::e_{k:08x})\n}}\n'''\n\n"
        );
    }
    c.files.insert("src/entries.rs".into(), entries);
    let lib = c.files.get_mut("src/lib.rs").unwrap();
    *lib += "pub mod entries;\n";
    c.files.insert("standins.toml".into(), standins);
    c.files.insert("bridge.rs".into(), THEIRS.into());
    Ok(c)
}

/// A place in a file of the print: its line and column.
type At = (usize, usize);

/// Has each of `lr` told where its caller goes on, each time one of ours
/// calls it: where the calls are is in `src/returns.rs`, with the address for
/// each.
fn returns(g: &Game, c: &mut Crate, lr: &BTreeSet<u32>) -> Result<(), String> {
    let lr: BTreeSet<u32> = (lr.iter().copied())
        .filter(|k| c.missing.contains_key(k))
        .collect();
    if lr.is_empty() {
        return Ok(());
    }
    let one = |(&k, calls): (&u32, &BTreeSet<u32>)| {
        let any = !lr.is_disjoint(calls);
        any.then(|| Ok((func_name(g, k), goes_on(g, k, &lr)?)))
    };
    let of: Result<BTreeMap<String, Vec<(u32, u32)>>, String> =
        c.calls.par_iter().filter_map(one).collect();
    let mut of = of?;
    let lr: BTreeMap<String, u32> = lr.into_iter().map(|k| (func_name(g, k), k)).collect();
    let (mut table, mut files) = (String::new(), String::new());
    for (file, text) in c.files.iter().filter(|f| f.0.starts_with("src/code/")) {
        let mut all = vec![];
        for (name, seen) in written(text, &lr) {
            let known = of.remove(name).unwrap_or_default();
            let same = |(a, b): (&(u32, At), &(u32, u32))| a.0 == b.0;
            if seen.len() != known.len() || !seen.iter().zip(&known).all(same) {
                return Err(format!(
                    "{name}: its calls are others in print than in the tree"
                ));
            }
            all.extend(seen.iter().zip(&known).map(|(a, b)| (a.1, b.1)));
        }
        if !all.is_empty() {
            let (path, sum) = (file.trim_start_matches("src/"), hash(text.as_bytes()));
            let _ = writeln!(
                files,
                "const _: () = assert!(\n    hash(include_bytes!({path:?})) == {sum:#018x},\n    \
                 \"{file} was edited: have gbaa-read write this crate again\"\n);"
            );
            let _ = writeln!(table, "    ({file:?}, &[");
            for ((line, column), at) in all {
                let _ = writeln!(table, "        ({line}, {column}, {at:#010x}),");
            }
            table += "    ]),\n";
        }
    }
    if let Some(name) = of.keys().next() {
        return Err(format!("{name}: its calls aren't in print"));
    }
    let externs = c.files.get_mut("src/externs.rs").unwrap();
    for name in lr.keys() {
        let (head, rest) = (externs.split_once(&format!("pub fn {name}(")))
            .ok_or_else(|| format!("{name}: no such function in externs.rs"))?;
        let (takes, body) = rest.split_once("{\n").unwrap();
        *externs = format!(
            "{head}#[track_caller]\npub fn {name}({takes}{{\n    crate::returns::tell(g);\n{body}"
        );
    }
    let text = include_str!("bridge/returns.rs.txt").replace("    // All.\n", &table);
    let text = text.replace("// The files.\n", &files);
    c.files.insert("src/returns.rs".into(), text);
    *c.files.get_mut("src/lib.rs").unwrap() += "mod returns;\n";
    Ok(())
}

/// Each call of one of `lr` in the tree of `k`, in the order of its print:
/// whom, and where the machine goes on after it.
pub(crate) fn goes_on(g: &Game, k: u32, lr: &BTreeSet<u32>) -> Result<Vec<(u32, u32)>, String> {
    let l = crate::lift::lift(g, k)?;
    let blocks = g.blocks[&k].blocks.values();
    let all = blocks.flat_map(|b| exits(g.ctx, b));
    let calls = all.filter_map(|e| match e.plan {
        Plan::Call { ret, .. } => Some((e.at, ret)),
        _ => None,
    });
    let calls: BTreeMap<u32, u32> = calls.collect();
    let mut out = vec![];
    crate::prog::walk_all(&l.tree.body, &mut |x| {
        if let K::Call(Callee::Fn(t), _, did) = &x.k
            && lr.contains(t)
        {
            let at = did.of.and_then(|v| calls.get(l.values.at.get(&v)?));
            out.push((*t, at.copied()));
        }
    });
    let none = || format!("{k:#010x}: a call in its tree is at none in its code");
    let sure = |(t, at): (u32, Option<u32>)| Some((t, at?));
    (out.into_iter().map(sure).collect::<Option<_>>()).ok_or_else(none)
}

/// What `returns.rs` knows a file by: the same as there.
fn hash(text: &[u8]) -> u64 {
    let all = text.chunks(8).map(|c| {
        let mut word = [0; 8];
        word[..c.len()].copy_from_slice(c);
        u64::from_le_bytes(word)
    });
    all.fold(text.len() as u64, |n, w| {
        (n ^ w).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(29)
    })
}

/// The functions in a file of the print that call one of `lr`, and where.
fn written<'a>(text: &'a str, lr: &BTreeMap<String, u32>) -> Vec<(&'a str, Vec<(u32, At)>)> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out: Vec<(&str, Vec<(u32, At)>)> = vec![];
    let mut name = "";
    for (i, l) in text.lines().enumerate() {
        if let Some(l) = l.strip_prefix("pub fn ") {
            name = &l[..l.find(|c| !word(c)).unwrap_or(l.len())];
            continue;
        }
        let l = l.split("//").next().unwrap();
        let mut from = 0;
        while let Some(at) = l[from..].find(word).map(|n| n + from) {
            let end = l[at..].find(|c| !word(c)).map_or(l.len(), |n| n + at);
            from = end;
            if let Some(&t) = lr.get(&l[at..end]).filter(|_| l[end..].starts_with('(')) {
                if out.last().is_none_or(|x| x.0 != name) {
                    out.push((name, vec![]));
                }
                let column = l[..at].chars().count() + 1;
                out.last_mut().unwrap().1.push((t, (i + 1, column)));
            }
        }
    }
    out
}

/// Not `f_`: they put a function's name for that wherever they see it.
/// `changed`: the registers that aren't as they came after it, a bit each.
fn entry(g: &Game, k: u32, changed: u32) -> String {
    let f = Face::of(g, k);
    let mut args: Vec<String> = (f.takes.iter().enumerate())
        .map(|(i, t)| match i {
            0..4 => of_word(t, &format!("a[{i}]")),
            _ => of_word(t, &format!("g[Ptr::<u32>::at(g.sp + {})]", 4 * (i - 4))),
        })
        .collect();
    if f.console {
        args.push("g".into());
    }
    let call = format!("{}({})", func_name(g, k), args.join(", "));
    let call = call + if f.stops { "?" } else { "" };
    let after = |r: usize| match changed >> r & 1 {
        0 => format!("a[{r}]"),
        _ => format!("JUNK[{r}]"),
    };
    let (r, r0) = match &f.gives {
        Some(t) => (format!("let r = {call}"), word(t, "r")),
        None => (call, after(0)),
    };
    let (r1, r2, r3) = (after(1), after(2), after(3));
    format!(
        "\npub fn e_{k:08x}(a: [u32; 4], g: &mut Game) -> Result<[u32; 4], Exit> {{\n    \
         {r};\n    Ok([{r0}, {r1}, {r2}, {r3}])\n}}\n"
    )
}
