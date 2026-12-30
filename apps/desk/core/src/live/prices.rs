//! The live market the chart, the watchlists, the option chain, the open
//! interest widget and the depth widget read: each instrument's last price
//! and previous close as exact decimals, its one-minute candles from
//! [`flinttrade_feed::candle::CandleBuilder`]; for what the chain, the open
//! interest widget and the depth widget show, the volume, open interest,
//! IV, Greeks and depth the stream carries at those details
//! ([`LiveDetail`]); and each contract's first open interest of the day,
//! which the open interest widget counts its change from
//! ([`super::baseline`], in memory only). All of it comes
//! from the engine's price stream (FlintTrade's common price model, already
//! exact and in IST). Prices become `f64` only where they are drawn
//! ([`LivePrices::series`]).

use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{self, Calendar, Venue, is_market_open};
use flinttrade_feed::candle::{Candle as FeedCandle, CandleBuilder};
use flinttrade_feed::model::{DepthLevel, Detail, Greeks, InstrumentId, Quote as FeedQuote};
use flinttrade_view::engine::{MarketState, PriceGreeks, PriceLevel, PriceQuote};
use flinttrade_view::model::Feed;
use time::Time;

use super::baseline::{OiBaseline, OiBaselines};
use super::book::{IdBook, Target};
use super::history::Length;
use super::source::Stage;
use crate::candles::{Candle, Series};
use crate::feed::MAX_CANDLES;
use crate::instrument::Instrument;
use crate::quotes::Quote;
use crate::underlying::{Strike, Underlying, nearest};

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
    /// When the desk last received a price for it, by the desk's clock.
    pub seen_at: IstDateTime,
}

/// What more than the last price the stream carries for one instrument, at
/// the `greeks` detail (an option chain's strike) or the `depth` detail
/// (what a depth widget shows): kept as last sent, so a closed market keeps
/// showing the last values.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LiveDetail {
    /// Volume traded today, cumulative, in units.
    pub volume: Option<u64>,
    /// Open interest, as the broker sends it (Upstox: in units).
    pub open_interest: Option<u64>,
    /// IV and the Greeks, as the broker sends them.
    pub greeks: Option<PriceGreeks>,
    /// Depth, best level first: the best bid and ask at the `greeks`
    /// detail, five levels at the `depth` detail. Prices exact.
    pub depth: Vec<PriceLevel>,
    /// When the desk last received any of these, by its clock.
    pub seen_at: Option<IstDateTime>,
}

impl LiveDetail {
    /// Takes what `quote` carries; what it leaves out keeps its last value.
    fn take(&mut self, quote: &PriceQuote, at: IstDateTime) {
        let mut took = false;
        if let Some(volume) = quote.volume {
            self.volume = Some(volume);
            took = true;
        }
        if let Some(oi) = quote.open_interest {
            self.open_interest = Some(oi);
            took = true;
        }
        if let Some(greeks) = quote.greeks {
            self.greeks = Some(greeks);
            took = true;
        }
        if !quote.depth.is_empty() {
            self.depth.clone_from(&quote.depth);
            took = true;
        }
        if took {
            self.seen_at = Some(at);
        }
    }

    /// The best bid and ask prices, when the book has them.
    #[must_use]
    pub fn best(&self) -> (Option<Decimal>, Option<Decimal>) {
        self.depth
            .first()
            .map_or((None, None), |level| (level.bid_price, level.ask_price))
    }
}

/// Why the live market has no price a Practice order may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceRefusal {
    /// The engine has not named this instrument's contract, or its lot.
    NoContract,
    /// No price has arrived for it, or the prices are not streaming now.
    NoPrice,
    /// Its last price arrived more than [`STALE_AFTER`] ago.
    Stale,
    /// At the market, and the engine has not said what step its prices move
    /// in, so the limit just past the best price cannot be worked out.
    NoStep,
}

/// The live market.
#[derive(Debug, Clone, Default)]
pub struct LivePrices {
    book: Option<IdBook>,
    quotes: BTreeMap<Target, LiveQuote>,
    details: BTreeMap<Target, LiveDetail>,
    candles: BTreeMap<Target, VecDeque<Kept>>,
    /// The past candles read from the engine, by their length.
    past: BTreeMap<(Target, Length), Vec<Candle>>,
    /// How many times past one-minute candles were taken.
    past_reads: u64,
    dropped: BTreeMap<Target, u64>,
    builder: CandleBuilder,
    /// The first and last trades, by trade time, of the candle being built
    /// for each instrument id, with that candle's minute.
    building_ends: BTreeMap<InstrumentId, (IstDateTime, Ends)>,
    /// When a price last arrived, by the desk's clock.
    last_price_at: Option<IstDateTime>,
    /// Where the feed stands; `None` while it is not running.
    stage: Option<Stage>,
    /// Whether the broker's last market status for NFO said it has closed.
    nfo_closed: bool,
    /// Each contract's first open interest of the day, for the change in
    /// open interest; in memory only.
    oi_baselines: OiBaselines,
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
    /// though the desk still calls the new one [`Instrument::NIFTY_FUT`] (or
    /// the new expiry's option at that strike by the same name).
    pub fn set_book(&mut self, book: IdBook) {
        let old = self.book.take();
        let keep = |target: &Target| {
            let now = book.id_of(*target);
            now.is_some() && old.as_ref().is_some_and(|old| old.id_of(*target) == now)
        };
        self.quotes.retain(|target, _| keep(target));
        self.details.retain(|target, _| keep(target));
        self.candles.retain(|target, _| keep(target));
        self.past.retain(|(target, _), _| keep(target));
        self.dropped.retain(|target, _| keep(target));
        self.oi_baselines.keep_named(&book);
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
        // The book's side is kept even before the first trade.
        let carries_more = quote.volume.is_some()
            || quote.open_interest.is_some()
            || quote.greeks.is_some()
            || !quote.depth.is_empty();
        if carries_more {
            self.details.entry(target).or_default().take(quote, at);
        }
        if let Some(open_interest) = quote.open_interest {
            self.oi_baselines
                .note(&quote_model.instrument, open_interest, at);
        }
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
                seen_at: match (quote.last_price, entry) {
                    (None, Some(e)) => e.seen_at,
                    _ => at,
                },
            },
        );
        if quote.last_price.is_some() {
            self.last_price_at = Some(at);
        }
        if quote.snapshot {
            self.builder.baseline(&quote_model);
            return;
        }
        let id = &quote_model.instrument;
        if let Some(closed) = self.builder.push(&quote_model) {
            // Its ends are read before the new minute's trade is noted.
            let ends = self.take_ends(&closed);
            self.keep(target, closed, ends);
        }
        self.note_trade(id, quote.last_price, quote.last_traded_at);
    }

    /// Notes a priced trade at `traded_at` among the ends of the candle
    /// being built for `id`, when it is of that candle's minute (a late
    /// trade of an earlier minute, or one outside the session, is not in
    /// it).
    fn note_trade(
        &mut self,
        id: &InstrumentId,
        price: Option<Decimal>,
        traded_at: Option<IstDateTime>,
    ) {
        let (Some(price), Some(at)) = (price, traded_at) else {
            return;
        };
        let Some(start) = self.builder.building(id).map(|candle| candle.start) else {
            return;
        };
        if minute_of(at) != start {
            return;
        }
        match self.building_ends.get_mut(id) {
            Some((minute, ends)) if *minute == start => ends.take(at, price),
            _ => {
                self.building_ends
                    .insert(id.clone(), (start, Ends::new(at, price)));
            }
        }
    }

    /// The ends noted for `candle`, which has just closed, and no longer
    /// for the one being built.
    fn take_ends(&mut self, candle: &FeedCandle) -> Ends {
        self.building_ends
            .remove(&candle.instrument)
            .filter(|(minute, _)| *minute == candle.start)
            .map_or_else(|| Ends::of(candle), |(_, ends)| ends)
    }

    /// The ends noted for the candle being built, `candle`.
    fn ends_of_building(&self, candle: &FeedCandle) -> Ends {
        self.building_ends
            .get(&candle.instrument)
            .filter(|(minute, _)| *minute == candle.start)
            .map_or_else(|| Ends::of(candle), |(_, ends)| *ends)
    }

    /// Closes every candle whose minute ended at least [`CLOSE_GRACE`]
    /// before `now`, for instruments that have not traded since.
    pub fn close_through(&mut self, now: IstDateTime) {
        if self.book.is_none() {
            return;
        }
        let grace = time::Duration::seconds(CLOSE_GRACE.as_secs().cast_signed());
        let closed = self
            .builder
            .close_through(IstDateTime::from_offset(now.as_offset() - grace));
        for candle in closed {
            let ends = self.take_ends(&candle);
            let target = self
                .book
                .as_ref()
                .and_then(|book| book.target(&candle.instrument));
            if let Some(target) = target {
                self.keep(target, candle, ends);
            }
        }
    }

    /// Keeps a closed candle, its open and close those of its first and
    /// last trades by trade time (`ends`). A minute that closed already (a
    /// trade of it came later than [`CLOSE_GRACE`]) takes the late trades
    /// into its candle instead of drawing a second one.
    fn keep(&mut self, target: Target, candle: FeedCandle, ends: Ends) {
        let later = Kept::new(candle, ends);
        let list = self.candles.entry(target).or_default();
        if let Some(kept) = list
            .iter_mut()
            .rev()
            .find(|kept| kept.candle.start == later.candle.start)
        {
            kept.fold(&later);
            return;
        }
        let at = list.partition_point(|kept| kept.candle.start < later.candle.start);
        list.insert(at, later);
        while list.len() > MAX_CANDLES {
            list.pop_front();
            *self.dropped.entry(target).or_default() += 1;
        }
    }

    /// What `instrument`'s prices are kept under.
    fn target(&self, instrument: Instrument) -> Target {
        let book = self.book.as_ref();
        Target::Instrument(book.map_or(instrument, |book| book.named(instrument)))
    }

    /// `instrument`'s prices.
    #[must_use]
    pub fn live_quote(&self, instrument: Instrument) -> Option<LiveQuote> {
        self.quotes.get(&self.target(instrument)).copied()
    }

    /// What more than the last price the stream sent for `instrument`.
    #[must_use]
    pub fn detail(&self, instrument: Instrument) -> Option<&LiveDetail> {
        self.details.get(&self.target(instrument))
    }

    /// `instrument`'s first open interest of the day, when the desk has
    /// seen one ([`OiBaselines`]).
    #[must_use]
    pub fn oi_baseline(&self, instrument: Instrument) -> Option<OiBaseline> {
        let id = self.book.as_ref()?.id(instrument)?;
        self.oi_baselines.of(id)
    }

    /// Takes the day's first open interest figures out, leaving none: the
    /// desk keeps them while the prices stop and start again.
    pub fn take_oi_baselines(&mut self) -> OiBaselines {
        std::mem::take(&mut self.oi_baselines)
    }

    /// Puts back figures [`Self::take_oi_baselines`] took, before the
    /// book is known; a book taken later keeps only the contracts it names.
    pub fn restore_oi_baselines(&mut self, baselines: OiBaselines) {
        self.oi_baselines = baselines;
        if let Some(book) = &self.book {
            self.oi_baselines.keep_named(book);
        }
    }

    /// The day's ids and contracts, once the engine has named them.
    #[must_use]
    pub const fn book(&self) -> Option<&IdBook> {
        self.book.as_ref()
    }

    /// The price a Practice order for `instrument` may use at `now`: its
    /// last price, while the prices stream and it arrived in the last
    /// [`STALE_AFTER`]. Never a price from the test market, a candle or a
    /// close.
    ///
    /// # Errors
    ///
    /// Why there is no such price.
    pub fn order_price(
        &self,
        instrument: Instrument,
        now: IstDateTime,
    ) -> Result<Decimal, PriceRefusal> {
        let book = self.book.as_ref().ok_or(PriceRefusal::NoContract)?;
        book.id(instrument).ok_or(PriceRefusal::NoContract)?;
        if self.stage != Some(Stage::Streaming) {
            return Err(PriceRefusal::NoPrice);
        }
        let quote = self.live_quote(instrument).ok_or(PriceRefusal::NoPrice)?;
        let age = (now.as_offset() - quote.seen_at.as_offset()).whole_seconds();
        if !(0..=STALE_AFTER.as_secs().cast_signed()).contains(&age) {
            return Err(PriceRefusal::Stale);
        }
        if quote.last <= Decimal::ZERO {
            return Err(PriceRefusal::NoPrice);
        }
        Ok(quote.last)
    }

    /// The best price an order on `side` would meet at `now`: the lowest
    /// ask for a buy, the highest bid for a sell. `None` when the book has
    /// none or it arrived more than [`STALE_AFTER`] ago.
    #[must_use]
    pub fn best_against(
        &self,
        instrument: Instrument,
        side: Side,
        now: IstDateTime,
    ) -> Option<Decimal> {
        let detail = self.detail(instrument)?;
        let age = (now.as_offset() - detail.seen_at?.as_offset()).whole_seconds();
        if !(0..=STALE_AFTER.as_secs().cast_signed()).contains(&age) {
            return None;
        }
        let (bid, ask) = detail.best();
        match side {
            Side::Buy => ask,
            Side::Sell => bid,
        }
        .filter(|price| *price > Decimal::ZERO)
    }

    /// The prices of the index or the share `underlying` names. A commodity
    /// has no price of its own: it is the future its options turn into.
    #[must_use]
    pub fn spot(&self, underlying: Underlying) -> Option<LiveQuote> {
        self.quotes.get(&self.spot_target(underlying)).copied()
    }

    /// What `underlying`'s spot is kept as.
    fn spot_target(&self, underlying: Underlying) -> Target {
        let index = Target::Index(underlying);
        if let Some(share) = underlying.share() {
            return Target::Instrument(Instrument::Share(share));
        }
        // A commodity's can be its nearest future, which has one id.
        self.book
            .as_ref()
            .and_then(|book| book.target(book.id_of(index)?))
            .unwrap_or(index)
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

    /// The prices of the future `underlying`'s options follow: its nearest,
    /// or the one a commodity's options turn into.
    #[must_use]
    pub fn options_follow(&self, underlying: Underlying) -> Option<LiveQuote> {
        underlying
            .commodity()
            .and_then(|_| self.spot(underlying))
            .or_else(|| self.live_quote(Instrument::future(underlying)))
    }

    /// The listed strike nearest `underlying`'s future (or its spot, before
    /// the future has traded); the higher of two as near.
    #[must_use]
    pub fn atm_strike(&self, underlying: Underlying) -> Option<Strike> {
        let spot = self
            .options_follow(underlying)
            .or_else(|| self.spot(underlying))?
            .last;
        nearest(&self.book.as_ref()?.chain(underlying)?.strikes(), spot)
    }

    /// `instrument`'s candles for the chart: the closed ones and the one
    /// being built, oldest first. Decimals become floats here and only here,
    /// for drawing. `None` while it has no price.
    #[must_use]
    pub fn series(&self, instrument: Instrument) -> Option<Series> {
        self.series_of(self.target(instrument))
    }

    /// Takes past candles of the instrument `id`, oldest first, in place of
    /// any it had of the same times. Ignored when the book no longer names
    /// it.
    pub fn take_past(&mut self, id: &InstrumentId, length: Length, candles: Vec<Candle>) {
        let Some(target) = self.book.as_ref().and_then(|book| book.target(id)) else {
            return;
        };
        let Some(first) = candles.first() else {
            return;
        };
        let kept = self.past.entry((target, length)).or_default();
        kept.truncate(kept.partition_point(|c| c.time < first.time));
        kept.extend(candles);
        if length == Length::Minute {
            self.past_reads += 1;
        }
    }

    /// Goes up each time past one-minute candles are taken, so what was
    /// worked out from the candles before is worked out again.
    #[must_use]
    pub const fn past_reads(&self) -> u64 {
        self.past_reads
    }

    /// `instrument`'s daily candles for the chart, the day under way made
    /// from its minutes. `None` while it has no price.
    #[must_use]
    pub fn day_series(&self, instrument: Instrument) -> Option<Series> {
        let minutes = self.series(instrument)?;
        let past = self.past.get(&(self.target(instrument), Length::Day));
        Some(minutes.days(past.map_or(&[], Vec::as_slice)))
    }

    /// The candles of the index `underlying` names, as [`Self::series`]
    /// gives an instrument's.
    #[must_use]
    pub fn index_series(&self, underlying: Underlying) -> Option<Series> {
        self.series_of(self.spot_target(underlying))
    }

    fn series_of(&self, target: Target) -> Option<Series> {
        let quote = self.quotes.get(&target)?;
        let building = self
            .book
            .as_ref()
            .and_then(|book| book.id_of(target))
            .and_then(|id| self.builder.building(id));
        let kept = self.candles.get(&target);
        let mut candles: Vec<Candle> = kept
            .into_iter()
            .flatten()
            .map(|kept| drawn(&kept.candle))
            .collect();
        if let Some(building) = building {
            let building = Kept::new(building.clone(), self.ends_of_building(building));
            match kept.and_then(VecDeque::back) {
                // A late trade of the last closed minute: drawn in it.
                Some(last) if last.candle.start == building.candle.start => {
                    let mut whole = last.clone();
                    whole.fold(&building);
                    if let Some(slot) = candles.last_mut() {
                        *slot = drawn(&whole.candle);
                    }
                }
                // Of an older minute: drawn once it closes.
                Some(last) if last.candle.start > building.candle.start => {}
                _ => candles.push(drawn(&building.candle)),
            }
        }
        // A finished minute read from the engine has every trade of it; the
        // stream may have joined part way through.
        let mut first_index = self.dropped.get(&target).copied().unwrap_or(0);
        if let Some(past) = self.past.get(&(target, Length::Minute)) {
            candles = joined(past, &candles);
            first_index = 0;
        }
        Some(Series {
            candles: Rc::new(candles),
            first_index,
            last: float(quote.last),
            bar_seconds: 60,
        })
    }

    /// The top bar's feed word at `now`, with the market `open` or not.
    ///
    /// The broker's own word that NFO has closed (a holiday the desk's
    /// calendar does not know, say) counts as closed too. While the desk
    /// follows a commodity or a currency, that market's own hours count as
    /// open too.
    #[must_use]
    pub fn feed_word(&self, now: IstDateTime, open: bool) -> Feed {
        let trades = |exchange, venue| {
            self.book.as_ref().is_some_and(|book| book.has_of(exchange))
                && is_market_open(
                    &Calendar::default(),
                    venue,
                    now,
                    &session::Instrument::SEGMENT,
                )
        };
        let evening = || trades(Exchange::Mcx, Venue::Mcx) || trades(Exchange::Cds, Venue::Cds);
        feed_word(
            self.stage,
            self.last_price_at,
            self.has_prices(),
            now,
            (open && !self.nfo_closed) || evening(),
        )
    }
}

/// `past` and `live` in time order, a time in both from `past`.
fn joined(past: &[Candle], live: &[Candle]) -> Vec<Candle> {
    let mut out = Vec::with_capacity(past.len() + live.len());
    let mut past = past.iter().peekable();
    for candle in live {
        while let Some(before) = past.next_if(|p| p.time <= candle.time) {
            out.push(*before);
        }
        if out
            .last()
            .is_none_or(|last: &Candle| last.time < candle.time)
        {
            out.push(*candle);
        }
    }
    out.extend(past);
    out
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

/// A minute's first and last trades by trade time, each with its price:
/// the candle's open and close. Trades can arrive out of order (a trade
/// early in a minute may arrive after the desk's clock closed it), so the
/// order they arrived in does not decide these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ends {
    first: (IstDateTime, Decimal),
    last: (IstDateTime, Decimal),
}

impl Ends {
    /// One trade's.
    const fn new(at: IstDateTime, price: Decimal) -> Self {
        Self {
            first: (at, price),
            last: (at, price),
        }
    }

    /// `candle`'s own open and close, at its minute's start, when no trade
    /// time was noted for it.
    const fn of(candle: &FeedCandle) -> Self {
        Self {
            first: (candle.start, candle.open),
            last: (candle.start, candle.close),
        }
    }

    /// Takes one more trade. Of two at the same time, the one that arrived
    /// first opens and the one that arrived last closes.
    fn take(&mut self, at: IstDateTime, price: Decimal) {
        self.join(Self::new(at, price));
    }

    /// Takes `later`'s, which arrived after these.
    fn join(&mut self, later: Self) {
        if later.first.0 < self.first.0 {
            self.first = later.first;
        }
        if later.last.0 >= self.last.0 {
            self.last = later.last;
        }
    }
}

/// A closed candle with its first and last trades.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Kept {
    candle: FeedCandle,
    ends: Ends,
}

impl Kept {
    /// `candle` with its open and close taken from `ends`.
    fn new(mut candle: FeedCandle, ends: Ends) -> Self {
        candle.open = ends.first.1;
        candle.close = ends.last.1;
        Self { candle, ends }
    }

    /// Takes `later`, a candle of the same minute built from trades that
    /// arrived after this one closed. High, low and volume always merge;
    /// the open and close are those of the earliest and latest trades by
    /// trade time, whichever candle they are in.
    fn fold(&mut self, later: &Self) {
        let kept = &mut self.candle;
        kept.high = kept.high.max(later.candle.high);
        kept.low = kept.low.min(later.candle.low);
        kept.volume = kept.volume.saturating_add(later.candle.volume);
        self.ends.join(later.ends);
        kept.open = self.ends.first.1;
        kept.close = self.ends.last.1;
    }
}

/// The start of the minute `at` falls in.
fn minute_of(at: IstDateTime) -> IstDateTime {
    let time = at.time();
    let start = Time::from_hms(time.hour(), time.minute(), 0).unwrap_or(time);
    IstDateTime::new(at.date(), start)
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
