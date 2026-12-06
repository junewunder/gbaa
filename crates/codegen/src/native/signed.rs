//! Values compared signed declared `i32` (unit `native/lift-signed-values`).
//! Stage A computes in
//! `u32`, so a value C keeps in an `int` prints `(v as i32)` at each
//! signed compare. Where declaring it `i32` saves more casts than it adds,
//! this pass does: a pass over a function's printed text, after the names
//! and the `Ref` bindings ([`super::ref_binds`]), like those.
//!
//! The variables are the `let w: u32 = e;` of the text, and its register
//! locals (unit `readable/lift-signed-registers`): a `let mut w: u32 = e;`,
//! a name of the entries' tuple given a `u32` (`let (mut r4, mut i) =
//! (s.r[4], 0u32);`, its value `s.r[4] as i32` or `0i32`), and a `u32`
//! parameter of the body's function, bound again as `i32` after the
//! entries (`let mut r0: i32 = r0 as i32;`, its `mut` dropped from the
//! signature: a cast and a line, so it costs two). A `mut` one's every
//! plain assignment `w = e;` is another right side; one written any other
//! way (`(a, w) = …`, `[w, a] = …`, `w += 1`, `&mut w`, an assignment its own `;`
//! doesn't end) or read in a format string stays `u32`. Declared `i32`,
//! each of its uses prints as:
//!
//! - `w as i32` (in parentheses or not): `w`, a cast fewer;
//! - `w.wrapping_add(k) as i32` (or `_sub`, `k` a literal): the sum in
//!   `i32`, `w.wrapping_add(k')` (`k'` the same bits as an `i32` literal),
//!   a cast fewer;
//! - `w as T`, `T` `u8`, `i8`, `u16`, `i16` or `u32`: as it is (the
//!   cast keeps the same bits of an `i32` as of a `u32`);
//! - `w == k` or `w != k` (`k` a literal, the compare's whole operand):
//!   `k` as an `i32` literal (`v1 == -1`);
//! - a copy into another variable (`let x: u32 = w;`, `x = w;`), or it
//!   plus a literal (`i = i.wrapping_add(1);`, a loop's step): as it is
//!   where both are `i32` (the literal as an `i32` one), else the cast
//!   between them;
//! - anything else: `(w as u32)`, a cast more (`w as u32` where nothing
//!   binds tighter around it: an argument, a right side).
//!
//! A variable shifted right (`w >> 3`) or compared unsigned (`w < v2`,
//! `w >= 0x10u32`) stays `u32` whatever it would save: it is a `u32` by
//! what it does.
//!
//! Each right side `e` becomes `e as i32`, which costs nothing where `e`
//! ends in a cast at least 32 bits wide (`x as i16 as u32` is `x as i16 as
//! i32`, [`casts::cast`]) or is a literal, saves one where `e` is an `i32`
//! made `u32` (`((x as i32) >> 16) as u32` is `(x as i32) >> 16`), and
//! adds one otherwise. Which variables are `i32` is the choice of least
//! casts over the function: costs on each variable, and one on each copy
//! between two whose types differ, a minimum cut.
//!
//! A load of a whole signed C word (an `s32` or `int` field, unit
//! `readable/lift-signed-loads`) comes to this pass marked ([`MARK`]):
//! as a right side, `i32` costs nothing there, `g.val(p)` (the field as C
//! reads it); everywhere else, and where its let stays `u32`, it prints
//! `g.get(p)` as any load ([`unmark`]).
//!
//! Of the entries' text, which the printer keeps two copies of
//! ([`super::Entries`]), only the end they share (the tuple) may change:
//! a variable whose edit would change the rest stays `u32` ([`sign_in`]).
//! `GBAA_SIGNED_WHY=1` prints to stderr why each variable read signed
//! stays `u32`: pinned (by what it does) or what it would cost.
//!
//! **Each rewrite keeps every bit**: an `i32` and a `u32` of the same bits
//! convert to each other by `as`, wrapping sums are the same bits in
//! either, and each use reads the type it read before.

use super::casts;
use super::ref_binds::{self, Keep};
use super::value_names::{Tok, tokens};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// How the printer marks a load of a signed C word, `g.get(` otherwise:
/// never left in the text ([`unmark`]), so no lifted crate builds with it.
pub const MARK: &str = "g.sget(";

/// `text` with each marked load ([`MARK`]) a plain `g.get(…)`.
pub fn unmark(text: &str) -> String {
    text.replace(MARK, "g.get(")
}

/// What a use of a variable costs once it is `i32`, and its text then.
#[derive(Debug)]
enum Use {
    /// `w as i32` (the bytes it spans, parentheses included): `w`.
    Signed(usize, usize),
    /// `w.wrapping_op(k) as i32` (its bytes): the sum in `i32`.
    Sum(usize, usize, String),
    /// A cast that reads the same bits of either type: as it is.
    Same,
    /// `w == k` or `w != k` (`k` a literal: its bytes): `k` as an `i32`.
    Eq(usize, usize, String),
    /// The whole of a value given to another variable, or it plus a
    /// literal (an [`Edge`]).
    Copy,
    /// Anything else: the word's bytes and whether it needs parentheses.
    Other(usize, usize, bool),
}

/// One variable: a `let w: u32 = e;`, a `let mut w: u32 = e;`, or a name
/// of a tuple `let (mut r4, mut r5) = (s.r[4], 0u32);`, with its plain
/// assignments (`w = e;`) where it is `mut`.
#[derive(Debug)]
struct Var {
    name: String,
    /// The `u32` type's bytes (`None` in a tuple, typed by its value).
    ty: Option<(usize, usize)>,
    mutable: bool,
    /// Each value it is given: its bytes, and whether it is a tuple's.
    defs: Vec<((usize, usize), bool)>,
    /// A parameter: bound again as `i32` where it is (`let r0: i32 = r0
    /// as i32;`), its `mut` (the bytes to its name) dropped.
    param: Option<Option<(usize, usize)>>,
    uses: Vec<Use>,
}

/// A value given to a variable that is another variable, or one plus a
/// literal: `dst = src;` or `dst = src.wrapping_add(k);`.
#[derive(Debug)]
struct Edge {
    src: usize,
    dst: usize,
    /// The value's bytes.
    span: (usize, usize),
    /// `wrapping_add` or `wrapping_sub`, and `k`.
    sum: Option<(String, u32)>,
}

/// A tuple's value as `i32`, and the casts that adds: a literal keeps its
/// suffix (`0u32` is `0i32`), anything else (`s.r[4]`) is cast.
fn tuple_i32(e: &str) -> (String, i32) {
    let t = e.trim();
    match int_lit(t) {
        Some(k) if let Some(a) = address(k) => (a, 1),
        Some(k) => {
            let l = lit_i32(k);
            match l.starts_with("i32::") {
                true => (l, 0),
                false => (format!("{l}i32"), 0),
            }
        }
        None => (format!("{} as i32", operand(t)), 1),
    }
}

/// A tuple's value this pass may type: a `u32` literal or a register of
/// the entry's `Regs` (`s.r[4]`).
fn tuple_u32(e: &str) -> bool {
    let t = e.trim();
    (t.ends_with("u32") && int_lit(t).is_some())
        || t.strip_prefix("s.r[")
            .and_then(|r| r.strip_suffix(']'))
            .is_some_and(|n| n.parse::<u8>().is_ok())
}

/// The right side as `i32`, and the casts that adds (-1 to 1).
fn rhs_i32(e: &str) -> (String, i32) {
    let r = rhs_rw(e);
    (r.text(e), r.cost)
}

/// A right side's rewrite as `i32`: what goes before and after the bytes
/// of it that stay (`core`, in `e`), so that an edit inside those (a use
/// of another variable) still applies; and the casts it adds.
struct Rw {
    pre: String,
    core: (usize, usize),
    post: String,
    cost: i32,
}

impl Rw {
    fn text(&self, e: &str) -> String {
        format!("{}{}{}", self.pre, &e[self.core.0..self.core.1], self.post)
    }

    /// The edits of `span` (whose text is `e`) that make it so, and the
    /// variables they are for.
    fn edits(&self, span: (usize, usize), v: usize) -> [(usize, usize, String, Vec<usize>); 2] {
        let (a, b) = (span.0 + self.core.0, span.0 + self.core.1);
        [
            (span.0, a, self.pre.clone(), vec![v]),
            (b, span.1, self.post.clone(), vec![v]),
        ]
    }
}

/// Where `part` (a slice of `e`) is in it.
fn at(e: &str, part: &str) -> (usize, usize) {
    let s = part.as_ptr() as usize - e.as_ptr() as usize;
    (s, s + part.len())
}

fn rhs_rw(e: &str) -> Rw {
    let t = e.trim();
    let keep = |part: &str, pre: &str, post: &str, cost: i32| Rw {
        pre: pre.to_string(),
        core: at(e, part),
        post: post.to_string(),
        cost,
    };
    let whole = |text: String, cost: i32| Rw {
        pre: text,
        core: (0, 0),
        post: String::new(),
        cost,
    };
    if super::value_names::one_call(t, MARK) {
        return keep(&t[MARK.len()..], "g.val(", "", 0);
    }
    if let Some(k) = int_lit(t) {
        if let Some(a) = address(k) {
            return whole(a, 1);
        }
        return whole(lit_i32(k), 0);
    }
    if let Some((a, ty)) = casts::top_cast(t)
        && matches!(ty, "u32" | "i32" | "u64" | "i64")
    {
        if casts::is_i32(a) {
            return keep(casts::unwrap(a), "", "", -1);
        }
        return keep(casts::source(t, "i32"), "", " as i32", 0);
    }
    if casts::is_i32(t) {
        return keep(t, "", "", 0);
    }
    match operand(t).len() == t.len() {
        true => keep(t, "", " as i32", 1),
        false => keep(t, "(", ") as i32", 1),
    }
}

/// `e` as an operand of `as`: in parentheses unless it is one term.
fn operand(e: &str) -> String {
    let one = match syn::parse_str::<syn::Expr>(e) {
        Ok(x) => matches!(
            x,
            syn::Expr::Path(_)
                | syn::Expr::Call(_)
                | syn::Expr::MethodCall(_)
                | syn::Expr::Field(_)
                | syn::Expr::Index(_)
                | syn::Expr::Paren(_)
                | syn::Expr::Lit(_)
                | syn::Expr::Macro(_)
        ),
        Err(_) => false,
    };
    if one { e.to_string() } else { format!("({e})") }
}

/// An integer literal's value (`0x10`, `16`, `0x10u32`).
fn int_lit(t: &str) -> Option<u32> {
    let t = t.strip_suffix("u32").unwrap_or(t);
    match t.strip_prefix("0x") {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => t.parse().ok(),
    }
}

/// An address the names pass may name ([`super::named`], a `u32`
/// literal it reads) as `i32`: the literal cast.
fn address(k: u32) -> Option<String> {
    super::named::addressable(k).then(|| format!("{k:#x}u32 as i32"))
}

/// The `i32` literal of `k`'s bits.
fn lit_i32(k: u32) -> String {
    match k as i32 {
        i32::MIN => "i32::MIN".to_string(),
        v => casts::literal(v as i64),
    }
}

const SAME: [&str; 5] = ["u8", "i8", "u16", "i16", "u32"];

/// `text` (one function's printed text) with its variables that save
/// casts as `i32` declared so, and how many there are. `None` where it
/// can't tell how the text binds its names.
pub fn sign(text: &str) -> Option<(String, usize)> {
    sign_in(text, None).map(|(t, n, _)| (t, n))
}

/// [`sign_in`]'s result: the text, how many variables went `i32`, and
/// where the entries' tracked bytes went.
pub type Signed = (String, usize, Option<(usize, usize)>);

/// [`sign`], leaving `keep.frozen` as it is (a variable whose edit would
/// change it stays `u32`) and giving where `keep.track` went: the
/// entries' bytes, of which the printer keeps two copies
/// ([`super::Entries`]) and only their common end (the register locals'
/// tuple) may change.
pub fn sign_in(text: &str, keep: Option<Keep>) -> Option<Signed> {
    let toks = tokens(text)?;
    let after = keep.map_or(0, |k| k.track.1);
    let word = |i: usize| match toks.get(i) {
        Some(&(Tok::Word(s, e), _)) => Some(&text[s..e]),
        _ => None,
    };
    let punct = |i: usize, c: u8| matches!(toks.get(i), Some(&(Tok::Punct(p), _)) if p == c);
    let start = |i: usize| toks.get(i).map_or(text.len(), |t| t.1);
    let end = |i: usize| match toks.get(i) {
        Some(&(Tok::Word(_, e), _)) => e,
        Some(&(_, s)) => s + 1,
        None => text.len(),
    };
    // A statement starts at token `i`.
    let stmt = |i: usize| i == 0 || punct(i - 1, b';') || punct(i - 1, b'{') || punct(i - 1, b'}');
    // An assignment's `=` at token `i` (not `==`, `<=`, `!=`, `=>`).
    let assign = |i: usize| punct(i, b'=') && !punct(i + 1, b'=') && !punct(i + 1, b'>');
    // Names bound or written some way this pass doesn't follow: left
    // alone. A closure's or a `for`'s, one assigned with others
    // (`(a, w) = …`, `[w, a] = …`), by an operator (`w += 4`, `w >>= 1`) or lent
    // (`&mut w`).
    let mut poisoned: BTreeSet<&str> = BTreeSet::new();
    for i in 0..toks.len() {
        let Some(w) = word(i) else {
            if stmt(i) && (punct(i, b'(') || punct(i, b'[')) {
                let mut depth = 0i32;
                let mut j = i;
                while j < toks.len() {
                    match toks[j].0 {
                        Tok::Punct(b'(' | b'[' | b'{') => depth += 1,
                        Tok::Punct(b')' | b']' | b'}') => depth -= 1,
                        _ => {}
                    }
                    if depth == 0 {
                        break;
                    }
                    j += 1;
                }
                if assign(j + 1) {
                    poisoned.extend((i..j).filter_map(word));
                }
            }
            continue;
        };
        let op = |k: usize| b"+-*/%^|&".iter().any(|&c| punct(k, c));
        let shift = |k: usize| {
            (punct(k, b'>') && punct(k + 1, b'>')) || (punct(k, b'<') && punct(k + 1, b'<'))
        };
        if (i > 0 && word(i - 1) == Some("for"))
            || (i > 1 && word(i - 1) == Some("mut") && word(i - 2) == Some("for"))
            || (i > 0 && punct(i - 1, b'|') && (punct(i + 1, b'|') || punct(i + 1, b',')))
            || (i > 1 && word(i - 1) == Some("mut") && punct(i - 2, b'&'))
            || (op(i + 1) && assign(i + 2))
            || (shift(i + 1) && assign(i + 3))
        {
            poisoned.insert(w);
        }
    }
    // A name read in a format string (`"{r0}"`), which this pass can't
    // see: its type would change what it prints.
    for i in 0..toks.len() {
        if let Some(w) = word(i)
            && (text.contains(&format!("{{{w}}}")) || text.contains(&format!("{{{w}:")))
        {
            poisoned.insert(w);
        }
    }
    let mut vars: Vec<Var> = Vec::new();
    // The body's function: the last `fn` before `after` (the entries'
    // end), else the first; its `u32` parameters are variables from
    // token `rebind` (the line after its `{`, or `after` if that is
    // later), where they are bound again.
    let fns: Vec<usize> = (0..toks.len())
        .filter(|&i| word(i) == Some("fn") && word(i + 1).is_some() && punct(i + 2, b'('))
        .collect();
    let body_fn = fns
        .iter()
        .rev()
        .find(|&&i| start(i) < after)
        .or(fns.first())
        .copied();
    let mut params: Vec<(String, usize)> = Vec::new();
    let mut rebind = usize::MAX;
    let mut rebind_tok = usize::MAX;
    if let Some(f) = body_fn {
        let mut depth = 0i32;
        let mut close = f + 2;
        while close < toks.len() {
            match toks[close].0 {
                Tok::Punct(b'(' | b'[' | b'{') => depth += 1,
                Tok::Punct(b')' | b']' | b'}') => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
            close += 1;
        }
        let open = (close..toks.len()).find(|&k| punct(k, b'{'));
        if let Some(open) = open {
            let b = start(open) + 1;
            rebind = text[b..].find('\n').map_or(b, |n| b + n + 1);
            if rebind < after {
                rebind = after;
            }
            rebind_tok = (open..toks.len())
                .find(|&k| start(k) >= rebind)
                .unwrap_or(toks.len());
            let mut k = f + 3;
            while k < close {
                let m = word(k) == Some("mut");
                let n = k + usize::from(m);
                if let Some(name) = word(n)
                    && punct(n + 1, b':')
                    && word(n + 2) == Some("u32")
                    && (punct(n + 3, b',') || n + 3 == close)
                    && !poisoned.contains(name)
                {
                    vars.push(Var {
                        name: name.to_string(),
                        ty: None,
                        mutable: m,
                        defs: Vec::new(),
                        param: Some(m.then(|| (start(k), start(n)))),
                        uses: Vec::new(),
                    });
                    params.push((name.to_string(), vars.len() - 1));
                }
                // On to the next parameter.
                let mut d = 0i32;
                while k < close && !(d == 0 && punct(k, b',')) {
                    match toks[k].0 {
                        Tok::Punct(b'(' | b'[' | b'{' | b'<') => d += 1,
                        Tok::Punct(b')' | b']' | b'}' | b'>') => d -= 1,
                        _ => {}
                    }
                    k += 1;
                }
                k += 1;
            }
        }
    }
    // Each open brace group's bindings (`None`: a name bound otherwise,
    // which hides an outer variable of that name).
    let mut frames: Vec<Vec<(String, Option<usize>)>> = vec![Vec::new()];
    let mut pending: Vec<(String, Option<usize>, usize)> = Vec::new();
    // Each use: the variable and the word's token.
    let mut uses: Vec<(usize, usize)> = Vec::new();
    let mut pinned: BTreeSet<usize> = BTreeSet::new();
    // The `;` at the depth of token `k`, or `None` where its group closes
    // first.
    let semi = |k: usize| {
        let mut depth = 0i32;
        let mut m = k;
        while m < toks.len() {
            match toks[m].0 {
                Tok::Punct(b'{' | b'(' | b'[') => depth += 1,
                Tok::Punct(b'}' | b')' | b']') => {
                    depth -= 1;
                    if depth < 0 {
                        return None;
                    }
                }
                Tok::Punct(b';') if depth == 0 => return Some(m),
                _ => {}
            }
            m += 1;
        }
        None
    };
    let lookup = |frames: &[Vec<(String, Option<usize>)>], w: &str| {
        frames
            .iter()
            .rev()
            .find_map(|f| f.iter().rev().find(|(n, _)| n == w).map(|b| b.1))
    };
    let mut i = 0;
    while i < toks.len() {
        if i == rebind_tok {
            let f = frames.last_mut()?;
            f.extend(params.drain(..).map(|(n, v)| (n, Some(v))));
        }
        match toks[i].0 {
            Tok::Punct(b'{') => frames.push(Vec::new()),
            Tok::Punct(b'}') => {
                frames.pop()?;
                frames.first()?;
                let d = frames.len() - 1;
                if pending.iter().any(|p| p.2 > d) {
                    return None;
                }
            }
            Tok::Punct(b';') => {
                let d = frames.len() - 1;
                let (now, later): (Vec<_>, Vec<_>) = pending.drain(..).partition(|p| p.2 == d);
                pending = later;
                for (n, v, _) in now {
                    frames[d].push((n, v));
                }
            }
            Tok::Word(..) if word(i) == Some("let") => {
                let mut j = i + 1;
                let mutable = word(j) == Some("mut");
                if mutable {
                    j += 1;
                }
                let d = frames.len() - 1;
                if punct(j, b'(') || punct(j, b'[') {
                    // A tuple or an array: each name in it hides an outer
                    // one; a tuple of `mut` names given `u32`s, each a
                    // variable.
                    let mut k = j;
                    while k < toks.len() && !punct(k, b'=') {
                        k += 1;
                    }
                    let names = tuple_names(&toks, text, j, k);
                    let vals = names.as_ref().and_then(|_| tuple_vals(&toks, k + 1));
                    match (names, vals) {
                        (Some(ns), Some(vs)) if ns.len() == vs.len() => {
                            for ((n, m), v) in ns.into_iter().zip(vs) {
                                let typed =
                                    m && !poisoned.contains(n) && tuple_u32(&text[v.0..v.1]);
                                let x = typed.then(|| {
                                    vars.push(Var {
                                        name: n.to_string(),
                                        ty: None,
                                        mutable: true,
                                        defs: vec![(v, true)],
                                        param: None,
                                        uses: Vec::new(),
                                    });
                                    vars.len() - 1
                                });
                                pending.push((n.to_string(), x, d));
                            }
                        }
                        _ => {
                            for w in (j..k).filter_map(word).filter(|w| *w != "mut") {
                                pending.push((w.to_string(), None, d));
                            }
                        }
                    }
                    i = k;
                    continue;
                }
                let name = word(j)?;
                // Its right side: after the `=` to the `;` at its depth.
                let mut k = j + 1;
                while k < toks.len() && !punct(k, b'=') {
                    k += 1;
                }
                let m = semi(k + 1).unwrap_or(toks.len());
                let plain = punct(j + 1, b':')
                    && word(j + 2) == Some("u32")
                    && k == j + 3
                    && !poisoned.contains(name);
                let v = plain.then(|| {
                    vars.push(Var {
                        name: name.to_string(),
                        ty: Some((start(j + 2), end(j + 2))),
                        mutable,
                        defs: vec![((start(k + 1), start(m)), false)],
                        param: None,
                        uses: Vec::new(),
                    });
                    vars.len() - 1
                });
                pending.push((name.to_string(), v, d));
                // The right side reads names bound before it.
                i = k + 1;
                continue;
            }
            Tok::Word(..) if stmt(i) && assign(i + 1) => {
                // A plain assignment `w = e;`: another value of `w`.
                let w = word(i)?;
                if let Some(Some(v)) = lookup(&frames, w) {
                    match semi(i + 2) {
                        Some(m) if vars[v].mutable => {
                            vars[v].defs.push(((start(i + 2), start(m)), false));
                        }
                        _ => {
                            pinned.insert(v);
                        }
                    }
                }
                i += 2;
                continue;
            }
            Tok::Word(..) => {
                let w = word(i)?;
                let dot = i > 0 && punct(i - 1, b'.') && !(i > 1 && punct(i - 2, b'.'));
                let path = i > 0 && punct(i - 1, b':');
                // A field of a struct literal: `Regs { r0: x }`.
                let field = punct(i + 1, b':')
                    && !punct(i + 2, b':')
                    && i > 0
                    && (punct(i - 1, b'{') || punct(i - 1, b','));
                if !dot
                    && !path
                    && !field
                    && let Some(Some(v)) = lookup(&frames, w)
                {
                    uses.push((v, i));
                }
            }
            _ => {}
        }
        i += 1;
    }
    if !pending.is_empty() {
        return None;
    }
    // Each use's form.
    let rhs_of: BTreeMap<(usize, usize), usize> = vars
        .iter()
        .enumerate()
        .flat_map(|(n, v)| v.defs.iter().map(move |d| (d.0, n)))
        .collect();
    let mut edges: Vec<Edge> = Vec::new();
    // A compare's operand is the whole of what is next to it: nothing
    // binds tighter on either side (`a & w == 0` compares `a & w`).
    let whole_left = |i: usize| {
        i > 1
            && (punct(i - 1, b'(')
                || punct(i - 1, b',')
                || punct(i - 1, b'{')
                || (punct(i - 1, b'&') && punct(i - 2, b'&'))
                || (punct(i - 1, b'|') && punct(i - 2, b'|'))
                || (punct(i - 1, b'=') && !punct(i - 2, b'=') && !punct(i - 2, b'!')))
    };
    let whole_right = |i: usize| {
        punct(i, b')')
            || punct(i, b';')
            || punct(i, b',')
            || punct(i, b'{')
            || punct(i, b'}')
            || (punct(i, b'&') && punct(i + 1, b'&'))
            || (punct(i, b'|') && punct(i + 1, b'|'))
    };
    // A use shifted right (`w >> 3`) or an operand of `<`, `>`, `<=` or
    // `>=` without its `as i32`: a `u32` value by what it does, never typed
    // `i32` (`<<`, `->` and `=>` are not compares).
    let unsigned = |i: usize| {
        let after = punct(i + 1, b'>') || (punct(i + 1, b'<') && !punct(i + 2, b'<'));
        let before = i > 1
            && ((punct(i - 1, b'<') && !punct(i - 2, b'<'))
                || (punct(i - 1, b'>')
                    && !punct(i - 2, b'>')
                    && !punct(i - 2, b'-')
                    && !punct(i - 2, b'='))
                || (punct(i - 1, b'=')
                    && (punct(i - 2, b'<') || punct(i - 2, b'>'))
                    && !(i > 2 && (punct(i - 3, b'<') || punct(i - 3, b'>')))));
        after || before
    };
    for &(v, i) in &uses {
        let (s, e) = (start(i), end(i));
        let unary = i > 0
            && (punct(i - 1, b'!')
                || (punct(i - 1, b'&')
                    && !(i > 1 && matches!(toks[i - 2].0, Tok::Word(..)))
                    && !(i > 1 && (punct(i - 2, b')') || punct(i - 2, b']')))));
        // Parentheses that are only grouping: not a call's or an index's.
        let grouped = |a: usize, b: usize| {
            a > 0
                && punct(a, b'(')
                && punct(b, b')')
                && !(matches!(toks[a - 1].0, Tok::Word(..))
                    || punct(a - 1, b')')
                    || punct(a - 1, b']')
                    || punct(a - 1, b'>')
                    || punct(a - 1, b'!'))
        };
        let sum = punct(i + 1, b'.')
            && matches!(word(i + 2), Some("wrapping_add" | "wrapping_sub"))
            && punct(i + 3, b'(')
            && word(i + 4).and_then(int_lit).is_some()
            && punct(i + 5, b')');
        let u = if unary || i == 0 {
            Use::Other(s, e, true)
        } else if assign(i + 1) {
            // Written where this pass doesn't follow it.
            pinned.insert(v);
            Use::Other(s, e, true)
        } else if word(i + 1) == Some("as") && word(i + 2) == Some("i32") {
            match grouped(i - 1, i + 3) {
                true => Use::Signed(start(i - 1), end(i + 3)),
                false => Use::Signed(s, end(i + 2)),
            }
        } else if word(i + 1) == Some("as") && word(i + 2).is_some_and(|t| SAME.contains(&t)) {
            Use::Same
        } else if (punct(i + 1, b'=') || punct(i + 1, b'!'))
            && punct(i + 2, b'=')
            && let Some(k) = word(i + 3).and_then(int_lit)
            && whole_left(i)
            && whole_right(i + 4)
        {
            Use::Eq(start(i + 3), end(i + 3), lit_i32(k))
        } else if sum && word(i + 6) == Some("as") && word(i + 7) == Some("i32") {
            let op = word(i + 2).unwrap_or_default();
            let k = word(i + 4).and_then(int_lit).unwrap_or_default();
            let sum = format!("{}.{op}({})", vars[v].name, lit_i32(k));
            match grouped(i - 1, i + 8) {
                true => Use::Sum(start(i - 1), end(i + 8), sum),
                false => Use::Sum(s, end(i + 7), sum),
            }
        } else if let Some(&c) = rhs_of.get(&(s, start(i + 1)))
            && text[s..start(i + 1)].trim() == vars[v].name
        {
            edges.push(Edge {
                src: v,
                dst: c,
                span: (s, start(i + 1)),
                sum: None,
            });
            Use::Copy
        } else if sum && let Some(&c) = rhs_of.get(&(s, start(i + 6))) {
            let op = word(i + 2).unwrap_or_default().to_string();
            let k = word(i + 4).and_then(int_lit).unwrap_or_default();
            edges.push(Edge {
                src: v,
                dst: c,
                span: (s, start(i + 6)),
                sum: Some((op, k)),
            });
            Use::Copy
        } else {
            // `w as u32` binds tighter than anything around it but a
            // postfix or `<` (read as a type's generics).
            let bare = i > 1
                && (punct(i - 1, b'(')
                    || punct(i - 1, b',')
                    || punct(i - 1, b'{')
                    || punct(i - 1, b'[')
                    || word(i - 1) == Some("return")
                    || punct(i - 1, b'=') && !punct(i - 2, b'=') && !punct(i - 2, b'!'))
                && (punct(i + 1, b',')
                    || punct(i + 1, b')')
                    || punct(i + 1, b']')
                    || punct(i + 1, b';')
                    || punct(i + 1, b'}'));
            // Shifted right or compared unsigned: it stays `u32`.
            if unsigned(i) {
                pinned.insert(v);
            }
            Use::Other(s, e, !bare)
        };
        vars[v].uses.push(u);
    }
    // What each variable saves (negative) or costs as `i32`, and the copies.
    let n = vars.len();
    let mut cost = vec![0i32; n];
    let copies: Vec<(usize, usize)> = edges
        .iter()
        .filter(|e| e.src != e.dst)
        .map(|e| (e.src, e.dst))
        .collect();
    let copied: BTreeSet<(usize, usize)> = edges.iter().map(|e| e.span).collect();
    for (v, var) in vars.iter().enumerate() {
        for u in &var.uses {
            match u {
                Use::Signed(..) | Use::Sum(..) => cost[v] -= 1,
                Use::Same | Use::Eq(..) | Use::Copy => {}
                Use::Other(..) => cost[v] += 1,
            }
        }
        if var.param.is_some() {
            // Its cast, and the line that binds it again.
            cost[v] += 2;
        }
        for &(d, tuple) in &var.defs {
            if !copied.contains(&d) {
                let e = &text[d.0..d.1];
                cost[v] += if tuple { tuple_i32(e).1 } else { rhs_i32(e).1 };
            }
        }
    }
    loop {
        for &v in &pinned {
            // More than any saving in a function: on the sink side.
            cost[v] = 1 << 24;
        }
        let signed = min_cut(&cost, &copies);
        if std::env::var_os("GBAA_SIGNED_WHY").is_some() {
            let f = body_fn.and_then(|f| word(f + 1)).unwrap_or_default();
            why(f, &vars, &cost, &pinned, &signed, &poisoned, text);
        }
        if signed.is_empty() {
            return Some((unmark(text), 0, keep.map(|k| k.track)));
        }
        let edits = edits_of(text, &vars, &edges, &signed, rebind);
        // A variable whose edit changes the entries' frozen bytes stays
        // `u32` (and so does each it is copied to or from there).
        let frozen: BTreeSet<usize> = keep.map_or_else(BTreeSet::new, |k| {
            edits
                .iter()
                .filter(|e| ref_binds::touches(&(e.0, e.1, String::new()), k.frozen))
                .flat_map(|e| e.3.iter().copied())
                .collect()
        });
        if !frozen.is_empty() {
            let before = pinned.len();
            pinned.extend(frozen);
            if pinned.len() == before {
                return Some((unmark(text), 0, keep.map(|k| k.track)));
            }
            continue;
        }
        let mut edits: Vec<(usize, usize, String)> =
            edits.into_iter().map(|e| (e.0, e.1, e.2)).collect();
        edits.sort_by_key(|e| (e.0, e.1));
        // Two edits of one span: the text can't say which; leave the
        // function as it is.
        if edits.windows(2).any(|w| w[1].0 < w[0].1) {
            return Some((unmark(text), 0, keep.map(|k| k.track)));
        }
        let track = match keep {
            Some(k) => Some((
                ref_binds::moved(&edits, k.track.0, true)?,
                ref_binds::moved(&edits, k.track.1, false)?,
            )),
            None => None,
        };
        let mut out = String::with_capacity(text.len() + edits.len() * 8);
        let mut at = 0;
        for (s, e, t) in edits {
            out.push_str(&text[at..s]);
            out.push_str(&t);
            at = e;
        }
        out.push_str(&text[at..]);
        // The marks go after the track is found: [`unmark`] keeps no
        // length, so the entries' text (which holds none) moves by what
        // the marks before it lose.
        let lost = |p: usize| out[..p].matches(MARK).count() * (MARK.len() - "g.get(".len());
        let track = track.map(|(a, b)| (a - lost(a), b - lost(b)));
        return Some((unmark(&out), signed.len(), track));
    }
}

/// Why each variable read signed stays `u32` (`GBAA_SIGNED_WHY=1`), to
/// stderr: pinned, or what it would cost.
fn why(
    f: &str,
    vars: &[Var],
    cost: &[i32],
    pinned: &BTreeSet<usize>,
    signed: &BTreeSet<usize>,
    poisoned: &BTreeSet<&str>,
    text: &str,
) {
    for (v, var) in vars.iter().enumerate() {
        let reads = var
            .uses
            .iter()
            .filter(|u| matches!(u, Use::Signed(..) | Use::Sum(..)))
            .count();
        if reads == 0 || signed.contains(&v) {
            continue;
        }
        let others = var
            .uses
            .iter()
            .filter(|u| matches!(u, Use::Other(..)))
            .count();
        let state = if pinned.contains(&v) {
            "pinned".to_string()
        } else {
            format!("cost {}", cost[v])
        };
        eprintln!(
            "signed-why {} {state} reads {reads} others {others} defs {} mut {} in {f}",
            var.name,
            var.defs.len(),
            var.mutable
        );
    }
    for p in poisoned {
        let n = text.matches(&format!("{p} as i32")).count();
        if n > 0 {
            eprintln!("signed-why {p} poisoned reads {n} in {f}");
        }
    }
}

/// The edits that make `signed` `i32`: bytes, text, and the variables
/// each is for.
fn edits_of(
    text: &str,
    vars: &[Var],
    edges: &[Edge],
    signed: &BTreeSet<usize>,
    rebind: usize,
) -> Vec<(usize, usize, String, Vec<usize>)> {
    let mut edits = Vec::new();
    let copied: BTreeSet<(usize, usize)> = edges.iter().map(|e| e.span).collect();
    for &v in signed {
        let var = &vars[v];
        if let Some(ty) = var.ty {
            edits.push((ty.0, ty.1, "i32".to_string(), vec![v]));
        }
        if let Some(m) = var.param {
            if let Some((a, b)) = m {
                edits.push((a, b, String::new(), vec![v]));
            }
            let (n, m) = (&var.name, if m.is_some() { "mut " } else { "" });
            edits.push((
                rebind,
                rebind,
                format!("    let {m}{n}: i32 = {n} as i32;\n"),
                vec![v],
            ));
        }
        for &(d, tuple) in &var.defs {
            if copied.contains(&d) {
                continue;
            }
            let e = &text[d.0..d.1];
            match tuple {
                true => edits.push((d.0, d.1, tuple_i32(e).0, vec![v])),
                false => edits.extend(rhs_rw(e).edits(d, v)),
            }
        }
        for u in &var.uses {
            let (s, e, t) = match u {
                Use::Signed(s, e) => (*s, *e, var.name.clone()),
                Use::Sum(s, e, t) => (*s, *e, t.clone()),
                Use::Same | Use::Copy => continue,
                Use::Eq(s, e, k) => (*s, *e, k.clone()),
                Use::Other(s, e, true) => (*s, *e, format!("({} as u32)", var.name)),
                Use::Other(s, e, false) => (*s, *e, format!("{} as u32", var.name)),
            };
            edits.push((s, e, t, vec![v]));
        }
    }
    for g in edges {
        let (a, b) = (signed.contains(&g.src), signed.contains(&g.dst));
        let name = &vars[g.src].name;
        let e = text[g.span.0..g.span.1].trim();
        let t = match (a, b, &g.sum) {
            (false, false, _) | (true, true, None) => continue,
            (true, true, Some((op, k))) => format!("{name}.{op}({})", lit_i32(*k)),
            (false, true, _) => format!("{e} as i32"),
            (true, false, None) => format!("{name} as u32"),
            (true, false, Some(_)) => format!("({name} as u32){}", &e[name.len()..]),
        };
        edits.push((g.span.0, g.span.1, t, vec![g.src, g.dst]));
    }
    edits
}

/// A tuple pattern's names, tokens `j` (its `(`) to `k` (the `=`) and
/// whether each is `mut`: `None` unless it is only names.
fn tuple_names<'a>(
    toks: &[(Tok, usize)],
    text: &'a str,
    j: usize,
    k: usize,
) -> Option<Vec<(&'a str, bool)>> {
    let word = |i: usize| match toks.get(i) {
        Some(&(Tok::Word(s, e), _)) => Some(&text[s..e]),
        _ => None,
    };
    let punct = |i: usize, c: u8| matches!(toks.get(i), Some(&(Tok::Punct(p), _)) if p == c);
    if !punct(j, b'(') || k < j + 2 || !punct(k - 1, b')') {
        return None;
    }
    let mut out = Vec::new();
    let mut i = j + 1;
    while i < k - 1 {
        let m = word(i) == Some("mut");
        let n = word(i + usize::from(m))?;
        out.push((n, m));
        i += 1 + usize::from(m);
        if punct(i, b',') {
            i += 1;
        } else if i != k - 1 {
            return None;
        }
    }
    Some(out)
}

/// A tuple's values from token `j` (its `(`), each one's bytes, where a
/// `;` follows it: `None` otherwise.
fn tuple_vals(toks: &[(Tok, usize)], j: usize) -> Option<Vec<(usize, usize)>> {
    let punct = |i: usize, c: u8| matches!(toks.get(i), Some(&(Tok::Punct(p), _)) if p == c);
    let end = |i: usize| match toks[i].0 {
        Tok::Word(_, e) => e,
        Tok::Punct(_) => toks[i].1 + 1,
    };
    if !punct(j, b'(') {
        return None;
    }
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut from = j + 1;
    let mut i = j + 1;
    while i < toks.len() {
        match toks[i].0 {
            Tok::Punct(b'(' | b'[' | b'{') => depth += 1,
            Tok::Punct(b')') if depth == 0 => {
                if i > from {
                    out.push((toks[from].1, end(i - 1)));
                }
                return punct(i + 1, b';').then_some(out);
            }
            Tok::Punct(b')' | b']' | b'}') => depth -= 1,
            Tok::Punct(b',') if depth == 0 => {
                if i == from {
                    return None;
                }
                out.push((toks[from].1, end(i - 1)));
                from = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The variables to make `i32`: those on the source side of a minimum
/// cut, where a variable's `cost` is paid on the source side (its saving
/// on the sink side) and each copy costs 1 across it.
fn min_cut(cost: &[i32], copies: &[(usize, usize)]) -> BTreeSet<usize> {
    let n = cost.len();
    let (s, t) = (n, n + 1);
    let mut cap: Vec<BTreeMap<usize, i32>> = vec![BTreeMap::new(); n + 2];
    let add = |a: usize, b: usize, c: i32, cap: &mut Vec<BTreeMap<usize, i32>>| {
        *cap[a].entry(b).or_insert(0) += c;
        cap[b].entry(a).or_insert(0);
    };
    for (v, &c) in cost.iter().enumerate() {
        if c < 0 {
            add(s, v, -c, &mut cap);
        } else if c > 0 {
            add(v, t, c, &mut cap);
        }
    }
    for &(a, b) in copies {
        add(a, b, 1, &mut cap);
        add(b, a, 1, &mut cap);
    }
    // Augmenting paths, shortest first.
    loop {
        let mut prev = vec![usize::MAX; n + 2];
        prev[s] = s;
        let mut q = VecDeque::from([s]);
        while let Some(a) = q.pop_front() {
            for (&b, &c) in &cap[a] {
                if c > 0 && prev[b] == usize::MAX {
                    prev[b] = a;
                    q.push_back(b);
                }
            }
        }
        if prev[t] == usize::MAX {
            // The source side: what the residual reaches from it.
            return (0..n).filter(|&v| prev[v] != usize::MAX).collect();
        }
        let mut f = i32::MAX;
        let mut b = t;
        while b != s {
            let a = prev[b];
            f = f.min(cap[a][&b]);
            b = a;
        }
        let mut b = t;
        while b != s {
            let a = prev[b];
            *cap[a].get_mut(&b).unwrap() -= f;
            *cap[b].get_mut(&a).unwrap() += f;
            b = a;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: &str) -> String {
        sign(t).unwrap().0
    }

    #[test]
    fn a_value_compared_signed() {
        assert_eq!(
            s(
                "fn f() {\n    let v1: u32 = g.ram.x as i16 as u32;\n    let v2: bool = (v1 as i32) < 0;\n    let v3: bool = (v1 as i32) > 9;\n}\n"
            ),
            "fn f() {\n    let v1: i32 = g.ram.x as i16 as i32;\n    let v2: bool = v1 < 0;\n    let v3: bool = v1 > 9;\n}\n"
        );
    }

    #[test]
    fn other_uses_cast_back() {
        // One signed use, a cast-free def: worth it even with a narrow store.
        assert_eq!(
            s(
                "fn f() {\n    let v1: u32 = ld16(g, a) as i16 as u32;\n    g.ram.y = v1 as u16;\n    let c: bool = (v1 as i32) <= 3;\n}\n"
            ),
            "fn f() {\n    let v1: i32 = ld16(g, a) as i16 as i32;\n    g.ram.y = v1 as u16;\n    let c: bool = v1 <= 3;\n}\n"
        );
        // Two other uses outweigh one signed.
        let t = "fn f() {\n    let v1: u32 = r0;\n    h(g, v1);\n    let c: bool = (v1 as i32) <= 3;\n}\n";
        assert_eq!(s(t), t);
        // A tie stays `u32`.
        let t = "fn f() {\n    let v1: u32 = ld16(g, a) as i16 as u32;\n    h(g, v1);\n    let c: bool = (v1 as i32) <= 3;\n}\n";
        assert_eq!(s(t), t);
        assert_eq!(
            s(
                "fn f() {\n    let v1: u32 = ld16(g, a) as i16 as u32;\n    h(g, v1);\n    let c: bool = (v1 as i32) <= 3;\n    let d: bool = (v1 as i32) > 7;\n}\n"
            ),
            "fn f() {\n    let v1: i32 = ld16(g, a) as i16 as i32;\n    h(g, v1 as u32);\n    let c: bool = v1 <= 3;\n    let d: bool = v1 > 7;\n}\n"
        );
    }

    #[test]
    fn for_mut_binding_stays_u32() {
        // A `for` binds the name again; `for mut` too (not `for mut (r2 as u32)`).
        let t = "fn f() {\n    let (mut r4, mut r2) = (0u32, 0u32);\n    r2 = 63;\n    for mut r2 in 0_u32..3 {\n        let c: bool = (r2 as i32) < 0;\n        let d: bool = (r2 as i32) > 9;\n        r2 = r2.wrapping_sub(1);\n    }\n}\n";
        assert_eq!(s(t), t);
    }

    #[test]
    fn unsigned_uses_stay_u32() {
        // Two signed compares and a cast-free right side, but shifted right.
        let t = "fn f() {\n    let v1: u32 = ld16(g, a) as i16 as u32;\n    let c: bool = (v1 as i32) < 0;\n    let d: bool = (v1 as i32) > 9;\n    let e: u32 = v1 >> 4;\n}\n";
        assert_eq!(s(t), t);
        // Compared unsigned, on either side of each compare.
        for cmp in ["v1 < v2", "v2 > v1", "v1 >= 0x10u32", "v2 <= v1"] {
            let t = format!(
                "fn f() {{\n    let v2: u32 = r1;\n    let v1: u32 = ld16(g, a) as i16 as u32;\n    let c: bool = (v1 as i32) < 0;\n    let d: bool = (v1 as i32) > 9;\n    let e: bool = {cmp};\n}}\n"
            );
            assert_eq!(s(&t), t, "{cmp}");
        }
        // A shift left, a shift amount and a match arm are not.
        assert_eq!(
            s(
                "fn f() {\n    let v1: u32 = ld16(g, a) as i16 as u32;\n    let c: bool = (v1 as i32) < 0;\n    let d: bool = (v1 as i32) > 9;\n    let e: u32 = v1 << 4;\n}\n"
            ),
            "fn f() {\n    let v1: i32 = ld16(g, a) as i16 as i32;\n    let c: bool = v1 < 0;\n    let d: bool = v1 > 9;\n    let e: u32 = (v1 as u32) << 4;\n}\n"
        );
    }

    #[test]
    fn equalities() {
        assert_eq!(
            s(
                "fn f() {\n    let v1: u32 = ld16(g, a) as i16 as u32;\n    let c: bool = v1 == 0xffffffffu32 && (v1 as i32) < 9;\n    let d: bool = (q & v1 == 0x0u32);\n    let e: bool = (v1 as i32) > 2;\n}\n"
            ),
            "fn f() {\n    let v1: i32 = ld16(g, a) as i16 as i32;\n    let c: bool = v1 == -1 && v1 < 9;\n    let d: bool = (q & (v1 as u32) == 0x0u32);\n    let e: bool = v1 > 2;\n}\n"
        );
    }

    #[test]
    fn sums_and_shifts() {
        assert_eq!(
            s(
                "fn f() {\n    let v1: u32 = ((r0 as i32) >> 16) as u32;\n    let c: bool = (v1.wrapping_sub(0x1) as i32) < 0;\n}\n"
            ),
            "fn f() {\n    let v1: i32 = (r0 as i32) >> 16;\n    let c: bool = v1.wrapping_sub(1) < 0;\n}\n"
        );
        assert_eq!(
            s(
                "fn f() {\n    let v1: u32 = ((r0 as i32) >> 16) as u32;\n    let c: bool = (v1.wrapping_add(0xffffff00u32) as i32) < 0;\n}\n"
            ),
            "fn f() {\n    let v1: i32 = (r0 as i32) >> 16;\n    let c: bool = v1.wrapping_add(-0x100) < 0;\n}\n"
        );
    }

    #[test]
    fn signed_loads() {
        // A signed word's load is free as `i32`: one compare is worth it.
        assert_eq!(
            s(
                "fn f(g: &mut Game) {\n    let x: u32 = g.sget(k.base().x());\n    let c: bool = (x as i32) < 0;\n    h(g.sget(k.base().y()));\n}\n"
            ),
            "fn f(g: &mut Game) {\n    let x: i32 = g.val(k.base().x());\n    let c: bool = x < 0;\n    h(g.get(k.base().y()));\n}\n"
        );
        // Left `u32`, or in a function the pass leaves alone: a plain load.
        assert_eq!(
            s("fn f(g: &mut Game) {\n    let x: u32 = g.sget(k.x());\n    h(g, x);\n}\n"),
            "fn f(g: &mut Game) {\n    let x: u32 = g.get(k.x());\n    h(g, x);\n}\n"
        );
        // Only a whole right side.
        assert_eq!(
            s(
                "fn f(g: &mut Game) {\n    let x: u32 = g.sget(k.x()).wrapping_add(1);\n    let c: bool = (x as i32) < 0;\n}\n"
            ),
            "fn f(g: &mut Game) {\n    let x: u32 = g.get(k.x()).wrapping_add(1);\n    let c: bool = (x as i32) < 0;\n}\n"
        );
    }

    #[test]
    fn copies_go_together() {
        assert_eq!(
            s(
                "fn f() {\n    let a: u32 = ld16(g, x) as i16 as u32;\n    let b: u32 = a;\n    let c: bool = (b as i32) < 0;\n}\n"
            ),
            "fn f() {\n    let a: i32 = ld16(g, x) as i16 as i32;\n    let b: i32 = a;\n    let c: bool = b < 0;\n}\n"
        );
    }

    #[test]
    fn scopes() {
        // The inner `v1` is another value.
        let t = "fn f() {\n    let v1: u32 = r0;\n    {\n        let v1: u32 = ld16(g, x) as i16 as u32;\n        let c: bool = (v1 as i32) < 0;\n    }\n    h(g, v1);\n}\n";
        assert_eq!(
            s(t),
            "fn f() {\n    let v1: u32 = r0;\n    {\n        let v1: i32 = ld16(g, x) as i16 as i32;\n        let c: bool = v1 < 0;\n    }\n    h(g, v1);\n}\n"
        );
    }

    #[test]
    fn register_locals() {
        // A tuple's register, its assignments and a loop counter's step.
        assert_eq!(
            s(
                "fn f(g: &mut Game, s: Regs) {\n    let (mut r0, mut r4) = (s.r[0], 0u32);\n    loop {\n        r4 = r4.wrapping_add(0x1);\n        let c: bool = (r4 as i32) < 10;\n        if c {\n            break;\n        }\n        let d: bool = (r4 as i32) >= -2;\n        r4 = ld16(g, r0) as i16 as u32;\n    }\n    h(g, r0);\n}\n"
            ),
            "fn f(g: &mut Game, s: Regs) {\n    let (mut r0, mut r4) = (s.r[0], 0i32);\n    loop {\n        r4 = r4.wrapping_add(1);\n        let c: bool = r4 < 10;\n        if c {\n            break;\n        }\n        let d: bool = r4 >= -2;\n        r4 = ld16(g, r0) as i16 as i32;\n    }\n    h(g, r0);\n}\n"
        );
        // A `let mut` and a copy into and out of it.
        assert_eq!(
            s(
                "fn f() {\n    let v1: u32 = ld16(g, a) as i16 as u32;\n    let mut n: u32 = 0;\n    n = v1;\n    let c: bool = (n as i32) < 0;\n    let d: bool = (v1 as i32) > 3;\n    let w: u32 = n;\n    h(g, w);\n}\n"
            ),
            "fn f() {\n    let v1: i32 = ld16(g, a) as i16 as i32;\n    let mut n: i32 = 0;\n    n = v1;\n    let c: bool = n < 0;\n    let d: bool = v1 > 3;\n    let w: u32 = n as u32;\n    h(g, w);\n}\n"
        );
    }

    #[test]
    fn addresses_stay_u32_literals() {
        assert_eq!(
            s(
                "fn f() {\n    let mut r4: u32 = 0x2023530u32;\n    r4 = ld16(g, r4) as i16 as u32;\n    let c: bool = (r4 as i32) < 0;\n    let d: bool = (r4 as i32) > 2;\n    let e: bool = (r4 as i32) > 3;\n}\n"
            ),
            "fn f() {\n    let mut r4: i32 = 0x2023530u32 as i32;\n    r4 = ld16(g, r4 as u32) as i16 as i32;\n    let c: bool = r4 < 0;\n    let d: bool = r4 > 2;\n    let e: bool = r4 > 3;\n}\n"
        );
    }

    #[test]
    fn registers_written_otherwise_stay() {
        for w in [
            "(r4, r5) = h2(g);",
            "[r4, r5] = h2(g)?;",
            "r4 += 1;",
            "r4 >>= 1;",
            "h3(&mut r4);",
        ] {
            let t = format!(
                "fn f() {{\n    let (mut r4, mut r5) = (0u32, 0u32);\n    {w}\n    let c: bool = (r4 as i32) < 0;\n    let d: bool = (r4 as i32) > 2;\n}}\n"
            );
            assert_eq!(s(&t), t, "{w}");
        }
        // An assignment not ended by its own `;`.
        let t = "fn f() {\n    let mut r4: u32 = 0u32;\n    if q { r4 = 1 }\n    let c: bool = (r4 as i32) < 0;\n    let d: bool = (r4 as i32) > 2;\n}\n";
        assert_eq!(s(t), t);
    }

    #[test]
    fn entries_kept() {
        let t = "fn x_1(g: &mut Game, s: Regs) {\n    let (mut r0, mut r4) = (s.r[0], 0u32);\n    let c: bool = (r4 as i32) < 0;\n    let d: bool = (r4 as i32) > 2;\n}\n";
        let a = t.find("    let (").unwrap();
        let b = t[a..].find('\n').unwrap() + a + 1;
        // The tuple frozen: left alone.
        let k = Keep {
            frozen: (0, b),
            track: (b, b),
        };
        let (out, n, tr) = sign_in(t, Some(k)).unwrap();
        assert_eq!((out.as_str(), n, tr), (t, 0, Some((b, b))));
        // Tracked: where it went.
        let k = Keep {
            frozen: (0, a),
            track: (a, b),
        };
        let (out, n, tr) = sign_in(t, Some(k)).unwrap();
        assert_eq!(n, 1);
        let (x, y) = tr.unwrap();
        assert_eq!(&out[x..y], "    let (mut r0, mut r4) = (s.r[0], 0i32);\n");
    }

    #[test]
    fn parameters() {
        // Bound again as `i32` after the `{` line; a `mut` one stays `mut`.
        assert_eq!(
            s(
                "pub fn f(g: &mut Game, mut r0: u32, r1: u32) -> u32 {\n    let b: bool = (r0 as i32) < 5;\n    let c: bool = (r0 as i32) < 0;\n    r0 = r0.wrapping_sub(0x1);\n    let d: bool = (r0 as i32) > (r1 as i32);\n    let e: bool = (r1 as i32) > 4;\n    let h: bool = (r1 as i32) < 9;\n    let j: bool = (r1 as i32) < 7;\n    return r1;\n}\n"
            ),
            "pub fn f(g: &mut Game, r0: u32, r1: u32) -> u32 {\n    let mut r0: i32 = r0 as i32;\n    let r1: i32 = r1 as i32;\n    let b: bool = r0 < 5;\n    let c: bool = r0 < 0;\n    r0 = r0.wrapping_sub(1);\n    let d: bool = r0 > (r1);\n    let e: bool = r1 > 4;\n    let h: bool = r1 < 9;\n    let j: bool = r1 < 7;\n    return r1 as u32;\n}\n"
        );
        // A name a format string reads stays.
        let t = "pub fn f(mut r0: u32) {\n    let c: bool = (r0 as i32) < 0;\n    let d: bool = (r0 as i32) < 9;\n    panic!(\"{r0}\");\n}\n";
        assert_eq!(s(t), t);
    }

    #[test]
    fn identities() {
        for v in [0u32, 1, 0x7fff_ffff, 0x8000_0000, 0xffff_ffff, 0x1234_8765] {
            let i = v as i32;
            for k in [1u32, 0xffff_ff00, 0x8000_0000] {
                assert_eq!(v.wrapping_add(k) as i32, i.wrapping_add(k as i32));
                assert_eq!(v.wrapping_sub(k) as i32, i.wrapping_sub(k as i32));
            }
            for t in [
                i as u8 == v as u8,
                i as i8 == v as i8,
                i as u16 == v as u16,
                i as i16 == v as i16,
                i as u32 == v,
            ] {
                assert!(t);
            }
        }
    }
}
