//! Dates, sessions and the hours of the day. FlintTrade's times are in IST.

use flinttrade_strategy::file::{CompareOp, Expr};
use pinewasm_syntax::ast::CallArg;
use time::{Date, Month, PrimitiveDateTime, Time};

use super::value::{self, Moment, Unit, Val, add, mul, name, num};
use super::{Read, Reader};

const DAY: i64 = 24 * 60;
/// IST is this many minutes ahead of UTC.
const IST: i64 = 330;

impl Reader<'_> {
    /// `timestamp(...)`.
    pub fn timestamp(&mut self, args: &[CallArg]) -> Read<Moment> {
        let mut values = Vec::new();
        for arg in args {
            let value = self.value(&arg.value)?;
            values.push(self.expr(value)?);
        }
        if let [Expr::Text(text)] = values.as_slice() {
            let minutes =
                read_date(text).ok_or_else(|| format!("{text:?} is not a date this can read"))?;
            return moment(minutes).ok_or_else(|| format!("{text:?} is out of range"));
        }
        if let Some(Expr::Text(_)) = values.first() {
            let zone = Val::Expr(values.remove(0));
            self.ist(Some(&zone))?;
        }
        if !(3..=6).contains(&values.len()) || !values.iter().all(|value| self.is_fixed(value)) {
            return Err("it works out a date that changes from candle to candle".to_owned());
        }
        let mut parts = values.into_iter();
        let mut part = || parts.next().unwrap_or(num(0.0));
        let (year, month, day) = (part(), part(), part());
        let (hour, minute) = (part(), part());
        let date = add(add(mul(year, num(10_000.0)), mul(month, num(100.0))), day);
        let time = add(mul(hour, num(100.0)), minute);
        Ok(Moment::At(Box::new(date), Box::new(time)))
    }

    /// The candle's opening time against a fixed moment.
    pub fn compared_with_date(&mut self, op: CompareOp, date: Expr, time: Expr) -> Expr {
        let today = add(
            add(
                mul(name("year"), num(10_000.0)),
                mul(name("month"), num(100.0)),
            ),
            name("day_of_month"),
        );
        let today = self.helper("today", today);
        let whole_day = match op {
            // No candle of an exchange opens at midnight itself.
            _ if time != num(0.0) => None,
            CompareOp::Above | CompareOp::AtLeast => Some(CompareOp::AtLeast),
            CompareOp::Below | CompareOp::AtMost => Some(CompareOp::Below),
            CompareOp::Equal | CompareOp::NotEqual => None,
        };
        if let Some(op) = whole_day {
            return value::compare(op, today, date);
        }
        let clock = add(mul(name("hour"), num(100.0)), name("minute"));
        let now = add(mul(today, num(10_000.0)), clock);
        let now = self.helper("now", now);
        value::compare(op, now, add(mul(date, num(10_000.0)), time))
    }

    /// `time(timeframe, session, timezone)`.
    pub fn time_call(&mut self, args: &[CallArg]) -> Read<Val> {
        let mut given = self.given("time", args, &["timeframe", "session", "timezone"])?;
        self.ist(given.take("timezone").as_ref())?;
        let frame = given
            .take("timeframe")
            .ok_or("time is missing its timeframe")?;
        let own = matches!(&frame, Val::ChartCandle)
            || matches!(&frame, Val::Expr(Expr::Text(code)) if code.is_empty() || self.is_chart_candle(code));
        let unit = self.unit(&frame);
        match (given.take("session"), unit) {
            (Some(hours), _) if own => {
                let (from, to) = match hours {
                    Val::Hours(from, to) => (from, to),
                    Val::Expr(Expr::Text(text)) => read_session(&text)?,
                    _ => return Err("it uses a session that changes".to_owned()),
                };
                Ok(Val::Session(in_session(from, to)))
            }
            (None, _) if own => Ok(Val::Moment(Moment::Open)),
            (None, Some(unit)) => Ok(Val::Start(unit, false)),
            _ => Err("it asks for the time of another candle size".to_owned()),
        }
    }

    /// The day, week or month a timeframe names.
    pub fn unit(&self, frame: &Val) -> Option<Unit> {
        let Val::Expr(Expr::Text(code)) = frame else {
            return None;
        };
        match code.as_str() {
            "D" | "1D" => Some(Unit::Day),
            "W" | "1W" => Some(Unit::Week),
            "M" | "1M" => Some(Unit::Month),
            _ => None,
        }
    }

    /// Refuses a time zone other than India's.
    pub fn ist(&self, zone: Option<&Val>) -> Read<()> {
        match zone {
            None => Ok(()),
            Some(Val::Expr(Expr::Text(zone))) => {
                let known = [
                    "",
                    "Asia/Kolkata",
                    "Asia/Calcutta",
                    "GMT+5:30",
                    "GMT+05:30",
                    "GMT+0530",
                    "GMT+530",
                    "UTC+5:30",
                    "UTC+05:30",
                    "UTC+0530",
                    "UTC+530",
                ];
                if known.contains(&zone.as_str()) {
                    Ok(())
                } else {
                    Err(format!(
                        "it uses the time in {zone}; FlintTrade's times are in IST"
                    ))
                }
            }
            Some(_) => Err("it uses a time zone that changes".to_owned()),
        }
    }
}

/// Whether the candle opened in these hours.
fn in_session(from: Expr, to: Expr) -> Expr {
    let after = value::compare(CompareOp::AtLeast, name("time"), from.clone());
    let until = value::below(name("time"), to.clone());
    match (&from, &to) {
        (Expr::Clock(a), Expr::Clock(b)) if b.minutes() == 0 && a.minutes() > 0 => after,
        (Expr::Clock(a), Expr::Clock(b)) if a > b => value::either(after, until),
        (Expr::Clock(a), Expr::Clock(b)) if a == b => Expr::Truth(true),
        (Expr::Clock(_), Expr::Clock(_)) => value::both(after, until),
        // Settings may be changed to hours that pass midnight.
        _ => value::choose(
            value::compare(CompareOp::AtMost, from, to),
            value::both(after.clone(), until.clone()),
            value::either(after, until),
        ),
    }
}

/// Reads `0915-1530` or `0915-1530:23456`.
pub fn read_session(text: &str) -> Read<(Expr, Expr)> {
    let refused = || format!("{text:?} is not a session such as 0915-1530");
    let (hours, days) = match text.split_once(':') {
        Some((hours, days)) => (hours, Some(days)),
        None => (text, None),
    };
    // Exchanges trade from Monday to Friday, which Pine counts as 2 to 6.
    if days.is_some_and(|days| !matches!(days, "23456" | "1234567")) {
        return Err(format!(
            "the session {text:?} is only for some days of the week"
        ));
    }
    let (from, to) = hours.trim().split_once('-').ok_or_else(refused)?;
    let read = |part: &str| {
        let digits: u16 = part.parse().ok()?;
        (part.len() == 4 && digits % 100 < 60 && digits <= 2400)
            .then(|| value::clock((digits / 100 * 60 + digits % 100) % 1440))
            .flatten()
    };
    read(from).zip(read(to)).ok_or_else(refused)
}

/// A moment in IST from minutes since 1970 in UTC.
fn moment(minutes: i64) -> Option<Moment> {
    let local = minutes.checked_add(IST)?;
    let epoch = Date::from_calendar_date(1970, Month::January, 1).ok()?;
    let date = epoch.checked_add(time::Duration::days(local.div_euclid(DAY)))?;
    let clock = u32::try_from(local.rem_euclid(DAY)).ok()?;
    let day =
        date.year() * 10_000 + i32::from(u8::from(date.month())) * 100 + i32::from(date.day());
    let time = clock / 60 * 100 + clock % 60;
    Some(Moment::At(
        Box::new(num(f64::from(day))),
        Box::new(num(f64::from(time))),
    ))
}

/// Minutes since 1970 in UTC of a date as people write it in Pine:
/// `01 Jan 2020 09:15 +0530`, `2020-01-01T09:15` and the like. Without a zone
/// Pine takes UTC.
fn read_date(text: &str) -> Option<i64> {
    let spaced = text.replace(['T', ','], " ").replace("GM ", "GMT");
    let (mut year, mut month, mut day) = (None, None, None);
    let mut clock = Time::MIDNIGHT;
    let mut ahead = 0_i64;
    let two = |part: &str| part.parse::<u8>().ok();
    for part in spaced.split_whitespace() {
        let part = part.trim_end_matches('Z');
        let zone = part.trim_start_matches("GMT").trim_start_matches("UTC");
        if part.is_empty() {
            continue;
        }
        if zone.is_empty() {
            continue;
        }
        if zone.starts_with(['+', '-']) && day.is_some() {
            ahead = read_offset(zone)?;
        } else if part.contains(':') {
            // The offset may follow at once, as in 09:15+05:30.
            let end = part.find(['+', '-']).unwrap_or(part.len());
            if end < part.len() {
                ahead = read_offset(&part[end..])?;
            }
            let mut pieces = part[..end].split(':');
            let (hour, minute) = (two(pieces.next()?)?, two(pieces.next()?)?);
            clock = Time::from_hms(hour, minute, 0).ok()?;
        } else if part.matches('-').count() == 2 {
            let mut pieces = part.split('-');
            year = pieces.next()?.parse::<i32>().ok();
            month = Month::try_from(two(pieces.next()?)?).ok();
            day = Some(two(pieces.next()?)?);
        } else if let Some(named) = month_named(part) {
            month = Some(named);
        } else if part.len() == 4 {
            year = part.parse::<i32>().ok();
        } else {
            day = Some(two(part)?);
        }
    }
    let date = Date::from_calendar_date(year?, month?, day?).ok()?;
    let seconds = PrimitiveDateTime::new(date, clock)
        .assume_utc()
        .unix_timestamp();
    Some(seconds.div_euclid(60) - ahead)
}

fn month_named(word: &str) -> Option<Month> {
    let start = word.get(..3)?.to_ascii_lowercase();
    let names = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let index = names.iter().position(|name| *name == start)?;
    Month::try_from(u8::try_from(index + 1).ok()?).ok()
}

/// Minutes ahead of UTC: `+0530`, `-05:00` or `+0`.
fn read_offset(text: &str) -> Option<i64> {
    let sign = if text.starts_with('-') { -1 } else { 1 };
    let digits = text.trim_start_matches(['+', '-']).replace(':', "");
    let number: i64 = digits.parse().ok()?;
    let minutes = if digits.len() > 2 {
        number / 100 * 60 + number % 100
    } else {
        number * 60
    };
    (minutes < DAY).then_some(sign * minutes)
}
