//! The live market the chart and the watchlists read: each instrument's
//! last price and previous close as exact decimals, and its one-minute
//! candles from [`flinttrade_feed::candle::CandleBuilder`], fed by decoded
//! frames. Prices become `f64` only where the chart draws them
//! ([`LivePrices::series`]).

use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::candle::{Candle as FeedCandle, CandleBuilder};
use flinttrade_feed::decode::{Frame, FrameKind, MarketPhase};
use flinttrade_ui::chart::{Candle, Series};
use flinttrade_view::model::Feed;
use rust_decimal::prelude::ToPrimitive as _;

use super::book::{KeyBook, Target};
use super::source::Stage;
use crate::feed::{MAX_CANDLES, STRIKE_STEP};
use crate::instrument::Instrument;
use crate::quotes::Quote;

/// How long without a price during the session before the top bar says the
/// prices are stale.
pub const STALE_AFTER: Duration = Duration::from_secs(30);

/// One instrument's prices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveQuote {
    /// The last traded price.
    pub last: Decimal,
    /// The previous session's close, when Upstox sent it.
    pub prev_close: Option<Decimal>,
    /// When it last traded, IST.
    pub traded_at: Option<IstDateTime>,
}

/// The live market.
#[derive(Debug, Clone, Default)]
pub struct LivePrices {
    book: Option<KeyBook>,
    quotes: BTreeMap<Target, LiveQuote>,
    candles: BTreeMap<Target, VecDeque<FeedCandle>>,
    dropped: BTreeMap<Target, u64>,
    builder: CandleBuilder,
    /// When a price last arrived, by the desk's clock.
    last_price_at: Option<IstDateTime>,
    /// Where the feed stands; `None` while it is not running.
    stage: Option<Stage>,
    /// The NSE F&O segment's status from the last market-status message.
    phase: Option<MarketPhase>,
}

impl LivePrices {
    /// Whether any instrument has a price.
    #[must_use]
    pub fn has_prices(&self) -> bool {
        !self.quotes.is_empty()
    }

    /// Where the feed stands.
    #[must_use]
    pub const fn stage(&self) -> Option<Stage> {
        self.stage
    }

    /// Takes a new day's keys. Prices of instruments the new book no longer
    /// names are dropped (an option of an expiry that has passed).
    pub fn set_book(&mut self, book: KeyBook) {
        let keep = |target: &Target| match target {
            Target::Index => true,
            Target::Instrument(instrument) => book.key(*instrument).is_some(),
        };
        self.quotes.retain(|target, _| keep(target));
        self.candles.retain(|target, _| keep(target));
        self.book = Some(book);
    }

    /// Notes where the feed stands.
    pub fn set_stage(&mut self, stage: Stage) {
        self.stage = Some(stage);
    }

    /// Notes that the feed stopped by itself. The prices stay, shown as
    /// stale in the session.
    pub fn set_ended(&mut self) {
        self.stage = None;
    }

    /// Takes one decoded frame that arrived `at`.
    pub fn apply(&mut self, frame: &Frame, at: IstDateTime) {
        for segment in &frame.segments {
            if segment.segment == "NSE_FO" {
                self.phase = segment.phase;
            }
        }
        let Some(book) = self.book.as_ref() else {
            return;
        };
        let known: Vec<(Target, &flinttrade_feed::decode::Quote)> = frame
            .quotes
            .iter()
            .filter_map(|quote| book.target(&quote.key).map(|target| (target, quote)))
            .collect();
        for (target, quote) in known {
            let entry = self.quotes.get(&target).copied();
            let last = quote.last_price.or(entry.map(|e| e.last));
            let Some(last) = last else {
                continue;
            };
            self.quotes.insert(
                target,
                LiveQuote {
                    last,
                    prev_close: quote.previous_close.or(entry.and_then(|e| e.prev_close)),
                    traded_at: quote.last_traded_at.or(entry.and_then(|e| e.traded_at)),
                },
            );
            if quote.last_price.is_some() {
                self.last_price_at = Some(at);
            }
            if frame.kind == FrameKind::Snapshot {
                self.builder.baseline(quote);
            } else if let Some(closed) = self.builder.push(quote) {
                self.keep(target, closed);
            }
        }
        self.close_through(at);
    }

    /// Closes every candle whose minute has ended by `now`.
    pub fn close_through(&mut self, now: IstDateTime) {
        let Some(book) = self.book.as_ref() else {
            return;
        };
        let closed: Vec<(Target, FeedCandle)> = self
            .builder
            .close_through(now)
            .into_iter()
            .filter_map(|candle| book.target(&candle.key).map(|t| (t, candle)))
            .collect();
        for (target, candle) in closed {
            self.keep(target, candle);
        }
    }

    fn keep(&mut self, target: Target, candle: FeedCandle) {
        let list = self.candles.entry(target).or_default();
        list.push_back(candle);
        while list.len() > MAX_CANDLES {
            list.pop_front();
            *self.dropped.entry(target).or_default() += 1;
        }
    }

    /// `instrument`'s prices.
    #[must_use]
    pub fn live_quote(&self, instrument: Instrument) -> Option<LiveQuote> {
        self.quotes.get(&Target::Instrument(instrument)).copied()
    }

    /// The index's prices.
    #[must_use]
    pub fn index(&self) -> Option<LiveQuote> {
        self.quotes.get(&Target::Index).copied()
    }

    /// `instrument`'s last price and previous close, as the watchlists
    /// show them.
    #[must_use]
    pub fn quote(&self, instrument: Instrument) -> Option<Quote> {
        self.live_quote(instrument).map(|q| Quote {
            last: q.last,
            prev_close: q.prev_close,
        })
    }

    /// The strike nearest the future (or the index, before the future has
    /// traded), on the chain's step.
    #[must_use]
    pub fn atm_strike(&self) -> Option<u32> {
        let spot = self
            .live_quote(Instrument::Future)
            .or_else(|| self.index())?
            .last;
        let step = Decimal::try_from(STRIKE_STEP).ok()?;
        ((spot / step).round() * step).to_u32()
    }

    /// `instrument`'s candles for the chart: the closed ones and the one
    /// being built, oldest first. Decimals become floats here and only here,
    /// for drawing. `None` while it has no price.
    #[must_use]
    pub fn series(&self, instrument: Instrument) -> Option<Series> {
        let quote = self.live_quote(instrument)?;
        let target = Target::Instrument(instrument);
        let building = self
            .book
            .as_ref()
            .and_then(|book| book.key(instrument))
            .and_then(|key| self.builder.building(key));
        let candles: Vec<Candle> = self
            .candles
            .get(&target)
            .into_iter()
            .flatten()
            .chain(building)
            .map(drawn)
            .collect();
        Some(Series {
            candles: Rc::new(candles),
            first_index: self.dropped.get(&target).copied().unwrap_or(0),
            last: float(quote.last),
            bar_seconds: 60,
        })
    }

    /// The top bar's feed word at `now`, with the market `open` or not.
    #[must_use]
    ///
    /// Upstox's own word that NSE F&O has closed (a holiday the desk's
    /// calendar does not know, say) counts as closed too.
    pub fn feed_word(&self, now: IstDateTime, open: bool) -> Feed {
        let closed_by_upstox = matches!(
            self.phase,
            Some(MarketPhase::Closed | MarketPhase::ClosingEnd)
        );
        feed_word(
            self.stage,
            self.last_price_at,
            self.has_prices(),
            now,
            open && !closed_by_upstox,
        )
    }
}

/// The top bar's feed word: live while prices arrive in the session, stale
/// after [`STALE_AFTER`] without one (or while reconnecting), the last
/// prices once the market has closed, and no prices while nothing runs.
#[must_use]
pub fn feed_word(
    stage: Option<Stage>,
    last_price_at: Option<IstDateTime>,
    has_prices: bool,
    now: IstDateTime,
    open: bool,
) -> Feed {
    let Some(stage) = stage else {
        return if has_prices && !open {
            Feed::Closed
        } else if has_prices {
            Feed::Stale
        } else {
            Feed::NotConnected
        };
    };
    if !open || stage == Stage::Closed {
        return if has_prices {
            Feed::Closed
        } else {
            Feed::NotConnected
        };
    }
    match stage {
        Stage::Streaming => {
            let fresh = last_price_at.is_some_and(|at| {
                let quiet = (now.as_offset() - at.as_offset()).whole_seconds();
                quiet <= STALE_AFTER.as_secs().cast_signed()
            });
            if fresh {
                Feed::Live
            } else if has_prices {
                Feed::Stale
            } else {
                Feed::NotConnected
            }
        }
        Stage::Connecting | Stage::Retrying if has_prices => Feed::Stale,
        _ => Feed::NotConnected,
    }
}

fn float(value: Decimal) -> f64 {
    f64::try_from(value).unwrap_or_default()
}

/// A feed candle as the chart draws it.
fn drawn(candle: &FeedCandle) -> Candle {
    Candle {
        time: candle.start,
        open: float(candle.open),
        high: float(candle.high),
        low: float(candle.low),
        close: float(candle.close),
        volume: candle.volume,
    }
}
