//! C prototypes as the names files give them, read into words: what each
//! argument register and stack word holds.

use codegen::names::SourceMap;

/// One word a function takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    /// Its C type; `None` where the word has none of its own (half of a
    /// 64-bit number, a variadic one).
    pub c: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proto {
    pub params: Vec<Param>,
    /// Words returned: 0, 1 or 2.
    pub ret: u8,
    pub ret_c: String,
}

/// The text between an opening bracket and its match, and what follows.
fn bracketed(s: &str) -> Option<&str> {
    let mut depth = 0;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[1..i]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Split at the commas outside brackets.
fn commas(s: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (vec![], 0, 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A C type without its qualifiers.
pub fn plain(t: &str) -> String {
    t.split_whitespace()
        .filter(|w| !matches!(*w, "const" | "volatile" | "static" | "extern" | "inline"))
        .collect::<Vec<_>>()
        .join(" ")
        .replace("*const", "*")
}

/// A parameter's name, if it has one, and its type.
fn declared(p: &str) -> Option<(&str, String)> {
    // `void (*func)(u8)`: the name is inside.
    if let Some(s) = p.find("(*") {
        let e = p[s + 2..].find(')')? + s + 2;
        // `(**func)` is the address of one.
        let name = p[s + 1..e].trim_start_matches(['*', ' ']);
        let stars = p[s + 1..e].matches('*').count();
        let t = format!("{}({}){}", &p[..s], "*".repeat(stars), &p[e + 1..]);
        return Some((name.trim(), plain(&t)));
    }
    let arr = p.find('[').unwrap_or(p.len());
    let body = p[..arr].trim();
    let cut = body.rfind(|c| !word(c)).map_or(0, |i| i + 1);
    let (mut t, mut n) = (body[..cut].trim(), &body[cut..]);
    // `struct Foo` or a lone type has no name.
    if plain(t).is_empty() || ["struct", "union", "enum", "unsigned", "signed"].contains(&t) {
        (t, n) = (body, "");
    }
    let star = if arr < p.len() { " *" } else { "" };
    Some((n, plain(&format!("{t}{star}"))))
}

/// Whether it is one of C's types of 64 bits.
pub fn wide(t: &str) -> bool {
    let word = |w: &str| matches!(w, "long" | "int" | "signed" | "unsigned");
    let words = || t.split(' ');
    matches!(t, "u64" | "s64" | "f64" | "double")
        || words().all(word) && words().filter(|w| *w == "long").count() == 2
}

/// Words a C type takes; `None` if nobody laid it out.
fn words(names: &SourceMap, t: &str) -> Option<u32> {
    if t.contains(['*', '(']) {
        return Some(1);
    }
    match t {
        "void" => return Some(0),
        _ if wide(t) => return Some(2),
        _ => {}
    }
    match names.types.get(t) {
        Some(d) if d.kind != "enum" => Some(d.size.div_ceil(4)),
        None if t.starts_with("struct ") || t.starts_with("union ") => None,
        _ => Some(1),
    }
}

/// How many words a function that returns C type `c` leaves in registers.
/// What doesn't fit them comes back through a pointer. `None` if nobody laid
/// it out.
pub fn returned(names: &SourceMap, c: &str) -> Option<u8> {
    let n = words(names, c)?;
    let whole = names.types.get(c).is_some_and(|d| d.kind != "enum");
    Some(if whole && n > 1 || n > 2 { 0 } else { n as u8 })
}

impl Proto {
    pub fn read(names: &SourceMap, proto: &str) -> Option<Proto> {
        let open = proto.find('(')?;
        let head = proto[..open].trim();
        let ret_c = plain(&head[..head.rfind(|c| !word(c))? + 1]);
        let mut params = Vec::new();
        let ret = returned(names, &ret_c)?;
        if ret == 0 && ret_c != "void" {
            let (name, c) = ("result".into(), Some(format!("{ret_c} *")));
            params.push(Param { name, c });
        }
        let ps = commas(bracketed(&proto[open..])?);
        for (i, p) in ps.into_iter().map(str::trim).enumerate() {
            if p.is_empty() || p == "void" {
                continue;
            }
            if p == "..." {
                while params.len() < 4 {
                    let name = format!("va{}", params.len());
                    params.push(Param { name, c: None });
                }
                continue;
            }
            let (n, c) = declared(p)?;
            let n = match n {
                "" => format!("arg{i}"),
                n => n.to_string(),
            };
            match words(names, &c)? {
                1 => params.push(Param {
                    name: n,
                    c: Some(c),
                }),
                k => params.extend((0..k).map(|i| Param {
                    name: format!("{n}_{i}"),
                    c: None,
                })),
            }
        }
        Some(Proto { params, ret, ret_c })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prototype_is_read_into_words() {
        let names = SourceMap::default();
        let say = |p: &str| {
            let p = Proto::read(&names, p).unwrap();
            let ps = p.params.iter();
            let ps = ps.map(|p| format!("{}: {}", p.name, p.c.as_deref().unwrap_or("?")));
            (ps.collect::<Vec<_>>().join(", "), p.ret, p.ret_c)
        };
        assert_eq!(
            say("static const u8 *f(struct Foo *foo, u16 b[4], void (*cb)(u8, s16), u8)"),
            (
                "foo: struct Foo *, b: u16 *, cb: void (*)(u8, s16), arg3: u8".into(),
                1,
                "u8 *".into()
            )
        );
        assert_eq!(
            say("u64 f(s32 a, u64 b)"),
            ("a: s32, b_0: ?, b_1: ?".into(), 2, "u64".into())
        );
        assert_eq!(
            say("void f(void (**cb)(void), s32 n)").0,
            "cb: void (**)(void), n: s32"
        );
        assert_eq!(say("void f(void)"), (String::new(), 0, "void".into()));
        assert_eq!(
            say("void f(const char *s, ...)").0,
            "s: char *, va1: ?, va2: ?, va3: ?"
        );
    }
}
