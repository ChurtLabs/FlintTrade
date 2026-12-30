//! An instrument's last price against its previous close, for the
//! watchlists, the heatmap and the positions widget. Nothing here draws.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_view::{en_in, words::desk};
use time::Duration;

use crate::candles::{Candle, decimal};
use crate::feed::{CANDLE_SECONDS, Feed};
use crate::instrument::Instrument;

/// One instrument's price now and its change on the day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quote {
    /// The last price, on its price step.
    pub last: Decimal,
    /// The last price of the session before, when the market has one.
    pub prev_close: Option<Decimal>,
}

impl Quote {
    /// The change from the previous close.
    #[must_use]
    pub fn change(&self) -> Option<Decimal> {
        self.prev_close.map(|p| self.last - p)
    }

    /// The change from the previous close in percent, to two places. None
    /// without a previous close above zero.
    #[must_use]
    pub fn change_pct(&self) -> Option<Decimal> {
        let prev = self
            .prev_close
            .filter(|p| p.is_sign_positive() && !p.is_zero())?;
        Some(((self.last - prev) / prev * Decimal::ONE_HUNDRED).round_dp(2))
    }

    /// The last price in words: `24,012.35`, a currency's `93.8625`.
    #[must_use]
    pub fn last_text(&self) -> String {
        en_in::number(self.last, self.places())
    }

    /// The change in words, signed: `+12.35`, or a dash without one.
    #[must_use]
    pub fn change_text(&self) -> String {
        self.change().map_or_else(
            || desk::NO_VALUE.to_owned(),
            |c| en_in::signed(c, self.places()),
        )
    }

    /// The decimals its prices have. Either of the two says it, so a price
    /// that happens to be on the paisa does not lose them.
    fn places(&self) -> u32 {
        let before = self.prev_close.map_or(2, en_in::price_places);
        en_in::price_places(self.last).max(before)
    }

    /// The change in percent in words, signed: `+0.52%`, or a dash.
    #[must_use]
    pub fn change_pct_text(&self) -> String {
        self.change_pct()
            .map_or_else(|| desk::NO_VALUE.to_owned(), |c| pct_text(c, 2))
    }

    /// Whether the day is up (`Some(true)`), down, or flat or unknown.
    #[must_use]
    pub fn up(&self) -> Option<bool> {
        match self.change()?.round_dp(self.places()) {
            c if c.is_zero() => None,
            c => Some(c.is_sign_positive()),
        }
    }
}

/// A signed percentage in words: `+1.25%`, `-0.50%`, `0.00%`.
#[must_use]
pub fn pct_text(value: Decimal, places: u32) -> String {
    format!("{}%", en_in::signed(value, places))
}

/// The last candle of the session before the one `feed` trades now, from
/// `candles` (the future's or a stock's).
fn last_before<'a>(
    feed: &Feed,
    candles: impl DoubleEndedIterator<Item = &'a Candle>,
) -> Option<&'a Candle> {
    candles.rev().find(|c| c.time.date() < feed.session_date)
}

/// The moment a candle's last second ends.
fn candle_end(c: &Candle) -> IstDateTime {
    IstDateTime::from_offset(c.time.as_offset() + Duration::seconds(CANDLE_SECONDS as i64 - 1))
}

/// `instrument`'s price now and its previous close. An option's previous
/// close is priced with the core's Black-76 from the future's previous
/// close, at its last second, to its own expiry.
#[must_use]
pub fn quote(feed: &Feed, instrument: Instrument) -> Quote {
    let last = decimal(feed.price(instrument));
    let prev_close = match instrument.as_option() {
        None => feed
            .own_candles(instrument)
            .and_then(|candles| last_before(feed, candles.iter()))
            .map(|c| decimal(c.close)),
        Some((kind, strike)) => last_before(feed, feed.candles.iter()).map(|c| {
            let option = (kind, f64::from(strike), feed.expiry_of(instrument));
            decimal(feed.option_then(option, c.close, candle_end(c)))
        }),
    };
    Quote { last, prev_close }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;
    use time::{Date, Month};

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    fn monday() -> Date {
        Date::from_calendar_date(2026, Month::December, 14).expect("date")
    }

    #[::core::prelude::v1::test]
    fn the_change_is_against_the_close_before() {
        let mut feed = Feed::test_market(4, monday());
        for _ in 0..600 {
            feed.step();
        }
        feed.reprice();
        // The future: Friday's last close.
        let q = quote(&feed, Instrument::NIFTY_FUT);
        let friday_last = feed
            .candles
            .iter()
            .rev()
            .find(|c| c.time.date() < monday())
            .expect("friday");
        assert_eq!(q.prev_close, Some(decimal(friday_last.close)));
        assert_eq!(q.last, decimal(feed.ltp));
        assert_eq!(q.change(), Some(q.last - decimal(friday_last.close)));
        // A stock, from its own candles.
        let amber = Instrument::test_share(0);
        let s = quote(&feed, amber);
        let stock_last = feed.stocks[0]
            .candles
            .iter()
            .rev()
            .find(|c| c.time.date() < monday())
            .expect("friday");
        assert_eq!(s.prev_close, Some(decimal(stock_last.close)));
        // An option: priced from the future's close, so a call and a put
        // keep put-call parity to the tick.
        let k = feed.atm_strike as u32;
        let call = quote(&feed, Instrument::nifty_call(k));
        let put = quote(&feed, Instrument::nifty_put(k));
        let parity = call.prev_close.expect("call")
            - put.prev_close.expect("put")
            - (decimal(friday_last.close) - Decimal::from(k));
        assert!(parity.abs() <= d("0.05"), "{parity}");
    }

    #[::core::prelude::v1::test]
    fn changes_read_in_en_in() {
        let q = Quote {
            last: d("24120.50"),
            prev_close: Some(d("24000")),
        };
        assert_eq!(q.change(), Some(d("120.50")));
        assert_eq!(q.change_pct(), Some(d("0.50")));
        assert_eq!(q.last_text(), "24,120.50");
        assert_eq!(q.change_text(), "+120.50");
        assert_eq!(q.change_pct_text(), "+0.50%");
        assert_eq!(q.up(), Some(true));
        let down = Quote {
            last: d("95"),
            prev_close: Some(d("100")),
        };
        assert_eq!(down.change_pct_text(), "-5.00%");
        assert_eq!(down.up(), Some(false));
        let flat = Quote {
            last: d("100"),
            prev_close: Some(d("100")),
        };
        assert_eq!(flat.change_pct_text(), "0.00%");
        assert_eq!(flat.up(), None);
        let none = Quote {
            last: d("100"),
            prev_close: None,
        };
        assert_eq!(none.change_text(), desk::NO_VALUE);
        assert_eq!(none.change_pct_text(), desk::NO_VALUE);
        let zero = Quote {
            last: d("1"),
            prev_close: Some(Decimal::ZERO),
        };
        assert_eq!(zero.change_pct(), None);
    }

    #[test]
    fn a_currency_keeps_its_four_decimals_when_one_price_is_on_the_paisa() {
        let quote = Quote {
            last: d("93.86"),
            prev_close: Some(d("93.8575")),
        };
        assert_eq!(quote.last_text(), "93.8600");
        assert_eq!(quote.change_text(), "+0.0025");
        assert_eq!(quote.up(), Some(true));
        let share = Quote {
            last: d("93.8600"),
            prev_close: None,
        };
        assert_eq!(share.last_text(), "93.86");
    }
}
