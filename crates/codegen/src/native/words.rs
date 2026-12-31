//! The names a printed text reads and writes.

use super::*;

/// Whether the word at `s` of `b` follows a `.` (a field or method), not
/// a range's `..` (`0..r5`, a `for`'s: unit `native/lift-for-bounds`).
pub(crate) fn after_dot(b: &[u8], s: usize) -> bool {
    s > 0 && b[s - 1] == b'.' && !(s > 1 && b[s - 2] == b'.')
}

/// The words of `text` that may name a local: identifiers not after a `.`
/// and not starting with a digit.
pub(super) fn rust_identifiers(text: &str) -> impl Iterator<Item = &str> {
    let b = text.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < b.len() {
            if !word(b[i]) {
                i += 1;
                continue;
            }
            let s = i;
            while i < b.len() && word(b[i]) {
                i += 1;
            }
            if !b[s].is_ascii_digit() && !after_dot(b, s) {
                return Some(&text[s..i]);
            }
        }
        None
    })
}

pub(super) fn rust_words(text: &str) -> BTreeSet<&str> {
    rust_identifiers(text).collect()
}

/// 1 if printed code `body` reads one of the registers and flags `taken`
/// nowhere ([`reads_name`]), else 0: `unpacked_unread`'s count of one
/// function.
pub(super) fn taken_unread<'a>(body: &str, mut taken: impl Iterator<Item = &'a str>) -> usize {
    usize::from(taken.any(|name| !reads_name(body, name)))
}

/// Whether printed code `body` reads `name` anywhere: the check behind
/// `unpacked_unread`, made on the text alone, apart from the liveness that
/// decided what an entry takes. Each statement (split at `;`, `{`, `}` and
/// line ends; a match arm's pattern apart from its code) reads the names
/// in it but the one a `let`, a plain `x = ` or a tuple's or array's
/// assignment (`[r0, r1] = `) writes; `r13 = r13.wrapping_add(4)` and
/// `r1 += 1` read theirs. Text order is not control order (a loop's
/// write comes before the read at its exit the loop may skip), so a read
/// after a write still counts.
pub(super) fn reads_name(body: &str, name: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r"^\s*(?:let\s+)?(?:mut\s+)?(?:([A-Za-z_][A-Za-z0-9_]*)(?:\s*:\s*[^=]+)?|[\[(]([^\[\]()=]*)[\])])\s*=(?:[^=]|$)",
        )
        .expect("a valid pattern")
    });
    let names = |t: &str| rust_identifiers(t).any(|w| w == name);
    for line in body.split(['\n', ';', '{', '}']) {
        if !line.contains(name) {
            continue;
        }
        // A match arm's pattern, then its code.
        let (pat, st) = line.split_once("=>").unwrap_or(("", line));
        if names(pat) {
            return true;
        }
        let written = re.captures(st).and_then(|c| {
            let whole = c.get(0)?;
            let hit = match (c.get(1), c.get(2)) {
                (Some(w), _) => w.as_str() == name,
                (_, Some(ws)) => names(ws.as_str()),
                _ => false,
            };
            hit.then(|| whole.end() - 1)
        });
        let rest = written.map_or(st, |eq| &st[eq..]);
        if names(rest) {
            return true;
        }
    }
    false
}

/// The locals `text` assigns: `x = `, `x += `, and each name of a tuple's
/// or array's assignment (`[r0, r1] = `), or of a `for mut x`.
pub(super) fn written_words(text: &str) -> BTreeSet<String> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r"(?:^|[^A-Za-z0-9_.])(?:([A-Za-z_][A-Za-z0-9_]*)|[\[(]([^\[\]()=;]*)[\])]) *(?:[-+*/%^&|]|<<|>>)?= *[^=]",
        )
        .expect("a valid pattern")
    });
    let mut out = BTreeSet::new();
    for c in re.captures_iter(text) {
        if let Some(w) = c.get(1) {
            out.insert(w.as_str().to_string());
        }
        if let Some(ws) = c.get(2) {
            out.extend(rust_identifiers(ws.as_str()).map(str::to_owned));
        }
    }
    out
}
