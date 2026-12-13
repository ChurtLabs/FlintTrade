//! Times in Indian Standard Time.
//!
//! IST is UTC+05:30 all year, with no daylight saving. Every timestamp the
//! core hands out carries that offset explicitly, so a value never depends on
//! the computer's time zone. The core never reads the clock: callers pass
//! "now" in.

use time::{Date, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

/// The IST offset, UTC+05:30.
pub const IST: UtcOffset = match UtcOffset::from_hms(5, 30, 0) {
    Ok(offset) => offset,
    Err(_) => panic!("IST is a valid offset"),
};

/// A moment, held in IST.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IstDateTime(OffsetDateTime);

impl IstDateTime {
    /// The moment at `date` and `time` on the IST wall clock.
    #[must_use]
    pub const fn new(date: Date, time: Time) -> Self {
        Self(PrimitiveDateTime::new(date, time).assume_offset(IST))
    }

    /// Converts any moment to IST.
    #[must_use]
    pub fn from_offset(moment: OffsetDateTime) -> Self {
        Self(moment.to_offset(IST))
    }

    /// The moment `millis` milliseconds after the Unix epoch.
    ///
    /// Returns `None` outside the range the `time` crate supports.
    #[must_use]
    pub fn from_unix_millis(millis: i64) -> Option<Self> {
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000)
            .ok()
            .map(Self::from_offset)
    }

    /// Milliseconds since the Unix epoch.
    #[must_use]
    pub fn unix_millis(self) -> i64 {
        // Within the supported range this always fits in an i64.
        i64::try_from(self.0.unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX)
    }

    /// The IST calendar date.
    #[must_use]
    pub const fn date(self) -> Date {
        self.0.date()
    }

    /// The IST wall-clock time.
    #[must_use]
    pub const fn time(self) -> Time {
        self.0.time()
    }

    /// The underlying moment, still in IST.
    #[must_use]
    pub const fn as_offset(self) -> OffsetDateTime {
        self.0
    }
}

impl serde::Serialize for IstDateTime {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        time::serde::rfc3339::serialize(&self.0, serializer)
    }
}

impl<'de> serde::Deserialize<'de> for IstDateTime {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        time::serde::rfc3339::deserialize(deserializer).map(Self::from_offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, datetime, time};

    #[test]
    fn ist_is_five_thirty_ahead_of_utc() {
        let moment = IstDateTime::from_offset(datetime!(2026-12-07 03:45 UTC));
        assert_eq!(moment.date(), date!(2026 - 12 - 07));
        assert_eq!(moment.time(), time!(09:15));
    }

    #[test]
    fn millis_round_trip_and_keep_ist() {
        let open = IstDateTime::new(date!(2026 - 12 - 07), time!(09:15));
        let back = IstDateTime::from_unix_millis(open.unix_millis()).unwrap();
        assert_eq!(back, open);
        assert_eq!(back.as_offset().offset(), IST);
    }

    #[test]
    fn serialises_with_the_ist_offset() {
        let close = IstDateTime::new(date!(2026 - 12 - 07), time!(15:30));
        let json = serde_json::to_string(&close).unwrap();
        assert_eq!(json, "\"2026-12-07T15:30:00+05:30\"");
        assert_eq!(serde_json::from_str::<IstDateTime>(&json).unwrap(), close);
    }
}
