//! Which parts of a script can reach an order.
//!
//! Most of a script draws. Only what an order depends on is converted, so a
//! table or a coloured line never stops a strategy.

use std::collections::{HashMap, HashSet};

use pinewasm_syntax::ast::{Expr, FuncDef, Stmt};

/// The calls that place, change or limit orders.
pub fn is_order(callee: &str) -> bool {
    matches!(
        callee,
        "strategy.entry"
            | "strategy.order"
            | "strategy.exit"
            | "strategy.close"
            | "strategy.close_all"
            | "strategy.cancel"
            | "strategy.cancel_all"
    ) || callee.starts_with("strategy.risk.")
}

/// The names orders depend on.
#[derive(Debug, Default)]
pub struct Live {
    names: HashSet<String>,
    /// Functions that place orders.
    pub ordering: HashSet<String>,
}

impl Live {
    /// Works out what the statements' orders depend on.
    pub fn new(statements: &[&Stmt], functions: &HashMap<String, &FuncDef>) -> Self {
        let mut live = Self::default();
        // Each round can only add names, and there are only so many.
        loop {
            let before = live.names.len() + live.ordering.len();
            for (name, function) in functions {
                if function.body.iter().any(|s| live.places_order(s)) {
                    live.ordering.insert(name.clone());
                }
                if live.names.contains(name) || live.ordering.contains(name) {
                    for statement in &function.body {
                        live.follow_all(statement);
                    }
                    for default in function.params.iter().filter_map(|p| p.default.as_ref()) {
                        live.read(default);
                    }
                }
            }
            for statement in statements {
                live.follow(statement);
            }
            if live.names.len() + live.ordering.len() == before {
                return live;
            }
        }
    }

    /// Whether orders depend on `name`.
    pub fn has(&self, name: &str) -> bool {
        self.names.contains(head(name))
    }

    /// Whether the statement places an order or changes something an order
    /// depends on.
    pub fn needs(&self, statement: &Stmt) -> bool {
        self.matters(statement, true)
    }

    /// `leaves` says whether leaving the loop around the statement matters,
    /// which it does once something else in that loop does.
    fn matters(&self, statement: &Stmt, leaves: bool) -> bool {
        if self.places_order(statement) {
            return true;
        }
        match statement {
            Stmt::Assign { name, .. } | Stmt::Reassign { name, .. } => self.has(&name.name),
            Stmt::Destructure { targets, .. } => targets.iter().any(|t| self.has(&t.name)),
            Stmt::Expr { expr, .. } => self.changes(expr),
            Stmt::Break { .. } | Stmt::Continue { .. } => leaves,
            _ => {
                let is_loop = matches!(statement, Stmt::For(_) | Stmt::ForIn(_) | Stmt::While(_));
                let mut needed = false;
                each_block(statement, &mut |block| {
                    needed |= block.iter().any(|s| self.matters(s, leaves && !is_loop));
                });
                needed
            }
        }
    }

    fn places_order(&self, statement: &Stmt) -> bool {
        let calls = |expr: &Expr| {
            let mut found = false;
            expr.for_each_ident(&mut |word| {
                found |= is_order(&word.name) || self.ordering.contains(&word.name);
            });
            found
        };
        match statement {
            Stmt::Assign { value, .. }
            | Stmt::Reassign { value, .. }
            | Stmt::Destructure { value, .. } => calls(value),
            Stmt::Expr { expr, .. } => calls(expr),
            _ => {
                let mut found = false;
                each_block(statement, &mut |block| {
                    found |= block.iter().any(|s| self.places_order(s));
                });
                found
            }
        }
    }

    /// Whether a call changes a live list, map or object, as `xs.push(1)`
    /// and `array.push(xs, 1)` do.
    fn changes(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Call { callee, args, .. } => {
                let family = head(&callee.name);
                let first = args.first().map(|arg| &arg.value);
                (callee.name.contains('.') && self.has(family))
                    || (matches!(family, "array" | "map" | "matrix")
                        && matches!(first, Some(Expr::Ident(word)) if self.has(&word.name)))
            }
            Expr::MethodCall { receiver, .. } => {
                let mut found = false;
                receiver.for_each_ident(&mut |word| found |= self.has(&word.name));
                found
            }
            _ => false,
        }
    }

    /// Adds what a needed statement reads.
    fn follow(&mut self, statement: &Stmt) {
        if !self.needs(statement) {
            return;
        }
        match statement {
            Stmt::Assign { value, .. }
            | Stmt::Reassign { value, .. }
            | Stmt::Destructure { value, .. } => self.read(value),
            Stmt::Expr { expr, .. } => self.read(expr),
            _ => {
                self.read_headers(statement);
                each_block(statement, &mut |block| {
                    for statement in block {
                        self.follow(statement);
                    }
                });
            }
        }
    }

    /// Adds what a statement of a needed function reads, needed or not.
    fn follow_all(&mut self, statement: &Stmt) {
        statement.for_each_read_ident(&mut |word| self.add(&word.name));
    }

    fn read_headers(&mut self, statement: &Stmt) {
        match statement {
            Stmt::If(s) => self.read(&s.cond),
            Stmt::Once(s) => s.cond.iter().for_each(|cond| self.read(cond)),
            Stmt::For(s) => {
                self.read(&s.start);
                self.read(&s.end);
                s.step.iter().for_each(|step| self.read(step));
            }
            Stmt::ForIn(s) => self.read(&s.iterable),
            Stmt::While(s) => self.read(&s.cond),
            Stmt::Switch(s) => {
                s.subject.iter().for_each(|subject| self.read(subject));
                let labels = s.arms.iter().filter_map(|arm| arm.label.as_ref());
                labels.for_each(|label| self.read(label));
            }
            _ => {}
        }
    }

    fn read(&mut self, expr: &Expr) {
        // The words an order carries for people and alerts change nothing.
        if let Expr::Call { callee, args, .. } = expr
            && is_order(&callee.name)
        {
            for arg in args {
                let words = |name: &str| name.contains("comment") || name.contains("alert");
                if !arg.name.as_ref().is_some_and(|name| words(&name.name)) {
                    self.read(&arg.value);
                }
            }
            return;
        }
        expr.for_each_ident(&mut |word| self.add(&word.name));
    }

    /// Adds a name an order depends on. `array.get` names no list: the list
    /// is its input.
    fn add(&mut self, name: &str) {
        let name = head(name);
        if !matches!(name, "array" | "map" | "matrix") {
            self.names.insert(name.to_owned());
        }
    }
}

/// The part of a dotted name before its first dot.
fn head(name: &str) -> &str {
    name.split('.').next().unwrap_or(name)
}

/// Calls `see` for each block directly inside the statement.
pub fn each_block<'a>(statement: &'a Stmt, see: &mut dyn FnMut(&'a [Stmt])) {
    match statement {
        Stmt::If(s) => {
            see(&s.then_branch);
            s.else_branch.iter().for_each(|block| see(block));
        }
        Stmt::Once(s) => see(&s.body),
        Stmt::For(s) => see(&s.body),
        Stmt::ForIn(s) => see(&s.body),
        Stmt::While(s) => see(&s.body),
        Stmt::Switch(s) => s.arms.iter().for_each(|arm| see(&arm.body)),
        _ => {}
    }
}
