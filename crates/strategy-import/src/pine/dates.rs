//! Dates, sessions and the hours of the day. FlintTrade's times are in IST,
//! and another city's are worked out from them.

use flinttrade_strategy::file::{CompareOp, Expr, MathOp, Setting, SettingKind};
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
        let mut zone = INDIA;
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
            let named = Val::Expr(values.remove(0));
            zone = self.zone(Some(named))?;
        }
        if !(3..=6).contains(&values.len()) || !values.iter().all(|value| self.is_fixed(value)) {
            return Err("it works out a date that changes from candle to candle".to_owned());
        }
        if zone != INDIA {
            let mut plain = [0_i64; 6];
            for (value, plain) in values.iter().zip(&mut plain) {
                let Expr::Number(value) = value else {
                    return Err("it sets a date in another city's time from settings".to_owned());
                };
                #[allow(clippy::cast_possible_truncation)] // parts of a date
                let whole = *value as i64;
                *plain = whole;
            }
            return moment_in(zone, plain).ok_or_else(|| "its date is out of range".to_owned());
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
        let zone = given.take("timezone");
        let zone = self.zone(zone)?;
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
                Ok(Val::Session(if zone == INDIA {
                    in_session(from, to)
                } else {
                    self.in_session_there(zone, &from, &to)?
                }))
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

    /// The time zone a call names; India's when it names none.
    pub fn zone(&mut self, zone: Option<Val>) -> Read<Zone> {
        let text = match zone {
            None => return Ok(INDIA),
            Some(Val::Expr(Expr::Text(text))) => text,
            Some(Val::Expr(Expr::Name(setting))) => {
                let choice = |s: &&Setting| s.name == *setting;
                let found = self.file.settings.iter().find(choice).map(|s| &s.kind);
                let Some(SettingKind::Choice { value, .. }) = found else {
                    return Err("it uses a time zone that changes".to_owned());
                };
                let text = value.clone();
                self.spent.insert(setting);
                self.note(format!(
                    "its time zone stays {text}; it can be changed in the code, not as a setting"
                ));
                text
            }
            Some(_) => return Err("it uses a time zone that changes".to_owned()),
        };
        zone_named(&text)
            .ok_or_else(|| format!("it uses the time in {text}, which FlintTrade does not know"))
    }

    /// Minutes since midnight in `zone` when the candle opened.
    pub fn minute_of_day(&mut self, zone: Zone) -> Expr {
        let here = add(mul(name("hour"), num(60.0)), name("minute"));
        if zone == INDIA {
            return here;
        }
        #[allow(clippy::cast_precision_loss)] // less than a day
        let mut ahead = num((zone.ahead - IST) as f64);
        if let Some(summer) = zone.summer {
            self.note("on the day a city's clocks change, it changes at midnight in India");
            // The day of the month of the last Sunday up to today.
            let back = value::math(MathOp::Remainder, name("weekday"), num(7.0));
            let sunday = value::sub(name("day_of_month"), back);
            let is = |op, month| value::compare(op, name("month"), num(month));
            let [(from, first), (to, last)] = summer;
            let is_on = value::either(
                value::both(is(CompareOp::Above, from), is(CompareOp::Below, to)),
                value::either(
                    value::both(
                        is(CompareOp::Equal, from),
                        value::compare(CompareOp::AtLeast, sunday.clone(), num(first)),
                    ),
                    value::both(is(CompareOp::Equal, to), value::below(sunday, num(last))),
                ),
            );
            ahead = add(ahead, value::choose(is_on, num(60.0), num(0.0)));
        }
        let there = value::math(MathOp::Remainder, add(here, ahead), num(1440.0));
        self.helper("minute_there", there)
    }

    /// Whether the candle opened between two clock times of another zone.
    fn in_session_there(&mut self, zone: Zone, from: &Expr, to: &Expr) -> Read<Expr> {
        let mut minutes = |clock: &Expr| match clock {
            Expr::Clock(clock) => Ok(f64::from(clock.minutes())),
            Expr::Name(setting) => {
                let same = |s: &&Setting| s.name == *setting;
                let found = self.file.settings.iter().find(same).map(|s| &s.kind);
                let Some(SettingKind::Clock { value }) = found else {
                    return Err("it uses a session that changes".to_owned());
                };
                let minutes = f64::from(value.minutes());
                self.spent.insert(setting.clone());
                Ok(minutes)
            }
            _ => Err("it uses a session that changes".to_owned()),
        };
        let (start, end) = (minutes(from)?, minutes(to)?);
        if matches!(from, Expr::Name(_)) {
            self.note("its hours can be changed in the code, not as a setting");
        }
        let now = self.minute_of_day(zone);
        let after = value::compare(CompareOp::AtLeast, now.clone(), num(start));
        let until = value::below(now, num(end));
        Ok(if start == end {
            Expr::Truth(true)
        } else if start > end {
            value::either(after, until)
        } else {
            value::both(after, until)
        })
    }
}

/// A place's time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Zone {
    /// Minutes ahead of UTC in winter.
    ahead: i64,
    /// When its clocks are an hour ahead: from the first month's Sunday on or
    /// after this day to the second's.
    summer: Option<[(f64, f64); 2]>,
}

pub const INDIA: Zone = Zone {
    ahead: IST,
    summer: None,
};

fn zone_named(text: &str) -> Option<Zone> {
    const AMERICA: Option<[(f64, f64); 2]> = Some([(3.0, 8.0), (11.0, 1.0)]);
    const EUROPE: Option<[(f64, f64); 2]> = Some([(3.0, 25.0), (10.0, 25.0)]);
    let (ahead, summer) = match text {
        "" | "Asia/Kolkata" | "Asia/Calcutta" => return Some(INDIA),
        "UTC" | "GMT" | "Etc/UTC" | "Etc/GMT" => (0, None),
        "America/New_York" | "US/Eastern" | "America/Toronto" => (-300, AMERICA),
        "America/Chicago" | "US/Central" => (-360, AMERICA),
        "America/Denver" | "US/Mountain" => (-420, AMERICA),
        "America/Los_Angeles" | "US/Pacific" | "America/Vancouver" => (-480, AMERICA),
        "America/Sao_Paulo" => (-180, None),
        "Europe/London" | "Europe/Lisbon" | "Europe/Dublin" => (0, EUROPE),
        "Europe/Berlin" | "Europe/Paris" | "Europe/Amsterdam" | "Europe/Madrid" | "Europe/Rome"
        | "Europe/Zurich" | "Europe/Vienna" | "Europe/Brussels" | "Europe/Stockholm"
        | "Europe/Oslo" | "Europe/Copenhagen" | "Europe/Warsaw" | "Europe/Prague"
        | "Europe/Budapest" => (60, EUROPE),
        "Europe/Athens" | "Europe/Helsinki" | "Europe/Bucharest" | "Europe/Kiev" => (120, EUROPE),
        "Europe/Moscow" | "Europe/Istanbul" | "Asia/Riyadh" => (180, None),
        "Asia/Dubai" => (240, None),
        "Asia/Karachi" => (300, None),
        "Asia/Dhaka" => (360, None),
        "Asia/Bangkok" | "Asia/Jakarta" | "Asia/Ho_Chi_Minh" => (420, None),
        "Asia/Singapore" | "Asia/Hong_Kong" | "Asia/Shanghai" | "Asia/Taipei"
        | "Asia/Kuala_Lumpur" | "Asia/Manila" | "Australia/Perth" => (480, None),
        "Asia/Tokyo" | "Asia/Seoul" => (540, None),
        text => {
            let offset = text
                .strip_prefix("GMT")
                .or_else(|| text.strip_prefix("UTC"))?;
            if !offset.starts_with(['+', '-']) {
                return None;
            }
            (read_offset(offset)?, None)
        }
    };
    Some(Zone { ahead, summer })
}

impl Zone {
    /// Minutes ahead of UTC on a written date.
    fn ahead_on(self, date: Date) -> i64 {
        let Some([(from, first), (to, last)]) = self.summer else {
            return self.ahead;
        };
        let month = f64::from(u8::from(date.month()));
        let back = f64::from(date.weekday().number_days_from_sunday());
        let sunday = f64::from(date.day()) - back;
        let is_summer = month > from && month < to
            || month == from && sunday >= first
            || month == to && sunday < last;
        self.ahead + if is_summer { 60 } else { 0 }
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

/// A moment in IST from a date and time in another zone.
fn moment_in(zone: Zone, [year, month, day, hour, minute, _]: [i64; 6]) -> Option<Moment> {
    let month = Month::try_from(u8::try_from(month).ok()?).ok()?;
    let year = i32::try_from(year).ok()?;
    let date = Date::from_calendar_date(year, month, u8::try_from(day).ok()?).ok()?;
    let days = PrimitiveDateTime::new(date, Time::MIDNIGHT)
        .assume_utc()
        .unix_timestamp()
        / 60;
    moment(days + hour * 60 + minute - zone.ahead_on(date))
}

/// Milliseconds since 1970 in UTC of a moment in IST, as Pine counts.
pub fn millis(date: f64, time: f64) -> Option<Expr> {
    #[allow(clippy::cast_possible_truncation)] // eight digits and four
    let (date, time) = (date as i64, time as i64);
    let month = Month::try_from(u8::try_from(date / 100 % 100).ok()?).ok()?;
    let year = i32::try_from(date / 10_000).ok()?;
    let day = Date::from_calendar_date(year, month, u8::try_from(date % 100).ok()?).ok()?;
    let start = PrimitiveDateTime::new(day, Time::MIDNIGHT)
        .assume_utc()
        .unix_timestamp();
    let seconds = start + (time / 100 * 60 + time % 100 - IST) * 60;
    #[allow(clippy::cast_precision_loss)] // far below 2^53
    Some(num((seconds * 1000) as f64))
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
    // A T stands between a date and its time, where one may also stand a colon.
    let bytes = text.as_bytes();
    let digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    let spaced: String = text
        .char_indices()
        .map(|(at, c)| match c {
            ',' => ' ',
            'T' if at > 0 && digit(at - 1) && digit(at + 1) => ' ',
            ':' if at == 10 && text[..at].matches('-').count() == 2 => ' ',
            c => c,
        })
        .collect();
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
            let parts = [pieces.next()?, pieces.next()?, pieces.next()?];
            let [written, middle, last] = if parts[2].len() == 4 {
                // Day and month, or the other way round: only known when
                // they are the same.
                if parts[0] != parts[1] {
                    return None;
                }
                [parts[2], parts[1], parts[0]]
            } else {
                parts
            };
            year = written.parse::<i32>().ok();
            month = Month::try_from(two(middle)?).ok();
            day = Some(two(last)?);
        } else if let Some(named) = month_named(part) {
            month = Some(named);
        } else if part.len() == 4 {
            year = part.parse::<i32>().ok();
        } else if day.is_some() && month.is_none() {
            // Day and month, or the other way round: only the same when
            // they are.
            let second = two(part)?;
            if day != Some(second) {
                return None;
            }
            month = Month::try_from(second).ok();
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
