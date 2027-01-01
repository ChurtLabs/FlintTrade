//! Loops: `for` in either direction and by any step, and `while`.

use std::collections::{HashMap, HashSet};

use flinttrade_strategy::file::{Action, Expr};
use flinttrade_strategy::words::Kind;
use pinewasm_syntax::ast::{Expr as Pine, ForStmt, IfStmt, Stmt, WhileStmt};

use super::value::{self, num};
use super::words::MOST_TURNS;
use super::{Block, Bound, Place, Read, Reader};

pub const SKIPS: &str = "it skips to the next turn of a loop from deep inside it";

/// More turns than one candle's allowance of work has room for, so a loop
/// that never ends stops the strategy instead of ending early.
const NO_END: f64 = 1_000_000.0;

impl Reader<'_> {
    pub fn repeat(
        &mut self,
        statement: &ForStmt,
        out: &mut Block,
        first: usize,
        depth: u32,
    ) -> Read<()> {
        if names_entries(&statement.body) {
            return self.write_out(statement, out, depth);
        }
        #[allow(clippy::cast_precision_loss)] // Pine's numbers are doubles
        let step = match &statement.step {
            None => 1.0,
            Some(Pine::Int { value, .. }) if *value > 0 => *value as f64,
            Some(_) => return Err("how far its loop steps is not a plain number".to_owned()),
        };
        let mut from = self.number(&statement.start)?;
        let to = self.number(&statement.end)?;
        let is_down = match (&from, &to) {
            (Expr::Number(from), Expr::Number(to)) => from > to,
            // It counts to a number, so most likely down to it.
            (_, Expr::Number(_)) => {
                self.note(
                    "Pine counts up when the start is below the end; FlintTrade then does not repeat",
                );
                true
            }
            _ => {
                self.note(
                    "Pine counts down when the end is below the start; FlintTrade then does not repeat",
                );
                false
            }
        };
        // Pine 6 works out the end again before each turn, and the numbers of
        // a loop that does not count up by one are worked out from its start.
        let is_plain = !is_down && step <= 1.0;
        if !is_plain && self.can_change(&from) {
            from = self.hold_expr("from", from)?;
        }
        let moves_end = self.version >= 6 && self.changes_read(&statement.body, &to);
        if moves_end && !is_plain {
            return Err("its loop changes how far it goes while it runs".to_owned());
        }
        let mut read = HashSet::new();
        if self.version >= 6 {
            read.extend(words(&statement.end));
        }
        if !is_plain {
            read.extend(words(&statement.start));
        }
        let mut changes = false;
        for inner in &statement.body {
            inner.for_each_assigned_name(&mut |name| changes |= read.contains(&name.name));
        }
        if changes {
            return Err("its loop changes how far it goes while it runs".to_owned());
        }
        let body = without_skips(&statement.body)?;
        let comment = self.comment(first, first);
        let named = &statement.counter.name;
        let counter = self.fresh(if is_plain { named } else { "turn" });
        self.remember_name(&counter, Kind::Number, Place::Rules);
        let mut steps = Block::default();
        let (from, to, number) = if is_plain && moves_end {
            let past = value::above(value::name(&counter), to);
            let mut leave = Block::default();
            leave.push(self.line, Action::Leave);
            self.push_if(vec![(past, None, leave)], Block::default(), &mut steps);
            (from, num(NO_END), counter.clone())
        } else if is_plain {
            (from, value::add(to, num(1.0)), counter.clone())
        } else {
            let way = if is_down { value::sub } else { value::add };
            let apart = if is_down {
                value::sub(from.clone(), to)
            } else {
                value::sub(to, from.clone())
            };
            let (turns, gone) = if step <= 1.0 {
                (apart, value::name(&counter))
            } else {
                (
                    value::call("floor", [value::div(apart, num(step))]),
                    value::mul(value::name(&counter), num(step)),
                )
            };
            let number = self.fresh(named);
            self.remember_name(&number, Kind::Number, Place::Rules);
            let set = Action::Set {
                name: number.clone(),
                value: way(from, gone),
            };
            steps.push(self.line, set);
            (num(0.0), value::add(turns, num(1.0)), number)
        };
        let mut scope = HashMap::new();
        scope.insert(named.clone(), Bound::Value(value::name(&number).into()));
        let body = self.loop_block(&body, depth + 1, scope);
        steps.steps.extend(body.steps);
        steps.origins.extend(body.origins);
        let action = Action::Repeat {
            counter,
            from,
            to,
            body: steps.steps,
        };
        let step = flinttrade_strategy::file::Step { comment, action };
        out.push_with(self.line, step, vec![steps.origins]);
        Ok(())
    }

    /// Writes a loop out turn by turn, as each turn's entries have names of
    /// their own. How often it goes round must be known.
    fn write_out(&mut self, statement: &ForStmt, out: &mut Block, depth: u32) -> Read<()> {
        let mut whole = |of: &Pine| -> Read<i64> {
            let number = self.number(of)?;
            self.whole_as_it_stands(&number)
        };
        let (from, to) = (whole(&statement.start)?, whole(&statement.end)?);
        let step = statement.step.as_ref().map_or(Ok(1), whole)?.abs();
        if step == 0 || (to - from).abs() / step >= MOST_TURNS {
            return Err(format!("its loop goes round more than {MOST_TURNS} times"));
        }
        let body = without_skips(&statement.body)?;
        if body.iter().any(leaves) {
            return Err("it names entries in a loop that may stop early".to_owned());
        }
        self.note("the loop is written out turn by turn, as each turn names its own entry");
        let turns = (to - from).abs() / step;
        let way = if from <= to { step } else { -step };
        for turn in 0..=turns {
            #[allow(clippy::cast_precision_loss)] // small
            let counter = value::negative((from + turn * way) as f64);
            let counter = Bound::Value(counter.into());
            self.scopes
                .push([(statement.counter.name.clone(), counter)].into());
            let notes = std::mem::take(&mut self.notes);
            let steps = self.block(&body, depth + 1);
            self.notes = notes;
            self.scopes.pop();
            out.steps.extend(steps.steps);
            out.origins.extend(steps.origins);
        }
        Ok(())
    }

    /// A `while`: repeats while its question is yes, and leaves when it isn't.
    pub fn repeat_while(
        &mut self,
        statement: &WhileStmt,
        out: &mut Block,
        first: usize,
        depth: u32,
    ) -> Read<()> {
        let body = without_skips(&statement.body)?;
        let comment = self.comment(first, first);
        let counter = self.fresh("turn");
        self.remember_name(&counter, Kind::Number, Place::Rules);
        // The question is asked on every turn, and so is what it needs.
        let outside = std::mem::take(&mut self.before);
        self.conditions += 1;
        let standing = std::mem::replace(&mut self.standing, self.conditions);
        self.lose_moved(&statement.body);
        let when = self.question(&statement.cond);
        self.standing = standing;
        self.conditions -= 1;
        let mut steps = std::mem::replace(&mut self.before, outside);
        let when = when?;
        let body = self.loop_block(&body, depth + 1, HashMap::new());
        let mut otherwise = Block::default();
        otherwise.push(self.line, Action::Leave);
        self.push_if(vec![(when, None, body)], otherwise, &mut steps);
        let action = Action::Repeat {
            counter,
            from: num(0.0),
            to: num(NO_END),
            body: steps.steps,
        };
        let step = flinttrade_strategy::file::Step { comment, action };
        out.push_with(self.line, step, vec![steps.origins]);
        Ok(())
    }
}

fn words(expr: &Pine) -> HashSet<String> {
    let mut found = HashSet::new();
    expr.for_each_ident(&mut |word| {
        found.insert(word.name.clone());
    });
    found
}

/// Whether a loop places orders and makes text, which can only be their names.
fn names_entries(body: &[Stmt]) -> bool {
    let (mut orders, mut text) = (false, false);
    for statement in body {
        statement.for_each_read_ident(&mut |word| {
            orders |= super::live::is_order(&word.name);
            text |= matches!(word.name.as_str(), "str.tostring" | "tostring");
        });
    }
    orders && text
}

/// Whether the statement can leave the loop it is in.
fn leaves(statement: &Stmt) -> bool {
    match statement {
        Stmt::Break { .. } => true,
        Stmt::For(_) | Stmt::ForIn(_) | Stmt::While(_) => false,
        _ => {
            let mut found = false;
            super::live::each_block(statement, &mut |block| found |= block.iter().any(leaves));
            found
        }
    }
}

/// Whether a function's statement holds a loop that can't be written out turn
/// by turn: through a list, while a question is yes, or one it may leave.
pub fn is_open_ended(statement: &Stmt) -> bool {
    match statement {
        Stmt::ForIn(_) | Stmt::While(_) | Stmt::Break { .. } | Stmt::Continue { .. } => true,
        _ => {
            let mut found = false;
            super::live::each_block(statement, &mut |block| {
                found |= block.iter().any(is_open_ended);
            });
            found
        }
    }
}

/// A loop's body without its `continue`s: what a turn skips goes under the
/// other answer of the question that skips it.
pub fn without_skips(body: &[Stmt]) -> Read<Vec<Stmt>> {
    let Some(at) = body.iter().position(skips) else {
        return Ok(body.to_vec());
    };
    let (kept, rest) = (&body[..at], &body[at + 1..]);
    let mut kept = kept.to_vec();
    let inner = match &body[at] {
        Stmt::Continue { .. } => return Ok(kept),
        Stmt::If(inner) => inner,
        _ => return Err(SKIPS.to_owned()),
    };
    let otherwise = inner.else_branch.as_deref().unwrap_or_default();
    let branch = |own: &[Stmt], is_last: bool| {
        let mut all = own.to_vec();
        if !is_last {
            // A name the branch makes would hide the one the rest reads.
            let mut made = HashSet::new();
            for statement in own {
                if let Stmt::Assign { name, .. } = statement {
                    made.insert(name.name.clone());
                }
                if let Stmt::Destructure { targets, .. } = statement {
                    made.extend(targets.iter().map(|target| target.name.clone()));
                }
            }
            let mut hides = false;
            for statement in rest {
                statement.for_each_read_ident(&mut |word| hides |= made.contains(&word.name));
                statement.for_each_assigned_name(&mut |word| hides |= made.contains(&word.name));
            }
            if hides {
                return Err(SKIPS.to_owned());
            }
            all.extend_from_slice(rest);
        }
        without_skips(&all)
    };
    let lasts = (always_skips(&inner.then_branch), always_skips(otherwise));
    if lasts == (false, false) && !rest.is_empty() {
        return Err(SKIPS.to_owned());
    }
    let then_branch = branch(&inner.then_branch, lasts.0)?;
    let otherwise = branch(otherwise, lasts.1)?;
    let end = rest.last().map_or(inner.span, Stmt::span);
    kept.push(Stmt::If(IfStmt {
        cond: inner.cond.clone(),
        then_branch,
        else_branch: (!otherwise.is_empty()).then_some(otherwise),
        span: inner.span.to(end),
    }));
    Ok(kept)
}

/// Whether the statement can skip to the next turn of the loop it is in.
fn skips(statement: &Stmt) -> bool {
    match statement {
        Stmt::Continue { .. } => true,
        Stmt::For(_) | Stmt::ForIn(_) | Stmt::While(_) => false,
        _ => {
            let mut found = false;
            super::live::each_block(statement, &mut |block| found |= block.iter().any(skips));
            found
        }
    }
}

/// Whether what comes after these statements is always skipped.
fn always_skips(statements: &[Stmt]) -> bool {
    statements.iter().any(|statement| match statement {
        Stmt::Continue { .. } => true,
        Stmt::If(inner) => {
            always_skips(&inner.then_branch)
                && inner.else_branch.as_deref().is_some_and(always_skips)
        }
        _ => false,
    })
}
