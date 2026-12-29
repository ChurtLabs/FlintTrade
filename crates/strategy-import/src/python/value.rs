//! What a part of a Python script stands for while it is read.

use std::collections::HashMap;

use flinttrade_strategy::file::{CompareOp, Expr, MathOp, Side};
use flinttrade_strategy::words::{ACCOUNT_WORDS, CANDLE_WORDS, Kind, find_call};
use ruff_python_ast::{ExprLambda, StmtFunctionDef};

use crate::pine::value::{call, choose, compare, each, equal, name, negative, num, past};

pub type Read<T> = Result<T, String>;

/// What the library tells about an order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fill {
    /// It has opened the position.
    Entry,
    /// It has closed the position, by an order of this side.
    Exit(Side),
    /// Anything else, by the library's own word.
    Other(&'static str),
}

/// Every word Backtrader has for how an order stands.
pub const STATUSES: &[&str] = &[
    "Created",
    "Submitted",
    "Accepted",
    "Partial",
    "Completed",
    "Canceled",
    "Cancelled",
    "Expired",
    "Margin",
    "Rejected",
];

#[derive(Debug, Clone, PartialEq)]
pub enum Val<'a> {
    None,
    /// A number, a yes or no, or a time of day.
    Expr(Expr),
    Text(String),
    Tuple(Vec<Val<'a>>),
    Dict(Vec<(String, Val<'a>)>),
    /// A value on every candle, as it is on this one.
    Line(Expr),
    /// An indicator with several lines, the first standing for all.
    Lines(Vec<(String, Expr)>),
    /// Backtrader's `CrossOver`: 1, -1 or 0.
    Cross(Expr, Expr),
    /// The last so many values.
    Window(Expr, Expr),
    /// pandas' `rolling`.
    Rolling(Expr, Expr),
    /// pandas' `ewm`, by its span.
    Ewm(Expr, Expr),
    /// All prices.
    Data,
    /// The prices of the candle so many back, in a loop over the candles.
    Row(Expr),
    /// All candles one by one, from the first a loop looks at: what each is.
    Each(Box<Val<'a>>, Expr),
    /// The times of the candles, or the time of this one.
    Moment,
    Date,
    /// The date the rules kept on the candle before.
    LastDate,
    Position,
    Broker,
    /// `self`.
    Me,
    Params,
    Super,
    /// The number of candles so far, less so many.
    Bar(Expr),
    /// An order the rules have just sent.
    Sent,
    /// An order the library tells the strategy about.
    Filled(Fill),
    /// backtesting.py's open trades, one of them, and how many there are.
    Trades,
    Trade,
    TradeCount,
    /// Without end, below zero when true.
    Endless(bool),
    /// A value, or without end where there is none.
    OrEndless(Expr),
    /// A value of so many candles later, as it is written on this one.
    Later(Expr, u32),
    /// A word of a library, by its whole path.
    Path(String),
    Function(&'a StmtFunctionDef, bool),
    Lambda(&'a ExprLambda, HashMap<String, Val<'a>>),
    /// A part of something, to be called.
    Part(Box<Val<'a>>, String),
    /// Nothing this import can use, and why.
    Unknown(String),
}

impl From<Expr> for Val<'_> {
    fn from(expr: Expr) -> Self {
        Self::Expr(expr)
    }
}

pub type Kinds = HashMap<String, Kind>;

/// What kind of value an expression gives.
pub fn kind(expr: &Expr, kinds: &Kinds) -> Kind {
    match expr {
        Expr::Number(_) | Expr::Minus(_) | Expr::Math { .. } => Kind::Number,
        Expr::Truth(_) | Expr::Not(_) | Expr::Compare { .. } | Expr::All(_) | Expr::Any(_) => {
            Kind::Truth
        }
        Expr::Text(_) => Kind::Text,
        Expr::Clock(_) => Kind::Clock,
        Expr::Missing => Kind::Unknown,
        Expr::Past { of, .. } => kind(of, kinds),
        Expr::Choose {
            then, otherwise, ..
        } => match kind(then, kinds) {
            Kind::Unknown => kind(otherwise, kinds),
            known => known,
        },
        Expr::Name(own) => kinds.get(own).copied().unwrap_or_else(|| {
            let mut words = CANDLE_WORDS.iter().chain(ACCOUNT_WORDS);
            words
                .find(|word| word.name == own)
                .map_or(Kind::Unknown, |word| word.kind)
        }),
        Expr::Call { name, inputs } => match find_call(name).map(|word| word.gives) {
            Some(Kind::Unknown) | None => inputs
                .first()
                .map_or(Kind::Unknown, |input| kind(input, kinds)),
            Some(known) => known,
        },
    }
}

/// Whether an expression reads `own`.
pub fn reads(expr: &Expr, own: &str) -> bool {
    let mut found = false;
    each(expr, &mut |part| {
        found |= matches!(part, Expr::Name(name) if name == own);
    });
    found
}

/// Every one of them, without those that are always yes.
pub fn all(parts: impl IntoIterator<Item = Expr>) -> Expr {
    let mut kept = Vec::new();
    for part in parts {
        match part {
            Expr::Truth(true) => {}
            Expr::Truth(false) => return Expr::Truth(false),
            Expr::All(inner) => kept.extend(inner),
            part if kept.contains(&part) => {}
            part => kept.push(part),
        }
    }
    match kept.len() {
        0 => Expr::Truth(true),
        1 => kept.remove(0),
        _ => Expr::All(kept),
    }
}

/// Any one of them, without those that are always no.
pub fn any(parts: impl IntoIterator<Item = Expr>) -> Expr {
    let mut kept = Vec::new();
    for part in parts {
        match part {
            Expr::Truth(false) => {}
            Expr::Truth(true) => return Expr::Truth(true),
            Expr::Any(inner) => kept.extend(inner),
            part if kept.contains(&part) => {}
            part => kept.push(part),
        }
    }
    match kept.len() {
        0 => Expr::Truth(false),
        1 => kept.remove(0),
        _ => Expr::Any(kept),
    }
}

/// The opposite answer. A position question is turned round; anything else may
/// be missing, and `not (a > b)` is then yes, as in Python.
pub fn not(expr: Expr) -> Expr {
    match expr {
        Expr::Truth(truth) => Expr::Truth(!truth),
        Expr::Not(inner) => *inner,
        Expr::Compare { op, left, right } if *left == name("position") => {
            let op = match op {
                CompareOp::Above => CompareOp::AtMost,
                CompareOp::AtLeast => CompareOp::Below,
                CompareOp::Below => CompareOp::AtLeast,
                CompareOp::AtMost => CompareOp::Above,
                CompareOp::Equal => CompareOp::NotEqual,
                CompareOp::NotEqual => CompareOp::Equal,
            };
            Expr::Compare { op, left, right }
        }
        expr => Expr::Not(Box::new(expr)),
    }
}

/// One of two values; the same one when they are equal.
pub fn pick(when: &Expr, then: Expr, otherwise: Expr) -> Expr {
    match when {
        Expr::Truth(true) => then,
        Expr::Truth(false) => otherwise,
        _ if then == otherwise => then,
        _ if then == Expr::Truth(true) && otherwise == Expr::Truth(false) => when.clone(),
        _ if then == Expr::Truth(false) && otherwise == Expr::Truth(true) => not(when.clone()),
        _ => choose(when.clone(), then, otherwise),
    }
}

/// The number with its sign turned.
pub fn minus(expr: Expr) -> Expr {
    match expr {
        Expr::Minus(inner) => *inner,
        Expr::Number(number) => negative(-number),
        expr => Expr::Minus(Box::new(expr)),
    }
}

/// The plain number an expression is.
pub fn plain(expr: &Expr) -> Option<f64> {
    match expr {
        Expr::Number(number) => Some(*number),
        Expr::Minus(inner) => plain(inner).map(|number| -number),
        _ => None,
    }
}

/// The value so many candles before.
pub fn ago(of: Expr, back: Expr) -> Expr {
    if plain(&back) == Some(0.0) || plain(&of).is_some() {
        return of;
    }
    match of {
        Expr::Past { of, back: more } if plain(&more).is_some() && plain(&back).is_some() => past(
            *of,
            num(plain(&more).unwrap_or(0.0) + plain(&back).unwrap_or(0.0)),
        ),
        of => past(of, back),
    }
}

/// `CrossOver` as a number.
pub fn crossing(a: &Expr, b: &Expr) -> Expr {
    let pair = || [a.clone(), b.clone()];
    choose(
        call("crosses_above", pair()),
        num(1.0),
        choose(call("crosses_below", pair()), num(-1.0), num(0.0)),
    )
}

/// `CrossOver` compared with a plain number.
pub fn crossed(a: &Expr, b: &Expr, op: CompareOp, with: f64) -> Expr {
    let pair = || [a.clone(), b.clone()];
    let passes = |own: f64| super::super::flow::position::passes(own, &(op, with));
    match (passes(1.0), passes(0.0), passes(-1.0)) {
        (true, true, true) => Expr::Truth(true),
        (false, false, false) => Expr::Truth(false),
        (true, false, false) => call("crosses_above", pair()),
        (false, false, true) => call("crosses_below", pair()),
        (true, false, true) => call("crosses", pair()),
        (false, true, true) => not(call("crosses_above", pair())),
        (true, true, false) => not(call("crosses_below", pair())),
        (false, true, false) => not(call("crosses", pair())),
    }
}

/// The population's standard deviation, as the strategy file has it.
pub fn deviation(of: &Expr, period: &Expr) -> Expr {
    let band = |word: &str| call(word, [of.clone(), period.clone(), num(1.0)]);
    crate::pine::value::sub(band("bollinger_upper"), band("bollinger_middle"))
}

/// The number an expression has with the settings as they are.
pub fn now(expr: &Expr, settings: &HashMap<String, f64>) -> Option<f64> {
    let of = |expr: &Expr| now(expr, settings);
    let answer = match expr {
        Expr::Number(number) => *number,
        Expr::Minus(inner) => -of(inner)?,
        Expr::Name(own) => *settings.get(own)?,
        Expr::Math { op, left, right } => {
            let (a, b) = (of(left)?, of(right)?);
            match op {
                MathOp::Add => a + b,
                MathOp::Subtract => a - b,
                MathOp::Multiply => a * b,
                MathOp::Divide => a / b,
                MathOp::Remainder => a.rem_euclid(b),
            }
        }
        Expr::Call { name, inputs } => match (name.as_str(), inputs.as_slice()) {
            ("floor", [a]) => of(a)?.floor(),
            ("ceil", [a]) => of(a)?.ceil(),
            ("round", [a]) => of(a)?.round(),
            ("sqrt", [a]) => of(a)?.sqrt(),
            ("abs", [a]) => of(a)?.abs(),
            ("max", [a, b]) => of(a)?.max(of(b)?),
            ("min", [a, b]) => of(a)?.min(of(b)?),
            _ => return None,
        },
        _ => return None,
    };
    answer.is_finite().then_some(answer)
}

/// Whether a number is not zero.
pub fn is_not_zero(expr: Expr) -> Expr {
    match plain(&expr) {
        Some(number) => Expr::Truth(number != 0.0),
        None => compare(CompareOp::NotEqual, expr, num(0.0)),
    }
}

pub fn is_flat() -> Expr {
    equal(name("position"), num(0.0))
}

/// Whether this answer means that no new day has begun.
pub fn is_same_day(when: &Expr, yes: bool) -> bool {
    match when {
        Expr::Name(own) => own == "new_day" && !yes,
        Expr::Not(inner) => is_same_day(inner, !yes),
        Expr::All(parts) if yes => parts.iter().any(|part| is_same_day(part, true)),
        Expr::Any(parts) if !yes => parts.iter().any(|part| is_same_day(part, false)),
        _ => false,
    }
}

/// The larger (`max`) or smaller of two values, or the one there is.
pub fn either_of(word: &str, a: Expr, b: Expr) -> Expr {
    call(
        "or_else",
        [call(word, [a.clone(), b.clone()]), call("or_else", [a, b])],
    )
}
