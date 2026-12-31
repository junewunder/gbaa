//! What a set of facts says of every access, call and store of a program,
//! as JSON, for a scorer that compares two sets (docs/research/ir-unseen.md,
//! `unseen/score.py`).

use crate::facts::Doc;
use crate::infer::c_type;
use crate::lab::{Out, St};
use crate::tree::{Facts, Maker, Place, Root, Step, T};
use crate::value::{Bin, Fun, Op, Rel, To, V, W};
use crate::world::World;
use codegen::types::Ty;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

fn s(x: &str) -> String {
    format!(
        "\"{}\"",
        x.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
    )
}

fn text(t: &Ty) -> String {
    match t {
        Ty::Array(e, n) => format!("{}[{n}]", text(e)),
        Ty::Bytes(n) => format!("bytes[{n}]"),
        Ty::Ptr(p) => format!("{} *", text(p)),
        t => c_type(t).unwrap_or("?".into()),
    }
}

/// Every struct a place goes through, outermost first, and how far into it
/// the place is (an unknown index counts as the first).
fn levels(m: &Maker, a: V, p: &Place) -> Vec<(String, u32)> {
    let mut t = match &p.root {
        Root::Global(c) => m.datum(*c).map(|x| x.1),
        Root::Ptr(x) => match &x.t {
            T::Ptr(t) => Some(t.clone()),
            // The value has no variable here, but its type is known.
            _ => m
                .parts(a)
                .0
                .iter()
                .filter(|t| t.1 == 1)
                .find_map(|t| m.points(t.0)),
        },
        Root::Local(i) => m.obj_types().get(*i).cloned(),
        Root::Raw(_) => None,
    };
    let mut out: Vec<(String, u32)> = vec![];
    for st in &p.steps {
        t = match (st, t) {
            (Step::At(..), t) => t,
            (Step::Idx(x, n), Some(Ty::Array(e, _))) => {
                if let crate::tree::K::Int(c) = x.k {
                    out.iter_mut().for_each(|l| l.1 += c.wrapping_mul(*n));
                }
                Some(*e)
            }
            (Step::Field(n, o), Some(Ty::Named(name))) => {
                out.iter_mut().for_each(|l| l.1 += o);
                out.push((name.clone(), *o));
                let types = &m.w.names.typed;
                types
                    .fields_of(&name)
                    .and_then(|f| f.1.iter().find(|f| f.0 == n).map(|f| f.2.clone()))
            }
            _ => None,
        };
    }
    out
}

/// Where a pointer came from.
fn via(f: &Fun, m: &Maker, v: V) -> String {
    match &f.ops[v] {
        Op::Param(n) => format!("[\"param\",{},{n}]", f.key),
        Op::Const(c) => format!("[\"global\",{c}]"),
        Op::Call(To::Fn(k), _) => format!("[\"ret\",{k}]"),
        Op::Load(W::W, a) => match m.place(*a, Some((W::W, None))) {
            Some(p) => match levels(m, *a, &p).last() {
                Some((n, o)) => format!("[\"field\",{},{o}]", s(n)),
                None => match p.root {
                    Root::Global(c) => format!("[\"global\",{c}]"),
                    _ => "[\"other\"]".into(),
                },
            },
            None => "[\"raw\"]".into(),
        },
        Op::Phi(_) => "[\"phi\"]".into(),
        _ => "[\"other\"]".into(),
    }
}

/// How the uses of a loaded value read its sign: "s", "u", both or neither.
fn sign(f: &Fun, live: &[bool], v: V, w: W) -> String {
    let n = 8 * w.bytes() as u8;
    let mut o = BTreeSet::new();
    for u in (0..f.ops.len()).filter(|&u| live[u] && f.ops[u].uses().contains(&v)) {
        match &f.ops[u] {
            Op::Bits {
                lo: 0,
                n: m,
                signed: true,
                ..
            } if *m == n => {
                o.insert('s');
            }
            Op::Bits { .. } | Op::Phi(_) | Op::Copy(_) | Op::Call(..) => {}
            Op::Store(x, _, y) if *y == v && *x <= w => {}
            Op::Bin(Bin::And | Bin::Or | Bin::Xor | Bin::Shl, ..) => {}
            Op::Rel(Rel::Eq | Rel::Ne, a, b) => {
                let k = f.konst(*a).or(f.konst(*b));
                if n < 32 && k.is_some_and(|k| k != 0) {
                    o.insert('u');
                }
            }
            Op::Rel(Rel::Slt | Rel::Sle, ..) | Op::Bin(Bin::Sar | Bin::SDiv | Bin::SRem, ..)
                if n == 32 =>
            {
                o.insert('s');
            }
            Op::Rel(Rel::Ult | Rel::Ule, ..) | Op::Bin(Bin::Shr | Bin::UDiv | Bin::URem, ..)
                if n == 32 =>
            {
                o.insert('u');
            }
            _ if n < 32 => {
                o.insert('u');
            }
            _ => {}
        }
    }
    o.into_iter().collect()
}

fn fun(w: &World, facts: &Facts, f: &Fun) -> String {
    let m = Maker::new(w, f, facts, vec![]);
    let live = f.live();
    let mut o = String::new();
    let mut nth: BTreeMap<u32, u32> = BTreeMap::new();
    let mut list: Vec<String> = vec![];
    for v in (0..f.ops.len()).filter(|&v| live[v]) {
        let at = f.at.get(&v).copied().unwrap_or(0);
        match &f.ops[v] {
            Op::Load(wd, a) | Op::Store(wd, a, _) => {
                let i = nth.entry(at).or_default();
                let mut r = format!("[\"access\",{at},{i},{}", wd.bytes());
                *i += 1;
                let store = matches!(f.ops[v], Op::Store(..));
                let _ = write!(r, ",{}", store as u8);
                let typed = m.typed_access(v, *wd, *a, &live);
                let p = m
                    .place(*a, Some((*wd, None)))
                    .or_else(|| typed.then(|| m.unit(*a, *wd)).flatten());
                match &p {
                    Some(p) => {
                        let l: Vec<String> = levels(&m, *a, p)
                            .iter()
                            .map(|(n, o)| format!("[{},{o}]", s(n)))
                            .collect();
                        let _ = write!(
                            r,
                            ",[{}],{},{}",
                            l.join(","),
                            s(&text(&p.ty)),
                            p.bits.is_some() as u8
                        );
                    }
                    None => {
                        let _ = write!(r, ",[],null,{}", 2 * typed as u8);
                    }
                }
                // The address by itself: what it starts from, how far, how
                // its indexes scale; right or not for the type there.
                let (terms, c, sp) = m.parts(*a);
                let base = terms
                    .iter()
                    .position(|t| t.1 == 1 && m.points(t.0).is_some());
                let ks: Vec<String> = terms
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| Some(*i) != base)
                    .map(|(_, t)| t.1.to_string())
                    .collect();
                let (from, ty, c) = match base {
                    Some(i) => (
                        via(f, &m, terms[i].0),
                        text(&m.points(terms[i].0).unwrap()),
                        c,
                    ),
                    None if sp.is_some() => ("[\"stack\"]".into(), String::new(), c),
                    None => match m.datum(c as u32).filter(|_| (0..1 << 32).contains(&c)) {
                        Some((g, t)) => (format!("[\"global\",{g}]"), text(&t), c - g as i64),
                        None => (
                            match &terms[..] {
                                [(t, 1), ..] => via(f, &m, *t),
                                _ => "[\"raw\"]".into(),
                            },
                            String::new(),
                            c,
                        ),
                    },
                };
                let sg = if store {
                    String::new()
                } else {
                    sign(f, &live, v, *wd)
                };
                let _ = write!(r, ",{from},{},{c},[{}],{}]", s(&ty), ks.join(","), s(&sg));
                list.push(r);
                // A pointer put where one is kept.
                if let Op::Store(W::W, _, x) = f.ops[v]
                    && let Some(p) = &p
                {
                    let t = m.points(x).map(|t| text(&t));
                    let l = levels(&m, *a, p);
                    let l = l
                        .last()
                        .map(|(n, o)| format!("[{},{o}]", s(n)))
                        .unwrap_or("null".into());
                    list.push(format!(
                        "[\"put\",{at},{l},{},{},{}]",
                        s(&text(&p.ty)),
                        t.map(|t| s(&t)).unwrap_or("null".into()),
                        f.konst(x).map(|c| c.to_string()).unwrap_or("null".into())
                    ));
                }
            }
            Op::Call(To::Fn(k), args) => {
                for (i, &a) in args.iter().enumerate() {
                    let width = match f.ops[a] {
                        Op::Load(w, _) => 8 * w.bytes(),
                        Op::Bits { n, .. } => n as u32,
                        _ => 0,
                    };
                    list.push(format!(
                        "[\"arg\",{at},{k},{i},{},{},{width}]",
                        m.points(a).map(|t| s(&text(&t))).unwrap_or("null".into()),
                        f.konst(a).map(|c| c.to_string()).unwrap_or("null".into()),
                    ));
                }
            }
            // A pointer stepped along: `p = phi(.., p + c)`.
            Op::Phi(a) => {
                let Some(t) = m.points(v) else { continue };
                for x in a {
                    if let Op::Bin(Bin::Add, p, c) = f.ops[x.1]
                        && p == v
                        && let Some(c) = f.konst(c)
                    {
                        list.push(format!("[\"step\",{},{}]", s(&text(&t)), c as i32));
                    }
                }
            }
            _ => {}
        }
    }
    let _ = write!(o, "{}", list.join(",\n"));
    o
}

fn doc_text(w: &World, d: &Doc) -> String {
    d.lines(&|k| w.name(k).unwrap_or(format!("f_{k:08x}")))
        .join("\n")
}

/// `trace JOBS`: a line each, `REF FACTS OUT`. FACTS are read, those that
/// change behaviour dropped (unless REF is given: then they are compared
/// with it), carried on by the rules, and what they say written to OUT.
/// `-` is no facts, or no comparison.
pub fn main(w: &World, bits: &Facts, jobs: &str) {
    let base = std::sync::Mutex::new(crate::base(w));
    let mut st0 = St::new(w, bits, Doc::default());
    st0.settle(w, true);
    let o0 = st0.out();
    let read = |p: &str| -> (Doc, Vec<String>) {
        if p == "-" {
            return Default::default();
        }
        Doc::parse(&std::fs::read_to_string(p).expect(p), &|n| w.find(n))
    };
    let jobs: Vec<Vec<&str>> = jobs
        .lines()
        .map(|l| l.split_whitespace().collect())
        .filter(|l: &Vec<&str>| l.len() == 3)
        .collect();
    let refs: BTreeMap<&str, (St, BTreeMap<u32, Out>)> = jobs
        .iter()
        .map(|j| j[0])
        .filter(|r| *r != "-")
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|r| {
            let mut st = St::new(w, bits, read(r).0);
            st.settle(w, true);
            let o = st.out();
            (r, (st, o))
        })
        .collect();
    jobs.par_iter().for_each_init(
        || base.lock().unwrap().clone(),
        |base, j| {
            let (doc, unread) = read(j[1]);
            let (given, dropped) = if j[0] == "-" {
                crate::lab::accept(w, bits, &st0, &o0, doc, &|k| {
                    w.name(k).unwrap_or(format!("f_{k:08x}"))
                })
            } else {
                (doc, 0)
            };
            let mut st = St::new(w, bits, given.clone());
            st.settle(w, true);
            let o = st.out();
            let n = |o: &BTreeMap<u32, Out>| o.values().map(|o| o.spots.len()).sum::<usize>();
            let mut r = String::from("{");
            let _ = write!(
                r,
                "\"unread\":[{}],\"dropped\":{dropped},\"given\":{},\"doc\":{},\"spots\":{}",
                unread.iter().map(|u| s(u)).collect::<Vec<_>>().join(","),
                s(&doc_text(w, &given)),
                s(&doc_text(w, &st.doc)),
                n(&o)
            );
            if let Some((was, ow)) = refs.get(j[0]) {
                let ch: Vec<u32> = ow
                    .iter()
                    .filter(|(k, b)| o.get(k).is_none_or(|o| o.text != b.text))
                    .map(|x| *x.0)
                    .collect();
                let bad = |runs| crate::lab::wrong_as(was, ow, &st, &ch, runs, base);
                let _ = write!(
                    r,
                    ",\"changed\":{},\"caught\":{},\"spots_ref\":{}",
                    ch.len(),
                    bad(40) || bad(400),
                    n(ow)
                );
            }
            let mut fs = vec![];
            for (k, x) in &o {
                let ps: Vec<String> = (0..st.w.sigs[k].params.len())
                    .map(|i| s(&Maker::new(&st.w, &x.f, &st.facts, vec![]).param_ty(*k, i)))
                    .collect();
                fs.push(format!(
                    "\"{k}\":{{\"params\":[{}],\"ret\":{},\"rets\":{},\"spots\":{},\"seen\":[{}]}}",
                    ps.join(","),
                    s(&st.w.sigs[k].ret_ty),
                    st.w.sigs[k].ret,
                    x.spots.len(),
                    fun(&st.w, &st.facts, &x.f)
                ));
            }
            let _ = write!(r, ",\"funs\":{{{}}}}}", fs.join(",\n"));
            std::fs::write(j[2], r).unwrap();
        },
    );
}

/// `ask FACTS BYTES OUT`: what a fresh reader gets, the functions with most
/// stuck spots first, up to so many bytes; with FACTS, those in force too.
pub fn ask(w: &World, bits: &Facts, facts: &str, max: usize, out: &str) {
    let doc = if facts == "-" {
        Doc::default()
    } else {
        Doc::parse(&std::fs::read_to_string(facts).expect(facts), &|n| {
            w.find(n)
        })
        .0
    };
    let mut st = St::new(w, bits, doc);
    st.settle(w, true);
    let o = st.out();
    // `ASK_ONLY`: just these functions, stuck or not.
    let only: Option<BTreeSet<u32>> = std::env::var("ASK_ONLY")
        .ok()
        .map(|l| l.split_whitespace().filter_map(|n| w.find(n)).collect());
    let mut by: Vec<(&u32, &Out)> = o
        .iter()
        .filter(|x| match &only {
            Some(l) => l.contains(x.0),
            None => !x.1.spots.is_empty(),
        })
        .collect();
    by.sort_by_key(|x| (std::cmp::Reverse(x.1.spots.len()), *x.0));
    let name = |k: u32| st.w.name(k).unwrap_or(format!("f_{k:08x}"));
    let (mut n, mut left) = (0, 0);
    let mut t = String::new();
    let mut parts: Vec<(u32, String)> = vec![];
    for (k, x) in by {
        let mut p = format!("==== {} ====\n-- program\n{}", name(*k), x.text);
        let _ = write!(
            p,
            "-- variables: {}\n\n-- values\n{}\n-- stuck\n",
            crate::print::table(&st.w, &st.facts, &x.f, &x.p),
            x.f.text(&|k| st.w.name(k))
        );
        for s in &x.spots {
            let at = if s.kind == "raw" || s.kind == "args" {
                format!("{:#x}", s.at)
            } else {
                s.at.to_string()
            };
            let _ = writeln!(p, "{} {at}: {}", s.kind, s.say);
        }
        p.push('\n');
        if n + p.len() > max && n > 0 {
            left += 1;
            continue;
        }
        n += p.len();
        parts.push((*k, p));
    }
    // `ASK_NEW`: say nothing of the functions that aren't stuck.
    let brief = std::env::var("ASK_NEW").is_ok();
    if facts != "-" {
        t.push_str("==== facts in force ====\n");
        t.push_str(&doc_text(&st.w, &st.doc));
        t.push_str("\n\n");
        if !brief {
            // Those with nothing stuck are where a wrong fact would show.
            t.push_str("==== functions with nothing stuck, as they print now ====\n");
            for (k, x) in o.iter().filter(|x| x.1.spots.is_empty()) {
                let _ = writeln!(t, "// {}\n{}", name(*k), x.text);
            }
        }
    }
    parts.sort_by_key(|x| x.0);
    parts.iter().for_each(|p| t.push_str(&p.1));
    println!(
        "{} functions, {left} left out, {} bytes",
        parts.len(),
        t.len()
    );
    std::fs::write(out, t).unwrap();
}
