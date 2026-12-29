//! Flatten the plan's arms once joins and temporary elimination have
//! exposed their final statements. Keep value-producing branches intact.
use super::joins;
use super::syntax::{Stmt, Tree, let_at};

#[derive(Clone, Copy)]
struct Branch {
    at: usize,
    yes: usize,
    no: Option<usize>,
    end: usize,
}

fn branch(t: &Tree, at: usize) -> Option<Branch> {
    if t.word(at) != Some("if") || !t.starts_stmt(at) {
        return None;
    }
    let Stmt::Branch(test) = t.statement(at)? else {
        return None;
    };
    let yes = test.past;
    // Statement tests occupy their own line. Exclude pattern bindings
    // and conditions starting with a block we can't delimit.
    t.alone(at, yes)?;
    if yes == at + 1 || (at + 1..yes).any(|i| t.word(i) == Some("let")) {
        return None;
    }
    let close = t.close(yes)?;
    let no = if t.word(close + 1) == Some("else") {
        if !t.punct(close + 2, b'{') {
            return None;
        }
        t.alone(close, close + 2)?;
        Some(close + 2)
    } else {
        None
    };
    let end = t.close(no.unwrap_or(yes))?;
    t.alone(end, end)?;
    Some(Branch { at, yes, no, end })
}

/// Only short computations feeding the test. Bindings must die there.
/// Preserve their order and keep guest pc markers on their own lines
/// so the build can restore them on exactly the path that ran them.
fn nested(t: &Tree, arm: usize) -> Option<Branch> {
    let end = t.close(arm)?;
    let mut i = arm + 1;
    let mut names = Vec::new();
    let mut cost = 0;
    while i < end && t.word(i) != Some("if") {
        if t.word(i) == Some("pc") {
            let last = t.stmt_end(i)?;
            if !joins::is_pc(&t.text[t.span(i).0..t.span(last).1]) {
                return None;
            }
            i = last + 1;
        } else {
            let l = let_at(t, i)?;
            cost += t.span(l.end).1 - t.span(i).0;
            if l.mutable || cost > 120 || names.len() == 2 {
                return None;
            }
            names.push((t.word(l.name)?, l.end));
            i = l.end + 1;
        }
    }
    let b = branch(t, i)?;
    if b.end + 1 != end {
        return None;
    }
    for (name, last) in names {
        let uses = |j| t.word(j) == Some(name);
        if !(last + 1..b.yes).any(uses) || (b.yes..end).any(uses) {
            return None;
        }
    }
    Some(b)
}

fn leaves(t: &Tree, arm: usize) -> bool {
    let end = t.close(arm).unwrap();
    (arm + 1..end).rev().any(|i| {
        t.block[i] == Some(arm)
            && matches!(t.word(i), Some("return" | "break" | "continue"))
            && t.starts_stmt(i)
            && t.stmt_end(i) == Some(end - 1)
    })
}

fn body(t: &Tree, arm: usize, out: &mut String) {
    let end = t.close(arm).unwrap();
    emit(t, arm + 1, end, t.span(arm).1, t.span(end).0, out);
}

fn print_if(t: &Tree, b: Branch, prep: Option<&str>, out: &mut String) {
    let mut yes = b.yes;
    let mut no = b.no;
    // A guard can release the rest only at the head. Further down
    // the chain earlier successful arms must still skip that rest.
    let guard = prep.is_none() && no.is_some_and(|arm| leaves(t, yes) || leaves(t, arm));
    // Prefer the existing order when both arms could extend the chain.
    let invert = if guard {
        !leaves(t, yes)
    } else {
        no.is_some_and(|arm| nested(t, arm).is_none() && nested(t, yes).is_some())
    };
    let test = t.text[t.span(b.at).1..t.span(yes).0].trim();
    out.push_str("if ");
    let setup = prep.unwrap_or("").trim();
    if !setup.is_empty() {
        out.push_str("{\n");
        out.push_str(setup);
        out.push('\n');
    }
    if invert {
        out.push_str(&format!("!({test})"));
        std::mem::swap(&mut yes, no.as_mut().unwrap());
    } else {
        out.push_str(test);
    }
    if !setup.is_empty() {
        out.push_str("\n}");
    }
    out.push_str(" {");
    body(t, yes, out);
    out.push('}');
    let Some(other) = no else { return };
    let end = t.close(other).unwrap();
    if guard {
        // Include nested locals since a guard inside this arm may
        // release them too. At the end of a block their scope ends
        // here anyway.
        let scoped =
            !t.punct(b.end + 1, b'}') && (other + 1..end).any(|i| t.word(i) == Some("let"));
        if scoped {
            out.push_str("\n{");
        }
        body(t, other, out);
        if scoped {
            out.push('}');
        } else {
            out.truncate(out.trim_end().len());
        }
    } else if let Some(next) = nested(t, other) {
        out.push_str(" else ");
        print_if(
            t,
            next,
            Some(&t.text[t.span(other).1..t.span(next.at).0]),
            out,
        );
        out.push_str(t.text[t.span(next.end).1..t.span(end).0].trim_end());
    } else {
        out.push_str(" else {");
        body(t, other, out);
        out.push('}');
    }
}

fn emit(t: &Tree, mut i: usize, end: usize, mut start: usize, stop: usize, out: &mut String) {
    while i < end {
        if let Some(b) = branch(t, i)
            && b.end < end
            && b.no.is_some()
        {
            out.push_str(&t.text[start..t.span(i).0]);
            print_if(t, b, None, out);
            start = t.span(b.end).1;
            i = b.end + 1;
        } else {
            i += 1;
        }
    }
    out.push_str(&t.text[start..stop]);
}

pub(super) fn apply(text: &str) -> String {
    if !text.contains("} else {") {
        return text.to_owned();
    }
    let Some(t) = Tree::new(text) else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    emit(&t, 0, t.toks.len(), 0, text.len(), &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::pc_marks;

    #[test]
    fn invert_only_the_arm_holding_the_rest() {
        let input = "{\nif miss {\nif b {\nsecond();\n} else {\nif c {\nthird();\n}\n}\n} else {\nfirst();\n}\n}";
        assert_eq!(
            apply(input),
            "{\nif !(miss) {\nfirst();\n} else if b {\nsecond();\n} else if c {\nthird();\n}\n}"
        );
        let both = "{\nif a {\nif x {\nfirst();\n}\n} else {\nif y {\nsecond();\n}\n}\n}";
        assert_eq!(
            apply(both),
            "{\nif a {\nif x {\nfirst();\n}\n} else if y {\nsecond();\n}\n}"
        );
    }

    #[test]
    fn read_and_pc_only_on_a_miss() {
        let input = "{\nif a {\nfirst();\n} else {\npc(0x08000004);\nlet x = read(g);\nif x != 0 {\nreturn;\n} else {\nlast();\n}\n}\n}";
        let printed = apply(input);
        let (plain, marks) = pc_marks::strip(&printed);
        assert_eq!(
            plain,
            "{\nif a {\nfirst();\n} else if {\nlet x = read(g);\nx != 0\n} {\nreturn;\n} else {\nlast();\n}\n}"
        );
        assert_eq!(pc_marks::restore(&plain, &marks), printed);
    }

    #[test]
    fn keep_work_outside_the_test() {
        for (before, inside, after) in [
            ("write(g);", "use_it();", ""),
            ("let x = read(g);", "use_it(x);", ""),
            ("let y = read(g);", "use_it();", ""),
            ("", "use_it();", "after();"),
            (
                "let x = read(g);\nlet y = f(x);\nlet z = h(y);",
                "use_it();",
                "",
            ),
        ] {
            let input = format!(
                "{{\nif a {{\nfirst();\n}} else {{\n{before}\nif x != 0 {{\n{inside}\n}}\n{after}\n}}\n}}"
            );
            assert_eq!(apply(&input), input);
        }
    }

    #[test]
    fn guards_release_the_continuation_but_keep_local_scope() {
        assert_eq!(
            apply("{\nif a {\nreturn;\n} else {\nlet x = f();\ng(x);\n}\n}"),
            "{\nif a {\nreturn;\n}\nlet x = f();\ng(x);\n}"
        );
        assert_eq!(
            apply("{\nif a {\nreturn;\n} else {\nrest();\n}\n}"),
            "{\nif a {\nreturn;\n}\nrest();\n}"
        );
        assert_eq!(
            apply("loop {\nif a {\nlet x = f();\nuse_it(x);\n} else {\nbreak;\n}\ng(x);\n}"),
            "loop {\nif !(a) {\nbreak;\n}\n{\nlet x = f();\nuse_it(x);\n}\ng(x);\n}"
        );
    }
}
