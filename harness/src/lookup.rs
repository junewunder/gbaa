//! The lookups behind the session tools that the transcripts showed
//! sessions doing by hand, each in many sessions: grep over a lift, `grep
//! -n` then `sed -n` ranges to find a Rust item, a program's section of
//! lift-check.toml, and a name in a names map.

/// Lines of `sources` that contain `pattern`, as `file:line: text`, at most
/// `max` of them, then how many more there were.
pub fn grep(sources: &[(String, String)], pattern: &str, max: usize) -> String {
    let mut shown = Vec::new();
    let mut more = 0usize;
    for (file, text) in sources {
        for (n, line) in text.lines().enumerate() {
            if line.contains(pattern) {
                if shown.len() < max {
                    shown.push(format!("{file}:{}: {}", n + 1, line.trim_end()));
                } else {
                    more += 1;
                }
            }
        }
    }
    if shown.is_empty() {
        return format!("no line contains {pattern:?}");
    }
    let mut out = shown.join("\n");
    if more > 0 {
        out.push_str(&format!(
            "\n… and {more} more lines: give a longer pattern, or raise max"
        ));
    }
    out
}

const ITEM_WORDS: [&str; 10] = [
    "fn",
    "struct",
    "enum",
    "trait",
    "type",
    "const",
    "static",
    "mod",
    "union",
    "macro_rules!",
];

/// Whether `line` defines an item called `name`: `fn name(`, `struct
/// name {`, `impl … name {` and the like, after any `pub`, `pub(crate)`,
/// `async`, `unsafe` or `const`.
fn defines(line: &str, name: &str) -> bool {
    let words: Vec<&str> = line
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | '<' | '{' | ':' | ';' | '='))
        .filter(|word| !word.is_empty())
        .collect();
    let mut rest = words.as_slice();
    while let Some((first, tail)) = rest.split_first() {
        let qualifier = *first == "pub"
            || first.starts_with("crate)")
            || first.starts_with("super)")
            || matches!(*first, "async" | "unsafe" | "extern" | "default")
            || first.starts_with('"')
            || (*first == "const" && tail.first().is_some_and(|next| *next == "fn"));
        if qualifier {
            rest = tail;
        } else {
            break;
        }
    }
    match rest {
        [word, item, ..] if ITEM_WORDS.contains(word) => *item == name,
        ["impl", tail @ ..] => {
            // `impl Name`, `impl Trait for Name`, `impl<T> Name<T>`: the
            // type named before `{` or `where`.
            tail.iter()
                .take_while(|word| **word != "where")
                .any(|word| word.trim_end_matches(['>', ',']) == name)
        }
        _ => false,
    }
}

/// Where an item that starts at `first` ends: the line whose `}` closes the
/// first `{`, or the first line ending in `;` before any `{`. Braces in
/// strings, chars and `//` comments are skipped, roughly.
fn item_end(lines: &[&str], first: usize) -> usize {
    let mut depth = 0i64;
    let mut opened = false;
    for (n, line) in lines.iter().enumerate().skip(first) {
        let mut chars = line.chars().peekable();
        let mut in_string = false;
        while let Some(c) = chars.next() {
            match c {
                '\\' if in_string => {
                    chars.next();
                }
                '"' => in_string = !in_string,
                '/' if !in_string && chars.peek() == Some(&'/') => break,
                '\'' if !in_string => {
                    // A char literal such as '{' or '\'': skip it; a
                    // lifetime has no closing quote two or three on.
                    let ahead: String = chars.clone().take(3).collect();
                    if let Some(escaped) = ahead.strip_prefix('\\') {
                        if let Some(close) = escaped.find('\'') {
                            for _ in 0..close + 2 {
                                chars.next();
                            }
                        }
                    } else if ahead.chars().nth(1) == Some('\'') {
                        chars.next();
                        chars.next();
                    }
                }
                '{' if !in_string => {
                    depth += 1;
                    opened = true;
                }
                '}' if !in_string => depth -= 1,
                _ => {}
            }
        }
        if opened && depth <= 0 {
            return n;
        }
        if !opened && line.trim_end().ends_with(';') {
            return n;
        }
    }
    lines.len().saturating_sub(1)
}

/// Every definition of `name` in `sources`, with its doc comment and
/// attributes, as `file:start-end` and the text. An item longer than
/// `max_lines` comes as its range and first lines, to Read by offset.
pub fn rust_item(sources: &[(String, String)], name: &str, max_lines: usize) -> String {
    let mut found = Vec::new();
    for (file, text) in sources {
        let lines: Vec<&str> = text.lines().collect();
        for (n, line) in lines.iter().enumerate() {
            if !defines(line, name) {
                continue;
            }
            let mut start = n;
            while start > 0 {
                let above = lines[start - 1].trim_start();
                if above.starts_with("///") || above.starts_with("#[") || above.starts_with("//!") {
                    start -= 1;
                } else {
                    break;
                }
            }
            let end = item_end(&lines, n);
            let length = end + 1 - start;
            let mut shown = format!("{file}:{}-{}", start + 1, end + 1);
            if line.trim_start().starts_with("impl") {
                // A type's impls can run to thousands of lines: their
                // ranges, to ask for one method by name or Read by offset.
                shown.push_str(&format!(" {}", line.trim()));
            } else if length > max_lines {
                shown.push_str(&format!(
                    " ({length} lines; its first {max_lines}, Read the rest by offset)"
                ));
                shown.push('\n');
                shown.push_str(&lines[start..start + max_lines].join("\n"));
            } else {
                shown.push('\n');
                shown.push_str(&lines[start..=end].join("\n"));
            }
            found.push(shown);
        }
    }
    if found.is_empty() {
        format!(
            "no fn, type, trait, const, mod, macro or impl named {name} under the folders searched"
        )
    } else {
        found.join("\n\n")
    }
}

/// The TOML tables named `table` and every table under it (`[table]`,
/// `[table.bars]`, …), as they stand in `text`, each from its header to the
/// next table's.
pub fn toml_tables(text: &str, table: &str) -> Option<String> {
    let header = |line: &str| -> Option<String> {
        let trimmed = line.trim();
        let inner = trimmed
            .strip_prefix("[[")
            .and_then(|rest| rest.strip_suffix("]]"))
            .or_else(|| {
                trimmed
                    .strip_prefix('[')
                    .and_then(|rest| rest.strip_suffix(']'))
            })?;
        Some(inner.trim().to_owned())
    };
    let mut out = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        if let Some(name) = header(line) {
            inside = name == table || name.starts_with(&format!("{table}."));
        }
        if inside {
            out.push(line);
        }
    }
    (!out.is_empty()).then(|| out.join("\n"))
}

/// The lines of a names map that mention `query` (case ignored), each under
/// the table it sits in, at most `max`.
pub fn names(text: &str, query: &str, max: usize) -> String {
    let asked = query;
    let query = query.to_lowercase();
    let mut table = String::new();
    let mut shown = Vec::new();
    let mut more = 0usize;
    for (n, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            table = trimmed.to_owned();
            continue;
        }
        if line.to_lowercase().contains(&query) {
            if shown.len() < max {
                shown.push(format!("{}: {table} {trimmed}", n + 1));
            } else {
                more += 1;
            }
        }
    }
    if shown.is_empty() {
        return format!("no line of the names map mentions {asked:?}");
    }
    let mut out = shown.join("\n");
    if more > 0 {
        out.push_str(&format!("\n… and {more} more: narrow the query"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str) -> Vec<(String, String)> {
        vec![(String::from("a.rs"), text.to_owned())]
    }

    #[test]
    fn grep_caps_its_lines_and_counts_the_rest() {
        let sources = one("x 1\ny\nx 2\nx 3\n");
        assert_eq!(
            grep(&sources, "x", 2),
            "a.rs:1: x 1\na.rs:3: x 2\n… and 1 more lines: give a longer pattern, or raise max"
        );
        assert_eq!(grep(&sources, "z", 2), "no line contains \"z\"");
    }

    #[test]
    fn rust_item_finds_a_function_with_its_docs_to_its_closing_brace() {
        let text = "use x;\n\n/// Doc.\n#[inline]\npub(crate) fn walk(a: u8) -> u8 {\n    let s = \"}\";\n    if a > 0 { '{' as u8 } else { 0 }\n}\n\nfn other() {}\n";
        let found = rust_item(&one(text), "walk", 100);
        assert!(found.starts_with("a.rs:3-8\n/// Doc."), "{found}");
        assert!(found.ends_with("else { 0 }\n}"), "{found}");
        assert!(!found.contains("other"), "{found}");
    }

    #[test]
    fn rust_item_finds_types_impls_and_one_line_items() {
        let text = "pub struct Lane {\n    a: u8,\n}\n\nimpl<T> Walk for Lane {\n    fn go(&self) {}\n}\n\npub const LIMIT: u32 = 3;\n";
        let found = rust_item(&one(text), "Lane", 100);
        assert!(found.contains("a.rs:1-3\npub struct Lane {"), "{found}");
        assert!(
            found.contains("a.rs:5-7 impl<T> Walk for Lane {"),
            "{found}"
        );
        assert!(!found.contains("fn go"), "{found}");
        assert_eq!(
            rust_item(&one(text), "LIMIT", 100),
            "a.rs:9-9\npub const LIMIT: u32 = 3;"
        );
        assert!(rust_item(&one(text), "La", 100).starts_with("no fn"));
    }

    #[test]
    fn rust_item_cuts_a_long_item_to_its_first_lines() {
        let text = "fn long() {\n    a();\n    b();\n    c();\n}\n";
        assert_eq!(
            rust_item(&one(text), "long", 2),
            "a.rs:1-5 (5 lines; its first 2, Read the rest by offset)\nfn long() {\n    a();"
        );
    }

    #[test]
    fn a_lifetime_is_not_a_char_literal() {
        let text = "fn f<'a>(x: &'a str) -> &'a str {\n    x\n}\nfn g() {}\n";
        assert_eq!(
            rust_item(&one(text), "f", 100),
            "a.rs:1-3\nfn f<'a>(x: &'a str) -> &'a str {\n    x\n}"
        );
    }

    #[test]
    fn toml_tables_takes_a_table_and_its_subtables_only() {
        let text = "[program.a]\nx = 1\n[program.a.bars]\ny = 2\n[program.ab]\nz = 3\n";
        assert_eq!(
            toml_tables(text, "program.a").as_deref(),
            Some("[program.a]\nx = 1\n[program.a.bars]\ny = 2")
        );
        assert_eq!(toml_tables(text, "program.c"), None);
    }

    #[test]
    fn names_shows_each_line_under_its_table() {
        let text = "[functions]\n0x0800 = \"Main\"\n[values]\nMAIN_X = 3\n";
        assert_eq!(
            names(text, "main", 10),
            "2: [functions] 0x0800 = \"Main\"\n4: [values] MAIN_X = 3"
        );
    }
}
