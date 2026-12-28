//! A register local's live ranges apart (unit `readable/register-split`):
//! a register the function reuses for unrelated values (a `u8` mode
//! early, a table pointer later) prints as one local of one type and one
//! name, where C has one variable per value. This finds each register
//! local's **webs** in a function's printed text: the writes that reach a
//! common read, joined, and the reads they reach. Two webs share no value,
//! so each can be a local of its own, named and typed by its own uses
//! ([`super::local_names`] names them; [`super::ref_binds`], which runs
//! after, types each one apart).
//!
//! It is a pass over the printed text, as Rust reads it: the statements,
//! blocks, `if`s, `match`es, loops and labelled blocks, with `break` and
//! `continue` to their labels, give a control flow graph that has every
//! path the code can take (it may have more: a `match` reaches each arm,
//! a loop may run none), and reaching definitions over it give the webs.
//! The value a register comes in with is a write at the entry; the web
//! holding it keeps the register's declaration.
//!
//! Where the text has a form this doesn't read (an assignment inside an
//! expression's block, an `if let`), it gives no webs for the function;
//! a register bound again (`let r4`, `for r4 in`), borrowed `mut`, or used
//! anywhere the reads and writes it found don't account for, isn't split.
//! **Renaming a web changes no value**: every read sees only writes of its
//! own web, so it reads what it read before.

use std::collections::{BTreeMap, BTreeSet};

use super::syntax::Flow;

/// One web of a register local: its tokens' bytes in the text, the
/// blocks (`pc(0x…)` keys) they are printed in, and whether it holds the
/// value the register comes in with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Web {
    pub at: Vec<(usize, usize)>,
    pub pcs: BTreeSet<u32>,
    pub entry: bool,
    /// Bytes of its writes, in text order.
    pub writes: Vec<(usize, usize)>,
    /// Its reads: none for a value nothing reads.
    pub reads: usize,
}

/// The webs of each of `cands` (register locals declared outside `body`:
/// the entries) in `body`, text order, for those with two or more. `None`
/// where the text has a form this doesn't read.
pub fn webs(body: &str, cands: &[String]) -> Option<BTreeMap<String, Vec<Web>>> {
    let p = Flow::parse(body, cands)?;
    let mut seen = vec![0usize; cands.len()];
    for n in &p.nodes {
        for a in &n.acts {
            seen[a.name] += 1;
        }
    }
    let mut out = BTreeMap::new();
    for (n, name) in cands.iter().enumerate() {
        if !p.accounted(n, seen[n]) {
            continue;
        }
        let ws = webs_of(&p, n);
        if ws.len() >= 2 {
            out.insert(name.clone(), ws);
        }
    }
    Some(out)
}

/// A set of defs, a bit each.
#[derive(Clone, PartialEq, Eq)]
struct Bits(Vec<u64>);

impl Bits {
    fn new(n: usize) -> Bits {
        Bits(vec![0; n.div_ceil(64)])
    }
    fn set(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }
    fn clear(&mut self) {
        self.0.iter_mut().for_each(|w| *w = 0);
    }
    fn union(&mut self, o: &Bits) -> bool {
        let mut changed = false;
        for (a, b) in self.0.iter_mut().zip(&o.0) {
            let n = *a | *b;
            changed |= n != *a;
            *a = n;
        }
        changed
    }
    fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(w, &x)| {
            (0..64)
                .filter(move |b| x & 1 << b != 0)
                .map(move |b| w * 64 + b)
        })
    }
}

fn find(uf: &mut [usize], x: usize) -> usize {
    let mut r = x;
    while uf[r] != r {
        r = uf[r];
    }
    let mut y = x;
    while uf[y] != r {
        let nx = uf[y];
        uf[y] = r;
        y = nx;
    }
    r
}

fn webs_of(p: &Flow, n: usize) -> Vec<Web> {
    // Defs: 0 the entry's value, then each write.
    let mut def_of: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    let mut ndefs = 1;
    for (b, node) in p.nodes.iter().enumerate() {
        for (k, a) in node.acts.iter().enumerate() {
            if a.name == n && a.write {
                def_of.insert((b, k), ndefs);
                ndefs += 1;
            }
        }
    }
    let flow = |node: usize, set: &mut Bits| {
        for (k, a) in p.nodes[node].acts.iter().enumerate() {
            if a.name == n && a.write {
                set.clear();
                set.set(def_of[&(node, k)]);
            }
        }
    };
    let nn = p.nodes.len();
    let mut ins: Vec<Bits> = vec![Bits::new(ndefs); nn];
    ins[0].set(0);
    let mut work: Vec<usize> = (0..nn).collect();
    let mut queued = vec![true; nn];
    while let Some(b) = work.pop() {
        queued[b] = false;
        let mut out = ins[b].clone();
        flow(b, &mut out);
        for &s in &p.nodes[b].succ {
            if ins[s].union(&out) && !queued[s] {
                queued[s] = true;
                work.push(s);
            }
        }
    }
    // Join the defs each read sees; then each act's class.
    let mut uf: Vec<usize> = (0..ndefs).collect();
    let mut class_of: Vec<(usize, usize)> = Vec::new(); // (tok, def)
    let mut kinds: BTreeMap<usize, (bool, bool, Option<u32>)> = BTreeMap::new();
    for b in 0..nn {
        let mut set = ins[b].clone();
        for (k, a) in p.nodes[b].acts.iter().enumerate() {
            if a.name != n {
                continue;
            }
            kinds.insert(a.tok, (a.write, a.read, a.pc));
            let mut first = None;
            if a.read {
                for d in set.iter() {
                    match first {
                        None => first = Some(d),
                        Some(f) => {
                            let (x, y) = (find(&mut uf, f), find(&mut uf, d));
                            uf[x] = y;
                        }
                    }
                }
                // A read nothing reaches (code nothing runs) stays with
                // the entry's.
                let r = first.unwrap_or(0);
                class_of.push((a.tok, r));
            }
            if a.write {
                let d = def_of[&(b, k)];
                if let Some(f) = first {
                    let (x, y) = (find(&mut uf, f), find(&mut uf, d));
                    uf[x] = y;
                }
                if !a.read {
                    class_of.push((a.tok, d));
                }
                set.clear();
                set.set(d);
            }
        }
    }
    let entry_class = find(&mut uf, 0);
    let mut by: BTreeMap<usize, Web> = BTreeMap::new();
    let mut seen_tok = BTreeSet::new();
    for (tok, d) in class_of {
        if !seen_tok.insert(tok) {
            continue;
        }
        let c = find(&mut uf, d);
        let w = by.entry(c).or_default();
        let span = p.span(tok);
        w.at.push(span);
        let (write, read, pc) = kinds[&tok];
        if write {
            w.writes.push(span);
        }
        if read {
            w.reads += 1;
        }
        if let Some(pc) = pc {
            w.pcs.insert(pc);
        }
        w.entry = c == entry_class;
    }
    let mut ws: Vec<Web> = by.into_values().collect();
    for w in &mut ws {
        w.at.sort();
        w.writes.sort();
    }
    ws.sort_by_key(|w| (!w.entry, w.at.first().copied()));
    ws
}

/// What web `w` of `body` shows of a pointer ([`pointer_use`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pointer {
    /// It holds one: an address, a `Ref` made of it or given it.
    pub any: bool,
    /// A `Ref` made of it or given it (what [`super::ref_binds`] types).
    pub typed: bool,
    /// The type of the first such `Ref`, as a name: `t::ObjectEvent` is
    /// `object_event`, an array's element's (`[t::Evolution; 5]`:
    /// `evolution`). None for a primitive's.
    pub name: Option<String>,
}

/// A `Ref`'s type `ty` (`t::Task`, `[t::Evolution; 5]`) as a name.
fn type_name(ty: &str) -> Option<String> {
    let mut ty = ty.trim();
    while let Some(t) = ty.strip_prefix('[') {
        ty = t.split(';').next()?.trim();
    }
    let ty = ty.strip_prefix("t::").unwrap_or(ty);
    let plain = !ty.is_empty() && ty.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
    let prim = ["u8", "u16", "u32", "i8", "i16", "i32"].contains(&ty);
    (plain && !prim && ty.bytes().any(|c| c.is_ascii_lowercase()))
        .then(|| super::value_names::snake(ty))
}

/// Whether web `w` of `body` holds a pointer, as the text shows: one of
/// its words is a load's or store's address (`ld16(g, x)`, `st8(g, x &
/// !1, v)`), or that of a copy of it (`let c: u32 = x;`, `ld16(g, c)`),
/// is made a `Ref` (`Ref::<T>::new(x)`), or is written a `Ref` (`x = v15;`
/// where `let v15: Ref<…>`).
pub fn pointer_use(body: &str, w: &Web) -> bool {
    pointer_of(body, w).any
}

/// What web `w` of `body` shows of a pointer: [`pointer_use`]'s, and
/// whether a `Ref` is made of it or given it, and of what.
pub fn pointer_of(body: &str, w: &Web) -> Pointer {
    const MEM: [&str; 6] = ["ld8", "ld16", "ld32", "st8", "st16", "st32"];
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    // `name` a load's or store's address in `text`.
    let address = |text: &str, name: &str| {
        MEM.iter().any(|f| {
            let pat = format!("{f}(g, {name}");
            text.match_indices(&pat).any(|(i, _)| {
                let before_ok = i == 0 || !word(text.as_bytes()[i - 1]);
                let after = text.as_bytes().get(i + pat.len()).copied();
                before_ok && !after.is_some_and(word)
            })
        })
    };
    // The rest of the block a `let` at `at` is in: a printer's `vN` is
    // bound again in other blocks.
    let scope = |at: usize| {
        let b = body.as_bytes();
        let mut depth = 0i32;
        let mut j = at;
        while j < b.len() {
            match b[j] {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth < 0 {
                        break;
                    }
                }
                _ => {}
            }
            j += 1;
        }
        &body[at..j]
    };
    let plain = |v: &str| !v.is_empty() && v.bytes().all(word);
    let mut out = Pointer::default();
    for &(s, e) in &w.at {
        let before = &body[..s];
        let after = &body[e..];
        let addr_here = MEM.iter().any(|f| before.ends_with(&format!("{f}(g, ")));
        // `Ref::<T>::new(x)`, or `Ref::new(x)` (the type left to the use).
        let made = before.ends_with("::new(");
        let made_ty = before
            .strip_suffix(">::new(")
            .filter(|_| after.starts_with(')'))
            .and_then(|r| {
                let p = r.rfind("Ref::<")?;
                (!r[p..].contains('\n')).then(|| r[p + 6..].to_string())
            });
        let copy = before
            .rsplit_once("let ")
            .and_then(|(_, t)| t.strip_suffix(": u32 = "))
            .filter(|c| after.starts_with(';') && plain(c))
            .is_some_and(|c| {
                // To where it is bound again.
                let rest = scope(e);
                let rest = rest
                    .find(&format!("let {c}: "))
                    .map_or(rest, |i| &rest[..i]);
                address(rest, c)
            });
        // `x = v;` where the nearest `let v` before is a `Ref`.
        let given_ty = (w.writes.contains(&(s, e)))
            .then(|| after.strip_prefix(" = ")?.split_once(';'))
            .flatten()
            .filter(|(v, _)| plain(v))
            .and_then(|(v, _)| {
                let i = before.rfind(&format!("let {v}: "))?;
                let t = before[i..].strip_prefix(&format!("let {v}: Ref<"))?;
                let end = t.find("> = ")?;
                Some(t[..end].to_string())
            });
        let given = given_ty.is_some();
        out.any |= addr_here || made || copy || given;
        out.typed |= made || given;
        if out.name.is_none() {
            out.name = made_ty.or(given_ty).as_deref().and_then(type_name);
        }
    }
    out
}

/// Whether every write of web `w` of `body` is a call's result: an
/// element of a tuple's or an array's assignment (`(r0, r2) = f(…)`,
/// `[r0, r1, r2, r3] = …`) or `x = f(g, …)`, a function's (not a load).
pub fn callee_value(body: &str, w: &Web) -> bool {
    const MEM: [&str; 6] = ["ld8", "ld16", "ld32", "st8", "st16", "st32"];
    !w.writes.is_empty()
        && w.writes.iter().all(|&(_, e)| {
            let after = &body[e..];
            let line = after.split('\n').next().unwrap_or("");
            let tuple = line
                .find(" = ")
                .is_some_and(|i| line[..i].ends_with(')') || line[..i].ends_with(']'));
            let call = after.strip_prefix(" = ").is_some_and(|t| {
                let n = t
                    .bytes()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
                    .count();
                n > 0 && t[n..].starts_with("(g") && !MEM.contains(&&t[..n])
            });
            tuple || call
        })
}

/// `body` with each `(bytes, name)` of `edits` put in.
pub fn apply(body: &str, mut edits: Vec<((usize, usize), String)>) -> String {
    edits.sort_by_key(|e| e.0);
    let mut out = String::with_capacity(body.len());
    let mut at = 0;
    for ((s, e), name) in edits {
        out.push_str(&body[at..s]);
        out.push_str(&name);
        at = e;
    }
    out.push_str(&body[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn texts(body: &str, w: &Web) -> Vec<String> {
        w.at.iter().map(|&(s, e)| body[s..e].to_string()).collect()
    }

    #[test]
    fn two_values_two_webs() {
        let body = "    pc(0x08000101);\n    r5 = r1 as u8 as u32;\n    let v1: bool = r5 == 3;\n    pc(0x08000111);\n    r5 = ld32(g, r2);\n    st8(g, r5, 0);\n    return Ok(());\n}\n";
        let w = webs(body, &names(&["r5", "r1"])).unwrap();
        let r5 = &w["r5"];
        assert_eq!(r5.len(), 2);
        assert!(!r5[0].entry && !r5[1].entry);
        assert_eq!(r5[0].pcs, BTreeSet::from([0x08000101]));
        assert_eq!(r5[1].pcs, BTreeSet::from([0x08000111]));
        assert_eq!(texts(body, &r5[0]).len(), 2);
        // r1: one web, the entry's.
        assert!(!w.contains_key("r1"));
    }

    #[test]
    fn a_join_is_one_web() {
        let body =
            "    if c { r0 = 1; } else { r0 = 2; }\n    f(r0);\n    r0 = 3;\n    f(r0);\n}\n";
        let w = webs(body, &names(&["r0"])).unwrap();
        assert_eq!(w["r0"].len(), 2);
        assert_eq!(w["r0"][0].at.len(), 3);
        assert_eq!(w["r0"][1].at.len(), 2);
    }

    #[test]
    fn a_loop_carries_its_value_round() {
        // The write at the loop's end reaches the read at its start.
        let body = "    r1 = 0;\n    'l1: loop {\n        f(r1);\n        r1 = r1 + 1;\n        if r1 < 4 { continue 'l1; }\n        break 'l1;\n    }\n    r1 = 9;\n    f(r1);\n}\n";
        let w = webs(body, &names(&["r1"])).unwrap();
        assert_eq!(w["r1"].len(), 2);
        assert_eq!(w["r1"][0].at.len(), 5);
    }

    #[test]
    fn a_break_carries_its_value_out() {
        let body = "    'b1: {\n        r2 = 1;\n        if c { break 'b1; }\n        r2 = 2;\n    }\n    f(r2);\n    r2 = 5;\n    g(r2);\n}\n";
        let w = webs(body, &names(&["r2"])).unwrap();
        assert_eq!(w["r2"].len(), 2);
        assert_eq!(w["r2"][0].at.len(), 3);
    }

    #[test]
    fn the_entry_value_keeps_its_web() {
        let body = "    f(r0);\n    r0 = 2;\n    if c { r0 = 7; }\n    h(r0);\n    match r3 {\n        1 => { r0 = 5; f(r0); }\n        _ => {}\n    }\n}\n";
        let w = webs(body, &names(&["r0"])).unwrap();
        let r0 = &w["r0"];
        assert!(r0[0].entry);
        assert_eq!(r0[0].at.len(), 1);
        assert_eq!(r0.len(), 3);
    }

    #[test]
    fn tuples_and_calls() {
        let body = "    (r0, r2, r3) = f(g, r13)?;\n    h(r0);\n    [r0, r1, r2, r3] = k(g, [r0, r1, r2, r3])?;\n    return Ok(r0);\n}\n";
        let w = webs(body, &names(&["r0", "r2"])).unwrap();
        assert_eq!(w["r0"].len(), 2);
        assert_eq!(w["r2"].len(), 2);
    }

    #[test]
    fn shadowed_or_borrowed_isnt_split() {
        let body = "    r2 = 1;\n    f(r2);\n    'l5: for r2 in 0_u32..6 { f(r2); }\n    r2 = 3;\n    f(r2);\n    r4 = 1;\n    f(r4);\n    g(&mut r4);\n    r4 = 2;\n    f(r4);\n}\n";
        let w = webs(body, &names(&["r2", "r4"])).unwrap();
        assert!(w.is_empty());
    }

    #[test]
    fn a_block_in_an_expression_reads() {
        let body = "    r1 = 1;\n    call_fn(g, if r1 & 1 != 0 { r1 } else { r1 & !3 }, r13)?;\n    r1 = 2;\n    f(Regs { r: [r1, 0], f: [nf] });\n}\n";
        let w = webs(body, &names(&["r1"])).unwrap();
        assert_eq!(w["r1"].len(), 2);
        assert_eq!(w["r1"][0].at.len(), 4);
        // An assignment in one: no webs.
        let bad = "    let x = { r1 = 2; r1 };\n}\n";
        assert!(webs(bad, &names(&["r1"])).is_none());
    }

    #[test]
    fn a_compound_assignment_reads_its_web() {
        let body = "    r3 = 1;\n    r3 += 2;\n    f(r3);\n}\n";
        let w = webs(body, &names(&["r3"])).unwrap();
        assert!(w.is_empty());
    }

    #[test]
    fn a_pointer_shows_in_its_uses() {
        let body = "    r5 = r1 as u8 as u32;\n    let v2: u32 = r5;\n    f(v2);\n    let v15: Ref<[t::EvoData; 5]> = Ref::new(r4);\n    r5 = v15;\n    f(r5);\n    r5 = r13;\n    {\n        let v2: u32 = r5;\n        let v3: u32 = ld16(g, v2);\n    }\n}\n";
        let w = webs(body, &names(&["r5"])).unwrap();
        let r5 = &w["r5"];
        assert_eq!(r5.len(), 3);
        assert!(!pointer_use(body, &r5[0]));
        let p = pointer_of(body, &r5[1]);
        assert!(p.any && p.typed);
        assert_eq!(p.name.as_deref(), Some("evo_data"));
        let p = pointer_of(body, &r5[2]);
        assert!(p.any && !p.typed && p.name.is_none());
    }

    #[test]
    fn a_call_gives_its_value() {
        let body = "    (r0, r2) = f(g, r13)?;\n    h(r0);\n    r0 = Foo(g, r13, 1)?;\n    h(r0);\n    r0 = ld16(g, r1);\n    h(r0);\n}\n";
        let w = webs(body, &names(&["r0"])).unwrap();
        let r0 = &w["r0"];
        assert!(callee_value(body, &r0[0]));
        assert!(callee_value(body, &r0[1]));
        assert!(!callee_value(body, &r0[2]));
    }

    #[test]
    fn apply_renames_bytes() {
        let body = "r5 = 1; f(r5); r5 = 2;";
        let w = webs(&format!("{body}\n}}\n"), &names(&["r5"])).unwrap();
        let e: Vec<_> = w["r5"][1]
            .at
            .iter()
            .map(|&a| (a, "mode".to_string()))
            .collect();
        assert_eq!(apply(body, e), "r5 = 1; f(r5); mode = 2;");
    }
}
