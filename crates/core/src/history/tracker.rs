//! The expiry tracker's pure part (`flinttrade_historical.expiry_tracker`):
//! reading and spelling an expiry, and the snapshot rate limiter's
//! arithmetic. The option-chain snapshots stay in Python's DuckDB file.

use time::{Date, Month};

use crate::brokers::reads::pyvalue::{decimal_digit, py_strip};
use crate::instrument::expiry::MONTHS;

/// One piece of a `strptime` pattern: a run of characters.
#[derive(Clone, Copy)]
enum Piece {
    /// Any Unicode decimal digit (`\d`).
    Digit,
    /// One ASCII character in this range.
    Range(char, char),
    /// This character, in any ASCII case.
    Exact(char),
}

/// A field of a `strptime` pattern: its alternatives, tried in order, as
/// Python's regular expressions try them.
#[derive(Clone, Copy)]
enum Field {
    /// `%Y`: four digits.
    Year4,
    /// `%y`: two digits.
    Year2,
    /// `%m`: `1[0-2]|0[1-9]|[1-9]`.
    Month,
    /// `%d`: `3[0-1]|[1-2]\d|0[1-9]|[1-9]| [1-9]`.
    Day,
    /// `%b`: a month's abbreviation in English, any case.
    MonthName,
    /// A literal `-`.
    Dash,
}

use Piece::{Digit, Exact, Range};

const YEAR4: &[&[Piece]] = &[&[Digit, Digit, Digit, Digit]];
const YEAR2: &[&[Piece]] = &[&[Digit, Digit]];
const MONTH: &[&[Piece]] = &[
    &[Exact('1'), Range('0', '2')],
    &[Exact('0'), Range('1', '9')],
    &[Range('1', '9')],
];
const DAY: &[&[Piece]] = &[
    &[Exact('3'), Range('0', '1')],
    &[Range('1', '2'), Digit],
    &[Exact('0'), Range('1', '9')],
    &[Range('1', '9')],
    &[Exact(' '), Range('1', '9')],
];
const DASH: &[&[Piece]] = &[&[Exact('-')]];

fn alternatives(field: Field) -> Vec<Vec<Piece>> {
    match field {
        Field::Year4 => YEAR4.iter().map(|a| a.to_vec()).collect(),
        Field::Year2 => YEAR2.iter().map(|a| a.to_vec()).collect(),
        Field::Month => MONTH.iter().map(|a| a.to_vec()).collect(),
        Field::Day => DAY.iter().map(|a| a.to_vec()).collect(),
        Field::Dash => DASH.iter().map(|a| a.to_vec()).collect(),
        Field::MonthName => MONTHS
            .iter()
            .map(|name| name.chars().map(Exact).collect())
            .collect(),
    }
}

fn piece_matches(piece: Piece, c: char) -> bool {
    match piece {
        Digit => decimal_digit(c).is_some(),
        Range(lo, hi) => (lo..=hi).contains(&c),
        Exact(e) => c.is_ascii() && c.eq_ignore_ascii_case(&e),
    }
}

/// The first match of `fields` at `pos`, as a backtracking regular
/// expression finds it: each field's text, and where the match ends.
fn search(fields: &[Field], chars: &[char], pos: usize) -> Option<(Vec<(usize, usize)>, usize)> {
    let Some((first, rest)) = fields.split_first() else {
        return Some((Vec::new(), pos));
    };
    for alternative in alternatives(*first) {
        let end = pos + alternative.len();
        let fits = chars.get(pos..end).is_some_and(|run| {
            run.iter()
                .zip(&alternative)
                .all(|(c, piece)| piece_matches(*piece, *c))
        });
        if fits && let Some((mut spans, stop)) = search(rest, chars, end) {
            spans.insert(0, (pos, end));
            return Some((spans, stop));
        }
    }
    None
}

fn number(chars: &[char]) -> Option<i32> {
    chars
        .iter()
        .filter(|c| **c != ' ')
        .try_fold(0_i32, |acc, c| {
            Some(acc * 10 + i32::from(decimal_digit(*c)?))
        })
}

/// `datetime.strptime(text, pattern).date()` for the patterns the tracker
/// uses; `None` where it raises `ValueError`.
fn strptime(text: &[char], fields: &[Field]) -> Option<Date> {
    let (spans, end) = search(fields, text, 0)?;
    if end != text.len() {
        return None; // "unconverted data remains"
    }
    let (mut year, mut month, mut day) = (None, None, None);
    for (field, (from, to)) in fields.iter().zip(spans) {
        let run = &text[from..to];
        match field {
            Field::Year4 => year = number(run),
            Field::Year2 => year = number(run).map(|y| if y <= 68 { 2000 + y } else { 1900 + y }),
            Field::Month => month = number(run),
            Field::Day => day = number(run),
            Field::MonthName => {
                let name: String = run.iter().collect();
                month = MONTHS
                    .iter()
                    .position(|m| m.eq_ignore_ascii_case(&name))
                    .and_then(|i| i32::try_from(i + 1).ok());
            }
            Field::Dash => {}
        }
    }
    let month = Month::try_from(u8::try_from(month?).ok()?).ok()?;
    let date = Date::from_calendar_date(year?, month, u8::try_from(day?).ok()?).ok()?;
    super::in_python_range(date).then_some(date)
}

/// The patterns the tracker tries, in order: `%Y-%m-%d`, `%y%m%d`, `%d%b%y`.
const PATTERNS: [&[Field]; 3] = [
    &[
        Field::Year4,
        Field::Dash,
        Field::Month,
        Field::Dash,
        Field::Day,
    ],
    &[Field::Year2, Field::Month, Field::Day],
    &[Field::Day, Field::MonthName, Field::Year2],
];

/// The text the tracker reads: stripped of Python whitespace, upper-cased.
#[must_use]
pub fn clean(expiry: &str) -> String {
    py_strip(expiry).to_uppercase()
}

/// The expiry date `expiry` names, in any spelling the tracker reads
/// (`2026-03-26`, `260326` or `26MAR26`); `None` for any other.
#[must_use]
pub fn parse(expiry: &str) -> Option<Date> {
    let chars: Vec<char> = clean(expiry).chars().collect();
    PATTERNS.iter().find_map(|fields| strptime(&chars, fields))
}

fn iso(date: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    )
}

/// `normalise_expiry`: the ISO date when the expiry reads, else the cleaned
/// text.
#[must_use]
pub fn normalise(expiry: &str) -> String {
    parse(expiry).map_or_else(|| clean(expiry), iso)
}

/// `_expiry_aliases`: the ISO, `YYMMDD` and `DDMONYY` spellings of the date
/// and the cleaned text, each once, in that order; only the cleaned text when
/// it does not read.
#[must_use]
pub fn aliases(expiry: &str) -> Vec<String> {
    let raw = clean(expiry);
    let Some(date) = parse(&raw) else {
        return vec![raw];
    };
    let short = date.year().rem_euclid(100);
    let month = u8::from(date.month());
    let spellings = [
        iso(date),
        format!("{short:02}{month:02}{:02}", date.day()),
        format!(
            "{:02}{}{short:02}",
            date.day(),
            MONTHS[usize::from(month) - 1]
        ),
        raw,
    ];
    let mut out: Vec<String> = Vec::with_capacity(4);
    for spelling in spellings {
        if !out.contains(&spelling) {
            out.push(spelling);
        }
    }
    out
}

/// The snapshot rate limiter's state: calls in the last second and today.
#[derive(Debug, Clone, PartialEq)]
pub struct RateWindow {
    per_second: i64,
    per_day: i64,
    stamps: Vec<f64>,
    day_count: i64,
    day_start: f64,
}

/// Why the rate limiter refused a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateRefusal {
    /// `RuntimeError("Daily API limit reached (<n> requests)")`.
    DailyLimit(i64),
    /// `IndexError("list index out of range")`: a per-second limit of zero or
    /// less with no call in the window.
    NoWindow,
}

impl RateRefusal {
    /// Python's message.
    #[must_use]
    pub fn message(self) -> String {
        match self {
            Self::DailyLimit(limit) => format!("Daily API limit reached ({limit} requests)"),
            Self::NoWindow => "list index out of range".to_owned(),
        }
    }
}

impl RateWindow {
    /// A limiter allowing `per_second` calls a second and `per_day` a day (0
    /// or less: no daily limit), its day starting at clock reading `now`.
    #[must_use]
    pub const fn new(per_second: i64, per_day: i64, now: f64) -> Self {
        Self {
            per_second,
            per_day,
            stamps: Vec::new(),
            day_count: 0,
            day_start: now,
        }
    }

    /// Calls since the daily count last reset.
    #[must_use]
    pub const fn requests_today(&self) -> i64 {
        self.day_count
    }

    /// Asks for a call at clock reading `now`: how long to sleep first, if at
    /// all. The daily count resets a day after it started. Call [`record`]
    /// once the call may go.
    ///
    /// # Errors
    ///
    /// [`RateRefusal`] when today's calls are used up, or a per-second limit
    /// of zero or less finds no call in the window.
    ///
    /// [`record`]: Self::record
    pub fn admit(&mut self, now: f64) -> Result<Option<f64>, RateRefusal> {
        if now - self.day_start >= 86_400.0 {
            self.day_count = 0;
            self.day_start = now;
        }
        if self.per_day > 0 && self.day_count >= self.per_day {
            return Err(RateRefusal::DailyLimit(self.per_day));
        }
        self.stamps.retain(|t| now - t < 1.0);
        if i64::try_from(self.stamps.len()).unwrap_or(i64::MAX) >= self.per_second {
            let first = self.stamps.first().ok_or(RateRefusal::NoWindow)?;
            let sleep = 1.0 - (now - first);
            return Ok((sleep > 0.0).then_some(sleep));
        }
        Ok(None)
    }

    /// Records a call made at clock reading `at`.
    pub fn record(&mut self, at: f64) {
        self.stamps.push(at);
        self.day_count += 1;
    }
}
