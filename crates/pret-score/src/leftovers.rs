//! Machine leftovers, counted per function against pret's C for the same
//! function (readable/leftover-counts; the `readable` finish line's
//! yardstick, docs/factory.md, Goal). Each [`Kind`] is counted the same
//! way in the lift's printed Rust and in the decomp's C, over a token
//! stream with comments and strings taken out ([`tokens`]); a function's
//! leftover of a kind is the lift's count less the C's, none below 0. Only
//! functions printed under a name the decomp defines once are counted.
//!
//! The kinds, as counted (Rust / C):
//! - `reg_locals`: distinct register-named locals, `r0`-`r12` and `vN`
//!   (the same names in C, which has none).
//! - `sp_arith`: `r13` and `sp` read in arithmetic (next to `+`, `-` or a
//!   `wrapping_add`/`wrapping_sub`), and `bank_sp` calls.
//! - `raw_addr`: loads and stores by raw or hand-built address: every
//!   memory call ([`MEM_CALLS`]) but a stack slot's, and every
//!   `x.u16(8)` of the new lifter's ([`AT_OFFSET`]), where C names a
//!   field or an element; every typed `Ref` made from address arithmetic
//!   (`Ref::<t::Sprite>::new(r5.wrapping_add(0x2020638))`, [`hand_built`];
//!   readable/index-fold), where C indexes; a struct read as bytes
//!   ([`byte_view`]); and a ROM blob indexed (`ROM_082FA8CC[rix(…)]`,
//!   where C names the table); in C, a cast of a number or an
//!   all-capitals name to a pointer (`*(vu16 *)BG_PLTT`).
//! - `labels`: labelled blocks and loops (`'a: {`) and `break 'a` /
//!   `continue 'a`; in C, labels and `goto`s.
//! - `code_matches`: match arms on code addresses, a number in ROM
//!   (`0x08000000`-`0x09ffffff`, the Thumb bit either way) followed by
//!   `=>` or `|` (C has none).
//! - `ptr_copies`: a local bound to another under a new name, `let a = b;`
//!   (`b` a lower-case name, with or without a type); in C, a pointer
//!   declared from another, `T *a = b;`.
//! - `casts`: `as` casts; in C, `(type)` casts (a primitive or a
//!   `struct`/`union`/`enum` type, or any name with a `*`), `sizeof`'s
//!   left out.
//! - `wrong_types` (readable/register-split): distinct locals the lift
//!   declares under a name the C function's body declares too, as a
//!   pointer (a `Ref`) where C's is an integer ([`wrong_types`]; the C
//!   side 0).
//! - `untyped_ptrs`: the other way round, an integer where C's is a
//!   pointer: a pointer's type the lift didn't recover.
//!
//! And the kinds june's read of ten Emerald functions asked for
//! (readable/score-new-kinds; [`crate::kinds`]):
//! - `decl_then_assign`: a local declared with a constant (`let mut n:
//!   u32 = 0;`, `Ref::new(0)`, an entry tuple's `0u32`) and written
//!   again before it's read; and a copy `let a = b;` of a local set at
//!   most once (`mon_copy`, `v14 = v9`; `ptr_copies` counts these too).
//!   C the same, `T x = 0;`.
//! - `reg_params` (C 0): parameters named `r0`-`r3`, `a0`-`a3` or `_`
//!   where C names one (a wrapper's `a: [u32; 4]`, each of C's), and
//!   results beyond C's (`(u32, u32)` for `void`: two).
//! - `stack_slots` (C 0): memory calls at `r13`/`sp` or a local holding
//!   it plus a number, taken out of `raw_addr`.
//! - `names_off_line` (C 0): assignments to a local named after a C
//!   variable (case and `_` aside: `hp_ev` is `hpEV`) under a `//
//!   file:N` note whose C statement at N never names it.
//! - `unnamed_numbers`: numbers but 0 and 1 (and code addresses) in
//!   compares, match arms (C's `case`), a free function's arguments and
//!   `return`s.
//! - `code_addr_values` (C 0): Thumb code addresses as values (not arms:
//!   those are `code_matches`'), and ROM numbers put in `r14`.
//! - `compiler_shapes`: `loop`s tested at the bottom and range arms; in
//!   C, `do` loops and `case A ... B`.
//! - `extra_nesting`: maximum control-flow depth, including switch/match
//!   arms and labelled blocks, with an else-if chain at one level.

use crate::kinds;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How many kinds are counted.
pub const N: usize = 17;

/// The kinds counted, in the order printed.
pub const KINDS: [&str; N] = [
    "reg_locals",
    "sp_arith",
    "raw_addr",
    "labels",
    "code_matches",
    "ptr_copies",
    "casts",
    "wrong_types",
    "untyped_ptrs",
    "decl_then_assign",
    "reg_params",
    "stack_slots",
    "names_off_line",
    "unnamed_numbers",
    "code_addr_values",
    "compiler_shapes",
    "extra_nesting",
];

/// What each kind is, for the table.
pub const KIND_LABELS: [&str; N] = [
    "register-named locals",
    "sp arithmetic, bank_sp",
    "loads/stores by raw/built address",
    "labelled blocks and breaks",
    "matches on code addresses",
    "pointer copies",
    "casts",
    "pointers where C's is an integer",
    "integers where C's is a pointer",
    "set before read, copies of a fixed local",
    "register-named params, extra results",
    "loads/stores at r13 + K",
    "C names held off their C lines",
    "unnamed numbers",
    "code addresses as values",
    "bottom-tested loops, range arms",
    "extra levels of control flow",
];

/// The lift's loads and stores by address (the prelude's `ld32(g, a)`,
/// and a lent frame's `l.ld32(k, f)`): a typed access prints none.
pub const MEM_CALLS: [&str; 6] = ["ld8", "ld16", "ld32", "st8", "st16", "st32"];

/// What the new lifter prints to get at so many bytes from an address,
/// `x.u16(8)`: where C has a field or an element.
pub const AT_OFFSET: [&str; 6] = ["u8", "u16", "u32", "i8", "i16", "i32"];

/// One kind's counts, both sides.
pub type Counts = [u64; N];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tok {
    Ident(String),
    Num(String),
    /// A Rust label or lifetime, without its `'`.
    Label(String),
    Punct(&'static str),
    Other(char),
}

const PUNCT2: [&str; 14] = [
    "=>", "->", "::", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "<<", ">>", "|=",
];
const PUNCT1: &str = "{}()[];,:.=+-*/%&|^!~<>?#@$";

/// `src`'s tokens, comments (`//`, `/* */`) and string and character
/// literals left out. `rust` reads `'a` as a label; in C it's a
/// character.
pub fn tokens(src: &str, rust: bool) -> Vec<Tok> {
    let b: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i < b.len() && !(b[i] == '*' && b.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i += 2;
        } else if c == '"' {
            i += 1;
            while i < b.len() && b[i] != '"' {
                i += if b[i] == '\\' { 2 } else { 1 };
            }
            i += 1;
        } else if c == '\'' {
            // A Rust label: `'name` not closed by a `'` straight after.
            let mut j = i + 1;
            while j < b.len() && (b[j].is_alphanumeric() || b[j] == '_') {
                j += 1;
            }
            if rust && j > i + 1 && b.get(j) != Some(&'\'') {
                out.push(Tok::Label(b[i + 1..j].iter().collect()));
                i = j;
            } else {
                i += 1;
                while i < b.len() && b[i] != '\'' {
                    i += if b[i] == '\\' { 2 } else { 1 };
                }
                i += 1;
            }
        } else if c.is_alphabetic() || c == '_' {
            let s = i;
            while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_') {
                i += 1;
            }
            out.push(Tok::Ident(b[s..i].iter().collect()));
        } else if c.is_ascii_digit() {
            let s = i;
            while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_') {
                i += 1;
            }
            out.push(Tok::Num(b[s..i].iter().collect()));
        } else {
            let two: String = b[i..(i + 2).min(b.len())].iter().collect();
            if let Some(p) = PUNCT2.iter().find(|p| **p == two) {
                out.push(Tok::Punct(p));
                i += 2;
            } else if let Some(k) = PUNCT1.find(c) {
                out.push(Tok::Punct(&PUNCT1[k..k + 1]));
                i += 1;
            } else {
                out.push(Tok::Other(c));
                i += 1;
            }
        }
    }
    out
}

pub(crate) fn is_ident(t: Option<&Tok>, s: &str) -> bool {
    matches!(t, Some(Tok::Ident(i)) if i == s)
}

pub(crate) fn is_punct(t: Option<&Tok>, s: &str) -> bool {
    matches!(t, Some(Tok::Punct(p)) if *p == s)
}

/// `r0`-`r12` or `v` and digits.
pub fn is_reg_name(s: &str) -> bool {
    if let Some(d) = s.strip_prefix('r') {
        return !d.is_empty()
            && d.len() <= 2
            && d.bytes().all(|b| b.is_ascii_digit())
            && d.parse::<u32>().is_ok_and(|n| n <= 12)
            && (d.len() == 1 || !d.starts_with('0'));
    }
    s.strip_prefix('v')
        .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

pub(crate) fn num_value(s: &str) -> Option<u64> {
    let s = s.replace('_', "");
    let s =
        s.trim_end_matches(|c: char| c.is_ascii_alphabetic() && c != 'x' && !c.is_ascii_hexdigit());
    let s = ["u32", "u16", "u8", "i32", "u64", "usize"]
        .iter()
        .find_map(|t| s.strip_suffix(t))
        .unwrap_or(s);
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(h, 16).ok()
    } else {
        s.parse().ok()
    }
}

pub(crate) fn is_code_addr(s: &str) -> bool {
    num_value(s).is_some_and(|v| (0x0800_0000..0x0a00_0000).contains(&v))
}

pub(crate) const C_TYPES: [&str; 23] = [
    "u8", "u16", "u32", "u64", "s8", "s16", "s32", "s64", "vu8", "vu16", "vu32", "vs8", "vs16",
    "vs32", "bool8", "bool16", "bool32", "int", "char", "short", "long", "unsigned", "void",
];

/// The counts of one function's body, Rust (`rust`) or C.
pub fn count(body: &str, rust: bool) -> Counts {
    let t = tokens(body, rust);
    let mut c = [0u64; N];
    let mut regs = std::collections::BTreeSet::new();
    let stack = if rust {
        kinds::stack_calls(&t)
    } else {
        Default::default()
    };
    for (i, tok) in t.iter().enumerate() {
        let prev = i.checked_sub(1).and_then(|p| t.get(p));
        let next = t.get(i + 1);
        match tok {
            Tok::Ident(s) => {
                if is_reg_name(s) && !is_punct(prev, ".") {
                    regs.insert(s.as_str());
                }
                if s == "bank_sp" && is_punct(next, "(") {
                    c[1] += 1;
                }
                if (s == "r13" || s == "sp") && !is_punct(prev, ".") {
                    let arith = |x: Option<&Tok>| {
                        is_punct(x, "+")
                            || is_punct(x, "-")
                            || is_punct(x, "+=")
                            || is_punct(x, "-=")
                    };
                    let wrapping = is_punct(next, ".")
                        && matches!(t.get(i + 2), Some(Tok::Ident(w)) if w == "wrapping_add" || w == "wrapping_sub");
                    if arith(prev) || arith(next) || wrapping {
                        c[1] += 1;
                    }
                }
                if stack.contains(&i) {
                    c[11] += 1;
                } else if rust && MEM_CALLS.contains(&s.as_str()) && is_punct(next, "(") {
                    c[2] += 1;
                }
                if rust
                    && AT_OFFSET.contains(&s.as_str())
                    && is_punct(prev, ".")
                    && is_punct(next, "(")
                {
                    c[2] += 1;
                }
                if rust && s == "Ref" && (hand_built(&t, i) || byte_view(&t, i)) {
                    c[2] += 1;
                }
                if rust && is_rom_blob(s) && is_punct(next, "[") {
                    c[2] += 1;
                }
                if !rust && s == "goto" {
                    c[3] += 1;
                }
                if (rust && (s == "break" || s == "continue"))
                    && matches!(next, Some(Tok::Label(_)))
                {
                    c[3] += 1;
                }
                if rust && s == "let" {
                    // let [mut] a [: T] = b;
                    let mut j = i + 1;
                    if is_ident(t.get(j), "mut") {
                        j += 1;
                    }
                    if matches!(t.get(j), Some(Tok::Ident(_))) {
                        j += 1;
                        if is_punct(t.get(j), ":") {
                            while j < t.len()
                                && !is_punct(t.get(j), "=")
                                && !is_punct(t.get(j), ";")
                            {
                                j += 1;
                            }
                        }
                        if is_punct(t.get(j), "=")
                            && matches!(t.get(j + 1), Some(Tok::Ident(b)) if b.starts_with(|c: char| c.is_ascii_lowercase()) && b != "true" && b != "false")
                            && is_punct(t.get(j + 2), ";")
                        {
                            c[5] += 1;
                        }
                    }
                }
                if rust && s == "as" && matches!(next, Some(Tok::Ident(_))) {
                    c[6] += 1;
                }
            }
            Tok::Label(_) if rust && is_punct(next, ":") => c[3] += 1,
            Tok::Num(n)
                if rust && is_code_addr(n) && (is_punct(next, "=>") || is_punct(next, "|")) =>
            {
                c[4] += 1
            }
            Tok::Punct("(") if !rust => {
                if let Some((end, ptr)) = c_cast(&t, i)
                    && !is_ident(prev, "sizeof")
                {
                    c[6] += 1;
                    let raw = match t.get(end + 1) {
                        Some(Tok::Num(_)) => true,
                        Some(Tok::Ident(n)) => {
                            n.bytes()
                                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                                && n.bytes().any(|b| b.is_ascii_uppercase())
                        }
                        _ => false,
                    };
                    if ptr && raw {
                        c[2] += 1;
                    }
                }
            }
            Tok::Punct(":") if !rust => {
                // A label: `name:` starting a statement (after `;`, `{` or `}`).
                let before = i.checked_sub(2).and_then(|p| t.get(p));
                if let Some(Tok::Ident(n)) = prev
                    && n != "default"
                    && (before.is_none()
                        || is_punct(before, ";")
                        || is_punct(before, "{")
                        || is_punct(before, "}"))
                {
                    c[3] += 1;
                }
            }
            Tok::Punct("*") if !rust => {
                // T *a = b;  (T a name, the `*`s after it)
                let mut j = i;
                while is_punct(t.get(j), "*") {
                    j += 1;
                }
                let before = i.checked_sub(1).and_then(|p| t.get(p));
                let decl = matches!(before, Some(Tok::Ident(_)))
                    && i.checked_sub(2).and_then(|p| t.get(p)).is_none_or(|x| {
                        is_punct(Some(x), ";")
                            || is_punct(Some(x), "{")
                            || is_punct(Some(x), "}")
                            || matches!(x, Tok::Ident(_))
                    });
                if decl
                    && matches!(t.get(j), Some(Tok::Ident(_)))
                    && is_punct(t.get(j + 1), "=")
                    && matches!(t.get(j + 2), Some(Tok::Ident(b)) if b.starts_with(|c: char| c.is_ascii_lowercase()))
                    && is_punct(t.get(j + 3), ";")
                    && !is_punct(t.get(i - 1), "*")
                {
                    c[5] += 1;
                }
            }
            _ => {}
        }
    }
    c[0] = regs.len() as u64;
    c[9] = kinds::decl_then_assign(&t, rust);
    c[13] = kinds::unnamed_numbers(&t, rust);
    if rust {
        c[14] = kinds::code_addr_values(&t);
    }
    c[15] = kinds::compiler_shapes(&t, rust);
    c[16] = if rust {
        crate::nesting::rust_depth(body)
    } else {
        crate::nesting::c_depth(body, &t)
    };
    c
}

/// A ROM blob's name, `ROM_` and eight hex digits: indexed
/// (`ROM_082FA8CC[rix(…)]`), a table C names (`gBitTable`).
fn is_rom_blob(s: &str) -> bool {
    s.strip_prefix("ROM_")
        .is_some_and(|h| h.len() == 8 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Whether the `Ref` at `t[i]` reads a struct as bytes:
/// `Ref::<[u8; N]>::to(…)` (an address cast to a byte array), or
/// `Ref::<[u8; N]>::new(…)` indexed by a number (`.idx(26)`, a field's
/// offset). A byte array C indexes by a variable isn't.
pub fn byte_view(t: &[Tok], i: usize) -> bool {
    let head = [
        Tok::Ident("Ref".into()),
        Tok::Punct("::"),
        Tok::Punct("<"),
        Tok::Punct("["),
        Tok::Ident("u8".into()),
        Tok::Punct(";"),
    ];
    if t.len() < i + 12 || t[i..i + 6] != head || !matches!(t[i + 6], Tok::Num(_)) {
        return false;
    }
    if !(is_punct(t.get(i + 7), "]")
        && is_punct(t.get(i + 8), ">")
        && is_punct(t.get(i + 9), "::")
        && is_punct(t.get(i + 11), "("))
    {
        return false;
    }
    if is_ident(t.get(i + 10), "to") {
        return true;
    }
    if !is_ident(t.get(i + 10), "new") {
        return false;
    }
    // The `)` closing `new(`, then `.idx(<number>)`.
    let mut depth = 0;
    for k in i + 11..t.len() {
        match &t[k] {
            Tok::Punct("(") => depth += 1,
            Tok::Punct(")") => {
                depth -= 1;
                if depth == 0 {
                    return is_punct(t.get(k + 1), ".")
                        && is_ident(t.get(k + 2), "idx")
                        && is_punct(t.get(k + 3), "(")
                        && matches!(t.get(k + 4), Some(Tok::Num(_)))
                        && is_punct(t.get(k + 5), ")");
                }
            }
            _ => {}
        }
    }
    false
}

/// Whether each local a body declares is a pointer, by name: Rust's
/// `let [mut] x: T` (a `Ref`, `Lent` or `Ptr`, or an array, a pointer; a
/// `Local` or `Arr`, a stack object as C's `struct Bitmap rect;` is, left out;
/// another type not) and the names of a tuple's `let (mut a, b) =
/// (s.r[0], …)` (the entries' register words, not); C's declarations
/// starting a statement, `T [*…] x` followed by `;`, `=`, `,` or `[`
/// (a `*` or a `[`, a pointer), the first declarator only. A name
/// declared both ways is in both sets.
fn declared(body: &str, rust: bool) -> BTreeMap<String, (bool, bool)> {
    let t = tokens(body, rust);
    let mut out: BTreeMap<String, (bool, bool)> = BTreeMap::new();
    let mut put = |n: &str, ptr: bool| {
        let e = out.entry(n.to_string()).or_insert((false, false));
        if ptr {
            e.0 = true;
        } else {
            e.1 = true;
        }
    };
    for i in 0..t.len() {
        if rust {
            if !is_ident(t.get(i), "let") {
                continue;
            }
            let mut j = i + 1;
            if is_ident(t.get(j), "mut") {
                j += 1;
            }
            match t.get(j) {
                Some(Tok::Ident(n)) if is_punct(t.get(j + 1), ":") => {
                    let ptr = match t.get(j + 2) {
                        // A stack object: C's struct or array itself,
                        // neither (readable/stack-slot-locals).
                        Some(Tok::Ident(ty)) if ty == "Local" || ty == "Arr" => continue,
                        Some(Tok::Ident(ty)) => ["Ref", "Lent", "Ptr"].contains(&ty.as_str()),
                        Some(Tok::Punct("[")) => true,
                        _ => continue,
                    };
                    // The same in the new lifter's print, by its address.
                    let end = (j..t.len()).find(|&k| is_punct(t.get(k), ";"));
                    let init = (j..end.unwrap_or(j)).find(|&k| is_punct(t.get(k), "="));
                    let on_stack = init.is_some_and(|k| {
                        is_ident(t.get(k + 1), "g") && is_ident(t.get(k + 3), "local")
                    });
                    if !on_stack {
                        put(n, ptr);
                    }
                }
                Some(Tok::Punct("(")) => {
                    // The entries' tuple of register words.
                    let mut k = j + 1;
                    let mut names = Vec::new();
                    while let Some(x) = t.get(k) {
                        match x {
                            Tok::Ident(m) if m == "mut" => {}
                            Tok::Ident(n) => names.push(n.clone()),
                            Tok::Punct(",") => {}
                            Tok::Punct(")") => break,
                            _ => {
                                names.clear();
                                break;
                            }
                        }
                        k += 1;
                    }
                    let words = is_punct(t.get(k + 1), "=")
                        && is_punct(t.get(k + 2), "(")
                        && matches!(t.get(k + 3), Some(Tok::Ident(s)) if s == "s")
                            | matches!(t.get(k + 3), Some(Tok::Num(_)));
                    if words {
                        for n in names {
                            put(&n, false);
                        }
                    }
                }
                _ => {}
            }
        } else {
            let start = i == 0
                || is_punct(t.get(i - 1), ";")
                || is_punct(t.get(i - 1), "{")
                || is_punct(t.get(i - 1), "}");
            if !start {
                continue;
            }
            let mut j = i;
            let mut typed = false;
            let mut idents = 0usize;
            while let Some(Tok::Ident(n)) = t.get(j) {
                match n.as_str() {
                    "const" | "volatile" | "static" | "register" | "unsigned" | "signed" => {}
                    "struct" | "union" | "enum" => typed = true,
                    "return" | "goto" | "case" | "else" | "do" | "sizeof" => {
                        idents = 0;
                        break;
                    }
                    n if C_TYPES.contains(&n) => {
                        typed = true;
                        idents += 1;
                    }
                    _ => idents += 1,
                }
                j += 1;
            }
            // Type names, then the declarator's name: at least two words,
            // or one and `*`s.
            if idents == 0 {
                continue;
            }
            let mut stars = 0;
            while is_punct(t.get(j), "*") {
                stars += 1;
                j += 1;
            }
            let (name_at, ty_words) = if stars > 0 {
                (j, idents)
            } else {
                (j - 1, idents.saturating_sub(1))
            };
            if ty_words == 0 && !typed {
                continue;
            }
            if stars > 0 && !matches!(t.get(j), Some(Tok::Ident(_))) {
                continue;
            }
            let Some(Tok::Ident(n)) = t.get(name_at) else {
                continue;
            };
            let after = name_at + 1;
            let arr = is_punct(t.get(after), "[");
            let ends = is_punct(t.get(after), ";")
                || is_punct(t.get(after), "=")
                || is_punct(t.get(after), ",")
                || arr;
            if ends && !C_TYPES.contains(&n.as_str()) {
                put(n, stars > 0 || arr);
            }
        }
    }
    out
}

/// The locals lift body `rust` declares as a pointer where C body `c`
/// declares the same name as an integer, and those it declares an
/// integer where C's is a pointer ([`declared`]). A name C declares both
/// ways is left out.
pub fn wrong_types(rust: &str, c: &str) -> (u64, u64) {
    let r = declared(rust, true);
    let c = declared(c, false);
    let mut out = (0, 0);
    for (n, &(rp, ri)) in &r {
        let Some(&(cp, ci)) = c.get(n) else {
            continue;
        };
        if cp == ci {
            continue;
        }
        out.0 += u64::from(ci && rp);
        out.1 += u64::from(cp && ri);
    }
    out
}

/// Whether the `Ref` at `t[i]` is made from address arithmetic:
/// `Ref[::<T>]::new(a)` or `Ref[::<T>]::to(a, k)` with a `wrapping_add`,
/// `wrapping_sub`, `wrapping_mul`, shift or `*` in `a` (a named
/// constant's `(gTasks + 0x8)` isn't arithmetic the code does).
pub fn hand_built(t: &[Tok], i: usize) -> bool {
    let mut j = i + 1;
    if !is_punct(t.get(j), "::") {
        return false;
    }
    j += 1;
    if is_punct(t.get(j), "<") {
        // The turbofish's type: to its matching `>` (`>>` closes two).
        let mut depth = 0i32;
        while let Some(x) = t.get(j) {
            match x {
                Tok::Punct("<") => depth += 1,
                Tok::Punct(">") => depth -= 1,
                Tok::Punct(">>") => depth -= 2,
                _ => {}
            }
            j += 1;
            if depth <= 0 {
                break;
            }
        }
        if !is_punct(t.get(j), "::") {
            return false;
        }
        j += 1;
    }
    let to = is_ident(t.get(j), "to");
    if !(to || is_ident(t.get(j), "new")) || !is_punct(t.get(j + 1), "(") {
        return false;
    }
    let mut depth = 0;
    for x in &t[j + 1..] {
        match x {
            Tok::Punct("(") => depth += 1,
            Tok::Punct(")") => {
                depth -= 1;
                if depth == 0 {
                    return false;
                }
            }
            Tok::Punct(",") if to && depth == 1 => return false,
            Tok::Punct("<<" | ">>" | "*") => return true,
            Tok::Ident(w)
                if matches!(w.as_str(), "wrapping_add" | "wrapping_sub" | "wrapping_mul") =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// A C cast starting at `t[i]`'s `(`: where its `)` is and whether it
/// casts to a pointer; `None` when it isn't one.
fn c_cast(t: &[Tok], i: usize) -> Option<(usize, bool)> {
    let mut j = i + 1;
    let mut tagged = false;
    let mut known = false;
    let mut names = 0;
    while let Some(Tok::Ident(n)) = t.get(j) {
        match n.as_str() {
            "const" | "volatile" => {}
            "struct" | "union" | "enum" => tagged = true,
            n if C_TYPES.contains(&n) => {
                known = true;
                names += 1;
            }
            _ => names += 1,
        }
        j += 1;
    }
    if names == 0 {
        return None;
    }
    let mut stars = 0;
    while is_punct(t.get(j), "*") {
        stars += 1;
        j += 1;
    }
    if !is_punct(t.get(j), ")") {
        return None;
    }
    if stars == 0 && !known && !tagged {
        return None;
    }
    if names > 1 && !known && !tagged {
        return None;
    }
    // An operand follows.
    let ok = match t.get(j + 1) {
        Some(Tok::Ident(_) | Tok::Num(_)) => true,
        Some(Tok::Punct(p)) => ["(", "*", "&", "-", "~", "!"].contains(p),
        _ => false,
    };
    ok.then_some((j, stars > 0))
}

/// The functions defined in a C file: name and body (from the `{` to the
/// `}` closing it at column 0). A definition starts at column 0 with a
/// line holding the name and its `(`, not ending in `;`.
pub fn c_functions(src: &str) -> Vec<(String, String)> {
    c_definitions(src, "")
        .into_iter()
        .map(|f| (f.name, f.body))
        .collect()
}

/// One function, either side: its name, its head (the lift's `fn` line;
/// C's lines before its `{`), its body, and (C's) the file it's in as the
/// lift's line notes give it (`src/pokemon.c`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Func {
    pub name: String,
    pub head: String,
    pub body: String,
    pub file: String,
}

impl Func {
    /// A function with no head and no file.
    pub fn body(name: &str, body: &str) -> Func {
        Func {
            name: name.into(),
            body: body.into(),
            ..Func::default()
        }
    }
}

/// The functions defined in C file `file`'s text `src`, as
/// [`c_functions`] finds them, with their heads.
pub fn c_definitions(src: &str, file: &str) -> Vec<Func> {
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        let start = !l.is_empty()
            && !l.starts_with(|c: char| {
                c.is_whitespace() || c == '#' || c == '/' || c == '}' || c == '{' || c == '*'
            })
            && l.contains('(')
            && !l.trim_end().ends_with(';')
            && !l.contains('=');
        if !start {
            i += 1;
            continue;
        }
        let head = &l[..l.find('(').unwrap()];
        let name = head
            .rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
            .next()
            .unwrap_or("");
        // Its `{` at column 0 within a few lines (a prototype spread over
        // lines), or ending this one.
        let mut j = i;
        let mut open = None;
        while j < lines.len() && j < i + 8 {
            if lines[j] == "{" || (j == i && l.trim_end().ends_with('{')) {
                open = Some(j);
                break;
            }
            if lines[j].trim_end().ends_with(';') {
                break;
            }
            j += 1;
        }
        let Some(o) = open else {
            i += 1;
            continue;
        };
        let Some(close) = (o + 1..lines.len()).find(|&k| lines[k].starts_with('}')) else {
            break;
        };
        if !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit()) {
            out.push(Func {
                name: name.to_string(),
                head: if o == i {
                    l.to_string()
                } else {
                    lines[i..o].join("\n")
                },
                body: lines[o..=close].join("\n"),
                file: file.to_string(),
            });
        }
        i = close + 1;
    }
    out
}

/// One function's leftovers of one kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Worst {
    pub name: String,
    pub lift: u64,
    pub c: u64,
}

impl Worst {
    pub fn left(&self) -> u64 {
        self.lift.saturating_sub(self.c)
    }
}

/// One kind's numbers over a game's functions.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KindScore {
    /// Leftovers, every function's.
    pub total: u64,
    /// Functions with any.
    pub fns_with: u64,
    pub median: f64,
    pub p90: f64,
    /// The [`crate::WORST`] most, most first (ties by name).
    pub worst: Vec<Worst>,
}

/// A game's leftovers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Leftovers {
    /// Functions counted: printed under a name the decomp defines once.
    pub functions: u64,
    /// By kind ([`KINDS`]).
    pub kinds: BTreeMap<String, KindScore>,
}

/// The `p`th percentile of sorted `v`, by nearest rank (0 for none).
fn percentile(v: &[u64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let k = ((p * v.len() as f64).ceil() as usize).clamp(1, v.len());
    v[k - 1] as f64
}

fn median(v: &[u64]) -> f64 {
    let n = v.len();
    match n {
        0 => 0.0,
        _ if n % 2 == 1 => v[n / 2] as f64,
        _ => (v[n / 2 - 1] + v[n / 2]) as f64 / 2.0,
    }
}

/// The leftovers of the lift's functions against the decomp's (`c`, a
/// name defined twice left out of both), with the C files' lines `src`
/// for `names_off_line`.
pub fn score(lift: &[Func], c: &[Func], src: &kinds::Sources) -> Leftovers {
    let mut cmap: BTreeMap<&str, Option<&Func>> = BTreeMap::new();
    for f in c {
        cmap.entry(f.name.as_str())
            .and_modify(|v| *v = None)
            .or_insert(Some(f));
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut rows: Vec<(String, Counts, Counts)> = Vec::new();
    for f in lift {
        let Some(Some(cf)) = cmap.get(f.name.as_str()) else {
            continue;
        };
        if !seen.insert(f.name.as_str()) {
            continue;
        }
        let (b, cb) = (&f.body, &cf.body);
        let mut l = count(b, true);
        (l[7], l[8]) = wrong_types(b, cb);
        l[10] = kinds::reg_params(&f.head, &cf.head);
        l[12] = kinds::names_off_line(b, &kinds::c_names(&cf.head, cb), src);
        rows.push((f.name.clone(), l, count(cb, false)));
    }
    let mut out = Leftovers {
        functions: rows.len() as u64,
        kinds: BTreeMap::new(),
    };
    for (k, kind) in KINDS.iter().enumerate() {
        let mut w: Vec<Worst> = rows
            .iter()
            .map(|(n, l, c)| Worst {
                name: n.clone(),
                lift: l[k],
                c: c[k],
            })
            .collect();
        let mut v: Vec<u64> = w.iter().map(Worst::left).collect();
        v.sort_unstable();
        w.sort_by(|a, b| b.left().cmp(&a.left()).then_with(|| a.name.cmp(&b.name)));
        w.retain(|x| x.left() > 0);
        let fns_with = w.len() as u64;
        w.truncate(crate::WORST);
        out.kinds.insert(
            kind.to_string(),
            KindScore {
                total: v.iter().sum(),
                fns_with,
                median: median(&v),
                p90: percentile(&v, 0.9),
                worst: w,
            },
        );
    }
    out
}
