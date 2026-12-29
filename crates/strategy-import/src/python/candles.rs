//! Reads a script that goes through its candles one by one in a loop of its
//! own and keeps the position in a variable.
//!
//! One turn of the loop is what the strategy does on a candle. What the loop
//! keeps from turn to turn becomes remembered values. Such a script sends no
//! orders, so after each turn the strategy holds whatever the variable says.

use std::collections::HashMap;

use flinttrade_strategy::file::{Expr, FillTime, Side};
use flinttrade_strategy::words::Kind;
use ruff_python_ast as py;
use ruff_python_ast::Stmt;
use ruff_python_ast::visitor::{Visitor, walk_stmt};

use super::steps::{State, assigned};
use super::value::{Read, Val, ago, plain};
use super::{Phase, Reader};
use crate::pine::value::{above, add, below, name, num, sub};

/// Names for the variable that holds the position, the surest first.
const HOLDS: &[&str] = &[
    "position",
    "pos",
    "current_position",
    "in_position",
    "inposition",
    "in_trade",
    "in_market",
    "in_long",
    "is_long",
    "long_position",
    "holding",
    "invested",
    "bought",
    "shares",
    "holdings",
    "quantity",
    "qty",
    "units",
    "position_size",
];

/// A loop over the candles, with what was known before it.
#[derive(Debug, Clone)]
pub struct Loop<'a> {
    own: &'a py::StmtFor,
    before: State<'a>,
    /// What its target is on each candle.
    item: Val<'a>,
    first: Expr,
    holds: &'a str,
}

/// The variable of the loop being read that holds the position.
#[derive(Debug, Clone)]
pub struct Holds<'a> {
    pub own: &'a str,
    /// It says so in words, such as `"LONG"`, or as nothing.
    pub in_words: bool,
    /// It buys at the open of the candle after.
    pub at_open: bool,
}

/// The side a word for a position means: 1, -1 or 0.
pub fn side_word(text: &str) -> Option<f64> {
    match text.to_ascii_lowercase().as_str() {
        "long" | "buy" | "bought" | "bull" | "in" | "open" => Some(1.0),
        "short" | "sell" | "sold" | "bear" => Some(-1.0),
        "" | "none" | "flat" | "out" | "neutral" | "closed" | "cash" => Some(0.0),
        _ => None,
    }
}

/// Every value a statement gives a plain name, with none for `x += …`.
fn given<'a>(body: &'a [Stmt], see: &mut dyn FnMut(&'a str, Option<&'a py::Expr>)) {
    struct Find<'a, 'b>(&'b mut dyn FnMut(&'a str, Option<&'a py::Expr>));
    impl<'a> Visitor<'a> for Find<'a, '_> {
        fn visit_stmt(&mut self, statement: &'a Stmt) {
            match statement {
                Stmt::Assign(own) => {
                    for target in &own.targets {
                        match (target, &*own.value) {
                            (py::Expr::Name(name), value) => {
                                (self.0)(name.id.as_str(), Some(value));
                            }
                            (py::Expr::Tuple(names), py::Expr::Tuple(values))
                                if names.elts.len() == values.elts.len() =>
                            {
                                for (name, value) in names.elts.iter().zip(&values.elts) {
                                    if let py::Expr::Name(name) = name {
                                        (self.0)(name.id.as_str(), Some(value));
                                    }
                                }
                            }
                            (py::Expr::Tuple(names), _) => {
                                for name in &names.elts {
                                    if let py::Expr::Name(name) = name {
                                        (self.0)(name.id.as_str(), None);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Stmt::AnnAssign(own) => {
                    if let py::Expr::Name(name) = &*own.target {
                        (self.0)(name.id.as_str(), own.value.as_deref());
                    }
                }
                Stmt::AugAssign(own) => {
                    if let py::Expr::Name(name) = &*own.target {
                        (self.0)(name.id.as_str(), None);
                    }
                }
                _ => {}
            }
            walk_stmt(self, statement);
        }
    }
    let mut find = Find(see);
    for statement in body {
        find.visit_stmt(statement);
    }
}

/// Whether anything in a loop ends it early.
fn ends_early(body: &[Stmt]) -> bool {
    struct Find(bool);
    impl Visitor<'_> for Find {
        fn visit_stmt(&mut self, statement: &Stmt) {
            match statement {
                Stmt::Break(_) | Stmt::Return(_) => self.0 = true,
                // It can only end itself, and is refused where it stands.
                Stmt::For(_) | Stmt::While(_) | Stmt::FunctionDef(_) => {}
                _ => walk_stmt(self, statement),
            }
        }
    }
    let mut find = Find(false);
    for statement in body {
        find.visit_stmt(statement);
    }
    find.0
}

impl<'a> Reader<'a> {
    /// What is known of a name before the loop.
    fn known_before(
        before: &State<'a>,
        globals: &HashMap<String, Val<'a>>,
        own: &str,
    ) -> Option<Val<'a>> {
        let frame = before.frames.last().and_then(|frame| frame.get(own));
        frame.or_else(|| globals.get(own)).cloned()
    }

    /// `for i in range(1, len(df)):` and its like, kept to be read as rules.
    pub fn candle_loop(
        &mut self,
        own: &'a py::StmtFor,
        item: Val<'a>,
        first: Expr,
    ) -> Read<Loop<'a>> {
        if ends_early(&own.body) || !own.orelse.is_empty() {
            return Err("it stops going through the candles early".to_owned());
        }
        let mut names = Vec::new();
        given(&own.body, &mut |own, _| names.push(own));
        let holds = HOLDS.iter().find_map(|word| {
            names
                .iter()
                .find(|own| own.eq_ignore_ascii_case(word))
                .copied()
        });
        let holds = holds.ok_or(
            "it goes through the candles one by one, but no variable called position or the like says what it holds",
        )?;
        let is_two = |own: &str| own.contains("short") && own.contains("pos") || own == "in_short";
        if names
            .iter()
            .any(|own| *own != holds && is_two(&own.to_ascii_lowercase()))
        {
            return Err(
                "it keeps a long and a short position apart, which isn't read yet".to_owned(),
            );
        }
        if Self::known_before(&self.state, &self.globals, holds).is_none() {
            return Err(format!("{holds} has no value before the loop"));
        }
        Ok(Loop {
            own,
            before: self.state.clone(),
            item,
            first,
            holds,
        })
    }

    /// Reads one turn of the loop as the rules of a candle's close.
    pub fn read_loop(&mut self, turn: &Loop<'a>) -> Read<()> {
        let body = &turn.own.body;
        let cases = std::mem::take(&mut self.state.cases);
        self.state = turn.before.clone();
        self.state.cases = cases;

        // How many candles there are is known only at the end.
        let to_end = |val: &mut Val<'a>| {
            if let Val::Bar(_) = val {
                *val = Val::Endless(false);
            }
        };
        self.state
            .frames
            .iter_mut()
            .flat_map(|own| own.values_mut())
            .for_each(to_end);
        self.globals.values_mut().for_each(to_end);

        let (mut sides, mut in_words, mut adds) = (Vec::new(), false, false);
        let mut own_size = false;
        given(body, &mut |own, value| {
            if own != turn.holds {
                return;
            }
            let mut side = |value: &py::Expr, way: f64| match value {
                py::Expr::NumberLiteral(number) => match &number.value {
                    py::Number::Int(int) if int.as_i64() == Some(0) => {}
                    py::Number::Float(float) if *float == 0.0 => {}
                    _ => sides.push(way),
                },
                py::Expr::BooleanLiteral(truth) if !truth.value => {}
                py::Expr::NoneLiteral(_) => {}
                py::Expr::BooleanLiteral(_) => sides.push(way),
                py::Expr::StringLiteral(text) => {
                    in_words = true;
                    sides.extend(side_word(text.value.to_str()).filter(|side| *side != 0.0));
                }
                _ => {
                    own_size = true;
                    sides.push(way);
                }
            };
            match value {
                None => adds = true,
                Some(py::Expr::UnaryOp(unary)) if unary.op == py::UnaryOp::USub => {
                    side(&unary.operand, -1.0);
                }
                Some(value) => side(value, 1.0),
            }
        });
        if adds {
            return Err(format!(
                "it adds to {} or takes a part away, which isn't read yet",
                turn.holds
            ));
        }
        if let Some(Val::Text(_)) = Self::known_before(&self.state, &self.globals, turn.holds) {
            in_words = true;
        }
        if own_size {
            self.changed(
                "it works out its size from its own money; here that is the setting called units",
            );
        }
        self.holds = Some(Holds {
            own: turn.holds,
            in_words,
            at_open: false,
        });
        self.loop_keepers(body);
        self.assign(&turn.own.target, turn.item.clone())?;
        let statements: Vec<&'a Stmt> = body.iter().collect();
        self.run(&statements);
        self.state.returned = None;

        let held = self.state.me.get(turn.holds).cloned();
        let held = held.ok_or("what it holds can't be told")?;
        let wants: Vec<(Side, Expr)> = [(Side::Buy, 1.0), (Side::Sell, -1.0)]
            .into_iter()
            .filter(|(_, way)| sides.contains(way))
            .map(|(side, _)| {
                let Val::Expr(expr) = &held else {
                    return Err("what it holds can't be told on every candle".to_owned());
                };
                let wants = match (self.kind(expr), side) {
                    (Kind::Truth, _) => expr.clone(),
                    (_, Side::Buy) => above(expr.clone(), num(0.0)),
                    (_, Side::Sell) => below(expr.clone(), num(0.0)),
                };
                Ok((side, wants))
            })
            .collect::<Read<_>>()?;
        if wants.is_empty() {
            return Err("it never holds anything".to_owned());
        }
        let at_open = self.holds.take().is_some_and(|holds| holds.at_open);
        let when = if at_open {
            self.file.test.fill = FillTime::NextOpen;
            "at the open of the candle after the one"
        } else {
            self.file.test.fill = FillTime::SameClose;
            "at the close of the candle"
        };
        self.notes.push(format!(
            "The script sends no orders and keeps its own account of its trades, which is left out. Here it holds as many units as the setting called units, bought or sold {when} on which {} changes, also where the script counts another price, such as its stop.",
            turn.holds
        ));
        let units = self.units_setting();
        self.hold_side(&wants, &units, wants.len() == 2)?;
        if plain(&turn.first) != Some(0.0) {
            self.starts_at.push(turn.first.clone());
        }
        Ok(())
    }

    /// Finds what the loop keeps from candle to candle.
    fn loop_keepers(&mut self, body: &'a [Stmt]) {
        let (mut kept, mut changed) = (Vec::new(), Vec::new());
        for statement in body {
            assigned(statement, &mut |target, is_whole| {
                if let py::Expr::Name(own) = target {
                    let own = own.id.as_str();
                    let list = if is_whole { &mut kept } else { &mut changed };
                    if !list.contains(&own) {
                        list.push(own);
                    }
                }
            });
        }
        for own in changed {
            let Some(before) = Self::known_before(&self.state, &self.globals, own) else {
                continue;
            };
            if !matches!(before, Val::Data | Val::Line(_)) {
                let reason = "it is a list the loop changes, which isn't read yet";
                self.put(own, Val::Unknown(reason.to_owned()));
            }
        }
        for own in kept {
            let Some(mut before) = Self::known_before(&self.state, &self.globals, own) else {
                continue;
            };
            if self.is_held_in_words(own) {
                before = match &before {
                    Val::Text(text) => side_word(text).map_or(before, |side| num(side).into()),
                    Val::None => num(0.0).into(),
                    _ => before,
                };
            }
            if let Some(frame) = self.state.frames.last_mut() {
                frame.remove(own);
            }
            let before = match self.lost.get(own) {
                Some(reason) => Val::Unknown(reason.clone()),
                None => before,
            };
            self.state.me.insert(own.to_owned(), before);
            self.in_loop.insert(own.to_owned());
            self.remember(own);
        }
    }

    fn put(&mut self, own: &str, val: Val<'a>) {
        if let Some(frame) = self.state.frames.last_mut() {
            frame.insert(own.to_owned(), val);
        }
    }

    /// Whether this is the position, told in words.
    fn is_held_in_words(&self, own: &str) -> bool {
        self.holds
            .as_ref()
            .is_some_and(|holds| holds.in_words && holds.own == own)
    }

    /// The position as a number where the loop tells it in words.
    pub fn held_word(&self, own: &str, val: Val<'a>) -> Val<'a> {
        if !self.is_held_in_words(own) {
            return val;
        }
        match &val {
            Val::None => num(0.0).into(),
            Val::Text(text) => match side_word(text) {
                Some(side) => num(side).into(),
                None => Val::Unknown(format!("{text:?} is no side that is known")),
            },
            _ => val,
        }
    }

    /// Whether an expression is the position a loop tells in words.
    pub fn is_held_word(&self, val: &Val<'a>) -> bool {
        let (Some(holds), Val::Expr(Expr::Name(own))) = (&self.holds, val) else {
            return false;
        };
        holds.in_words && self.remembered.get(holds.own) == Some(own)
    }

    /// What each candle is in a loop over something, and the first it looks at.
    pub fn each_candle(&self, of: &Val<'a>) -> Option<(Val<'a>, Expr)> {
        if !self.is_by_columns() || self.phase != Phase::Module {
            return None;
        }
        match of {
            Val::Each(item, first) => Some(((**item).clone(), first.clone())),
            Val::Line(expr) => Some((Val::Expr(expr.clone()), num(0.0))),
            Val::Moment => Some((self.label(), num(0.0))),
            _ => None,
        }
    }

    /// What names a candle in the table of prices: its time, or its number.
    pub fn label(&self) -> Val<'a> {
        const TIMES: &[&str] = &["index_col", "set_index", "DatetimeIndex", "yfinance", "yf."];
        if TIMES.iter().any(|word| self.source.contains(word)) {
            Val::Moment
        } else {
            Val::Bar(num(0.0))
        }
    }

    /// One candle of the prices or of a line, by an index of the loop.
    pub fn of_candle(&mut self, of: &Val<'a>, index: &Val<'a>) -> Option<Read<Val<'a>>> {
        let words = |val: &Val<'a>| matches!(val, Val::Text(_));
        Some(match (of, index) {
            // `df.loc[i, "Close"]`
            (Val::Data, Val::Tuple(place)) => match place.as_slice() {
                [at, word] if words(word) => match self.of_candle(of, at)? {
                    Ok(row) => return self.of_candle(&row, word),
                    failed => failed,
                },
                _ => return None,
            },
            (Val::Data, Val::Bar(_) | Val::Moment) => self.turns_back(index).map(Val::Row),
            (Val::Row(_), Val::Text(word)) => self.part(of.clone(), word),
            (Val::Line(expr), at) => self.turns_back(at).map(|back| match plain(&back) {
                Some(back) if back < 0.0 => {
                    if back == -1.0
                        && self.written_out(expr) == name("open")
                        && let Some(holds) = &mut self.holds
                    {
                        holds.at_open = true;
                    }
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let by = -back as u32;
                    Val::Later(expr.clone(), by)
                }
                _ => Val::Expr(ago(expr.clone(), back)),
            }),
            (Val::Moment, at @ (Val::Bar(_) | Val::Moment)) => {
                self.turns_back(at).and_then(|back| {
                    if plain(&back) == Some(0.0) {
                        Ok(Val::Moment)
                    } else {
                        Err("it reads the time of an earlier candle".to_owned())
                    }
                })
            }
            _ => return None,
        })
    }

    /// How many candles back an index of the loop means.
    pub fn turns_back(&self, index: &Val<'a>) -> Read<Expr> {
        match index {
            Val::Bar(less) => Ok(less.clone()),
            Val::Moment => Ok(num(0.0)),
            _ => Err("it reads one certain candle of all".to_owned()),
        }
    }

    /// A stretch of candles before this one: `line[i - 20:i]`.
    pub fn stretch(
        &self,
        line: &Expr,
        from: Option<Val<'a>>,
        to: Option<Val<'a>>,
    ) -> Read<Val<'a>> {
        let from = from.ok_or("it takes every candle since the first")?;
        let to = to.ok_or("it takes candles that have not come yet")?;
        let (from, to) = (self.turns_back(&from)?, self.turns_back(&to)?);
        let last = add(to.clone(), num(1.0));
        if plain(&last).is_none_or(|last| last < 0.0) {
            return Err("it takes candles that have not come yet".to_owned());
        }
        Ok(Val::Window(ago(line.clone(), last), sub(from, to)))
    }
}

/// Whether a name is the one that holds the position.
pub fn is_holder(holds: Option<&Holds<'_>>, target: &py::Expr) -> bool {
    matches!((holds, target), (Some(holds), py::Expr::Name(own)) if own.id.as_str() == holds.own)
}
