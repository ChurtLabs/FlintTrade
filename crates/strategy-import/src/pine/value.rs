//! Values while a script is read, and short ways to write expressions.

use super::lists::{ListOf, Object};
use flinttrade_strategy::file::{Clock, CompareOp, Expr, MathOp, Side};

/// A calendar unit whose start a script can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Day,
    Week,
    Month,
}

/// A moment, as scripts compare them.
#[derive(Debug, Clone, PartialEq)]
pub enum Moment {
    /// When the candle opened.
    Open,
    /// A fixed moment in IST: the date as `20260131`, the time as `930`.
    At(Box<Expr>, Box<Expr>),
}

/// What part of a script stands for.
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    /// A value the strategy file can hold.
    Expr(Expr),
    /// `strategy.long` or `strategy.short`.
    Side(Side),
    /// One side or the other.
    SideIf(Box<Expr>, Side, Side),
    /// The sides entries may take: whether it may buy, and sell.
    Sides(Box<Expr>, Box<Expr>),
    /// Several values at once.
    Tuple(Vec<Val>),
    /// An array of the script.
    List(ListOf),
    /// An object of one of the script's own types.
    Object(Object),
    Moment(Moment),
    /// The candle's time while a session is on, else missing. Holds whether
    /// it is on.
    Session(Expr),
    /// The hours of a session, from and to.
    Hours(Expr, Expr),
    /// A number a script only tests for being above zero; holds the answer.
    Flag(Expr),
    /// The start of the day, week or month; `true` for the candle before's.
    Start(Unit, bool),
    /// The day of the week as Pine counts it, from 1 for Sunday.
    Weekday,
    /// The chart's candle size.
    ChartCandle,
    /// The chart's instrument.
    ChartInstrument,
    /// The chart's instrument on Heikin Ashi candles.
    HeikinAshi,
    /// Something only drawing uses.
    Style,
}

impl Val {
    /// Puts another expression in the place of a name.
    pub fn replace_name(&mut self, old: &str, new: &Expr) {
        if let Self::Expr(expr) = self {
            let changed = rewrite(expr, &mut |part| {
                Ok(matches!(part, Expr::Name(name) if name == old).then(|| new.clone()))
            });
            if let Ok(changed) = changed {
                *expr = changed;
            }
        }
    }
}

impl From<Expr> for Val {
    fn from(expr: Expr) -> Self {
        Self::Expr(expr)
    }
}

pub const fn num(number: f64) -> Expr {
    Expr::Number(number)
}

pub fn name(name: &str) -> Expr {
    Expr::Name(name.to_owned())
}

/// A call; the usual functions of plain numbers are worked out at once.
pub fn call(name: &str, inputs: impl Into<Vec<Expr>>) -> Expr {
    let inputs = inputs.into();
    let answer = match (name, inputs.as_slice()) {
        ("floor", [Expr::Number(a)]) => Some(a.floor()),
        ("ceil", [Expr::Number(a)]) => Some(a.ceil()),
        ("max", [Expr::Number(a), Expr::Number(b)]) => Some(a.max(*b)),
        ("min", [Expr::Number(a), Expr::Number(b)]) => Some(a.min(*b)),
        ("power", [Expr::Number(a), Expr::Number(b)]) => Some(a.powf(*b)),
        _ => None,
    };
    if let Some(answer) = answer.filter(|answer| answer.is_finite()) {
        return num(answer);
    }
    Expr::Call {
        name: name.to_owned(),
        inputs,
    }
}

/// Arithmetic; two plain numbers are worked out at once.
pub fn math(op: MathOp, left: Expr, right: Expr) -> Expr {
    if let (Expr::Number(a), Expr::Number(b)) = (&left, &right) {
        let answer = match op {
            MathOp::Add => a + b,
            MathOp::Subtract => a - b,
            MathOp::Multiply => a * b,
            MathOp::Divide => a / b,
            MathOp::Remainder => f64::NAN,
        };
        if answer.is_finite() {
            // Written 0.3, not 0.30000000000000004, when that is all it is.
            let short: f64 = format!("{answer:.12}").parse().unwrap_or(answer);
            let close = (short - answer).abs() <= answer.abs() * 4.0 * f64::EPSILON;
            return negative(if close { short } else { answer });
        }
    }
    let is = |side: &Expr, number| *side == num(number);
    match op {
        MathOp::Add if is(&left, 0.0) => return right,
        MathOp::Multiply if is(&left, 1.0) => return right,
        MathOp::Add | MathOp::Subtract if is(&right, 0.0) => return left,
        MathOp::Multiply | MathOp::Divide if is(&right, 1.0) => return left,
        _ => {}
    }
    Expr::Math {
        op,
        left: Box::new(left),
        right: Box::new(right),
    }
}

/// A number that may be below zero, as the code view writes it.
pub fn negative(number: f64) -> Expr {
    if number < 0.0 {
        Expr::Minus(Box::new(num(-number)))
    } else {
        num(number)
    }
}

pub fn add(left: Expr, right: Expr) -> Expr {
    math(MathOp::Add, left, right)
}

pub fn sub(left: Expr, right: Expr) -> Expr {
    math(MathOp::Subtract, left, right)
}

pub fn mul(left: Expr, right: Expr) -> Expr {
    math(MathOp::Multiply, left, right)
}

pub fn div(left: Expr, right: Expr) -> Expr {
    math(MathOp::Divide, left, right)
}

pub fn compare(op: CompareOp, left: Expr, right: Expr) -> Expr {
    Expr::Compare {
        op,
        left: Box::new(left),
        right: Box::new(right),
    }
}

pub fn above(left: Expr, right: Expr) -> Expr {
    compare(CompareOp::Above, left, right)
}

pub fn below(left: Expr, right: Expr) -> Expr {
    compare(CompareOp::Below, left, right)
}

pub fn equal(left: Expr, right: Expr) -> Expr {
    compare(CompareOp::Equal, left, right)
}

pub fn past(of: Expr, back: Expr) -> Expr {
    Expr::Past {
        of: Box::new(of),
        back: Box::new(back),
    }
}

pub fn before(of: Expr) -> Expr {
    past(of, num(1.0))
}

pub fn not(expr: Expr) -> Expr {
    match expr {
        Expr::Not(inner) => *inner,
        Expr::Truth(truth) => Expr::Truth(!truth),
        expr => Expr::Not(Box::new(expr)),
    }
}

pub fn choose(when: Expr, then: Expr, otherwise: Expr) -> Expr {
    Expr::Choose {
        when: Box::new(when),
        then: Box::new(then),
        otherwise: Box::new(otherwise),
    }
}

/// One answer or the other, without a choice the file has no need of.
pub fn choose_truth(when: &Expr, then: Expr, otherwise: Expr) -> Expr {
    match (then, otherwise) {
        (then, otherwise) if then == otherwise => then,
        (Expr::Truth(true), Expr::Truth(false)) => when.clone(),
        (Expr::Truth(false), Expr::Truth(true)) => not(when.clone()),
        (Expr::Truth(true), otherwise) => either(when.clone(), otherwise),
        (Expr::Truth(false), otherwise) => both(not(when.clone()), otherwise),
        (then, Expr::Truth(true)) => either(not(when.clone()), then),
        (then, Expr::Truth(false)) => both(when.clone(), then),
        (then, otherwise) => choose(when.clone(), then, otherwise),
    }
}

/// Both, written as one list.
pub fn both(left: Expr, right: Expr) -> Expr {
    let mut parts = match left {
        Expr::All(parts) => parts,
        left => vec![left],
    };
    parts.push(right);
    Expr::All(parts)
}

/// Either, written as one list.
pub fn either(left: Expr, right: Expr) -> Expr {
    let mut parts = match left {
        Expr::Any(parts) => parts,
        left => vec![left],
    };
    parts.push(right);
    Expr::Any(parts)
}

pub fn clock(minutes: u16) -> Option<Expr> {
    Clock::from_minutes(minutes).map(Expr::Clock)
}

/// Calls `see` for the expression and everything inside it.
pub fn each(expr: &Expr, see: &mut dyn FnMut(&Expr)) {
    see(expr);
    match expr {
        Expr::Number(_)
        | Expr::Truth(_)
        | Expr::Text(_)
        | Expr::Clock(_)
        | Expr::Missing
        | Expr::Name(_) => {}
        Expr::Not(a) | Expr::Minus(a) => each(a, see),
        Expr::Past { of: a, back: b }
        | Expr::Math {
            left: a, right: b, ..
        }
        | Expr::Compare {
            left: a, right: b, ..
        } => {
            each(a, see);
            each(b, see);
        }
        Expr::All(parts) | Expr::Any(parts) | Expr::Call { inputs: parts, .. } => {
            for part in parts {
                each(part, see);
            }
        }
        Expr::Choose {
            when,
            then,
            otherwise,
        } => {
            each(when, see);
            each(then, see);
            each(otherwise, see);
        }
    }
}

/// How many parts an expression has.
pub fn size(expr: &Expr) -> usize {
    let mut count = 0;
    each(expr, &mut |_| count += 1);
    count
}

/// The expression with parts replaced: `change` gives the new part, or
/// nothing to look inside it.
pub fn rewrite(
    expr: &Expr,
    change: &mut dyn FnMut(&Expr) -> Result<Option<Expr>, String>,
) -> Result<Expr, String> {
    if let Some(changed) = change(expr)? {
        return Ok(changed);
    }
    let mut inside = |expr: &Expr| rewrite(expr, change);
    Ok(match expr {
        Expr::Number(_)
        | Expr::Truth(_)
        | Expr::Text(_)
        | Expr::Clock(_)
        | Expr::Missing
        | Expr::Name(_) => expr.clone(),
        Expr::Not(a) => Expr::Not(Box::new(inside(a)?)),
        Expr::Minus(a) => Expr::Minus(Box::new(inside(a)?)),
        Expr::Past { of, back } => past(inside(of)?, inside(back)?),
        Expr::Math { op, left, right } => Expr::Math {
            op: *op,
            left: Box::new(inside(left)?),
            right: Box::new(inside(right)?),
        },
        Expr::Compare { op, left, right } => compare(*op, inside(left)?, inside(right)?),
        Expr::All(parts) => Expr::All(parts.iter().map(inside).collect::<Result<_, _>>()?),
        Expr::Any(parts) => Expr::Any(parts.iter().map(inside).collect::<Result<_, _>>()?),
        Expr::Call { name, inputs } => Expr::Call {
            name: name.clone(),
            inputs: inputs.iter().map(inside).collect::<Result<_, _>>()?,
        },
        Expr::Choose {
            when,
            then,
            otherwise,
        } => choose(inside(when)?, inside(then)?, inside(otherwise)?),
    })
}
