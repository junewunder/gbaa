//! A local declared with a constant and set before anything reads it,
//! and a copy of a value nothing changes while the copy is read, printed
//! as C would write them (unit `readable/collapse-assign`; pret-score's
//! `decl_then_assign`):
//!
//! ```text
//! let mut n: u32 = 0;              let mon_copy: u32 = mon;
//! …                                f(g, mon_copy);
//! n = r0;                          let v14: u32 = v9;
//! ```
//!
//! print as `let n: u32 = r0;` (in the block where every use of `n` is,
//! `mut` only if something writes it again), `f(g, mon);` and `v9` for
//! `v14`.
//!
//! Exact. A declaration moves to its first write only when that write
//! is a statement of the innermost block holding every mention of the
//! name (in the declaration's scope), and the write's own value doesn't
//! read it: each path to a read in that block passes the write, and each
//! run of the block (a loop around it) writes it first, so the constant
//! was never read. A copy `let a = b;` folds into `b` when `b` is a
//! local whose type its own declaration gives (not left to inference
//! the copy's type could steer), nothing writes or rebinds `b` from the
//! copy to the end of the statement holding `a`'s last use (a loop's
//! write after a read included), and `a`'s name says no more than `b`'s
//! (a register's or a numbered value's name doesn't replace a named
//! one).
//!
//! On a function's printed text, last of [`super::FnPrinter`]'s passes
//! (after [`super::arm_values`], whose `x = if …` it can bind), before
//! [`super::indent::reindent`]; it reads braces and tokens, not indents.
//! Edits touching `frozen` (the entries' own starts) aren't made.

use super::unread::Frozen;
use super::value_names::{Tok, tokens};

/// What [`apply`] did: declarations moved to their write, and copies
/// folded into their value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Count {
    pub decls: u64,
    pub copies: u64,
}

/// `text` with its declarations moved and copies folded, one at a time
/// until none is left; what went; and where `keep`'s end is now.
pub fn apply(text: &str, keep: Option<Frozen>) -> (String, Count, Option<usize>) {
    let mut text = text.to_string();
    let mut end = keep.map(|k| k.end);
    let mut n = Count::default();
    let touches = |a: usize, b: usize| keep.is_some_and(|k| a < k.frozen.1 && b > k.frozen.0);
    // Each edit removes a line, so this ends; a pass that made one is
    // followed by another from the start, as an edit can free an earlier
    // `let` (a copy folded leaves its value's declaration one use less).
    let mut from = 0;
    let mut made = false;
    loop {
        let Some((edits, copy, at)) = next_edit(&text, &touches, from) else {
            if !made {
                break;
            }
            (from, made) = (0, false);
            continue;
        };
        (from, made) = (at, true);
        if copy {
            n.copies += 1;
        } else {
            n.decls += 1;
        }
        let mut edits = edits;
        edits.sort_by_key(|e| e.0);
        for (a, b, r) in edits.iter().rev() {
            if let Some(e) = end.as_mut().filter(|e| *a < **e) {
                *e = (*e + r.len()) - (b - a);
            }
            text.replace_range(a..b, r);
        }
    }
    (text, n, end)
}

/// A replacement of `text[a..b]`.
type Edit = (usize, usize, String);

/// The tokens of one function's text with what the edits need: each
/// token's brace depth (a brace's is the depth outside it) and the
/// index of the `{` whose block holds it.
struct Toks<'a> {
    text: &'a str,
    toks: Vec<(Tok, usize)>,
    depth: Vec<usize>,
    block: Vec<Option<usize>>,
}

impl<'a> Toks<'a> {
    fn new(text: &'a str) -> Option<Self> {
        let toks = tokens(text)?;
        let mut depth = Vec::with_capacity(toks.len());
        let mut block = Vec::with_capacity(toks.len());
        let mut open: Vec<usize> = Vec::new();
        for (i, t) in toks.iter().enumerate() {
            match t.0 {
                Tok::Punct(b'{') => {
                    depth.push(open.len());
                    block.push(open.last().copied());
                    open.push(i);
                }
                Tok::Punct(b'}') => {
                    open.pop()?;
                    depth.push(open.len());
                    block.push(open.last().copied());
                }
                _ => {
                    depth.push(open.len());
                    block.push(open.last().copied());
                }
            }
        }
        open.is_empty().then_some(Toks {
            text,
            toks,
            depth,
            block,
        })
    }

    fn word(&self, i: usize) -> Option<&'a str> {
        match self.toks.get(i)?.0 {
            Tok::Word(s, e) => Some(&self.text[s..e]),
            Tok::Punct(_) => None,
        }
    }

    fn punct(&self, i: usize, c: u8) -> bool {
        matches!(self.toks.get(i), Some((Tok::Punct(p), _)) if *p == c)
    }

    /// Token `i`'s bytes.
    fn span(&self, i: usize) -> (usize, usize) {
        match self.toks[i].0 {
            Tok::Word(s, e) => (s, e),
            Tok::Punct(_) => (self.toks[i].1, self.toks[i].1 + 1),
        }
    }

    /// Whether token `i` is a use of a local of that name: not a field
    /// or method (after one `.`; after a range's `..` it is), nor a
    /// path's part (beside `::`).
    fn local_at(&self, i: usize) -> bool {
        let colons = |a: usize, b: usize| self.punct(a, b':') && self.punct(b, b':');
        let field = i > 0 && self.punct(i - 1, b'.') && !(i > 1 && self.punct(i - 2, b'.'));
        !field && !(i > 1 && colons(i - 2, i - 1)) && !colons(i + 1, i + 2)
    }

    /// Whether the name at `i` is used some way these edits don't read:
    /// called, a macro, a field's name in a literal (`x: v`), or bound
    /// by a `for`.
    fn odd_use(&self, i: usize) -> bool {
        self.punct(i + 1, b'(')
            || self.punct(i + 1, b'!')
            || (self.punct(i + 1, b':') && !self.punct(i + 2, b':'))
            || (i > 0 && self.word(i - 1) == Some("for"))
            || self.pattern_bound(i)
    }

    /// Whether the name at `i` is bound by a closure's parameters
    /// (`(|i| …`) or a `let`'s pattern other than a name alone
    /// (`if let Some(o) =`, `let (a, i) =`).
    fn pattern_bound(&self, i: usize) -> bool {
        let opens = |k: usize| self.punct(k, b'(') || self.punct(k, b',');
        if i > 1 && self.punct(i - 1, b'|') && self.punct(i + 1, b'|') && opens(i - 2) {
            return true;
        }
        let mut k = i;
        let mut first = true;
        while k > 0 {
            k -= 1;
            match self.toks[k].0 {
                Tok::Word(..) if self.word(k) == Some("let") => return !first,
                Tok::Word(..) if self.word(k) == Some("mut") => {}
                Tok::Word(..) | Tok::Punct(b'(' | b')' | b',' | b'_') => first = false,
                _ => return false,
            }
        }
        false
    }

    /// Whether the name at `i` is written there: `x = `, `x op= `, one of
    /// a tuple's or an array's names assigned (`(a, x) = …`, `[a, x] = …`),
    /// or lent `&mut x`.
    fn written(&self, i: usize) -> bool {
        let eq = |k: usize| self.punct(k, b'=') && !self.punct(k + 1, b'=');
        if eq(i + 1) {
            return true;
        }
        let op = |k: usize| matches!(self.toks.get(k), Some((Tok::Punct(p), _)) if b"+-*/%&|^".contains(p));
        if op(i + 1) && eq(i + 2) {
            return true;
        }
        let shift = |c: u8| self.punct(i + 1, c) && self.punct(i + 2, c) && eq(i + 3);
        if shift(b'<') || shift(b'>') {
            return true;
        }
        if i > 1 && self.word(i - 1) == Some("mut") && self.punct(i - 2, b'&') {
            return true;
        }
        // Inside parentheses whose close is followed by a lone `=`, or a
        // statement's brackets (`[r0, r1, r2, r3] = call_fn(…)?;`).
        let mut k = i;
        let mut level = 0usize;
        while k > 0 {
            k -= 1;
            match self.toks[k].0 {
                Tok::Punct(b')' | b']') => level += 1,
                Tok::Punct(open @ (b'(' | b'[')) if level == 0 => {
                    if open == b'[' && !self.starts_stmt(k) {
                        return false;
                    }
                    let close = if open == b'(' { b')' } else { b']' };
                    let mut l = 0usize;
                    for (j, tok) in self.toks.iter().enumerate().skip(k + 1) {
                        match tok.0 {
                            Tok::Punct(c) if c == open => l += 1,
                            Tok::Punct(c) if c == close && l == 0 => return eq(j + 1),
                            Tok::Punct(c) if c == close => l -= 1,
                            _ => {}
                        }
                    }
                    return false;
                }
                Tok::Punct(b'(' | b'[') => level -= 1,
                Tok::Punct(b';' | b'{' | b'}') => return false,
                _ => {}
            }
        }
        false
    }

    /// The `;` ending the statement at `i` (the first at its depth, out
    /// of any parentheses or brackets), or the `}` closing its block.
    fn stmt_end(&self, i: usize) -> Option<usize> {
        let d = self.depth[i];
        let mut nest = 0usize;
        for j in i..self.toks.len() {
            match self.toks[j].0 {
                Tok::Punct(b'(' | b'[') => nest += 1,
                Tok::Punct(b')' | b']') => nest = nest.saturating_sub(1),
                Tok::Punct(b';') if nest == 0 && self.depth[j] == d => return Some(j),
                Tok::Punct(b'}') if self.depth[j] < d => return Some(j),
                _ => {}
            }
        }
        None
    }

    /// Whether token `i` starts a statement: after a `;`, `{` or `}`.
    fn starts_stmt(&self, i: usize) -> bool {
        i > 0 && (self.punct(i - 1, b';') || self.punct(i - 1, b'{') || self.punct(i - 1, b'}'))
    }

    /// The line holding byte `at`: its start and end (past its `\n`).
    fn line(&self, at: usize) -> (usize, usize) {
        let s = self.text[..at].rfind('\n').map_or(0, |p| p + 1);
        let e = self.text[at..]
            .find('\n')
            .map_or(self.text.len(), |p| at + p + 1);
        (s, e)
    }

    /// Whether tokens `a..=b` are the whole of their line(s).
    fn alone(&self, a: usize, b: usize) -> Option<(usize, usize)> {
        let (s, _) = self.line(self.toks[a].1);
        let (_, e) = self.line(self.span(b).1 - 1);
        let (bs, be) = (self.toks[a].1, self.span(b).1);
        (self.text[s..bs].trim().is_empty() && self.text[be..e].trim().is_empty()).then_some((s, e))
    }
}

/// A `let` statement of one name: `let [mut] name[: T] = value;`.
struct Let {
    /// The `let` token, the name's, the `=`'s and the `;`'s.
    at: usize,
    name: usize,
    eq: usize,
    end: usize,
    mutable: bool,
    /// The type's text, if written.
    ty: Option<String>,
}

fn let_at(t: &Toks, i: usize) -> Option<Let> {
    if t.word(i) != Some("let") {
        return None;
    }
    let mutable = t.word(i + 1) == Some("mut");
    let name = i + 1 + usize::from(mutable);
    t.word(name)
        .filter(|w| !w.starts_with(|c: char| c.is_ascii_digit()))?;
    let (eq, ty) = if t.punct(name + 1, b'=') {
        (name + 1, None)
    } else if t.punct(name + 1, b':') && !t.punct(name + 2, b':') {
        // The type runs to the `=` outside any `<…>` (an array's `[T; N]`
        // holds a `;`).
        let mut level = 0i32;
        let mut j = name + 2;
        loop {
            match t.toks.get(j)?.0 {
                Tok::Punct(b'<' | b'[') => level += 1,
                Tok::Punct(b'>' | b']') => level -= 1,
                Tok::Punct(b'=') if level == 0 => break,
                Tok::Punct(b';') if level == 0 => return None,
                Tok::Punct(b'{' | b'}') => return None,
                _ => {}
            }
            j += 1;
        }
        let ty = t.text[t.span(name + 1).1..t.toks[j].1].trim().to_string();
        (j, Some(ty))
    } else {
        return None;
    };
    let end = t.stmt_end(eq)?;
    t.punct(end, b';').then_some(Let {
        at: i,
        name,
        eq,
        end,
        mutable,
        ty,
    })
}

/// The type a constant's own text gives: a suffixed number's, a bool's.
fn const_type(t: &Toks, l: &Let) -> Option<Option<String>> {
    let v: Vec<usize> = (l.eq + 1..l.end).collect();
    let words: Vec<Option<&str>> = v.iter().map(|&k| t.word(k)).collect();
    match words.as_slice() {
        [Some(w)] if w.starts_with(|c: char| c.is_ascii_digit()) => {
            let digits = w.trim_start_matches("0x");
            let suffix = [
                "u8", "u16", "u32", "u64", "usize", "i8", "i16", "i32", "i64", "isize",
            ]
            .into_iter()
            .find(|s| digits.ends_with(s) && !digits.starts_with(s));
            Some(suffix.map(str::to_string))
        }
        [Some("false" | "true")] => Some(Some("bool".to_string())),
        // `Ref::new(0)`: its type only from the declaration's.
        [Some("Ref"), None, None, Some("new"), None, Some(n), None]
            if t.punct(v[1], b':')
                && t.punct(v[2], b':')
                && t.punct(v[4], b'(')
                && t.punct(v[6], b')')
                && n.starts_with('0')
                && n.trim_start_matches('0')
                    .trim_start_matches("u32")
                    .is_empty() =>
        {
            Some(None)
        }
        _ => None,
    }
}

/// The tokens a `let` at `l` binds its name over: from its `;` to its
/// block's `}`, or to the end of a `let` of the name in the same block
/// (whose value still reads this one). `None` where a deeper `let` or a
/// `for` rebinds the name inside it.
fn scope(t: &Toks, l: &Let) -> Option<(usize, usize)> {
    let name = t.word(l.name)?;
    let d = t.depth[l.at];
    let mut j = l.end + 1;
    while j < t.toks.len() {
        if t.punct(j, b'}') && t.depth[j] < d {
            return Some((l.end + 1, j));
        }
        // A `let` of the name: in the same block it ends the scope; deeper
        // (or one these edits can't read) it shadows the name there.
        let mutable = t.word(j + 1) == Some("mut");
        if t.word(j) == Some("let") && t.word(j + 1 + usize::from(mutable)) == Some(name) {
            let m = let_at(t, j).filter(|_| t.depth[j] == d)?;
            return Some((l.end + 1, m.end));
        }
        if t.word(j) == Some("let") && t.punct(j + 1, b'(') {
            // A tuple's `let` binding the name again.
            let mut k = j + 2;
            while k < t.toks.len() && !t.punct(k, b')') {
                if t.word(k) == Some(name) {
                    return None;
                }
                k += 1;
            }
        }
        j += 1;
    }
    Some((l.end + 1, t.toks.len()))
}

/// The uses of the name `l` binds in its scope, but the name of a later
/// `let` of it that ends the scope; `None` if one is used some way the
/// edits don't follow.
fn uses(t: &Toks, l: &Let, (a, b): (usize, usize)) -> Option<Vec<usize>> {
    let name = t.word(l.name)?;
    let mut out = Vec::new();
    for k in a..b {
        if t.word(k) != Some(name) || !t.local_at(k) {
            continue;
        }
        let bound = |j: usize| j > 0 && t.word(j - 1) == Some("let");
        if bound(k) || (k > 0 && t.word(k - 1) == Some("mut") && bound(k - 1)) {
            continue;
        }
        if t.odd_use(k) {
            return None;
        }
        out.push(k);
    }
    Some(out)
}

/// The innermost block holding every token of `ks` (`None`: the text's
/// top level).
fn common_block(t: &Toks, ks: &[usize]) -> Option<Option<usize>> {
    let chain = |k: usize| {
        let mut c = Vec::new();
        let mut b = t.block[k];
        while let Some(o) = b {
            c.push(o);
            b = t.block[o];
        }
        c.reverse();
        c
    };
    let mut common = chain(*ks.first()?);
    for &k in &ks[1..] {
        let c = chain(k);
        let n = common.iter().zip(&c).take_while(|(x, y)| x == y).count();
        common.truncate(n);
    }
    Some(common.last().copied())
}

/// A name a register, a stack slot or the printer's numbering gave
/// (`r4`, `l8`, `v12`, the parameters `a0`, `p1` and `sa0`): one of those
/// letters, then digits. A DWARF name with a number to tell it apart
/// (`j2`) isn't one.
fn bare(n: &str) -> bool {
    ["r", "l", "v", "a", "p", "sa"].iter().any(|p| {
        n.strip_prefix(p)
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// The next edit of `text` from byte `from` on: a declaration moved to
/// its first write (`false`) or a copy folded (`true`), none touching
/// `frozen`; and where to look on from after it (its line's start).
fn next_edit(
    text: &str,
    frozen: &dyn Fn(usize, usize) -> bool,
    from: usize,
) -> Option<(Vec<Edit>, bool, usize)> {
    let t = Toks::new(text)?;
    for i in 0..t.toks.len() {
        if t.toks[i].1 < from {
            continue;
        }
        let Some(l) = let_at(&t, i) else { continue };
        let at = t.line(t.toks[i].1).0;
        if let Some(e) = decl_edit(&t, &l, frozen) {
            return Some((e, false, at));
        }
        if let Some(e) = copy_edit(&t, &l, frozen) {
            return Some((e, true, at));
        }
    }
    None
}

/// `let [mut] x[: T] = <constant>;` whose next use is a write `x = v;`
/// that every later use follows in its block: the declaration goes and
/// the write becomes it.
fn decl_edit(t: &Toks, l: &Let, frozen: &dyn Fn(usize, usize) -> bool) -> Option<Vec<Edit>> {
    let from_const = const_type(t, l)?;
    let ty = l.ty.clone().or(from_const)?;
    let (ds, de) = t.alone(l.at, l.end)?;
    let scope = scope(t, l)?;
    let us = uses(t, l, scope)?;
    // Read after its write: a name only written stays as it is (a `let`
    // nothing reads where it was a write).
    let &first = us.first().filter(|_| us.len() > 1)?;
    // A statement of its own, `x = v`, `v` not reading x.
    if !(t.starts_stmt(first) && t.punct(first + 1, b'=') && !t.punct(first + 2, b'=')) {
        return None;
    }
    let end = t.stmt_end(first + 1)?;
    if !t.punct(end, b';') || us.iter().any(|&k| k > first && k < end) {
        return None;
    }
    // The block of every use: the write one of its statements.
    let block = common_block(t, &us)?;
    if t.block[first] != block {
        return None;
    }
    let (ws, we) = t.span(first);
    if frozen(ds, de) || frozen(ws, we) {
        return None;
    }
    let again = us.iter().any(|&k| k != first && t.written(k));
    let name = t.word(l.name)?;
    let kw = if l.mutable && again { "let mut" } else { "let" };
    Some(vec![
        (ds, de, String::new()),
        (ws, we, format!("{kw} {name}: {ty}")),
    ])
}

/// How a name `b` is bound in the function: each binding's type, `None`
/// for one whose type its declaration leaves to inference. `None` where
/// some binding isn't one these edits read.
fn binding_types(t: &Toks, b: &str) -> Option<Vec<Option<String>>> {
    let mut out = Vec::new();
    for k in 0..t.toks.len() {
        if t.word(k) != Some(b) || !t.local_at(k) {
            continue;
        }
        // A `for`'s: its range's suffix says (`for i in 0_u32..16`).
        if k > 0 && t.word(k - 1) == Some("for") {
            let from = t.word(k + 2).filter(|_| t.word(k + 1) == Some("in"));
            let ty = from.and_then(|w| {
                let w = w.trim_start_matches(|c: char| c.is_ascii_digit() || c == '_');
                ["u8", "u16", "u32", "usize", "i32"]
                    .contains(&w)
                    .then(|| w.to_string())
            });
            out.push(ty);
            continue;
        }
        let k0 = if k > 0 && t.word(k - 1) == Some("mut") {
            k - 1
        } else {
            k
        };
        if k0 > 0 && t.word(k0 - 1) == Some("let") {
            let l = let_at(t, k0 - 1)?;
            let ty = match &l.ty {
                Some(ty) => Some(ty.clone()),
                None => match const_type(t, &l) {
                    Some(c) => c,
                    // A value whose own type is fixed: no literal or
                    // constructor left to infer.
                    None => {
                        let v = &t.text[t.span(l.eq).1..t.toks[l.end].1];
                        let open = v.contains("::new(") || v.contains("::from(");
                        (!open && !v.trim().starts_with(|c: char| c.is_ascii_digit()))
                            .then(|| "?".to_string())
                    }
                },
            };
            out.push(ty);
            continue;
        }
        // A parameter: `name: T` in a `fn`'s parentheses.
        if k0 == 0 {
            return None;
        }
        let param = t.punct(k + 1, b':')
            && !t.punct(k + 2, b':')
            && (t.punct(k0 - 1, b'(') || t.punct(k0 - 1, b','))
            && t.depth[k] == 0;
        if param {
            let mut j = k + 2;
            let mut level = 0i32;
            while j < t.toks.len() {
                match t.toks[j].0 {
                    Tok::Punct(b'<' | b'(') => level += 1,
                    Tok::Punct(b'>') => level -= 1,
                    Tok::Punct(b')') if level == 0 => break,
                    Tok::Punct(b')') => level -= 1,
                    Tok::Punct(b',') if level == 0 => break,
                    _ => {}
                }
                j += 1;
            }
            out.push(Some(
                t.text[t.span(k + 1).1..t.toks[j].1].trim().to_string(),
            ));
            continue;
        }
        // One of a tuple `let`'s names: its value an entry register's,
        // a flag's or a suffixed number.
        if (t.punct(k0 - 1, b'(') || t.punct(k0 - 1, b','))
            && let Some(ty) = tuple_type(t, k0)
        {
            out.push(ty);
            continue;
        }
        if tuple_let_start(t, k0).is_some() || t.pattern_bound(k) {
            return None;
        }
    }
    Some(out)
}

/// The `let` starting the tuple pattern whose name is at `k`.
fn tuple_let_start(t: &Toks, k: usize) -> Option<usize> {
    let mut j = k;
    while j > 0 {
        j -= 1;
        match t.toks[j].0 {
            Tok::Punct(b'(') => return (j > 0 && t.word(j - 1) == Some("let")).then_some(j),
            Tok::Punct(b',') => {}
            Tok::Word(..) => {}
            _ => return None,
        }
    }
    None
}

/// The type of the tuple `let` name at `k` (its `mut` included), from
/// the value at its place: `Some(None)` where that leaves it open.
fn tuple_type(t: &Toks, k: usize) -> Option<Option<String>> {
    let open = tuple_let_start(t, k)?;
    let mut place = 0;
    let mut j = open + 1;
    while j < k {
        place += usize::from(t.punct(j, b','));
        j += 1;
    }
    // The pattern's `)`, `=`, then the values' `(`.
    let mut j = k;
    while !t.punct(j, b')') {
        j += 1;
    }
    if !(t.punct(j + 1, b'=') && t.punct(j + 2, b'(')) {
        return Some(None);
    }
    let mut level = 0usize;
    let mut at = 0;
    let mut start = j + 3;
    let mut v = j + 3;
    while v < t.toks.len() {
        match t.toks[v].0 {
            Tok::Punct(b'(' | b'[') => level += 1,
            Tok::Punct(b')' | b']') if level == 0 => break,
            Tok::Punct(b')' | b']') => level -= 1,
            Tok::Punct(b',') if level == 0 => {
                if at == place {
                    break;
                }
                at += 1;
                start = v + 1;
            }
            _ => {}
        }
        v += 1;
    }
    if at != place {
        return Some(None);
    }
    let val = t.text[t.toks[start].1..t.toks[v].1].trim().replace(' ', "");
    if val.starts_with("s.r[") {
        return Some(Some("u32".to_string()));
    }
    if val.starts_with("s.f[") {
        return Some(Some("bool".to_string()));
    }
    let w = val.trim_start_matches("0x");
    Some(
        ["u8", "u16", "u32", "usize", "i32"]
            .into_iter()
            .find(|s| w.ends_with(s) && val.starts_with(|c: char| c.is_ascii_digit()))
            .map(str::to_string),
    )
}

/// `let a[: T] = b;`, `b` a local nothing changes while `a` is read:
/// the `let` goes and each use of `a` reads `b`.
fn copy_edit(t: &Toks, l: &Let, frozen: &dyn Fn(usize, usize) -> bool) -> Option<Vec<Edit>> {
    if l.mutable || l.end != l.eq + 2 {
        return None;
    }
    let a = t.word(l.name)?;
    let b = t.word(l.eq + 1)?;
    // `g` and `s` are the game's and the entry registers' (a closure's
    // `|s|` too); a `_` name is meant unread.
    if b == a
        || a.starts_with('_')
        || matches!(a, "g" | "s")
        || !b.starts_with(|c: char| c.is_ascii_lowercase())
        || matches!(b, "true" | "false" | "g" | "s")
        || (bare(b) && !bare(a))
    {
        return None;
    }
    let (ls, le) = t.alone(l.at, l.end)?;
    if frozen(ls, le) {
        return None;
    }
    // `b`'s bindings each give its type, the copy's if it has one.
    let types = binding_types(t, b)?;
    if types.is_empty()
        || types.iter().any(|ty| {
            ty.as_ref()
                .is_none_or(|ty| l.ty.as_ref().is_some_and(|c| c != ty && ty != "?"))
        })
    {
        return None;
    }
    if l.ty.is_some() && types.iter().any(|ty| ty.as_deref() == Some("?")) {
        // A value's type the copy's might be read against: let it be.
        return None;
    }
    let scope = scope(t, l)?;
    let us = uses(t, l, scope)?;
    let &last = us.last()?;
    // To the end of the statement at the `let`'s depth holding the last
    // use: a loop around a use is in it.
    let d = t.depth[l.at];
    let mut stop = last;
    while stop < scope.1 && !(t.punct(stop, b';') && t.depth[stop] == d) {
        stop += 1;
    }
    for k in l.end + 1..=stop.min(t.toks.len() - 1) {
        if t.word(k) != Some(b) || !t.local_at(k) {
            continue;
        }
        let rebinds = k > 0
            && (t.word(k - 1) == Some("let")
                || t.word(k - 1) == Some("mut")
                || t.word(k - 1) == Some("for")
                || t.punct(k - 1, b'|'));
        if rebinds || t.written(k) || t.odd_use(k) || tuple_let_start(t, k).is_some() {
            return None;
        }
    }
    let mut edits = vec![(ls, le, String::new())];
    for &k in &us {
        let (s, e) = t.span(k);
        if frozen(s, e) {
            return None;
        }
        edits.push((s, e, b.to_string()));
    }
    Some(edits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(t: &str) -> (String, Count) {
        let (s, n, _) = apply(t, None);
        (s, n)
    }

    #[test]
    fn a_declaration_moves_to_its_write() {
        let f = "fn f(g: &mut Game, r0: u32) -> u32 {\n    let mut n: u32 = 0;\n    let mut k = 0u32;\n    // src/a.c:3\n    n = r0;\n    k = n.wrapping_add(1);\n    k = k ^ 3;\n    return k;\n}\n";
        let (s, c) = run(f);
        assert_eq!(
            s,
            "fn f(g: &mut Game, r0: u32) -> u32 {\n    // src/a.c:3\n    let n: u32 = r0;\n    let mut k: u32 = n.wrapping_add(1);\n    k = k ^ 3;\n    return k;\n}\n"
        );
        assert_eq!(
            c,
            Count {
                decls: 2,
                copies: 0
            }
        );
    }

    #[test]
    fn an_array_assigned_after_the_write_keeps_it_mutable() {
        // Emerald's calls through a pointer write r0 back as one of an
        // array's names; an index's array isn't a write of the index.
        let f = "fn f(g: &mut Game, t: u32) -> Result<u32, Stop> {\n    let mut r0: u32 = 0;\n    r0 = t;\n    [r0, r1, r2, r3] = call_fn(g, r1, r13, [r0, r1, r2, r3])?;\n    let mut i: u32 = 0;\n    i = t;\n    a[i] = 1;\n    h(i);\n    Ok(r0)\n}\n";
        let (s, c) = run(f);
        assert_eq!(
            s,
            "fn f(g: &mut Game, t: u32) -> Result<u32, Stop> {\n    let mut r0: u32 = t;\n    [r0, r1, r2, r3] = call_fn(g, r1, r13, [r0, r1, r2, r3])?;\n    a[t] = 1;\n    h(t);\n    Ok(r0)\n}\n"
        );
        // `i`, then a copy of `t`, folds into it.
        assert_eq!(
            c,
            Count {
                decls: 2,
                copies: 1
            }
        );
    }

    #[test]
    fn a_declaration_moves_into_the_block_of_its_uses() {
        let f = "fn f(r0: u32) {\n    let mut x: u32 = 0;\n    'b1: {\n        if c {\n            x = r0;\n            h(x);\n        }\n    }\n}\n";
        let (s, _) = run(f);
        assert!(
            s.contains("            let x: u32 = r0;\n            h(x);"),
            "{s}"
        );
        assert!(!s.contains("let mut x"), "{s}");
    }

    #[test]
    fn a_declaration_stays_where_it_is_read_first_or_elsewhere() {
        // Read first; written in one arm and read after; the write's own
        // value reads it; a tuple's write; no type; never read.
        let f = "fn f(r0: u32) {\n    let mut a: u32 = 0;\n    h(a);\n    a = r0;\n    let mut b: u32 = 0;\n    if c {\n        b = r0;\n    }\n    h(b);\n    let mut d: u32 = 0;\n    d = d.wrapping_add(r0);\n    let mut e: u32 = 0;\n    (r0, e) = f2(g);\n    let mut u = 0;\n    u = r0;\n    let mut q: u32 = 0;\n    q = h(r0);\n}\n";
        let (s, c) = run(f);
        assert_eq!(s, f);
        assert_eq!(c, Count::default());
    }

    #[test]
    fn a_write_in_a_loop_after_the_reads_keeps_the_declaration() {
        let f = "fn f(r0: u32) {\n    let mut x: u32 = 0;\n    'l: loop {\n        h(x);\n        x = r0;\n    }\n}\n";
        assert_eq!(run(f).0, f);
        // Each run of the loop writes it first: it moves in.
        let f = "fn f(r0: u32) {\n    let mut x: u32 = 0;\n    'l: loop {\n        x = r0;\n        h(x);\n    }\n}\n";
        assert!(
            run(f)
                .0
                .contains("    'l: loop {\n        let x: u32 = r0;\n        h(x);")
        );
    }

    #[test]
    fn a_copy_folds_into_what_it_copies() {
        let f = "fn f(g: &mut Game, sp: u32) {\n    let (mut r0, mut mon) = (s.r[0], s.r[5]);\n    mon = r0;\n    let mon_copy: u32 = mon;\n    (r0, r2) = h(g, mon_copy, 0x1u32)?;\n    let mon_copy: u32 = mon;\n    h(g, mon_copy, 0x2u32)?;\n    let num: u32 = g.get(p.num());\n    let v9: u32 = num;\n    let v14: u32 = v9;\n    if v14 == 0 { return; }\n    r0 = v9.wrapping_sub(0x1);\n}\n";
        let (s, c) = run(f);
        assert_eq!(
            s,
            "fn f(g: &mut Game, sp: u32) {\n    let (mut r0, mut mon) = (s.r[0], s.r[5]);\n    mon = r0;\n    (r0, r2) = h(g, mon, 0x1u32)?;\n    h(g, mon, 0x2u32)?;\n    let num: u32 = g.get(p.num());\n    if num == 0 { return; }\n    r0 = num.wrapping_sub(0x1);\n}\n"
        );
        assert_eq!(
            c,
            Count {
                decls: 0,
                copies: 4
            }
        );
    }

    #[test]
    fn a_copy_stays_where_its_value_changes_or_names_it_better() {
        // The value written while the copy is read (a loop's write after
        // the read too); a register copied into a named local (`j2` a
        // DWARF name told apart, not a register's); a value
        // whose type is left to inference.
        let f = "fn f(r0: u32) {\n    let (mut r4, mut r5) = (s.r[4], s.r[5]);\n    let a: u32 = r4;\n    r4 = 1;\n    h(a);\n    let b: u32 = r5;\n    'l: loop {\n        h(b);\n        r5 = 2;\n    }\n    let count: u32 = r0;\n    h(count);\n    let j2: u32 = r0;\n    h(j2);\n    let mut w = 0;\n    let v3: u8 = w;\n    h(v3);\n}\n";
        let (s, c) = run(f);
        assert_eq!(s, f);
        assert_eq!(c, Count::default());
    }

    #[test]
    fn a_name_bound_again_in_a_deeper_block_is_left() {
        // The inner `let` (an array's type holds a `;`) binds its own `v2`.
        let f = "fn f(r2: u32) {\n    let v2: u32 = r2;\n    h(v2);\n    if c {\n        let v2: Ref<[t::A; 16]> = Ref::new(r2);\n        h(v2.idx(0));\n    }\n}\n";
        assert_eq!(run(f).0, f);
        let f = "fn f(r2: u32) {\n    let mut v2: u32 = 0;\n    v2 = r2;\n    h(v2);\n    if c {\n        let v2: Ref<[t::A; 16]> = Ref::new(r2);\n        h(v2.idx(0));\n    }\n}\n";
        assert_eq!(run(f).0, f);
    }

    #[test]
    fn a_copy_of_a_for_index_folds_by_its_range_type() {
        let f = "fn f() {\n    for i in 0_u32..16 {\n        let i_copy: u32 = i;\n        h(i_copy);\n    }\n    for j in 0..16 {\n        let j_copy: u32 = j;\n        h(j_copy);\n    }\n}\n";
        let (s, c) = run(f);
        assert!(s.contains("        h(i);\n"), "{s}");
        assert!(s.contains("let j_copy: u32 = j;"), "{s}");
        assert_eq!(c.copies, 1);
    }

    #[test]
    fn a_range_end_is_a_use() {
        let f = "fn f(g: &mut Game) {\n    let mut count: u32 = 0;\n    let n: u32 = g.get(p.n());\n    count = n;\n    for i in 0..count {\n        h(i);\n    }\n}\n";
        let (s, c) = run(f);
        assert!(s.contains("for i in 0..n {"), "{s}");
        assert!(!s.contains("count"), "{s}");
        assert_eq!(
            c,
            Count {
                decls: 1,
                copies: 1
            }
        );
    }

    #[test]
    fn a_name_a_closure_or_a_pattern_binds_is_left() {
        let f = "fn f(g: &mut Game, r0: u32) {\n    let i: u32 = g.get(p.n());\n    let v3: u32 = i;\n    h(p.get(|i| v3 + i));\n    let o: u32 = r0;\n    let v4: u32 = o;\n    if let Some(o) = q {\n        h(v4, o);\n    }\n}\n";
        assert_eq!(run(f).0, f);
    }

    #[test]
    fn frozen_text_is_left() {
        let f = "fn f(r0: u32) {\n    let mut n: u32 = 0;\n    n = r0;\n    h(n);\n}\n";
        let keep = Frozen {
            frozen: (0, f.find("n = r0").unwrap() + 1),
            end: f.len(),
        };
        let (s, _, _) = apply(f, Some(keep));
        assert_eq!(s, f);
    }
}
