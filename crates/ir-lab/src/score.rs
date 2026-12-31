//! Today's lift and this printer's Rust, each counted against pret's C with
//! pret-score's own leftover counts.

use pret_score::leftovers::{self, Func, KINDS};
use std::collections::BTreeMap;

/// What this printer writes that pret-score, made for today's prelude,
/// doesn't know: `(raw addresses, casts)`.
pub fn own(body: &str) -> (u64, u64) {
    let n = |s: &str| body.matches(s).count() as u64;
    (
        n("*Ptr::<"),
        n(".addr()") + n(".cast()") + n("Ptr::at(") + n(">::at(") - n("*Ptr::<"),
    )
}

/// `new`: each function's name and text. `src`: the decomp's folder.
pub fn score(new: &BTreeMap<String, String>, lift: &std::path::Path, src: &std::path::Path) {
    let mut c = vec![];
    let mut sources = pret_score::kinds::Sources::new();
    for p in pret_score::c_files(&src.join("src")).unwrap() {
        let text = String::from_utf8_lossy(&std::fs::read(&p).unwrap()).into_owned();
        let rel = p.strip_prefix(src).unwrap().display().to_string();
        c.extend(leftovers::c_definitions(&text, &rel));
        sources.insert(rel, text.lines().map(String::from).collect());
    }
    let files: Vec<String> = std::fs::read_dir(lift.join("src"))
        .unwrap()
        .map(|p| std::fs::read_to_string(p.unwrap().path()).unwrap())
        .collect();
    let heads = pret_score::lift_heads(files.iter().map(String::as_str));
    let old: Vec<Func> = pret_score::lift_functions(files.iter().map(String::as_str))
        .into_iter()
        .filter(|(n, _)| new.contains_key(n))
        .map(|(n, b)| Func {
            head: heads.get(&n).cloned().unwrap_or_default(),
            name: n,
            body: b.join("\n"),
            file: String::new(),
        })
        .collect();
    let have: std::collections::BTreeSet<&str> = old.iter().map(|f| f.name.as_str()).collect();
    let mine: Vec<Func> = new
        .iter()
        .filter(|(n, _)| have.contains(n.as_str()))
        .map(|(n, b)| {
            let (head, body) = b.split_at(b.find("{\n").unwrap_or(0));
            Func {
                name: n.clone(),
                head: head.into(),
                body: body.into(),
                file: String::new(),
            }
        })
        .collect();
    let (a, b) = (
        leftovers::score(&old, &c, &sources),
        leftovers::score(&mine, &c, &sources),
    );
    let (mut raw, mut casts) = (0, 0);
    for f in &mine {
        let (r, k) = own(&f.body);
        raw += r;
        casts += k;
    }
    println!(
        "{} functions in both and in the C",
        a.functions.min(b.functions)
    );
    println!("{:<20}{:>10}{:>10}", "leftovers", "today", "new");
    let (mut x, mut y) = (0, 0);
    for k in KINDS {
        let extra = match k {
            "raw_addr" => raw,
            "casts" => casts,
            _ => 0,
        };
        let (p, q) = (a.kinds[k].total, b.kinds[k].total + extra);
        x += p;
        y += q;
        println!("{k:<20}{p:>10}{q:>10}");
    }
    println!("{:<20}{x:>10}{y:>10}", "all");
    let lines = |f: &[Func]| {
        f.iter()
            .map(|f| {
                f.body
                    .lines()
                    .filter(|l| !l.trim().is_empty() && !l.trim().starts_with("//"))
                    .count()
            })
            .sum::<usize>()
    };
    println!("{:<20}{:>10}{:>10}", "lines", lines(&old), lines(&mine));
}
