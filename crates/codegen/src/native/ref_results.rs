//! Pointer results typed in their signatures (unit
//! `native/lift-pointer-signatures`): a function whose every `return`
//! gives a `Ref<T>` it holds (`return dst.addr();`) returns `Ref<T>`,
//! `return dst;`, and each call takes the `Ref`.
//!
//! A pass over the whole program's printed text after
//! [`super::ref_params`] (so a parameter it typed counts as held), while
//! every function's plain entry is still `f_<key>`. A function's result
//! is typed when its signature returns `u32` or `Result<u32, Exit>` and
//! every `return` line in its body is one of
//!
//! - `p.addr()` (or `Ok(p.addr())`), `p` declared `Ref<T>` where the
//!   return stands (the nearest `let` of it still in scope, else the
//!   parameter's: a name shadowed, as string_util's `dest_copy` is, takes
//!   the declaration the return sees), one `T` for the whole body, and not
//!   a register local (`r0`-`r15`: a register holds a pointer at one point
//!   and a count at the next, as list_length's `r0` does);
//! - a constant (a null), which becomes `Ref::new(c)`;
//!
//! with at least one of the first kind, and its body ends in a `return`,
//! `unreachable!()` or a labelled `loop` (no tail expression). Not a
//! stand-in's, a checked function's or a cut's callee (`skip`), nor a
//! function named anywhere but a call or its definition (a table, a
//! function pointer: their type is the word's).
//!
//! At each call: `let q: Ref<T> = Ref::new(f_<key>(…));` becomes
//! `let q: Ref<T> = f_<key>(…);`; a call standing as its own statement
//! is left as it is (its result unused); anywhere else the call takes
//! `.addr()`, the word the guest's r0 held (the adapters `x_` and `a_`
//! so), or `.map(Ref::addr)` where it is a `Result` no `?` takes the
//! `Ref` out of (an adapter passing it back whole). **No byte changes**: `Ref::new` and `addr` are the same word.
//!
//! What's left: [`returns_addr`] counts the `return p.addr();` lines
//! still printed (the report's `returns_addr`, barred), and
//! `GBAA_REF_RESULTS_WHY=1` prints why each function with one keeps `u32`.

use std::collections::{BTreeMap, BTreeSet};

use super::ref_params::{declared_refs, definition, has_word, ident, is_word};

/// What [`lift`] did: results typed; calls that took the `Ref` whole,
/// and calls that took its `addr()`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Typed {
    pub results: usize,
    pub held: usize,
    pub words: usize,
}

/// A register local's name: `r0`-`r15`.
fn register(n: &str) -> bool {
    n.strip_prefix('r')
        .and_then(|d| d.parse::<u32>().ok())
        .is_some_and(|d| d < 16 && n.len() <= 3)
}

/// A constant the lift prints: `0x1fu32`, `0u32`, `7`.
fn constant(e: &str) -> bool {
    let d = e.strip_suffix("u32").unwrap_or(e);
    match d.strip_prefix("0x") {
        Some(h) => !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()),
        None => !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()),
    }
}

/// One `return` line's value: `Some(Ok(name))` for `name.addr()`,
/// `Some(Err(c))` for a constant, `None` for anything else.
fn returned(l: &str, result: bool) -> Option<Result<&str, &str>> {
    let v = l.trim().strip_prefix("return ")?.strip_suffix(';')?;
    let v = match result {
        true => v.strip_prefix("Ok(")?.strip_suffix(')')?,
        false => v,
    };
    if let Some(n) = v.strip_suffix(".addr()") {
        return (ident(n) && !register(n)).then_some(Ok(n));
    }
    constant(v).then_some(Err(v))
}

/// The `return` lines in `t` giving a named `Ref`'s word, `return
/// p.addr();` or `return Ok(p.addr());`, `p` not a register local
/// (`returns_addr`, barred): results this pass left `u32`. Over printed
/// text, named or not.
pub fn returns_addr(t: &str) -> u64 {
    t.lines()
        .filter(|l| {
            l.trim().strip_prefix("return ").is_some_and(|v| {
                let v = v.strip_suffix(';').unwrap_or("");
                let v = v
                    .strip_prefix("Ok(")
                    .and_then(|v| v.strip_suffix(')'))
                    .unwrap_or(v);
                v.strip_suffix(".addr()")
                    .is_some_and(|n| ident(n) && !register(n))
            })
        })
        .count() as u64
}

/// A function this pass types: its text, the bytes of `u32` in its
/// signature, its `return` lines' edits, and `T`.
struct Plan {
    text: usize,
    ret: (usize, usize),
    lines: Vec<(usize, usize, String)>,
    ty: String,
    /// It returns `Result<Ref<T>, Exit>`: a call it isn't taken out of
    /// by `?` (an adapter's, passing it back) maps it to the word.
    result: bool,
}

/// A line's indent: its leading spaces.
fn indent(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

/// What a `let` line declares `n` as: `Some(Some(T))` for `n: Ref<T>`,
/// `Some(None)` for anything else (another type, a tuple's part, no
/// type), `None` when the line doesn't declare `n`.
fn let_declares(l: &str, n: &str) -> Option<Option<String>> {
    let rest = l.trim_start().strip_prefix("let ")?;
    let pat = rest.split_once(" = ").map_or(rest, |(p, _)| p);
    if pat.starts_with('(') {
        let (names, _) = pat.split_once(')')?;
        return names
            .trim_start_matches('(')
            .split(',')
            .any(|x| x.trim().trim_start_matches("mut ").trim() == n)
            .then_some(None);
    }
    let pat = pat.strip_prefix("mut ").unwrap_or(pat);
    let (name, ty) = match pat.split_once(':') {
        Some((a, t)) => (a.trim(), Some(t.trim())),
        None => (pat.trim().trim_end_matches(';'), None),
    };
    if name != n {
        return None;
    }
    let (refs, other) = declared_refs(&format!("{n}: {}", ty.unwrap_or("_")), n);
    Some((!other && refs.len() == 1).then(|| refs.into_iter().next().unwrap()))
}

/// The `Ref` type `n` has at line `at` of `lines` (a body indented by
/// its depth, [`super::indent::reindent`]'s): the nearest `let` before it
/// still in scope (a line between at a smaller indent closes or opens its
/// block), else the parameter list's. `None` where that isn't one
/// `Ref<T>`.
fn type_at(params: &str, lines: &[&str], at: usize, n: &str) -> Option<String> {
    let mut scope = indent(lines[at]);
    for l in lines[..at].iter().rev() {
        if l.trim().is_empty() {
            continue;
        }
        let d = indent(l);
        if d <= scope
            && let Some(ty) = let_declares(l, n)
        {
            return ty;
        }
        scope = scope.min(d);
    }
    let (refs, other) = declared_refs(params, n);
    (!other && refs.len() == 1).then(|| refs.into_iter().next().unwrap())
}

/// The function `f_<k>` in `t` if its result is typed (see the module's
/// doc); else why not, where it has a `return` of a word from a `Ref`
/// (`GBAA_REF_RESULTS_WHY=1` prints it).
fn plan(t: &str, k: u32, text: usize) -> Result<Plan, &'static str> {
    let (list, body) = definition(t, k).ok_or("no definition")?;
    let eol = list.1 + t[list.1..].find('\n').ok_or("no definition")?;
    let head = &t[list.1..eol];
    let (result, word) = if head.ends_with(") -> u32 {") {
        (false, "u32 {")
    } else if head.ends_with(") -> Result<u32, Exit> {") {
        (true, "u32, Exit> {")
    } else {
        return Err("not u32");
    };
    let ret = (eol - word.len(), eol - word.len() + 3);
    // The body's lines as printed (their offsets in `t`), and as indented
    // by depth for reading: the printer's pieces carry fixed indents
    // until `reindent` runs, after this pass, and keeps every line.
    let fixed = indent_body(&t[body.0..body.1]);
    let mut lines: Vec<(usize, &str)> = Vec::new();
    let mut at = body.0;
    for l in t[body.0..body.1].split_inclusive('\n') {
        lines.push((at, l));
        at += l.len();
    }
    let depth: Vec<&str> = fixed.split_inclusive('\n').collect();
    if depth.len() != lines.len() {
        return Err("lines changed by reindent");
    }
    // No tail expression: the last line returns, can't be reached, or
    // closes a labelled loop at the body's level.
    let last = depth
        .iter()
        .rev()
        .map(|l| l.trim_end())
        .find(|l| !l.trim().is_empty())
        .ok_or("empty")?;
    let top = |l: &&str| l.starts_with("    ") && !l.starts_with("     ");
    let ends = last.trim_start().starts_with("return ")
        || last == "    unreachable!()"
        || (last == "    }"
            && depth
                .iter()
                .map(|l| l.trim_end())
                .rfind(|l| top(l) && l != &"    }" && !l.starts_with("    //"))
                .is_some_and(|l| {
                    l == "    loop {" || (l.starts_with("    '") && l.ends_with(": loop {"))
                }));
    if !ends {
        return Err("a tail expression");
    }
    let params = &t[list.0..list.1];
    let mut ty: Option<String> = None;
    let mut edits = Vec::new();
    let mut held = 0;
    for (i, &(at, l)) in lines.iter().enumerate() {
        if has_word(l, "return") {
            let v = returned(l, result).ok_or("another return")?;
            let line = match v {
                Ok(n) => {
                    let r = type_at(params, &depth, i, n).ok_or("not one Ref<T>")?;
                    if ty.as_ref().is_some_and(|t| *t != r) {
                        return Err("two types");
                    }
                    ty = Some(r);
                    held += 1;
                    l.replacen(&format!("{n}.addr()"), n, 1)
                }
                Err(c) => l.replacen(c, &format!("Ref::new({c})"), 1),
            };
            edits.push((at, at + l.len(), line));
        }
    }
    if held == 0 {
        return Err("no Ref returned");
    }
    Ok(Plan {
        text,
        ret,
        lines: edits,
        ty: ty.ok_or("no Ref returned")?,
        result,
    })
}

/// A function body indented by depth as it will print: one level in.
fn indent_body(b: &str) -> String {
    let wrapped = format!("{{\n{b}}}\n");
    let r = super::indent::reindent(&wrapped);
    let inner = r.strip_prefix("{\n").unwrap_or(&r);
    inner.strip_suffix("}\n").unwrap_or(inner).to_string()
}

/// Every function of `out` whose returns all give a `Ref<T>` it holds
/// made to return `Ref<T>`, and its calls taking it. Not those of `skip`
/// (stand-ins, checked functions, a cut's callees).
pub fn lift(out: &mut [(u32, String)], skip: &BTreeSet<u32>) -> Typed {
    let why_on = std::env::var_os("GBAA_REF_RESULTS_WHY").is_some_and(|v| !v.is_empty());
    let mut plans: BTreeMap<u32, Plan> = BTreeMap::new();
    for (ti, (k, t)) in out.iter().enumerate() {
        if skip.contains(k) {
            continue;
        }
        match plan(t, *k, ti) {
            Ok(p) => {
                plans.insert(*k, p);
            }
            Err(why) if why_on && why != "no definition" && returns_addr(t) > 0 => {
                eprintln!("ref_results: f_{k:08x}: keeps u32: {why}");
            }
            Err(_) => {}
        }
    }
    if plans.is_empty() {
        return Typed::default();
    }
    // A function named anywhere but by a call or its definition keeps
    // its `u32`.
    for (_, t) in out.iter() {
        let b = t.as_bytes();
        plans.retain(|k, _| {
            let f = format!("f_{k:08x}");
            !t.match_indices(&f).any(|(i, _)| {
                (i == 0 || !is_word(b[i - 1]))
                    && b.get(i + f.len()).is_none_or(|&c| c != b'(' && !is_word(c))
            })
        });
    }
    let mut edits: BTreeMap<usize, Vec<(usize, usize, String)>> = BTreeMap::new();
    let mut typed = Typed::default();
    for p in plans.values() {
        typed.results += 1;
        let e = edits.entry(p.text).or_default();
        e.push((p.ret.0, p.ret.1, format!("Ref<{}>", p.ty)));
        e.extend(p.lines.iter().cloned());
    }
    for (ti, (_, t)) in out.iter().enumerate() {
        for (j, letter, k, close) in super::lifted_calls(t) {
            let Some(p) = plans.get(&k) else { continue };
            if letter != b'f' {
                continue;
            }
            // The call's end, past a `?`.
            let end = close + 1 + usize::from(t[close + 1..].starts_with('?'));
            let line_start = t[..j].rfind('\n').map_or(0, |i| i + 1);
            let before = &t[line_start..j];
            let after = &t[end..];
            let e = edits.entry(ti).or_default();
            let bind = format!(": Ref<{}> = Ref::new(", p.ty);
            if before.trim_start().starts_with("let ")
                && before.ends_with(&bind)
                && after.starts_with(");")
            {
                typed.held += 1;
                e.push((j - "Ref::new(".len(), j, String::new()));
                e.push((end, end + 1, String::new()));
            } else if (before.trim().is_empty() || before.ends_with("; ") || before.ends_with("{ "))
                && after.starts_with(';')
            {
                // Its own statement: the result goes unused.
            } else if p.result && !t[close + 1..].starts_with('?') {
                typed.words += 1;
                e.push((end, end, ".map(Ref::addr)".into()));
            } else {
                typed.words += 1;
                e.push((end, end, ".addr()".into()));
            }
        }
    }
    for (ti, mut es) in edits {
        // From the end; an insertion at a replacement's end after it.
        es.sort_by_key(|e| std::cmp::Reverse((e.0, e.1)));
        let t = &mut out[ti].1;
        for (s, e, put) in es {
            t.replace_range(s..e, &put);
        }
    }
    typed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(texts: &[(u32, &str)]) -> (Vec<String>, Typed) {
        let mut out: Vec<(u32, String)> = texts.iter().map(|(k, t)| (*k, t.to_string())).collect();
        let n = lift(&mut out, &BTreeSet::new());
        (out.into_iter().map(|o| o.1).collect(), n)
    }

    const COPY: &str = "pub fn x_00000010(g: &mut Game, s: Regs) -> u32 { f_00000010(g, s.r[13], Ref::new(s.r[0])) }\npub fn f_00000010(g: &mut Game, _: u32, dst: Ref<u8>) -> u32 {\n    if g.get(dst) == 0 {\n        return 0x0u32;\n    }\n    return dst.addr();\n}\n";

    #[test]
    fn types_a_result_and_its_calls() {
        let caller = "pub fn f_00000020(g: &mut Game, r13: u32) -> () {\n    let mut r0 = 0u32;\n    let d: Ref<u8> = Ref::new(f_00000010(g, r13, Ref::new(4)));\n    r0 = f_00000010(g, r13, d);\n    f_00000010(g, r13, d);\n    let e: Ref<u16> = Ref::new(f_00000010(g, r13, d));\n    return ();\n}\n";
        let (o, n) = run(&[(0x10, COPY), (0x20, caller)]);
        assert_eq!(
            n,
            Typed {
                results: 1,
                held: 1,
                words: 3
            }
        );
        assert_eq!(
            o[0],
            "pub fn x_00000010(g: &mut Game, s: Regs) -> u32 { f_00000010(g, s.r[13], Ref::new(s.r[0])).addr() }\npub fn f_00000010(g: &mut Game, _: u32, dst: Ref<u8>) -> Ref<u8> {\n    if g.get(dst) == 0 {\n        return Ref::new(0x0u32);\n    }\n    return dst;\n}\n"
        );
        assert_eq!(
            o[1],
            "pub fn f_00000020(g: &mut Game, r13: u32) -> () {\n    let mut r0 = 0u32;\n    let d: Ref<u8> = f_00000010(g, r13, Ref::new(4));\n    r0 = f_00000010(g, r13, d).addr();\n    f_00000010(g, r13, d);\n    let e: Ref<u16> = Ref::new(f_00000010(g, r13, d).addr());\n    return ();\n}\n"
        );
    }

    #[test]
    fn a_result_in_ok_and_a_question_mark() {
        let callee = "pub fn f_00000010(g: &mut Game, _: u32) -> Result<u32, Exit> {\n    let mut data: Ref<t::Obj> = Ref::new(0x0u32);\n    'l1: loop {\n        if g.get(data.x()) == 0 {\n            return Ok(data.addr());\n        }\n        data = Ref::new(data.addr().wrapping_add(4));\n    }\n}\n";
        let caller = "pub fn f_00000020(g: &mut Game) -> Result<u32, Exit> {\n    let v: u32 = f_00000010(g, 0)?;\n    return Ok(v);\n}\n";
        let (o, n) = run(&[(0x10, callee), (0x20, caller)]);
        assert_eq!(n.results, 1);
        assert!(o[0].contains(") -> Result<Ref<t::Obj>, Exit> {\n"));
        assert!(o[0].contains("return Ok(data);"));
        assert!(o[1].contains("f_00000010(g, 0)?.addr();"));
    }

    #[test]
    fn a_result_passed_back_whole_maps_to_the_word() {
        // An adapter giving the callee's `Result` back as it is (the
        // Amazing Mirror's x_08019f29): no `?` to take the `Ref` out of.
        let callee = "pub fn f_00000010(g: &mut Game, _: u32) -> Result<u32, Exit> {\n    let mut data: Ref<t::Obj> = Ref::new(0x0u32);\n    'l1: loop {\n        if g.get(data.x()) == 0 {\n            return Ok(data.addr());\n        }\n        data = Ref::new(data.addr().wrapping_add(4));\n    }\n}\n";
        let adapter = "pub fn x_00000011(g: &mut Game, s: Regs) -> Result<u32, Exit> { f_00000010(g, s.r[13]) }\n";
        let (o, n) = run(&[(0x10, callee), (0x11, adapter)]);
        assert_eq!(n.results, 1);
        assert!(
            o[1].contains("f_00000010(g, s.r[13]).map(Ref::addr) }"),
            "{}",
            o[1]
        );
    }

    #[test]
    fn the_declaration_in_scope_types_a_shadowed_name() {
        // A `let` in a closed block and a parameter of another type are
        // shadowed by the `let` the return sees (string_util's
        // `dest_copy`, union_room's `data`).
        let callee = "pub fn f_00000010(g: &mut Game, _: u32, data: Ref<t::A>, dest: u32) -> u32 {\n    let mut data: Ref<t::B> = Ref::new(data.addr());\n    'l1: loop {\n        if dest == 0 {\n            let dest_copy: u32 = dest;\n            break 'l1;\n        }\n        if dest == 1 {\n            return data.addr();\n        }\n        let dest_copy: Ref<t::B> = Ref::new(dest);\n        return dest_copy.addr();\n    }\n    // c:1\n    let dest_copy: Ref<t::B> = Ref::new(dest);\n    return dest_copy.addr();\n}\n";
        let (o, n) = run(&[(0x10, callee)]);
        assert_eq!(n.results, 1, "{}", o[0]);
        assert!(o[0].contains(") -> Ref<t::B> {\n"));
        assert_eq!(returns_addr(&o[0]), 0);
        // The `u32` one in scope keeps the word.
        let word = "pub fn f_00000020(g: &mut Game, _: u32, dest: u32) -> u32 {\n    let dest_copy: Ref<u8> = Ref::new(dest);\n    if dest == 0 {\n        let dest_copy: u32 = dest;\n        return dest_copy;\n    }\n    let (dest_copy, x) = (0u32, 1u32);\n    return dest_copy.addr();\n}\n";
        let (o, n) = run(&[(0x20, word)]);
        assert_eq!(n, Typed::default());
        assert_eq!(o[0], word);
        assert_eq!(returns_addr(word), 1);
    }

    #[test]
    fn scopes_by_depth_not_the_printed_indent() {
        // The printer's pieces carry fixed indents (statements 16, a
        // loop's opener 4) until reindent: the `Ref` declared in a closed
        // `if` doesn't reach the return; the one after it does.
        let flat = "pub fn f_00000010(g: &mut Game, _: u32, dst: u32) -> u32 {\n                let x: u32 = 0;\n    'l2: loop {\n                if dst == 0 {\n                let dst_copy: u32 = dst;\n                continue 'l2;\n                }\n                let dst_copy: Ref<u8> = Ref::new(dst);\n                return dst_copy.addr();\n    }\n}\n";
        let (o, n) = run(&[(0x10, flat)]);
        assert_eq!(n.results, 1, "{}", o[0]);
        assert!(o[0].contains("                return dst_copy;\n"));
        let closed = "pub fn f_00000020(g: &mut Game, _: u32, dst: u32) -> u32 {\n    'l2: loop {\n                if dst == 0 {\n                let dst_copy: Ref<u8> = Ref::new(dst);\n                continue 'l2;\n                }\n                let dst_copy: u32 = dst;\n                return dst_copy.addr();\n    }\n}\n";
        let (o, n) = run(&[(0x20, closed)]);
        assert_eq!(n, Typed::default());
        assert_eq!(o[0], closed);
    }

    #[test]
    fn returns_addr_counts_named_words() {
        let t = "    return r0.addr();\n    return Ok(dst.addr());\n    return dst.addr();\n    return (r0, card.addr());\n    return dst;\n";
        assert_eq!(returns_addr(t), 2);
    }

    #[test]
    fn a_register_another_value_or_a_tail_keeps_u32() {
        let reg = "pub fn f_00000010(g: &mut Game, _: u32, mut r0: Ref<t::List>) -> u32 {\n    return r0.addr();\n}\n";
        let two = "pub fn f_00000020(g: &mut Game, _: u32, a: Ref<u8>, b: u32) -> u32 {\n    if b == 0 {\n        return b;\n    }\n    return a.addr();\n}\n";
        let tail = "pub fn f_00000030(g: &mut Game, _: u32, a: Ref<u8>, b: u32) -> u32 {\n    if b == 0 {\n        return a.addr();\n    }\n    b\n}\n";
        let mixed = "pub fn f_00000040(g: &mut Game, _: u32, a: Ref<u8>, b: Ref<u16>) -> u32 {\n    if g.get(b) == 0 {\n        return b.addr();\n    }\n    return a.addr();\n}\n";
        let named = "pub fn f_00000050(g: &mut Game, _: u32, a: Ref<u8>) -> u32 {\n    return a.addr();\n}\npub static T: [Fn; 1] = [f_00000050];\n";
        let texts = [
            (0x10, reg),
            (0x20, two),
            (0x30, tail),
            (0x40, mixed),
            (0x50, named),
        ];
        let (o, n) = run(&texts);
        assert_eq!(n, Typed::default());
        for (a, (_, b)) in o.iter().zip(texts) {
            assert_eq!(a, b);
        }
    }
}
