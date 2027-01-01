//! The leftover kinds june's read of ten Emerald functions beside pret's
//! C asked for (readable/score-new-kinds): each counted over the same
//! token stream as the first nine ([`crate::leftovers::tokens`]), the
//! lift's count less C's. `reg_params` and `names_off_line` need more
//! than a body (the two signatures; the C source lines the lift's line
//! notes name), so [`crate::leftovers::score`] counts them.

use crate::leftovers::{Tok, is_code_addr, is_ident, is_punct, is_reg_name, num_value};
use std::collections::{BTreeMap, BTreeSet};

/// A local's declaration: Rust's `let`, C's `T x = …;` or `T x;`.
#[derive(Debug)]
struct Decl {
    name: String,
    /// Where the name is.
    at: usize,
    /// Its initialiser's tokens (`eq + 1 .. end`), when it has one.
    init: Option<(usize, usize)>,
    /// The `;` ending it.
    end: usize,
}

fn ident_at(t: &[Tok], i: usize) -> Option<&str> {
    match t.get(i) {
        Some(Tok::Ident(s)) => Some(s),
        _ => None,
    }
}

/// The index of the `;` ending the statement at `from`, at bracket depth
/// 0 (a `{` at depth 0 ends it too: `None` then).
fn stmt_end(t: &[Tok], from: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (k, x) in t.iter().enumerate().skip(from) {
        match x {
            Tok::Punct("(" | "[") => depth += 1,
            Tok::Punct(")" | "]") => depth -= 1,
            Tok::Punct("{") if depth == 0 => return None,
            Tok::Punct(";") if depth == 0 => return Some(k),
            _ => {}
        }
        if depth < 0 {
            return None;
        }
    }
    None
}

/// The first `=` at bracket depth 0 in `t[from..to]`.
fn eq_in(t: &[Tok], from: usize, to: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (k, x) in t.iter().enumerate().take(to).skip(from) {
        match x {
            Tok::Punct("(" | "[" | "<") => depth += 1,
            Tok::Punct(")" | "]" | ">") => depth -= 1,
            Tok::Punct(">>") => depth -= 2,
            Tok::Punct("=") if depth == 0 => return Some(k),
            _ => {}
        }
    }
    None
}

/// The single-name declarations of a body, and the names a Rust tuple
/// `let (a, mut b) = (x, y);` binds, each with its element's tokens.
fn decls(t: &[Tok], rust: bool) -> Vec<Decl> {
    let mut out = Vec::new();
    for i in 0..t.len() {
        if rust {
            if !is_ident(t.get(i), "let") {
                continue;
            }
            let mut j = i + 1;
            if is_ident(t.get(j), "mut") {
                j += 1;
            }
            let Some(end) = stmt_end(t, j) else { continue };
            let eq = eq_in(t, j, end);
            match t.get(j) {
                Some(Tok::Ident(n)) => out.push(Decl {
                    name: n.clone(),
                    at: j,
                    init: eq.map(|e| (e + 1, end)),
                    end,
                }),
                Some(Tok::Punct("(")) => {
                    // The names, then the elements of a tuple of the same
                    // length.
                    let Some(eq) = eq else { continue };
                    let mut names = Vec::new();
                    for (k, x) in t.iter().enumerate().take(eq).skip(j + 1) {
                        match x {
                            Tok::Ident(m) if m == "mut" => {}
                            Tok::Ident(n) => names.push((n.clone(), k)),
                            _ => {}
                        }
                    }
                    if !is_punct(t.get(eq + 1), "(") || !is_punct(t.get(end - 1), ")") {
                        continue;
                    }
                    let mut elems = Vec::new();
                    let (mut depth, mut s) = (0i32, eq + 2);
                    for (k, x) in t.iter().enumerate().take(end - 1).skip(eq + 2) {
                        match x {
                            Tok::Punct("(" | "[") => depth += 1,
                            Tok::Punct(")" | "]") => depth -= 1,
                            Tok::Punct(",") if depth == 0 => {
                                elems.push((s, k));
                                s = k + 1;
                            }
                            _ => {}
                        }
                    }
                    elems.push((s, end - 1));
                    if elems.len() == names.len() {
                        for ((n, at), e) in names.into_iter().zip(elems) {
                            out.push(Decl {
                                name: n,
                                at,
                                init: Some(e),
                                end,
                            });
                        }
                    }
                }
                _ => {}
            }
        } else if let Some((at, end)) = c_decl(t, i) {
            let eq = is_punct(t.get(at + 1), "=").then_some(at + 1);
            out.push(Decl {
                name: ident_at(t, at).unwrap_or_default().to_string(),
                at,
                init: eq.map(|e| (e + 1, end)),
                end,
            });
        }
    }
    out
}

/// A C declaration of one name starting a statement at `t[i]`: type
/// words (a known type or a tag among them, or two words), `*`s, the
/// name, then `=`, `;`, `,` or `[`. Where the name is and the `;`.
fn c_decl(t: &[Tok], i: usize) -> Option<(usize, usize)> {
    let start = i == 0
        || is_punct(t.get(i - 1), ";")
        || is_punct(t.get(i - 1), "{")
        || is_punct(t.get(i - 1), "}");
    if !start {
        return None;
    }
    let mut j = i;
    let mut typed = false;
    let mut words = 0;
    while let Some(Tok::Ident(n)) = t.get(j) {
        match n.as_str() {
            "const" | "volatile" | "static" | "register" | "unsigned" | "signed" => {}
            "struct" | "union" | "enum" => typed = true,
            "return" | "goto" | "case" | "else" | "do" | "sizeof" | "if" | "while" | "for"
            | "switch" | "break" | "continue" => return None,
            n => {
                typed |= crate::leftovers::C_TYPES.contains(&n);
                words += 1;
            }
        }
        j += 1;
    }
    let mut stars = 0;
    while is_punct(t.get(j), "*") {
        stars += 1;
        j += 1;
    }
    let at = if stars > 0 { j } else { j.checked_sub(1)? };
    let ty_words = if stars > 0 { words } else { words - 1 };
    if ident_at(t, at).is_none() || ty_words == 0 || !(typed || ty_words >= 1 && words >= 2) {
        return None;
    }
    if !matches!(t.get(at + 1), Some(Tok::Punct("=" | ";" | "," | "["))) {
        return None;
    }
    Some((at, stmt_end(t, at)?))
}

/// The token positions a body assigns to (not a declaration's `=`): `x
/// = …`, `x += …`, `x <<= …` (the operator a token of its own before the
/// `=`) and each name of a tuple `(a, b) = …`; a field's (`s.x = …`) left
/// out.
fn assigned(t: &[Tok], decls: &[Decl]) -> BTreeSet<usize> {
    let lets: BTreeSet<usize> = decls
        .iter()
        .filter_map(|d| d.init.map(|(s, _)| s - 1))
        .collect();
    let mut out = BTreeSet::new();
    for i in 1..t.len() {
        let compound = matches!(&t[i], Tok::Punct("+=" | "-=" | "|="));
        if !(compound || is_punct(t.get(i), "=")) || lets.contains(&i) {
            continue;
        }
        let mut k = i - 1;
        if !compound
            && matches!(
                &t[k],
                Tok::Punct("&" | "*" | "^" | "/" | "%" | "<<" | ">>" | "-" | "+")
            )
        {
            k = match k.checked_sub(1) {
                Some(k) => k,
                None => continue,
            };
        }
        match &t[k] {
            Tok::Ident(_) if k == 0 || !matches!(&t[k - 1], Tok::Punct("." | "->")) => {
                out.insert(k);
            }
            Tok::Punct(")") => {
                // A tuple's names, back to its `(`.
                let mut depth = 0;
                let mut names = Vec::new();
                let mut open = None;
                for m in (0..=k).rev() {
                    match &t[m] {
                        Tok::Punct(")") => depth += 1,
                        Tok::Punct("(") => {
                            depth -= 1;
                            if depth == 0 {
                                open = Some(m);
                                break;
                            }
                        }
                        Tok::Ident(_) if depth == 1 && !is_punct(t.get(m - 1), ".") => {
                            names.push(m);
                        }
                        _ => {}
                    }
                }
                // A call's or a condition's `(…) = ` isn't a tuple.
                if let Some(o) = open
                    && (o == 0 || !matches!(t.get(o - 1), Some(Tok::Ident(_))))
                {
                    out.extend(names);
                }
            }
            _ => {}
        }
    }
    out
}

/// `decl_then_assign`: a local declared with a constant (a number,
/// `false`, `Ref::new(0)`) and written again before it's read (its next
/// mention an assignment or a new declaration); and a copy, `let a = b;`,
/// of a local the body sets at most once (a tuple's entry words aside).
pub fn decl_then_assign(t: &[Tok], rust: bool) -> u64 {
    let ds = decls(t, rust);
    let targets = assigned(t, &ds);
    let declared_at: BTreeSet<usize> = ds.iter().map(|d| d.at).collect();
    // Each name's sets: assignments and single declarations with a value.
    let mut sets: BTreeMap<&str, u64> = BTreeMap::new();
    for &k in &targets {
        if let Some(n) = ident_at(t, k) {
            *sets.entry(n).or_default() += 1;
        }
    }
    let mut tuple_names: BTreeSet<&str> = BTreeSet::new();
    for d in &ds {
        if is_punct(t.get(d.at + 1), "=") || is_punct(t.get(d.at + 1), ":") {
            *sets.entry(d.name.as_str()).or_default() += u64::from(d.init.is_some());
        } else {
            tuple_names.insert(d.name.as_str());
        }
    }
    let mut n = 0;
    for d in &ds {
        let Some((s, e)) = d.init else { continue };
        let init = &t[s..e];
        let constant = match init {
            [Tok::Num(_)] => true,
            [Tok::Ident(b)] => b == "false" || b == "true",
            [
                Tok::Ident(r),
                Tok::Punct("::"),
                Tok::Ident(nw),
                Tok::Punct("("),
                Tok::Num(_),
                Tok::Punct(")"),
            ] => r == "Ref" && nw == "new",
            _ => false,
        };
        if constant {
            let next = (d.end + 1..t.len())
                .find(|&k| ident_at(t, k) == Some(d.name.as_str()) && !is_punct(t.get(k - 1), "."));
            // Written, not read: a plain `=` (or a tuple's) whose right
            // side doesn't read it, or a new declaration.
            let written = |k: usize| {
                let compound = matches!(t.get(k + 1), Some(Tok::Punct("+=" | "-=" | "|=")))
                    || (matches!(t.get(k + 1), Some(Tok::Punct(p)) if !matches!(*p, "," | ")" | "="))
                        && is_punct(t.get(k + 2), "="));
                let rhs_reads = stmt_end(t, k + 1)
                    .is_some_and(|e| (k + 1..e).any(|m| ident_at(t, m) == Some(d.name.as_str())));
                targets.contains(&k) && !compound && !rhs_reads
            };
            if let Some(k) = next
                && (written(k) || declared_at.contains(&k))
            {
                n += 1;
            }
            continue;
        }
        // A copy of a local set at most once.
        if let [Tok::Ident(b)] = init
            && b != &d.name
            && b.starts_with(|c: char| c.is_ascii_lowercase())
            && b != "true"
            && b != "false"
            && (sets.contains_key(b.as_str()) || tuple_names.contains(b.as_str()))
            && sets.get(b.as_str()).copied().unwrap_or(0) <= 1
            && !tuple_names.contains(d.name.as_str())
        {
            n += 1;
        }
    }
    n
}

/// The parameters of a signature: the text between its first `(` and
/// the `)` matching it, split at top-level commas.
fn params(head: &str) -> Option<Vec<String>> {
    let open = head.find('(')?;
    let mut depth = 0;
    let mut cur = String::new();
    let mut out = Vec::new();
    for c in head[open..].chars() {
        match c {
            '(' | '[' | '<' => {
                depth += 1;
                if depth == 1 {
                    continue;
                }
            }
            ')' | ']' | '>' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    out.push(cur.trim().to_string());
                    return Some(out.into_iter().filter(|p| !p.is_empty()).collect());
                }
            }
            ',' if depth == 1 => {
                out.push(cur.trim().to_string());
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    None
}

/// A C parameter's name: the one after a `(*` (a function pointer), or
/// the last of two words or more (an array's `[…]` left off); `None` for
/// `void` or a type alone.
fn c_param_name(p: &str) -> Option<String> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    if let Some((_, r)) = p.split_once("(*") {
        let n: String = r.trim_start().chars().take_while(|&c| word(c)).collect();
        return (!n.is_empty()).then_some(n);
    }
    let p = p.split('[').next().unwrap_or(p);
    let words: Vec<&str> = p
        .split(|c: char| !word(c))
        .filter(|w| !w.is_empty())
        .collect();
    (words.len() >= 2).then(|| words[words.len() - 1].to_string())
}

/// The register-like parameter names: `r0`-`r3`, a wrapper's `a0`-`a3`,
/// and `_` or `_x` (a parameter left unnamed).
fn reg_like(p: &str) -> bool {
    p == "_"
        || p.starts_with('_')
        || matches!(p, "r0" | "r1" | "r2" | "r3" | "a0" | "a1" | "a2" | "a3")
}

/// `reg_params`: of a lift signature `rust` (its `fn` line), the
/// parameters at the places where C's head `c` names one that the lift
/// names after a register or leaves `_` (a wrapper's `a: [u32; 4]`
/// counts each of C's), and the values it gives back beyond C's (none
/// for `void`, two for a 64-bit type, one otherwise). `g` and the stack
/// word after it aren't C's.
pub fn reg_params(rust: &str, c: &str) -> u64 {
    let (Some(rp), Some(cp)) = (params(rust), params(c)) else {
        return 0;
    };
    // The new lifter's have `g` last, and no stack word.
    let rp: &[String] = match rp.as_slice() {
        [all @ .., g] if g == "g: &mut Game" => all,
        [g, _, all @ ..] if g.starts_with("g:") => all,
        [_, all @ ..] => all,
        [] => &[],
    };
    let named: Vec<bool> = cp.iter().map(|p| c_param_name(p).is_some()).collect();
    let mut n = 0;
    for (i, p) in rp.iter().enumerate() {
        let (name, ty) = p.split_once(':').unwrap_or((p, ""));
        let name = name.trim().trim_start_matches("mut ").trim();
        if name == "a" && ty.trim().starts_with('[') {
            n += named.iter().filter(|&&x| x).count() as u64;
            break;
        }
        if named.get(i).copied().unwrap_or(false) && reg_like(name) {
            n += 1;
        }
    }
    // The values given back.
    let sig = rust.split(" {").next().unwrap_or(rust);
    let ret = sig.rsplit_once(") -> ").map(|(_, r)| r.trim());
    // C's return type: the head's words before the name.
    let c_head = c.split('(').next().unwrap_or("");
    let c_ret = c_head
        .trim_end()
        .trim_end_matches(|ch: char| ch.is_alphanumeric() || ch == '_');
    let c_k = if c_ret.split_whitespace().last() == Some("void") {
        0
    } else if c_ret.contains("64") && !c_ret.contains('*') {
        2
    } else {
        1
    };
    if let Some(k) = ret.and_then(crate::returned) {
        n += k.saturating_sub(c_k);
    }
    n
}

/// A Rust match arm's pattern holding `t[i]`: walking out over numbers,
/// `|`, `..`/`..=`, from a `{`, `,` or `}` to a `=>` (or an `if` guard).
pub fn in_arm(t: &[Tok], i: usize) -> bool {
    let pat = |x: &Tok| matches!(x, Tok::Num(_) | Tok::Punct("|" | "." | "=" | "-"));
    let mut a = i;
    while a > 0 && pat(&t[a - 1]) {
        a -= 1;
    }
    let mut b = i;
    while b + 1 < t.len() && pat(&t[b + 1]) {
        b += 1;
    }
    let before = a.checked_sub(1).and_then(|k| t.get(k));
    (before.is_none() || is_punct(before, "{") || is_punct(before, ",") || is_punct(before, "}"))
        && (is_punct(t.get(b + 1), "=>") || is_ident(t.get(b + 1), "if"))
}

const COMPARE: [&str; 6] = ["==", "!=", "<", ">", "<=", ">="];

/// Calls whose numbers aren't a reader's: memory and cell accessors,
/// constructors, a sign extension's width, a shift's.
const NOT_CALLS: [&str; 23] = [
    "ld8", "ld16", "ld32", "st8", "st16", "st32", "new", "to", "idx", "rix", "Some", "Ok", "Err",
    "sext", "zext", "shl", "shr", "at", "if", "while", "for", "switch", "sizeof",
];

/// `unnamed_numbers`: numbers other than 0 and 1 (and code addresses) in
/// a compare, a match arm (C's `case`), a call's arguments (a free
/// function's, not a method's or an accessor's) and a `return`.
pub fn unnamed_numbers(t: &[Tok], rust: bool) -> u64 {
    let mut n = 0;
    for (i, x) in t.iter().enumerate() {
        let Tok::Num(s) = x else { continue };
        let Some(v) = num_value(s) else { continue };
        if v <= 1 || is_code_addr(s) {
            continue;
        }
        let prev = i.checked_sub(1).and_then(|k| t.get(k));
        let next = t.get(i + 1);
        let cmp = COMPARE.iter().any(|c| is_punct(prev, c))
            || ["==", "!=", "<=", ">="].iter().any(|c| is_punct(next, c));
        let arm = if rust {
            in_arm(t, i)
        } else {
            is_ident(prev, "case")
        };
        let ret = is_ident(prev, "return")
            || (is_punct(prev, "(")
                && i >= 3
                && is_ident(t.get(i - 2), "Ok")
                && is_ident(t.get(i - 3), "return"));
        let arg = (is_punct(prev, "(") || is_punct(prev, ","))
            && (is_punct(next, ",") || is_punct(next, ")"))
            && call_of(t, i).is_some_and(|f| !NOT_CALLS.contains(&f));
        if cmp || arm || ret || arg {
            n += 1;
        }
    }
    n
}

/// The free function whose call's arguments hold `t[i]`: the name before
/// the enclosing `(`, not a method's (after a `.`).
fn call_of(t: &[Tok], i: usize) -> Option<&str> {
    let mut depth = 0;
    for k in (0..i).rev() {
        match &t[k] {
            Tok::Punct(")" | "]") => depth += 1,
            Tok::Punct("[") => depth -= 1,
            Tok::Punct("(") => {
                if depth == 0 {
                    let f = ident_at(t, k.checked_sub(1)?)?;
                    let dot = k >= 2 && is_punct(t.get(k - 2), ".");
                    return (!dot).then_some(f);
                }
                depth -= 1;
            }
            Tok::Punct(";" | "{" | "}") => return None,
            _ => {}
        }
    }
    None
}

/// `code_addr_values`: code addresses as values, not match arms: a
/// Thumb address (a ROM number with bit 0 set), and any ROM number put
/// in `r14` (a return address). C has none.
pub fn code_addr_values(t: &[Tok]) -> u64 {
    let mut n = 0;
    for (i, x) in t.iter().enumerate() {
        let Tok::Num(s) = x else { continue };
        if !is_code_addr(s) || in_arm(t, i) {
            continue;
        }
        let thumb = num_value(s).is_some_and(|v| v & 1 == 1);
        let ret_addr = i >= 2 && is_punct(t.get(i - 1), "=") && is_ident(t.get(i - 2), "r14");
        if thumb || ret_addr {
            n += 1;
        }
    }
    n
}

/// `compiler_shapes`: loops tested at the bottom (a `loop` whose last
/// statement is a `break` or `continue`, or an `if` holding only one) and
/// range patterns in match arms; in C, `do` loops and `case A ... B`.
pub fn compiler_shapes(t: &[Tok], rust: bool) -> u64 {
    let mut n = 0;
    for (i, x) in t.iter().enumerate() {
        if rust {
            if is_ident(Some(x), "loop")
                && is_punct(t.get(i + 1), "{")
                && let Some(e) = matching(t, i + 1)
                && bottom_tested(t, i + 1, e)
            {
                n += 1;
            }
            if matches!(x, Tok::Num(_))
                && is_punct(t.get(i + 1), ".")
                && is_punct(t.get(i + 2), ".")
                && in_arm(t, i)
            {
                n += 1;
            }
        } else {
            if is_ident(Some(x), "do") {
                n += 1;
            }
            if matches!(x, Tok::Num(_))
                && is_punct(t.get(i + 1), ".")
                && is_punct(t.get(i + 2), ".")
                && is_punct(t.get(i + 3), ".")
            {
                n += 1;
            }
        }
    }
    n
}

/// The `}` matching the `{` at `t[o]`.
fn matching(t: &[Tok], o: usize) -> Option<usize> {
    let mut depth = 0;
    for (k, x) in t.iter().enumerate().skip(o) {
        match x {
            Tok::Punct("{") => depth += 1,
            Tok::Punct("}") => {
                depth -= 1;
                if depth == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether the block `t[o..=e]` ends in a `break`/`continue` statement,
/// or in a block holding only one.
fn bottom_tested(t: &[Tok], o: usize, e: usize) -> bool {
    let jump = |k: usize| {
        // `break ['l] [;]` ending at k.
        let mut k = k;
        if is_punct(t.get(k), ";") {
            k -= 1;
        }
        if matches!(t.get(k), Some(Tok::Label(_))) {
            k -= 1;
        }
        matches!(t.get(k), Some(Tok::Ident(w)) if w == "break" || w == "continue").then_some(k)
    };
    let last = e - 1;
    if last <= o {
        return false;
    }
    if jump(last).is_some() {
        return true;
    }
    // `if c { break; }` last.
    is_punct(t.get(last), "}") && jump(last - 1).is_some_and(|k| is_punct(t.get(k - 1), "{"))
}

/// A name as both languages spell it: lower case, no `_`s (the lift's
/// `hp_ev` is C's `hpEV`).
pub fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

/// The C source files' lines, by the path the lift's line notes give
/// (`src/pokemon.c`).
pub type Sources = BTreeMap<String, Vec<String>>;

/// The C statement starting at line `n` (1-based) of `lines`: it and the
/// lines after it up to one ending a statement (`;`, `{`, `}`, `)`), six
/// at most.
fn c_statement(lines: &[String], n: usize) -> String {
    let mut out = String::new();
    for l in lines.iter().skip(n.saturating_sub(1)).take(6) {
        out += l;
        out.push('\n');
        let e = l.trim_end();
        if e.ends_with(';') || e.ends_with('{') || e.ends_with('}') || e.ends_with(')') {
            break;
        }
    }
    out
}

/// `names_off_line`: in lift body `body`, the assignments to a local
/// named after one of `c_names` (normalised, [`norm`]) under a `//
/// file:N` note whose C statement at line N ([`c_statement`]) never
/// mentions that name: a name kept on a register past its variable's
/// life. Register names aren't counted.
pub fn names_off_line(body: &str, c_names: &BTreeSet<String>, src: &Sources) -> u64 {
    let mut n = 0;
    let mut here: Option<(String, usize)> = None;
    for l in body.lines() {
        if codegen::native::is_line_note(l) {
            let s = l.trim()[3..].to_string();
            here = s
                .rsplit_once(':')
                .and_then(|(f, k)| Some((f.to_string(), k.parse().ok()?)));
            continue;
        }
        let Some((file, line)) = &here else { continue };
        let Some(lines) = src.get(file) else { continue };
        let t = crate::leftovers::tokens(l, true);
        let mut names = Vec::new();
        if is_ident(t.first(), "let") {
            let j = 1 + usize::from(is_ident(t.get(1), "mut"));
            if let Some(Tok::Ident(x)) = t.get(j) {
                names.push(x.as_str());
            }
        } else if let Some(Tok::Ident(x)) = t.first()
            && (is_punct(t.get(1), "=") || matches!(t.get(1), Some(Tok::Punct("+=" | "-=" | "|="))))
        {
            // A parameter moved in from its register (`mon = r0;`) is
            // where C has it.
            let moved_in = matches!(&t[2..], [Tok::Ident(r), Tok::Punct(";")] if matches!(r.as_str(), "r0" | "r1" | "r2" | "r3"));
            if !moved_in {
                names.push(x.as_str());
            }
        }
        // The C statement's words, read once a name needs them.
        let mut stmt: Option<BTreeSet<String>> = None;
        for x in names {
            if is_reg_name(x) || !c_names.contains(&norm(x)) {
                continue;
            }
            let words = stmt.get_or_insert_with(|| {
                c_statement(lines, *line)
                    .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .filter(|w| !w.is_empty())
                    .map(norm)
                    .collect()
            });
            if !words.contains(&norm(x)) {
                n += 1;
            }
        }
    }
    n
}

/// The names a C function declares: its parameters' (from head `c`) and
/// its body's locals, normalised ([`norm`]).
pub fn c_names(head: &str, body: &str) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = params(head)
        .unwrap_or_default()
        .iter()
        .filter_map(|p| c_param_name(p))
        .map(|n| norm(&n))
        .collect();
    let t = crate::leftovers::tokens(body, false);
    for i in 0..t.len() {
        if let Some((at, _)) = c_decl(&t, i)
            && let Some(n) = ident_at(&t, at)
        {
            out.insert(norm(n));
        }
    }
    // `u32 a, b, c;`: the names after the first.
    for (i, x) in t.iter().enumerate() {
        if let Tok::Ident(n) = x
            && is_punct(t.get(i.wrapping_sub(1)), ",")
            && (is_punct(t.get(i + 1), ",") || is_punct(t.get(i + 1), ";"))
        {
            out.insert(norm(n));
        }
    }
    out
}

/// `stack_slots`: the memory calls ([`crate::leftovers::MEM_CALLS`],
/// at their name's index) whose address starts with `r13`, `sp` or a
/// local holding one of them or one plus or minus a number (`let v7: u32
/// = r13.wrapping_add(0x4);`), in the order the body sets them.
pub fn stack_calls(t: &[Tok]) -> BTreeSet<usize> {
    let mut s: BTreeSet<&str> = ["r13", "sp"].into_iter().collect();
    let mut out = BTreeSet::new();
    for i in 0..t.len() {
        if let Some(f) = ident_at(t, i)
            && crate::leftovers::MEM_CALLS.contains(&f)
            && is_punct(t.get(i + 1), "(")
            && is_ident(t.get(i + 2), "g")
            && is_punct(t.get(i + 3), ",")
            && ident_at(t, i + 4).is_some_and(|a| s.contains(a))
        {
            out.insert(i);
        }
        if !is_punct(t.get(i), "=") {
            continue;
        }
        // The name set: a `let`'s, or the one before the `=`.
        let mut st = i;
        while st > 0 && !matches!(&t[st - 1], Tok::Punct(";" | "{" | "}")) {
            st -= 1;
        }
        let name = if is_ident(t.get(st), "let") {
            ident_at(t, st + 1 + usize::from(is_ident(t.get(st + 1), "mut")))
        } else if i >= 2 && is_punct(t.get(i - 2), ".") {
            None
        } else {
            ident_at(t, i - 1)
        };
        let Some(name) = name else { continue };
        if name == "r13" || name == "sp" {
            continue;
        }
        let rhs = match stmt_end(t, i + 1) {
            Some(e) => &t[i + 1..e],
            None => &[][..],
        };
        let of_stack = match rhs {
            [Tok::Ident(b)] => s.contains(b.as_str()),
            [
                Tok::Ident(b),
                Tok::Punct("."),
                Tok::Ident(w),
                Tok::Punct("("),
                Tok::Num(_),
                Tok::Punct(")"),
            ] => s.contains(b.as_str()) && (w == "wrapping_add" || w == "wrapping_sub"),
            _ => false,
        };
        if of_stack {
            s.insert(name);
        } else {
            s.remove(name);
        }
    }
    out
}
