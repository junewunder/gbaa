//! memory/MEMORY.md, the index of the repo's memory files, made from their
//! frontmatter (`title`, else the name; `hook`, else the description;
//! `open: true` for the Open section), so two branches that each add a
//! memory never clash over the index. `gbaa memory` writes it; wfactory 1's
//! `just memory` did before, and this keeps its text.

fn frontmatter(text: &str) -> Vec<(String, String)> {
    let Some(rest) = text.strip_prefix("---\n") else {
        return Vec::new();
    };
    let Some(end) = rest.find("\n---") else {
        return Vec::new();
    };
    rest[..end]
        .lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphabetic() || c == '_') {
                return None;
            }
            let value = value.trim_start();
            let unquoted = [('"', '"'), ('\'', '\'')]
                .iter()
                .find_map(|(open, close)| {
                    value
                        .strip_prefix(*open)
                        .and_then(|inner| inner.strip_suffix(*close))
                })
                .unwrap_or(value);
            Some((key.to_owned(), unquoted.to_owned()))
        })
        .collect()
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The index for memory files given as (file name, text), MEMORY.md left
/// out.
pub fn index(files: &[(String, String)]) -> String {
    let mut known = Vec::new();
    let mut open = Vec::new();
    for (file, text) in files {
        let fm = frontmatter(text);
        let get = |key: &str| {
            fm.iter()
                .rev()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
                .filter(|v| !v.is_empty())
        };
        let title = get("title").unwrap_or_else(|| {
            let name = get("name").unwrap_or_else(|| file.trim_end_matches(".md").to_owned());
            capitalized(&name.replace(['-', '_'], " "))
        });
        let hook = get("hook").or_else(|| get("description"));
        let line = match hook {
            Some(hook) => format!("- [{title}]({file}) — {hook}"),
            None => format!("- [{title}]({file})"),
        };
        if get("open").as_deref() == Some("true") {
            open.push((title, line));
        } else {
            known.push((title, line));
        }
    }
    let by_title = |a: &(String, String), b: &(String, String)| {
        a.0.to_lowercase()
            .cmp(&b.0.to_lowercase())
            .then(a.0.cmp(&b.0))
    };
    known.sort_by(by_title);
    open.sort_by(by_title);
    let mut out = vec![
        String::from("# Memory index"),
        String::new(),
        String::from(
            "One line per file: a link and a few words. The fact lives in the file, not here.",
        ),
        String::from(
            "Made from each file's frontmatter (`title`, `hook`, `open: true`) by `gbaa memory`; don't edit it by hand.",
        ),
        String::new(),
    ];
    out.extend(known.iter().map(|(_, line)| line.clone()));
    if !known.is_empty() {
        out.push(String::new());
    }
    out.push(String::from("## Open"));
    out.push(String::new());
    out.push(String::from(
        "Unsettled investigations, one per file with `open: true` and the next step in its hook.",
    ));
    out.push(String::from(
        "Drop the flag in the session that settles it.",
    ));
    if !open.is_empty() {
        out.push(String::new());
    }
    out.extend(open.iter().map(|(_, line)| line.clone()));
    out.push(String::new());
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_sort_ignoring_case_and_open_files_go_last() {
        let files = vec![
            (
                String::from("b.md"),
                String::from("---\ntitle: mGBA quirks\nhook: \"one\"\n---\nx"),
            ),
            (
                String::from("a.md"),
                String::from("---\ntitle: Measuring\nhook: two\n---\n"),
            ),
            (
                String::from("c-d.md"),
                String::from("---\nopen: true\ndescription: three\n---\n"),
            ),
            (String::from("e.md"), String::from("no frontmatter")),
        ];
        let text = index(&files);
        let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("- ")).collect();
        assert_eq!(
            lines,
            [
                "- [E](e.md)",
                "- [Measuring](a.md) — two",
                "- [mGBA quirks](b.md) — one",
                "- [C d](c-d.md) — three",
            ]
        );
    }
}
