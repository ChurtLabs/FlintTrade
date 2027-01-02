//! Statements: what a script does on each candle.

use flinttrade_strategy::file::{
    Action, Branch, CompareOp, Expr, Level, Protection, Remembered, Setting, SettingKind, Size,
    Step,
};
use flinttrade_strategy::words::Kind;
use pinewasm_syntax::ast::{AnnotationKind, Expr as Pine, Ident, IfStmt, Stmt, SwitchStmt};

use super::value::{self, Val};
use super::{Block, Bound, Mark, Place, Read, Reader, names};

const OUTSIDE: &str = "a function changes a value outside it";

impl Reader<'_> {
    /// Converts a statement into steps, and marks its lines.
    pub fn statement(&mut self, statement: &Stmt, out: &mut Block, depth: u32) {
        let (first, last) = self.lines_of(statement.span());
        if !self.live.needs(statement) {
            let reasons = [if draws(statement) {
                "it draws or alerts and changes no order"
            } else {
                "no order depends on it"
            }
            .to_owned()];
            self.mark(first, last, depth, Mark::LeftOut, &reasons);
            return;
        }
        let outer = (std::mem::take(&mut self.notes), self.line);
        let calls = self.calls > 0;
        if !calls {
            self.line = first;
        }
        let kept = out.steps.len();
        let remembered = self.file.remembered.len();
        let lists = std::mem::replace(&mut self.lists_before, self.file.lists.len());
        let reads = std::mem::take(&mut self.reads);
        let before = std::mem::take(&mut self.before);
        let standing = std::mem::replace(&mut self.standing, self.conditions);
        let done = match self.refused.get(&first) {
            Some(reason) if !calls => Err(reason.clone()),
            _ => self.act(statement, out, first, last, depth),
        };
        self.naming = None;
        self.list_name = None;
        self.standing = standing;
        self.reads = reads;
        let first_steps = std::mem::replace(&mut self.before, before);
        if done.is_ok() {
            out.put_before(kept, first_steps);
        } else {
            self.file.remembered.truncate(remembered);
            self.file.lists.truncate(self.lists_before);
        }
        self.lists_before = lists;
        match done {
            // Inside a function the caller's line is the one that counts.
            Ok(()) if calls => {}
            Ok(()) => {
                let mark = self.mark_now();
                let reasons = std::mem::take(&mut self.notes);
                self.mark(first, last, depth, mark, &reasons);
            }
            Err(reason) if calls => {
                self.broken.get_or_insert(reason);
            }
            Err(reason) => {
                self.fail(out, kept, first, last, &reason);
                // What is inside it went with it.
                self.mark(first, last, u32::MAX, Mark::NotConverted, &[reason]);
                statement.for_each_assigned_name(&mut |name| self.lose(&name.name));
            }
        }
        if calls {
            let notes = std::mem::replace(&mut self.notes, outer.0);
            notes.into_iter().for_each(|note| self.note(note));
        } else {
            self.notes = outer.0;
        }
        self.line = outer.1;
    }

    fn act(
        &mut self,
        statement: &Stmt,
        out: &mut Block,
        first: usize,
        last: usize,
        depth: u32,
    ) -> Read<()> {
        match statement {
            Stmt::Assign {
                name,
                value,
                is_var,
                is_varip,
                annotation,
                ..
            } => {
                // What it changes matters, and what it is called does not.
                if !self.live.has(&name.name) {
                    return self.only_changes(value);
                }
                if *is_varip {
                    self.note("varip keeps changes made inside a candle; FlintTrade runs once, when the candle has finished");
                }
                let comment = self.comment(first, last);
                let given = Given {
                    value,
                    own: match annotation.as_ref().map(|a| &a.kind) {
                        Some(AnnotationKind::Named(own)) => Some(own),
                        _ => None,
                    },
                };
                self.assign(name, &given, *is_var || *is_varip, comment, out)
            }
            Stmt::Reassign { name, value, .. } => {
                let is_read = name.name.rsplit_once('.');
                let is_read = is_read.is_none_or(|(_, field)| self.live.has_method(field));
                if !self.live.has(&name.name) || !is_read {
                    return self.only_changes(value);
                }
                if let Some(done) = self.change_made(&name.name, value) {
                    done?;
                    self.comment_first(first, last);
                    return Ok(());
                }
                let value = self.value(value)?;
                let value = self.expr(value)?;
                // Until now it stayed the same.
                if self.is_top()
                    && self.steady.contains(&name.name)
                    && let Some(Bound::Value(_)) = self.look_up(&name.name)
                {
                    if self.is_fixed(&value) {
                        self.put(&name.name, Bound::Value(value.into()));
                        return Ok(());
                    }
                    let target = self.fresh(&name.name);
                    self.remember_name(&target, self.kind(&value), Place::Rules);
                    self.put(&name.name, Bound::Changing(target));
                }
                let Some(Bound::Changing(target)) = self.look_up(&name.name).cloned() else {
                    return Err(match self.look_up(&name.name) {
                        Some(Bound::Lost) => lost(&name.name),
                        _ if self.calls > 0 => OUTSIDE.to_owned(),
                        _ => format!("nothing called {} can be changed here", name.name),
                    });
                };
                self.learn_kind(&target, &value);
                let action = Action::Set {
                    name: target,
                    value,
                };
                out.push(self.line, self.with_comment(action, first, last));
                Ok(())
            }
            Stmt::Destructure { targets, value, .. } => {
                let comment = self.comment(first, last);
                let value = self.value(value)?;
                let Val::Tuple(values) = value else {
                    return Err("it takes several values from one".to_owned());
                };
                if values.len() != targets.len() {
                    return Err("the number of names and values differs".to_owned());
                }
                let mut comment = comment;
                let mut values = values;
                for index in 0..values.len() {
                    if let Val::Expr(Expr::Name(helper)) = &values[index]
                        && self.is_top()
                        && self.live.has(&targets[index].name)
                    {
                        let helper = helper.clone();
                        if let Some(named) =
                            self.rename_helper(&helper, &targets[index].name, comment.clone())
                        {
                            comment = None;
                            for value in &mut values {
                                value.replace_name(&helper, &named);
                            }
                        }
                    }
                }
                for (target, value) in targets.iter().zip(values) {
                    if self.live.has(&target.name) {
                        if let Val::List(_) | Val::Object(_) = value {
                            self.bind_made(target, value, None)?;
                            continue;
                        }
                        self.bind(target, value, comment.take(), out)?;
                    }
                }
                Ok(())
            }
            Stmt::Expr { expr, .. } => self.effect(expr, out, first, last, depth),
            Stmt::If(statement) => self.if_steps(statement, out, first, depth),
            Stmt::For(statement) => self.repeat(statement, out, first, depth),
            Stmt::Switch(statement) => self.switch_steps(statement, out, first, depth),
            Stmt::Break { .. } => {
                out.push(self.line, Action::Leave);
                Ok(())
            }
            Stmt::Continue { .. } => Err(super::loops::SKIPS.to_owned()),
            Stmt::While(statement) => self.repeat_while(statement, out, first, depth),
            Stmt::ForIn(statement) => self.repeat_in(statement, out, first, depth),
            Stmt::Once(_) => Err("once blocks are not known yet".to_owned()),
        }
    }

    /// Puts the line's comment on the first of the steps it became.
    fn comment_first(&mut self, first: usize, last: usize) {
        let comment = self.comment(first, last);
        if let Some(step) = self.before.steps.first_mut()
            && step.comment.is_none()
        {
            step.comment = comment;
        }
    }

    fn with_comment(&self, action: Action, first: usize, last: usize) -> Step {
        Step {
            comment: self.comment(first, last),
            action,
        }
    }

    /// Whether the statement being read runs on every candle.
    fn is_top(&self) -> bool {
        self.scopes.len() == 1 && self.conditions == 0
    }

    fn assign(
        &mut self,
        name: &Ident,
        given: &Given<'_>,
        is_var: bool,
        comment: Option<String>,
        out: &mut Block,
    ) -> Read<()> {
        if is_var {
            return self.remember(name, given, comment, out);
        }
        self.list_name = Some(name.name.clone());
        let own = given.own;
        let given = given.value;
        let changes = self.reassigned.contains(&name.name);
        if self.is_top() && !changes {
            self.naming = Some((name.name.clone(), comment.clone()));
        }
        // A plain number at the top is one the user may want to change.
        if self.is_top()
            && !changes
            && let Some(kind) = plain_setting(given)
        {
            let setting = self.setting(kind, None);
            self.put(&name.name, Bound::Value(setting.into()));
            return Ok(());
        }
        let value = self.typed(given, own)?;
        if let Val::List(_) | Val::Object(_) = value {
            self.bind_made(name, value, Some(given))?;
            if self
                .before
                .steps
                .first()
                .is_some_and(|s| s.comment.is_none())
            {
                self.before.steps[0].comment = comment;
            }
            return Ok(());
        }
        if value == Val::Style {
            self.put(&name.name, Bound::Value(value));
            return Ok(());
        }
        if changes {
            let value = self.expr(value)?;
            if self.is_top() && self.steady.contains(&name.name) && self.is_fixed(&value) {
                self.put(&name.name, Bound::Value(value.into()));
                return Ok(());
            }
            let target = self.fresh(&name.name);
            self.remember_name(&target, self.kind(&value), Place::Rules);
            self.put(&name.name, Bound::Changing(target.clone()));
            let action = Action::Set {
                name: target,
                value,
            };
            out.push(self.line, Step { comment, action });
            return Ok(());
        }
        self.bind(name, value, comment, out)
    }

    /// Gives a value that stays the same for the candle its name.
    fn bind(
        &mut self,
        name: &Ident,
        value: Val,
        comment: Option<String>,
        out: &mut Block,
    ) -> Read<()> {
        let Val::Expr(value) = value else {
            self.put(&name.name, Bound::Value(value));
            return Ok(());
        };
        if self.is_top()
            && let Expr::Name(helper) = &value
            && let Some(named) = self.rename_helper(helper, &name.name, comment.clone())
        {
            self.put(&name.name, Bound::Value(named.into()));
            return Ok(());
        }
        // A name for a value the rules change later keeps what it is now.
        let stays = matches!(value, Expr::Name(_)) && !self.can_change(&value);
        let bound = if self.is_fixed(&value) || stays {
            value
        } else if self.is_top() && self.is_prices(&value) {
            Expr::Name(self.calculation(&name.name, value, comment))
        } else if self.conditions == 0 && self.is_prices(&value) {
            self.helper(&name.name, value)
        } else {
            let target = self.fresh(&name.name);
            self.remember_name(&target, self.kind(&value), Place::Rules);
            let action = Action::Set {
                name: target.clone(),
                value,
            };
            out.push(self.line, Step { comment, action });
            Expr::Name(target)
        };
        self.put(&name.name, Bound::Value(bound.into()));
        Ok(())
    }

    /// A `var`: kept from candle to candle.
    fn remember(
        &mut self,
        name: &Ident,
        given: &Given<'_>,
        comment: Option<String>,
        out: &mut Block,
    ) -> Read<()> {
        self.list_name = Some(name.name.clone());
        // What makes its first value is done once.
        let before = std::mem::take(&mut self.before);
        let value = self.typed(given.value, given.own);
        let made = std::mem::replace(&mut self.before, before);
        let value = match value? {
            value @ (Val::List(_) | Val::Object(_)) => {
                return self.remember_made(name, value, made, comment, out);
            }
            Val::Style => {
                self.put(&name.name, Bound::Value(Val::Style));
                return Ok(());
            }
            value => self.expr(value)?,
        };
        let fixed = self.is_fixed(&value) || value == Expr::Missing;
        // Where it starts is known only for a line that every candle reaches,
        // or with a value that stays the same.
        if self.conditions > 0 && !fixed {
            return Err("a value kept from candle to candle starts inside a block".to_owned());
        }
        let target = self.fresh(&name.name);
        self.remember_name(&target, self.kind(&value), Place::Rules);
        self.file.remembered.push(Remembered {
            name: target.clone(),
            comment,
            start: if fixed { value.clone() } else { Expr::Missing },
        });
        self.put(&name.name, Bound::Changing(target.clone()));
        let mut made = made;
        if !fixed {
            self.note("it starts from the first candle the strategy runs on");
            let set = Action::Set {
                name: target,
                value,
            };
            made.push(self.line, set);
        }
        if !made.steps.is_empty() {
            self.once(made, out);
        }
        Ok(())
    }

    /// Adds a setting under the name waiting for one, or one made from its
    /// label, and gives back how the rules call it.
    pub fn setting(&mut self, kind: SettingKind, label: Option<String>) -> Expr {
        let (wanted, comment) = self.naming.take().unwrap_or_else(|| {
            let label = label.as_deref().unwrap_or("setting");
            (names::from_label(label), None)
        });
        let name = self.fresh(&wanted);
        if self.stays.contains(&name) {
            let number = match kind {
                #[allow(clippy::cast_precision_loss)] // Pine's numbers are doubles
                SettingKind::Whole { value, .. } => Some(value as f64),
                SettingKind::Number { value, .. } => Some(value),
                _ => None,
            };
            if let Some(number) = number {
                self.known.insert(name, (Kind::Number, Place::Setting));
                self.note(format!(
                    "it stays {number}, because a loop is written out for it; to change it, change the script and import it again"
                ));
                return value::negative(number);
            }
        }
        let holds = match &kind {
            SettingKind::Whole { .. } | SettingKind::Number { .. } => Kind::Number,
            SettingKind::YesNo { .. } => Kind::Truth,
            SettingKind::Choice { .. } => Kind::Text,
            SettingKind::Clock { .. } => Kind::Clock,
        };
        self.remember_name(&name, holds, Place::Setting);
        self.file.settings.push(Setting {
            name: name.clone(),
            label: label
                .map(|label| super::shown(label.trim()))
                .filter(|label| !label.is_empty()),
            comment,
            kind,
        });
        Expr::Name(name)
    }

    /// Learns what a value that started out missing holds.
    fn learn_kind(&mut self, name: &str, value: &Expr) {
        let kind = self.kind(value);
        if let Some((known, _)) = self.known.get_mut(name)
            && *known == Kind::Unknown
        {
            *known = kind;
        }
    }

    pub fn put(&mut self, name: &str, bound: Bound) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_owned(), bound);
        }
    }

    /// What a name stands for here.
    pub fn look_up(&self, name: &str) -> Option<&Bound> {
        let inner = self.scopes[self.base..].iter().rev();
        inner
            .chain(self.scopes.first())
            .find_map(|scope| scope.get(name))
    }

    /// Everything that uses `name` from here on is refused too.
    fn lose(&mut self, name: &str) {
        let holder = (self.base..self.scopes.len())
            .rev()
            .find(|&index| self.scopes[index].contains_key(name))
            .unwrap_or(self.scopes.len() - 1);
        self.scopes[holder].insert(name.to_owned(), Bound::Lost);
    }

    /// A call that stands by itself.
    fn effect(
        &mut self,
        expr: &Pine,
        out: &mut Block,
        first: usize,
        last: usize,
        depth: u32,
    ) -> Read<()> {
        let Pine::Call { callee, args, .. } = expr else {
            self.only_changes(expr)?;
            self.comment_first(first, last);
            return Ok(());
        };
        if super::live::is_order(&callee.name) {
            let comment = self.comment(first, last);
            let kept = out.steps.len();
            self.order(&callee.name, args, out)?;
            if let Some(step) = out.steps.get_mut(kept) {
                step.comment = comment;
            }
            return Ok(());
        }
        if let Some(function) = self.functions.get(&callee.name).copied() {
            return self.call_steps(function, args, out, depth);
        }
        if let Some((of, method)) = callee.name.rsplit_once('.')
            && self.live.ordering.contains(method)
            && self.look_up(super::live::head(of)).is_some()
            && let Some(function) = self.functions.get(method).copied()
        {
            let receiver = Pine::Ident(Ident {
                name: of.to_owned(),
                span: callee.span,
            });
            let args = super::calls::with_receiver(&receiver, args);
            return self.call_steps(function, &args, out, depth);
        }
        self.only_changes(expr)?;
        self.comment_first(first, last);
        Ok(())
    }

    /// A block's steps, in a scope of its own.
    pub fn block(&mut self, statements: &[Stmt], depth: u32) -> Block {
        let mut out = Block::default();
        self.scopes.push(std::collections::HashMap::new());
        self.conditions += 1;
        for (index, statement) in statements.iter().enumerate() {
            self.leaves_next = matches!(statements.get(index + 1), Some(Stmt::Break { .. }));
            self.statement(statement, &mut out, depth);
        }
        self.leaves_next = false;
        self.conditions -= 1;
        self.scopes.pop();
        out
    }

    fn if_steps(
        &mut self,
        statement: &IfStmt,
        out: &mut Block,
        first: usize,
        depth: u32,
    ) -> Read<()> {
        let comment = self.comment(first, first);
        let mut questions = vec![(self.question(&statement.cond)?, statement, comment)];
        let mut current = statement;
        // An `else if` becomes a further question while it can be asked.
        let rest = loop {
            match current.else_branch.as_deref() {
                Some([statement @ Stmt::If(inner)]) if self.live.needs(statement) => {
                    self.conditions += 1;
                    let when = self.question(&inner.cond);
                    self.conditions -= 1;
                    let Ok(when) = when else {
                        break current.else_branch.as_deref();
                    };
                    let (line, _) = self.lines_of(inner.span);
                    questions.push((when, inner, self.comment(line, line)));
                    current = inner;
                }
                rest => break rest,
            }
        };
        let mut blocks = Vec::new();
        let held = self.in_lists();
        let mut gone = Vec::new();
        for (when, branch, comment) in questions {
            let block = self.branch(&branch.then_branch, depth + 1, &held, &mut gone);
            blocks.push((when, comment, block));
        }
        let otherwise = self.branch(rest.unwrap_or_default(), depth + 1, &held, &mut gone);
        self.lose_objects(gone);
        self.push_if(blocks, otherwise, out);
        Ok(())
    }

    /// Adds an `if` from its questions and what they lead to.
    pub fn push_if(
        &self,
        questions: Vec<(Expr, Option<String>, Block)>,
        otherwise: Block,
        out: &mut Block,
    ) {
        let mut questions = questions.into_iter();
        let Some((when, comment, then)) = questions.next() else {
            out.steps.extend(otherwise.steps);
            out.origins.extend(otherwise.origins);
            return;
        };
        let mut origins = vec![then.origins];
        let otherwise_if = questions
            .map(|(when, comment, block)| {
                origins.push(block.origins);
                Branch {
                    comment,
                    when,
                    then: block.steps,
                }
            })
            .collect();
        origins.push(otherwise.origins);
        let action = Action::If {
            when,
            then: then.steps,
            otherwise_if,
            otherwise: otherwise.steps,
        };
        out.push_with(self.line, Step { comment, action }, origins);
    }

    fn switch_steps(
        &mut self,
        statement: &SwitchStmt,
        out: &mut Block,
        first: usize,
        depth: u32,
    ) -> Read<()> {
        let mut comment = self.comment(first, first);
        let subject = statement.subject.as_ref();
        let subject = subject.map(|subject| self.value(subject)).transpose()?;
        let mut questions = Vec::new();
        let mut otherwise = Block::default();
        let held = self.in_lists();
        let mut gone = Vec::new();
        for arm in &statement.arms {
            let when = self.arm_question(subject.as_ref(), arm.label.as_ref())?;
            let block = self.branch(&arm.body, depth + 1, &held, &mut gone);
            match when {
                Some(when) => questions.push((when, comment.take(), block)),
                None => otherwise = block,
            }
        }
        self.lose_objects(gone);
        self.push_if(questions, otherwise, out);
        Ok(())
    }

    /// The question a switch asks before one of its arms; `None` for the
    /// last, which has no label.
    pub fn arm_question(
        &mut self,
        subject: Option<&Val>,
        label: Option<&Pine>,
    ) -> Read<Option<Expr>> {
        let Some(label) = label else {
            return Ok(None);
        };
        let label = self.value(label)?;
        let answer = match subject {
            Some(subject) => self.compared(CompareOp::Equal, subject.clone(), label)?,
            None => label,
        };
        self.truth(answer).map(Some)
    }
}

/// What a name is given, and the own type it is said to hold.
struct Given<'p> {
    value: &'p Pine,
    own: Option<&'p String>,
}

/// Why a line that uses a lost name is refused.
pub fn lost(name: &str) -> String {
    format!("it uses {name}, which was not converted")
}

/// The setting a plain number, or true or false, makes.
fn plain_setting(value: &Pine) -> Option<SettingKind> {
    let (value, sign) = match value {
        Pine::Unary {
            op: pinewasm_syntax::ast::UnaryOp::Neg,
            operand,
            ..
        } => (operand.as_ref(), -1),
        value => (value, 1),
    };
    match value {
        Pine::Int { value, .. } => Some(SettingKind::Whole {
            value: value.checked_mul(sign)?,
            min: None,
            max: None,
            step: None,
        }),
        Pine::Float { value, .. } => Some(SettingKind::Number {
            value: value * f64::from(i32::try_from(sign).ok()?),
            min: None,
            max: None,
            step: None,
        }),
        Pine::Bool { value, .. } if sign == 1 => Some(SettingKind::YesNo { value: *value }),
        _ => None,
    }
}

/// Whether a statement is, or only holds, calls that draw.
fn draws(statement: &Stmt) -> bool {
    match statement {
        Stmt::Expr {
            expr: Pine::Call { callee, .. },
            ..
        } => names::is_drawing(&callee.name),
        _ => {
            let mut found = false;
            super::live::each_block(statement, &mut |block| found |= block.iter().any(draws));
            found
        }
    }
}

/// Calls `see` for every expression in the steps.
pub fn each_expr(steps: &[Step], see: &mut dyn FnMut(&Expr)) {
    fn levels(protection: &Protection, see: &mut dyn FnMut(&Expr)) {
        let trail = protection.trail.iter();
        let trail = trail.flat_map(|trail| [Some(&trail.by), trail.after.as_ref()]);
        let rest = [protection.stop.as_ref(), protection.target.as_ref()];
        for level in rest.into_iter().chain(trail).flatten() {
            match level {
                Level::Points(expr) | Level::Percent(expr) | Level::Price(expr) => see(expr),
            }
        }
    }
    for step in steps {
        match &step.action {
            Action::Set { value, .. } => see(value),
            Action::If {
                when,
                then,
                otherwise_if,
                otherwise,
            } => {
                see(when);
                each_expr(then, see);
                for branch in otherwise_if {
                    see(&branch.when);
                    each_expr(&branch.then, see);
                }
                each_expr(otherwise, see);
            }
            Action::Repeat { from, to, body, .. } => {
                see(from);
                see(to);
                each_expr(body, see);
            }
            Action::Enter(entry) => {
                match &entry.size {
                    Size::Lots(size)
                    | Size::Units(size)
                    | Size::Money(size)
                    | Size::EquityPercent(size) => see(size),
                }
                entry.limit.iter().chain(&entry.trigger).for_each(&mut *see);
                levels(&entry.protection, see);
            }
            Action::Protect { protection, .. } => levels(protection, see),
            Action::Change { how, .. } => how.values().into_iter().for_each(&mut *see),
            Action::Leave
            | Action::Close { .. }
            | Action::Cancel { .. }
            | Action::NotConverted { .. }
            | Action::Note(_) => {}
        }
    }
}
