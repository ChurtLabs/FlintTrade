//! The desk's market as a GPUI model, which every market widget observes.
//!
//! It has two parts. [`Market::live`] holds the prices the engine streams
//! from Upstox while the desk is in Practice ([`crate::live`]): the chart
//! and the watchlists read it. [`Market::feed`] is the test market from
//! [`crate::feed`] ([`crate::feed::Feed::test_market`]); only the tests
//! build one, so in the shipped desk it is always `None`, and the widgets
//! that read only it (the option chain, depth, open interest, the straddle,
//! the heatmap, the basket, payoff and strategy tools and the P&L
//! dashboard) show their empty state. No simulator price reaches the
//! running desk.

use crate::candles::Series;
use crate::chain_view::window;
use crate::feed::{Feed, OptionCandles};
use crate::instrument::Instrument;
use crate::live::book::Chain;
use crate::live::prices::LivePrices;
use crate::quotes::{self, Quote};
use crate::underlying::{Strike, Underlying};

/// The desk's market.
pub struct Market {
    /// The test market, for the tests. Always `None` in the shipped desk.
    pub feed: Option<Feed>,
    /// The live prices the engine streams from Upstox.
    pub live: LivePrices,
}

impl Market {
    /// A desk with no market data.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            feed: None,
            live: LivePrices::default(),
        }
    }

    /// Whether the chart and the watchlists have prices to show.
    #[must_use]
    pub fn has_prices(&self) -> bool {
        self.feed.is_some() || self.live.has_prices()
    }

    /// `instrument`'s last price and previous close: from the test market
    /// in the tests, else from the live prices.
    #[must_use]
    pub fn quote(&self, instrument: Instrument) -> Option<Quote> {
        match &self.feed {
            Some(feed) => feed
                .has(instrument)
                .then(|| quotes::quote(feed, instrument)),
            None => self.live.quote(instrument),
        }
    }

    /// The company behind `instrument`, for a share the engine named.
    #[must_use]
    pub fn company(&self, instrument: Instrument) -> Option<&str> {
        let share = instrument.as_share()?;
        match &self.feed {
            Some(feed) => feed.company(share),
            None => self.live.book()?.company(share),
        }
    }

    /// `underlying`'s strike nearest the money. The test market has only
    /// NIFTY's.
    #[must_use]
    pub fn atm_strike(&self, underlying: Underlying) -> Option<Strike> {
        match &self.feed {
            Some(feed) => (underlying == Underlying::NIFTY)
                .then(|| Strike::rupees(feed.atm_strike.round() as u32)),
            None => self.live.atm_strike(underlying),
        }
    }

    /// `underlying`'s listed strikes, lowest first.
    #[must_use]
    pub fn strikes(&self, underlying: Underlying) -> Vec<Strike> {
        match &self.feed {
            Some(feed) if underlying.is_nifty() => feed
                .chain
                .iter()
                .map(|row| Strike::rupees(row.strike.round() as u32))
                .collect(),
            Some(_) => Vec::new(),
            None => self
                .live
                .book()
                .and_then(|book| book.chain(underlying))
                .map(Chain::strikes)
                .unwrap_or_default(),
        }
    }

    /// `underlying`'s listed strikes, `each_side` either side of the one at
    /// the money and that one, lowest first.
    #[must_use]
    pub fn strikes_near(&self, underlying: Underlying, each_side: usize) -> Vec<Strike> {
        let Some(atm) = self.atm_strike(underlying) else {
            return Vec::new();
        };
        window(&self.strikes(underlying), atm, each_side)
    }

    /// Whether the widgets can show `underlying`'s contracts now.
    #[must_use]
    pub fn has_chain(&self, underlying: Underlying) -> bool {
        match &self.feed {
            Some(_) => underlying == Underlying::NIFTY,
            None => self
                .live
                .book()
                .is_some_and(|book| book.chain(underlying).is_some()),
        }
    }

    /// `instrument`'s candles for a chart.
    #[must_use]
    pub fn series(&self, instrument: Instrument, cache: &mut OptionCandles) -> Option<Series> {
        match &self.feed {
            Some(feed) => feed
                .has(instrument)
                .then(|| feed.series_for(instrument, cache)),
            None => self.live.series(instrument),
        }
    }

    /// `instrument`'s daily candles for a chart. The test market has only
    /// its own session.
    #[must_use]
    pub fn day_series(&self, instrument: Instrument, minutes: &Series) -> Series {
        self.live
            .day_series(instrument)
            .unwrap_or_else(|| minutes.days(&[]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::book::{IdBook, testing::engine_answer};
    use flinttrade_core::Decimal;
    use flinttrade_core::ist::IstDateTime;
    use flinttrade_view::engine::PriceQuote;
    use time::{Date, Month, Time};

    fn at(h: u8, m: u8) -> IstDateTime {
        IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, 14).expect("day"),
            Time::from_hms(h, m, 0).expect("time"),
        )
    }

    /// A quote as the engine streams it.
    fn quote(id: &str, last: &str, prev: &str, when: IstDateTime, snapshot: bool) -> PriceQuote {
        PriceQuote {
            instrument: id.to_owned(),
            detail: Some("last".to_owned()),
            snapshot,
            last_price: Some(last.parse().expect("price")),
            last_quantity: Some(75),
            last_traded_at: Some(when),
            previous_close: Some(prev.parse().expect("price")),
            volume: None,
            open_interest: None,
            greeks: None,
            depth: Vec::new(),
        }
    }

    #[test]
    fn the_shipped_market_starts_empty_and_takes_live_prices() {
        let mut market = Market::empty();
        assert!(!market.has_prices());
        assert_eq!(market.quote(Instrument::NIFTY_FUT), None);
        assert_eq!(market.atm_strike(Underlying::NIFTY), None);
        assert!(
            market
                .series(Instrument::NIFTY_FUT, &mut OptionCandles::default())
                .is_none()
        );
        market.live.set_book(IdBook::from_engine(&engine_answer()));
        for q in [
            quote("NFO:49229", "25978.15", "26001.00", at(10, 0), true),
            quote("NFO:50111", "88.40", "95.00", at(10, 0), true),
        ] {
            market.live.apply(&q, at(10, 0));
        }
        assert!(market.has_prices());
        assert!(
            market.feed.is_none(),
            "no simulator price in the running desk"
        );
        let future = market.quote(Instrument::NIFTY_FUT).expect("future");
        assert_eq!(future.last_text(), "25,978.15");
        assert_eq!(future.change_text(), "-22.85");
        assert_eq!(future.change_pct_text(), "-0.09%");
        assert_eq!(
            market.quote(Instrument::nifty_put(25_950)).map(|q| q.last),
            Some(Decimal::new(8840, 2))
        );
        assert_eq!(
            market.atm_strike(Underlying::NIFTY),
            Some(Strike::rupees(26_000))
        );
        // A watchlist row for a share the engine does not know has no live price.
        assert_eq!(market.quote(Instrument::test_share(1)), None);
        // The chart's series carries the last price, as a float only for
        // drawing.
        let series = market
            .series(Instrument::NIFTY_FUT, &mut OptionCandles::default())
            .expect("series");
        assert!((series.last - 25_978.15).abs() < 1e-9);
        // Live updates in one minute and the next: one closed candle.
        for (price, minute) in [("25980.00", 1), ("25990.50", 1), ("25985.25", 2)] {
            market.live.apply(
                &quote("NFO:49229", price, "26001.00", at(10, minute), false),
                at(10, minute),
            );
        }
        let series = market
            .series(Instrument::NIFTY_FUT, &mut OptionCandles::default())
            .expect("series");
        assert_eq!(series.candles.len(), 2);
        assert!((series.candles[0].high - 25_990.5).abs() < 1e-9);
        assert_eq!(series.candles[0].time, at(10, 1));
    }
}
