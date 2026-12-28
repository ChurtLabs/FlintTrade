//! The venues the session rules know, and their fixed timetables.

use serde::{Deserialize, Serialize};
use time::{Duration, Time};

use crate::codes::codes;

codes! {
    /// A venue the session rules know.
    ///
    /// This is [`crate::codes::Exchange`] plus `DELTA`, the crypto venue
    /// that trades around the clock, under the name today's session code
    /// uses for it.
    Venue, "venue" {
        /// NSE cash.
        Nse => "NSE",
        /// BSE cash.
        Bse => "BSE",
        /// NSE equity derivatives.
        Nfo => "NFO",
        /// BSE equity derivatives.
        Bfo => "BFO",
        /// NSE currency derivatives.
        Cds => "CDS",
        /// BSE currency derivatives.
        Bcd => "BCD",
        /// MCX commodity derivatives.
        Mcx => "MCX",
        /// NCDEX commodity derivatives.
        Ncdex => "NCDEX",
        /// NSE commodity derivatives.
        Nco => "NCO",
        /// NSE indices, quote only.
        NseIndex => "NSE_INDEX",
        /// BSE indices, quote only.
        BseIndex => "BSE_INDEX",
        /// MCX indices, quote only.
        McxIndex => "MCX_INDEX",
        /// Global reference indices, quote only.
        GlobalIndex => "GLOBAL_INDEX",
        /// Delta Exchange crypto derivatives, open around the clock.
        Delta => "DELTA",
    }
}

/// A clock time, for the const tables below.
pub(crate) const fn hm(hour: u8, minute: u8) -> Time {
    match Time::from_hms(hour, minute, 0) {
        Ok(time) => time,
        Err(_) => panic!("valid clock time"),
    }
}

/// The deploy-freeze window a venue belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeploySegment {
    /// Equity cash, equity derivatives and their indices: 09:15–15:30.
    Equity,
    /// Currency derivatives: 09:00–17:00.
    Currency,
    /// Commodity derivatives: 09:00–23:55, the later of MCX's two closes.
    Mcx,
    /// Around the clock: always frozen, a deploy needs a position check.
    Crypto,
}

impl DeploySegment {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Equity => "equity",
            Self::Currency => "currency",
            Self::Mcx => "mcx",
            Self::Crypto => "crypto",
        }
    }
}

/// The strategy runner's timetable for a venue.
///
/// `close` is when the runner's session ends, exits included, before any dated
/// change ([`super::commodity_close`] moves MCX's).
/// `square_off` is the intraday square-off on an ordinary day; on any other
/// day the square-off keeps the same lead before that day's close.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunnerSchedule {
    /// Session open, IST.
    pub open: Time,
    /// Session end, IST.
    pub close: Time,
    /// Intraday square-off, IST.
    pub square_off: Time,
    /// Open around the clock: no session, no square-off.
    pub always_open: bool,
}

impl RunnerSchedule {
    const fn new(open: Time, close: Time, square_off: Time) -> Self {
        Self {
            open,
            close,
            square_off,
            always_open: false,
        }
    }

    /// How long before the close the square-off falls.
    #[must_use]
    pub fn square_off_lead(self) -> Duration {
        let minutes = |t: Time| i64::from(t.hour()) * 60 + i64::from(t.minute());
        let mut close = minutes(self.close);
        let square_off = minutes(self.square_off);
        if square_off > close {
            close += 24 * 60;
        }
        Duration::minutes(close - square_off)
    }
}

impl Venue {
    /// Reads a venue the way most of today's session functions do: surrounding
    /// spaces dropped and letters upper-cased.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::from_code(&text.trim().to_ascii_uppercase()).ok()
    }

    /// NSE or BSE cash.
    #[must_use]
    pub const fn is_cash(self) -> bool {
        matches!(self, Self::Nse | Self::Bse)
    }

    /// NFO or BFO, whose close depends on the contract and the date.
    #[must_use]
    pub const fn is_equity_derivatives(self) -> bool {
        matches!(self, Self::Nfo | Self::Bfo)
    }

    /// An index segment that can only be quoted, never traded.
    #[must_use]
    pub const fn is_quote_only(self) -> bool {
        matches!(
            self,
            Self::NseIndex | Self::BseIndex | Self::McxIndex | Self::GlobalIndex
        )
    }

    /// The venue a holiday calendar files this venue under: an index segment
    /// shares its exchange's calendar.
    #[must_use]
    pub const fn calendar_venue(self) -> Self {
        match self {
            Self::NseIndex => Self::Nse,
            Self::BseIndex => Self::Bse,
            Self::McxIndex => Self::Mcx,
            other => other,
        }
    }

    /// The fixed (open, close) table, before any dated change.
    ///
    /// NFO and BFO list the 15:40 close used from 3 Aug to 6 Dec 2026;
    /// [`super::standard_hours`] applies the close for the session date.
    /// Delta has no entry.
    #[must_use]
    pub const fn listed_hours(self) -> Option<(Time, Time)> {
        Some(match self {
            Self::Nse | Self::Bse | Self::NseIndex | Self::BseIndex => (hm(9, 15), hm(15, 30)),
            Self::Nfo | Self::Bfo => (hm(9, 15), hm(15, 40)),
            Self::Cds | Self::Bcd | Self::Nco => (hm(9, 0), hm(17, 0)),
            Self::Mcx | Self::McxIndex => (hm(9, 0), hm(23, 30)),
            // NCDEX's listed hours stay 23:30; its order gate closes at 17:00.
            Self::Ncdex => (hm(10, 0), hm(23, 30)),
            Self::GlobalIndex => (hm(0, 0), hm(23, 59)),
            Self::Delta => return None,
        })
    }

    /// The order-entry window outside the dated rules: open inclusive, close
    /// exclusive. Quote-only segments and Delta have none.
    #[must_use]
    pub const fn gate_hours(self) -> Option<(Time, Time)> {
        Some(match self {
            Self::Nse | Self::Bse => (hm(9, 15), hm(15, 30)),
            Self::Nfo | Self::Bfo => (hm(9, 15), hm(15, 40)),
            Self::Cds | Self::Bcd | Self::Nco => (hm(9, 0), hm(17, 0)),
            Self::Mcx => (hm(9, 0), hm(23, 30)),
            Self::Ncdex => (hm(10, 0), hm(17, 0)),
            Self::NseIndex | Self::BseIndex | Self::McxIndex | Self::GlobalIndex | Self::Delta => {
                return None;
            }
        })
    }

    /// The strategy runner's timetable.
    #[must_use]
    pub const fn runner_schedule(self) -> RunnerSchedule {
        match self {
            Self::Nse | Self::Bse => RunnerSchedule::new(hm(9, 15), hm(15, 30), hm(15, 15)),
            Self::Nfo | Self::Bfo => RunnerSchedule::new(hm(9, 15), hm(15, 40), hm(15, 15)),
            Self::Cds | Self::Bcd | Self::Nco => {
                RunnerSchedule::new(hm(9, 0), hm(17, 0), hm(16, 45))
            }
            // 35 minutes before the close, whichever close is in force: five
            // minutes before Upstox's own square-off (23:25 in winter hours,
            // 23:00 otherwise).
            Self::Mcx => RunnerSchedule::new(hm(9, 0), hm(23, 30), hm(22, 55)),
            Self::Ncdex => RunnerSchedule::new(hm(10, 0), hm(17, 0), hm(16, 45)),
            Self::NseIndex | Self::BseIndex => {
                RunnerSchedule::new(hm(9, 15), hm(15, 30), hm(15, 30))
            }
            Self::McxIndex => RunnerSchedule::new(hm(9, 0), hm(23, 30), hm(23, 30)),
            Self::GlobalIndex | Self::Delta => RunnerSchedule {
                open: hm(0, 0),
                close: hm(23, 59),
                square_off: hm(23, 59),
                always_open: true,
            },
        }
    }

    /// The deploy-freeze window this venue belongs to.
    #[must_use]
    pub const fn deploy_segment(self) -> DeploySegment {
        match self {
            Self::Nse | Self::Bse | Self::Nfo | Self::Bfo | Self::NseIndex | Self::BseIndex => {
                DeploySegment::Equity
            }
            Self::Cds | Self::Bcd => DeploySegment::Currency,
            Self::Mcx | Self::Ncdex | Self::McxIndex | Self::Nco => DeploySegment::Mcx,
            Self::Delta | Self::GlobalIndex => DeploySegment::Crypto,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip_and_parse_loosely() {
        for &venue in Venue::ALL {
            assert_eq!(Venue::from_code(venue.code()), Ok(venue));
        }
        assert_eq!(Venue::parse(" nfo "), Some(Venue::Nfo));
        assert!(Venue::from_code("nfo").is_err());
        assert_eq!(Venue::parse("XYZ"), None);
    }

    #[test]
    fn square_off_leads() {
        assert_eq!(
            Venue::Nfo.runner_schedule().square_off_lead(),
            Duration::minutes(25)
        );
        assert_eq!(
            Venue::Mcx.runner_schedule().square_off_lead(),
            Duration::minutes(35)
        );
        assert_eq!(
            Venue::Nse.runner_schedule().square_off_lead(),
            Duration::minutes(15)
        );
        let wraps = RunnerSchedule::new(hm(9, 0), hm(0, 30), hm(23, 50));
        assert_eq!(wraps.square_off_lead(), Duration::minutes(40));
    }
}
