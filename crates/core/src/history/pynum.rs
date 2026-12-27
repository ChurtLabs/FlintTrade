//! Python's arithmetic and text for the history store's figures: `int / int`,
//! `round(x, 1)`, `f"{x:.0f}"` and the `datetime` differences the cache and
//! the contract tracker take.

use crate::journal::isotime::PyDateTime;

/// Python's `a / b` for two ints: the quotient correctly rounded to a float
/// (ties to even), `-0.0` for `0 / -b`. `None` where Python raises
/// `ZeroDivisionError`.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn int_div(a: i64, b: i64) -> Option<f64> {
    if b == 0 {
        return None;
    }
    let negative = (a < 0) != (b < 0);
    let sign = if negative { -1.0 } else { 1.0 };
    let (n, d) = (u128::from(a.unsigned_abs()), u128::from(b.unsigned_abs()));
    if n == 0 {
        return Some(sign * 0.0);
    }
    if n < (1 << 53) && d < (1 << 53) {
        // Both exact as floats: IEEE division rounds correctly.
        return Some(sign * (n as f64 / d as f64));
    }
    let bits = |x: u128| 128 - i32::try_from(x.leading_zeros()).unwrap_or(0);
    // Scale so the quotient has 55 or 56 bits, then round to 53 with the
    // remainder as the sticky bit.
    let shift = 55 + bits(d) - bits(n);
    let (num, den, exponent) = if shift >= 0 {
        (n << shift, d, -shift)
    } else {
        (n, d << -shift, -shift)
    };
    let (quotient, remainder) = (num / den, num % den);
    let extra = bits(quotient) - 53;
    let mut mantissa = quotient >> extra;
    let rest = quotient & ((1 << extra) - 1);
    let half = 1 << (extra - 1);
    if rest > half || (rest == half && (remainder != 0 || mantissa & 1 == 1)) {
        mantissa += 1;
    }
    Some(sign * mantissa as f64 * 2_f64.powi(exponent + extra))
}

/// Python's `round(value, places)` for a float.
#[must_use]
pub fn round(value: f64, places: usize) -> f64 {
    crate::journal::money::py_round(value, places)
}

/// Python's `f"{value:.0f}"`.
#[must_use]
pub fn format_whole(value: f64) -> String {
    if value.is_nan() {
        "nan".to_owned()
    } else if value.is_infinite() {
        if value > 0.0 { "inf" } else { "-inf" }.to_owned()
    } else {
        format!("{value:.0}")
    }
}

/// `int / float` and `float / float` as Python divides: `None` where it
/// raises `ZeroDivisionError`.
#[must_use]
pub fn float_div(a: f64, b: f64) -> Option<f64> {
    (b != 0.0).then_some(a / b)
}

/// The wall clock in microseconds from 0001-01-01.
fn wall_micros(time: &PyDateTime) -> i128 {
    let day = time::Month::try_from(time.month)
        .ok()
        .and_then(|month| time::Date::from_calendar_date(time.year, month, time.day).ok())
        .map_or(0, time::Date::to_julian_day);
    let seconds = i128::from(day) * 86_400
        + i128::from(time.hour) * 3600
        + i128::from(time.minute) * 60
        + i128::from(time.second);
    seconds * 1_000_000 + i128::from(time.microsecond)
}

/// `a - b` in microseconds, as Python subtracts two `datetime`s: both naive
/// or both aware. `None` where it raises `TypeError` ("can't subtract
/// offset-naive and offset-aware datetimes").
#[must_use]
pub fn difference(a: &PyDateTime, b: &PyDateTime) -> Option<i64> {
    let diff = match (a.offset_us, b.offset_us) {
        (None, None) => wall_micros(a) - wall_micros(b),
        (Some(oa), Some(ob)) => {
            (wall_micros(a) - i128::from(oa)) - (wall_micros(b) - i128::from(ob))
        }
        _ => return None,
    };
    i64::try_from(diff).ok()
}

/// `timedelta.total_seconds()` of a difference in microseconds.
#[must_use]
pub fn total_seconds(micros: i64) -> f64 {
    int_div(micros, 1_000_000).unwrap_or(0.0)
}

/// `time + timedelta(microseconds=micros)` on the wall clock, keeping any
/// offset; `None` where Python raises `OverflowError` (past years 1 to 9999).
#[must_use]
pub fn add_micros(time: &PyDateTime, micros: i64) -> Option<PyDateTime> {
    let total = wall_micros(time) + i128::from(micros);
    let seconds = total.div_euclid(1_000_000);
    let microsecond = u32::try_from(total.rem_euclid(1_000_000)).ok()?;
    let day = i32::try_from(seconds.div_euclid(86_400)).ok()?;
    let of_day = seconds.rem_euclid(86_400);
    let date = time::Date::from_julian_day(day).ok()?;
    if !super::in_python_range(date) {
        return None;
    }
    Some(PyDateTime {
        year: date.year(),
        month: u8::from(date.month()),
        day: date.day(),
        hour: u8::try_from(of_day / 3600).ok()?,
        minute: u8::try_from(of_day % 3600 / 60).ok()?,
        second: u8::try_from(of_day % 60).ok()?,
        microsecond,
        offset_us: time.offset_us,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int_div_rounds_like_python() {
        assert_eq!(int_div(1, 3), Some(1.0 / 3.0));
        assert_eq!(int_div(0, -5).map(f64::is_sign_negative), Some(true));
        assert_eq!(int_div(1, 0), None);
        // 1 / (2**63 - 1) in Python.
        assert_eq!(int_div(1, i64::MAX), Some(1.084_202_172_485_504_4e-19));
        assert_eq!(int_div(i64::MAX, 1), Some(9_223_372_036_854_775_808.0));
        assert_eq!(int_div(i64::MIN, -1), Some(9_223_372_036_854_775_808.0));
        // (2**53 + 1) / 1 ties to even.
        assert_eq!(int_div((1 << 53) + 1, 1), Some(9_007_199_254_740_992.0));
        assert_eq!(int_div((1 << 53) + 3, 1), Some(9_007_199_254_740_996.0));
    }

    #[test]
    fn whole_text_matches_python() {
        assert_eq!(format_whole(2.5), "2");
        assert_eq!(format_whole(3.5), "4");
        assert_eq!(format_whole(-0.4), "-0");
        assert_eq!(format_whole(f64::NAN), "nan");
        assert_eq!(format_whole(f64::NEG_INFINITY), "-inf");
    }
}
