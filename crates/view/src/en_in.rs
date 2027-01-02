//! The en-IN formatter.
//!
//! Every amount, number, date and time the app shows goes through here.
//! Grouping follows Indian practice: the last three digits, then groups of
//! two (12,34,56,789). Rounding is half away from zero, as the browser's
//! `Intl.NumberFormat("en-IN")` rounds, and the golden vectors in
//! `tests/vectors/en_in.json` were recorded from it. FlintTrade departs from
//! it in two places, both checked by hand-written cases there:
//!
//! - A value that rounds to zero shows as `0.00`, never `-0.00`.
//! - September is `Sep`, as exchange contract months are written, not `Sept`.
//!
//! Trading fields always use the digits 0 to 9.

use flinttrade_core::ist::IstDateTime;
use rust_decimal::{Decimal, RoundingStrategy};
use time::{Date, Month, Time};

/// The rupee sign.
pub const RUPEE: char = '₹';

/// Groups a run of ASCII digits the Indian way: `1234567` → `12,34,567`.
///
/// The input is the whole-number part only, with no sign.
#[must_use]
pub fn group(digits: &str) -> String {
    let len = digits.len();
    if len <= 3 {
        return digits.to_owned();
    }
    let (head, tail) = digits.split_at(len - 3);
    let mut out = String::with_capacity(len + len / 2);
    // The head goes in pairs, with a single digit first when it is odd.
    let first = head.len() % 2;
    if first == 1 {
        out.push_str(&head[..1]);
    }
    for (index, pair) in head.as_bytes()[first..].chunks(2).enumerate() {
        if index > 0 || first == 1 {
            out.push(',');
        }
        out.push(char::from(pair[0]));
        out.push(char::from(pair[1]));
    }
    out.push(',');
    out.push_str(tail);
    out
}

/// The value rounded half away from zero to exactly `places` decimals,
/// as an unsigned whole part and fraction, plus whether it is below zero
/// after rounding.
fn parts(value: Decimal, places: u32) -> (bool, String, String) {
    let mut rounded = value.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero);
    rounded.rescale(places);
    let negative = rounded.is_sign_negative() && !rounded.is_zero();
    let text = rounded.abs().to_string();
    match text.split_once('.') {
        Some((whole, fraction)) => (negative, whole.to_owned(), fraction.to_owned()),
        None => (negative, text, String::new()),
    }
}

fn join(negative: bool, prefix: &str, whole: &str, fraction: &str) -> String {
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    out.push_str(prefix);
    out.push_str(&group(whole));
    if !fraction.is_empty() {
        out.push('.');
        out.push_str(fraction);
    }
    out
}

/// A number with Indian grouping and exactly `places` decimals:
/// `1234567.891` at 2 places is `12,34,567.89`.
#[must_use]
pub fn number(value: Decimal, places: u32) -> String {
    let (negative, whole, fraction) = parts(value, places);
    join(negative, "", &whole, &fraction)
}

/// The decimals a price is written with: two, or four where it has them, as
/// a currency's does.
#[must_use]
pub fn price_places(price: Decimal) -> u32 {
    if price.normalize().scale() > 2 { 4 } else { 2 }
}

/// The decimals every price on `exchange` is written with, for a list that
/// mixes exchanges: four for currency, two for the rest.
#[must_use]
pub fn places_on(exchange: &str) -> u32 {
    if matches!(exchange.trim(), "CDS" | "BCD") {
        4
    } else {
        2
    }
}

/// A price with [`price_places`]: `24,012.35`, `93.8625`.
#[must_use]
pub fn price(value: Decimal) -> String {
    number(value, price_places(value))
}

/// An amount in rupees: `₹12,34,567.89`, or `-₹1,234.50` below zero.
#[must_use]
pub fn rupees(value: Decimal, places: u32) -> String {
    let (negative, whole, fraction) = parts(value, places);
    join(negative, "₹", &whole, &fraction)
}

/// A change or a P&L with its sign always shown: `+1,234.50`, `-1,234.50`,
/// and `0.00` for nothing.
#[must_use]
pub fn signed(value: Decimal, places: u32) -> String {
    let (negative, whole, fraction) = parts(value, places);
    let text = join(false, "", &whole, &fraction);
    let zero = whole.bytes().chain(fraction.bytes()).all(|b| b == b'0');
    if negative {
        format!("-{text}")
    } else if zero {
        text
    } else {
        format!("+{text}")
    }
}

/// A percentage, given in percent: `12.345` at 2 places is `12.35%`.
#[must_use]
pub fn percent(value: Decimal, places: u32) -> String {
    format!("{}%", number(value, places))
}

/// A whole quantity, such as shares or a lot count: `150000` is `1,50,000`.
#[must_use]
pub fn quantity(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let grouped = group(&digits);
    if value < 0 {
        format!("-{grouped}")
    } else {
        grouped
    }
}

/// A large amount in lakh (L) or crore (Cr), for tight spaces such as open
/// interest and turnover: `12345678` is `1.23 Cr`, `456789` is `4.57 L`.
/// Below one lakh it is the plain grouped number at `places` decimals.
#[must_use]
pub fn lakh_crore(value: Decimal, places: u32) -> String {
    let crore = Decimal::from(10_000_000_i64);
    let lakh = Decimal::from(100_000_i64);
    let size = value.abs();
    if size >= crore {
        format!("{} Cr", number(value / crore, places))
    } else if size >= lakh {
        format!("{} L", number(value / lakh, places))
    } else {
        number(value, places)
    }
}

/// A count in the fewest characters, for a narrow cell: `850`, `1.2K`,
/// `48K`, `3.1L`, `1.4Cr`.
#[must_use]
pub fn brief(count: u64) -> String {
    let one = |size: u64, unit: &str| {
        let tenths = count.saturating_mul(10) / size;
        if tenths >= 100 || tenths % 10 == 0 {
            format!("{}{unit}", tenths / 10)
        } else {
            format!("{}.{}{unit}", tenths / 10, tenths % 10)
        }
    };
    match count {
        0..1_000 => count.to_string(),
        1_000..100_000 => one(1_000, "K"),
        100_000..10_000_000 => one(100_000, "L"),
        _ => one(10_000_000, "Cr"),
    }
}

/// The short month name, as exchange contract months are written.
#[must_use]
pub const fn month(month: Month) -> &'static str {
    match month {
        Month::January => "Jan",
        Month::February => "Feb",
        Month::March => "Mar",
        Month::April => "Apr",
        Month::May => "May",
        Month::June => "Jun",
        Month::July => "Jul",
        Month::August => "Aug",
        Month::September => "Sep",
        Month::October => "Oct",
        Month::November => "Nov",
        Month::December => "Dec",
    }
}

/// A calendar date: `13 Dec 2026`.
#[must_use]
pub fn date(value: Date) -> String {
    format!("{} {} {}", value.day(), month(value.month()), value.year())
}

/// `15 Dec`: a date where its year is plain, as in a tab.
#[must_use]
pub fn day_month(value: Date) -> String {
    let full = date(value);
    full.rsplit_once(' ')
        .map_or(full.as_str(), |(day, _)| day)
        .to_owned()
}

/// A 24-hour wall-clock time with seconds: `09:15:07`.
#[must_use]
pub fn time(value: Time) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        value.hour(),
        value.minute(),
        value.second()
    )
}

/// A 24-hour wall-clock time to the minute: `09:15`.
#[must_use]
pub fn time_hm(value: Time) -> String {
    format!("{:02}:{:02}", value.hour(), value.minute())
}

/// The top bar's clock: `09:15:07 IST`.
#[must_use]
pub fn clock(value: IstDateTime) -> String {
    format!("{} IST", time(value.time()))
}

/// A `YYYY-MM-DD` day as `2 Nov 2026`; any other text as it came.
#[must_use]
pub fn day_words(text: &str) -> String {
    let format = time::macros::format_description!("[year]-[month]-[day]");
    time::Date::parse(text, format).map_or_else(|_| text.to_owned(), date)
}

/// A moment, to the minute: `13 Dec 2026, 09:15 IST`.
#[must_use]
pub fn date_time(value: IstDateTime) -> String {
    format!("{}, {} IST", date(value.date()), time_hm(value.time()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    #[test]
    fn groups_the_indian_way() {
        assert_eq!(group(""), "");
        assert_eq!(group("7"), "7");
        assert_eq!(group("999"), "999");
        assert_eq!(group("1000"), "1,000");
        assert_eq!(group("99999"), "99,999");
        assert_eq!(group("100000"), "1,00,000");
        assert_eq!(group("1234567"), "12,34,567");
        assert_eq!(group("123456789"), "12,34,56,789");
        assert_eq!(group("1234567890"), "1,23,45,67,890");
    }

    #[test]
    fn zero_never_carries_a_minus() {
        assert_eq!(number(d("-0.001"), 2), "0.00");
        assert_eq!(rupees(d("-0.004"), 2), "₹0.00");
        assert_eq!(signed(d("-0.004"), 2), "0.00");
        assert_eq!(signed(d("0"), 2), "0.00");
        assert_eq!(number(d("-0.005"), 2), "-0.01");
    }

    #[test]
    fn signs_and_suffixes() {
        assert_eq!(rupees(d("-1234.5"), 2), "-₹1,234.50");
        assert_eq!(signed(d("1234.5"), 2), "+1,234.50");
        assert_eq!(signed(d("-1234.5"), 2), "-1,234.50");
        assert_eq!(percent(d("12.345"), 2), "12.35%");
        assert_eq!(quantity(-150_000), "-1,50,000");
        assert_eq!(quantity(i64::MIN), "-92,23,37,20,36,85,47,75,808");
        assert_eq!(lakh_crore(d("12345678"), 2), "1.23 Cr");
        assert_eq!(lakh_crore(d("456789"), 2), "4.57 L");
        assert_eq!(lakh_crore(d("-99999"), 0), "-99,999");
        assert_eq!(lakh_crore(d("100000"), 2), "1.00 L");
    }

    #[test]
    fn a_count_in_a_narrow_cell() {
        let told = [0, 999, 1_000, 1_250, 48_999, 310_000, 14_500_000].map(brief);
        assert_eq!(told, ["0", "999", "1K", "1.2K", "48K", "3.1L", "1.4Cr"]);
    }

    #[test]
    fn dates_and_times() {
        let moment = IstDateTime::new(
            Date::from_calendar_date(2026, Month::September, 3).expect("date"),
            Time::from_hms(9, 5, 7).expect("time"),
        );
        assert_eq!(date(moment.date()), "3 Sep 2026");
        assert_eq!(clock(moment), "09:05:07 IST");
        assert_eq!(date_time(moment), "3 Sep 2026, 09:05 IST");
    }
}
