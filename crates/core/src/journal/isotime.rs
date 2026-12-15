//! Python's `datetime` text forms, so the journal's stored times read and
//! write as they did.
//!
//! [`fromisoformat`] follows CPython 3.14's C reader byte for byte (it reads
//! the UTF-8 bytes, so the date-time separator may be any one character),
//! [`isoformat`] writes what `datetime.isoformat()` writes, and
//! [`from_timestamp_ist`] is `datetime.fromtimestamp(t, IST)` with its
//! errors. A time without an offset is "naive": the journal reads those as
//! IST (see [`assume_ist`]).

use serde::{Deserialize, Serialize};

use super::Raise;

/// IST's offset in microseconds.
pub const IST_OFFSET_US: i64 = 19_800_000_000;

/// A Python `datetime` with a fixed offset (or none).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PyDateTime {
    /// Year, 1 to 9999.
    pub year: i32,
    /// Month, 1 to 12.
    pub month: u8,
    /// Day of the month.
    pub day: u8,
    /// Hour, 0 to 23.
    pub hour: u8,
    /// Minute, 0 to 59.
    pub minute: u8,
    /// Second, 0 to 59.
    pub second: u8,
    /// Microsecond, 0 to 999 999.
    pub microsecond: u32,
    /// The UTC offset in microseconds; `None` for a naive time.
    pub offset_us: Option<i64>,
}

impl PyDateTime {
    /// The same wall-clock time, with `offset_us` when it had none.
    #[must_use]
    pub const fn or_offset(self, offset_us: i64) -> Self {
        match self.offset_us {
            Some(_) => self,
            None => Self {
                offset_us: Some(offset_us),
                ..self
            },
        }
    }

    /// `date.isoformat()` of the wall-clock date.
    #[must_use]
    pub fn date_text(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// `weekday()` of the wall-clock date: 0 for Monday to 6 for Sunday.
    #[must_use]
    pub fn weekday(&self) -> u8 {
        let days = days_from_civil(i64::from(self.year), self.month, self.day);
        // 1970-01-01 was a Thursday (3).
        u8::try_from((days + 3).rem_euclid(7)).unwrap_or(0)
    }
}

/// A naive time read as IST; a time with an offset keeps it.
#[must_use]
pub const fn assume_ist(time: PyDateTime) -> PyDateTime {
    time.or_offset(IST_OFFSET_US)
}

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i64, month: u8) -> u8 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1970-01-01 to a proleptic Gregorian date.
fn days_from_civil(year: i64, month: u8, day: u8) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The proleptic Gregorian date `days` after 1970-01-01.
fn civil_from_days(days: i64) -> (i64, u8, u8) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = u8::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let month = u8::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

// ---------------------------------------------------------------------------
// fromisoformat
// ---------------------------------------------------------------------------

/// The byte at `i`, or NUL past the end, as the C reader sees its string.
fn at(bytes: &[u8], i: usize) -> u8 {
    bytes.get(i).copied().unwrap_or(0)
}

/// `count` ASCII digits from `*pos`, as one number; `None` if any is not a digit.
fn digits(bytes: &[u8], pos: &mut usize, count: usize) -> Option<i64> {
    let mut value = 0_i64;
    for _ in 0..count {
        let c = at(bytes, *pos);
        if !c.is_ascii_digit() {
            return None;
        }
        value = value * 10 + i64::from(c - b'0');
        *pos += 1;
    }
    Some(value)
}

/// Where the date ends: 7, 8 or 10, as CPython guesses from the form.
fn separator_location(bytes: &[u8]) -> usize {
    let len = bytes.len();
    if len == 7 {
        return 7;
    }
    if at(bytes, 4) == b'-' {
        if at(bytes, 5) == b'W' {
            if len < 8 {
                return usize::MAX;
            }
            if len > 8 && at(bytes, 8) == b'-' {
                if len == 9 {
                    return usize::MAX;
                }
                if len > 10 && at(bytes, 10).is_ascii_digit() {
                    return 8;
                }
                return 10;
            }
            return 8;
        }
        return 10;
    }
    if at(bytes, 4) == b'W' {
        let mut idx = 7;
        while idx < len && at(bytes, idx).is_ascii_digit() {
            idx += 1;
        }
        if idx < 9 {
            return idx;
        }
        return if idx % 2 == 0 { 7 } else { 8 };
    }
    8
}

/// The date before the separator: `YYYY-MM-DD`, `YYYYMMDD` or an ISO week date.
fn parse_date(bytes: &[u8], len: usize) -> Option<(i64, u8, u8)> {
    let mut p = 0;
    let year = digits(bytes, &mut p, 4)?;
    let uses_separator = at(bytes, p) == b'-';
    if uses_separator {
        p += 1;
    }
    if at(bytes, p) == b'W' {
        p += 1;
        let week = digits(bytes, &mut p, 2)?;
        let weekday = if p < len {
            if uses_separator {
                if at(bytes, p) != b'-' {
                    return None;
                }
                p += 1;
            }
            digits(bytes, &mut p, 1)?
        } else {
            1
        };
        return iso_to_ymd(year, week, weekday);
    }
    let month = digits(bytes, &mut p, 2)?;
    if uses_separator {
        if at(bytes, p) != b'-' {
            return None;
        }
        p += 1;
    }
    let day = digits(bytes, &mut p, 2)?;
    Some((year, u8::try_from(month).ok()?, u8::try_from(day).ok()?))
}

fn iso_to_ymd(year: i64, week: i64, weekday: i64) -> Option<(i64, u8, u8)> {
    if !(1..=9999).contains(&year) {
        return None;
    }
    if week <= 0 || week >= 53 {
        let first = (days_from_civil(year, 1, 1) + 3).rem_euclid(7);
        if !(week == 53 && (first == 3 || (first == 2 && is_leap(year)))) {
            return None;
        }
    }
    if !(1..=7).contains(&weekday) {
        return None;
    }
    // The Monday of week 1 is the Monday on or before 4 January.
    let jan4 = days_from_civil(year, 1, 4);
    let week1_monday = jan4 - (jan4 + 3).rem_euclid(7);
    Some(civil_from_days(week1_monday + (week - 1) * 7 + weekday - 1))
}

/// `[HH[:MM[:SS[.ffffff]]]]` from `start` up to `end`: `Ok(true)` when
/// something follows that is not the end of the text.
fn parse_hh_mm_ss_ff(
    bytes: &[u8],
    start: usize,
    end: usize,
    out: &mut [i64; 4],
) -> Result<bool, ()> {
    *out = [0; 4];
    let mut p = start;
    let mut has_separator = true;
    for (i, slot) in out.iter_mut().take(3).enumerate() {
        *slot = digits(bytes, &mut p, 2).ok_or(())?;
        let c = at(bytes, p);
        p += 1;
        if i == 0 {
            has_separator = c == b':';
        }
        if p >= end {
            return Ok(c != 0);
        } else if has_separator && c == b':' {
            if i == 2 {
                return Err(());
            }
        } else if c == b'.' || c == b',' {
            if i < 2 {
                return Err(());
            }
            break;
        } else if !has_separator {
            p -= 1;
        } else {
            return Err(());
        }
    }
    let remains = end.saturating_sub(p);
    let count = remains.min(6);
    let mut micro = digits(bytes, &mut p, count).ok_or(())?;
    if count < 6 {
        micro *= 10_i64.pow(u32::try_from(6 - count).unwrap_or(0));
    }
    out[3] = micro;
    while at(bytes, p).is_ascii_digit() {
        p += 1;
    }
    Ok(at(bytes, p) != 0)
}

/// The time after the separator: `(hour, minute, second, microsecond,
/// offset in microseconds)`.
fn parse_time(bytes: &[u8], start: usize) -> Option<([i64; 4], Option<i64>)> {
    let end = bytes.len();
    let mut tz = start;
    loop {
        let c = at(bytes, tz);
        if c == b'Z' || c == b'+' || c == b'-' {
            break;
        }
        tz += 1;
        if tz >= end {
            break;
        }
    }
    let mut time = [0; 4];
    let rv = parse_hh_mm_ss_ff(bytes, start, tz, &mut time).ok()?;
    if tz >= end {
        return (!rv).then_some((time, None));
    }
    if at(bytes, tz) == b'Z' {
        return (at(bytes, tz + 1) == 0).then_some((time, Some(0)));
    }
    let sign = if at(bytes, tz) == b'-' { -1 } else { 1 };
    let mut offset = [0; 4];
    let rv = parse_hh_mm_ss_ff(bytes, tz + 1, end, &mut offset).ok()?;
    if rv {
        return None;
    }
    let seconds = sign * (offset[0] * 3600 + offset[1] * 60 + offset[2]);
    let offset_us = if seconds == 0 {
        0
    } else {
        seconds * 1_000_000 + sign * offset[3]
    };
    // timezone() takes offsets strictly inside a day.
    (offset_us.abs() < 86_400_000_000).then_some((time, Some(offset_us)))
}

/// Python's `datetime.fromisoformat(text)`; `None` where it raises
/// `ValueError`.
#[must_use]
pub fn fromisoformat(text: &str) -> Option<PyDateTime> {
    if text.chars().count() < 7 {
        return None;
    }
    let bytes = text.as_bytes();
    let separator = separator_location(bytes);
    if separator == usize::MAX {
        return None;
    }
    let (year, month, day) = parse_date(bytes, separator)?;
    let mut time = [0; 4];
    let mut offset_us = None;
    if bytes.len() > separator {
        let width = match at(bytes, separator) {
            c if c & 0x80 == 0 => 1,
            c if c & 0xf0 == 0xe0 => 3,
            c if c & 0xf0 == 0xf0 => 4,
            _ => 2,
        };
        let (parsed, offset) = parse_time(bytes, separator + width)?;
        time = parsed;
        offset_us = offset;
    }
    let (mut year, mut month, mut day) = (year, month, day);
    let [mut hour, minute, second, microsecond] = time;
    if hour == 24 && (1..=12).contains(&month) && day <= days_in_month(year, month) {
        if minute != 0 || second != 0 || microsecond != 0 {
            return None;
        }
        hour = 0;
        day += 1;
        if day > days_in_month(year, month) {
            day = 1;
            month += 1;
            if month > 12 {
                month = 1;
                year += 1;
            }
        }
    }
    build(
        year,
        month,
        day,
        [hour, minute, second, microsecond],
        offset_us,
    )
}

fn build(
    year: i64,
    month: u8,
    day: u8,
    [hour, minute, second, microsecond]: [i64; 4],
    offset_us: Option<i64>,
) -> Option<PyDateTime> {
    if !(1..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || !(0..24).contains(&hour)
        || !(0..60).contains(&minute)
        || !(0..60).contains(&second)
        || !(0..1_000_000).contains(&microsecond)
    {
        return None;
    }
    Some(PyDateTime {
        year: i32::try_from(year).ok()?,
        month,
        day,
        hour: u8::try_from(hour).ok()?,
        minute: u8::try_from(minute).ok()?,
        second: u8::try_from(second).ok()?,
        microsecond: u32::try_from(microsecond).ok()?,
        offset_us,
    })
}

// ---------------------------------------------------------------------------
// isoformat
// ---------------------------------------------------------------------------

/// Python's `datetime.isoformat()`: microseconds only when not zero, and
/// the offset as `+HH:MM`, with seconds and microseconds when it has them.
#[must_use]
pub fn isoformat(time: &PyDateTime) -> String {
    let mut out = format!(
        "{}T{:02}:{:02}:{:02}",
        time.date_text(),
        time.hour,
        time.minute,
        time.second
    );
    if time.microsecond != 0 {
        out.push_str(&format!(".{:06}", time.microsecond));
    }
    if let Some(offset) = time.offset_us {
        out.push(if offset < 0 { '-' } else { '+' });
        let magnitude = offset.unsigned_abs();
        let micro = magnitude % 1_000_000;
        let seconds = magnitude / 1_000_000;
        out.push_str(&format!("{:02}:{:02}", seconds / 3600, seconds / 60 % 60));
        if seconds % 60 != 0 || micro != 0 {
            out.push_str(&format!(":{:02}", seconds % 60));
            if micro != 0 {
                out.push_str(&format!(".{micro:06}"));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// fromtimestamp
// ---------------------------------------------------------------------------

/// A timestamp as Python holds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Timestamp<'a> {
    /// An int (a bool counts), as decimal text.
    Int(&'a str),
    /// A float.
    Float(f64),
}

/// Python's half-even rounding of a double to a whole number.
fn round_half_even(x: f64) -> f64 {
    let rounded = x.round();
    if (x - rounded).abs() == 0.5 {
        2.0 * (x / 2.0).round()
    } else {
        rounded
    }
}

/// Python's `datetime.fromtimestamp(t, IST)`.
///
/// # Errors
///
/// [`Raise::Value`] for NaN or a UTC year outside 1 to 9999,
/// [`Raise::Overflow`] past `time_t` or past 9999-12-31 in IST,
/// [`Raise::Os`] for a year the C library cannot hold.
#[allow(clippy::cast_possible_truncation)] // whole numbers checked to be in i64 range
pub fn from_timestamp_ist(timestamp: Timestamp<'_>) -> Result<PyDateTime, Raise> {
    const TIME_T_LIMIT: f64 = 9_223_372_036_854_775_808.0; // 2**63
    let (mut seconds, mut micro) = match timestamp {
        Timestamp::Int(text) => (text.parse::<i64>().map_err(|_| Raise::Overflow)?, 0_i64),
        Timestamp::Float(f) => {
            if f.is_nan() {
                return Err(Raise::Value);
            }
            let whole = f.trunc();
            if !(-TIME_T_LIMIT..TIME_T_LIMIT).contains(&whole) {
                return Err(Raise::Overflow);
            }
            let fraction = round_half_even((f - whole) * 1e6);
            (whole as i64, fraction as i64)
        }
    };
    if micro >= 1_000_000 {
        micro -= 1_000_000;
        seconds += 1;
    } else if micro < 0 {
        micro += 1_000_000;
        seconds -= 1;
    }
    let days = seconds.div_euclid(86_400);
    let (year, _, _) = civil_from_days(days);
    if i32::try_from(year - 1900).is_err() {
        return Err(Raise::Os);
    }
    if !(1..=9999).contains(&year) {
        return Err(Raise::Value);
    }
    let local = seconds + IST_OFFSET_US / 1_000_000;
    let local_days = local.div_euclid(86_400);
    let (year, month, day) = civil_from_days(local_days);
    if year > 9999 {
        return Err(Raise::Overflow);
    }
    let in_day = local.rem_euclid(86_400);
    build(
        year,
        month,
        day,
        [in_day / 3600, in_day / 60 % 60, in_day % 60, micro],
        Some(IST_OFFSET_US),
    )
    .ok_or(Raise::Value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_python_forms() {
        let t = fromisoformat("2026-04-07T10:00:00.5+05:30").unwrap();
        assert_eq!(isoformat(&t), "2026-04-07T10:00:00.500000+05:30");
        assert_eq!(t.weekday(), 1);
        assert!(fromisoformat("2026-04-07T24:00:01").is_none());
        let midnight = fromisoformat("2026-12-31T24:00").unwrap();
        assert_eq!(isoformat(&midnight), "2027-01-01T00:00:00");
    }

    #[test]
    fn timestamps_round_half_even() {
        let t = from_timestamp_ist(Timestamp::Float(1.5e-6)).unwrap();
        assert_eq!(t.microsecond, 2);
        assert_eq!(
            from_timestamp_ist(Timestamp::Float(1e20)),
            Err(Raise::Overflow)
        );
        assert_eq!(
            from_timestamp_ist(Timestamp::Int("253402300000")),
            Err(Raise::Overflow)
        );
    }
}
