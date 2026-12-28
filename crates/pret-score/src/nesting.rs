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
    // A directive in front of a statement mustn't hide it, or turn
    // #if into a branch. As elsewhere, read both conditional variants.
    if tokens.contains(&Tok::Punct("#")) {
        let code = body
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        return C(&crate::leftovers::tokens(&code, false)).statements();
    }
    C(tokens).statements()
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
        // c_definitions includes the signature when its line ends in
        // the opening brace. Walk that block too. A braced initializer
        // likewise contributes no level.
        while !self.0.is_empty() && !self.eat(";") && !is_punct(self.0.first(), "}") {
            if is_punct(self.0.first(), "{") {
                return self.statement();
            }
            self.0 = &self.0[1..];
        }
        0
    }
}
