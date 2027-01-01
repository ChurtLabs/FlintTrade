//! Which parts of a script can reach an order.
//!
//! Most of a script draws. Only what an order depends on is converted, so a
//! table or a coloured line never stops a strategy.

use std::collections::{HashMap, HashSet};

use pinewasm_syntax::ast::{
    AnnotationKind, Expr, FieldTypeKind, FuncDef, Stmt, SwitchStmt, TypeDecl,
};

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

/// The methods that change the list, map or grid they are called on.
const CHANGES: &[&str] = &[
    "push",
    "unshift",
    "insert",
    "set",
    "pop",
    "shift",
    "remove",
    "clear",
    "fill",
    "reverse",
    "sort",
    "concat",
    "put",
    "put_all",
    "add_row",
    "add_col",
    "remove_row",
    "remove_col",
    "swap_rows",
    "swap_columns",
    "reshape",
];

/// The names orders depend on.
#[derive(Debug, Default)]
pub struct Live {
    names: HashSet<String>,
    /// The fields of own types that are read, and methods that are called.
    pub fields: HashSet<String>,
    /// What the script asks to be `na`, by the last part of its name.
    pub asked: HashSet<String>,
    /// The order calls of the script.
    pub orders: HashSet<String>,
    /// Functions that place orders.
    pub ordering: HashSet<String>,
    /// Functions that change a list or an object.
    changing: HashSet<String>,
    /// Names a list or an object is changed through.
    changed: HashSet<String>,
}

impl Live {
    /// Works out what the statements' orders depend on.
    pub fn new(
        statements: &[&Stmt],
        functions: &HashMap<String, &FuncDef>,
        types: &HashMap<String, &TypeDecl>,
    ) -> Self {
        let mut live = Self::default();
        live.find_changes(statements, functions);
        // Each round can only add names, and there are only so many.
        loop {
            let before = live.size();
            for (name, function) in functions {
                if function.body.iter().any(|s| live.places_order(s)) {
                    live.ordering.insert(name.clone());
                }
                let is_method = function.receiver.is_some() && live.has_method(name);
                if live.has(name) || is_method || live.ordering.contains(name) {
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
            for (name, own) in types {
                if live.names.contains(name) {
                    for field in &own.fields {
                        if let FieldTypeKind::Named(inner) = &field.ty.kind {
                            live.names.insert(inner.clone());
                        }
                    }
                }
            }
            if live.size() == before {
                return live;
            }
        }
    }

    fn size(&self) -> usize {
        self.names.len() + self.fields.len() + self.asked.len() + self.ordering.len()
    }

    /// Finds which functions and through which names lists and objects change.
    fn find_changes(&mut self, statements: &[&Stmt], functions: &HashMap<String, &FuncDef>) {
        let bodies = functions.values().flat_map(|function| &function.body);
        let all: Vec<&Stmt> = statements.iter().copied().chain(bodies).collect();
        for statement in &all {
            visit_statement(statement, &mut |expr| {
                if let Expr::Call { callee, .. } = expr
                    && is_order(&callee.name)
                {
                    self.orders.insert(callee.name.clone());
                }
                true
            });
        }
        loop {
            let before = self.changing.len() + self.changed.len();
            for (name, function) in functions {
                let mut found = false;
                for statement in &function.body {
                    statement.for_each_reassigned_name(&mut |to| found |= to.name.contains('.'));
                    visit_statement(statement, &mut |expr| {
                        found |= self.is_change(expr);
                        true
                    });
                }
                if found {
                    self.changing.insert(name.clone());
                }
            }
            for statement in &all {
                statement.for_each_reassigned_name(&mut |to| {
                    if to.name.contains('.') {
                        self.changed.insert(head(&to.name).to_owned());
                    }
                });
                visit_statement(statement, &mut |expr| {
                    if self.is_change(expr) {
                        for_each_part(expr, &mut |word| {
                            self.changed.insert(head(word).to_owned());
                        });
                    }
                    true
                });
            }
            if self.changing.len() + self.changed.len() == before {
                return;
            }
        }
    }

    /// Whether orders depend on `name`.
    pub fn has(&self, name: &str) -> bool {
        self.names.contains(head(name))
    }

    /// Whether orders depend on a method.
    pub fn has_method(&self, name: &str) -> bool {
        self.fields.contains(name)
    }

    /// Whether a function changes a list or an object.
    pub fn is_changing(&self, function: &str) -> bool {
        self.changing.contains(function)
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
            Stmt::Assign { name, value, .. } => self.has(&name.name) || self.changes(value),
            Stmt::Reassign { name, value, .. } => {
                let field = name.name.rsplit_once('.').map(|(_, field)| field);
                let is_read = field.is_none_or(|field| self.fields.contains(field));
                (self.has(&name.name) && is_read) || self.changes(value)
            }
            Stmt::Destructure { targets, value, .. } => {
                targets.iter().any(|t| self.has(&t.name)) || self.changes(value)
            }
            Stmt::Expr { expr, .. } => self.changes(expr),
            Stmt::Break { .. } | Stmt::Continue { .. } => leaves,
            _ => {
                let is_loop = matches!(statement, Stmt::For(_) | Stmt::ForIn(_) | Stmt::While(_));
                let mut needed = false;
                each_header(statement, &mut |header| needed |= self.changes(header));
                each_block(statement, &mut |block| {
                    needed |= block.iter().any(|s| self.matters(s, leaves && !is_loop));
                });
                needed
            }
        }
    }

    fn places_order(&self, statement: &Stmt) -> bool {
        let mut found = false;
        visit_statement(statement, &mut |expr| {
            let called = match expr {
                Expr::Call { callee, .. } => callee.name.as_str(),
                Expr::MethodCall { method, .. } => method.name.as_str(),
                _ => return true,
            };
            let last = called.rsplit('.').next().unwrap_or(called);
            found |= is_order(called) || self.ordering.contains(last);
            true
        });
        found
    }

    /// Whether a value changes a live list or object somewhere inside it.
    fn changes(&self, expr: &Expr) -> bool {
        let mut found = false;
        visit(expr, &mut |part| {
            found |= self.is_live_change(part);
            true
        });
        found
    }

    /// Whether a call changes a list, map or object, as `xs.push(1)`,
    /// `array.push(xs, 1)` and functions that do so.
    fn is_change(&self, expr: &Expr) -> bool {
        let called = match expr {
            Expr::Call { callee, .. } => callee.name.as_str(),
            Expr::MethodCall { method, .. } => {
                return CHANGES.contains(&method.name.as_str())
                    || self.changing.contains(&method.name);
            }
            _ => return false,
        };
        match called.rsplit_once('.') {
            Some((_, last)) => CHANGES.contains(&last) || self.changing.contains(last),
            None => self.changing.contains(called),
        }
    }

    /// Whether a call changes a list or an object orders depend on.
    pub fn is_live_change(&self, expr: &Expr) -> bool {
        if !self.is_change(expr) {
            return false;
        }
        let (name, is_own) = match expr {
            Expr::Call { callee, .. } => {
                let last = callee.name.rsplit('.').next().unwrap_or(&callee.name);
                (callee.name.as_str(), self.changing.contains(last))
            }
            Expr::MethodCall { method, .. } => ("", self.changing.contains(&method.name)),
            _ => return false,
        };
        // What is changed is the first input, whatever else the call reads.
        // A function may change any of its inputs, and the script's own lists.
        if is_own {
            let mut found = self.has(name);
            for_each_part(expr, &mut |word| found |= self.has(word));
            return found;
        }
        let first = match expr {
            Expr::Call { callee, args, .. } => match head(&callee.name) {
                "array" | "map" | "matrix" => args.first().map(|arg| &arg.value),
                family => return self.has(family),
            },
            Expr::MethodCall { receiver, .. } => Some(&**receiver),
            _ => None,
        };
        let mut found = false;
        if let Some(first) = first {
            first.for_each_ident(&mut |word| found |= self.has(&word.name));
        }
        found
    }

    /// Adds what a needed statement reads.
    fn follow(&mut self, statement: &Stmt) {
        self.follow_alias(statement);
        if !self.needs(statement) {
            return;
        }
        match statement {
            Stmt::Assign {
                value, annotation, ..
            } => {
                if let Some(AnnotationKind::Named(own)) = annotation.as_ref().map(|a| &a.kind) {
                    self.names.insert(own.clone());
                }
                self.read(value);
            }
            Stmt::Reassign { value, .. } | Stmt::Destructure { value, .. } => self.read(value),
            Stmt::Expr { expr, .. } => self.read(expr),
            _ => {
                each_header(statement, &mut |header| self.read(header));
                each_block(statement, &mut |block| {
                    for statement in block {
                        self.follow(statement);
                    }
                });
            }
        }
    }

    /// Another name for a live list or object is live too when something is
    /// changed through it.
    fn follow_alias(&mut self, statement: &Stmt) {
        let (name, of) = match statement {
            Stmt::Assign { name, value, .. } | Stmt::Reassign { name, value, .. } => (name, value),
            Stmt::ForIn(s) => (&s.element, &s.iterable),
            _ => {
                each_block(statement, &mut |block| {
                    for statement in block {
                        self.follow_alias(statement);
                    }
                });
                return;
            }
        };
        if self.changed.contains(head(&name.name)) {
            let hands_on = matches!(statement, Stmt::ForIn(_)) || hands_on(of);
            let mut found = false;
            of.for_each_ident(&mut |word| {
                let is_changed = hands_on || self.changed.contains(head(&word.name));
                found |= is_changed && self.has(&word.name);
            });
            if found {
                self.names.insert(head(&name.name).to_owned());
            }
        }
        if let Stmt::ForIn(s) = statement {
            for statement in &s.body {
                self.follow_alias(statement);
            }
        }
    }

    /// Adds what a statement of a needed function reads, needed or not.
    fn follow_all(&mut self, statement: &Stmt) {
        visit_statement(statement, &mut |expr| {
            self.see(expr);
            true
        });
    }

    fn read(&mut self, expr: &Expr) {
        visit(expr, &mut |part| {
            // The words an order carries for people and alerts change nothing.
            if let Expr::Call { callee, args, .. } = part
                && is_order(&callee.name)
            {
                for arg in args {
                    let words = |name: &str| name.contains("comment") || name.contains("alert");
                    if !arg.name.as_ref().is_some_and(|name| words(&name.name)) {
                        self.read(&arg.value);
                    }
                }
                return false;
            }
            self.see(part);
            true
        });
    }

    /// Adds the names one part of a value holds itself.
    fn see(&mut self, part: &Expr) {
        match part {
            Expr::Ident(word) => self.add(&word.name),
            Expr::Call {
                callee,
                args,
                type_args,
                ..
            } => {
                self.add(&callee.name);
                type_args.iter().for_each(|own| self.add(&own.name));
                if let ("na", [of]) = (callee.name.as_str(), args.as_slice())
                    && let Expr::Ident(word) | Expr::FieldAccess { field: word, .. } = &of.value
                {
                    let last = word.name.rsplit('.').next().unwrap_or(&word.name);
                    self.asked.insert(last.to_owned());
                }
            }
            Expr::MethodCall { method: word, .. } | Expr::FieldAccess { field: word, .. } => {
                self.fields.insert(word.name.clone());
            }
            _ => {}
        }
    }

    /// Adds a name an order depends on. `array.get` names no list: the list
    /// is its input.
    fn add(&mut self, name: &str) {
        let mut parts = name.split('.');
        let name = parts.next().unwrap_or(name);
        if !matches!(name, "array" | "map" | "matrix") {
            self.names.insert(name.to_owned());
            self.fields.extend(parts.map(str::to_owned));
        }
    }
}

/// Whether a value is a list or an object the script already has, not one
/// worked out.
fn hands_on(expr: &Expr) -> bool {
    let method = match expr {
        Expr::Ident(_) | Expr::FieldAccess { .. } => return true,
        Expr::Call { callee, .. } => callee.name.rsplit('.').next(),
        Expr::MethodCall { method, .. } => Some(method.name.as_str()),
        _ => None,
    };
    matches!(method, Some("get" | "first" | "last"))
}

/// Calls `see` with the names a call is made on or given, not its own.
fn for_each_part(call: &Expr, see: &mut dyn FnMut(&str)) {
    let (receiver, args) = match call {
        Expr::Call { callee, args, .. } => {
            if callee.name.contains('.') {
                see(&callee.name);
            }
            (None, args)
        }
        Expr::MethodCall { receiver, args, .. } => (Some(receiver), args),
        _ => return,
    };
    if let Some(receiver) = receiver {
        receiver.for_each_ident(&mut |word| see(&word.name));
    }
    for arg in args {
        arg.value.for_each_ident(&mut |word| see(&word.name));
    }
}

/// Calls `see` for a value and everything inside it, outermost first. Where
/// it answers no, nothing further in is looked at.
pub fn visit<'a>(expr: &'a Expr, see: &mut dyn FnMut(&'a Expr) -> bool) {
    if !see(expr) {
        return;
    }
    match expr {
        Expr::Int { .. }
        | Expr::Float { .. }
        | Expr::Bool { .. }
        | Expr::Na { .. }
        | Expr::Str { .. }
        | Expr::Color { .. }
        | Expr::Ident(_) => {}
        Expr::Unary { operand, .. } => visit(operand, see),
        Expr::Binary { lhs, rhs, .. } => {
            visit(lhs, see);
            visit(rhs, see);
        }
        Expr::Ternary {
            cond,
            then_e,
            else_e,
            ..
        } => {
            visit(cond, see);
            visit(then_e, see);
            visit(else_e, see);
        }
        Expr::Call { args, .. } => args.iter().for_each(|arg| visit(&arg.value, see)),
        Expr::MethodCall { receiver, args, .. } => {
            visit(receiver, see);
            args.iter().for_each(|arg| visit(&arg.value, see));
        }
        Expr::FieldAccess { receiver, .. } => visit(receiver, see),
        Expr::History { target, offset, .. } => {
            visit(target, see);
            visit(offset, see);
        }
        Expr::Group { inner, .. } => visit(inner, see),
        Expr::If(choice) => {
            visit(&choice.cond, see);
            let otherwise = choice.else_branch.iter().flatten();
            for statement in choice.then_branch.iter().chain(otherwise) {
                visit_statement(statement, see);
            }
        }
        Expr::Switch(choice) => visit_switch(choice, see),
        Expr::Loop(statement) => visit_statement(statement, see),
        Expr::Tuple { elements, .. } => elements.iter().for_each(|element| visit(element, see)),
    }
}

fn visit_switch<'a>(choice: &'a SwitchStmt, see: &mut dyn FnMut(&'a Expr) -> bool) {
    choice
        .subject
        .iter()
        .for_each(|subject| visit(subject, see));
    for arm in &choice.arms {
        arm.label.iter().for_each(|label| visit(label, see));
        arm.body.iter().for_each(|s| visit_statement(s, see));
    }
}

/// Calls `see` for every value in a statement.
pub fn visit_statement<'a>(statement: &'a Stmt, see: &mut dyn FnMut(&'a Expr) -> bool) {
    match statement {
        Stmt::Assign { value, .. }
        | Stmt::Reassign { value, .. }
        | Stmt::Destructure { value, .. } => visit(value, see),
        Stmt::Expr { expr, .. } => visit(expr, see),
        _ => {
            each_header(statement, &mut |header| visit(header, see));
            each_block(statement, &mut |block| {
                block.iter().for_each(|s| visit_statement(s, see));
            });
        }
    }
}

/// Calls `see` for what a block's statement asks before it runs the block.
fn each_header<'a>(statement: &'a Stmt, see: &mut dyn FnMut(&'a Expr)) {
    match statement {
        Stmt::If(s) => see(&s.cond),
        Stmt::Once(s) => s.cond.iter().for_each(see),
        Stmt::For(s) => {
            see(&s.start);
            see(&s.end);
            s.step.iter().for_each(see);
        }
        Stmt::ForIn(s) => see(&s.iterable),
        Stmt::While(s) => see(&s.cond),
        Stmt::Switch(s) => {
            s.subject.iter().for_each(&mut *see);
            let labels = s.arms.iter().filter_map(|arm| arm.label.as_ref());
            labels.for_each(see);
        }
        _ => {}
    }
}

/// The part of a dotted name before its first dot.
pub fn head(name: &str) -> &str {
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
