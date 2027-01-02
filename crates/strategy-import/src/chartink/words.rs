//! The words of a scan, and what Chartink's measures are here.

use flinttrade_strategy::file::{CompareOp, Expr};

use crate::pine::value::{add, call, choose, compare, div, mul, name, num, past, sub};

type Read<T> = Result<T, String>;

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Number(f64),
    /// In small letters.
    Word(String),
    /// Also the end of a line.
    Symbol(char),
}

/// Splits a scan into words, numbers and signs, each with its place.
///
/// A list copied from a page has no space where one box ends and the next
/// begins (`15 minuteADX DI`), so a word also ends before a capital letter
/// that follows a small one.
pub fn tokens(text: &str) -> Vec<(Token, usize, usize)> {
    let mut found = Vec::new();
    let letters: Vec<(usize, char)> = text.char_indices().collect();
    let end = |index: usize| letters.get(index).map_or(text.len(), |own| own.0);
    let mut at = 0;
    while let Some(&(from, c)) = letters.get(at) {
        let next = letters.get(at + 1).map(|own| own.1);
        let first = at;
        // Pages put a space in quotation marks between two filters.
        if matches!(c, '"' | '\'') {
            let gap = letters[at + 1..].iter().take_while(|own| own.1 == ' ');
            let close = at + 1 + gap.count();
            if close > at + 1 && letters.get(close).is_some_and(|own| own.1 == c) {
                at = close + 1;
                continue;
            }
        }
        if c.is_ascii_digit() || c == '.' && next.is_some_and(|c| c.is_ascii_digit()) {
            while letters
                .get(at)
                .is_some_and(|own| own.1.is_ascii_digit() || own.1 == '.')
            {
                at += 1;
            }
            let token = match text[from..end(at)].parse() {
                Ok(number) => Token::Number(number),
                Err(_) => Token::Symbol('?'),
            };
            found.push((token, from, end(at)));
        } else if c.is_alphabetic() || c == '%' {
            at += 1;
            while let Some(&(_, c)) = letters.get(at) {
                let before = letters[at - 1].1;
                if !c.is_alphabetic() || before.is_lowercase() && c.is_uppercase() {
                    break;
                }
                at += 1;
            }
            let word = text[from..end(at)].to_lowercase();
            found.push((Token::Word(word), from, end(at)));
        } else {
            at += 1;
            if !(c.is_whitespace() && c != '\n' || c == '_') {
                found.push((Token::Symbol(c), from, end(first + 1)));
            }
        }
    }
    found
}

/// What a measure's brackets hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// Nothing: a price.
    Price,
    /// A source and a period, or only a period.
    Source,
    /// Periods and factors, always given.
    Periods(usize),
    /// Slow, fast and signal.
    Macd,
    /// A period, then a source.
    PeriodFirst,
    /// Numbers of any one candle.
    Numbers,
}

/// One of Chartink's measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measure {
    word: &'static str,
    shape: Shape,
}

/// Chartink's name without spaces, our word and its brackets.
const MEASURES: &[(&str, &str, Shape)] = &[
    ("open", "open", Shape::Price),
    ("high", "high", Shape::Price),
    ("low", "low", Shape::Price),
    ("close", "close", Shape::Price),
    ("volume", "volume", Shape::Price),
    ("vwap", "vwap", Shape::Price),
    ("sma", "sma", Shape::Source),
    ("ema", "ema", Shape::Source),
    ("wma", "wma", Shape::Source),
    ("rsi", "rsi", Shape::Source),
    ("max", "highest", Shape::PeriodFirst),
    ("min", "lowest", Shape::PeriodFirst),
    ("count", "total", Shape::PeriodFirst),
    ("sum", "total", Shape::Source),
    ("obv", "obv", Shape::Price),
    ("onbalancevolume", "obv", Shape::Price),
    ("mfi", "money_flow", Shape::Periods(1)),
    ("moneyflowindex", "money_flow", Shape::Periods(1)),
    ("stochrsi", "stochastic_rsi", Shape::Periods(1)),
    ("stochasticrsi", "stochastic_rsi", Shape::Periods(1)),
    ("faststochastic%k", "fast_k", Shape::Periods(2)),
    ("faststochastic%d", "fast_d", Shape::Periods(2)),
    ("slowstochastic%k", "slow_k", Shape::Periods(2)),
    ("slowstochastic%d", "slow_d", Shape::Periods(2)),
    ("parabolicsar", "sar", Shape::Periods(3)),
    (
        "ichimokuconversionline",
        "conversion_line",
        Shape::Periods(3),
    ),
    ("ichimokubaseline", "base_line", Shape::Periods(3)),
    ("ichimokucloudtop", "cloud_top", Shape::Periods(3)),
    ("ichimokucloudbottom", "cloud_bottom", Shape::Periods(3)),
    ("adx", "adx", Shape::Periods(1)),
    ("adxdipositive", "plus_di", Shape::Periods(1)),
    ("adxdinegative", "minus_di", Shape::Periods(1)),
    ("atr", "atr", Shape::Periods(1)),
    ("avgtruerange", "atr", Shape::Periods(1)),
    ("averagetruerange", "atr", Shape::Periods(1)),
    ("cci", "cci", Shape::Periods(1)),
    ("williams%r", "williams", Shape::Periods(1)),
    ("supertrend", "supertrend", Shape::Periods(2)),
    ("upperbollingerband", "bollinger_upper", Shape::Periods(2)),
    ("middlebollingerband", "bollinger_middle", Shape::Periods(2)),
    ("lowerbollingerband", "bollinger_lower", Shape::Periods(2)),
    ("macdline", "macd", Shape::Macd),
    ("macdsignal", "macd_signal", Shape::Macd),
    ("macdhistogram", "macd_histogram", Shape::Macd),
    ("abs", "abs", Shape::Numbers),
    ("ceil", "ceil", Shape::Numbers),
    ("floor", "floor", Shape::Numbers),
    ("round", "round", Shape::Numbers),
    ("greatest", "max", Shape::Numbers),
    ("least", "min", Shape::Numbers),
];

/// Words that end a measure's name.
const ENDS: &[&str] = &[
    "greater", "less", "crossed", "crosses", "equals", "equal", "not", "and", "or", "where",
];

/// Words of a company's accounts, in the names of Chartink's measures.
const ACCOUNTS: &[&str] = &[
    "market cap",
    "profit",
    "sales",
    "earning per share",
    "eps",
    "pe ratio",
    "ttm",
    "debt",
    "loans",
    "book value",
    "face value",
    "dividend",
    "return on",
    "percentage",
    "shareholders",
    "equity",
    "reserves",
    "income",
    "expenses",
    "assets",
    "industry pe",
];

/// The measure these words begin with, and how many of them are its name.
pub fn find(words: &[&str]) -> Read<(Measure, usize)> {
    let count = words.iter().take_while(|word| !ENDS.contains(word)).count();
    let own = words[..count].concat();
    let found = MEASURES.iter().find(|(known, ..)| *known == own);
    match found {
        Some((_, word, shape)) => Ok((
            Measure {
                word,
                shape: *shape,
            },
            count,
        )),
        None if count == 0 => Err("there is no price or indicator where one should be".to_owned()),
        None => {
            let own = words[..count].join(" ");
            let is_account = ACCOUNTS.iter().any(|part| own.contains(part));
            Err(if is_account {
                format!("{own} is about the company, and FlintTrade has prices only")
            } else {
                format!("{own} isn't read here yet")
            })
        }
    }
}

impl Measure {
    /// Whether it works on numbers of any candle, such as `abs`.
    pub fn is_of_numbers(self) -> bool {
        self.shape == Shape::Numbers
    }

    /// Whether it starts afresh every day.
    pub fn is_since_open(self) -> bool {
        self.word == "vwap"
    }

    /// Whether it counts from the first candle there is, so that its level
    /// says nothing by itself.
    pub fn is_running_count(self) -> bool {
        self.word == "obv"
    }

    /// Whether it is the cloud of an Ichimoku chart.
    pub fn is_cloud(self) -> bool {
        self.word.starts_with("cloud_")
    }

    /// A price of one candle put together from smaller candles, so many to
    /// one, as it is on the last of them.
    pub fn of_smaller(self, count: u32) -> Option<Expr> {
        let all = || num(f64::from(count));
        Some(match self.word {
            "open" => past(name("open"), num(f64::from(count) - 1.0)),
            "high" => call("highest", [name("high"), all()]),
            "low" => call("lowest", [name("low"), all()]),
            "close" => name("close"),
            "volume" => call("total", [name("volume"), all()]),
            _ => return None,
        })
    }

    pub const fn own_name(self) -> &'static str {
        self.word
    }

    pub fn of_numbers(self, inputs: Vec<Expr>) -> Read<Expr> {
        let is_pair = matches!(self.word, "max" | "min");
        let mut inputs = inputs.into_iter();
        let first = inputs.next().ok_or("its brackets are empty")?;
        if !is_pair {
            return match inputs.next() {
                None => Ok(call(self.word, [first])),
                Some(_) => Err("its brackets hold too much".to_owned()),
            };
        }
        Ok(inputs.fold(first, |all, one| call(self.word, [all, one])))
    }

    /// The measure in the strategy's own words.
    pub fn write(self, inputs: Vec<Expr>) -> Read<Expr> {
        let wrong = || "its brackets don't hold what was expected".to_owned();
        let is_number = |expr: &Expr| matches!(expr, Expr::Number(_));
        Ok(match (self.shape, inputs.as_slice()) {
            (Shape::Price, []) if matches!(self.word, "vwap" | "obv") => call(self.word, []),
            (Shape::Price, []) => name(self.word),
            (Shape::Source, [period]) if is_number(period) => {
                call(self.word, [name("close"), period.clone()])
            }
            (Shape::Source, [source, period]) if is_number(period) => {
                call(self.word, [source.clone(), period.clone()])
            }
            (Shape::PeriodFirst, [period, source]) if is_number(period) => {
                call(self.word, [source.clone(), period.clone()])
            }
            // `max( close, 20 )`
            (Shape::PeriodFirst, [source, period]) if is_number(period) => {
                call(self.word, [source.clone(), period.clone()])
            }
            (Shape::Macd, [Expr::Number(a), Expr::Number(b), signal]) if is_number(signal) => {
                let periods = [
                    name("close"),
                    num(a.min(*b)),
                    num(a.max(*b)),
                    signal.clone(),
                ];
                call(self.word, periods)
            }
            (Shape::Periods(count), given)
                if given.len() == count && given.iter().all(is_number) =>
            {
                self.of_periods(given)
            }
            _ => return Err(wrong()),
        })
    }

    fn of_periods(self, given: &[Expr]) -> Expr {
        let period = || given[0].clone();
        match self.word {
            "cci" => {
                let typical = div(add(add(name("high"), name("low")), name("close")), num(3.0));
                let from = sub(typical.clone(), call("sma", [typical.clone(), period()]));
                let spread = call("mean_deviation", [typical, period()]);
                div(from, mul(num(0.015), spread))
            }
            "williams" => {
                let top = call("highest", [name("high"), period()]);
                let bottom = call("lowest", [name("low"), period()]);
                let from = mul(num(100.0), sub(name("close"), top.clone()));
                div(from, sub(top, bottom))
            }
            "money_flow" => {
                let typical = div(add(add(name("high"), name("low")), name("close")), num(3.0));
                let sum = |op| {
                    let change = call("change", [typical.clone()]);
                    let flow = mul(typical.clone(), name("volume"));
                    let part = choose(compare(op, change, num(0.0)), flow, num(0.0));
                    call("total", [part, period()])
                };
                let (rise, fall) = (sum(CompareOp::Above), sum(CompareOp::Below));
                div(mul(num(100.0), rise.clone()), add(rise, fall))
            }
            "stochastic_rsi" => {
                let of = call("rsi", [name("close"), period()]);
                within(&of, &of, &of, &period())
            }
            "fast_k" | "fast_d" | "slow_k" | "slow_d" => {
                let fast = within(&name("close"), &name("high"), &name("low"), &period());
                let times = match self.word {
                    "fast_k" => 0,
                    "slow_d" => 2,
                    _ => 1,
                };
                (0..times).fold(fast, |of, _| call("sma", [of, given[1].clone()]))
            }
            // Its start, its step and the most it gets to.
            "sar" => call(
                "sar",
                [given[1].clone(), given[2].clone(), given[0].clone()],
            ),
            "conversion_line" => middle(period()),
            "base_line" => middle(given[1].clone()),
            "cloud_top" | "cloud_bottom" => {
                let lines = add(middle(period()), middle(given[1].clone()));
                let edges = [div(lines, num(2.0)), middle(given[2].clone())];
                let word = if self.word == "cloud_top" {
                    "max"
                } else {
                    "min"
                };
                past(call(word, edges), given[1].clone())
            }
            word if word.starts_with("bollinger") => call(word, [&[name("close")], given].concat()),
            word => call(word, given.to_vec()),
        }
    }
}

/// Where a value lies between the lowest and the highest, from 0 to 100.
fn within(of: &Expr, high: &Expr, low: &Expr, period: &Expr) -> Expr {
    let top = call("highest", [high.clone(), period.clone()]);
    let bottom = call("lowest", [low.clone(), period.clone()]);
    let from = mul(num(100.0), sub(of.clone(), bottom.clone()));
    div(from, sub(top, bottom))
}

/// Halfway between the highest and the lowest price.
fn middle(period: Expr) -> Expr {
    let top = call("highest", [name("high"), period.clone()]);
    div(add(top, call("lowest", [name("low"), period])), num(2.0))
}
