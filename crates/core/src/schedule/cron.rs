//! APScheduler 3's `CronTrigger`, ported field for field.
//!
//! The strategy cron scheduler and the maintenance cron manager both ran
//! their jobs on `apscheduler.triggers.cron.CronTrigger` in Asia/Kolkata.
//! This is that trigger: the same eight fields (`year`, `month`, `day`,
//! `week`, `day_of_week`, `hour`, `minute`, `second`), the same expressions
//! (`*`, `*/n`, `a`, `a-b`, `a-b/n`, `a/n`, weekday and month names, `1st
//! mon` to `5th mon` and `last mon`, `last`), the same defaults, the same
//! error text, and the same search for the next fire time. IST has no
//! daylight saving, so the search runs on the IST wall clock.
//!
//! [`CronTrigger::next_fire`] takes the previous fire and "now"; it never
//! reads the clock.

use std::fmt;

use time::{Date, Duration, Month, PrimitiveDateTime, Time};

use super::pytext::{
    digits_value, is_re_digit, is_re_letter, is_re_word, letter_matches, repr_str,
};
use crate::brokers::reads::pyvalue::py_strip;
use crate::ist::IstDateTime;

/// A cron trigger's field, in APScheduler's order (most significant first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CronField {
    /// `year`, 1970–9999.
    Year,
    /// `month`, 1–12 (or `jan`–`dec`).
    Month,
    /// `day` of the month, 1–31.
    Day,
    /// ISO `week`, 1–53.
    Week,
    /// `day_of_week`, 0 (Monday) to 6 (or `mon`–`sun`).
    DayOfWeek,
    /// `hour`, 0–23.
    Hour,
    /// `minute`, 0–59.
    Minute,
    /// `second`, 0–59.
    Second,
}

impl CronField {
    /// Every field, most significant first.
    pub const ALL: [Self; 8] = [
        Self::Year,
        Self::Month,
        Self::Day,
        Self::Week,
        Self::DayOfWeek,
        Self::Hour,
        Self::Minute,
        Self::Second,
    ];

    /// The keyword APScheduler takes it as.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Year => "year",
            Self::Month => "month",
            Self::Day => "day",
            Self::Week => "week",
            Self::DayOfWeek => "day_of_week",
            Self::Hour => "hour",
            Self::Minute => "minute",
            Self::Second => "second",
        }
    }

    /// The field for an APScheduler keyword.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.name() == name)
    }

    const fn min(self) -> i64 {
        match self {
            Self::Year => 1970,
            Self::Month | Self::Day | Self::Week => 1,
            Self::DayOfWeek | Self::Hour | Self::Minute | Self::Second => 0,
        }
    }

    const fn max(self) -> i64 {
        match self {
            Self::Year => 9999,
            Self::Month => 12,
            Self::Day => 31,
            Self::Week => 53,
            Self::DayOfWeek => 6,
            Self::Hour => 23,
            Self::Minute | Self::Second => 59,
        }
    }

    /// The value a field below the least significant given one takes.
    const fn default_expression(self) -> &'static str {
        match self {
            Self::Year | Self::Week | Self::DayOfWeek => "*",
            Self::Month | Self::Day => "1",
            Self::Hour | Self::Minute | Self::Second => "0",
        }
    }

    /// Week and weekday are read from the date, not set on it.
    const fn real(self) -> bool {
        !matches!(self, Self::Week | Self::DayOfWeek)
    }

    fn value(self, at: PrimitiveDateTime) -> i64 {
        match self {
            Self::Year => i64::from(at.year()),
            Self::Month => i64::from(u8::from(at.month())),
            Self::Day => i64::from(at.day()),
            Self::Week => i64::from(at.date().iso_week()),
            Self::DayOfWeek => i64::from(at.weekday().number_days_from_monday()),
            Self::Hour => i64::from(at.hour()),
            Self::Minute => i64::from(at.minute()),
            Self::Second => i64::from(at.second()),
        }
    }

    fn max_at(self, at: PrimitiveDateTime) -> i64 {
        match self {
            Self::Day => i64::from(at.month().length(at.year())),
            _ => self.max(),
        }
    }
}

/// Why a field's expression was refused: APScheduler's `ValueError` text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronError {
    message: String,
}

impl CronError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The text APScheduler raised.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for CronError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CronError {}

/// A whole number as written: Python's text for it and its value
/// (saturated; only small values are ever compared).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Num {
    text: String,
    value: i64,
}

impl Num {
    fn read(digits: &str) -> Self {
        let (text, value) = digits_value(digits);
        Self { text, value }
    }
}

const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const POSITIONS: [&str; 6] = ["1st", "2nd", "3rd", "4th", "5th", "last"];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Expr {
    /// `*` or `*/step`.
    All { step: Option<Num> },
    /// `first`, `first-last`, `first/step` or `first-last/step`.
    Range {
        first: Num,
        last: Option<Num>,
        step: Option<Num>,
    },
    /// `mon` or `mon-fri`, as weekday numbers.
    Weekdays { first: i64, last: i64 },
    /// `jan` or `jan-mar`, as month numbers (January is 1).
    Months { first: i64, last: i64 },
    /// `1st mon` to `5th mon` (0–4) or `last mon` (5).
    Position { option: usize, weekday: i64 },
    /// `last`: the month's last day.
    LastDay,
}

/// `$`: the end, or a final newline.
fn at_end(rest: &str) -> bool {
    rest.is_empty() || rest == "\n"
}

/// The leading run of characters `accept` takes, and the rest.
fn run(text: &str, accept: impl Fn(char) -> bool) -> (&str, &str) {
    let end = text
        .char_indices()
        .find(|&(_, c)| !accept(c))
        .map_or(text.len(), |(index, _)| index);
    text.split_at(end)
}

/// `\*(?:/(?P<step>\d+))?$`.
fn match_all(piece: &str) -> Option<Option<&str>> {
    let rest = piece.strip_prefix('*')?;
    if at_end(rest) {
        return Some(None);
    }
    let (digits, rest) = run(rest.strip_prefix('/')?, is_re_digit);
    (!digits.is_empty() && at_end(rest)).then_some(Some(digits))
}

/// `(?P<first>\d+)(?:-(?P<last>\d+))?(?:/(?P<step>\d+))?$`.
fn match_range(piece: &str) -> Option<(&str, Option<&str>, Option<&str>)> {
    let (first, mut rest) = run(piece, is_re_digit);
    if first.is_empty() {
        return None;
    }
    let mut last = None;
    if let Some(after) = rest.strip_prefix('-') {
        let (digits, tail) = run(after, is_re_digit);
        if !digits.is_empty() {
            last = Some(digits);
            rest = tail;
        }
    }
    let mut step = None;
    if let Some(after) = rest.strip_prefix('/') {
        let (digits, tail) = run(after, is_re_digit);
        if !digits.is_empty() {
            step = Some(digits);
            rest = tail;
        }
    }
    at_end(rest).then_some((first, last, step))
}

/// `(?P<first>[a-z]+)(?:-(?P<last>[a-z]+))?` with `IGNORECASE`, unanchored
/// at the end.
fn match_names(piece: &str) -> Option<(&str, Option<&str>)> {
    let (first, rest) = run(piece, is_re_letter);
    if first.is_empty() {
        return None;
    }
    let last = rest
        .strip_prefix('-')
        .map(|after| run(after, is_re_letter).0)
        .filter(|last| !last.is_empty());
    Some((first, last))
}

/// A literal under `IGNORECASE`: the matched prefix, if `text` starts with it.
fn match_literal<'a>(text: &'a str, literal: &str) -> Option<&'a str> {
    let mut chars = text.char_indices();
    for expected in literal.chars() {
        let (_, c) = chars.next()?;
        let ok = if expected.is_ascii_alphabetic() {
            letter_matches(c, expected)
        } else {
            c == expected
        };
        if !ok {
            return None;
        }
    }
    let end = chars.next().map_or(text.len(), |(index, _)| index);
    Some(&text[..end])
}

/// `(?P<option_name>1st|2nd|3rd|4th|5th|last) +(?P<weekday_name>(?:\d+|\w+))`
/// with `IGNORECASE`.
fn match_position(piece: &str) -> Option<(&str, &str)> {
    let option = POSITIONS
        .iter()
        .find_map(|literal| match_literal(piece, literal))?;
    let rest = &piece[option.len()..];
    let (spaces, rest) = run(rest, |c| c == ' ');
    if spaces.is_empty() {
        return None;
    }
    let (digits, _) = run(rest, is_re_digit);
    let name = if digits.is_empty() {
        run(rest, is_re_word).0
    } else {
        digits
    };
    (!name.is_empty()).then_some((option, name))
}

fn name_index(names: &[&str], text: &str) -> Option<usize> {
    let lower = text.to_lowercase();
    names.iter().position(|name| *name == lower)
}

impl Expr {
    fn zero_step(step: Option<&Num>) -> Result<(), CronError> {
        match step {
            Some(step) if step.value == 0 => Err(CronError::new("Increment must be higher than 0")),
            _ => Ok(()),
        }
    }

    fn range(first: Num, last: Option<Num>, step: Option<Num>) -> Result<Self, CronError> {
        Self::zero_step(step.as_ref())?;
        let last = match (last, &step) {
            (None, None) => Some(first.clone()),
            (last, _) => last,
        };
        if last.as_ref().is_some_and(|last| first.value > last.value) {
            return Err(CronError::new(
                "The minimum value in a range must not be higher than the maximum",
            ));
        }
        Ok(Self::Range { first, last, step })
    }

    fn named(
        names: &[&str],
        kind: &str,
        first: &str,
        last: Option<&str>,
    ) -> Result<(i64, i64), CronError> {
        let invalid = |name: &str| CronError::new(format!("Invalid {kind} name \"{name}\""));
        let first_num = name_index(names, first).ok_or_else(|| invalid(first))?;
        let last_num = match last {
            Some(last) => name_index(names, last).ok_or_else(|| invalid(last))?,
            None => first_num,
        };
        if first_num > last_num {
            return Err(CronError::new(
                "The minimum value in a range must not be higher than the maximum",
            ));
        }
        Ok((as_i64(first_num), as_i64(last_num)))
    }

    /// APScheduler's `validate_range`; the error is the bare reason.
    fn validate(&self, field: CronField) -> Result<(), String> {
        let all_range = field.max() - field.min();
        let step_check = |step: &Option<Num>, range: i64| match step {
            Some(step) if step.value > range => Err(format!(
                "the step value ({}) is higher than the total range of the expression ({range})",
                step.text
            )),
            _ => Ok(()),
        };
        match self {
            Self::All { step } => step_check(step, all_range),
            Self::Range { first, last, step } => {
                step_check(step, all_range)?;
                if first.value < field.min() {
                    return Err(format!(
                        "the first value ({}) is lower than the minimum value ({})",
                        first.text,
                        field.min()
                    ));
                }
                if let Some(last) = last
                    && last.value > field.max()
                {
                    return Err(format!(
                        "the last value ({}) is higher than the maximum value ({})",
                        last.text,
                        field.max()
                    ));
                }
                let top = match last {
                    Some(last) if last.value != 0 => last.value,
                    _ => field.max(),
                };
                step_check(step, top.saturating_sub(first.value))
            }
            Self::Weekdays { .. } | Self::Months { .. } | Self::Position { .. } | Self::LastDay => {
                Ok(())
            }
        }
    }

    fn compile(field: CronField, piece: &str) -> Result<Self, CronError> {
        let expr = if let Some(step) = match_all(piece) {
            let step = step.map(Num::read);
            Self::zero_step(step.as_ref())?;
            Self::All { step }
        } else if let Some((first, last, step)) = match_range(piece) {
            Self::range(Num::read(first), last.map(Num::read), step.map(Num::read))?
        } else if let Some(expr) = Self::compile_special(field, piece)? {
            expr
        } else {
            return Err(CronError::new(format!(
                "Unrecognized expression \"{piece}\" for field \"{}\"",
                field.name()
            )));
        };
        expr.validate(field).map_err(|reason| {
            CronError::new(format!(
                "Error validating expression {}: {reason}",
                repr_str(piece)
            ))
        })?;
        Ok(expr)
    }

    fn compile_special(field: CronField, piece: &str) -> Result<Option<Self>, CronError> {
        match field {
            CronField::Day => {
                if let Some((option, weekday)) = match_position(piece) {
                    let option = name_index(&POSITIONS, option).ok_or_else(|| {
                        CronError::new(format!("Invalid weekday position \"{option}\""))
                    })?;
                    let weekday = name_index(&WEEKDAYS, weekday).ok_or_else(|| {
                        CronError::new(format!("Invalid weekday name \"{weekday}\""))
                    })?;
                    return Ok(Some(Self::Position {
                        option,
                        weekday: as_i64(weekday),
                    }));
                }
                Ok(match_literal(piece, "last").map(|_| Self::LastDay))
            }
            CronField::DayOfWeek => match_names(piece)
                .map(|(first, last)| {
                    let (first, last) = Self::named(&WEEKDAYS, "weekday", first, last)?;
                    Ok(Self::Weekdays { first, last })
                })
                .transpose(),
            CronField::Month => match_names(piece)
                .map(|(first, last)| {
                    let (first, last) = Self::named(&MONTHS, "month", first, last)?;
                    Ok(Self::Months {
                        first: first + 1,
                        last: last + 1,
                    })
                })
                .transpose(),
            _ => Ok(None),
        }
    }

    fn next_value(&self, field: CronField, at: PrimitiveDateTime) -> Option<i64> {
        let value = field.value(at);
        let min = field.min();
        let max = field.max_at(at);
        let stepped = |minval: i64, maxval: i64, start: i64, step: Option<i64>| {
            let mut next = start.max(minval);
            if let Some(step) = step.filter(|&step| step != 0) {
                next += (step - (next - minval)).rem_euclid(step);
            }
            (next <= maxval).then_some(next)
        };
        match self {
            Self::All { step } => stepped(min, max, value, step.as_ref().map(|s| s.value)),
            Self::Range { first, last, step } => stepped(
                min.max(first.value),
                last.as_ref().map_or(max, |last| max.min(last.value)),
                value,
                step.as_ref().map(|s| s.value),
            ),
            Self::Weekdays { first, last } | Self::Months { first, last } => {
                stepped(min.max(*first), max.min(*last), value, None)
            }
            Self::Position { option, weekday } => {
                let first_weekday =
                    i64::from(first_of_month(at).weekday().number_days_from_monday());
                let last_day = i64::from(at.month().length(at.year()));
                let mut first_hit = weekday - first_weekday + 1;
                if first_hit <= 0 {
                    first_hit += 7;
                }
                let target = if *option < 5 {
                    first_hit + as_i64(*option) * 7
                } else {
                    first_hit + (last_day - first_hit).div_euclid(7) * 7
                };
                (last_day >= target && target >= value).then_some(target)
            }
            Self::LastDay => Some(i64::from(at.month().length(at.year()))),
        }
    }

    fn text(&self) -> String {
        let span = |names: &[&str], first: i64, last: i64| {
            let name = |n: i64| names[usize::try_from(n).unwrap_or(0)];
            if last == first {
                name(first).to_owned()
            } else {
                format!("{}-{}", name(first), name(last))
            }
        };
        match self {
            Self::All { step: None } => "*".to_owned(),
            Self::All { step: Some(step) } => format!("*/{}", step.text),
            Self::Range { first, last, step } => {
                let mut out = match last {
                    Some(last) if last.value != first.value => {
                        format!("{}-{}", first.text, last.text)
                    }
                    _ => first.text.clone(),
                };
                if let Some(step) = step {
                    out.push('/');
                    out.push_str(&step.text);
                }
                out
            }
            Self::Weekdays { first, last } => span(&WEEKDAYS, *first, *last),
            Self::Months { first, last } => span(&MONTHS, first - 1, last - 1),
            Self::Position { option, weekday } => format!(
                "{} {}",
                POSITIONS[*option],
                WEEKDAYS[usize::try_from(*weekday).unwrap_or(0)]
            ),
            Self::LastDay => "last".to_owned(),
        }
    }
}

fn as_i64(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn first_of_month(at: PrimitiveDateTime) -> Date {
    at.date().replace_day(1).unwrap_or(at.date())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Field {
    kind: CronField,
    exprs: Vec<Expr>,
    is_default: bool,
}

impl Field {
    /// `SEPARATOR.split(str(exprs).strip())`, each piece compiled.
    fn compile(kind: CronField, text: &str, is_default: bool) -> Result<Self, CronError> {
        let text = py_strip(text);
        let pieces: Vec<&str> = text.split(',').collect();
        let count = pieces.len();
        let exprs = pieces
            .into_iter()
            .enumerate()
            .map(|(index, piece)| {
                let mut piece = piece;
                if index > 0 {
                    piece = piece.trim_start_matches(' ');
                }
                if index + 1 < count {
                    piece = piece.trim_end_matches(' ');
                }
                Expr::compile(kind, piece)
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            kind,
            exprs,
            is_default,
        })
    }

    fn next_value(&self, at: PrimitiveDateTime) -> Option<i64> {
        self.exprs
            .iter()
            .filter_map(|expr| expr.next_value(self.kind, at))
            .min()
    }

    fn text(&self) -> String {
        self.exprs
            .iter()
            .map(Expr::text)
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// An APScheduler cron trigger in IST.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronTrigger {
    fields: Vec<Field>,
}

impl CronTrigger {
    /// `CronTrigger(**fields)`: each given field's expression text is
    /// APScheduler's `str()` of the keyword's value. A field after the least
    /// significant given one takes its default (month and day 1, hour,
    /// minute and second 0); any other field not given is `*`.
    ///
    /// # Errors
    ///
    /// APScheduler's `ValueError` text for the first field it refuses.
    pub fn new(given: &[(CronField, &str)]) -> Result<Self, CronError> {
        let text = |kind: CronField| {
            given
                .iter()
                .rev()
                .find(|(field, _)| *field == kind)
                .map(|(_, text)| *text)
        };
        let last_given = CronField::ALL
            .iter()
            .rposition(|&kind| text(kind).is_some());
        let fields = CronField::ALL
            .into_iter()
            .enumerate()
            .map(|(index, kind)| match text(kind) {
                Some(text) => Field::compile(kind, text, false),
                None if last_given.is_some_and(|last| index > last) => {
                    Field::compile(kind, kind.default_expression(), true)
                }
                None => Field::compile(kind, "*", true),
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { fields })
    }

    /// The fields that were given, with their expressions as APScheduler
    /// writes them back.
    #[must_use]
    pub fn given(&self) -> Vec<(CronField, String)> {
        self.fields
            .iter()
            .filter(|field| !field.is_default)
            .map(|field| (field.kind, field.text()))
            .collect()
    }

    /// APScheduler's `str()` of the trigger: `cron[day_of_week='mon-fri', hour='9']`.
    #[must_use]
    pub fn expression(&self) -> String {
        let options: Vec<String> = self
            .given()
            .into_iter()
            .map(|(kind, text)| format!("{}='{text}'", kind.name()))
            .collect();
        format!("cron[{}]", options.join(", "))
    }

    /// APScheduler's `get_next_fire_time(previous, now)`.
    ///
    /// Without a previous fire the search starts at `now`; with one, at the
    /// earlier of `now` and a microsecond after it (never the previous fire
    /// itself). The start is rounded up to a whole second, so a `now` that
    /// already matches is its own next fire. `None` once the year runs past
    /// 9999.
    #[must_use]
    pub fn next_fire(
        &self,
        previous: Option<IstDateTime>,
        now: IstDateTime,
    ) -> Option<IstDateTime> {
        let micro = Duration::microseconds(1);
        let start = match previous {
            Some(previous) => {
                let after = previous.as_offset().checked_add(micro)?;
                let start = now.as_offset().min(after);
                if start == previous.as_offset() {
                    start.checked_add(micro)?
                } else {
                    start
                }
            }
            None => now.as_offset(),
        };
        let mut at = PrimitiveDateTime::new(start.date(), start.time());
        let nanos = at.nanosecond();
        if nanos > 0 {
            at = at.checked_add(Duration::seconds(1) - Duration::nanoseconds(i64::from(nanos)))?;
        }
        let mut fieldnum: isize = 0;
        while let Ok(index) = usize::try_from(fieldnum) {
            let Some(field) = self.fields.get(index) else {
                break;
            };
            let current = field.kind.value(at);
            match field.next_value(at) {
                None => (at, fieldnum) = self.increment(at, fieldnum - 1)?,
                Some(next) if next > current => {
                    if field.kind.real() {
                        at = self.set(at, index, next)?;
                        fieldnum += 1;
                    } else {
                        (at, fieldnum) = self.increment(at, fieldnum)?;
                    }
                }
                Some(_) => fieldnum += 1,
            }
        }
        Some(IstDateTime::new(at.date(), at.time()))
    }

    /// `_increment_field_value`: `None` where the search runs out (APScheduler
    /// then returns no fire).
    fn increment(
        &self,
        at: PrimitiveDateTime,
        mut fieldnum: isize,
    ) -> Option<(PrimitiveDateTime, isize)> {
        let mut values = [0_i64; 8];
        let mut i: isize = 0;
        while let Ok(index) = usize::try_from(i) {
            let Some(field) = self.fields.get(index) else {
                break;
            };
            if !field.kind.real() {
                if i == fieldnum {
                    fieldnum -= 1;
                    i -= 1;
                } else {
                    i += 1;
                }
                continue;
            }
            if i < fieldnum {
                values[index] = field.kind.value(at);
                i += 1;
            } else if i > fieldnum {
                values[index] = field.kind.min();
                i += 1;
            } else {
                let value = field.kind.value(at);
                if value == field.kind.max_at(at) {
                    fieldnum -= 1;
                    i -= 1;
                } else {
                    values[index] = value + 1;
                    i += 1;
                }
            }
        }
        if fieldnum < 0 {
            return None;
        }
        Some((build(&values)?, fieldnum))
    }

    /// `_set_field_value`.
    fn set(&self, at: PrimitiveDateTime, fieldnum: usize, value: i64) -> Option<PrimitiveDateTime> {
        let mut values = [0_i64; 8];
        for (index, field) in self.fields.iter().enumerate() {
            values[index] = match index.cmp(&fieldnum) {
                std::cmp::Ordering::Less => field.kind.value(at),
                std::cmp::Ordering::Greater => field.kind.min(),
                std::cmp::Ordering::Equal => value,
            };
        }
        build(&values)
    }
}

/// A wall-clock time from the six real fields (week and weekday ignored).
fn build(values: &[i64; 8]) -> Option<PrimitiveDateTime> {
    let small = |value: i64| u8::try_from(value).ok();
    let date = Date::from_calendar_date(
        i32::try_from(values[0]).ok()?,
        Month::try_from(small(values[1])?).ok()?,
        small(values[2])?,
    )
    .ok()?;
    let time = Time::from_hms(small(values[5])?, small(values[6])?, small(values[7])?).ok()?;
    Some(PrimitiveDateTime::new(date, time))
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn ist(at: PrimitiveDateTime) -> IstDateTime {
        IstDateTime::new(at.date(), at.time())
    }

    #[test]
    fn weekday_mornings() {
        let trigger = CronTrigger::new(&[
            (CronField::Hour, "9"),
            (CronField::Minute, "10"),
            (CronField::DayOfWeek, "mon-fri"),
        ])
        .expect("valid");
        assert_eq!(
            trigger.expression(),
            "cron[day_of_week='mon-fri', hour='9', minute='10']"
        );
        let fire = trigger.next_fire(None, ist(datetime!(2026-12-12 10:00)));
        assert_eq!(fire, Some(ist(datetime!(2026-12-14 09:10))));
    }

    #[test]
    fn refusals_carry_apscheduler_text() {
        let error = CronTrigger::new(&[(CronField::Minute, "99")]).expect_err("refused");
        assert_eq!(
            error.message(),
            "Error validating expression '99': the last value (99) is higher than the maximum value (59)"
        );
        let error = CronTrigger::new(&[(CronField::DayOfWeek, "funday")]).expect_err("refused");
        assert_eq!(error.message(), "Invalid weekday name \"funday\"");
    }
}
