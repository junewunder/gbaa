//! A value chosen in each arm of an `if` or a `match` printed as that
//! statement's value (unit `readable/lift-arm-let-values`).
//! Where every arm ends by writing one variable,
//!
//! ```text
//! if c {
//!     …
//!     r3 = 0x1ac;
//! } else {
//!     …
//!     r3 = v4 | 1;
//! }
//! ```
//!
//! prints as `r3 = if c { … 0x1ac } else { … v4 | 1 };`, as the pilot's
//! rewrites (`let top = if … { … } else { … }`) and C's `x = c ? a : b`
//! read. A write just before the statement of a value it can move (a
//! constant, or names nothing in the statement writes: no memory, no
//! call) counts as the arms' that don't write it: `r3 = 0x14c; if c {
//! r3 = 0x1ac; }` prints as `r3 = if c { 0x1ac } else { 0x14c };`. An arm
//! that writes it last and reads it before starts with that write.
//!
//! Exact: the write was each arm's last statement, so its value is
//! computed where it was and the variable written as the arm ends, as
//! before; an arm leaving early (a `break`, `?`) skips the write either
//! way. Not taken: an arm that binds the name (its write was to its own
//! `let`), an `if` with no `else` and no write before it, an arm that
//! leaves by `return` or a jump, an `if` whose condition reads the name
//! a write before it would move past. Those an arm shape matched but a
//! check refused are [`Count::left`] (metric `arm_values_left`).
//!
//! On a function's printed text, after every other pass of
//! [`super::FnPrinter`] (which match `x = v;` lines) but
//! [`super::collapse`] (which binds a write it makes), before
//! [`super::indent::reindent`]; like [`super::joins`] it reads braces,
//! not indents.

use super::joins::{binds, delta, is_comment, is_pc, names};

/// The statements printed as their arms' value, and those left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Count {
    /// `if`s and `match`es printed as a value (metric `arm_values`).
    pub done: u64,
    /// Ones whose arms each end writing one name (or a write before
    /// stands for an arm) that a check left as they were
    /// (`arm_values_left`).
    pub left: u64,
}

/// `text` (a function's printed code) with each `if` and `match` whose
/// arms all end writing one name printed as the write of its value.
pub fn apply(text: &str, n: &mut Count) -> String {
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let Some(out) = block(&lines, n) else {
        return text.to_string();
    };
    let mut s = out.join("\n");
    if text.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// A line with its line comment cut off.
fn code(l: &str) -> &str {
    let b = l.as_bytes();
    let mut in_str = false;
    let mut esc = false;
    for i in 0..b.len() {
        let c = b[i];
        if in_str {
            if esc {
                esc = false;
            } else if c == b'\\' {
                esc = true;
            } else if c == b'"' {
                in_str = false;
            }
        } else if c == b'"' {
            in_str = true;
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            return &l[..i];
        }
    }
    l
}

fn quiet(l: &str) -> bool {
    let t = l.trim();
    t.is_empty() || is_comment(t)
}

/// `lines` split into top-level statements, as line ranges; None if the
/// braces don't balance.
fn stmts(lines: &[String]) -> Option<Vec<(usize, usize)>> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, l) in lines.iter().enumerate() {
        depth += delta(l);
        if depth < 0 {
            return None;
        }
        if depth == 0 {
            out.push((start, i + 1));
            start = i + 1;
        }
    }
    (depth == 0).then_some(out)
}

/// A statement's lines: each segment between its opener, its `} else {`
/// style lines at its own level and its closer printed again
/// ([`block`]), then the statements of this level tried as values.
fn block(lines: &[String], n: &mut Count) -> Option<Vec<String>> {
    let st = stmts(lines)?;
    let mut out: Vec<Vec<String>> = Vec::with_capacity(st.len());
    for &(a, b) in &st {
        let here = &lines[a..b];
        out.push(if here.len() < 2 {
            here.to_vec()
        } else {
            inner(here, n)
        });
    }
    let mut i = 0;
    while i < out.len() {
        if out[i].len() >= 3 {
            // The write before: the last statement before this one past
            // its comments, on one line.
            let pre = (0..i).rev().find(|&j| !out[j].iter().all(|l| quiet(l)));
            let pre_line = pre
                .filter(|&j| out[j].len() == 1)
                .map(|j| out[j][0].clone());
            match value(&out[i], pre_line.as_deref()) {
                Shape::Not => {}
                Shape::Left => n.left += 1,
                Shape::Done(v, used) => {
                    n.done += 1;
                    out[i] = v;
                    if used && let Some(j) = pre {
                        out[j].clear();
                    }
                }
            }
        }
        i += 1;
    }
    Some(out.into_iter().flatten().collect())
}

/// A multi-line statement with each of its segments printed again.
fn inner(here: &[String], n: &mut Count) -> Vec<String> {
    let mut out = vec![here[0].clone()];
    let last = here.len() - 1;
    let mut depth = delta(&here[0]);
    let mut seg = 1;
    for i in 1..last {
        let t = here[i].trim();
        if depth == 1 && t.starts_with('}') && t.ends_with('{') && delta(&here[i]) == 0 {
            out.extend(block(&here[seg..i], n).unwrap_or_else(|| here[seg..i].to_vec()));
            out.push(here[i].clone());
            seg = i + 1;
        }
        depth += delta(&here[i]);
    }
    if depth == 1 {
        out.extend(block(&here[seg..last], n).unwrap_or_else(|| here[seg..last].to_vec()));
    } else {
        out.extend(here[seg..last].iter().cloned());
    }
    out.push(here[last].clone());
    out
}

enum Shape {
    /// Not arms that each end writing one name.
    Not,
    /// They do, but a check left it.
    Left,
    /// Printed as the value: its lines, and whether the write before it
    /// went into it.
    Done(Vec<String>, bool),
}

/// `x = v;` on one line: the name and the value.
fn write(l: &str) -> Option<(&str, &str)> {
    let t = code(l).trim();
    let (x, v) = t.split_once(" = ")?;
    let v = v.strip_suffix(';')?.trim();
    let ident = !x.is_empty()
        && x.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !x.as_bytes()[0].is_ascii_digit()
        && x != "_";
    // One statement: no `;` but inside braces (a one-line `if`'s value).
    let mut d = 0i32;
    let mut one = true;
    for c in v.bytes() {
        match c {
            b'{' | b'(' | b'[' => d += 1,
            b'}' | b')' | b']' => d -= 1,
            b';' if d == 0 => one = false,
            _ => {}
        }
        one &= d >= 0;
    }
    let plain = !v.is_empty() && one && d == 0 && !v.contains('"') && !v.starts_with('=');
    (ident && plain).then_some((x, v))
}

/// What an arm's code (its lines between its braces) does with `x`.
#[derive(Clone, Copy, PartialEq)]
enum Arm {
    /// Ends writing it, at line `at`; `before` whether it reads or
    /// writes it before that.
    Ends { at: usize, before: bool },
    /// Doesn't name it.
    Quiet,
    /// Names it but doesn't end writing it.
    Other,
}

fn mentions(l: &str, x: &str) -> usize {
    names(code(l)).iter().filter(|n| **n == x).count()
}

/// The name an arm's last statement writes, and its line.
fn last_write(body: &[String]) -> Option<(usize, &str)> {
    let k = body.iter().rposition(|l| !quiet(l))?;
    if is_pc(body[k].trim()) || delta(&body[k]) != 0 {
        return None;
    }
    if body[..k].iter().map(|l| delta(l)).sum::<i32>() != 0 {
        return None;
    }
    // Not the end of a statement begun on an earlier line.
    if let Some(p) = body[..k].iter().rposition(|l| !quiet(l)) {
        let t = code(&body[p]).trim_end();
        if !(t.ends_with(';') || t.ends_with('{') || t.ends_with('}')) {
            return None;
        }
    }
    write(&body[k]).map(|(x, _)| (k, x))
}

fn arm(body: &[String], x: &str) -> Arm {
    if let Some((at, w)) = last_write(body)
        && w == x
    {
        let before = body[..at].iter().map(|l| mentions(l, x)).sum::<usize>() > 0
            || mentions(write(&body[at]).unwrap().1, x) > 0;
        return Arm::Ends { at, before };
    }
    if body.iter().any(|l| mentions(l, x) > 0) {
        Arm::Other
    } else {
        Arm::Quiet
    }
}

/// `v` without parentheses round the whole of it.
fn bare(v: &str) -> &str {
    let Some(inner) = v.strip_prefix('(').and_then(|r| r.strip_suffix(')')) else {
        return v;
    };
    let mut d = 0i32;
    for c in inner.bytes() {
        match c {
            b'(' => d += 1,
            b')' => {
                d -= 1;
                if d < 0 {
                    return v;
                }
            }
            _ => {}
        }
    }
    if d == 0 { inner } else { v }
}

/// Whether the value `e` of a write can move past the code `stmt` into
/// its arms: it reads no memory and calls nothing (but wrapping
/// arithmetic), and nothing in `stmt` writes a name it reads.
fn movable(e: &str, x: &str, stmt: &str) -> bool {
    if e.contains(['?', '!', '"', '[']) {
        return false;
    }
    // Every `(` opens a group or a wrapping sum.
    let b = e.as_bytes();
    for (i, _) in e.match_indices('(') {
        if i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_') {
            let head = &e[..i];
            if ![".wrapping_add", ".wrapping_sub", ".wrapping_mul"]
                .iter()
                .any(|m| head.ends_with(m))
            {
                return false;
            }
        }
    }
    let ns = names(code(e));
    if ns.iter().any(|n| *n == "g" || *n == x) {
        return false;
    }
    ns.iter().all(|n| !writes(stmt, n))
}

/// Whether `text` writes `name`: an assignment to it or a binding.
fn writes(text: &str, name: &str) -> bool {
    if binds(text, name) {
        return true;
    }
    text.lines().any(|l| {
        let c = code(l);
        c.match_indices(name).any(|(i, _)| {
            let b = c.as_bytes();
            let start = i == 0
                || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_' || b[i - 1] == b'.');
            let rest = c[i + name.len()..].trim_start();
            let end = !c[i + name.len()..]
                .bytes()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == b'_');
            let assign = (rest.starts_with('=') && !rest.starts_with("=="))
                || ["+=", "-=", "*=", "/=", "|=", "&=", "^=", "<<=", ">>=", "%="]
                    .iter()
                    .any(|o| rest.starts_with(o));
            start && end && assign
        })
    })
}

/// One arm of the statement: its code's lines, and how to print it
/// back with its value.
struct Part {
    /// Lines before the code (an `if`'s opener, a `} else {`, a match
    /// arm's `PAT => {`), and after (a match arm's `}`).
    open: String,
    body: Vec<String>,
    close: Option<String>,
    /// A one-line match arm `PAT => { … }`: its `PAT => `.
    one_line: Option<String>,
    /// `PAT => unreachable!(),`
    diverges: bool,
}

/// The statement's arms, the lines naming what its arms hang on (the
/// conditions, the scrutinee), and whether it is an `if` with no final
/// `else`.
fn parts(s: &[String]) -> Option<(Vec<Part>, Vec<String>, bool)> {
    let head = s[0].trim();
    let last = s.len() - 1;
    if s[last].trim() != "}" || delta(&s[0]) != 1 || !head.ends_with('{') {
        return None;
    }
    if head.starts_with("if ") {
        let mut parts = Vec::new();
        let mut conds = vec![s[0].clone()];
        let mut open = s[0].clone();
        let mut seg = 1;
        let mut depth = 1;
        let mut has_else = false;
        for i in 1..last {
            let t = s[i].trim();
            if depth == 1 && t.starts_with('}') {
                if has_else {
                    return None;
                }
                if t == "} else {" {
                    has_else = true;
                } else if t.starts_with("} else if ") && t.ends_with('{') {
                    conds.push(s[i].clone());
                } else {
                    return None;
                }
                parts.push(Part {
                    open: std::mem::replace(&mut open, s[i].clone()),
                    body: s[seg..i].to_vec(),
                    close: None,
                    one_line: None,
                    diverges: false,
                });
                seg = i + 1;
            }
            depth += delta(&s[i]);
        }
        parts.push(Part {
            open,
            body: s[seg..last].to_vec(),
            close: None,
            one_line: None,
            diverges: false,
        });
        return Some((parts, conds, !has_else));
    }
    if !head.starts_with("match ") {
        return None;
    }
    let arms = &s[1..last];
    let mut parts = Vec::new();
    let mut lead: Vec<String> = Vec::new();
    for (a, b) in stmts(arms)? {
        let here = &arms[a..b];
        if here.iter().all(|l| quiet(l)) {
            lead.extend(here.iter().cloned());
            continue;
        }
        let mut open_lines = std::mem::take(&mut lead);
        if here.len() == 1 {
            let t = code(&here[0]).trim_end();
            let (pat, rest) = t.trim_start().split_once("=> ")?;
            if rest == "unreachable!()," || rest == "unreachable!()" {
                open_lines.push(here[0].clone());
                parts.push(Part {
                    open: open_lines.join("\n"),
                    body: Vec::new(),
                    close: None,
                    one_line: None,
                    diverges: true,
                });
                continue;
            }
            let inner = rest.strip_prefix('{')?.strip_suffix('}')?.trim();
            if inner.contains(['{', '}']) {
                return None;
            }
            let ind = &here[0][..here[0].len() - here[0].trim_start().len()];
            parts.push(Part {
                open: open_lines.join("\n"),
                body: if inner.is_empty() {
                    Vec::new()
                } else {
                    vec![inner.to_string()]
                },
                close: None,
                one_line: Some(format!("{ind}{pat}=> ")),
                diverges: false,
            });
            continue;
        }
        let t = here[0].trim_end();
        let c = here[here.len() - 1].trim();
        if !t.ends_with("=> {") || !(c == "}" || c == "},") {
            return None;
        }
        open_lines.push(here[0].clone());
        parts.push(Part {
            open: open_lines.join("\n"),
            body: here[1..here.len() - 1].to_vec(),
            close: Some(here[here.len() - 1].clone()),
            one_line: None,
            diverges: false,
        });
    }
    if !lead.is_empty() {
        return None;
    }
    Some((parts, vec![s[0].clone()], false))
}

/// Statement `s` (already printed again inside) as a write of its arms'
/// value, given the one-line statement `pre` before it.
fn value(s: &[String], pre: Option<&str>) -> Shape {
    let Some((ps, conds, no_else)) = parts(s) else {
        return Shape::Not;
    };
    let live: Vec<&Part> = ps.iter().filter(|p| !p.diverges).collect();
    if live.is_empty() {
        return Shape::Not;
    }
    let Some(x) = live
        .iter()
        .find_map(|p| last_write(&p.body).map(|(_, x)| x.to_string()))
    else {
        return Shape::Not;
    };
    let kinds: Vec<Arm> = ps
        .iter()
        .map(|p| {
            if p.diverges {
                Arm::Quiet
            } else {
                arm(&p.body, &x)
            }
        })
        .collect();
    let all_end = ps
        .iter()
        .zip(&kinds)
        .all(|(p, k)| p.diverges || matches!(k, Arm::Ends { .. }));
    let text = s.join("\n");
    let bound = ps.iter().any(|p| binds(&p.body.join("\n"), &x));
    if all_end && !no_else {
        if bound {
            return Shape::Left;
        }
        return Shape::Done(print(s, &ps, &kinds, &x, None, false), false);
    }
    // The write before stands for the arms that don't write the name.
    let Some(e) = pre
        .and_then(write)
        .filter(|(w, _)| *w == x)
        .map(|(_, e)| e.to_string())
    else {
        return Shape::Not;
    };
    // An arm the write before would stand for that leaves early.
    let leaves = ps
        .iter()
        .zip(&kinds)
        .any(|(p, k)| *k == Arm::Quiet && !p.diverges && super::diverges(&p.body.join("\n")));
    if kinds.contains(&Arm::Other) || leaves {
        return Shape::Not;
    }
    let cond_reads = conds.iter().any(|c| mentions(c, &x) > 0);
    if bound || cond_reads || !movable(&e, &x, &text) {
        return Shape::Left;
    }
    Shape::Done(print(s, &ps, &kinds, &x, Some(&e), no_else), true)
}

fn print(
    s: &[String],
    ps: &[Part],
    kinds: &[Arm],
    x: &str,
    e: Option<&str>,
    add_else: bool,
) -> Vec<String> {
    let ind = |l: &str| l[..l.len() - l.trim_start().len()].to_string();
    // Each arm's code with its value last.
    let bodies: Vec<Vec<String>> = ps
        .iter()
        .zip(kinds)
        .map(|(p, k)| {
            let mut b = p.body.clone();
            match *k {
                Arm::Ends { at, before } => {
                    let (_, v) = write(&b[at]).unwrap();
                    b[at] = format!("{}{}", ind(&b[at]), bare(v));
                    if before && let Some(e) = e {
                        b.insert(0, format!("{x} = {e};"));
                    }
                }
                _ if p.diverges => {}
                _ => b.push(bare(e.unwrap()).to_string()),
            }
            b
        })
        .collect();
    let mut arms: Vec<Part> = ps
        .iter()
        .zip(bodies)
        .map(|(p, body)| Part {
            open: p.open.clone(),
            body,
            close: p.close.clone(),
            one_line: p.one_line.clone(),
            diverges: p.diverges,
        })
        .collect();
    if add_else {
        arms.push(Part {
            open: "} else {".into(),
            body: vec![bare(e.unwrap()).to_string()],
            close: None,
            one_line: None,
            diverges: false,
        });
    }
    let is_if = s[0].trim().starts_with("if ");
    let short = is_if && arms.iter().all(|p| p.body.len() == 1 && !quiet(&p.body[0]));
    let head = format!("{}{x} = {}", ind(&s[0]), s[0].trim_start());
    if short {
        // `x = if c { a } else { b };`
        let mut l = head;
        for (i, p) in arms.iter().enumerate() {
            if i > 0 {
                l.push(' ');
                l.push_str(p.open.trim().trim_start_matches("} "));
            }
            l.push_str(&format!(" {} }}", p.body[0].trim()));
        }
        return vec![format!("{l};")];
    }
    let mut out = Vec::new();
    for (i, p) in arms.into_iter().enumerate() {
        let Part {
            open,
            body: b,
            close,
            one_line,
            diverges,
        } = p;
        if i == 0 && is_if {
            out.push(head.clone());
        } else if let Some(pat) = one_line {
            let lead: Vec<&str> = open.lines().collect();
            out.extend(lead.iter().map(|l| l.to_string()));
            out.push(format!(
                "{pat}{{ {} }}",
                b.iter().map(|l| l.trim()).collect::<Vec<_>>().join(" ")
            ));
            continue;
        } else if diverges {
            out.extend(open.lines().map(str::to_string));
            continue;
        } else {
            out.extend(open.lines().map(str::to_string));
        }
        out.extend(b);
        out.extend(close);
    }
    if !is_if {
        out.insert(0, head);
    }
    out.push(format!("{}}};", ind(&s[s.len() - 1])));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(t: &str) -> (String, Count) {
        let mut n = Count::default();
        (apply(t, &mut n), n)
    }

    #[test]
    fn both_arms_write() {
        let t = "fn f() {\n    if v49 {\n        // a.c:1\n        let v27: u32 = 1;\n        r0 = (v27 | 2);\n    } else {\n        // a.c:2\n        r0 = 0x0u32;\n    }\n    return r0;\n}\n";
        let (s, n) = run(t);
        assert_eq!(
            s,
            "fn f() {\n    r0 = if v49 {\n        // a.c:1\n        let v27: u32 = 1;\n        v27 | 2\n    } else {\n        // a.c:2\n        0x0u32\n    };\n    return r0;\n}\n"
        );
        assert_eq!(n, Count { done: 1, left: 0 });
    }

    #[test]
    fn write_before_is_the_else() {
        let t = "r3 = 0x14c;\nif c {\n    r3 = 0x1ac;\n}\nf(r3);\n";
        let (s, n) = run(t);
        assert_eq!(s, "r3 = if c { 0x1ac } else { 0x14c };\nf(r3);\n");
        assert_eq!(n.done, 1);
        // Every arm writes it: the write before stays for the one that
        // reads it.
        let t = "r3 = 0x14c;\nif c {\n    r3 = 0x1ac;\n} else {\n    r3 = f(r3);\n}\n";
        assert_eq!(
            run(t).0,
            "r3 = 0x14c;\nr3 = if c { 0x1ac } else { f(r3) };\n"
        );
        // An arm reading it starts with the write.
        let t = "r3 = 0x14c;\nif c {\n    f(r3);\n    r3 = 0x1ac;\n}\n";
        assert_eq!(
            run(t).0,
            "r3 = if c {\nr3 = 0x14c;\n    f(r3);\n    0x1ac\n} else {\n0x14c\n};\n"
        );
    }

    #[test]
    fn nested_and_match() {
        let t = "if a {\n    x = 1;\n} else {\n    if b {\n        x = 2;\n    } else {\n        x = 3;\n    }\n}\n";
        let (s, n) = run(t);
        assert_eq!(s, "x = if a { 1 } else { if b { 2 } else { 3 } };\n");
        assert_eq!(n.done, 2);
        let m = "match v {\n    0 => {\n        g.f();\n        r2 = 4;\n    }\n    1 => { r2 = 5; }\n    _ => unreachable!(),\n}\n";
        let (s, n) = run(m);
        assert_eq!(
            s,
            "r2 = match v {\n    0 => {\n        g.f();\n        4\n    }\n    1 => { 5 }\n    _ => unreachable!(),\n};\n"
        );
        assert_eq!(n.done, 1);
    }

    #[test]
    fn left_and_not() {
        // The arm's write is to its own `let`.
        let t = "if c {\n    let mut x = 0;\n    x = 1;\n} else {\n    x = 2;\n}\n";
        assert_eq!(run(t).1, Count { done: 0, left: 1 });
        // The condition reads what the write before would move past.
        let t = "x = 1;\nif x > 0 {\n    x = 2;\n}\n";
        assert_eq!(run(t).1, Count { done: 0, left: 1 });
        // A load doesn't move.
        let t = "x = g.ram.a;\nif c {\n    x = 2;\n}\n";
        assert_eq!(run(t).1, Count { done: 0, left: 1 });
        // No else, nothing before; an arm writing it before its end.
        assert_eq!(run("if c {\n    x = 2;\n}\n").1, Count::default());
        let t = "x = 1;\nif c {\n    x = 2;\n} else {\n    x = 3;\n    f();\n}\n";
        assert_eq!(run(t).1, Count::default());
        // An arm returning.
        let t = "if c {\n    x = 2;\n} else {\n    return;\n}\n";
        assert_eq!(run(t).1, Count::default());
    }
}
