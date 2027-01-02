//! Splitting a date range into parts a broker answers in one call.

use time::{Date, Duration};

/// Splits `start..=end` into parts of at most `days` days, in order; none
/// when `start` is after `end` or `days` is under 1.
///
/// Each part starts the day after the one before ends, so the parts cover
/// the range exactly once.
#[must_use]
pub fn date_chunks(start: Date, end: Date, days: i64) -> Vec<(Date, Date)> {
    let mut parts = Vec::new();
    if days < 1 {
        return parts;
    }
    let mut from = start;
    while from <= end {
        let to = from
            .checked_add(Duration::days(days - 1))
            .map_or(end, |last| last.min(end));
        parts.push((from, to));
        let Some(next) = to.next_day() else { break };
        from = next;
    }
    parts
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    #[test]
    fn parts_cover_the_range_once() {
        assert_eq!(
            date_chunks(date!(2026 - 01 - 01), date!(2026 - 03 - 05), 30),
            [
                (date!(2026 - 01 - 01), date!(2026 - 01 - 30)),
                (date!(2026 - 01 - 31), date!(2026 - 03 - 01)),
                (date!(2026 - 03 - 02), date!(2026 - 03 - 05)),
            ]
        );
    }

    #[test]
    fn nothing_to_split() {
        let day = date!(2026 - 01 - 01);
        assert_eq!(date_chunks(day, day, 1), [(day, day)]);
        assert!(date_chunks(date!(2026 - 01 - 02), day, 30).is_empty());
        assert!(date_chunks(day, day, 0).is_empty());
    }
}
