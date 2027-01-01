//! Market-data quality filters and the time convention for bars and ticks.
//!
//! Every check here is a pure function: it takes the data and, where time
//! matters, the reference moment ("now", or when a tick was received) as
//! arguments, and answers `Ok(())` or one stable fault code. The codes never
//! carry text; the UI or the log turns them into words.
//!
//! # The time convention
//!
//! - **Instants are IST.** Every moment is an [`IstDateTime`](crate::ist::IstDateTime).
//!   A timestamp written without a zone is the IST wall clock, which is
//!   what Indian brokers publish; one with a zone keeps it. Readable
//!   instants run from 2000-01-01T00:00Z to 2100-01-01T00:00Z
//!   ([`time::parse_instant`], [`time::instant_from_epoch`]).
//! - **A bar is labelled by its open time** and covers the half-open
//!   interval `[open, end)`. Intraday bars open on a grid that starts at the
//!   session open on the bar's IST date ([`time::bar_open`]); no bar
//!   crosses IST midnight, and the last bar of a session ends at the session
//!   close ([`time::bar_end`]). A daily bar is labelled by IST midnight of
//!   its date and ends at that date's session close.
//! - **A tick carries two times:** the exchange time it was stamped with,
//!   and the local time it was received ([`fresh::TickTime`]).
//!
//! # The checks
//!
//! - [`bar::check_bar`]: prices the instrument can trade at (positive,
//!   or any sign for commodity futures, see
//!   [`PriceSign`](crate::instrument::PriceSign)), `low <= open, close <= high`,
//!   volume and open interest not negative ([`bar::BarFault`]).
//! - [`bar::check_ascending`]: each bar opens strictly after the one before.
//! - [`fresh::check_age`]: one staleness rule for every observation. Its age
//!   is the reference time minus its exchange time; it is stale when the age
//!   exceeds the limit, and from the future when its exchange time is more
//!   than [`fresh::MAX_CLOCK_SKEW`] ahead of the reference.
//!   [`fresh::check_tick`] and [`fresh::check_live`] apply it with the
//!   recording and live limits.
//! - [`fresh::check_bar_ready`]: a bar is usable once it has ended and while
//!   it is recent enough for its interval.
//!
//! [`nse_delivery`] reads how much of each share's trading was delivered,
//! [`nse_settlement`] each future's and option's settlement price,
//! [`nse_events`] companies' dividends, splits, bonuses and board meetings,
//! [`nse_year_range`] each share's highest and lowest price in a year,
//! [`nse_market_day`] how many shares rose and fell and where each index
//! closed, [`nse_participants`] who holds the open futures and options, and
//! [`nse_companies`] how large each company is and its sector.

pub mod bar;
pub mod fresh;
pub mod nse_companies;
pub mod nse_delivery;
pub mod nse_events;
pub mod nse_market_day;
pub mod nse_participants;
pub mod nse_settlement;
pub mod nse_year_range;
pub mod time;

/// Declares a fault-code enum: one stable code per variant, every variant in
/// `ALL`, and parsing back from the code.
macro_rules! fault_enum {
    (
        $(#[$meta:meta])*
        $name:ident, $kind:literal {
            $( $(#[$vmeta:meta])* $variant:ident => $code:literal ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, ::serde::Serialize, ::serde::Deserialize)]
        pub enum $name {
            $( $(#[$vmeta])* #[serde(rename = $code)] $variant ),+
        }

        impl $name {
            /// What kind of code this is, as [`UnknownCode`](crate::codes::UnknownCode) names it.
            pub const KIND: &'static str = $kind;

            /// Every variant, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The stable code for this value.
            #[must_use]
            pub const fn code(self) -> &'static str {
                match self { $(Self::$variant => $code),+ }
            }

            /// Parses a code exactly as [`Self::code`] writes it.
            ///
            /// # Errors
            ///
            /// [`UnknownCode`](crate::codes::UnknownCode) when `code` is not one of [`Self::ALL`]'s codes.
            pub fn from_code(code: &str) -> Result<Self, $crate::codes::UnknownCode> {
                match code {
                    $($code => Ok(Self::$variant),)+
                    _ => Err($crate::codes::UnknownCode { kind: $kind, value: code.to_owned() }),
                }
            }
        }
    };
}

pub(crate) use fault_enum;

/// The fault codes of this module, by kind, for callers that list them.
#[must_use]
pub fn fault_codes() -> Vec<(&'static str, Vec<&'static str>)> {
    fn codes<T: Copy>(all: &[T], code: fn(T) -> &'static str) -> Vec<&'static str> {
        all.iter().map(|&value| code(value)).collect()
    }
    vec![
        (
            bar::BarFault::KIND,
            codes(bar::BarFault::ALL, bar::BarFault::code),
        ),
        (
            bar::SeriesFault::KIND,
            codes(bar::SeriesFault::ALL, bar::SeriesFault::code),
        ),
        (
            time::TimeFault::KIND,
            codes(time::TimeFault::ALL, time::TimeFault::code),
        ),
        (
            fresh::AgeFault::KIND,
            codes(fresh::AgeFault::ALL, fresh::AgeFault::code),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip_and_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for (kind, codes) in fault_codes() {
            for code in codes {
                assert!(seen.insert((kind, code)), "{kind} {code} repeated");
                assert!(
                    code.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                    "{code}"
                );
            }
        }
        for &fault in bar::BarFault::ALL {
            assert_eq!(bar::BarFault::from_code(fault.code()), Ok(fault));
        }
        for &fault in fresh::AgeFault::ALL {
            assert_eq!(fresh::AgeFault::from_code(fault.code()), Ok(fault));
        }
        for &fault in time::TimeFault::ALL {
            assert_eq!(time::TimeFault::from_code(fault.code()), Ok(fault));
        }
        let unknown = bar::BarFault::from_code("bad").unwrap_err();
        assert_eq!(unknown.kind, "bar_fault");
    }
}
