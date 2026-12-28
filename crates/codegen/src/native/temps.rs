//! Last-use folding after naming, typing and structuring. IR exits can
//! duplicate an operand, but here we know how many reads actually survived.
//! Only cross a statement boundary into the next eager expression. Even a
//! load is safe at its very start, before any other argument borrows Game.

use super::syntax::{Expr, Tree, scope, uses};
use super::unread::Frozen;

impl Expr {
    /// An expression that can be delayed past argument evaluation. Keep
    /// unknown calls, memory accesses and potentially trapping operations
    /// in evaluation order.
    fn movable(self, t: &Tree) -> bool {
        (self.first..self.past).all(|i| {
            if matches!(
                t.word(i),
                Some("g" | "if" | "match" | "loop" | "return" | "unsafe")
            ) || b"?{[/%|".iter().any(|&c| t.punct(i, c))
            {
                return false;
            }
            if t.punct(i + 1, b'(')
                && let Some(method) = t.word(i)
            {
                return matches!(
                    method,
                    "wrapping_add"
                        | "wrapping_sub"
                        | "wrapping_mul"
                        | "wrapping_shl"
                        | "wrapping_shr"
                        | "rotate_right"
                        | "rotate_left"
                        | "as_u32"
                );
            }
            true
        })
    }
}

type Fold = ((usize, usize), (usize, usize), String);

fn candidate(t: &Tree, l: &super::syntax::Let, after: usize) -> Option<Fold> {
    let name = t.word(l.name)?;
    if l.mutable
        || !super::value_names::value_word(name)
        || !matches!(l.ty.as_deref(), Some("bool" | "u32" | "i32"))
        || !t.starts_stmt(l.at)
    {
        return None;
    }
    let line = t.alone(l.at, l.end)?;
    if line.0 < after {
        return None;
    }
    let next = l.end + 1;
    let next_line = t.text.get(line.1..)?.lines().next()?;
    if !next_line.contains(name) {
        return None;
    }
    let stmt = t.statement(next)?;
    let expr = stmt.value();
    // A complex place assignment (e.g. a field or index) is opaque.
    // For an expression statement accept only direct calls.
    if matches!(stmt, super::syntax::Stmt::Eval(_))
        && !(t.word(next).is_some()
            && (t.punct(next + 1, b'(') || (t.punct(next + 1, b'.') && t.punct(next + 3, b'('))))
    {
        return None;
    }
    let [site] = *uses(t, l, scope(t, l)?)?.as_slice() else {
        return None;
    };
    if !(expr.first..expr.past).contains(&site) || t.block[l.at] != t.block[site] || t.written(site)
    {
        return None;
    }
    let pos = t.span(site);
    let (start, end) = l.initializer().bytes(t);
    let rhs = t.text[start..end].trim();
    let prefix = &t.text[line.1..pos.0];
    if prefix.contains('\n')
        || rhs.contains('\n')
        || rhs.len() > 100
        || (next..site).any(|i| {
            matches!(t.word(i), Some("while" | "for" | "loop" | "Some"))
                || t.punct(i, b'|')
                || t.punct(i, b'{')
                || t.punct(i, b'&')
                || (t.punct(i, b'=') && t.punct(i + 1, b'>'))
        })
        || prefix.contains("/*")
        || prefix.contains("//")
    {
        return None;
    }
    // A plain condition is evaluated once, even when its arms loop.
    let condition = matches!(stmt, super::syntax::Stmt::Branch(_)) && site + 1 == expr.past;
    let negated = condition && site == expr.first + 1 && t.punct(expr.first, b'!');
    let first = site == expr.first || negated;
    if !first
        && (!l.initializer().movable(t)
            || (expr.first..site).any(|i| {
                t.punct(i, b')') || t.punct(i, b'?') || t.punct(i, b';') || t.word(i) == Some("let")
            }))
    {
        return None;
    }
    if !first
        && !matches!(
            stmt,
            super::syntax::Stmt::Let(_)
                | super::syntax::Stmt::Assign { .. }
                | super::syntax::Stmt::Eval(_)
        )
    {
        return None;
    }
    // Without the declaration a literal or an inferred constructor
    // could acquire a different type.
    if rhs.starts_with(|c: char| c.is_ascii_digit())
        || rhs.starts_with("Ref::new")
        || rhs.is_empty()
    {
        return None;
    }
    // Negate a single comparison directly. Only integer comparisons
    // occur in the lift. Leave compound predicates parenthesized.
    if negated && !rhs.contains(['&', '|', '{']) {
        for (op, inverse) in [
            (" == ", " != "),
            (" != ", " == "),
            (" < ", " >= "),
            (" >= ", " < "),
            (" > ", " <= "),
            (" <= ", " > "),
        ] {
            if let Some((a, b)) = rhs.split_once(op)
                && !a.contains(['<', '>', '='])
                && !b.contains(['<', '>', '='])
                && a.matches('(').count() == a.matches(')').count()
            {
                return Some((
                    line,
                    (t.span(expr.first).0, pos.1),
                    format!("{a}{inverse}{b}"),
                ));
            }
        }
    }
    let whole = site == expr.first && site + 1 == expr.past;
    let argument = site > 0
        && (t.punct(site - 1, b'(') || t.punct(site - 1, b','))
        && (t.punct(site + 1, b')') || t.punct(site + 1, b','));
    let replacement = if (whole || argument) && !rhs.starts_with('{') {
        rhs.to_string()
    } else {
        format!("({rhs})")
    };
    Some((line, pos, replacement))
}

pub(super) fn apply(text: &str, keep: Option<Frozen>) -> Option<(String, Option<usize>)> {
    let t = Tree::new(text)?;
    let after = keep.map_or(0, |k| k.end);
    let mut out = String::new();
    let mut at = 0;
    for l in t.declarations() {
        if t.span(l.at).0 < at {
            continue;
        }
        if let Some(((a, b), (s, e), rhs)) = candidate(&t, &l, after) {
            out.push_str(&text[at..a]);
            out.push_str(&text[b..s]);
            out.push_str(&rhs);
            at = e;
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

    fn run(body: &str) -> String {
        let f = format!("fn f() {{\n{body}\n}}");
        apply(&f, None).map_or(f, |x| x.0)
    }

    #[test]
    fn branch_consumes_the_comparison_once() {
        assert_eq!(
            run("let v2: bool = a == b;\nif !v2 { h(); }"),
            run("if a != b { h(); }")
        );
        assert!(run("let v2: bool = a == b;\nif !v2 { h(v2); }").contains("let v2"));
    }

    #[test]
    fn delay_only_into_an_eager_use() {
        for next in [
            "g.set(p, v2);",
            "h(g, v2);",
            "if c { h(v2); }",
            "h(|| v2);",
            "while v2 != 0 {}",
            "let n = x && v2 > 1;",
        ] {
            assert!(
                run(&format!("let v2: u32 = g.get(p);\n{next}")).contains("let v2"),
                "{next}"
            );
        }
        assert!(
            run("let v2: u32 = g.get(p);\nlet n: u32 = v2.wrapping_add(1);")
                .contains("(g.get(p)).wrapping_add")
        );
        assert!(
            run("let v2: u32 = x.wrapping_add(1);\nh(g, v2);").contains("h(g, x.wrapping_add(1))")
        );
    }
}
