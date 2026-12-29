//! The words of a scan, and what Chartink's measures are here.

use flinttrade_strategy::file::Expr;

use crate::pine::value::{add, call, div, mul, name, num, sub};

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
        None => Err(format!("{} isn't read here yet", words[..count].join(" "))),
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
            (Shape::Price, []) if self.word == "vwap" => call("vwap", []),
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
            word if word.starts_with("bollinger") => call(word, [&[name("close")], given].concat()),
            word => call(word, given.to_vec()),
        }
    }
}
