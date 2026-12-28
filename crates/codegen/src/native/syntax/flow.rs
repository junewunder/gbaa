//! Control-flow view of a function body, which starts *after* its
//! declarations and ends with the enclosing function's closing brace.
//! Unknown constructs reject the analysis. Nodes keep reads and writes
//! in execution order, including writes after a call returns.
use super::{Mode, T, Tk, scan};
use std::collections::BTreeSet;

/// A read or write of a candidate at a token.
#[derive(Clone, Copy, Debug)]
pub(in crate::native) struct Act {
    pub(in crate::native) name: usize,
    pub(in crate::native) read: bool,
    pub(in crate::native) write: bool,
    pub(in crate::native) tok: usize,
    pub(in crate::native) pc: Option<u32>,
}

#[derive(Default)]
pub(in crate::native) struct Node {
    pub(in crate::native) acts: Vec<Act>,
    pub(in crate::native) succ: Vec<usize>,
}

/// Where a `break` or `continue` goes.
struct Ctx {
    label: Option<String>,
    brk: usize,
    /// A loop's head; none for a labelled block.
    cont: Option<usize>,
}

pub(in crate::native) struct Flow<'a> {
    src: &'a str,
    toks: Vec<Tk>,
    i: usize,
    pub(in crate::native) nodes: Vec<Node>,
    cur: usize,
    ctxs: Vec<Ctx>,
    pub(in crate::native) pc: Option<u32>,
    cands: &'a [String],
    /// Candidates bound again, borrowed `mut` or in a pattern.
    bad: BTreeSet<usize>,
}

type R<T> = Option<T>;

impl<'a> Flow<'a> {
    fn text(&self, j: usize) -> &'a str {
        let t = self.toks[j];
        &self.src[t.s..t.e]
    }
    fn is(&self, j: usize, p: &str) -> bool {
        j < self.toks.len() && matches!(self.toks[j].t, T::P(q) if q == p)
    }
    fn word(&self, j: usize, w: &str) -> bool {
        j < self.toks.len() && self.toks[j].t == T::Word && self.text(j) == w
    }
    fn new_node(&mut self) -> usize {
        self.nodes.push(Node::default());
        self.nodes.len() - 1
    }
    fn edge(&mut self, a: usize, b: usize) {
        self.nodes[a].succ.push(b);
    }
    /// Control goes nowhere from here: what follows starts a node of its
    /// own, which nothing reaches.
    fn dead_end(&mut self) {
        self.cur = self.new_node();
    }
    fn expect(&mut self, p: &str) -> R<()> {
        if !self.is(self.i, p) {
            return None;
        }
        self.i += 1;
        Some(())
    }
    /// The candidate token `j` names, as a variable (not a field, a path's
    /// part or a macro).
    fn cand(&self, j: usize) -> Option<usize> {
        if self.toks[j].t != T::Word {
            return None;
        }
        let n = self.cands.iter().position(|c| c == self.text(j))?;
        let after_dot = j > 0 && (self.is(j - 1, ".") || self.is(j - 1, "::"));
        let path = self.is(j + 1, "::") || self.is(j + 1, "!");
        (!after_dot && !path).then_some(n)
    }
    fn act(&mut self, j: usize, read: bool, write: bool) {
        if let Some(name) = self.cand(j) {
            if j > 0 && self.word(j - 1, "mut") {
                self.bad.insert(name);
            }
            let pc = self.pc;
            self.nodes[self.cur].acts.push(Act {
                name,
                read,
                write,
                tok: j,
                pc,
            });
        }
    }
    /// Candidates in tokens `a..b` bound (a pattern): not split.
    fn binds(&mut self, a: usize, b: usize) {
        for j in a..b {
            if let Some(n) = self.cand(j) {
                self.bad.insert(n);
            }
        }
    }

    /// The end of an expression from `self.i`: the first of `ends` at
    /// depth 0 (not taken). A block inside it may only read: an
    /// assignment, a `let` or a jump there fails.
    fn expr_end(&self, ends: &[&str]) -> R<usize> {
        let mut depth = 0i32;
        let mut brace = 0i32;
        let mut j = self.i;
        while j < self.toks.len() {
            let t = self.toks[j].t;
            if depth == 0 && matches!(t, T::P(p) if ends.contains(&p)) {
                return Some(j);
            }
            match t {
                T::P("(" | "[") => depth += 1,
                T::P("{") => {
                    depth += 1;
                    brace += 1;
                }
                T::P(")" | "]") => depth -= 1,
                T::P("}") => {
                    depth -= 1;
                    brace -= 1;
                }
                _ => {}
            }
            if depth < 0 {
                return None;
            }
            if brace > 0 {
                let assign = matches!(
                    t,
                    T::P(
                        "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "^=" | "&=" | "|=" | "<<=" | ">>="
                    )
                );
                let jump = t == T::Word
                    && ["let", "break", "continue", "return", "loop", "while", "for"]
                        .contains(&self.text(j));
                // A struct literal's `r0: x` would rename a field.
                let field = self.cand(j).is_some() && self.is(j + 1, ":");
                if assign || jump || field || t == T::Label {
                    return None;
                }
            }
            if t == T::Word && self.word(j, "fn") {
                return None;
            }
            j += 1;
        }
        None
    }

    /// Reads of tokens `a..b` in the current node.
    fn reads(&mut self, a: usize, b: usize) {
        for j in a..b {
            self.act(j, true, false);
        }
    }

    fn block(&mut self) -> R<()> {
        self.expect("{")?;
        let pc = self.pc;
        while !self.is(self.i, "}") {
            if self.i >= self.toks.len() {
                return None;
            }
            self.stmt()?;
        }
        self.i += 1;
        self.pc = pc;
        Some(())
    }

    fn find_ctx(&self, label: Option<&str>, cont: bool) -> R<&Ctx> {
        self.ctxs
            .iter()
            .rev()
            .find(|c| match label {
                Some(l) => c.label.as_deref() == Some(l),
                None => c.cont.is_some(),
            })
            .filter(|c| !cont || c.cont.is_some())
    }

    /// `break`, `continue` or `return` at `self.i`, ending at `;`, `,` or
    /// the enclosing `}`.
    fn jump(&mut self) -> R<()> {
        let kw = self.text(self.i).to_string();
        self.i += 1;
        match kw.as_str() {
            "break" | "continue" => {
                let label = (self.i < self.toks.len() && self.toks[self.i].t == T::Label)
                    .then(|| self.text(self.i).to_string());
                if label.is_some() {
                    self.i += 1;
                }
                let cont = kw == "continue";
                let c = self.find_ctx(label.as_deref(), cont)?;
                let to = if cont { c.cont? } else { c.brk };
                if !cont && !self.is(self.i, ";") && !self.is(self.i, ",") && !self.is(self.i, "}")
                {
                    // `break value`: not printed.
                    return None;
                }
                let cur = self.cur;
                self.edge(cur, to);
            }
            _ => {
                let end = self.expr_end(&[";", ",", "}"])?;
                self.reads(self.i, end);
                self.i = end;
            }
        }
        if self.is(self.i, ";") {
            self.i += 1;
        }
        self.dead_end();
        Some(())
    }

    fn stmt(&mut self) -> R<()> {
        let j = self.i;
        let t = self.toks[j].t;
        if t == T::P(";") {
            self.i += 1;
            return Some(());
        }
        if t == T::Label {
            let label = self.text(j).to_string();
            if !self.is(j + 1, ":") {
                return None;
            }
            self.i += 2;
            return self.construct(Some(label));
        }
        if t == T::P("{") {
            return self.block();
        }
        if t != T::Word {
            return self.expr_stmt(&[";", "}"]);
        }
        match self.text(j) {
            "loop" | "for" | "while" => self.construct(None),
            "unsafe" if self.is(j + 1, "{") => {
                self.i += 1;
                self.block()
            }
            "if" => self.if_stmt(),
            "match" => self.match_stmt(),
            "let" => self.let_stmt(),
            "break" | "continue" | "return" => self.jump(),
            "fn" | "impl" | "struct" | "use" | "mod" | "const" | "static" => None,
            "pc" if self.is(j + 1, "(") && self.is(j + 3, ")") && self.is(j + 4, ";") => {
                let h = self.text(j + 2).strip_prefix("0x")?;
                self.pc = Some(u32::from_str_radix(h, 16).ok()?);
                self.i += 5;
                Some(())
            }
            _ => self.expr_stmt(&[";", "}"]),
        }
    }

    /// A loop, a `for`, a `while` or a labelled block.
    fn construct(&mut self, label: Option<String>) -> R<()> {
        let x = self.new_node();
        if self.is(self.i, "{") {
            label.as_ref()?;
            self.ctxs.push(Ctx {
                label,
                brk: x,
                cont: None,
            });
            self.block()?;
            self.ctxs.pop();
            let cur = self.cur;
            self.edge(cur, x);
            self.cur = x;
            return Some(());
        }
        let kw = self.text(self.i).to_string();
        self.i += 1;
        let h = self.new_node();
        match kw.as_str() {
            "loop" => {
                let cur = self.cur;
                self.edge(cur, h);
                self.cur = h;
            }
            "for" => {
                let mut k = self.i;
                while !self.word(k, "in") {
                    if k >= self.toks.len() || self.is(k, "{") {
                        return None;
                    }
                    k += 1;
                }
                self.binds(self.i, k);
                self.i = k + 1;
                let end = self.expr_end(&["{"])?;
                self.reads(self.i, end);
                self.i = end;
                let cur = self.cur;
                self.edge(cur, h);
                self.edge(h, x);
                self.cur = self.new_node();
                let b = self.cur;
                self.edge(h, b);
            }
            "while" => {
                if self.word(self.i, "let") {
                    return None;
                }
                let cur = self.cur;
                self.edge(cur, h);
                self.cur = h;
                let end = self.expr_end(&["{"])?;
                self.reads(self.i, end);
                self.i = end;
                self.edge(h, x);
                self.cur = self.new_node();
                let b = self.cur;
                self.edge(h, b);
            }
            _ => return None,
        }
        self.ctxs.push(Ctx {
            label,
            brk: x,
            cont: Some(h),
        });
        self.block()?;
        self.ctxs.pop();
        let cur = self.cur;
        self.edge(cur, h);
        self.cur = x;
        Some(())
    }

    fn if_stmt(&mut self) -> R<()> {
        self.i += 1;
        if self.word(self.i, "let") {
            return None;
        }
        let end = self.expr_end(&["{"])?;
        self.reads(self.i, end);
        self.i = end;
        let c = self.cur;
        let join = self.new_node();
        self.cur = self.new_node();
        let t = self.cur;
        self.edge(c, t);
        self.block()?;
        let cur = self.cur;
        self.edge(cur, join);
        if self.word(self.i, "else") {
            self.i += 1;
            self.cur = self.new_node();
            let e = self.cur;
            self.edge(c, e);
            if self.word(self.i, "if") {
                self.if_stmt()?;
            } else {
                self.block()?;
            }
            let cur = self.cur;
            self.edge(cur, join);
        } else {
            self.edge(c, join);
        }
        self.cur = join;
        Some(())
    }

    fn match_stmt(&mut self) -> R<()> {
        self.i += 1;
        let end = self.expr_end(&["{"])?;
        self.reads(self.i, end);
        self.i = end + 1;
        let s = self.cur;
        let join = self.new_node();
        let pc = self.pc;
        while !self.is(self.i, "}") {
            // The pattern, and a guard.
            let mut k = self.i;
            let mut guard = None;
            let mut depth = 0;
            while !(depth == 0 && self.is(k, "=>")) {
                if k >= self.toks.len() {
                    return None;
                }
                match self.toks[k].t {
                    T::P("(" | "[" | "{") => depth += 1,
                    T::P(")" | "]" | "}") => depth -= 1,
                    _ => {}
                }
                if depth == 0 && guard.is_none() && self.word(k, "if") {
                    guard = Some(k);
                }
                k += 1;
            }
            self.binds(self.i, guard.unwrap_or(k));
            self.cur = self.new_node();
            let a = self.cur;
            self.edge(s, a);
            if let Some(g) = guard {
                self.reads(g + 1, k);
            }
            self.i = k + 1;
            if self.is(self.i, "{") {
                self.block()?;
            } else if self.toks.get(self.i).is_some_and(|t| t.t == T::Word)
                && ["break", "continue", "return"].contains(&self.text(self.i))
            {
                self.jump()?;
            } else {
                let end = self.expr_end(&[",", "}"])?;
                self.reads(self.i, end);
                self.i = end;
            }
            if self.is(self.i, ",") {
                self.i += 1;
            }
            let cur = self.cur;
            self.edge(cur, join);
            self.pc = pc;
            if self.i >= self.toks.len() {
                return None;
            }
        }
        self.i += 1;
        self.cur = join;
        Some(())
    }

    fn let_stmt(&mut self) -> R<()> {
        self.i += 1;
        let end = self.expr_end(&[";"])?;
        // The pattern ends at `:` or `=`, at depth 0.
        let mut k = self.i;
        let mut depth = 0;
        while k < end {
            match self.toks[k].t {
                T::P("(" | "[") => depth += 1,
                T::P(")" | "]") => depth -= 1,
                T::P(":" | "=") if depth == 0 => break,
                _ => {}
            }
            k += 1;
        }
        self.binds(self.i, k);
        // The type, to `=`.
        while k < end && !self.is(k, "=") {
            k += 1;
        }
        if k < end {
            self.reads(k + 1, end);
        }
        self.i = end + 1;
        Some(())
    }

    /// `e;`, `x = e;`, `x op= e;`, `(a, b) = e;`, `[a, b] = e;` or a
    /// block's value `e` before its `}`.
    fn expr_stmt(&mut self, ends: &[&str]) -> R<()> {
        let end = self.expr_end(ends)?;
        let a = self.i;
        // The assignment at depth 0.
        let mut depth = 0;
        let mut eq = None;
        for (k, tk) in self.toks.iter().enumerate().take(end).skip(a) {
            match tk.t {
                T::P("(" | "[" | "{") => depth += 1,
                T::P(")" | "]" | "}") => depth -= 1,
                T::P(
                    "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "^=" | "&=" | "|=" | "<<=" | ">>=",
                ) if depth == 0 => {
                    eq = Some(k);
                    break;
                }
                _ => {}
            }
        }
        match eq {
            None => self.reads(a, end),
            Some(q) => {
                self.reads(q + 1, end);
                let compound = !self.is(q, "=");
                if q == a + 1 && self.cand(a).is_some() {
                    self.act(a, compound, true);
                } else if q > a + 1
                    && (self.is(a, "(") && self.is(q - 1, ")")
                        || self.is(a, "[") && self.is(q - 1, "]"))
                    && !compound
                    && (a + 1..q - 1).all(|k| {
                        self.is(k, ",")
                            || self.toks[k].t == T::Word
                                && (self.is(k - 1, "(")
                                    || self.is(k - 1, "[")
                                    || self.is(k - 1, ","))
                    })
                {
                    for k in a + 1..q - 1 {
                        self.act(k, false, true);
                    }
                } else {
                    self.reads(a, q);
                }
            }
        }
        self.i = end;
        if self.is(self.i, ";") {
            self.i += 1;
        }
        Some(())
    }
}

impl<'a> Flow<'a> {
    pub(in crate::native) fn parse(body: &'a str, cands: &'a [String]) -> Option<Self> {
        let toks = scan(body, Mode::Flow)?;
        let mut p = Flow {
            src: body,
            toks,
            i: 0,
            nodes: vec![Node::default()],
            cur: 0,
            ctxs: Vec::new(),
            pc: None,
            cands,
            bad: BTreeSet::new(),
        };
        while p.i < p.toks.len() {
            if p.is(p.i, "}") {
                // The function's closing brace: the rest is another item.
                break;
            }
            p.stmt()?;
        }
        Some(p)
    }
    pub(in crate::native) fn span(&self, i: usize) -> (usize, usize) {
        let leaf = self.toks[i];
        (leaf.s, leaf.e)
    }
    pub(in crate::native) fn accounted(&self, n: usize, seen: usize) -> bool {
        !self.bad.contains(&n)
            && seen != 0
            && self
                .toks
                .iter()
                .enumerate()
                .filter(|(j, t)| t.t == T::Word && self.text(*j) == self.cands[n])
                .count()
                == seen
    }
}
