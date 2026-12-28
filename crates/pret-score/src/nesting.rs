//! Maximum control-flow depth. Plain braces, including expression blocks
//! in the lift's conditions, add no level.

use crate::leftovers::{Tok, is_ident, is_punct};
use syn::Expr;
use syn::visit::{self, Visit};

pub(super) fn rust_depth(body: &str) -> u64 {
    let block = match syn::parse_str::<syn::Block>(&format!("{{{body}\n}}")) {
        Ok(block) => block,
        Err(e) => {
            eprintln!("pret-score: cannot measure nesting in Rust body: {e}");
            return 0;
        }
    };
    let mut visitor = Depth { depth: 0, max: 0 };
    visitor.visit_block(&block);
    visitor.max
}

struct Depth {
    depth: u64,
    max: u64,
}

impl Depth {
    fn nested(&mut self, visit: impl FnOnce(&mut Self)) {
        self.depth += 1;
        self.max = self.max.max(self.depth);
        visit(self);
        self.depth -= 1;
    }
}

impl<'ast> Visit<'ast> for Depth {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        match expr {
            Expr::If(_)
            | Expr::Loop(_)
            | Expr::While(_)
            | Expr::ForLoop(_)
            | Expr::Match(_)
            | Expr::Block(syn::ExprBlock { label: Some(_), .. }) => {
                self.nested(|v| visit::visit_expr(v, expr));
            }
            _ => visit::visit_expr(self, expr),
        }
    }

    fn visit_expr_if(&mut self, branch: &'ast syn::ExprIf) {
        self.visit_expr(&branch.cond);
        self.visit_block(&branch.then_branch);
        if let Some((_, other)) = &branch.else_branch {
            // Bypass visit_expr's increment only for a direct else if.
            match other.as_ref() {
                Expr::If(next) => self.visit_expr_if(next),
                expr => self.visit_expr(expr),
            }
        }
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        self.nested(|v| visit::visit_arm(v, arm));
    }
}

pub(super) fn c_depth(body: &str, tokens: &[Tok]) -> u64 {
    if tokens.contains(&Tok::Punct("#")) {
        let code = select_branches(body);
        return C(&crate::leftovers::tokens(&code, false)).statements();
    }
    C(tokens).statements()
}

// A pair of alternative headers can share a body, or even a closing
// brace. Give the statement parser only one branch of each group.
fn select_branches(body: &str) -> String {
    let mut code = String::new();
    let mut active = true;
    let mut groups = Vec::new();
    for line in body.lines() {
        let Some(directive) = line.trim_start().strip_prefix('#') else {
            if active {
                code.push_str(line);
                code.push('\n');
            }
            continue;
        };
        let directive = directive.trim_start();
        let end = directive
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(directive.len());
        let (kind, arg) = directive.split_at(end);
        match kind {
            "if" | "ifdef" | "ifndef" => {
                let take = condition_enabled(arg) != (kind == "ifndef");
                groups.push((active, take));
                active &= take;
            }
            "elif" | "else" => {
                if let Some((parent, taken)) = groups.last_mut() {
                    let take = !*taken && (kind == "else" || condition_enabled(arg));
                    active = *parent && take;
                    *taken |= take;
                }
            }
            "endif" => {
                if let Some((parent, _)) = groups.pop() {
                    active = parent;
                }
            }
            _ => {}
        }
    }
    code
}

// Approximate the retail US builds (no debug or optional fixes).
// Handle simple flag tests and their conjunctions/disjunctions, without
// expanding includes or evaluating version arithmetic.
fn condition_enabled(arg: &str) -> bool {
    let expr = arg.split_once('/').map_or(arg, |(code, _)| code);
    expr.split("||").any(|or_term| {
        or_term.split("&&").all(|term| {
            let term = term.trim();
            let flag = term.strip_prefix('!').unwrap_or(term).trim_start();
            let flag = flag
                .strip_prefix("defined")
                .unwrap_or(flag)
                .trim_matches([' ', '(', ')']);
            matches!(flag, "1" | "REGION_US") != term.starts_with('!')
        })
    })
}

// Consume one statement at a time so a braceless body ends at the right
// place, including a nested if's own else or a do's trailing while.
struct C<'a>(&'a [Tok]);

impl C<'_> {
    fn eat(&mut self, s: &str) -> bool {
        if is_ident(self.0.first(), s) || is_punct(self.0.first(), s) {
            self.0 = &self.0[1..];
            true
        } else {
            false
        }
    }

    fn condition(&mut self) {
        if !self.eat("(") {
            return;
        }
        let mut depth = 1;
        while depth > 0 && !self.0.is_empty() {
            if self.eat("(") {
                depth += 1;
            } else if self.eat(")") {
                depth -= 1;
            } else {
                self.0 = &self.0[1..];
            }
        }
    }

    // Stacked case labels introduce just one arm, even on a switch
    // with a single braceless statement.
    fn case_labels(&mut self) -> bool {
        let mut found = false;
        while self.eat("case") || self.eat("default") {
            found = true;
            while !self.0.is_empty() && !self.eat(":") && !is_punct(self.0.first(), "}") {
                self.0 = &self.0[1..];
            }
        }
        found
    }

    fn statements(&mut self) -> u64 {
        let mut max = 0;
        let mut arm = 0;
        while !self.0.is_empty() && !self.eat("}") {
            // All following statements in this block belong to an arm.
            if self.case_labels() {
                arm = 1;
            }
            max = max.max(arm + self.statement());
        }
        max
    }

    fn statement(&mut self) -> u64 {
        if self.eat("{") {
            return self.statements();
        }
        if self.eat("if") {
            self.condition();
            let then = self.statement();
            if !self.eat("else") {
                return 1 + then;
            }
            let chain = is_ident(self.0.first(), "if");
            let other = self.statement();
            return (1 + then).max(other + u64::from(!chain));
        }
        if self.eat("while") || self.eat("for") || self.eat("switch") {
            self.condition();
            return 1 + u64::from(self.case_labels()) + self.statement();
        }
        if self.eat("do") {
            let body = self.statement();
            if self.eat("while") {
                self.condition();
                self.eat(";");
            }
            return 1 + body;
        }
        if matches!(self.0.first(), Some(Tok::Ident(_))) && is_punct(self.0.get(1), ":") {
            self.0 = &self.0[2..];
            return self.statement();
        }
        // A statement macro can supply its own semicolon. Leave the next
        // control keyword for the caller, but always advance over an
        // initial stray keyword (e.g. an orphan else).
        let start = self.0.len();
        let mut depth = 0usize;
        while let Some(tok) = self.0.first() {
            match tok {
                Tok::Punct("(" | "[") => depth += 1,
                Tok::Punct(")" | "]") => depth = depth.saturating_sub(1),
                _ if depth != 0 => {}
                Tok::Ident(word)
                    if self.0.len() < start
                        && matches!(
                            word.as_str(),
                            "if" | "else" | "for" | "while" | "do" | "switch" | "case" | "default"
                        ) =>
                {
                    break;
                }
                // Includes signatures ending in an opening brace and
                // braced initializers. Neither adds a level.
                Tok::Punct("{") => return self.statement(),
                Tok::Punct("}") => break,
                Tok::Punct(";") => {
                    self.0 = &self.0[1..];
                    break;
                }
                _ => {}
            }
            self.0 = &self.0[1..];
        }
        0
    }
}
