//! What each expression of a script stands for.

use std::collections::HashMap;

use flinttrade_strategy::file::{CompareOp, Expr, MathOp};
use flinttrade_strategy::words::Kind;
use ruff_python_ast as py;
use ruff_python_ast::{CmpOp, Operator, UnaryOp};

use super::candles::side_word;
use super::value::{
    Fill, Read, STATUSES, Val, ago, all, any, crossed, crossing, either_of, is_flat, is_not_zero,
    is_same_day, kind, minus, not, now, pick, plain,
};
use super::{Phase, Reader};
use crate::pine::value::{
    above, add, below, call, clock, compare, div, equal, math, mul, name, num, sub,
};

/// The largest expression worth keeping.
const MOST_PARTS: usize = 1500;

/// Which price a field of the data is.
pub fn field(own: &str) -> Option<Expr> {
    let word = own.to_ascii_lowercase();
    matches!(word.as_str(), "open" | "high" | "low" | "close" | "volume").then(|| name(&word))
}

pub fn is_line(val: &Val<'_>) -> bool {
    matches!(val, Val::Line(_) | Val::Lines(_) | Val::Cross(..))
}

/// Kept as a line when any part of it was one.
fn like<'a>(is_line: bool, expr: Expr) -> Val<'a> {
    if is_line {
        Val::Line(expr)
    } else {
        Val::Expr(expr)
    }
}

/// The names of the columns of the prices.
pub const COLUMNS: &str = "prices.columns";

impl<'a> Reader<'a> {
    pub fn kind(&self, expr: &Expr) -> Kind {
        kind(expr, &self.kinds)
    }

    /// The number a value is on this candle.
    pub fn number(&self, val: &Val<'a>) -> Read<Expr> {
        let expr = match val {
            Val::Expr(expr) | Val::Line(expr) => expr.clone(),
            Val::Lines(lines) => lines.first().ok_or("it has no line")?.1.clone(),
            Val::Cross(a, b) => crossing(a, b),
            // A loop counts the first candle as 0.
            Val::Bar(less) if self.holds.is_some() => sub(name("candle_number"), less.clone()),
            Val::Bar(less) => sub(add(name("candle_number"), num(1.0)), less.clone()),
            Val::Tuple(parts) => match parts.first() {
                Some(first) if parts.iter().all(is_line) => return self.number(first),
                _ => return Err("it uses several values as one number".to_owned()),
            },
            Val::None => Expr::Missing,
            Val::Unknown(reason) => return Err(reason.clone()),
            Val::Data => name("close"),
            // `df.index.time`
            Val::Part(of, own) if **of == Val::Moment && own == "time" => name("time"),
            Val::TradeCount => pick(&not(is_flat()), num(1.0), num(0.0)),
            Val::Later(..) => return Err("it reads candles that have not come yet".to_owned()),
            _ => return Err("it is not a number here".to_owned()),
        };
        Ok(if self.kind(&expr) == Kind::Truth {
            pick(&expr, num(1.0), num(0.0))
        } else {
            expr
        })
    }

    /// Whether a value counts as yes.
    pub fn truth(&self, val: &Val<'a>) -> Read<Expr> {
        Ok(match val {
            Val::None => Expr::Truth(false),
            Val::Text(text) => Expr::Truth(!text.is_empty()),
            Val::Position | Val::Trades | Val::TradeCount => not(is_flat()),
            Val::Sent | Val::Bar(_) | Val::Data | Val::Me | Val::Filled(_) | Val::Trade => {
                Expr::Truth(true)
            }
            Val::Cross(a, b) => crossed(a, b, CompareOp::NotEqual, 0.0),
            Val::Tuple(parts) if !parts.iter().all(is_line) => Expr::Truth(!parts.is_empty()),
            _ => {
                let expr = match val {
                    Val::Expr(expr) | Val::Line(expr) => expr.clone(),
                    _ => self.number(val)?,
                };
                match self.kind(&expr) {
                    Kind::Truth => expr,
                    Kind::Unknown if expr == Expr::Missing => Expr::Truth(false),
                    _ => is_not_zero(expr),
                }
            }
        })
    }

    pub fn eval(&mut self, expr: &'a py::Expr) -> Read<Val<'a>> {
        self.work += 1;
        if self.work > 200_000 {
            return Err("the script does too much to be read".to_owned());
        }
        let val = self.eval_part(expr)?;
        if let Val::Expr(own) | Val::Line(own) = &val
            && crate::pine::value::size(own) > MOST_PARTS
        {
            return Err("it is too long to be written out as one value".to_owned());
        }
        Ok(val)
    }

    fn eval_part(&mut self, expr: &'a py::Expr) -> Read<Val<'a>> {
        Ok(match expr {
            py::Expr::NumberLiteral(number) => Val::Expr(match &number.value {
                #[allow(clippy::cast_precision_loss)] // checked to be small
                py::Number::Int(int) => num(int
                    .as_i64()
                    .filter(|int| int.abs() < 1 << 53)
                    .ok_or("the number is too large")?
                    as f64),
                py::Number::Float(float) => num(*float),
                py::Number::Complex { .. } => return Err("it uses complex numbers".to_owned()),
            }),
            py::Expr::BooleanLiteral(truth) => Val::Expr(Expr::Truth(truth.value)),
            py::Expr::NoneLiteral(_) => Val::None,
            py::Expr::StringLiteral(text) => Val::Text(text.value.to_str().to_owned()),
            py::Expr::FString(_) => Val::Unknown("it makes a text".to_owned()),
            py::Expr::Name(own) => self.look_up(own.id.as_str()),
            py::Expr::Attribute(attribute) => {
                let of = self.eval(&attribute.value)?;
                self.part(of, attribute.attr.as_str())?
            }
            py::Expr::Tuple(tuple) => self.tuple(&tuple.elts)?,
            py::Expr::List(list) => self.tuple(&list.elts)?,
            py::Expr::Dict(dict) => {
                let mut pairs = Vec::new();
                for item in &dict.items {
                    let key = item.key.as_ref().ok_or("it joins two dictionaries")?;
                    let Val::Text(key) = self.eval(key)? else {
                        return Err("it has a dictionary whose keys are not words".to_owned());
                    };
                    pairs.push((key, self.eval_kept(&item.value)));
                }
                Val::Dict(pairs)
            }
            py::Expr::UnaryOp(unary) => {
                let val = self.eval(&unary.operand)?;
                if let Val::Unknown(_) = val {
                    return Ok(val);
                }
                if let (Val::Endless(is_below), UnaryOp::USub) = (&val, unary.op) {
                    return Ok(Val::Endless(!is_below));
                }
                let line = is_line(&val);
                match unary.op {
                    UnaryOp::Not => Val::Expr(not(self.truth(&val)?)),
                    UnaryOp::Invert => like(line, not(self.truth(&val)?)),
                    UnaryOp::USub => like(line, minus(self.number(&val)?)),
                    UnaryOp::UAdd => like(line, self.number(&val)?),
                }
            }
            py::Expr::BinOp(binary) => {
                let left = self.eval(&binary.left)?;
                let right = self.eval(&binary.right)?;
                self.binary(binary.op, left, right)?
            }
            py::Expr::BoolOp(both) => self.both(both)?,
            py::Expr::Compare(chain) => self.compare_chain(chain)?,
            py::Expr::If(choice) => {
                let when = self.eval(&choice.test)?;
                let when = self.truth(&when)?;
                match when {
                    Expr::Truth(true) => self.eval(&choice.body)?,
                    Expr::Truth(false) => self.eval(&choice.orelse)?,
                    when => {
                        let then = self.eval(&choice.body)?;
                        let otherwise = self.eval(&choice.orelse)?;
                        self.join(&when, then, otherwise)
                    }
                }
            }
            py::Expr::Lambda(lambda) => Val::Lambda(
                lambda,
                self.state.frames.last().cloned().unwrap_or_default(),
            ),
            py::Expr::Subscript(own) => self.subscript(own)?,
            py::Expr::Call(own) => self.call_expr(own)?,
            py::Expr::Named(_) => {
                return Err("it gives a name a value inside a condition".to_owned());
            }
            _ => return Err("it is written in a way that isn't read yet".to_owned()),
        })
    }

    /// A value, or why there is none.
    pub fn eval_kept(&mut self, expr: &'a py::Expr) -> Val<'a> {
        self.eval(expr).unwrap_or_else(Val::Unknown)
    }

    fn tuple(&mut self, parts: &'a [py::Expr]) -> Read<Val<'a>> {
        if parts.iter().any(py::Expr::is_starred_expr) {
            return Err("it spreads a list".to_owned());
        }
        Ok(Val::Tuple(
            parts.iter().map(|part| self.eval_kept(part)).collect(),
        ))
    }

    fn look_up(&self, own: &str) -> Val<'a> {
        if self.in_loop.contains(own)
            && let Some(val) = self.state.me.get(own)
        {
            return val.clone();
        }
        if let Some(val) = self.state.frames.last().and_then(|frame| frame.get(own)) {
            return val.clone();
        }
        if let Some(val) = self.globals.get(own) {
            return val.clone();
        }
        Val::Path(format!("builtins.{own}"))
    }

    /// One of two values, by a question.
    pub fn join(&self, when: &Expr, then: Val<'a>, otherwise: Val<'a>) -> Val<'a> {
        if then == otherwise {
            return then;
        }
        let unlike = || Val::Unknown("it is one kind of thing or another".to_owned());
        match (&then, &otherwise) {
            (Val::Unknown(_), _) => then,
            (_, Val::Unknown(_)) => otherwise,
            (Val::Tuple(a), Val::Tuple(b)) if a.len() == b.len() => {
                let pairs = a.iter().zip(b);
                Val::Tuple(
                    pairs
                        .map(|(a, b)| self.join(when, a.clone(), b.clone()))
                        .collect(),
                )
            }
            // Whatever the answer, it holds the date of this candle now.
            (Val::Date, Val::LastDate) if is_same_day(when, false) => then,
            (Val::LastDate, Val::Date) if is_same_day(when, true) => otherwise,
            (Val::Sent, _) | (_, Val::Sent) => {
                Val::Unknown("whether an order was sent depends on the candle".to_owned())
            }
            _ => {
                let own = |val: &Val<'a>| match val {
                    Val::Expr(expr) | Val::Line(expr) => Ok(expr.clone()),
                    val => self.number(val),
                };
                match (own(&then), own(&otherwise)) {
                    (Ok(a), Ok(b)) if self.kind(&a).fits(self.kind(&b)) => {
                        like(is_line(&then) || is_line(&otherwise), pick(when, a, b))
                    }
                    _ => unlike(),
                }
            }
        }
    }

    fn both(&mut self, both: &'a py::ExprBoolOp) -> Read<Val<'a>> {
        let is_and = both.op == py::BoolOp::And;
        let mut parts = Vec::new();
        for (index, part) in both.values.iter().enumerate() {
            let val = self.eval(part)?;
            // `a or b` as a value, where a tells whether it is there.
            if index == 0 && !is_and && both.values.len() == 2 {
                match &val {
                    Val::None => return self.eval(&both.values[1]),
                    Val::Expr(expr)
                        if self.kind(expr) == Kind::Number
                            || self.kind(expr) == Kind::Unknown && plain(expr).is_none() =>
                    {
                        let otherwise = self.eval(&both.values[1])?;
                        if let Val::Endless(_) = otherwise {
                            return Ok(Val::OrEndless(expr.clone()));
                        }
                        let when = is_not_zero(expr.clone());
                        return Ok(self.join(&when, val, otherwise));
                    }
                    _ => {}
                }
            }
            let truth = self.truth(&val)?;
            let ends = truth == Expr::Truth(!is_and);
            parts.push(truth);
            if ends {
                break;
            }
        }
        Ok(Val::Expr(if is_and { all(parts) } else { any(parts) }))
    }

    /// `100 - 100 / (1 + up / down)` as `100 * up / (up + down)`: the same,
    /// also when nothing fell and pandas divides by zero.
    fn strength(&self, whole: &Expr, rest: &Expr) -> Option<Expr> {
        let halves = |expr: &Expr, own: MathOp| match expr {
            Expr::Math { op, left, right } if *op == own => {
                Some(((**left).clone(), (**right).clone()))
            }
            _ => None,
        };
        let (top, bottom) = halves(rest, MathOp::Divide)?;
        let (a, b) = halves(&bottom, MathOp::Add)?;
        let ratio = match (plain(&a), plain(&b)) {
            (Some(1.0), _) => b,
            (_, Some(1.0)) => a,
            _ => return None,
        };
        let ratio = match &ratio {
            Expr::Name(own) => {
                let known = self.file.calculations.iter().find(|one| one.name == *own);
                known.map_or(ratio.clone(), |one| one.value.clone())
            }
            _ => ratio,
        };
        let (up, down) = halves(&ratio, MathOp::Divide)?;
        (plain(whole).is_some() && top == *whole).then(|| div(mul(top, up.clone()), add(up, down)))
    }

    pub fn binary(&mut self, op: Operator, left: Val<'a>, right: Val<'a>) -> Read<Val<'a>> {
        for side in [&left, &right] {
            if let Val::Unknown(_) = side {
                return Ok(side.clone());
            }
        }
        match (&left, &right, op) {
            (Val::Text(_), _, _) | (_, Val::Text(_), _) => {
                return Ok(Val::Unknown("it makes a text".to_owned()));
            }
            (Val::Endless(_), Val::Expr(_), Operator::Add | Operator::Sub) => return Ok(left),
            (Val::Bar(a), Val::Bar(b), Operator::Sub) => {
                return Ok(Val::Expr(sub(b.clone(), a.clone())));
            }
            (Val::Bar(less), other, Operator::Add | Operator::Sub)
            | (other, Val::Bar(less), Operator::Add) => {
                let more = self.number(other)?;
                return Ok(Val::Bar(if op == Operator::Add {
                    sub(less.clone(), more)
                } else {
                    add(less.clone(), more)
                }));
            }
            // Both as they are on the later candle.
            (Val::Later(a, by), other, _) if !matches!(other, Val::Later(..)) => {
                let other = ago(self.number(other)?, num(f64::from(*by)));
                let answer = self.binary(op, Val::Line(a.clone()), Val::Line(other))?;
                return Ok(match answer {
                    Val::Line(expr) => Val::Later(expr, *by),
                    answer => answer,
                });
            }
            (other, Val::Later(b, by), _) if !matches!(other, Val::Later(..)) => {
                let other = ago(self.number(other)?, num(f64::from(*by)));
                let answer = self.binary(op, Val::Line(other), Val::Line(b.clone()))?;
                return Ok(match answer {
                    Val::Line(expr) => Val::Later(expr, *by),
                    answer => answer,
                });
            }
            (Val::Later(a, x), Val::Later(b, y), _) if x == y => {
                let answer = self.binary(op, Val::Line(a.clone()), Val::Line(b.clone()))?;
                return Ok(match answer {
                    Val::Line(expr) => Val::Later(expr, *x),
                    answer => answer,
                });
            }
            (Val::Tuple(a), Val::Tuple(b), Operator::Add) => {
                return Ok(Val::Tuple(a.iter().chain(b).cloned().collect()));
            }
            _ => {}
        }
        let line = is_line(&left) || is_line(&right);
        if matches!(op, Operator::BitAnd | Operator::BitOr) {
            let parts = [self.truth(&left)?, self.truth(&right)?];
            let joined = if op == Operator::BitAnd {
                all(parts)
            } else {
                any(parts)
            };
            return Ok(like(line, joined));
        }
        let (a, b) = (self.number(&left)?, self.number(&right)?);
        let answer = match op {
            Operator::Add => add(a, b),
            Operator::Sub => match self.strength(&a, &b) {
                Some(expr) => expr,
                None => sub(a, b),
            },
            Operator::Mult => mul(a, b),
            Operator::Div => div(a, b),
            Operator::Mod => math(MathOp::Remainder, a, b),
            Operator::FloorDiv => call("floor", [div(a, b)]),
            Operator::Pow => call("power", [a, b]),
            _ => return Err("it works on the bits of a number".to_owned()),
        };
        Ok(like(line, answer))
    }

    fn compare_chain(&mut self, chain: &'a py::ExprCompare) -> Read<Val<'a>> {
        let mut parts = Vec::new();
        let mut line = false;
        let mut left = self.eval(&chain.operands[0])?;
        for (op, right) in chain.ops.iter().zip(&chain.operands[1..]) {
            let right = self.eval(right)?;
            line |= is_line(&left) || is_line(&right);
            for side in [&left, &right] {
                if let Val::Unknown(_) = side {
                    return Ok(side.clone());
                }
            }
            parts.push(self.compare_two(*op, &left, &right)?);
            left = right;
        }
        Ok(like(line, all(parts)))
    }

    pub fn compare_two(&mut self, op: CmpOp, left: &Val<'a>, right: &Val<'a>) -> Read<Expr> {
        let op = match op {
            CmpOp::Is => CmpOp::Eq,
            CmpOp::IsNot => CmpOp::NotEq,
            op => op,
        };
        if let CmpOp::In | CmpOp::NotIn = op {
            // FlintTrade's own prices have these columns and no others.
            if let (Val::Path(path), Val::Text(column)) = (right, left)
                && path == COLUMNS
            {
                let has = field(column).is_some() || self.columns.contains_key(column.as_str());
                return Ok(Expr::Truth(has == (op == CmpOp::In)));
            }
            let Val::Tuple(parts) = right else {
                return Err("it looks for a value in something that isn't a plain list".to_owned());
            };
            let asks: Vec<Expr> = parts
                .iter()
                .map(|part| self.compare_two(CmpOp::Eq, left, part))
                .collect::<Read<_>>()?;
            let found = any(asks);
            return Ok(if op == CmpOp::In { found } else { not(found) });
        }
        let is_equal = op == CmpOp::Eq;
        // The date kept on the candle before.
        let days = match (left, right) {
            (Val::Date, Val::Date) => Some(Expr::Truth(true)),
            (Val::Date, Val::LastDate) | (Val::LastDate, Val::Date) => Some(not(name("new_day"))),
            (Val::None, Val::LastDate) | (Val::LastDate, Val::None) => {
                Some(equal(name("candle_number"), num(0.0)))
            }
            _ => None,
        };
        if let Some(same) = days {
            return match op {
                CmpOp::Eq => Ok(same),
                CmpOp::NotEq => Ok(not(same)),
                _ => Err("it asks which of two dates is later".to_owned()),
            };
        }
        if matches!(op, CmpOp::Eq | CmpOp::NotEq)
            && (self.is_held_word(left) || self.is_held_word(right))
        {
            let side = |val: &Val<'a>| match val {
                Val::None => Some(num(0.0)),
                Val::Text(text) => side_word(text).map(num),
                val => self.number(val).ok(),
            };
            let (Some(a), Some(b)) = (side(left), side(right)) else {
                return Err("it compares the position with a word that is no side".to_owned());
            };
            return Ok(if is_equal {
                equal(a, b)
            } else {
                not(equal(a, b))
            });
        }
        // Nothing reaches the number of candles there will be.
        if let (_, Val::Endless(is_below)) | (Val::Endless(is_below), _) = (left, right)
            && left != right
        {
            let is_less = matches!(right, Val::Endless(_)) != *is_below;
            return Ok(Expr::Truth(match op {
                CmpOp::Eq => false,
                CmpOp::NotEq => true,
                CmpOp::Lt | CmpOp::LtE => is_less,
                _ => !is_less,
            }));
        }
        if let (Val::None, other) | (other, Val::None) = (left, right) {
            let missing = match other {
                Val::None => Expr::Truth(true),
                Val::Expr(expr) if plain(expr).is_none() && self.may_miss(expr) => {
                    call("is_missing", [expr.clone()])
                }
                _ => Expr::Truth(false),
            };
            return match op {
                CmpOp::Eq => Ok(missing),
                CmpOp::NotEq => Ok(not(missing)),
                _ => Err("it compares nothing with a number".to_owned()),
            };
        }
        if let (Val::Text(a), Val::Text(b)) = (left, right) {
            return match op {
                CmpOp::Eq | CmpOp::NotEq => Ok(Expr::Truth((a == b) == is_equal)),
                _ => Err("it compares two texts".to_owned()),
            };
        }
        let op = match op {
            CmpOp::Eq => CompareOp::Equal,
            CmpOp::NotEq => CompareOp::NotEqual,
            CmpOp::Lt => CompareOp::Below,
            CmpOp::LtE => CompareOp::AtMost,
            CmpOp::Gt => CompareOp::Above,
            _ => CompareOp::AtLeast,
        };
        let turned = match op {
            CompareOp::Above => CompareOp::Below,
            CompareOp::Below => CompareOp::Above,
            CompareOp::AtLeast => CompareOp::AtMost,
            CompareOp::AtMost => CompareOp::AtLeast,
            same => same,
        };
        match (left, right) {
            // More candles so far is fewer candles ago.
            (Val::Bar(a), Val::Bar(b)) => {
                return Ok(match b {
                    Expr::Math {
                        op: MathOp::Subtract,
                        left,
                        right,
                    } if plain(a) == Some(0.0) => compare(op, (**left).clone(), (**right).clone()),
                    b => compare(op, b.clone(), a.clone()),
                });
            }
            (Val::TradeCount, other) | (other, Val::TradeCount) => {
                let op = if *left == Val::TradeCount { op } else { turned };
                let with = plain(&self.number(other)?)
                    .ok_or("it compares how many trades are open with a value that changes")?;
                let passes = |own: f64| crate::flow::position::passes(own, &(op, with));
                if self.learnt.adds && (2..10).any(|own| passes(f64::from(own)) != passes(1.0)) {
                    return Err(
                        "it asks how many trades are open; here they are one position".to_owned(),
                    );
                }
                return Ok(match (passes(0.0), passes(1.0)) {
                    (true, false) => is_flat(),
                    (false, true) => not(is_flat()),
                    (same, _) => Expr::Truth(same),
                });
            }
            (Val::Cross(a, b), other) | (other, Val::Cross(a, b)) => {
                let op = if matches!(left, Val::Cross(..)) {
                    op
                } else {
                    turned
                };
                if let Some(with) = plain(&self.number(other)?) {
                    return Ok(crossed(a, b, op, with));
                }
            }
            _ => {}
        }
        let own = |val: &Val<'a>| match val {
            Val::Expr(expr) | Val::Line(expr) if self.kind(expr) != Kind::Truth => Ok(expr.clone()),
            val => self.number(val),
        };
        // A yes or no compared with a plain yes or no.
        if let (Val::Expr(ask) | Val::Line(ask), Val::Expr(Expr::Truth(wanted))) = (left, right)
            && self.kind(ask) == Kind::Truth
            && matches!(op, CompareOp::Equal | CompareOp::NotEqual)
        {
            let is_same = (op == CompareOp::Equal) == *wanted;
            return Ok(if is_same {
                ask.clone()
            } else {
                not(ask.clone())
            });
        }
        let (a, b) = (own(left)?, own(right)?);
        if !self.kind(&a).fits(self.kind(&b)) {
            return Err("it compares two different kinds of value".to_owned());
        }
        if let (Some(a), Some(b)) = (plain(&a), plain(&b)) {
            return Ok(Expr::Truth(crate::flow::position::passes(a, &(op, b))));
        }
        // The position on the left, where the rest of the import looks for it.
        if b == name("position") {
            return Ok(compare(turned, b, a));
        }
        Ok(compare(op, a, b))
    }

    /// Whether a value may be missing: one the rules remember, or a price
    /// from before the first candle.
    fn may_miss(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Name(own) => self.file.remembered.iter().any(|known| known.name == *own),
            Expr::Number(_) | Expr::Truth(_) => false,
            _ => true,
        }
    }

    /// A part of something, by its name.
    pub fn part(&mut self, of: Val<'a>, own: &str) -> Read<Val<'a>> {
        let to_call = |of: Val<'a>| Val::Part(Box::new(of), own.to_owned());
        Ok(match of {
            Val::Me => return self.of_me(own),
            Val::Params => self
                .params
                .get(own)
                .cloned()
                .ok_or_else(|| format!("it has no parameter called {own}"))?,
            Val::Data => match own {
                _ if self.columns.contains_key(own) => self.columns[own].clone(),
                "ta" => Val::Path("prices.ta".to_owned()),
                "lines" | "l" | "df" | "data" => Val::Data,
                "datetime" | "index" => Val::Moment,
                "columns" => Val::Path(COLUMNS.to_owned()),
                "empty" => Expr::Truth(false).into(),
                "iloc" | "loc" | "at" | "iat" if self.holds.is_some() => Val::Data,
                "shape" => Val::Tuple(vec![
                    if self.holds.is_some() {
                        Val::Endless(false)
                    } else {
                        Val::Bar(num(0.0))
                    },
                    Val::Unknown("it counts its columns".to_owned()),
                ]),
                _ => match field(own) {
                    Some(price) => Val::Line(price),
                    None => to_call(Val::Data),
                },
            },
            Val::Row(back) => {
                if matches!(own, "name" | "Index") {
                    return self.pick_part(Val::Moment, &Val::Bar(back));
                }
                match self.part(Val::Data, own)? {
                    Val::Line(expr) => Val::Expr(ago(expr, back)),
                    Val::Part(..) if own == "get" => to_call(Val::Row(back)),
                    Val::Part(..) => {
                        Val::Unknown(format!("its prices have no {own} that is read here"))
                    }
                    found => found,
                }
            }
            Val::Trade => match own {
                "is_long" => above(name("position"), num(0.0)).into(),
                "is_short" => below(name("position"), num(0.0)).into(),
                "size" => name("position").into(),
                "entry_price" => name("entry_price").into(),
                "pl" => name("open_profit").into(),
                "pl_pct" => {
                    let gain = sub(div(name("close"), name("entry_price")), num(1.0));
                    mul(gain, call("sign", [name("position")])).into()
                }
                "sl" | "tp" => match self.level(own) {
                    Some(level) => name(&level).into(),
                    None => Val::Unknown("it asks for a trade's own price".to_owned()),
                },
                "close" => to_call(of),
                _ => Val::Unknown(format!("a trade's {own} isn't read here")),
            },
            Val::Filled(fill) => match own {
                "status" => Val::Text(match fill {
                    Fill::Entry | Fill::Exit(_) => "Completed".to_owned(),
                    Fill::Other(status) => status.to_owned(),
                }),
                _ if STATUSES.contains(&own) => Val::Text(own.to_owned()),
                "executed" | "isbuy" | "issell" | "alive" => to_call(of),
                _ => Val::Unknown(format!("an order's {own} isn't read here")),
            },
            Val::Part(ref inner, ref word)
                if word == "executed" && matches!(**inner, Val::Filled(_)) =>
            {
                match (&**inner, own) {
                    (Val::Filled(Fill::Entry), "price") => name("entry_price").into(),
                    (Val::Filled(Fill::Entry), "size") => {
                        let mut sides = self.reach.iter().filter_map(|pos| match pos {
                            super::orders::Pos::Held(side, _) => Some(*side),
                            super::orders::Pos::Flat => None,
                        });
                        // An order that turns the position round is larger.
                        let first = sides.next();
                        if sides.all(|side| Some(side) == first) {
                            name("position").into()
                        } else {
                            Val::Unknown(
                                "it uses the size of an order that may have closed a position too"
                                    .to_owned(),
                            )
                        }
                    }
                    _ => Val::Unknown(format!("the {own} of a filled order isn't read here")),
                }
            }
            Val::Lines(ref lines) => {
                if let Some((_, expr)) = lines.iter().find(|(line, _)| line == own) {
                    return Ok(Val::Line(expr.clone()));
                }
                match own {
                    "lines" | "l" | "loc" | "values" | "T" => of,
                    "iloc" => Val::Tuple(
                        lines
                            .iter()
                            .map(|(_, expr)| Val::Line(expr.clone()))
                            .collect(),
                    ),
                    _ => to_call(of),
                }
            }
            Val::Line(_) | Val::Cross(..) => match own {
                "s" | "values" | "iloc" | "loc" | "iat" | "array" | "lines" | "l" | "T" | "vbt"
                | "signals" => of,
                _ => to_call(of),
            },
            Val::Position => match own {
                "size" => name("position").into(),
                "price" => name("entry_price").into(),
                "is_long" => above(name("position"), num(0.0)).into(),
                "is_short" => below(name("position"), num(0.0)).into(),
                "pl" => name("open_profit").into(),
                "pl_pct" => {
                    let gain = mul(
                        num(100.0),
                        sub(div(name("close"), name("entry_price")), num(1.0)),
                    );
                    mul(gain, call("sign", [name("position")])).into()
                }
                _ => to_call(of),
            },
            Val::Moment | Val::Date => match own {
                "hour" | "minute" | "month" | "year" => name(own).into(),
                "day" => name("day_of_month").into(),
                "dayofweek" => sub(name("weekday"), num(1.0)).into(),
                "tz" | "tzinfo" | "name" => Val::None,
                "values" => of,
                _ => to_call(of),
            },
            Val::Path(path) => match format!("{path}.{own}").as_str() {
                "numpy.nan" | "numpy.NaN" | "math.nan" => Val::Expr(Expr::Missing),
                "math.inf" | "numpy.inf" | "numpy.Inf" => Val::Endless(false),
                whole if whole.starts_with("backtrader.Order.") && STATUSES.contains(&own) => {
                    Val::Text(own.to_owned())
                }
                "math.pi" | "numpy.pi" => num(std::f64::consts::PI).into(),
                whole => Val::Path(whole.to_owned()),
            },
            Val::Unknown(_) => of,
            of => to_call(of),
        })
    }

    fn subscript(&mut self, own: &'a py::ExprSubscript) -> Read<Val<'a>> {
        let of = self.eval(&own.value)?;
        if let Val::Unknown(_) = of {
            return Ok(of);
        }
        if let py::Expr::Slice(slice) = &*own.slice {
            return self.slice(&of, slice);
        }
        // `x.iloc[:, 0]`: one of its columns.
        if let (Val::Tuple(_) | Val::Lines(_), py::Expr::Tuple(place)) = (&of, &*own.slice)
            && let [py::Expr::Slice(all), column] = place.elts.as_slice()
            && all.lower.is_none()
            && all.upper.is_none()
        {
            let index = self.eval(column)?;
            return self.pick_part(of, &index);
        }
        let index = self.eval(&own.slice)?;
        self.pick_part(of, &index)
    }

    /// One part of something, by its place or its name.
    fn pick_part(&mut self, of: Val<'a>, index: &Val<'a>) -> Read<Val<'a>> {
        if self.holds.is_some()
            && let Some(found) = self.of_candle(&of, index)
        {
            return found;
        }
        if of == Val::Data {
            let is_words = |val: &Val<'a>| matches!(val, Val::Tuple(parts) if parts.iter().all(|part| matches!(part, Val::Text(_))));
            if is_words(index) {
                return Ok(of);
            }
            if is_line(index) {
                self.changed(
                    "it leaves some candles out of its test, and here every candle counts",
                );
                return Ok(of);
            }
        }
        if let Val::Text(key) = index {
            return match &of {
                Val::Data => match self.part(of, key)? {
                    Val::Part(..) => Err(format!("its prices have no {key:?} that is read here")),
                    found => Ok(found),
                },
                // pandas-ta's `MACDs_12_26_9` is its line called MACDs.
                Val::Lines(lines) => {
                    let first = key.split('_').next().unwrap_or(key);
                    lines
                        .iter()
                        .find(|(line, _)| line == key || line == first)
                        .map(|(_, expr)| Val::Line(expr.clone()))
                        .ok_or_else(|| format!("its {key} isn't read here yet"))
                }
                Val::Dict(pairs) => pairs
                    .iter()
                    .find(|(own, _)| own == key)
                    .map(|(_, val)| val.clone())
                    .ok_or_else(|| format!("it has nothing called {key}")),
                _ => Err(format!("{key:?} of it isn't read yet")),
            };
        }
        let at = self.number(index)?;
        let settings = &self.settings;
        match of {
            Val::Trades => Ok(Val::Trade),
            Val::Tuple(parts) => {
                let at = plain(&at).ok_or("it picks from a list by a number that changes")?;
                #[allow(clippy::cast_precision_loss)]
                let place = if at < 0.0 {
                    at + parts.len() as f64
                } else {
                    at
                };
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let found = parts.get(place.max(0.0) as usize);
                found
                    .cloned()
                    .ok_or_else(|| "it picks from beyond a list".to_owned())
            }
            Val::Moment | Val::Data => {
                let is_now = plain(&self.back(&at)) == Some(0.0);
                if is_now && of == Val::Moment {
                    Ok(Val::Moment)
                } else {
                    Err("it reads the time of an earlier candle".to_owned())
                }
            }
            Val::Line(_) | Val::Lines(_) | Val::Cross(..) => {
                let back = self.back(&at);
                if self.phase != Phase::Rules && !self.is_backtrader() {
                    return Err("it reads one candle of all, before the test starts".to_owned());
                }
                match now(&back, settings) {
                    Some(back) if back < 0.0 => {
                        return Err("it reads a candle that has not come yet".to_owned());
                    }
                    Some(_) => {}
                    None => return Err("how far it looks back changes".to_owned()),
                }
                Ok(match of {
                    Val::Cross(a, b) => {
                        if plain(&back) == Some(0.0) {
                            Val::Cross(a, b)
                        } else {
                            Val::Expr(ago(crossing(&a, &b), back))
                        }
                    }
                    Val::Line(expr) => Val::Expr(ago(expr, back)),
                    Val::Lines(mut lines) => Val::Expr(ago(lines.remove(0).1, back)),
                    _ => Val::None,
                })
            }
            _ => Err("it picks a part of something that isn't read yet".to_owned()),
        }
    }

    /// How many candles ago an index means.
    fn back(&self, at: &Expr) -> Expr {
        if self.is_backtrader() {
            minus(at.clone())
        } else {
            sub(minus(at.clone()), num(1.0))
        }
    }

    fn slice(&mut self, of: &Val<'a>, slice: &'a py::ExprSlice) -> Read<Val<'a>> {
        let Val::Line(expr) = of else {
            return Err("it takes a part of a list".to_owned());
        };
        if self.holds.is_some() {
            let mut end =
                |own: &'a Option<Box<py::Expr>>| own.as_ref().map(|own| self.eval(own)).transpose();
            let (from, to) = (end(&slice.lower)?, end(&slice.upper)?);
            return self.stretch(expr, from, to);
        }
        if self.phase != Phase::Rules || self.is_backtrader() {
            return Err("it takes a stretch of candles in a way that isn't read yet".to_owned());
        }
        let mut end = |own: &'a Option<Box<py::Expr>>| -> Read<Option<Expr>> {
            own.as_ref()
                .map(|own| {
                    let val = self.eval(own)?;
                    self.number(&val).map(minus)
                })
                .transpose()
        };
        let (from, to) = (end(&slice.lower)?, end(&slice.upper)?);
        let from = from.ok_or("it takes every candle since the first")?;
        if slice.step.is_some() {
            return Err("it takes every so many candles".to_owned());
        }
        Ok(match to {
            None => Val::Window(expr.clone(), from),
            Some(to) => Val::Window(ago(expr.clone(), to.clone()), sub(from, to)),
        })
    }

    /// The arguments of a call, without those that only draw.
    #[allow(clippy::type_complexity)]
    pub fn arguments(
        &mut self,
        given: &'a py::Arguments,
    ) -> Read<(Vec<Val<'a>>, Vec<(String, Val<'a>)>)> {
        if given.args.iter().any(py::Expr::is_starred_expr) {
            return Err("it spreads a list over a call".to_owned());
        }
        let args = given.args.iter().map(|arg| self.eval_kept(arg)).collect();
        let mut named = Vec::new();
        for keyword in &given.keywords {
            let own = keyword
                .arg
                .as_ref()
                .ok_or("it spreads a list over a call")?;
            const DRAWS: &[&str] = &["plot", "plotname", "subplot", "overlay", "color", "scatter"];
            if DRAWS.contains(&own.as_str()) {
                continue;
            }
            named.push((own.as_str().to_owned(), self.eval_kept(&keyword.value)));
        }
        Ok((args, named))
    }

    fn call_expr(&mut self, own: &'a py::ExprCall) -> Read<Val<'a>> {
        let callee = self.eval(&own.func)?;
        if let Val::Path(path) = &callee
            && matches!(
                path.as_str(),
                "builtins.print" | "builtins.str" | "builtins.repr"
            )
        {
            // What it prints may be what runs the test.
            if self.is_by_columns() && self.phase == Phase::Module {
                for arg in own.arguments.args.iter().filter(|arg| arg.is_call_expr()) {
                    self.eval_kept(arg);
                }
            }
            return Ok(Val::Unknown("it makes a text".to_owned()));
        }
        let (args, named) = self.arguments(&own.arguments)?;
        self.call(callee, args, named)
    }

    /// Calls something.
    pub fn call(
        &mut self,
        callee: Val<'a>,
        args: Vec<Val<'a>>,
        named: Vec<(String, Val<'a>)>,
    ) -> Read<Val<'a>> {
        match callee {
            Val::Function(function, is_method) => {
                self.run_function(function, is_method, args, named)
            }
            Val::Lambda(lambda, frame) => {
                let mut frame = frame;
                if let Some(parameters) = &lambda.parameters {
                    self.bind(parameters, args, named, &mut frame)?;
                }
                self.deeper(|reader| {
                    reader.state.frames.push(frame);
                    let answer = reader.eval(&lambda.body);
                    reader.state.frames.pop();
                    answer
                })
            }
            Val::Path(path) => match path.strip_prefix("class:") {
                Some(own) => self.own_indicator(own, args, named),
                None => self.library(&path, args, named),
            },
            Val::Part(of, own) => self.method(*of, &own, args, named),
            Val::Line(_) | Val::Lines(_) if self.is_backtrader() => {
                // `line(-1)`: the line one candle before.
                let back = match args.first() {
                    None => num(0.0),
                    Some(at) => minus(self.number(at)?),
                };
                Ok(Val::Line(ago(self.number(&callee)?, back)))
            }
            Val::Data => Ok(Val::Data),
            Val::Unknown(_) => Ok(callee),
            _ => Err("it calls something that isn't read yet".to_owned()),
        }
    }

    /// Runs something that may call itself, but not for ever.
    pub fn deeper<T>(&mut self, work: impl FnOnce(&mut Self) -> Read<T>) -> Read<T> {
        if self.depth > 24 {
            return Err("its functions call each other too deeply".to_owned());
        }
        self.depth += 1;
        let done = work(self);
        self.depth -= 1;
        done
    }

    pub fn bind(
        &mut self,
        parameters: &'a py::Parameters,
        args: Vec<Val<'a>>,
        mut named: Vec<(String, Val<'a>)>,
        frame: &mut HashMap<String, Val<'a>>,
    ) -> Read<()> {
        let places = parameters.posonlyargs.iter().chain(&parameters.args);
        let mut given = args.into_iter();
        for parameter in places.chain(&parameters.kwonlyargs) {
            let own = parameter.name().as_str();
            let by_name = named.iter().position(|(name, _)| name == own);
            let val = match by_name {
                Some(at) => named.remove(at).1,
                None => match (given.next(), &parameter.default) {
                    (Some(val), _) => val,
                    (None, Some(default)) => self.eval_kept(default),
                    (None, None) => return Err(format!("it gives {own} no value")),
                },
            };
            frame.insert(own.to_owned(), val);
        }
        for (rest, val) in [
            (&parameters.vararg, Val::Tuple(given.collect())),
            (&parameters.kwarg, Val::Dict(named)),
        ] {
            if let Some(rest) = rest {
                frame.insert(rest.name.as_str().to_owned(), val);
            }
        }
        Ok(())
    }

    /// A time given as hour and minute.
    pub fn time_of_day(&self, args: &[Val<'a>]) -> Read<Val<'a>> {
        let part = |index: usize| match args.get(index) {
            None => Some(0.0),
            Some(Val::Expr(expr)) => plain(expr),
            _ => None,
        };
        let (hour, minute) = part(0)
            .zip(part(1))
            .ok_or("the time is not plain numbers")?;
        if part(2) != Some(0.0) {
            return Err("the time has seconds; a candle opens on the minute".to_owned());
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // checked
        let minutes = ((0.0..24.0).contains(&hour) && (0.0..60.0).contains(&minute))
            .then_some((hour * 60.0 + minute) as u16);
        minutes
            .and_then(clock)
            .map(Val::Expr)
            .ok_or_else(|| "the time can't be read".to_owned())
    }

    /// The larger or smaller of several values, as Python's `max` finds it.
    pub fn extreme(&mut self, word: &str, args: Vec<Val<'a>>) -> Read<Val<'a>> {
        let parts = match args.as_slice() {
            [Val::Window(of, period)] => {
                let word = if word == "max" { "highest" } else { "lowest" };
                return Ok(call(word, [of.clone(), period.clone()]).into());
            }
            [Val::Tuple(parts)] => parts.clone(),
            _ => args,
        };
        // The end that never wins says nothing.
        let is_least = word == "max";
        let parts: Vec<Val<'a>> = parts
            .into_iter()
            .filter(|part| *part != Val::Endless(is_least))
            .collect();
        if let [Val::OrEndless(first), second] | [second, Val::OrEndless(first)] = parts.as_slice()
        {
            return Ok(either_of(word, first.clone(), self.number(second)?).into());
        }
        let line = parts.iter().any(is_line);
        let mut parts = parts.iter();
        let first = parts.next().ok_or("it has nothing to compare")?;
        let mut answer = self.number(first)?;
        for part in parts {
            answer = call(word, [answer, self.number(part)?]);
        }
        Ok(like(line, answer))
    }

    pub fn is_same(&self, val: &Val<'a>, word: &str) -> bool {
        self.number(val).is_ok_and(|expr| expr == name(word))
    }

    pub fn at_open(&mut self) -> Val<'a> {
        self.changed_only("a candle's time here is when it opened");
        name("time").into()
    }
}
