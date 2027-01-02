//! What each statement of a script does.

use std::collections::HashMap;

use flinttrade_strategy::file::{Action, Branch, Expr, Step};
use ruff_python_ast as py;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{ExceptHandler, Stmt, StmtFunctionDef};
use ruff_text_size::Ranged;

use super::candles::is_holder;
use super::orders::{Case, Pos};
use super::tables::Plan;
use super::value::{Read, Val, not, pick, plain, reads};
use super::{Phase, Reader, library};
use crate::Mark;
use crate::flow::position::passes;
use crate::pine::names;
use crate::pine::value::{self, name};

/// The most steps written before a script is given up.
const MOST_STEPS: usize = 4000;
/// A value with more parts than this gets a name of its own.
const PARTS: usize = 6;
pub const GONE: &str = "it has a value only on some candles";

/// What is known at a place in the script.
#[derive(Debug, Clone, PartialEq)]
pub struct State<'a> {
    pub frames: Vec<HashMap<String, Val<'a>>>,
    /// What `self.x` holds.
    pub me: HashMap<String, Val<'a>>,
    pub cases: Vec<Case>,
    pub has_sent: bool,
    /// What the function gives back, once it does.
    pub returned: Option<Val<'a>>,
}

/// The first branch whose question is yes; one without a question is last.
pub fn either(branches: Vec<(Option<Expr>, Vec<Step>)>) -> Vec<Step> {
    let mut branches = branches.into_iter();
    let Some((when, then)) = branches.next() else {
        return Vec::new();
    };
    let Some(when) = when else {
        return then;
    };
    let mut otherwise_if = Vec::new();
    let mut otherwise = Vec::new();
    for (when, then) in branches {
        match when {
            Some(when) => otherwise_if.push(Branch {
                comment: None,
                when,
                then,
            }),
            None => {
                otherwise = then;
                break;
            }
        }
    }
    prune(vec![
        Action::If {
            when,
            then,
            otherwise_if,
            otherwise,
        }
        .into(),
    ])
}

fn is_nothing(steps: &[Step]) -> bool {
    steps
        .iter()
        .all(|step| matches!(step.action, Action::Note(_)))
}

/// Whether the steps order anything, or can't tell.
pub fn orders(steps: &[Step]) -> bool {
    steps.iter().any(|step| match &step.action {
        Action::If {
            then,
            otherwise_if,
            otherwise,
            ..
        } => {
            orders(then)
                || orders(otherwise)
                || otherwise_if.iter().any(|branch| orders(&branch.then))
        }
        Action::Set { .. } | Action::Note(_) => false,
        _ => true,
    })
}

/// Without questions that lead to nothing.
pub fn prune(steps: Vec<Step>) -> Vec<Step> {
    let mut kept = Vec::new();
    for mut step in steps {
        if let Action::If {
            when,
            then,
            otherwise_if,
            otherwise,
        } = &mut step.action
        {
            *then = prune(std::mem::take(then));
            *otherwise = prune(std::mem::take(otherwise));
            for branch in &mut *otherwise_if {
                branch.then = prune(std::mem::take(&mut branch.then));
            }
            if is_nothing(otherwise) {
                otherwise.clear();
                while otherwise_if
                    .last()
                    .is_some_and(|last| is_nothing(&last.then))
                {
                    otherwise_if.pop();
                }
            }
            if is_nothing(then) {
                if otherwise_if.is_empty() {
                    if otherwise.is_empty() {
                        continue;
                    }
                    *when = not(when.clone());
                    *then = std::mem::take(otherwise);
                } else if let Some(first) = otherwise_if.first().cloned() {
                    // The rest is asked only when the first answer is no.
                    let rest = otherwise_if.split_off(1);
                    otherwise_if.clear();
                    let inner = Action::If {
                        when: first.when,
                        then: first.then,
                        otherwise_if: rest,
                        otherwise: std::mem::take(otherwise),
                    };
                    *when = not(when.clone());
                    *then = vec![Step {
                        comment: first.comment,
                        action: inner,
                    }];
                }
            }
            // `if a: if b:` is `if a and b:`.
            if otherwise_if.is_empty()
                && otherwise.is_empty()
                && let [only] = then.as_slice()
                && let Action::If {
                    when: inner_when,
                    then: inner,
                    otherwise_if: more,
                    otherwise: rest,
                } = &only.action
                && more.is_empty()
                && rest.is_empty()
                && only.comment.is_none()
                && matches!(when, Expr::Not(_))
            {
                *when = super::value::all([when.clone(), inner_when.clone()]);
                *then = inner.clone();
            }
        }
        kept.push(step);
    }
    kept
}

/// Whether a statement can leave the function it is in.
fn returns(statement: &Stmt) -> bool {
    struct Find(bool);
    impl Visitor<'_> for Find {
        fn visit_stmt(&mut self, statement: &Stmt) {
            match statement {
                Stmt::Return(_) | Stmt::Continue(_) => self.0 = true,
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                _ => walk_stmt(self, statement),
            }
        }
    }
    let mut find = Find(false);
    find.visit_stmt(statement);
    find.0
}

/// Every name and `self.x` a statement gives a value.
pub fn assigned<'a>(statement: &'a Stmt, see: &mut dyn FnMut(&'a py::Expr, bool)) {
    struct Find<'a, 'b>(&'b mut dyn FnMut(&'a py::Expr, bool));
    impl<'a> Find<'a, '_> {
        fn target(&mut self, target: &'a py::Expr) {
            match target {
                py::Expr::Tuple(tuple) => tuple.elts.iter().for_each(|part| self.target(part)),
                py::Expr::List(list) => list.elts.iter().for_each(|part| self.target(part)),
                // A part of something is changed, not the thing itself.
                py::Expr::Subscript(own) => (self.0)(&own.value, false),
                target => (self.0)(target, true),
            }
        }
    }
    impl<'a> Visitor<'a> for Find<'a, '_> {
        fn visit_stmt(&mut self, statement: &'a Stmt) {
            match statement {
                Stmt::Assign(own) => own.targets.iter().for_each(|target| self.target(target)),
                Stmt::AugAssign(own) => self.target(&own.target),
                Stmt::AnnAssign(own) if own.value.is_some() => self.target(&own.target),
                Stmt::For(own) => self.target(&own.target),
                _ => {}
            }
            walk_stmt(self, statement);
        }
        fn visit_expr(&mut self, expr: &'a py::Expr) {
            const CHANGES: &[&str] = &[
                "append",
                "extend",
                "insert",
                "pop",
                "clear",
                "remove",
                "update",
                "add",
                "discard",
                "appendleft",
                "popleft",
                "setdefault",
            ];
            if let py::Expr::Call(call) = expr
                && let py::Expr::Attribute(own) = &*call.func
                && CHANGES.contains(&own.attr.as_str())
            {
                (self.0)(&own.value, false);
            }
            walk_expr(self, expr);
        }
    }
    Find(see).visit_stmt(statement);
}

/// The `x` of `self.x`.
pub fn own_name(expr: &py::Expr) -> Option<&str> {
    let py::Expr::Attribute(own) = expr else {
        return None;
    };
    matches!(&*own.value, py::Expr::Name(of) if of.id.as_str() == "self").then(|| own.attr.as_str())
}

impl<'a> Reader<'a> {
    /// Whether anything in these statements can send an order.
    pub fn sends(&self, statements: &[&'a Stmt]) -> bool {
        struct Find<'a, 'r> {
            reader: &'r Reader<'a>,
            seen: Vec<&'a str>,
            found: bool,
        }
        impl<'a> Visitor<'a> for Find<'a, '_> {
            fn visit_stmt(&mut self, statement: &'a Stmt) {
                // `position = 1` in a loop over the candles
                assigned(statement, &mut |target, _| {
                    self.found |= is_holder(self.reader.holds.as_ref(), target);
                });
                // `trade.sl = …`
                if let Stmt::Assign(own) = statement {
                    self.found |= own.targets.iter().any(|target| {
                        matches!(target, py::Expr::Attribute(own)
                            if matches!(own.attr.as_str(), "sl" | "tp") && !own.value.is_name_expr()
                                || matches!(&*own.value, py::Expr::Name(of) if of.id.as_str() != "self")
                                    && matches!(own.attr.as_str(), "sl" | "tp"))
                    });
                }
                walk_stmt(self, statement);
            }
            fn visit_expr(&mut self, expr: &'a py::Expr) {
                if let py::Expr::Call(call) = expr {
                    if let py::Expr::Attribute(own) = &*call.func
                        && own.attr.as_str() == "next"
                        && own.value.is_call_expr()
                        && !(self.reader.signals.is_empty() && self.reader.trail.is_none())
                    {
                        self.found = true;
                    }
                    let (own, of_self) = match &*call.func {
                        py::Expr::Attribute(own) => {
                            let of = &*own.value;
                            let is_self = own_name(&call.func).is_some();
                            let holds = own_name(of) == Some("position")
                                || own_name(of) == Some("broker")
                                || matches!(of, py::Expr::Name(of) if of.id.contains("trade"));
                            if library::is_order(&own.attr) && (is_self || holds) {
                                self.found = true;
                            }
                            (own.attr.as_str(), is_self)
                        }
                        py::Expr::Name(own) => (own.id.as_str(), false),
                        _ => ("", false),
                    };
                    let function = if of_self {
                        self.reader.methods.get(own).copied()
                    } else {
                        match self.reader.globals.get(own) {
                            Some(Val::Function(function, _)) => Some(*function),
                            _ => None,
                        }
                    };
                    if let Some(function) = function
                        && !self.seen.contains(&own)
                    {
                        self.seen.push(own);
                        for statement in &function.body {
                            self.visit_stmt(statement);
                        }
                    }
                }
                walk_expr(self, expr);
            }
        }
        let mut find = Find {
            reader: self,
            seen: Vec::new(),
            found: false,
        };
        for statement in statements {
            find.visit_stmt(statement);
        }
        find.found
    }

    fn mark(&mut self, range: impl Ranged, mark: Mark, reasons: &[String]) {
        let (first, last) = (self.line_at(range.start()), self.line_at(range.end()));
        let depth = self.depth_at(range.start());
        self.marks
            .set(first, last, depth, mark, reasons, super::is_blank);
    }

    /// Notes a difference on the statement being read.
    pub fn changed(&mut self, reason: &str) {
        self.is_changed = true;
        self.changed_only(reason);
    }

    /// Notes something about the statement being read that changes nothing.
    pub fn changed_only(&mut self, reason: &str) {
        if !self.reasons.iter().any(|known| known == reason) {
            self.reasons.push(reason.to_owned());
        }
    }

    /// Marks the statement as one that is used, though it does nothing here.
    pub fn is_used(&mut self) {
        self.is_kept = true;
    }

    /// Runs statements one after the other.
    pub fn run(&mut self, statements: &[&'a Stmt]) {
        for (index, statement) in statements.iter().enumerate() {
            if self.steps > MOST_STEPS {
                return;
            }
            if let Stmt::If(own) = statement {
                let rest = returns(statement).then(|| &statements[index + 1..]);
                self.branches(own, 0, rest);
                if rest.is_some() {
                    return;
                }
                continue;
            }
            self.statement(statement);
            if self.state.returned.is_some() {
                return;
            }
        }
    }

    fn statement(&mut self, statement: &'a Stmt) {
        self.steps += 1;
        let outer = std::mem::replace(&mut self.at, statement.range());
        let before = (self.state.clone(), self.out.len());
        let reasons = std::mem::take(&mut self.reasons);
        let flags = (
            std::mem::replace(&mut self.is_changed, false),
            std::mem::replace(&mut self.is_kept, false),
        );
        let done = self.do_statement(statement);
        let own = std::mem::replace(&mut self.reasons, reasons);
        let (is_changed, is_kept) = (self.is_changed, self.is_kept);
        (self.is_changed, self.is_kept) = flags;
        match done {
            Ok(mark) => {
                let mark = if is_kept {
                    mark.max(Mark::Converted)
                } else {
                    mark
                };
                let mark = if is_changed && mark != Mark::LeftOut {
                    Mark::Changed
                } else {
                    mark
                };
                self.mark(statement, mark, &own);
                let comment = self.comment(statement);
                if let Some(step) = self.out.get_mut(before.1)
                    && step.comment.is_none()
                {
                    step.comment = comment;
                }
            }
            Err(reason) => {
                self.out.truncate(before.1);
                self.state = before.0;
                self.failed(statement, reason);
            }
        }
        self.at = outer;
    }

    /// Does what a library's own code does for the statement at `at`.
    pub fn aside(
        &mut self,
        at: ruff_text_size::TextRange,
        work: impl FnOnce(&mut Self) -> Read<()>,
    ) {
        let before = (self.state.clone(), self.out.len());
        let reasons = std::mem::take(&mut self.reasons);
        let flags = (std::mem::take(&mut self.is_changed), self.is_kept);
        let done = work(self);
        let own = std::mem::replace(&mut self.reasons, reasons);
        let is_changed = self.is_changed;
        (self.is_changed, self.is_kept) = flags;
        match done {
            Ok(()) if is_changed => self.mark(at, Mark::Changed, &own),
            Ok(()) => self.mark(at, Mark::Converted, &own),
            Err(reason) => {
                self.out.truncate(before.1);
                self.state = before.0;
                self.refuse(at, &reason);
            }
        }
    }

    /// Keeps what can't be converted where it matters, and forgets the
    /// values it would have given.
    fn failed(&mut self, statement: &'a Stmt, reason: String) {
        self.forget(statement, &reason);
        if self.phase == Phase::Rules && self.sends(&[statement]) {
            self.refuse(statement, &reason);
        } else {
            self.mark(statement, Mark::LeftOut, &[reason]);
        }
    }

    fn forget(&mut self, statement: &'a Stmt, reason: &str) {
        let mut names = Vec::new();
        assigned(statement, &mut |target, _| names.push(target));
        for target in names {
            let lost = Val::Unknown(reason.to_owned());
            if let Some(own) = own_name(target) {
                self.state.me.insert(own.to_owned(), lost);
                if self.phase == Phase::Rules {
                    self.lost.insert(own.to_owned(), reason.to_owned());
                }
            } else if let py::Expr::Name(own) = target
                && self.in_loop.contains(own.id.as_str())
            {
                self.state.me.insert(own.id.as_str().to_owned(), lost);
                self.lost
                    .insert(own.id.as_str().to_owned(), reason.to_owned());
            } else if let py::Expr::Name(own) = target
                && let Some(frame) = self.state.frames.last_mut()
            {
                frame.insert(own.id.as_str().to_owned(), lost);
            }
        }
    }

    /// Marks something that can't be converted and keeps it in the rules.
    pub fn refuse(&mut self, range: impl Ranged, reason: &str) {
        let line = self.line_at(range.start());
        let text = self.source.lines().nth(line - 1).unwrap_or_default();
        self.marks.set(
            line,
            self.line_at(range.end()),
            self.depth_at(range.start()),
            Mark::NotConverted,
            &[reason.to_owned()],
            super::is_blank,
        );
        self.out.push(
            Action::NotConverted {
                source: super::shown(text.trim()),
                reason: super::shown(reason),
            }
            .into(),
        );
    }

    fn do_statement(&mut self, statement: &'a Stmt) -> Read<Mark> {
        match statement {
            Stmt::Expr(own) => {
                if own.value.is_string_literal_expr() {
                    return Ok(Mark::LeftOut);
                }
                let (before, waits) = (self.out.len(), self.state.has_sent);
                let warm = self.warm.len();
                self.eval(&own.value)?;
                let is_used = self.out.len() > before
                    || self.state.has_sent != waits
                    || self.warm.len() > warm;
                Ok(if is_used {
                    Mark::Converted
                } else {
                    Mark::LeftOut
                })
            }
            Stmt::Assign(own) => {
                let [target] = own.targets.as_slice() else {
                    let val = self.eval(&own.value)?;
                    for target in &own.targets {
                        self.assign(target, val.clone())?;
                    }
                    return Ok(Mark::Converted);
                };
                self.give(target, &own.value)
            }
            Stmt::AnnAssign(own) => match &own.value {
                Some(value) => self.give(&own.target, value),
                None => Ok(Mark::LeftOut),
            },
            Stmt::AugAssign(own) => {
                let old = self.eval(&own.target)?;
                let more = self.eval(&own.value)?;
                let val = self.binary(own.op, old, more)?;
                self.assign(&own.target, val)?;
                Ok(Mark::Converted)
            }
            Stmt::Return(own) => {
                let val = match &own.value {
                    Some(value) => self.eval_kept(value),
                    None => Val::None,
                };
                self.state.returned = Some(val);
                Ok(Mark::Converted)
            }
            Stmt::For(own) => {
                let all = self.eval(&own.iter)?;
                if self.phase == Phase::Module
                    && let Some((item, first)) = self.each_candle(&all)
                {
                    let turn = self.candle_loop(own, item, first)?;
                    self.plans.push(Plan::Loop(Box::new(turn), own.range()));
                    self.forget(statement, "it is what the loop leaves at its end");
                    return Ok(Mark::Converted);
                }
                if returns(statement) || !own.orelse.is_empty() {
                    return Err("it leaves a loop early".to_owned());
                }
                let body: Vec<&'a Stmt> = own.body.iter().collect();
                if body.iter().any(|own| leaves(own)) {
                    return Err("it leaves a loop early".to_owned());
                }
                let parts = match all {
                    Val::Tuple(parts) => parts,
                    Val::Trades => {
                        self.assign(&own.target, Val::Trade)?;
                        let when = not(super::value::is_flat());
                        self.fork(when, None, &mut |reader| reader.run(&body), &mut |_| {});
                        return Ok(Mark::Converted);
                    }
                    _ => return Err("it repeats for each of something that changes".to_owned()),
                };
                for part in parts {
                    self.assign(&own.target, part)?;
                    self.run(&body);
                }
                Ok(Mark::Converted)
            }
            // On to the next candle.
            Stmt::Continue(_) if self.holds.is_some() => {
                self.state.returned = Some(Val::None);
                Ok(Mark::Converted)
            }
            Stmt::Import(_) | Stmt::ImportFrom(_) => {
                self.import(statement);
                Ok(Mark::LeftOut)
            }
            Stmt::FunctionDef(own) => {
                let function = Val::Function(own, false);
                if let Some(frame) = self.state.frames.last_mut() {
                    frame.insert(own.name.as_str().to_owned(), function);
                }
                Ok(Mark::LeftOut)
            }
            Stmt::Pass(_)
            | Stmt::Global(_)
            | Stmt::Nonlocal(_)
            | Stmt::Assert(_)
            | Stmt::Delete(_) => Ok(Mark::LeftOut),
            Stmt::Try(own) => {
                if self.phase == Phase::Rules && self.sends(&[statement]) {
                    self.changed("what it does when something goes wrong is left out");
                }
                let body: Vec<&'a Stmt> = own.body.iter().chain(&own.finalbody).collect();
                if returns(statement) && self.phase == Phase::Rules {
                    return Err("it returns from inside a try".to_owned());
                }
                for ExceptHandler::ExceptHandler(handler) in &own.handlers {
                    self.mark(handler, Mark::LeftOut, &[]);
                }
                self.run(&body);
                Ok(Mark::LeftOut)
            }
            Stmt::With(own) => {
                let body: Vec<&'a Stmt> = own.body.iter().collect();
                self.run(&body);
                Ok(Mark::LeftOut)
            }
            Stmt::While(_) => Err("it repeats until something changes".to_owned()),
            _ => Err("it is a kind of statement that isn't read yet".to_owned()),
        }
    }

    /// `target = value`.
    fn give(&mut self, target: &'a py::Expr, value: &'a py::Expr) -> Read<Mark> {
        let own = own_name(target).or(match target {
            py::Expr::Name(own) => Some(own.id.as_str()),
            py::Expr::Subscript(own) => match &*own.slice {
                py::Expr::StringLiteral(key) => Some(key.value.to_str()),
                _ => None,
            },
            _ => None,
        });
        if self.is_constant(target, value) {
            return Ok(Mark::LeftOut);
        }
        let hint = std::mem::replace(&mut self.hint, own.map(str::to_owned));
        let val = self.eval(value);
        self.hint = hint;
        // A column that can't be read is still a column.
        let val = if target.is_subscript_expr() && self.phase == Phase::Module {
            val.unwrap_or_else(Val::Unknown)
        } else {
            val?
        };
        if self.earned(&val, self.at) {
            self.assign(target, Self::earned_val())?;
            return Ok(Mark::Converted);
        }
        let mark = match &val {
            Val::Unknown(reason) if self.phase == Phase::Module => {
                self.reasons.push(reason.clone());
                Mark::LeftOut
            }
            Val::Unknown(_) => Mark::LeftOut,
            _ => Mark::Converted,
        };
        if let Val::Unknown(reason) = &val {
            self.changed_only(&reason.clone());
        }
        self.assign(target, val)?;
        Ok(mark)
    }

    pub fn assign(&mut self, target: &'a py::Expr, val: Val<'a>) -> Read<()> {
        match target {
            py::Expr::Name(own) => {
                let own = own.id.as_str();
                if self.in_loop.contains(own) {
                    let val = self.held_word(own, val);
                    return self.keep(own, val);
                }
                let val = self.named(own, val);
                if self.phase == Phase::Module && self.state.frames.len() == 1 {
                    self.globals.insert(own.to_owned(), val.clone());
                }
                if let Some(frame) = self.state.frames.last_mut() {
                    frame.insert(own.to_owned(), val);
                }
                Ok(())
            }
            py::Expr::Tuple(py::ExprTuple { elts, .. })
            | py::Expr::List(py::ExprList { elts, .. }) => {
                let parts = match val {
                    Val::Tuple(parts) if parts.len() == elts.len() => parts,
                    Val::Unknown(_) => vec![val; elts.len()],
                    _ => return Err("it gives several names a value at once".to_owned()),
                };
                for (target, part) in elts.iter().zip(parts) {
                    self.assign(target, part)?;
                }
                Ok(())
            }
            py::Expr::Subscript(own) => self.assign_part(own, val),
            target => {
                if let Some(own) = own_name(target) {
                    return self.keep(own, val);
                }
                if let py::Expr::Attribute(own) = target
                    && let py::Expr::Name(_) | py::Expr::Subscript(_) = &*own.value
                {
                    match (self.eval(&own.value)?, own.attr.as_str()) {
                        (Val::Trade, word @ ("sl" | "tp")) => return self.set_level(word, &val),
                        // The names of the columns and rows.
                        (Val::Data, "index" | "columns" | "name") => return Ok(()),
                        _ => {}
                    }
                }
                // `self.lines.x = …`
                if let py::Expr::Attribute(own) = target
                    && matches!(own_name(&own.value), Some("lines" | "l"))
                {
                    return self.keep(own.attr.as_str(), val);
                }
                Err("it changes a part of something that isn't read yet".to_owned())
            }
        }
    }

    /// `x[…] = val`: a column of the prices, or the values where a question
    /// is yes.
    fn assign_part(&mut self, own: &'a py::ExprSubscript, val: Val<'a>) -> Read<()> {
        let not_read = || "it changes a part of something that isn't read yet".to_owned();
        // `self.lines.x[0] = …` in an indicator's own next.
        if let py::Expr::Attribute(line) = &*own.value
            && matches!(own_name(&line.value), Some("lines" | "l"))
            && self.phase != Phase::Rules
        {
            let at = self.eval(&own.slice)?;
            if plain(&self.number(&at)?) != Some(0.0) {
                return Err(not_read());
            }
            let val = Val::Line(self.number(&val)?);
            self.state.me.insert(line.attr.as_str().to_owned(), val);
            return Ok(());
        }
        // `data.loc[question, "x"] = …`
        if let py::Expr::Attribute(loc) = &*own.value
            && loc.attr.as_str() == "loc"
            && self.eval(&loc.value)? == Val::Data
        {
            let Val::Tuple(place) = self.eval(&own.slice)? else {
                return Err(not_read());
            };
            let [when, Val::Text(key)] = place.as_slice() else {
                return Err(not_read());
            };
            let when = self.truth(when)?;
            let old = match self.columns.get(key) {
                Some(old) => self.number(&old.clone())?,
                None => super::eval::field(key).unwrap_or(Expr::Missing),
            };
            let new = pick(&when, self.number(&val)?, old);
            self.column(key, Val::Line(new));
            return Ok(());
        }
        let of = self.eval(&own.value)?;
        match (&of, self.eval(&own.slice)?) {
            (Val::Data, Val::Text(key)) => {
                self.column(&key, val);
                Ok(())
            }
            (Val::Line(old), when) if super::eval::is_line(&when) => {
                let when = self.truth(&when)?;
                let new = pick(&when, self.number(&val)?, old.clone());
                self.assign(&own.value, Val::Line(new))
            }
            _ => Err(not_read()),
        }
    }

    /// Adds a column to the prices.
    fn column(&mut self, key: &str, val: Val<'a>) {
        let val = match val {
            Val::Line(expr) => Val::Line(self.calculation(key, expr)),
            Val::Expr(expr) => Val::Line(expr),
            val => val,
        };
        self.columns.insert(key.to_owned(), val);
    }

    /// `self.own = val`.
    fn keep(&mut self, own: &str, val: Val<'a>) -> Read<()> {
        if self.phase != Phase::Rules {
            let val = self.named(own, val);
            // backtesting.py waits for the indicators it finds on `self`.
            if let Val::Line(expr) = &val
                && !self.is_backtrader()
            {
                self.needed(expr.clone());
            }
            self.state.me.insert(own.to_owned(), val);
            return Ok(());
        }
        let Some(kept) = self.remembered.get(own).cloned() else {
            if val == Val::Date {
                self.changed_only("here the rules ask whether a new day has begun");
            }
            // Only a value that lasts for this candle.
            self.state.me.insert(own.to_owned(), val);
            return Ok(());
        };
        let expr = match &val {
            Val::Sent => {
                self.state.me.insert(own.to_owned(), val);
                return Ok(());
            }
            Val::Unknown(reason) => {
                self.lost.insert(own.to_owned(), reason.clone());
                self.state.me.insert(own.to_owned(), val);
                return Ok(());
            }
            Val::Date => {
                if !self.found.dates.iter().any(|known| known == own) {
                    self.found.dates.push(own.to_owned());
                }
                self.changed_only("here the rules ask whether a new day has begun");
                return Ok(());
            }
            Val::None => Expr::Missing,
            Val::Expr(expr) | Val::Line(expr) => expr.clone(),
            other => self.number(other)?,
        };
        let known = self.kinds.get(&kept).copied();
        let kind = self.kind(&expr);
        if let Some(known) = known
            && !known.fits(kind)
        {
            return Err(format!(
                "{own} holds a number at one time and a yes or no at another"
            ));
        }
        self.kinds.insert(kept.clone(), known.unwrap_or(kind));
        if known.is_none_or(|known| known == flinttrade_strategy::words::Kind::Unknown) {
            self.kinds.insert(kept.clone(), kind);
        }
        self.keep_old(&kept);
        self.out.push(
            Action::Set {
                name: kept.clone(),
                value: expr,
            }
            .into(),
        );
        self.state.me.insert(own.to_owned(), name(&kept).into());
        Ok(())
    }

    /// Before a remembered value changes, names what still needs the old one.
    fn keep_old(&mut self, changes: &str) {
        let mut old: Vec<(usize, String, Expr)> = Vec::new();
        for (index, frame) in self.state.frames.iter().enumerate() {
            for (own, val) in frame {
                if let Val::Expr(expr) | Val::Line(expr) = val
                    && reads(expr, changes)
                {
                    old.push((index, own.clone(), expr.clone()));
                }
            }
        }
        old.sort_by(|a, b| a.1.cmp(&b.1));
        for (index, own, expr) in old {
            let named = self.local(&own, expr);
            self.state.frames[index].insert(own, named.into());
        }
    }

    /// Gives a value a name for the rest of the candle.
    fn local(&mut self, own: &str, expr: Expr) -> Expr {
        let kind = self.kind(&expr);
        let fresh = self.fresh(&names::plain(own));
        self.kinds.insert(fresh.clone(), kind);
        self.locals.push(fresh.clone());
        self.out.push(
            Action::Set {
                name: fresh.clone(),
                value: expr,
            }
            .into(),
        );
        Expr::Name(fresh)
    }

    /// A long value under a name of its own.
    fn named(&mut self, own: &str, val: Val<'a>) -> Val<'a> {
        let is_long = |expr: &Expr| value::size(expr) > PARTS && plain(expr).is_none();
        match (self.phase, val) {
            (Phase::Rules, Val::Expr(expr)) if is_long(&expr) && self.state.frames.len() <= 2 => {
                self.local(own, expr).into()
            }
            (Phase::Module, Val::Line(expr)) if self.is_by_columns() => {
                Val::Line(self.calculation(own, expr))
            }
            (Phase::Rules | Phase::Module, val) => val,
            (Phase::Start, Val::Line(expr)) => Val::Line(self.calculation(own, expr)),
            (Phase::Start, Val::Lines(lines)) => {
                let named = lines.into_iter().map(|(line, expr)| {
                    let base = if line == own {
                        own.to_owned()
                    } else {
                        format!("{own}_{line}")
                    };
                    let expr = self.calculation(&base, expr);
                    (line, expr)
                });
                Val::Lines(named.collect())
            }
            (Phase::Start, Val::Tuple(parts)) if parts.iter().all(super::eval::is_line) => {
                let named = parts
                    .into_iter()
                    .enumerate()
                    .map(|(index, part)| match part {
                        Val::Line(expr) => {
                            Val::Line(self.calculation(&format!("{own}_{}", index + 1), expr))
                        }
                        part => part,
                    });
                Val::Tuple(named.collect())
            }
            (Phase::Start, val) => val,
        }
    }

    /// Runs a function of the script where it is called.
    pub fn run_function(
        &mut self,
        function: &'a StmtFunctionDef,
        is_method: bool,
        mut args: Vec<Val<'a>>,
        named: Vec<(String, Val<'a>)>,
    ) -> Read<Val<'a>> {
        let is_static = function.decorator_list.iter().any(|own| {
            matches!(&own.expression, py::Expr::Name(name) if name.id.as_str() == "staticmethod")
        });
        if is_method && !is_static {
            args.insert(0, Val::Me);
        }
        let mut frame = HashMap::new();
        self.bind(&function.parameters, args, named, &mut frame)?;
        let first = self.line_at(function.name.start());
        let last = function
            .body
            .first()
            .map_or(first, |own| self.line_at(own.start()).saturating_sub(1));
        let depth = self.depth_at(function.start());
        let rank = self.chains.get(function.name.as_str()).and_then(|chain| {
            chain
                .iter()
                .find(|(_, own)| own.range() == function.range())
                .map(|(rank, _)| *rank)
        });
        let outer = self.ranks.last().copied().unwrap_or(0);
        self.deeper(|reader| {
            reader.ranks.push(rank.unwrap_or(outer));
            reader.state.frames.push(frame);
            let sent = (reader.out.len(), reader.warm.len(), reader.signals.len());
            let plans = reader.plans.len();
            let trail = reader.trail.clone();
            let body: Vec<&'a Stmt> = function.body.iter().collect();
            let hint = reader.hint.take();
            let reasons = std::mem::take(&mut reader.reasons);
            let flags = (reader.is_changed, reader.is_kept);
            let before = (reader.marks.clone(), reader.state.me.clone());
            reader.run(&body);
            reader.reasons = reasons;
            (reader.is_changed, reader.is_kept) = flags;
            reader.hint = hint;
            reader.state.frames.pop();
            reader.ranks.pop();
            let answer = reader.state.returned.take().unwrap_or(Val::None);
            let is_used = reader.out.len() > sent.0
                || reader.warm.len() > sent.1
                || reader.signals.len() != sent.2
                || reader.trail != trail
                || reader.plans.len() != plans
                || reader.state.me != before.1
                || !matches!(answer, Val::None | Val::Unknown(_));
            let mark = if is_used {
                Mark::Converted
            } else {
                reader.marks = before.0;
                Mark::LeftOut
            };
            reader
                .marks
                .set(first, last.max(first), depth, mark, &[], super::is_blank);
            Ok(answer)
        })
    }

    fn body(own: &'a py::StmtIf, clause: usize) -> Option<(Option<&'a py::Expr>, &'a [Stmt])> {
        if clause == 0 {
            return Some((Some(&*own.test), &own.body));
        }
        let clause = own.elif_else_clauses.get(clause - 1)?;
        Some((clause.test.as_ref(), &clause.body))
    }

    /// Runs the clauses of an `if` from `clause` on, each with `rest`.
    fn branches(&mut self, own: &'a py::StmtIf, clause: usize, rest: Option<&[&'a Stmt]>) {
        let Some((test, body)) = Self::body(own, clause) else {
            self.run(rest.unwrap_or_default());
            return;
        };
        let mut then: Vec<&'a Stmt> = body.iter().collect();
        then.extend(rest.unwrap_or_default());
        let line = |reader: &mut Self, mark, reasons: &[String]| {
            let at = match clause {
                0 => own.test.start(),
                _ => own.elif_else_clauses[clause - 1].start(),
            };
            let first = reader.line_at(if clause == 0 { own.start() } else { at });
            let last = body
                .first()
                .map_or(first, |own| reader.line_at(own.start()).saturating_sub(1));
            let depth = reader.depth_at(own.start());
            reader.marks.set(
                first,
                last.max(first),
                depth,
                mark,
                reasons,
                super::is_blank,
            );
        };
        let Some(test) = test else {
            line(self, Mark::Converted, &[]);
            self.run(&then);
            return;
        };
        let reasons = std::mem::take(&mut self.reasons);
        let asked = self.eval(test).and_then(|val| self.truth(&val));
        let own_reasons = std::mem::replace(&mut self.reasons, reasons);
        let when = match asked {
            Ok(when) => when,
            Err(reason) => {
                self.unanswered(own, clause, rest, &then, reason);
                return;
            }
        };
        match when {
            Expr::Truth(true) => {
                line(self, Mark::Converted, &own_reasons);
                self.run(&then);
                return;
            }
            Expr::Truth(false) => {
                line(self, Mark::LeftOut, &[]);
                self.branches(own, clause + 1, rest);
                return;
            }
            _ => {}
        }
        if let Some(answer) = self.answered(&when) {
            // The position answers it already.
            if answer {
                line(self, Mark::Converted, &own_reasons);
                self.run(&then);
            } else {
                line(
                    self,
                    Mark::LeftOut,
                    &["the strategy never holds a position that gets here".to_owned()],
                );
                self.branches(own, clause + 1, rest);
            }
            return;
        }
        line(self, Mark::Converted, &own_reasons);
        let comment = self.comment_at(self.line_at(if clause == 0 {
            own.start()
        } else {
            own.elif_else_clauses[clause - 1].start()
        }));
        self.fork(
            when,
            comment,
            &mut |reader| reader.run(&then),
            &mut |reader| {
                reader.branches(own, clause + 1, rest);
            },
        );
    }

    fn within(&self, when: &Expr, yes: bool) -> Vec<Case> {
        let cases = self.state.cases.iter();
        cases
            .filter(|case| can_be(&case.start, when, yes))
            .cloned()
            .collect()
    }

    /// The answer the position gives by itself, if it does.
    fn answered(&self, when: &Expr) -> Option<bool> {
        if self.phase != Phase::Rules || self.state.cases.is_empty() {
            return None;
        }
        if self.within(when, true).is_empty() {
            Some(false)
        } else if self.within(when, false).is_empty() {
            Some(true)
        } else {
            None
        }
    }

    /// Follows both answers of a question, and joins what they leave.
    pub fn fork(
        &mut self,
        when: Expr,
        comment: Option<String>,
        then: &mut dyn FnMut(&mut Self),
        otherwise: &mut dyn FnMut(&mut Self),
    ) {
        let answer = match when {
            Expr::Truth(answer) => Some(answer),
            _ => self.answered(&when),
        };
        match answer {
            Some(true) => return then(self),
            Some(false) => return otherwise(self),
            None => {}
        }
        let start = self.out.len();
        let before = self.state.clone();
        let (yes, no) = (self.within(&when, true), self.within(&when, false));
        self.state.cases = yes;
        then(self);
        let then_steps = self.out.split_off(start);
        let then_state = std::mem::replace(&mut self.state, before.clone());
        self.state.cases = no;
        otherwise(self);
        let otherwise = self.out.split_off(start);
        let no_state = std::mem::replace(&mut self.state, before);

        // A question about something that a branch then changes is named
        // first, so that it can still be asked afterwards.
        let mut when = when;
        let mut changes = Vec::new();
        for steps in [&then_steps, &otherwise] {
            sets(steps, &mut changes);
        }
        if changes.iter().any(|own| reads(&when, own)) && then_state.frames != no_state.frames {
            when = self.local("condition", when);
        }
        self.merge(&when, then_state, no_state);
        let mut steps = vec![Step {
            comment,
            action: Action::If {
                when,
                then: then_steps,
                otherwise_if: Vec::new(),
                otherwise,
            },
        }];
        flatten(&mut steps);
        self.out.extend(prune(steps));
    }

    /// A question that can't be read: what it leads to is kept but not
    /// followed.
    fn unanswered(
        &mut self,
        own: &'a py::StmtIf,
        clause: usize,
        rest: Option<&[&'a Stmt]>,
        then: &[&'a Stmt],
        reason: String,
    ) {
        let clauses = (clause..).map_while(|clause| Self::body(own, clause));
        let bodies: Vec<&'a Stmt> = clauses.flat_map(|(_, body)| body).collect();
        let matters = self.phase == Phase::Rules
            && (self.sends(&bodies) || rest.is_some_and(|rest| self.sends(rest)));
        let at = match clause {
            0 => own.test.range(),
            _ => own.elif_else_clauses[clause - 1].range(),
        };
        if !matters {
            for statement in &bodies {
                self.forget(statement, &reason);
            }
            self.mark(own, Mark::LeftOut, &[reason]);
            self.run(rest.unwrap_or_default());
            return;
        }
        let line =
            ruff_text_size::TextRange::empty(if clause == 0 { own.start() } else { at.start() });
        self.refuse(line, &reason);
        let start = self.out.len();
        let before = self.state.clone();
        self.run(then);
        let inside = self.out.split_off(start);
        self.state = before.clone();
        if !inside.is_empty() {
            self.out.push(
                Action::If {
                    when: Expr::Truth(false),
                    then: inside,
                    otherwise_if: Vec::new(),
                    otherwise: Vec::new(),
                }
                .into(),
            );
        }
        self.branches(own, clause + 1, rest);
        for statement in &bodies {
            self.forget(statement, &reason);
        }
    }

    /// What is known after one of two ways.
    fn merge(&mut self, when: &Expr, then: State<'a>, otherwise: State<'a>) {
        let mut cases = then.cases;
        for case in otherwise.cases {
            if !cases.contains(&case) {
                cases.push(case);
            }
        }
        self.state.cases = cases;
        self.state.has_sent = then.has_sent || otherwise.has_sent;
        let gone = || Val::Unknown(GONE.to_owned());
        let join = |reader: &Self, a: HashMap<String, Val<'a>>, mut b: HashMap<String, Val<'a>>| {
            let mut joined = HashMap::new();
            for (own, val) in a {
                let other = b.remove(&own).unwrap_or_else(gone);
                let val = reader.join(when, val, other);
                joined.insert(own, val);
            }
            joined.extend(b.into_keys().map(|own| (own, gone())));
            joined
        };
        self.state.me = join(self, then.me, otherwise.me);
        self.state.frames = then
            .frames
            .into_iter()
            .zip(otherwise.frames)
            .map(|(a, b)| join(self, a, b))
            .collect();
        self.state.returned = match (then.returned, otherwise.returned) {
            (None, None) => None,
            (a, b) => Some(self.join(when, a.unwrap_or(Val::None), b.unwrap_or(Val::None))),
        };
    }

    /// The comment on a statement's own line, or the one just above it.
    fn comment(&self, statement: &Stmt) -> Option<String> {
        self.comment_at(self.line_at(statement.start()))
    }

    pub fn comment_at(&self, line: usize) -> Option<String> {
        let mut lines = self.source.lines();
        let above = line.checked_sub(2).and_then(|above| lines.nth(above));
        let own = if above.is_some() {
            lines.next()
        } else {
            self.source.lines().next()
        };
        let text = own.and_then(end_comment).or_else(|| {
            let above = above?.trim();
            above.strip_prefix('#')
        })?;
        let text = super::shown(text.trim_start_matches('#').trim());
        (!text.is_empty()).then_some(text)
    }
}

/// Whether a position passes a question, as far as it can be told.
fn can_be(start: &Pos, when: &Expr, yes: bool) -> bool {
    use flinttrade_strategy::file::Side;
    match when {
        Expr::Not(inner) => can_be(start, inner, !yes),
        Expr::All(parts) if yes => parts.iter().all(|part| can_be(start, part, true)),
        Expr::Any(parts) if !yes => parts.iter().all(|part| can_be(start, part, false)),
        Expr::All(parts) | Expr::Any(parts) => parts.iter().any(|part| can_be(start, part, yes)),
        Expr::Compare { op, left, right } if **left == name("position") => {
            let Some(limit) = plain(right) else {
                return true;
            };
            let tries = match start {
                Pos::Flat => vec![0.0],
                Pos::Held(side, units) => {
                    let sign = if *side == Side::Buy { 1.0 } else { -1.0 };
                    match units.as_ref().and_then(plain) {
                        Some(units) => vec![units * sign],
                        None if limit * sign > 0.0 => vec![1e-9 * sign, limit, 1e12 * sign],
                        None => vec![1e-9 * sign, 1e12 * sign],
                    }
                }
            };
            tries.iter().any(|own| passes(*own, &(*op, limit)) == yes)
        }
        _ => true,
    }
}

/// `else: if …` as `elif …`.
fn flatten(steps: &mut [Step]) {
    for step in steps {
        if let Action::If {
            otherwise_if,
            otherwise,
            ..
        } = &mut step.action
            && let [only] = otherwise.as_slice()
            && let Action::If {
                when,
                then,
                otherwise_if: more,
                otherwise: rest,
            } = only.action.clone()
        {
            otherwise_if.push(Branch {
                comment: only.comment.clone(),
                when,
                then,
            });
            otherwise_if.extend(more);
            *otherwise = rest;
        }
    }
}

/// Every name the steps give a value.
pub fn sets(steps: &[Step], found: &mut Vec<String>) {
    for step in steps {
        match &step.action {
            Action::Set { name, .. } => found.push(name.clone()),
            Action::If {
                then,
                otherwise_if,
                otherwise,
                ..
            } => {
                sets(then, found);
                for branch in otherwise_if {
                    sets(&branch.then, found);
                }
                sets(otherwise, found);
            }
            Action::Repeat { body, .. } => sets(body, found),
            _ => {}
        }
    }
}

fn leaves(statement: &Stmt) -> bool {
    struct Find(bool);
    impl Visitor<'_> for Find {
        fn visit_stmt(&mut self, statement: &Stmt) {
            self.0 |= matches!(statement, Stmt::Break(_) | Stmt::Continue(_));
            walk_stmt(self, statement);
        }
    }
    let mut find = Find(false);
    find.visit_stmt(statement);
    find.0
}

/// The comment at the end of a line of code.
pub fn end_comment(line: &str) -> Option<&str> {
    let mut quote = None;
    let mut before = ' ';
    for (at, c) in line.char_indices() {
        match quote {
            Some(open) if c == open && before != '\\' => quote = None,
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' => {
                return (!line[..at].trim().is_empty()).then(|| line[at + 1..].trim());
            }
            _ => {}
        }
        before = c;
    }
    None
}
