//! The desk's market as a GPUI model, which every market widget observes.
//!
//! It has two parts. [`Market::live`] holds the prices from Upstox's feed
//! while the desk is in Practice ([`crate::live`]): the chart and the
//! watchlists read it. [`Market::feed`] is the test market from
//! [`crate::feed`] ([`crate::feed::Feed::test_market`]); only the tests
//! build one, so in the shipped desk it is always `None`, and the widgets
//! that read only it (the option chain, depth, open interest, the straddle,
//! the heatmap, the basket, payoff and strategy tools and the P&L
//! dashboard) show their empty state. No simulator price reaches the
//! running desk.

use flinttrade_ui::chart::Series;

use crate::feed::{Feed, OptionCandles};
use crate::instrument::Instrument;
use crate::live::prices::LivePrices;
use crate::quotes::{self, Quote};

/// The desk's market.
pub struct Market {
    /// The test market, for the tests. Always `None` in the shipped desk.
    pub feed: Option<Feed>,
    /// The live prices from Upstox.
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
    /// in the tests, else from the live feed.
    #[must_use]
    pub fn quote(&self, instrument: Instrument) -> Option<Quote> {
        match &self.feed {
            Some(feed) => Some(quotes::quote(feed, instrument)),
            None => self.live.quote(instrument),
        }
    }

    /// The strike nearest the money.
    #[must_use]
    pub fn atm_strike(&self) -> Option<u32> {
        match &self.feed {
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a strike on the test market's grid"
            )]
            Some(feed) => Some(feed.atm_strike.round() as u32),
            None => self.live.atm_strike(),
        }
    }

    /// `instrument`'s candles for a chart.
    #[must_use]
    pub fn series(&self, instrument: Instrument, cache: &mut OptionCandles) -> Option<Series> {
        match &self.feed {
            Some(feed) => Some(feed.series_for(instrument, cache)),
            None => self.live.series(instrument),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::book::{KeyBook, tests::engine_answer};
    use flinttrade_core::Decimal;
    use flinttrade_core::codes::Exchange;
    use flinttrade_core::ist::IstDateTime;
    use flinttrade_feed::decode::{Frame, FrameKind, Quote as FeedQuote};
    use time::{Date, Month, Time};

    fn at(h: u8, m: u8) -> IstDateTime {
        IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, 14).expect("day"),
            Time::from_hms(h, m, 0).expect("time"),
        )
    }

    fn quote(key: &str, last: &str, prev: &str, when: IstDateTime) -> FeedQuote {
        let (_, token) = key.split_once('|').expect("key");
        FeedQuote {
            key: key.to_owned(),
            exchange: Exchange::Nfo,
            token: token.to_owned(),
            mode: None,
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

    fn frame(kind: FrameKind, quotes: Vec<FeedQuote>) -> Frame {
        Frame {
            kind,
            sent_at: None,
            quotes,
            segments: Vec::new(),
            refused: Vec::new(),
        }
    }

    #[test]
    fn the_shipped_market_starts_empty_and_takes_live_prices() {
        let mut market = Market::empty();
        assert!(!market.has_prices());
        assert_eq!(market.quote(Instrument::Future), None);
        assert_eq!(market.atm_strike(), None);
        assert!(
            market
                .series(Instrument::Future, &mut OptionCandles::default())
                .is_none()
        );
        market.live.set_book(KeyBook::from_engine(&engine_answer()));
        market.live.apply(
            &frame(
                FrameKind::Snapshot,
                vec![
                    quote("NSE_FO|49229", "25978.15", "26001.00", at(10, 0)),
                    quote("NSE_FO|50111", "88.40", "95.00", at(10, 0)),
                ],
            ),
            at(10, 0),
        );
        assert!(market.has_prices());
        assert!(
            market.feed.is_none(),
            "no simulator price in the running desk"
        );
        let future = market.quote(Instrument::Future).expect("future");
        assert_eq!(future.last_text(), "25,978.15");
        assert_eq!(future.change_text(), "-22.85");
        assert_eq!(future.change_pct_text(), "-0.09%");
        assert_eq!(
            market
                .quote(Instrument::Put { strike: 25_950 })
                .map(|q| q.last),
            Some(Decimal::new(8840, 2))
        );
        assert_eq!(market.atm_strike(), Some(26_000));
        // A watchlist row for a test stock has no live price.
        assert_eq!(market.quote(Instrument::Stock { index: 1 }), None);
        // The chart's series carries the last price, as a float only for
        // drawing.
        let series = market
            .series(Instrument::Future, &mut OptionCandles::default())
            .expect("series");
        assert!((series.last - 25_978.15).abs() < 1e-9);
        // Live updates in one minute and the next: one closed candle.
        for (price, minute) in [("25980.00", 1), ("25990.50", 1), ("25985.25", 2)] {
            market.live.apply(
                &frame(
                    FrameKind::Live,
                    vec![quote("NSE_FO|49229", price, "26001.00", at(10, minute))],
                ),
                at(10, minute),
            );
        }
        let series = market
            .series(Instrument::Future, &mut OptionCandles::default())
            .expect("series");
        assert_eq!(series.candles.len(), 2);
        assert!((series.candles[0].high - 25_990.5).abs() < 1e-9);
        assert_eq!(series.candles[0].time, at(10, 1));
    }
}
