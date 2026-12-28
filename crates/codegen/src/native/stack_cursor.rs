//! Simplify the local stack cursor without changing guest memory.
//! Only immediate, wrapping updates qualify. A return of a Rust result
//! does not export the local cursor. Calls, tail transfers and returns
//! mentioning it still need the exact guest address.

use super::syntax::{Expr, Stmt, Tree};
use super::unread::Frozen;

fn adjustment(t: &Tree, rhs: Expr) -> Option<i32> {
    if t.word(rhs.first) != Some("r13") {
        return None;
    }
    let mut delta = 0u32;
    let mut i = rhs.first + 1;
    while i < rhs.past {
        if !t.punct(i, b'.') || !t.punct(i + 2, b'(') || !t.punct(i + 4, b')') {
            return None;
        }
        let n = t.word(i + 3)?.trim_end_matches("u32").strip_prefix("0x")?;
        let k = u32::from_str_radix(n, 16).ok()?;
        delta = match t.word(i + 1)? {
            "wrapping_add" => delta.wrapping_add(k),
            "wrapping_sub" => delta.wrapping_sub(k),
            _ => return None,
        };
        i += 5;
    }
    (i == rhs.past).then_some(delta as i32)
}

fn dead_at_return(t: &Tree, i: usize) -> bool {
    if t.word(i) != Some("return") || t.word(i + 1) != Some("Ok") || !t.punct(i + 2, b'(') {
        return false;
    }
    let Some(end) = t.close(i + 2) else {
        return false;
    };
    t.punct(end + 1, b';') && !(i..end).any(|k| t.word(k) == Some("r13") || t.punct(k, b'!'))
}

pub(super) fn apply(text: &str, keep: Option<Frozen>) -> Option<(String, Option<usize>)> {
    let t = Tree::new(text)?;
    let after = keep.map_or(0, |k| k.end);
    let mut out = String::new();
    let mut at = 0;
    for i in 0..t.toks.len() {
        if t.span(i).0 < after || !t.starts_stmt(i) {
            continue;
        }
        // Keep the bank at precisely the same sequence point: Rust
        // evaluates the method receiver before either argument. Extending
        // the exclusive borrow across those arguments requires that
        // neither of them uses Game.
        if t.word(i) == Some("bank_sp")
            && text[t.span(i).0..].starts_with("bank_sp(g, r13); g.")
            && matches!(t.word(i + 9), Some("set" | "set_bits"))
            && t.punct(i + 10, b'(')
            && let Some(close) = t.close(i + 10)
            && !(i + 11..close).any(|j| t.word(j) == Some("g") || t.punct(j, b'!'))
        {
            out.push_str(&text[at..t.span(i).0]);
            out.push_str("bank_sp(g, r13).");
            at = t.span(i + 9).0;
            continue;
        }
        if t.word(i) == Some("r13")
            && t.punct(i + 1, b'=')
            && let Some(Stmt::Assign { rhs, .. }) = t.statement(i)
            && t.punct(rhs.past, b';')
            && let Some(delta) = adjustment(&t, rhs)
            && let Some((a, b)) = t.alone(i, rhs.past)
            && a >= at
            && a >= after
        {
            if delta == 0 || dead_at_return(&t, rhs.past + 1) {
                out.push_str(&text[at..a]);
                at = b;
            } else if delta < 0 || rhs.past > rhs.first + 6 {
                let (a, b) = rhs.bytes(&t);
                out.push_str(&text[at..a]);
                let op = if delta < 0 { "sub" } else { "add" };
                out.push_str(&format!("r13.wrapping_{op}({})", delta.unsigned_abs()));
                at = b;
            }
        }
    }
    if at == 0 {
        return None;
    }
    out.push_str(&text[at..]);
    Some((out, keep.map(|k| k.end)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn banking_precedes_the_store_and_keeps_nested_borrows_separate() {
        let f = "fn f() { bank_sp(g, r13); g.set(p, x); bank_sp(g, r13); g.set(q, read(g)); }";
        assert_eq!(
            apply(f, None).unwrap().0,
            "fn f() { bank_sp(g, r13).set(p, x); bank_sp(g, r13); g.set(q, read(g)); }"
        );
    }

    #[test]
    fn a_local_pop_dies_only_at_a_return_that_ignores_it() {
        let f = "fn f() {\n r13 = r13.wrapping_add(0xfffffffcu32).wrapping_add(0xfffffff8u32);\n h(g, r13);\n r13 = r13.wrapping_add(0xc);\n return Ok(x);\n}";
        let (text, _) = apply(f, None).unwrap();
        assert!(text.contains("r13.wrapping_sub(12)"));
        assert!(!text.contains("wrapping_add"));
        let (text, _) = apply(&f.replace("Ok(x)", "Ok(r13)"), None).unwrap();
        assert!(text.contains("wrapping_add(0xc)"));
    }
}
