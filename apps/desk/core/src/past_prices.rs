//! The Past prices widget's model: a coin or an expired contract whose past
//! candles a chart shows, which days of them to ask for, and how newer ones
//! join those read before.

use serde::{Deserialize, Serialize};
use time::{Date, Duration};

use flinttrade_view::past::Was;

use crate::candles::Candle;

/// The days of minutes the engine gives of a coin at once.
const COIN_MINUTES: i64 = 7;
/// The days of daily candles asked for of a coin.
const COIN_DAYS: i64 = 2 * 365;
/// The days of minutes the engine gives of a contract at once.
const CONTRACT_MINUTES: i64 = 31;
/// The days of daily candles asked for of a contract: longer than most trade.
const CONTRACT_DAYS: i64 = 365;
/// How many charts are kept beside the one shown.
pub const KEPT: usize = 6;

/// What a chart of past prices shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Past {
    /// A coin's perpetual future at Delta Exchange: `BTCUSD`.
    Coin(String),
    /// A contract that has expired, by what it was:
    /// `NFO:NIFTY:2026-11-24:26000:CE`.
    Expired(String),
}

impl Past {
    /// Its id at the engine.
    #[must_use]
    pub fn id(&self) -> String {
        match self {
            Self::Coin(symbol) => format!("CRYPTO:{symbol}"),
            Self::Expired(name) => name.clone(),
        }
    }

    /// Its name, in words.
    #[must_use]
    pub fn words(&self) -> String {
        match self {
            Self::Coin(symbol) => symbol.clone(),
            Self::Expired(name) => Was::read(name).map_or_else(|| name.clone(), |was| was.words()),
        }
    }

    /// Whether it still trades, at every hour.
    #[must_use]
    pub const fn trades(&self) -> bool {
        matches!(self, Self::Coin(_))
    }

    /// The days to ask candles of: daily ones, or of a minute. After a first
    /// read, whose newest candle opened on `newest`, only the days since.
    #[must_use]
    pub fn days(&self, daily: bool, newest: Option<Date>, today: Date) -> Option<(Date, Date)> {
        let (to, back) = match self {
            Self::Coin(_) => (today, if daily { COIN_DAYS } else { COIN_MINUTES }),
            Self::Expired(name) => (
                Was::read(name)?.expiry.min(today),
                if daily {
                    CONTRACT_DAYS
                } else {
                    CONTRACT_MINUTES
                },
            ),
        };
        let oldest = to.saturating_sub(Duration::days(back - 1));
        Some((newest.map_or(oldest, |newest| newest.max(oldest)), to))
    }
}

/// `had` with the `newer` candles after it; where both have a time, the newer
/// one stands.
#[must_use]
pub fn joined(mut had: Vec<Candle>, newer: Vec<Candle>) -> Vec<Candle> {
    if let Some(first) = newer.first() {
        had.truncate(had.partition_point(|candle| candle.time < first.time));
    }
    had.extend(newer);
    had
}

/// The charts to go back to, the newest first, with `shown` brought to the
/// front.
pub fn keep(kept: &mut Vec<Past>, shown: &Past) {
    kept.retain(|one| one != shown);
    kept.insert(0, shown.clone());
    kept.truncate(KEPT);
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_core::ist::IstDateTime;
    use time::{Month, Time};

    fn day(month: Month, day: u8) -> Date {
        Date::from_calendar_date(2026, month, day).expect("day")
    }

    fn candle(minute: u8, close: f64) -> Candle {
        let time = Time::from_hms(10, minute, 0).expect("time");
        Candle {
            time: IstDateTime::new(day(Month::December, 1), time),
            open: close,
            high: close,
            low: close,
            close,
            volume: 1,
        }
    }

    #[test]
    fn a_coin_is_asked_for_up_to_now_and_a_contract_up_to_its_expiry() {
        let today = day(Month::December, 20);
        let coin = Past::Coin("BTCUSD".to_owned());
        assert_eq!(
            coin.days(false, None, today),
            Some((day(Month::December, 14), today))
        );
        // Then only what is new, and never more than is given at once.
        assert_eq!(coin.days(false, Some(today), today), Some((today, today)));
        let long_ago = Some(day(Month::October, 1));
        assert_eq!(
            coin.days(false, long_ago, today),
            Some((day(Month::December, 14), today))
        );
        let was = Past::Expired("NFO:NIFTY:2026-11-24:26000:CE".to_owned());
        assert_eq!(
            was.days(false, None, today),
            Some((day(Month::October, 25), day(Month::November, 24)))
        );
        assert_eq!(Past::Expired("?".to_owned()).days(true, None, today), None);
    }

    #[test]
    fn newer_candles_join_and_stand_where_both_have_one() {
        let had = vec![candle(1, 1.0), candle(2, 2.0)];
        let all = joined(had.clone(), vec![candle(2, 2.5), candle(3, 3.0)]);
        let closes: Vec<f64> = all.iter().map(|c| c.close).collect();
        assert_eq!(closes, [1.0, 2.5, 3.0]);
        assert_eq!(joined(had.clone(), Vec::new()), had);
    }

    #[test]
    fn the_charts_kept_are_few_and_the_newest_is_first() {
        let mut kept = Vec::new();
        for n in 0..9 {
            keep(&mut kept, &Past::Coin(format!("C{n}")));
        }
        keep(&mut kept, &Past::Coin("C5".to_owned()));
        assert_eq!(kept.len(), KEPT);
        assert_eq!(kept[0], Past::Coin("C5".to_owned()));
        assert_eq!(kept.iter().filter(|one| one.words() == "C5").count(), 1);
    }
}
