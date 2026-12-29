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

/// A simple let shadows the name only after its initializer and only
/// to the end of this block. Resume in the parent for sibling arms.
fn uses(t: &Tree, name: &str, mut i: usize, end: usize) -> bool {
    while i < end {
        if t.starts_stmt(i)
            && let Some(l) = let_at(t, i)
            && t.word(l.name) == Some(name)
            && l.end < end
            && let Some(close) = t.block[i].and_then(|a| t.close(a))
        {
            if uses(t, name, l.eq + 1, l.end) {
                return true;
            }
            i = close + 1;
        } else {
            if t.word(i) == Some(name) && t.local_at(i) {
                return true;
            }
            i += 1;
        }
    }
    false
}

/// Inspect the rendered continuation so nested guards that have released
/// a local count, while locals still behind braces do not.
fn needs_scope(t: &Tree, after: usize, released: &str) -> bool {
    if after >= t.toks.len() || t.punct(after, b'}') || !released.contains("let ") {
        return false;
    }
    let Some(body) = Tree::new(released) else {
        return true;
    };
    let end = t.block[after]
        .and_then(|a| t.close(a))
        .unwrap_or(t.toks.len());
    (0..body.toks.len()).any(|i| {
        body.block[i].is_none()
            && body.word(i) == Some("let")
            && let_at(&body, i).is_none_or(|l| uses(t, body.word(l.name).unwrap(), after, end))
    })
}

/// Only short computations feeding the test. Bindings must die there.
/// Preserve their order and keep guest pc markers on the miss path.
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
        if !uses(t, name, last + 1, b.yes) || uses(t, name, b.yes, end) {
            return None;
        }
    }
    Some(b)
}

/// At the last link, work before the next decision may prevent joining
/// it to the chain. A top-level two-way branch still suggests more cases.
/// Count assignments of an if expression too, but ignore one-line selects
/// and single-arm guards within the case.
fn more_cases(t: &Tree, arm: usize) -> bool {
    (arm + 1..t.close(arm).unwrap()).any(|i| {
        t.block[i] == Some(arm)
            && t.word(i) == Some("else")
            && t.punct(i - 1, b'}')
            && t.punct(i + 1, b'{')
            && t.alone(i - 1, i + 1).is_some()
    })
}

/// Before guard extraction even a single case can contain a two-way
/// branch. Prefer the original source order when both arms name it.
fn case_after(t: &Tree, yes: usize, no: usize) -> bool {
    let source = |arm| {
        let start = t.span(arm).1;
        let end = t.span(t.close(arm)?).0;
        let note = t.text[start..end].lines().map(str::trim).find(|l| {
            !l.is_empty() && !joins::is_pc(l) && (!joins::is_comment(l) || super::is_line_note(l))
        })?;
        let (file, line) = note.strip_prefix("// ")?.rsplit_once(':')?;
        Some((file, line.parse::<u32>().ok()?))
    };
    match (source(yes), source(no)) {
        (Some((a, x)), Some((b, y))) if a == b => x > y,
        _ => more_cases(t, yes) && !more_cases(t, no),
    }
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
        no.is_some_and(|arm| {
            nested(t, arm).is_none()
                && (nested(t, yes).is_some() || (prep.is_some() && case_after(t, yes, arm)))
        })
    };
    let test = t.text[t.span(b.at).1..t.span(yes).0].trim();
    out.push_str("if ");
    let setup = prep.unwrap_or("").trim();
    // With only notes and markers the stripped condition is a bare
    // test. pc_marks restores the inline prefix before evaluating it.
    let trivia = setup
        .lines()
        .map(str::trim)
        .all(|l| l.is_empty() || joins::is_comment(l) || joins::is_pc(l));
    let mut markers = setup
        .lines()
        .map(str::trim)
        .filter(|l| joins::is_pc(l))
        .peekable();
    let inline = trivia && markers.peek().is_some();
    if inline {
        out.push_str("{ ");
        for marker in markers {
            out.push_str(marker);
            out.push(' ');
        }
    } else if !trivia {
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
    if inline {
        out.push_str(" }");
    } else if !trivia {
        out.push_str("\n}");
    }
    out.push_str(" {");
    if trivia {
        for note in setup
            .lines()
            .map(str::trim)
            .filter(|l| joins::is_comment(l))
        {
            out.push('\n');
            out.push_str(note);
        }
    }
    body(t, yes, out);
    out.push('}');
    let Some(other) = no else { return };
    let end = t.close(other).unwrap();
    if guard {
        let start = out.len();
        body(t, other, out);
        if needs_scope(t, b.end + 1, &out[start..]) {
            out.insert_str(start, "\n{");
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
    fn last_link_keeps_the_hit_before_the_remaining_cases() {
        let hit = "if blocked {\nreturn;\n}\nsecond();";
        for rest in [
            "x = load();\nif c {\nthird();\n} else {\nlast();\n}",
            "let c = load();\ny = if c {\nthird()\n} else {\nlast()\n};",
        ] {
            let input = format!(
                "{{\nif a {{\nfirst();\n}} else {{\nif miss {{\n{rest}\n}} else {{\n{hit}\n}}\n}}\n}}"
            );
            assert_eq!(
                apply(&input),
                format!(
                    "{{\nif a {{\nfirst();\n}} else if !(miss) {{\n{hit}\n}} else {{\n{rest}\n}}\n}}"
                )
            );
        }
    }

    #[test]
    fn source_order_distinguishes_a_hit_with_a_guard() {
        let hit = "// file.c:8\nx = f();\nif blocked {\nreturn;\n} else {\nsecond();\n}";
        let rest = "// file.c:12\ny = g();\nif c {\nthird();\n} else {\nlast();\n}";
        let input = format!(
            "{{\nif a {{\nfirst();\n}} else {{\nlet v = miss();\nif v {{\n{rest}\n}} else {{\n{hit}\n}}\n}}\n}}"
        );
        assert_eq!(
            apply(&input),
            format!(
                "{{\nif a {{\nfirst();\n}} else if {{\nlet v = miss();\n!(v)\n}} {{\n// file.c:8\nx = f();\nif blocked {{\nreturn;\n}}\nsecond();\n}} else {{\n{rest}\n}}\n}}"
            )
        );
    }

    #[test]
    fn last_link_keeps_order_when_both_arms_branch() {
        let left = "x = f();\nif b {\none();\n} else {\ntwo();\n}";
        let right = "y = g();\nif c {\nthree();\n} else {\nfour();\n}";
        let input = format!(
            "{{\nif a {{\nfirst();\n}} else {{\nif next {{\n{left}\n}} else {{\n{right}\n}}\n}}\n}}"
        );
        assert_eq!(
            apply(&input),
            format!(
                "{{\nif a {{\nfirst();\n}} else if next {{\n{left}\n}} else {{\n{right}\n}}\n}}"
            )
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

    #[test]
    fn repeated_test_names_shadow_only_in_their_block() {
        let input = "{\nlet v = a;\nif v {\nlet v = b;\nif v {\nlet v = c;\nif v {\nthird();\n}\n} else {\nsecond();\n}\n} else {\nfirst();\n}\n}";
        assert_eq!(
            apply(input),
            "{\nlet v = a;\nif !(v) {\nfirst();\n} else if {\nlet v = b;\n!(v)\n} {\nsecond();\n} else if {\nlet v = c;\nv\n} {\nthird();\n}\n}"
        );
        for (init, sibling) in [("f(v)", "other()"), ("c", "other(v)")] {
            let input = format!(
                "{{\nif a {{\nfirst();\n}} else {{\nlet v = b;\nif v {{\nlet v = {init};\nf(v);\n}} else {{\n{sibling};\n}}\n}}\n}}"
            );
            assert_eq!(apply(&input), input);
        }
    }

    #[test]
    fn notes_and_markers_leave_a_plain_test() {
        for prep in [
            "// src/file.c:1\n",
            "pc(0x08000004);\n",
            "pc(0x08000004);\n// src/file.c:1\npc(0x08000008);\n",
        ] {
            let input =
                format!("{{\nif a {{\nfirst();\n}} else {{\n{prep}if b {{\nsecond();\n}}\n}}\n}}");
            let printed = super::super::indent::reindent(&apply(&input));
            let (plain, marks) = pc_marks::strip(&printed);
            assert!(plain.contains("} else if b {"), "{plain}");
            assert_eq!(plain.contains("// src/file.c:1"), prep.contains("//"));
            assert_eq!(marks.len(), prep.matches("pc(").count());
            if !marks.is_empty() {
                assert!(printed.contains("} else if { pc(0x08000004);"));
            }
            assert_eq!(pc_marks::restore(&plain, &marks), printed);
        }
    }

    #[test]
    fn only_exposed_bindings_used_later_need_scope() {
        let head = "{\nif a {\nreturn;\n}";
        for (rest, after) in [
            ("let x = f();", "return;"),
            ("if b {\nlet x = f();\n}", "g(x);"),
            ("let x = f();", "let x = h();\ng(x);"),
        ] {
            assert_eq!(
                apply(&format!("{head} else {{\n{rest}\n}}\n{after}\n}}")),
                format!("{head}\n{rest}\n{after}\n}}")
            );
        }
        assert_eq!(
            apply(&format!(
                "{head} else {{\nif b {{\nreturn;\n}} else {{\nlet x = f();\n}}\n}}\ng(x);\n}}"
            )),
            format!("{head}\n{{\nif b {{\nreturn;\n}}\nlet x = f();\n}}\ng(x);\n}}")
        );
    }
}
