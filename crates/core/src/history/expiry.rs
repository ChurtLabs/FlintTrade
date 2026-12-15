//! Expiry dates as brokers list them, and the continuous-futures roll plan.

use time::{Date, Month};

use super::{DateFault, add_days};
use crate::brokers::reads::pyvalue::{decimal_digit, py_strip};
use crate::instrument::expiry::{ExpiryFormat, month_abbreviation, parse_expiry};

/// Reads one listed expiry: `YYMMDD`, ISO 8601 (as
/// [`parse_expiry`] reads them), or a dashed `D-MON-YY` such as `26-MAR-26`
/// or `2-apr-26`. Python whitespace around it is ignored.
///
/// The dashed form follows Python's `strptime(text.upper(), "%d-%b-%y")`:
/// a day of one or two digits (`0` to `9` alone, or any Unicode decimal
/// digit after a `1`, `2` or `3`), any letter case for the month, two
/// Unicode decimal digits for the year (`00` to `68` in the 2000s, `69` to
/// `99` in the 1900s) and nothing after it.
#[must_use]
pub fn read_expiry(text: &str) -> Option<Date> {
    let text = py_strip(text);
    parse_expiry(text, &[ExpiryFormat::YearMonthDay, ExpiryFormat::Iso])
        .ok()
        .filter(|day| super::in_python_range(*day))
        .or_else(|| dashed(&text.to_uppercase()))
}

/// `strptime`'s `%d`: `3[01]|[12]\d|0[1-9]|[1-9]| [1-9]`, `\d` being any
/// Unicode decimal digit.
fn strptime_day(text: &str) -> Option<u8> {
    let chars: Vec<char> = text.chars().collect();
    let ascii = |c: char, range: std::ops::RangeInclusive<char>| range.contains(&c);
    match chars.as_slice() {
        ['3', c @ ('0' | '1')] => Some(30 + decimal_digit(*c)?),
        [first @ ('1' | '2'), c] => Some((decimal_digit(*first)?) * 10 + decimal_digit(*c)?),
        ['0', c] if ascii(*c, '1'..='9') => decimal_digit(*c),
        [c] | [' ', c] if ascii(*c, '1'..='9') => decimal_digit(*c),
        _ => None,
    }
}

fn dashed(text: &str) -> Option<Date> {
    let (day, rest) = text.split_once('-')?;
    let mut parts = rest.chars();
    let month: String = parts.by_ref().take(3).collect();
    let rest = parts.as_str();
    let year = rest.strip_prefix('-')?;
    let day = strptime_day(day)?;
    let month = crate::instrument::expiry::MONTHS
        .iter()
        .position(|abbreviation| abbreviation.eq_ignore_ascii_case(&month))?;
    let mut digits = year.chars();
    let (Some(tens), Some(units), None) = (digits.next(), digits.next(), digits.next()) else {
        return None;
    };
    let short = i32::from(decimal_digit(tens)? * 10 + decimal_digit(units)?);
    let year = if short <= 68 {
        2000 + short
    } else {
        1900 + short
    };
    let month = Month::try_from(u8::try_from(month + 1).ok()?).ok()?;
    Date::from_calendar_date(year, month, day).ok()
}

/// The listed expiries that read as dates, by date (equal dates keep their
/// listed order): `(position in the list, date)`.
#[must_use]
pub fn dated_expiries<S: AsRef<str>>(listed: &[S]) -> Vec<(usize, Date)> {
    let mut dated: Vec<(usize, Date)> = listed
        .iter()
        .enumerate()
        .filter_map(|(index, text)| read_expiry(text.as_ref()).map(|date| (index, date)))
        .collect();
    dated.sort_by_key(|(_, date)| *date);
    dated
}

/// The first dated expiry on or after `reference`, by its position in the
/// list.
#[must_use]
pub fn nearest_expiry<S: AsRef<str>>(listed: &[S], reference: Date) -> Option<usize> {
    dated_expiries(listed)
        .into_iter()
        .find(|(_, date)| *date >= reference)
        .map(|(index, _)| index)
}

/// The weekly expiries: the first dated expiry, then each that falls at most
/// eight days after the one before it in date order. Positions in the list.
#[must_use]
pub fn weekly_expiries<S: AsRef<str>>(listed: &[S]) -> Vec<usize> {
    let dated = dated_expiries(listed);
    let mut weekly: Vec<usize> = dated.first().map(|(index, _)| *index).into_iter().collect();
    weekly.extend(
        dated
            .windows(2)
            .filter(|pair| (pair[1].1 - pair[0].1).whole_days() <= 8)
            .map(|pair| pair[1].0),
    );
    weekly
}

/// The monthly expiries: the last dated expiry of each month, in date
/// order. Positions in the list.
#[must_use]
pub fn monthly_expiries<S: AsRef<str>>(listed: &[S]) -> Vec<usize> {
    let dated = dated_expiries(listed);
    let mut monthly: Vec<usize> = Vec::new();
    for (position, (index, date)) in dated.iter().enumerate() {
        let next = dated.get(position + 1);
        if next
            .is_none_or(|(_, later)| (later.year(), later.month()) != (date.year(), date.month()))
        {
            monthly.push(*index);
        }
    }
    monthly
}

/// The futures symbol for an underlying and expiry date:
/// `{UNDERLYING}{YY}{MON}FUT`, such as `NIFTY26MARFUT`; `{UNDERLYING}FUT`
/// without a date.
#[must_use]
pub fn futures_symbol(underlying: &str, expiry: Option<Date>) -> String {
    match expiry {
        Some(date) => format!(
            "{underlying}{:02}{}FUT",
            date.year().rem_euclid(100),
            month_abbreviation(date.month())
        ),
        None => format!("{underlying}FUT"),
    }
}

/// One contract's span in a continuous-futures series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RollPeriod {
    /// The expiry's position in the list.
    pub expiry: usize,
    /// The expiry date.
    pub date: Date,
    /// The first day fetched for this contract.
    pub start: Date,
    /// The last day fetched for this contract.
    pub end: Date,
    /// Whether this contract's first bar is a roll (every contract but the
    /// first considered).
    pub roll: bool,
}

/// The continuous-futures plan for `start..=end` and the stop, if Python's
/// date arithmetic overflows partway.
///
/// The expiries considered are, in date order, those no more than 60 days
/// before `start`, up to and including the first after `end`. The first
/// contract runs from `start`, each later one from the day after the
/// previous expiry, each to its own expiry or `end`, whichever is first; the
/// plan ends at the first contract that would start after `end` or after its
/// own expiry. A fault comes after the periods planned before it, which the
/// caller still fetches.
#[must_use]
pub fn roll_plan<S: AsRef<str>>(
    listed: &[S],
    start: Date,
    end: Date,
) -> (Vec<RollPeriod>, Option<DateFault>) {
    let dated = dated_expiries(listed);
    let mut relevant = Vec::new();
    for (index, date) in dated {
        let earliest = match add_days(start, -60) {
            Ok(day) => day,
            Err(fault) => return (Vec::new(), Some(fault)),
        };
        if date >= earliest {
            relevant.push((index, date));
        }
        if date > end {
            break;
        }
    }
    let mut periods = Vec::new();
    let mut previous = start;
    for (position, (index, date)) in relevant.into_iter().enumerate() {
        let from = if position == 0 {
            previous
        } else {
            match add_days(previous, 1) {
                Ok(day) => day,
                Err(fault) => return (periods, Some(fault)),
            }
        };
        let to = date.min(end);
        if from > end || from > to {
            break;
        }
        periods.push(RollPeriod {
            expiry: index,
            date,
            start: from,
            end: to,
            roll: position > 0,
        });
        previous = date;
    }
    (periods, None)
}
