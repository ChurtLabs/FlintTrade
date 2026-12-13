//! Expiry dates as they are written in symbols, masters and requests.

use time::{Date, Month, Weekday};

use super::InstrumentError;

crate::codes::codes! {
    /// A way of writing an expiry date.
    ExpiryFormat, "expiry format" {
        /// `28MAR24` or `3APR25`: day, month abbreviation, two-digit year
        /// (20YY).
        DayMonthYear => "DDMMMYY",
        /// `240328`: two-digit year (1969 to 2068), month, day.
        YearMonthDay => "YYMMDD",
        /// ISO 8601 calendar or week dates: `2024-03-28`, `20240328`,
        /// `2024-W13-4`, `2024W134`, `2024-W13` and `2024W13` (a week alone
        /// means its Monday).
        Iso => "ISO",
    }
}

/// The three-letter month abbreviations, upper-case, January first.
pub const MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];

/// The month an upper-case three-letter abbreviation names.
#[must_use]
pub fn month_from_abbreviation(text: &str) -> Option<Month> {
    let position = MONTHS.iter().position(|month| *month == text)?;
    Month::try_from(u8::try_from(position + 1).ok()?).ok()
}

/// The upper-case three-letter abbreviation for `month`.
#[must_use]
pub fn month_abbreviation(month: Month) -> &'static str {
    MONTHS[usize::from(u8::from(month)) - 1]
}

fn digits(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn calendar(year: i32, month: u32, day: u32) -> Option<Date> {
    let month = Month::try_from(u8::try_from(month).ok()?).ok()?;
    Date::from_calendar_date(year, month, u8::try_from(day).ok()?).ok()
}

/// `DDMMMYY` or `DMMMYY`, upper-case, years 2000 to 2099.
pub(crate) fn day_month_year(text: &str) -> Option<Date> {
    if !text.is_ascii() || !(6..=7).contains(&text.len()) {
        return None;
    }
    let split = text.len() - 5;
    let (day, rest) = text.split_at(split);
    let (month, year) = rest.split_at(3);
    let month = month_from_abbreviation(month)?;
    let year = i32::try_from(digits(year)?).ok()?;
    Date::from_calendar_date(2000 + year, month, u8::try_from(digits(day)?).ok()?).ok()
}

fn year_month_day(text: &str) -> Option<Date> {
    if !text.is_ascii() || text.len() != 6 {
        return None;
    }
    let year = i32::try_from(digits(&text[..2])?).ok()?;
    let year = if year <= 68 { 2000 + year } else { 1900 + year };
    calendar(year, digits(&text[2..4])?, digits(&text[4..])?)
}

fn iso(text: &str) -> Option<Date> {
    if !text.is_ascii() || text.len() < 7 {
        return None;
    }
    let year = i32::try_from(digits(&text[..4])?).ok()?;
    if year == 0 {
        return None;
    }
    let rest = &text[4..];
    if let Some(week) = rest.strip_prefix("-W").or_else(|| rest.strip_prefix('W')) {
        let extended = rest.starts_with('-');
        let (week, day) = match week.len() {
            2 => (week, None),
            3 if !extended => (&week[..2], Some(&week[2..])),
            4 if extended && week.as_bytes()[2] == b'-' => (&week[..2], Some(&week[3..])),
            _ => return None,
        };
        let week = u8::try_from(digits(week)?).ok()?;
        let weekday = match day {
            None => Weekday::Monday,
            Some(day) => match digits(day)? {
                1 => Weekday::Monday,
                2 => Weekday::Tuesday,
                3 => Weekday::Wednesday,
                4 => Weekday::Thursday,
                5 => Weekday::Friday,
                6 => Weekday::Saturday,
                7 => Weekday::Sunday,
                _ => return None,
            },
        };
        return Date::from_iso_week_date(year, week, weekday).ok();
    }
    match rest.len() {
        6 if rest.as_bytes()[0] == b'-' && rest.as_bytes()[3] == b'-' => {
            calendar(year, digits(&rest[1..3])?, digits(&rest[4..])?)
        }
        4 => calendar(year, digits(&rest[..2])?, digits(&rest[2..])?),
        _ => None,
    }
}

/// Reads an expiry date in any of `formats`, tried in order.
///
/// Surrounding whitespace and letter case are ignored.
///
/// # Errors
///
/// [`InstrumentError::BadExpiry`] when no format reads `value`.
pub fn parse_expiry(value: &str, formats: &[ExpiryFormat]) -> Result<Date, InstrumentError> {
    let text = value.trim().to_uppercase();
    formats
        .iter()
        .find_map(|format| match format {
            ExpiryFormat::DayMonthYear => day_month_year(&text),
            ExpiryFormat::YearMonthDay => year_month_day(&text),
            ExpiryFormat::Iso => iso(&text),
        })
        .ok_or_else(|| InstrumentError::BadExpiry {
            value: value.to_owned(),
        })
}

/// Writes `date` as `DDMMMYY`, such as `03JAN25`.
#[must_use]
pub fn format_day_month_year(date: Date) -> String {
    format!(
        "{:02}{}{:02}",
        date.day(),
        month_abbreviation(date.month()),
        date.year().rem_euclid(100)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    const ALL: &[ExpiryFormat] = ExpiryFormat::ALL;

    #[test]
    fn reads_each_format() {
        for (text, expected) in [
            ("28MAR24", date!(2024 - 03 - 28)),
            (" 3apr25 ", date!(2025 - 04 - 03)),
            ("240328", date!(2024 - 03 - 28)),
            ("690101", date!(1969 - 01 - 01)),
            ("2024-03-28", date!(2024 - 03 - 28)),
            ("20240328", date!(2024 - 03 - 28)),
            ("2024-W13-4", date!(2024 - 03 - 28)),
            ("2024w134", date!(2024 - 03 - 28)),
            ("2024-W13", date!(2024 - 03 - 25)),
            ("2020-W53-7", date!(2021 - 01 - 03)),
        ] {
            assert_eq!(parse_expiry(text, ALL), Ok(expected), "{text}");
        }
    }

    #[test]
    fn refuses_what_is_not_a_date() {
        for text in [
            "",
            "28XXX24",
            "32JAN24",
            "0MAR24",
            "28MAR2024",
            "2024-02-30",
            "2024-3-28",
            "2024-0328",
            "2024W13-4",
            "2024-W134",
            "2024-W53",
            "0000-01-01",
            "2024-W13-8",
            "\u{1f300}1234",
            "12\u{1f300}",
        ] {
            assert!(parse_expiry(text, ALL).is_err(), "{text}");
        }
    }

    #[test]
    fn honours_the_allowed_formats() {
        let strict = [ExpiryFormat::DayMonthYear];
        assert!(parse_expiry("240328", &strict).is_err());
        assert!(parse_expiry("2024-03-28", &strict).is_err());
        assert!(parse_expiry("28MAR24", &[ExpiryFormat::YearMonthDay, ExpiryFormat::Iso]).is_err());
    }

    #[test]
    fn writes_day_month_year() {
        assert_eq!(format_day_month_year(date!(2025 - 01 - 03)), "03JAN25");
        assert_eq!(format_day_month_year(date!(2024 - 12 - 26)), "26DEC24");
    }
}
