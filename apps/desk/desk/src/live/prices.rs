//! The live market the chart and the watchlists read: each instrument's
//! last price and previous close as exact decimals, and its one-minute
//! candles from [`flinttrade_feed::candle::CandleBuilder`], fed by the
//! engine's price stream (FlintTrade's common price model, already exact
//! and in IST). Prices become `f64` only where the chart draws them
//! ([`LivePrices::series`]).

use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::candle::{Candle as FeedCandle, CandleBuilder};
use flinttrade_feed::model::{DepthLevel, Detail, Greeks, InstrumentId, Quote as FeedQuote};
use flinttrade_ui::chart::{Candle, Series};
use flinttrade_view::engine::{MarketState, PriceQuote};
use flinttrade_view::model::Feed;
use rust_decimal::RoundingStrategy;
use rust_decimal::prelude::ToPrimitive as _;

use super::book::{IdBook, Target};
use super::source::Stage;
use crate::feed::{MAX_CANDLES, STRIKE_STEP};
use crate::instrument::Instrument;
use crate::quotes::Quote;

/// How long without a price during the session before the top bar says the
/// prices are stale.
pub const STALE_AFTER: Duration = Duration::from_secs(30);
/// How long past a minute's end the desk's clock waits before it closes
/// that minute's candle for an instrument that has not traded since: a
/// trade of the minute may still be on its way.
pub const CLOSE_GRACE: Duration = Duration::from_secs(5);

/// One instrument's prices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveQuote {
    /// The last traded price.
    pub last: Decimal,
    /// The previous session's close, when the broker sent it.
    pub prev_close: Option<Decimal>,
    /// When it last traded, IST.
    pub traded_at: Option<IstDateTime>,
}

/// The live market.
#[derive(Debug, Clone, Default)]
pub struct LivePrices {
    book: Option<IdBook>,
    quotes: BTreeMap<Target, LiveQuote>,
    candles: BTreeMap<Target, VecDeque<FeedCandle>>,
    dropped: BTreeMap<Target, u64>,
    builder: CandleBuilder,
    /// When a price last arrived, by the desk's clock.
    last_price_at: Option<IstDateTime>,
    /// Where the feed stands; `None` while it is not running.
    stage: Option<Stage>,
    /// Whether the broker's last market status for NFO said it has closed.
    nfo_closed: bool,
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

    /// Takes a new day's ids. Prices and candles are kept only where the
    /// new book names the very same contract: an option of an expiry that
    /// has passed is dropped, and so is the old future after a roll, even
    /// though the desk still calls the new one [`Instrument::Future`] (or
    /// the new expiry's option at that strike by the same name).
    pub fn set_book(&mut self, book: IdBook) {
        let old = self.book.take();
        let keep = |target: &Target| {
            let now = book.id_of(*target);
            now.is_some() && old.as_ref().is_some_and(|old| old.id_of(*target) == now)
        };
        self.quotes.retain(|target, _| keep(target));
        self.candles.retain(|target, _| keep(target));
        self.dropped.retain(|target, _| keep(target));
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

    /// Takes the broker's market status for one exchange.
    pub fn set_market(&mut self, market: &MarketState) {
        if market.exchange == "NFO" {
            self.nfo_closed = matches!(market.phase.as_str(), "closed" | "closing_end");
        }
    }

    /// Takes one quote from the engine's stream that arrived `at`. A quote
    /// for an instrument the book does not name is ignored.
    ///
    /// Its instrument's candle follows its own trade time: a later minute's
    /// trade closes the minute before. Another instrument's quote never
    /// closes this one's minute, so a trade at the end of a minute that
    /// arrives after another instrument's next minute has begun still
    /// lands in its own candle.
    pub fn apply(&mut self, quote: &PriceQuote, at: IstDateTime) {
        let Some(book) = self.book.as_ref() else {
            return;
        };
        let Some(quote_model) = model_quote(quote) else {
            return;
        };
        let Some(target) = book.target(&quote_model.instrument) else {
            return;
        };
        let entry = self.quotes.get(&target).copied();
        let Some(last) = quote.last_price.or(entry.map(|e| e.last)) else {
            return;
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
        if quote.snapshot {
            self.builder.baseline(&quote_model);
        } else if let Some(closed) = self.builder.push(&quote_model) {
            self.keep(target, closed);
        }
    }

    /// Closes every candle whose minute ended at least [`CLOSE_GRACE`]
    /// before `now`, for instruments that have not traded since.
    pub fn close_through(&mut self, now: IstDateTime) {
        let Some(book) = self.book.as_ref() else {
            return;
        };
        let grace = time::Duration::seconds(CLOSE_GRACE.as_secs().cast_signed());
        let closed: Vec<(Target, FeedCandle)> = self
            .builder
            .close_through(IstDateTime::from_offset(now.as_offset() - grace))
            .into_iter()
            .filter_map(|candle| book.target(&candle.instrument).map(|t| (t, candle)))
            .collect();
        for (target, candle) in closed {
            self.keep(target, candle);
        }
    }

    /// Keeps a closed candle. A minute that closed already (a trade of it
    /// came later than [`CLOSE_GRACE`]) takes the late trades into its
    /// candle instead of drawing a second one.
    fn keep(&mut self, target: Target, candle: FeedCandle) {
        let list = self.candles.entry(target).or_default();
        if let Some(kept) = list
            .iter_mut()
            .rev()
            .find(|kept| kept.start == candle.start)
        {
            fold(kept, &candle);
            return;
        }
        let at = list.partition_point(|kept| kept.start < candle.start);
        list.insert(at, candle);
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
        // Half way between two strikes goes up, as on the rest of the
        // desk's strike grid.
        ((spot / step).round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero) * step)
            .to_u32()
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
            .and_then(|book| book.id(instrument))
            .and_then(|id| self.builder.building(id));
        let kept = self.candles.get(&target);
        let mut candles: Vec<Candle> = kept.into_iter().flatten().map(drawn).collect();
        if let Some(building) = building {
            match kept.and_then(VecDeque::back) {
                // A late trade of the last closed minute: drawn in it.
                Some(last) if last.start == building.start => {
                    let mut joined = last.clone();
                    fold(&mut joined, building);
                    if let Some(slot) = candles.last_mut() {
                        *slot = drawn(&joined);
                    }
                }
                // Of an older minute: drawn once it closes.
                Some(last) if last.start > building.start => {}
                _ => candles.push(drawn(building)),
            }
        }
        Some(Series {
            candles: Rc::new(candles),
            first_index: self.dropped.get(&target).copied().unwrap_or(0),
            last: float(quote.last),
            bar_seconds: 60,
        })
    }

    /// The top bar's feed word at `now`, with the market `open` or not.
    ///
    /// The broker's own word that NFO has closed (a holiday the desk's
    /// calendar does not know, say) counts as closed too.
    #[must_use]
    pub fn feed_word(&self, now: IstDateTime, open: bool) -> Feed {
        feed_word(
            self.stage,
            self.last_price_at,
            self.has_prices(),
            now,
            open && !self.nfo_closed,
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

/// A streamed quote in `flinttrade-feed`'s model, for the candle builder;
/// `None` when its instrument does not read as an id.
fn model_quote(quote: &PriceQuote) -> Option<FeedQuote> {
    Some(FeedQuote {
        instrument: quote.instrument.parse::<InstrumentId>().ok()?,
        detail: quote.detail.as_deref().and_then(Detail::from_code),
        last_price: quote.last_price,
        last_quantity: quote.last_quantity,
        last_traded_at: quote.last_traded_at,
        previous_close: quote.previous_close,
        volume: quote.volume,
        open_interest: quote.open_interest,
        greeks: quote.greeks.map(|g| Greeks {
            iv: g.iv,
            delta: g.delta,
            gamma: g.gamma,
            theta: g.theta,
            vega: g.vega,
        }),
        depth: quote
            .depth
            .iter()
            .map(|level| DepthLevel {
                bid_price: level.bid_price,
                bid_quantity: level.bid_quantity,
                ask_price: level.ask_price,
                ask_quantity: level.ask_quantity,
            })
            .collect(),
    })
}

/// Takes `later`, a candle of the same minute built from trades that came
/// after `kept` closed, into `kept`.
fn fold(kept: &mut FeedCandle, later: &FeedCandle) {
    kept.high = kept.high.max(later.high);
    kept.low = kept.low.min(later.low);
    kept.close = later.close;
    kept.volume = kept.volume.saturating_add(later.volume);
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
