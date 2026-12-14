//! Reading timestamps, and where a bar starts and ends.
//!
//! A timestamp reaches FlintTrade as an epoch number in seconds,
//! milliseconds, microseconds or nanoseconds, or as ISO 8601 text with or
//! without a zone. Both readers here land on an [`IstDateTime`], refuse
//! anything outside 2000-01-01T00:00Z to 2100-01-01T00:00Z, and treat text
//! without a zone as the IST wall clock that Indian brokers publish.

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use time::{Date, Duration, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

use super::fault_enum;
use crate::codes::UnknownCode;
use crate::ist::{IST, IstDateTime};

fault_enum! {
    /// Why a timestamp could not be read.
    TimeFault, "time_fault" {
        /// Not an epoch number, and not an ISO 8601 calendar date with an
        /// optional time and zone; or NaN or infinite.
        Unreadable => "unreadable",
        /// Readable, but before 2000-01-01T00:00Z or after
        /// 2100-01-01T00:00Z: almost always the wrong epoch unit.
        OutOfRange => "out_of_range",
    }
}

/// The earliest readable instant, 2000-01-01T00:00Z, in Unix seconds.
pub const EARLIEST_UNIX_SECONDS: i64 = 946_684_800;
/// The latest readable instant, 2100-01-01T00:00Z, in Unix seconds.
pub const LATEST_UNIX_SECONDS: i64 = 4_102_444_800;
/// Longer text is refused unread.
const MAX_TEXT_CHARS: usize = 64;

const NANOS_PER_SECOND: i128 = 1_000_000_000;

/// The moment `micros` microseconds after the Unix epoch, in IST.
///
/// Returns `None` outside the range the `time` crate supports.
#[must_use]
pub fn from_unix_micros(micros: i64) -> Option<IstDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(micros) * 1_000)
        .ok()
        .map(IstDateTime::from_offset)
}

/// Microseconds since the Unix epoch, rounded down.
#[must_use]
pub fn unix_micros(moment: IstDateTime) -> i64 {
    let micros = moment.as_offset().unix_timestamp_nanos().div_euclid(1_000);
    // Every moment the time crate supports fits.
    i64::try_from(micros).unwrap_or(i64::MAX)
}

fn in_range(moment: OffsetDateTime) -> Result<IstDateTime, TimeFault> {
    let nanos = moment.unix_timestamp_nanos();
    let earliest = i128::from(EARLIEST_UNIX_SECONDS) * NANOS_PER_SECOND;
    let latest = i128::from(LATEST_UNIX_SECONDS) * NANOS_PER_SECOND;
    if (earliest..=latest).contains(&nanos) {
        Ok(IstDateTime::from_offset(moment))
    } else {
        Err(TimeFault::OutOfRange)
    }
}

/// Reads an epoch number, choosing its unit by size.
///
/// At least 10^17 is nanoseconds, at least 10^14 microseconds, at least
/// 10^11 milliseconds, and anything smaller seconds. Inside the readable
/// range these never overlap: seconds stop at 4.1 x 10^9 and milliseconds
/// start at 9.5 x 10^11.
///
/// # Errors
///
/// [`TimeFault::OutOfRange`] outside 2000 to 2100, including zero and
/// negative numbers.
pub fn instant_from_epoch(epoch: Decimal) -> Result<IstDateTime, TimeFault> {
    let magnitude = epoch.abs();
    let divisor: i64 = if magnitude >= Decimal::from(100_000_000_000_000_000_i64) {
        1_000_000_000
    } else if magnitude >= Decimal::from(100_000_000_000_000_i64) {
        1_000_000
    } else if magnitude >= Decimal::from(100_000_000_000_i64) {
        1_000
    } else {
        1
    };
    let seconds = epoch / Decimal::from(divisor);
    if seconds < Decimal::from(EARLIEST_UNIX_SECONDS)
        || seconds > Decimal::from(LATEST_UNIX_SECONDS)
    {
        return Err(TimeFault::OutOfRange);
    }
    let nanos = (seconds * Decimal::from(1_000_000_000_i64))
        .trunc()
        .to_i128()
        .ok_or(TimeFault::OutOfRange)?;
    let moment =
        OffsetDateTime::from_unix_timestamp_nanos(nanos).map_err(|_| TimeFault::OutOfRange)?;
    in_range(moment)
}

/// Reads a timestamp written as text.
///
/// Surrounding whitespace is ignored. A plain number is an epoch, read as
/// [`instant_from_epoch`] reads it. Otherwise the text must be an ISO 8601
/// calendar date, `YYYY-MM-DD`, optionally followed by `T` or a space and
/// `HH:MM`, `HH:MM:SS` or `HH:MM:SS.fraction` (up to nine digits), and
/// optionally a zone: `Z`, `+HH`, `+HHMM` or `+HH:MM`. `24:00:00` is the
/// end of the day. A date alone is IST midnight; a time without a zone is
/// the IST wall clock.
///
/// # Errors
///
/// [`TimeFault::Unreadable`] for anything else, including text over 64
/// characters, compact (`20261207T091500`) and week (`2026-W49-1`) dates;
/// [`TimeFault::OutOfRange`] outside 2000 to 2100.
pub fn parse_instant(text: &str) -> Result<IstDateTime, TimeFault> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > MAX_TEXT_CHARS {
        return Err(TimeFault::Unreadable);
    }
    if let Some(epoch) = parse_number(text) {
        return instant_from_epoch(epoch);
    }
    parse_iso(text)
        .ok_or(TimeFault::Unreadable)
        .and_then(in_range)
}

/// A plain decimal number, with an optional sign, fraction and exponent.
fn parse_number(text: &str) -> Option<Decimal> {
    let body = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], Some(&body[at + 1..])),
        None => (body, None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    if (whole.is_empty() && fraction.is_empty()) || !digits(whole) || !digits(fraction) {
        return None;
    }
    if let Some(exponent) = exponent {
        let exponent_digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        if exponent_digits.is_empty() || !digits(exponent_digits) {
            return None;
        }
        return Decimal::from_scientific(text).ok();
    }
    text.parse().ok()
}

fn number(text: &str, len: usize) -> Option<u32> {
    (text.len() == len && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

fn parse_date(text: &str) -> Option<Date> {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = i32::try_from(number(&text[..4], 4)?).ok()?;
    let month = Month::try_from(u8::try_from(number(&text[5..7], 2)?).ok()?).ok()?;
    let day = u8::try_from(number(&text[8..], 2)?).ok()?;
    Date::from_calendar_date(year, month, day).ok()
}

/// `HH:MM`, `HH:MM:SS` or `HH:MM:SS.fraction`; `true` beside the time means
/// `24:00`, the end of the day.
fn parse_time(text: &str) -> Option<(Time, bool)> {
    let (clock, fraction) = match text.split_once('.') {
        Some((clock, fraction)) => (clock, Some(fraction)),
        None => (text, None),
    };
    let mut parts = clock.split(':');
    let hour = u8::try_from(number(parts.next()?, 2)?).ok()?;
    let minute = u8::try_from(number(parts.next()?, 2)?).ok()?;
    let second = match parts.next() {
        Some(part) => u8::try_from(number(part, 2)?).ok()?,
        None if fraction.is_none() => 0,
        None => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    let nanos = match fraction {
        None => 0,
        Some(fraction) => {
            if fraction.is_empty()
                || fraction.len() > 9
                || !fraction.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let digits = u32::try_from(fraction.len()).ok()?;
            fraction.parse::<u32>().ok()? * 10_u32.pow(9 - digits)
        }
    };
    if hour == 24 {
        return (minute == 0 && second == 0 && nanos == 0).then_some((Time::MIDNIGHT, true));
    }
    Time::from_hms_nano(hour, minute, second, nanos)
        .ok()
        .map(|time| (time, false))
}

fn parse_offset(text: &str) -> Option<UtcOffset> {
    if text == "Z" || text == "z" {
        return Some(UtcOffset::UTC);
    }
    let negative = text.starts_with('-');
    let body = text.strip_prefix(['+', '-'])?;
    let (hours, minutes) = match body.len() {
        2 => (body, "00"),
        4 => (&body[..2], &body[2..]),
        5 if body.as_bytes()[2] == b':' => (&body[..2], &body[3..]),
        _ => return None,
    };
    let hours = i8::try_from(number(hours, 2)?).ok()?;
    let minutes = i8::try_from(number(minutes, 2)?).ok()?;
    if hours > 23 || minutes > 59 {
        return None;
    }
    let sign = if negative { -1 } else { 1 };
    UtcOffset::from_hms(sign * hours, sign * minutes, 0).ok()
}

fn parse_iso(text: &str) -> Option<OffsetDateTime> {
    let date = parse_date(text.get(..10)?)?;
    let rest = &text[10..];
    if rest.is_empty() {
        return Some(PrimitiveDateTime::new(date, Time::MIDNIGHT).assume_offset(IST));
    }
    let rest = rest.strip_prefix(['T', ' '])?;
    let zone_at = rest.find(['Z', 'z', '+', '-']);
    let (clock, zone) = match zone_at {
        Some(at) => (&rest[..at], Some(&rest[at..])),
        None => (rest, None),
    };
    let (time, end_of_day) = parse_time(clock)?;
    let offset = match zone {
        Some(zone) => parse_offset(zone)?,
        None => IST,
    };
    let date = if end_of_day { date.next_day()? } else { date };
    Some(PrimitiveDateTime::new(date, time).assume_offset(offset))
}

/// A bar's length, from one second to one day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BarInterval(u32);

impl BarInterval {
    /// One day: a daily bar.
    pub const DAY: Self = Self(86_400);

    /// An interval of `seconds`, from 1 to 86 400.
    #[must_use]
    pub const fn from_seconds(seconds: u32) -> Option<Self> {
        if seconds >= 1 && seconds <= Self::DAY.0 {
            Some(Self(seconds))
        } else {
            None
        }
    }

    /// Reads an interval code as FlintTrade writes them: `<n>m` minutes,
    /// `<n>h` hours, and `D` or `1d` for a day. Letters are lower case, except
    /// `D`, because an upper-case `M` can mean a month.
    ///
    /// # Errors
    ///
    /// [`UnknownCode`] for anything else, and for anything longer than a day.
    pub fn from_code(code: &str) -> Result<Self, UnknownCode> {
        let unknown = || UnknownCode {
            kind: "bar_interval",
            value: code.to_owned(),
        };
        if code == "D" || code == "1d" {
            return Ok(Self::DAY);
        }
        let (count, unit) = code.split_at(code.len().saturating_sub(1));
        let scale = match unit {
            "m" => 60,
            "h" => 3_600,
            _ => return Err(unknown()),
        };
        if count.is_empty() || count.starts_with('0') || !count.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(unknown());
        }
        count
            .parse::<u32>()
            .ok()
            .and_then(|count| count.checked_mul(scale))
            .and_then(Self::from_seconds)
            .ok_or_else(unknown)
    }

    /// The length in seconds.
    #[must_use]
    pub const fn seconds(self) -> u32 {
        self.0
    }

    /// The length as a duration.
    #[must_use]
    pub fn duration(self) -> Duration {
        Duration::seconds(i64::from(self.0))
    }

    /// Whether this is a daily bar, labelled by its date.
    #[must_use]
    pub const fn is_daily(self) -> bool {
        self.0 == Self::DAY.0
    }
}

/// The grid point at or before `at`: the session open on `at`'s IST date
/// plus a whole number of intervals, which may be negative.
fn grid_floor(at: IstDateTime, interval: BarInterval, session_open: Time) -> IstDateTime {
    let anchor = IstDateTime::new(at.date(), session_open);
    let step = i128::from(interval.seconds()) * NANOS_PER_SECOND;
    let elapsed = (at.as_offset() - anchor.as_offset()).whole_nanoseconds();
    // Within one day, so this fits in an i64 of nanoseconds.
    let offset = i64::try_from(elapsed.div_euclid(step) * step).unwrap_or(0);
    IstDateTime::from_offset(anchor.as_offset() + Duration::nanoseconds(offset))
}

/// The open of the bar that `at` falls in.
///
/// Intraday bars open on a grid that starts at `session_open` on `at`'s IST
/// date and steps by `interval`, before and after the session open alike.
/// No bar crosses IST midnight: the first bar of a day opens at midnight
/// and runs to the first grid point, and the grid starts afresh each day,
/// so an interval that does not divide the day (75 minutes, say) still
/// lines up with every session open. A daily bar opens at IST midnight of
/// `at`'s date.
#[must_use]
pub fn bar_open(at: IstDateTime, interval: BarInterval, session_open: Time) -> IstDateTime {
    let midnight = IstDateTime::new(at.date(), Time::MIDNIGHT);
    if interval.is_daily() {
        return midnight;
    }
    grid_floor(at, interval, session_open).max(midnight)
}

/// The end of the bar that opened at `open`, which covers `[open, end)`.
///
/// It is the earliest of the next grid point (see [`bar_open`]), the next
/// IST midnight, and `session_close`. Pass the close of the session the bar
/// opened in, or `None` for a market open around the clock; a close at or
/// before `open` is ignored. A daily bar therefore ends at its date's
/// session close.
#[must_use]
pub fn bar_end(
    open: IstDateTime,
    interval: BarInterval,
    session_open: Time,
    session_close: Option<IstDateTime>,
) -> IstDateTime {
    let next_midnight = IstDateTime::new(
        open.date().next_day().unwrap_or(open.date()),
        Time::MIDNIGHT,
    );
    let end = if interval.is_daily() {
        next_midnight
    } else {
        let next_grid = grid_floor(open, interval, session_open).as_offset() + interval.duration();
        IstDateTime::from_offset(next_grid).min(next_midnight)
    };
    match session_close {
        Some(close) if close > open && close < end => close,
        _ => end,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, time};

    #[test]
    fn interval_codes() {
        assert_eq!(
            BarInterval::from_code("5m").map(BarInterval::seconds),
            Ok(300)
        );
        assert_eq!(
            BarInterval::from_code("1h").map(BarInterval::seconds),
            Ok(3_600)
        );
        assert_eq!(BarInterval::from_code("D"), Ok(BarInterval::DAY));
        assert_eq!(BarInterval::from_code("1d"), Ok(BarInterval::DAY));
        for bad in ["", "m", "0m", "05m", "5M", "1H", "2d", "25h", "5s", "-5m"] {
            assert!(BarInterval::from_code(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn grid_is_anchored_at_the_session_open() {
        let at = IstDateTime::new(date!(2026 - 12 - 07), time!(09:19:59));
        let open = bar_open(at, BarInterval::from_code("5m").unwrap(), time!(09:15));
        assert_eq!(open, IstDateTime::new(date!(2026 - 12 - 07), time!(09:15)));
        let early = IstDateTime::new(date!(2026 - 12 - 07), time!(00:10));
        let open = bar_open(early, BarInterval::from_code("1h").unwrap(), time!(09:15));
        assert_eq!(open, IstDateTime::new(date!(2026 - 12 - 07), time!(00:00)));
    }

    #[test]
    fn text_readers() {
        let expected = IstDateTime::new(date!(2026 - 12 - 07), time!(09:15));
        for text in [
            "2026-12-07 09:15",
            "2026-12-07T03:45:00Z",
            "2026-12-07T03:45:00.000000000+00",
            "2026-12-07T09:15:00+0530",
            "1796615100000",
            "1.7966151e9",
        ] {
            assert_eq!(parse_instant(text), Ok(expected), "{text}");
        }
        for text in [
            "2026-12-07T",
            "2026-12-07T09",
            "2026-12-07T09:15:",
            "2026-12-07T09:15+5:30",
            "+",
            "1e",
            ".",
            "2026-13-01",
        ] {
            assert!(parse_instant(text).is_err(), "{text}");
        }
    }
}
