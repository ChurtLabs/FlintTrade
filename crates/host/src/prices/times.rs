//! When a broker says a trade was, where it does not say what it counts from.

use flinttrade_core::ist::IstDateTime;
use time::OffsetDateTime;

/// Indian time's distance from UTC, in seconds.
const IST: i64 = 19_800;
/// From the start of 1970 to that of 1980, which NSE counts from, in seconds.
const TO_1980: i64 = 315_532_800;
/// A count from 1980 reads as this many seconds before now at least.
const YEARS: i64 = 8 * 365 * 86_400;
/// How far ahead of this computer's clock a true time may be.
const AHEAD: i64 = 120;
/// How old a time may be to be taken as it stands.
const BEHIND: i64 = 60;

/// Reads one broker's times.
///
/// Some brokers count the seconds to what an Indian clock showed, so that
/// their times stand five and a half hours ahead, and say so nowhere. A time
/// that is right as it stands is therefore taken so, until another has shown
/// that it cannot be.
#[derive(Debug, Default)]
pub struct Times {
    /// Whether a time has shown itself to be Indian clock time.
    indian: bool,
}

impl Times {
    /// `count` since 1970 or 1980, in seconds or a smaller unit, as seen at
    /// `now`; `None` for no time.
    pub fn read(&mut self, count: i64, now: IstDateTime) -> Option<IstDateTime> {
        let now = now.as_offset().unix_timestamp();
        let mut seconds = count;
        while seconds > 100_000_000_000 {
            seconds /= 1_000;
        }
        if seconds <= 0 {
            return None;
        }
        if now - seconds > YEARS {
            seconds += TO_1980;
        }
        let ahead = seconds - now;
        self.indian |= ahead > AHEAD;
        if self.indian || !(-BEHIND..=AHEAD).contains(&ahead) {
            seconds -= IST;
        }
        OffsetDateTime::from_unix_timestamp(seconds)
            .ok()
            .map(IstDateTime::from_offset)
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    fn at(now: OffsetDateTime) -> IstDateTime {
        IstDateTime::from_offset(now)
    }

    #[test]
    fn a_time_is_read_whatever_it_is_counted_from() {
        let now = at(datetime!(2026-12-18 10:30:00 +5:30));
        let traded = at(datetime!(2026-12-18 10:29:58 +5:30));
        let count = traded.as_offset().unix_timestamp();
        for said in [
            count,
            count * 1_000,
            count * 1_000_000_000,
            count + IST,
            count + IST - TO_1980,
            count - TO_1980,
        ] {
            assert_eq!(Times::default().read(said, now), Some(traded), "{said}");
        }
        assert_eq!(Times::default().read(0, now), None);
        assert_eq!(Times::default().read(-2_208_988_800, now), None);
    }

    #[test]
    fn once_one_is_indian_clock_time_they_all_are() {
        let now = at(datetime!(2026-12-18 15:00:00 +5:30));
        let mut times = Times::default();
        let recent = now.as_offset().unix_timestamp() + IST - 1;
        assert_eq!(
            times.read(recent, now),
            Some(at(datetime!(2026-12-18 14:59:59 +5:30)))
        );
        // Read as it stands this would be a minute ago; it was this morning.
        let morning = now.as_offset().unix_timestamp() - 30;
        assert_eq!(
            times.read(morning, now),
            Some(at(datetime!(2026-12-18 09:29:30 +5:30)))
        );
    }
}
