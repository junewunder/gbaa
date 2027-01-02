//! The lookups behind the session tools that the transcripts showed
//! sessions doing by hand, each in many sessions: grep over a game's print,
//! `grep -n` then `sed -n` ranges to find a Rust item, a program's section of
//! lift-check.toml, and a name in a names map.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Keeps beside `bin` when the build that made it was asked for.
pub fn asked_for(bin: &Path, at: SystemTime) -> std::io::Result<()> {
    fs::File::create(bin.with_extension("asked"))?.set_modified(at)
}

/// Whether the program `bin` is there, and `others` and every source that
/// cargo lists beside it (`bin.d`: `PROGRAM: SOURCE SOURCE…`) are older than
/// its build was asked for ([`asked_for`]). Not if PROGRAM is another path:
/// work trees can share a target folder, and the last build was another's. Its own time won't do: it is the
/// build's end, and a source may have changed while it ran.
pub fn unchanged_since_asked(bin: &Path, others: &[PathBuf]) -> bool {
    let time = |path: &Path| path.metadata().and_then(|m| m.modified()).ok();
    let asked = time(&bin.with_extension("asked")).filter(|_| bin.is_file());
    let (Some(asked), Ok(list)) = (asked, fs::read_to_string(bin.with_extension("d"))) else {
        return false;
    };
    let Some((program, sources)) = list.trim_end().split_once(": ") else {
        return false;
    };
    if Path::new(&program.replace("\\ ", " ")) != bin {
        return false;
    }
    // A space in a path is written `\\ `.
    let sources = sources.replace("\\ ", "\0");
    let sources = sources
        .split(' ')
        .map(|s| PathBuf::from(s.replace('\0', " ")));
    let older = |path: &Path| time(path).is_some_and(|at| at < asked);
    others.iter().all(|path| older(path)) && sources.into_iter().all(|path| older(&path))
}

/// The functions of what `gbaa-read print` gives, each with its name: a line
/// that is an address and nothing else (`// 0x08000160`) starts one. What
/// comes before the first says what its structs and globals are for.
pub fn functions(print: &str) -> Vec<(String, String)> {
    let starts = |line: &str| {
        line.strip_prefix("// 0x")
            .is_some_and(|at| at.len() == 8 && at.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    let mut all = vec![(String::from("before the functions"), String::new())];
    for line in print.lines() {
        if starts(line) {
            all.push((line[3..].to_owned(), format!("{line}\n")));
            continue;
        }
        let in_one = all.len() > 1;
        let Some((name, text)) = all.last_mut() else {
            continue;
        };
        if in_one && let Some(head) = line.strip_prefix("pub fn ") {
            *name = head.split(['(', '<']).next().unwrap_or(head).to_owned();
        }
        text.push_str(line);
        text.push('\n');
    }
    all
}

/// The address of the first function in what `gbaa-read print` gives.
pub fn address(print: &str) -> Option<u32> {
    let all = functions(print);
    let line = all.get(1)?.1.lines().next()?;
    u32::from_str_radix(line.strip_prefix("// 0x")?, 16).ok()
}

/// What the names file `map` has for the function at `at`: its name in C and
/// its source file. Only that line is read: the file has 300,000.
pub fn in_c(map: &str, at: u32) -> Option<(String, String)> {
    let head = [at | 1, at].map(|at| format!("{at:#010x} = "));
    let rows = map.split_once("[functions]\n")?.1;
    let row = (rows.lines().take_while(|line| !line.starts_with('[')))
        .find(|line| head.iter().any(|head| line.starts_with(head)))?;
    let row: toml::Table = row.parse().ok()?;
    let row = row.values().next()?;
    let text = |key| row.get(key)?.as_str().map(str::to_owned);
    Some((text("name")?, text("src")?))
}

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
/// `async`, `unsafe`, `extern "C"` or `const`.
fn defines(line: &str, name: &str) -> bool {
    let words: Vec<&str> = line
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | '<' | '{' | ':' | ';' | '='))
        .filter(|word| !word.is_empty())
        .collect();
    let mut rest = words.as_slice();
    let mut after_extern = false;
    while let Some((first, tail)) = rest.split_first() {
        let qualifier = *first == "pub"
            || first.starts_with("crate)")
            || first.starts_with("super)")
            || matches!(*first, "async" | "unsafe" | "extern" | "default")
            || (after_extern && first.starts_with('"') && first.ends_with('"'))
            || (*first == "const" && tail.first().is_some_and(|next| *next == "fn"));
        if !qualifier {
            break;
        }
        after_extern = *first == "extern";
        rest = tail;
    }
    match rest {
        [word, item, ..] if ITEM_WORDS.contains(word) => *item == name,
        ["impl", ..] => impl_names(line).iter().any(|named| named == name),
        _ => false,
    }
}

/// The names in an impl's header outside its generics: `Trait`, `for` and
/// `Type` in `impl<B: Bus> Trait for Type<'_, B> {`.
fn impl_names(line: &str) -> Vec<String> {
    let after = line.split_once("impl").map_or("", |(_, after)| after);
    let mut names = Vec::new();
    let mut depth = 0i32;
    let mut word = String::new();
    for c in after.chars().chain(std::iter::once(' ')) {
        if c.is_alphanumeric() || c == '_' {
            word.push(c);
            continue;
        }
        if depth == 0 && !word.is_empty() {
            if word == "where" {
                break;
            }
            names.push(std::mem::take(&mut word));
        }
        word.clear();
        match c {
            '<' => depth += 1,
            '>' => depth -= 1,
            '{' if depth == 0 => break,
            _ => {}
        }
    }
    names
}

/// The word saying what an item is (`fn`, `impl`, `mod`, …), after its
/// qualifiers.
fn item_word(header: &str) -> &str {
    header
        .split_whitespace()
        .find(|word| {
            !(word.starts_with("pub")
                || matches!(*word, "async" | "unsafe" | "extern" | "default")
                || word.starts_with('"'))
        })
        .map_or("", |word| word.split('<').next().unwrap_or(word))
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Where an item that starts at `first` ends, in rustfmt's layout (the
/// gate's `fmt` check holds the repo to it): a one-line item ends on its
/// line; otherwise the first line at the item's indentation that is only
/// closing brackets (`}`, `];`, `});`). A line at that indentation or less
/// that starts something else means the item ended on the line before.
fn item_end(lines: &[&str], first: usize) -> usize {
    let head = lines[first].trim_end();
    if head.ends_with(';') || head.ends_with('}') {
        return first;
    }
    let level = indent(lines[first]);
    let mut last = first;
    let mut string = scan(Strings::Code, head);
    for (n, line) in lines.iter().enumerate().skip(first + 1) {
        let starts_in = string;
        string = scan(string, line);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // A string's lines say nothing of the layout.
        if starts_in == Strings::Code && indent(line) <= level {
            if trimmed
                .chars()
                .all(|c| matches!(c, '}' | ')' | ']' | ';' | ','))
            {
                return n;
            }
            let continues = trimmed.starts_with([')', '{', '>'])
                || trimmed == "where"
                || trimmed.starts_with("where ");
            if !continues {
                return last;
            }
        }
        last = n;
    }
    last
}

/// Whether a line ends inside a string that goes on to the next line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Strings {
    Code,
    Plain,
    /// A raw string, with its number of `#`.
    Raw(usize),
}

/// The string state after `line`, from `state` before it.
fn scan(mut state: Strings, line: &str) -> Strings {
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match state {
            Strings::Plain => match chars[i] {
                '\\' => i += 1,
                '"' => state = Strings::Code,
                _ => {}
            },
            Strings::Raw(hashes) => {
                if chars[i] == '"'
                    && chars[i + 1..]
                        .iter()
                        .take(hashes)
                        .filter(|c| **c == '#')
                        .count()
                        == hashes
                {
                    state = Strings::Code;
                    i += hashes;
                }
            }
            Strings::Code => match chars[i] {
                '/' if chars.get(i + 1) == Some(&'/') => return state,
                '\'' if chars.get(i + 1) == Some(&'"') && chars.get(i + 2) == Some(&'\'') => i += 2,
                '"' => state = Strings::Plain,
                'r' if (i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_')) => {
                    let hashes = chars[i + 1..].iter().take_while(|c| **c == '#').count();
                    if chars.get(i + 1 + hashes) == Some(&'"') {
                        state = Strings::Raw(hashes);
                        i += 1 + hashes;
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    state
}

/// How much of `rust_item`'s answer is items' text; past it, ranges only.
const ITEM_TEXT_BUDGET: usize = 40_000;

/// Every definition of `name` in `sources`, with its doc comment and
/// attributes, as `file:start-end` and the text. An item longer than
/// `max_lines` comes as its range and first lines, to Read by offset.
pub fn rust_item(sources: &[(String, String)], name: &str, max_lines: usize) -> String {
    let mut found = Vec::new();
    let mut spent = 0usize;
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
            let header = line.trim();
            let range_only =
                matches!(item_word(header), "impl" | "mod") || spent > ITEM_TEXT_BUDGET;
            if range_only {
                // A type's impls and a mod can run to thousands of lines:
                // their ranges, to ask for one item by name or Read by
                // offset. So does everything past the budget.
                shown.push_str(&format!(" {header}"));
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
            spent += shown.len();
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
    fn a_program_is_built_again_when_a_source_is_newer_or_gone() {
        let dir = tempfile::tempdir().unwrap();
        let [bin, source, manifest] = ["tool", "a b.rs", "Cargo.toml"].map(|f| dir.path().join(f));
        let listed = source.to_str().unwrap().replace(' ', "\\ ");
        let list = format!("{}: {listed}\n", bin.display());
        fs::write(dir.path().join("tool.d"), list).unwrap();
        let write = |path: &Path, second: u64| {
            let file = fs::File::create(path).unwrap();
            let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(second);
            file.set_modified(at).unwrap();
        };
        let fresh = || unchanged_since_asked(&bin, std::slice::from_ref(&manifest));
        write(&source, 1);
        write(&manifest, 1);
        assert!(!fresh(), "no program");
        write(&bin, 9);
        assert!(!fresh(), "nobody asked");
        let second = std::time::Duration::from_secs(2);
        asked_for(&bin, std::time::UNIX_EPOCH + second).unwrap();
        assert!(fresh());
        write(&source, 3);
        assert!(!fresh(), "a source changed while it was built");
        write(&source, 1);
        write(&manifest, 3);
        assert!(!fresh(), "a newer manifest");
        write(&manifest, 1);
        let list = dir.path().join("tool.d");
        let ours = fs::read_to_string(&list).unwrap();
        fs::write(&list, format!("/other/tree/tool: {listed}\n")).unwrap();
        assert!(!fresh(), "another tree's build");
        fs::write(&list, ours).unwrap();
        assert!(fresh());
        fs::remove_file(&source).unwrap();
        assert!(!fresh(), "a source that is gone");
    }

    #[test]
    fn a_line_of_a_print_is_found_by_its_function() {
        let print = "// gCount: how many\n\n\
            // 0x08000160\n// agrees: 16 runs\npub fn Count(g: &mut Game) {\n    g[gCount] += 1; // 0x08000164-r2\n}\n\n\
            // 0x0800018c\n// Wait: not converted: BIOS wait 0x5\n\n";
        let all = functions(print);
        let names: Vec<&str> = all.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["before the functions", "Count", "0x0800018c"]);
        assert_eq!(
            grep(&all, "gCount", 9),
            "before the functions:1: // gCount: how many\nCount:4:     g[gCount] += 1; // 0x08000164-r2"
        );
        assert_eq!(
            grep(&all, "not converted", 9),
            "0x0800018c:2: // Wait: not converted: BIOS wait 0x5"
        );
    }

    #[test]
    fn two_functions_of_one_name_have_each_their_own_c() {
        let map = "[map]\n0x08000161 = { name = \"No\", src = \"no.c\" }\n[functions]\n\
            0x08000161 = { name = \"Go\", size = 4, src = \"src/a.c\" }\n\
            0x08000201 = { name = \"Go\", size = 4, src = \"src/b.c\" }\n\
            0x08000300 = { name = \"Arm\" }\n[data]\n0x08000401 = { name = \"D\", src = \"d.c\" }\n";
        let print = "// uses\n\n// 0x08000200\n// agrees\npub fn Go_08000200() {\n}\n";
        assert_eq!(address(print), Some(0x0800_0200));
        let of = |at| in_c(map, at);
        assert_eq!(of(0x0800_0200), Some(("Go".into(), "src/b.c".into())));
        assert_eq!(of(0x0800_0160), Some(("Go".into(), "src/a.c".into())));
        assert_eq!(of(0x0800_0300), None);
        assert_eq!(of(0x0800_0400), None);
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
    fn an_item_ends_at_its_own_indentation_whatever_its_strings_hold() {
        let text = "pub fn f() {\n    let s = \"{\n{\";\n    g(s)\n}\n\npub const T: &[(u8, &str)] = &[\n    (1, \"}\"),\n    (2, \"x\"),\n];\n\nfn h<T>(\n    a: T,\n) -> u8\nwhere\n    T: Copy,\n{\n    0\n}\n\ntype X =\n    Y;\nfn after() {}\n";
        assert!(rust_item(&one(text), "f", 100).starts_with("a.rs:1-5\n"));
        assert!(rust_item(&one(text), "T", 100).starts_with("a.rs:7-10\n"));
        assert!(rust_item(&one(text), "h", 100).starts_with("a.rs:12-19\n"));
        assert!(rust_item(&one(text), "X", 100).starts_with("a.rs:21-22\n"));
    }

    #[test]
    fn a_raw_string_at_column_0_does_not_end_the_item() {
        let text = "fn f() {\n    let a = r#\"\n[package]\n}\n\"#;\n    let b = \"x\\\n}\";\n    g('\"')\n}\nfn h() {}\n";
        assert!(
            rust_item(&one(text), "f", 100).starts_with("a.rs:1-9\n"),
            "{}",
            rust_item(&one(text), "f", 100)
        );
    }

    #[test]
    fn generics_and_strings_are_not_definitions() {
        let text = "impl<B: Bus> Sem for Interp<'_, B> {\n}\nlet m = \"mod calls x\";\nextern \"C\" fn calls() {}\n";
        assert!(rust_item(&one(text), "B", 100).starts_with("no fn"));
        assert!(rust_item(&one(text), "Interp", 100).starts_with("a.rs:1-2 impl<B"));
        let takes = "pub fn walk(x: impl Into<u8>) -> u8 {\n    x.into()\n}\n";
        assert!(rust_item(&one(takes), "walk", 100).ends_with("x.into()\n}"));
        assert_eq!(
            rust_item(&one(text), "calls", 100),
            "a.rs:4-4\nextern \"C\" fn calls() {}"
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
