//! Every built-in word a strategy may use, for the runner and both editors.

/// The kind of a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A number.
    Number,
    /// Yes or no.
    Truth,
    /// A word.
    Text,
    /// A time of day.
    Clock,
    /// Not known yet: a missing value fits anywhere.
    Unknown,
}

impl Kind {
    /// Its plain name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Number => "a number",
            Self::Truth => "yes or no",
            Self::Text => "a word",
            Self::Clock => "a time",
            Self::Unknown => "a value",
        }
    }

    /// Whether a value of this kind fits where `wanted` is needed.
    #[must_use]
    pub fn fits(self, wanted: Self) -> bool {
        self == wanted || self == Self::Unknown || wanted == Self::Unknown
    }
}

/// A word that stands for a value, such as `close`.
#[derive(Debug, Clone, Copy)]
pub struct ValueWord {
    /// The word.
    pub name: &'static str,
    /// What it holds.
    pub kind: Kind,
    /// What it means.
    pub help: &'static str,
}

/// One input of a [`CallWord`].
#[derive(Debug, Clone, Copy)]
pub struct Input {
    /// Its name.
    pub name: &'static str,
    /// What it takes.
    pub takes: Takes,
    /// Its value when left out; needed when there is none.
    pub default: Option<f64>,
}

/// What an [`Input`] takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takes {
    /// Any number.
    Number,
    /// Yes or no.
    Truth,
    /// Any value.
    Any,
    /// A whole number of candles that stays the same: a number or settings.
    Period,
    /// A number that stays the same: a number or settings.
    Fixed,
    /// The name of a list.
    List,
    /// The name of an entry that trades an option, in quotes.
    Entry,
}

/// A built-in calculation, such as `ema(close, 9)`.
#[derive(Debug, Clone, Copy)]
pub struct CallWord {
    /// The word.
    pub name: &'static str,
    /// Its inputs, in order.
    pub inputs: &'static [Input],
    /// What it gives.
    pub gives: Kind,
    /// What it means.
    pub help: &'static str,
}

const fn value(name: &'static str, kind: Kind, help: &'static str) -> ValueWord {
    ValueWord { name, kind, help }
}

/// Words read from the candle, in the runner's column order.
pub const CANDLE_WORDS: &[ValueWord] = &[
    value("open", Kind::Number, "the candle's first price"),
    value("high", Kind::Number, "the candle's highest price"),
    value("low", Kind::Number, "the candle's lowest price"),
    value("close", Kind::Number, "the candle's last price"),
    value("volume", Kind::Number, "the quantity traded in the candle"),
    value("time", Kind::Clock, "the time the candle opened"),
    value("close_time", Kind::Clock, "the time the candle closed"),
    value("hour", Kind::Number, "the hour the candle opened, 0 to 23"),
    value(
        "minute",
        Kind::Number,
        "the minute the candle opened, 0 to 59",
    ),
    value("day_of_month", Kind::Number, "1 to 31"),
    value("month", Kind::Number, "1 to 12"),
    value("year", Kind::Number, "the year"),
    value("weekday", Kind::Number, "1 for Monday to 7 for Sunday"),
    value(
        "new_day",
        Kind::Truth,
        "whether this is the day's first candle",
    ),
    value(
        "candle_number",
        Kind::Number,
        "how many candles came before this one",
    ),
    value(
        "opened_at",
        Kind::Number,
        "minutes from the start of 1970 in UTC to the candle's opening",
    ),
];

/// Words read from the account, in the runner's column order.
pub const ACCOUNT_WORDS: &[ValueWord] = &[
    value(
        "position",
        Kind::Number,
        "units held: above zero when bought, below when sold short",
    ),
    value(
        "entry_price",
        Kind::Number,
        "the position's average price; missing without one",
    ),
    value(
        "open_profit",
        Kind::Number,
        "the position's profit at this close, before charges",
    ),
    value(
        "candles_in_trade",
        Kind::Number,
        "candles since the one the position opened in; missing without one",
    ),
    value(
        "equity",
        Kind::Number,
        "the strategy's money with the position valued at this close; missing when it was given none",
    ),
    value(
        "closed_trades",
        Kind::Number,
        "how many times an entry, or a part of one, was closed since the strategy started",
    ),
    value(
        "won_trades",
        Kind::Number,
        "how many of the closed trades made money, before charges",
    ),
    value(
        "lost_trades",
        Kind::Number,
        "how many of the closed trades lost money, before charges",
    ),
    value(
        "closed_profit",
        Kind::Number,
        "what all closed trades made together, before charges",
    ),
    value(
        "last_profit",
        Kind::Number,
        "what the last closed trade made, before charges; missing without one",
    ),
    value(
        "candles_since_exit",
        Kind::Number,
        "candles since the one the last trade closed in; missing without one",
    ),
    value(
        "open_trades",
        Kind::Number,
        "how many entries are open at once",
    ),
];

const fn number(name: &'static str) -> Input {
    Input {
        name,
        takes: Takes::Number,
        default: None,
    }
}

const fn any(name: &'static str) -> Input {
    Input {
        name,
        takes: Takes::Any,
        default: None,
    }
}

const fn truth(name: &'static str) -> Input {
    Input {
        name,
        takes: Takes::Truth,
        default: None,
    }
}

const fn period(name: &'static str) -> Input {
    Input {
        name,
        takes: Takes::Period,
        default: None,
    }
}

const fn period_or(name: &'static str, default: f64) -> Input {
    Input {
        name,
        takes: Takes::Period,
        default: Some(default),
    }
}

const fn fixed(name: &'static str) -> Input {
    Input {
        name,
        takes: Takes::Fixed,
        default: None,
    }
}

const fn fixed_or(name: &'static str, default: f64) -> Input {
    Input {
        name,
        takes: Takes::Fixed,
        default: Some(default),
    }
}

const fn call(
    name: &'static str,
    inputs: &'static [Input],
    gives: Kind,
    help: &'static str,
) -> CallWord {
    CallWord {
        name,
        inputs,
        gives,
        help,
    }
}

const fn list() -> Input {
    Input {
        name: "list",
        takes: Takes::List,
        default: None,
    }
}

const LIST: &[Input] = &[list()];
const LEG: &[Input] = &[Input {
    name: "entry",
    takes: Takes::Entry,
    default: None,
}];
const SOURCE_PERIOD: &[Input] = &[number("source"), period("period")];
const PERIOD: &[Input] = &[period("period")];
const TWO: &[Input] = &[number("a"), number("b")];
const ONE: &[Input] = &[number("a")];
const MACD: &[Input] = &[
    number("source"),
    period_or("fast", 12.0),
    period_or("slow", 26.0),
    period_or("signal", 9.0),
];
const BOLLINGER: &[Input] = &[
    number("source"),
    period_or("period", 20.0),
    fixed_or("deviations", 2.0),
];
const SUPERTREND: &[Input] = &[
    period_or("period", 10.0),
    fixed_or("multiplier", 3.0),
    // 1 to start pointing down whatever the close, as TradingView's does.
    fixed_or("starts_down", 0.0),
];
const STOCHASTIC: &[Input] = &[period_or("period", 14.0), period_or("smooth", 3.0)];
const PERCENTILE: &[Input] = &[number("source"), period("period"), fixed("percent")];
const ALMA: &[Input] = &[
    number("source"),
    period("period"),
    fixed_or("offset", 0.85),
    fixed_or("sigma", 6.0),
];
const SWING: &[Input] = &[period("left"), period("right")];
const SAR: &[Input] = &[
    fixed_or("step", 0.02),
    fixed_or("max", 0.2),
    // What it starts with, worked out as TradingView does. 0 for its step,
    // and Wilder's way.
    fixed_or("start", 0.0),
];

use Kind::{Number as N, Truth as T, Unknown as U};

/// Every built-in calculation.
pub const CALL_WORDS: &[CallWord] = &[
    // Over several candles.
    call("sma", SOURCE_PERIOD, N, "simple moving average"),
    call("ema", SOURCE_PERIOD, N, "exponential moving average"),
    call("rma", SOURCE_PERIOD, N, "Wilder's moving average"),
    call("wma", SOURCE_PERIOD, N, "weighted moving average"),
    call("rsi", SOURCE_PERIOD, N, "relative strength index"),
    call("highest", SOURCE_PERIOD, N, "the highest value"),
    call("lowest", SOURCE_PERIOD, N, "the lowest value"),
    call("total", SOURCE_PERIOD, N, "the values added up"),
    call(
        "candles_since_highest",
        SOURCE_PERIOD,
        N,
        "candles since the highest value",
    ),
    call(
        "candles_since_lowest",
        SOURCE_PERIOD,
        N,
        "candles since the lowest value",
    ),
    call(
        "total_today",
        &[number("source")],
        N,
        "the values added up since the day began",
    ),
    call(
        "total_so_far",
        &[number("source")],
        N,
        "the values added up since the first candle",
    ),
    call(
        "mean_deviation",
        SOURCE_PERIOD,
        N,
        "how far the values are from their average, on average",
    ),
    call(
        "percentile",
        PERCENTILE,
        N,
        "the value this percent of the way from the lowest to the highest, in order; 50 is the middle one",
    ),
    call(
        "percent_rank",
        SOURCE_PERIOD,
        N,
        "the percent of the values before this one that are no higher",
    ),
    call(
        "alma",
        ALMA,
        N,
        "Arnaud Legoux moving average, its centre not rounded to a candle",
    ),
    call("macd", MACD, N, "MACD line"),
    call("macd_signal", MACD, N, "MACD's signal line"),
    call("macd_histogram", MACD, N, "MACD line less its signal line"),
    call("bollinger_upper", BOLLINGER, N, "upper Bollinger band"),
    call("bollinger_middle", BOLLINGER, N, "middle Bollinger band"),
    call("bollinger_lower", BOLLINGER, N, "lower Bollinger band"),
    call("atr", PERIOD, N, "average true range"),
    call("adx", PERIOD, N, "average directional index"),
    call("plus_di", PERIOD, N, "upward directional indicator"),
    call("minus_di", PERIOD, N, "downward directional indicator"),
    call("supertrend", SUPERTREND, N, "Supertrend's line"),
    call(
        "supertrend_up",
        SUPERTREND,
        T,
        "whether Supertrend points up",
    ),
    call("stochastic_k", STOCHASTIC, N, "stochastic %K"),
    call("stochastic_d", STOCHASTIC, N, "stochastic %D"),
    call("sar", SAR, N, "parabolic SAR"),
    call("sar_up", SAR, T, "whether the parabolic SAR points up"),
    call(
        "swing_high",
        SWING,
        N,
        "the last high above the candles on both sides of it, known once those on its right have closed",
    ),
    call(
        "swing_low",
        SWING,
        N,
        "the last low below the candles on both sides of it, known once those on its right have closed",
    ),
    call("obv", &[], N, "on-balance volume"),
    call(
        "vwap",
        &[],
        N,
        "volume-weighted average price since the day began",
    ),
    call(
        "candles_since",
        &[truth("when")],
        N,
        "candles since this was last yes; missing before the first",
    ),
    call(
        "value_when",
        &[truth("when"), number("source")],
        N,
        "the value when this was last yes",
    ),
    call(
        "change",
        &[number("source"), period_or("period", 1.0)],
        N,
        "the value less its value some candles ago",
    ),
    call(
        "crosses_above",
        TWO,
        T,
        "a is above b, and was not one candle ago",
    ),
    call(
        "crosses_below",
        TWO,
        T,
        "a is below b, and was not one candle ago",
    ),
    call("crosses", TWO, T, "a crosses b either way"),
    // On one candle.
    call("abs", ONE, N, "without its sign"),
    call("sign", ONE, N, "1, 0 or -1"),
    call("min", TWO, N, "the smaller"),
    call("max", TWO, N, "the larger"),
    call("sqrt", ONE, N, "square root"),
    call("log", ONE, N, "natural logarithm"),
    call("exp", ONE, N, "e to this power"),
    call("power", TWO, N, "a to the power b"),
    call("sin", ONE, N, "sine of an angle in radians"),
    call("cos", ONE, N, "cosine of an angle in radians"),
    call("tan", ONE, N, "tangent of an angle in radians"),
    call("asin", ONE, N, "the angle with this sine, in radians"),
    call("acos", ONE, N, "the angle with this cosine, in radians"),
    call("atan", ONE, N, "the angle with this tangent, in radians"),
    call("floor", ONE, N, "down to a whole number"),
    call("ceil", ONE, N, "up to a whole number"),
    call(
        "round",
        ONE,
        N,
        "to the nearest whole number, halves away from zero",
    ),
    call("is_missing", &[any("a")], T, "whether there is no value"),
    call(
        "or_else",
        &[any("a"), any("b")],
        U,
        "a, or b when a is missing",
    ),
    // On a list.
    call("list_size", LIST, N, "how many values the list has"),
    call(
        "list_item",
        &[list(), number("place")],
        U,
        "the value at a place, 0 for the first and -1 for the last; missing when there is none",
    ),
    call(
        "list_find",
        &[list(), any("value")],
        N,
        "the first place that holds this value; missing when none does",
    ),
    call("list_lowest", LIST, N, "the list's lowest number"),
    call("list_highest", LIST, N, "the list's highest number"),
    call("list_total", LIST, N, "the list's numbers added up"),
    call("list_average", LIST, N, "the list's average"),
    call(
        "list_percentile",
        &[list(), number("percent")],
        N,
        "the number this percent of the way from the lowest to the highest, in order; 50 is the middle one",
    ),
    call(
        "list_deviation",
        LIST,
        N,
        "the standard deviation of the list's numbers",
    ),
    // On an option the strategy holds.
    call(
        "leg_units",
        LEG,
        N,
        "units held of the option this entry opened: below zero when sold, 0 without one",
    ),
    call(
        "leg_entry_price",
        LEG,
        N,
        "what the option this entry opened was bought or sold at; missing without one",
    ),
    call(
        "leg_price",
        LEG,
        N,
        "the last price of the option this entry opened; missing without one",
    ),
];

/// Words of the writing style itself, which can't be used as names.
pub const RESERVED: &[&str] = &[
    "and",
    "or",
    "not",
    "if",
    "elif",
    "else",
    "for",
    "in",
    "range",
    "break",
    "pass",
    "def",
    "True",
    "False",
    "None",
    "strategy",
    "setting",
    "remember",
    "list",
    "larger",
    "other",
    "exits",
    "test",
    "on_candle",
    "buy",
    "sell",
    "protect",
    "close_position",
    "cancel",
    "not_converted",
    "while",
    "return",
    "import",
    "from",
    "class",
    "lambda",
    "is",
    "with",
    "as",
    "try",
    "except",
    "finally",
    "raise",
    "yield",
    "global",
    "nonlocal",
    "del",
    "assert",
    "continue",
    "async",
    "await",
];

/// The built-in calculation called `name`.
#[must_use]
pub fn find_call(name: &str) -> Option<&'static CallWord> {
    CALL_WORDS.iter().find(|word| word.name == name)
}

/// Whether `name` already means something and can't be given to a value.
#[must_use]
pub fn is_taken(name: &str) -> bool {
    RESERVED.contains(&name)
        || find_call(name).is_some()
        || CANDLE_WORDS
            .iter()
            .chain(ACCOUNT_WORDS)
            .any(|word| word.name == name)
}
