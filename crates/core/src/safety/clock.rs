//! When this computer's clock is too wrong for new Live orders.
//!
//! The market's hours, a limit that counts a minute or a day, and the age of
//! a price are all read off the clock. A small gap changes none of them; a
//! larger one can, so new Live orders wait. An exit never does, and a gap
//! that is not known holds nothing back.

/// From this many seconds the user is told.
pub const WARN_SECONDS: f64 = 2.0;
/// Beyond this many seconds new Live orders wait. The same gap is the most a
/// trade's time may be ahead of the clock and still count as a price.
pub const HOLD_SECONDS: f64 = 5.0;

/// Whether the user is told of a clock `ahead` of the true time by so many
/// seconds.
#[must_use]
pub fn warns(ahead: f64) -> bool {
    ahead.abs() >= WARN_SECONDS
}

/// Whether new Live orders wait for it.
#[must_use]
pub fn holds(ahead: f64) -> bool {
    ahead.abs() > HOLD_SECONDS
}

/// The gap in words: `12 seconds behind`, `3 minutes ahead`.
#[must_use]
pub fn gap(ahead: f64) -> String {
    let seconds = ahead.abs();
    let (number, unit) = match seconds {
        s if s < 90.0 => (s, "second"),
        s if s < 90.0 * 60.0 => (s / 60.0, "minute"),
        s if s < 36.0 * 3600.0 => (s / 3600.0, "hour"),
        s => (s / 86400.0, "day"),
    };
    let number = format!("{number:.0}");
    let many = if number == "1" { "" } else { "s" };
    let way = if ahead < 0.0 { "behind" } else { "ahead" };
    format!("{number} {unit}{many} {way}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gap_reads_in_the_unit_a_person_would_use() {
        for (ahead, text) in [
            (-12.4, "12 seconds behind"),
            (1.0, "1 second ahead"),
            (180.0, "3 minutes ahead"),
            (-19_800.0, "6 hours behind"),
            (86_400.0 * 2.0, "2 days ahead"),
        ] {
            assert_eq!(gap(ahead), text);
        }
    }

    #[test]
    fn the_user_is_told_before_anything_waits() {
        assert!(!warns(1.9) && warns(-2.0) && !holds(-5.0) && holds(5.1));
    }
}
