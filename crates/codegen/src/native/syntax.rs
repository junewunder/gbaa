//! Lossless syntax for the native printer. Nodes refer to leaves by index,
//! and leaves to the original bytes. Keeping trivia out of the tree lets
//! edits preserve comments, indentation and the two shared entry variants.
//! Blocks are linked by their opening leaf, so walking to a parent never
//! needs to search for a matching brace.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tok {
    /// A word's bytes.
    Word(usize, usize),
    Punct(u8),
}

mod flow;
pub(super) use flow::Flow;

#[derive(PartialEq, Eq)]
enum Mode {
    Syntax,
    Flow,
    // The unread metric historically sees words in block comments and labels.
    Measure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum T {
    Word,
    Label,
    Byte(u8),
    P(&'static str),
}

#[derive(Clone, Copy, Debug)]
struct Tk {
    t: T,
    s: usize,
    e: usize,
}

const PUNCT: [&str; 23] = [
    "<<=", ">>=", "..=", "==", "!=", "<=", ">=", "=>", "+=", "-=", "*=", "/=", "%=", "^=", "&=",
    "|=", "<<", ">>", "&&", "||", "..", "::", "->",
];
const SINGLE: &str = "{}()[];,:.=+-*/%&|^!~<>?#@$";

/// `text`'s tokens: words (numbers too), labels and punctuation, but
/// strings, char literals and comments. `None` where it can't tell.
fn scan(text: &str, mode: Mode) -> Option<Vec<Tk>> {
    let b = text.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'"' {
            i += 1;
            while i < b.len() && b[i] != b'"' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            if i >= b.len() {
                return None;
            }
            i += 1;
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            i = text[i..].find('\n').map_or(b.len(), |n| i + n);
        } else if mode != Mode::Measure && c == b'/' && b.get(i + 1) == Some(&b'*') {
            i = text[i + 2..].find("*/").map(|n| i + 2 + n + 2)?;
        } else if mode != Mode::Measure && c == b'\'' {
            if b.get(i + 1) == Some(&b'\\') {
                i += 2;
                while i < b.len() && b[i] != b'\'' {
                    i += 1;
                }
                i += 1;
            } else if b.get(i + 2) == Some(&b'\'') {
                i += 3;
            } else {
                let s = i;
                i += 1;
                while i < b.len() && word(b[i]) {
                    i += 1;
                }
                out.push(Tk {
                    t: T::Label,
                    s,
                    e: i,
                });
            }
        } else if word(c) {
            let s = i;
            while i < b.len() && word(b[i]) {
                i += 1;
            }
            out.push(Tk {
                t: T::Word,
                s,
                e: i,
            });
        } else if c.is_ascii_whitespace() {
            i += 1;
        } else if mode != Mode::Flow {
            out.push(Tk {
                t: T::Byte(c),
                s: i,
                e: i + 1,
            });
            i += 1;
        } else if let Some(p) = PUNCT.iter().find(|p| text[i..].starts_with(**p)) {
            out.push(Tk {
                t: T::P(p),
                s: i,
                e: i + p.len(),
            });
            i += p.len();
        } else {
            let p = SINGLE.find(c as char)?;
            out.push(Tk {
                t: T::P(&SINGLE[p..p + 1]),
                s: i,
                e: i + 1,
            });
            i += 1;
        }
    }
    Some(out)
}

fn tokens(text: &str) -> Option<Vec<(Tok, usize)>> {
    Some(
        scan(text, Mode::Syntax)?
            .into_iter()
            .filter_map(|leaf| {
                let tok = match leaf.t {
                    T::Word => Tok::Word(leaf.s, leaf.e),
                    T::Byte(c) => Tok::Punct(c),
                    T::Label => return None,
                    T::P(_) => unreachable!(),
                };
                Some((tok, leaf.s))
            })
            .collect(),
    )
}

/// The tokens of one function's text with what the edits need: each
/// token's brace depth (a brace's is the depth outside it) and the
/// index of the `{` whose block holds it.
pub(super) struct Tree<'a> {
    pub(super) text: &'a str,
    pub(super) toks: Vec<(Tok, usize)>,
    pub(super) depth: Vec<usize>,
    close: Vec<Option<usize>>,
    pub(super) block: Vec<Option<usize>>,
}

impl<'a> Tree<'a> {
    pub(super) fn new(text: &'a str) -> Option<Self> {
        let toks = tokens(text)?;
        let mut close = vec![None; toks.len()];
        let mut groups = Vec::new();
        for (i, &(leaf, _)) in toks.iter().enumerate() {
            match leaf {
                Tok::Punct(b'(' | b'[' | b'{') => groups.push(i),
                Tok::Punct(b')' | b']' | b'}') => close[groups.pop()?] = Some(i),
                _ => {}
            }
        }
        if !groups.is_empty() {
            return None;
        }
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
        open.is_empty().then_some(Tree {
            text,
            toks,
            depth,
            block,
            close,
        })
    }

    pub(super) fn close(&self, i: usize) -> Option<usize> {
        self.close.get(i).copied().flatten()
    }

    pub(super) fn declarations(&self) -> impl Iterator<Item = Let> + '_ {
        (0..self.toks.len()).filter_map(|i| {
            if self.word(i) != Some("let") {
                return None;
            }
            match self.statement(i)? {
                Stmt::Let(l) => Some(l),
                _ => None,
            }
        })
    }

    /// Statements are projected on demand. A branch exposes just its
    /// condition here. Its arms live in child blocks, never in the range
    /// evaluated unconditionally by this statement.
    pub(super) fn statement(&self, at: usize) -> Option<Stmt> {
        if self.word(at) == Some("let") {
            return let_at(self, at).map(Stmt::Let);
        }
        let assigned = self.word(at).is_some()
            && self.punct(at + 1, b'=')
            && !self.punct(at + 2, b'=')
            && !self.punct(at + 2, b'>');
        let first = if assigned { at + 2 } else { at };
        if !assigned && matches!(self.word(first), Some("if" | "match")) {
            let mut past = first + 1;
            while past < self.toks.len() && !self.punct(past, b'{') {
                if self.punct(past, b';') || self.punct(past, b'}') {
                    return None;
                }
                past = self.close(past).unwrap_or(past) + 1;
            }
            self.close(past)?;
            return Some(Stmt::Branch(Expr {
                first: first + 1,
                past,
            }));
        }
        let past = self.stmt_end(first)?;
        let rhs = Expr { first, past };
        Some(if assigned {
            Stmt::Assign { target: at, rhs }
        } else {
            Stmt::Eval(rhs)
        })
    }

    pub(super) fn word(&self, i: usize) -> Option<&'a str> {
        match self.toks.get(i)?.0 {
            Tok::Word(s, e) => Some(&self.text[s..e]),
            Tok::Punct(_) => None,
        }
    }

    pub(super) fn punct(&self, i: usize, c: u8) -> bool {
        matches!(self.toks.get(i), Some((Tok::Punct(p), _)) if *p == c)
    }

    /// Token `i`'s bytes.
    pub(super) fn span(&self, i: usize) -> (usize, usize) {
        match self.toks[i].0 {
            Tok::Word(s, e) => (s, e),
            Tok::Punct(_) => (self.toks[i].1, self.toks[i].1 + 1),
        }
    }

    /// Whether token `i` is a use of a local of that name: not a field
    /// or method (after one `.`; after a range's `..` it is), nor a
    /// path's part (beside `::`).
    pub(super) fn local_at(&self, i: usize) -> bool {
        let colons = |a: usize, b: usize| self.punct(a, b':') && self.punct(b, b':');
        let field = i > 0 && self.punct(i - 1, b'.') && !(i > 1 && self.punct(i - 2, b'.'));
        !field && !(i > 1 && colons(i - 2, i - 1)) && !colons(i + 1, i + 2)
    }

    /// Whether the name at `i` is used some way these edits don't read:
    /// called, a macro, a field's name in a literal (`x: v`), or bound
    /// by a `for`.
    pub(super) fn odd_use(&self, i: usize) -> bool {
        self.punct(i + 1, b'(')
            || self.punct(i + 1, b'!')
            || (self.punct(i + 1, b':') && !self.punct(i + 2, b':'))
            || (i > 0 && self.word(i - 1) == Some("for"))
            || self.pattern_bound(i)
    }

    /// Whether the name at `i` is bound by a closure's parameters
    /// (`(|i| …`) or a `let`'s pattern other than a name alone
    /// (`if let Some(o) =`, `let (a, i) =`).
    pub(super) fn pattern_bound(&self, i: usize) -> bool {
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
    pub(super) fn written(&self, i: usize) -> bool {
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
    pub(super) fn stmt_end(&self, i: usize) -> Option<usize> {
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
    pub(super) fn starts_stmt(&self, i: usize) -> bool {
        i > 0 && (self.punct(i - 1, b';') || self.punct(i - 1, b'{') || self.punct(i - 1, b'}'))
    }

    /// The line holding byte `at`: its start and end (past its `\n`).
    pub(super) fn line(&self, at: usize) -> (usize, usize) {
        let s = self.text[..at].rfind('\n').map_or(0, |p| p + 1);
        let e = self.text[at..]
            .find('\n')
            .map_or(self.text.len(), |p| at + p + 1);
        (s, e)
    }

    /// Whether tokens `a..=b` are the whole of their line(s).
    pub(super) fn alone(&self, a: usize, b: usize) -> Option<(usize, usize)> {
        let (s, _) = self.line(self.toks[a].1);
        let (_, e) = self.line(self.span(b).1 - 1);
        let (bs, be) = (self.toks[a].1, self.span(b).1);
        (self.text[s..bs].trim().is_empty() && self.text[be..e].trim().is_empty()).then_some((s, e))
    }
}

/// A `let` statement of one name: `let [mut] name[: T] = value;`.
#[derive(Debug)]
pub(super) struct Let {
    /// The `let` token, the name's, the `=`'s and the `;`'s.
    pub(super) at: usize,
    pub(super) name: usize,
    pub(super) eq: usize,
    pub(super) end: usize,
    pub(super) mutable: bool,
    /// The type's text, if written.
    pub(super) ty: Option<String>,
}

pub(super) fn let_at(t: &Tree, i: usize) -> Option<Let> {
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

/// The tokens a `let` at `l` binds its name over: from its `;` to its
/// block's `}`, or to the end of a `let` of the name in the same block
/// (whose value still reads this one). `None` where a deeper `let` or a
/// `for` rebinds the name inside it.
pub(super) fn scope(t: &Tree, l: &Let) -> Option<(usize, usize)> {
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
pub(super) fn uses(t: &Tree, l: &Let, (a, b): (usize, usize)) -> Option<Vec<usize>> {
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

/// An expression occupies a contiguous range of leaves. Nested calls,
/// indices and blocks are groups with a link to their last leaf.
#[derive(Clone, Copy)]
pub(super) struct Expr {
    pub(super) first: usize,
    pub(super) past: usize,
}
impl Let {
    pub(super) fn initializer(&self) -> Expr {
        Expr {
            first: self.eq + 1,
            past: self.end,
        }
    }
}
impl Expr {
    pub(super) fn bytes(self, tree: &Tree) -> (usize, usize) {
        (tree.toks[self.first].1, tree.toks[self.past].1)
    }
}

/// Binding and reference events for a fragment (possibly unbalanced).
/// The metric counts any occurrence of a bound word, even an assignment.
pub(super) enum NameEvent<'a> {
    Open,
    Close,
    Word(&'a str, bool),
}
pub(super) fn name_events(text: &str) -> impl Iterator<Item = NameEvent<'_>> {
    let mut after_let = false;
    scan(text, Mode::Measure)
        .unwrap_or_default()
        .into_iter()
        .filter_map(move |leaf| {
            let event = match leaf.t {
                T::Byte(b'{') => NameEvent::Open,
                T::Byte(b'}') => NameEvent::Close,
                T::Word => {
                    let w = &text[leaf.s..leaf.e];
                    match w {
                        "let" => {
                            after_let = true;
                            return None;
                        }
                        "mut" if after_let => return None,
                        _ if w.as_bytes()[0].is_ascii_digit() => return None,
                        _ => NameEvent::Word(
                            w,
                            after_let && text[leaf.e..].trim_start().starts_with([':', '=']),
                        ),
                    }
                }
                _ => {
                    after_let = false;
                    return None;
                }
            };
            after_let = false;
            Some(event)
        })
}

pub(super) enum Stmt {
    Let(Let),
    Assign { target: usize, rhs: Expr },
    Branch(Expr),
    Eval(Expr),
}
impl Stmt {
    pub(super) fn value(&self) -> Expr {
        match self {
            Self::Let(l) => l.initializer(),
            Self::Assign { rhs, .. } | Self::Branch(rhs) | Self::Eval(rhs) => *rhs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_and_writes_follow_groups() {
        let tree = Tree::new("fn f() { let mut n: [u32; 2] = [0,0]; [n, x] = pair(); a[n] = 1; for i in 0..n { h(o.n); } }").unwrap();
        let l = tree.declarations().next().unwrap();
        let sites = uses(&tree, &l, scope(&tree, &l).unwrap()).unwrap();
        assert_eq!(
            sites.iter().map(|&i| tree.written(i)).collect::<Vec<_>>(),
            [true, false, false]
        );
    }

    #[test]
    fn pattern_binders_block_substitution() {
        for body in ["h(|x| x);", "if let Some(x) = next() { h(x); }"] {
            let text = format!("fn f() {{ let x = 1; {body} }}");
            let t = Tree::new(&text).unwrap();
            let l = t.declarations().next().unwrap();
            assert!(scope(&t, &l).and_then(|s| uses(&t, &l, s)).is_none());
        }
    }
}
