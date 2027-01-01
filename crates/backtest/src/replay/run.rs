//! The walk over the candles that every replay shares: when a candle becomes
//! known, the intraday square-off, the day's end and the expiry.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Product;
use flinttrade_core::data::bar::check_bar;
use flinttrade_core::instrument::InstrumentKind;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::charges::{ChargeExchange, Segment, classify_fill};

use super::market::{Done, Market};
use super::{Brokerage, Candle, Cause, Margin, Perpetual, PlayError, Replay, Setup};
use crate::money;

/// A moment at which a strategy decides.
pub(super) struct Moment<'a> {
    pub now: IstDateTime,
    /// Every candle known by now; the last is the new one.
    pub candles: &'a [Candle],
    /// The candle that trades next.
    pub next: usize,
}

/// Whoever keeps a strategy's orders.
pub(super) trait Desk {
    /// Asks the strategy and takes its orders.
    fn decide(&mut self, market: &mut Market<'_>, moment: &Moment<'_>) -> Result<(), PlayError>;

    /// A candle begins.
    fn begin(&mut self, _candle: &Candle) {}

    /// A candle in which nothing traded.
    fn pass(&mut self, candle: &Candle);

    /// A candle in which orders may trade.
    fn trade(&mut self, market: &mut Market<'_>, candle: &Candle) -> Result<(), PlayError>;

    /// The replay closed the whole position itself.
    fn flattened(&mut self, done: &Done);

    /// It is past the intraday square-off time.
    fn squared_off(&mut self, at: IstDateTime);

    /// No order outlives this moment: an intraday day or the contract ended.
    fn finish(&mut self, at: IstDateTime);
}

pub(super) fn check(
    setup: &Setup,
    candles: &[Candle],
) -> Result<Option<(ChargeExchange, Segment)>, PlayError> {
    let instrument = &setup.instrument;
    instrument.validate()?;
    if instrument.kind == InstrumentKind::Index {
        return Err(PlayError::NotTraded);
    }
    let fits = match setup.product {
        Product::Mis => true,
        Product::Cnc | Product::Mtf => instrument.kind == InstrumentKind::Equity,
        Product::Nrml => instrument.kind.is_derivative(),
    };
    if !fits {
        return Err(PlayError::Product(setup.product));
    }
    if setup.product == Product::Mis && setup.square_off.is_none() {
        return Err(PlayError::NoSquareOff);
    }
    let negative = |value: Decimal| value < Decimal::ZERO;
    if setup.capital <= Decimal::ZERO {
        return Err(PlayError::Setting("capital must be above zero"));
    }
    if setup.cost_multiple == 0 {
        return Err(PlayError::Setting("cost_multiple must be at least 1"));
    }
    if negative(setup.slippage.fraction)
        || matches!(&setup.brokerage, Brokerage::Own(fee)
            if [fee.flat, fee.pct, fee.minimum, fee.per_lot]
                .into_iter()
                .flatten()
                .any(negative))
    {
        return Err(PlayError::Setting("costs cannot be negative"));
    }
    if let Margin::Fraction(margin) | Margin::PerLot(margin) = setup.margin
        && margin <= Decimal::ZERO
    {
        return Err(PlayError::Setting("margin must be above zero"));
    }
    let charge = match &setup.perpetual {
        // The exchange's own fee is all there is.
        Some(perpetual) if Perpetual::is_traded(setup) => {
            perpetual.check(setup)?;
            None
        }
        None if !Perpetual::is_traded(setup) => {
            let (exchange, segment) = classify_fill(
                &instrument.symbol,
                instrument.id.exchange().code(),
                setup.product.code(),
            )
            .map_err(PlayError::NoCharges)?;
            let segment = setup.fund.map_or(segment, |kind| segment.of_fund(kind));
            Some((exchange, segment))
        }
        _ => {
            return Err(PlayError::Setting(
                "a perpetual needs its terms, and nothing else has them",
            ));
        }
    };

    if candles.is_empty() {
        return Err(PlayError::NoCandles);
    }
    let sign = instrument.price_sign();
    for (index, candle) in candles.iter().enumerate() {
        check_bar(&candle.bar, sign).map_err(|fault| PlayError::BadCandle {
            candle: index,
            fault,
        })?;
        let before = index.checked_sub(1).map(|before| &candles[before]);
        if candle.end_at <= candle.open_at
            || before.is_some_and(|before| candle.open_at < before.end_at)
        {
            return Err(PlayError::OutOfOrder { candle: index });
        }
        if candle.known_at < candle.end_at
            || before.is_some_and(|before| candle.known_at < before.known_at)
        {
            return Err(PlayError::KnownTooEarly { candle: index });
        }
        if instrument
            .expiry
            .is_some_and(|expiry| candle.open_at.date() > expiry)
        {
            return Err(PlayError::AfterExpiry { candle: index });
        }
    }
    Ok(charge)
}

/// Plays the first `length` candles. The rest only tell the replay which
/// candle ends a day, so a day cut short does not look finished.
pub(super) fn walk(
    setup: &Setup,
    all: &[Candle],
    length: usize,
    desk: &mut impl Desk,
) -> Result<Replay, PlayError> {
    let charge = check(setup, all)?;
    let mut market = Market::new(setup, charge)?;
    let candles = &all[..length];
    let mut equity = Vec::with_capacity(candles.len());
    // Candles the strategy has been shown.
    let mut shown = 0;

    // One step past the last candle, for the decisions still due.
    for next in 0..=candles.len() {
        let opens = candles.get(next).map(|candle| candle.open_at);
        while shown < next && opens.is_none_or(|opens| candles[shown].known_at <= opens) {
            // The strategy is asked between candles, when what filled on the
            // last one is settled and known.
            let moment = Moment {
                now: candles[shown].known_at.max(candles[next - 1].end_at),
                candles: &candles[..=shown],
                next,
            };
            desk.decide(&mut market, &moment)?;
            shown += 1;
        }
        let Some(candle) = candles.get(next) else {
            break;
        };
        let day = candle.open_at.date();
        let day_ends = all
            .get(next + 1)
            .is_none_or(|after| after.open_at.date() != day);
        step(&mut market, desk, candle, day_ends)?;
        equity.push((
            candle.end_at,
            market
                .book
                .equity(candle.bar.close, market.per_unit(day)?)?,
        ));
    }

    let unfinished = match candles.last() {
        Some(candle) => {
            let per_unit = market.per_unit(candle.open_at.date())?;
            market
                .book
                .unfinished(candle.bar.close, candle.end_at, per_unit)?
        }
        None => None,
    };
    let last = equity.last().map_or(setup.capital, |&(_, equity)| equity);
    Ok(Replay {
        open: market.book.position(),
        unfinished,
        net: money::sub(last, setup.capital).ok_or(PlayError::Overflow)?,
        charges: market.book.charges,
        slippage: market.book.slippage,
        fills: market.book.fills,
        trades: market.book.trades,
        updates: Vec::new(),
        equity,
        assumed_worst: market.assumed_worst,
        estimated_charges: market.estimated_charges,
        untraded_closes: market.untraded_closes,
        brokerage_left_out: market.brokerage_left_out,
        later_brokerage: market.later_brokerage,
        hidden_candles: market.hidden_candles,
    })
}

/// One candle in the market.
fn step(
    market: &mut Market<'_>,
    desk: &mut impl Desk,
    candle: &Candle,
    day_ends: bool,
) -> Result<(), PlayError> {
    let intraday = market.setup.product == Product::Mis;
    // Some sources fill a quiet minute with a candle that repeats the last
    // price. Nothing can trade in it or be set off by it.
    let quiet = candle.is_quiet();
    market.begin(candle)?;
    desk.begin(candle);
    if let Some(done) = market.take_over(candle.open_at, (candle.bar.open, candle.bar.open))? {
        desk.flattened(&done);
    }

    let squared = intraday
        && market
            .setup
            .square_off
            .is_some_and(|square_off| candle.open_at.time() >= square_off);
    if squared {
        if !quiet
            && let Some(done) = market.flatten(candle.open_at, candle.bar.open, Cause::SquareOff)?
        {
            desk.flattened(&done);
        }
        desk.squared_off(candle.open_at);
    } else if quiet {
        desk.pass(candle);
    } else {
        desk.trade(market, candle)?;
        // A stop that lay nearer has closed the position by now.
        let range = (candle.bar.low, candle.bar.high);
        if let Some(done) = market.take_over(candle.end_at, range)? {
            desk.flattened(&done);
        }
    }
    market.fund(candle.end_at, candle.bar.close)?;

    if !day_ends {
        return Ok(());
    }
    let closed = if intraday {
        if quiet && market.book.position().is_some() {
            market.untraded_closes += 1;
        }
        market.flatten(candle.end_at, candle.bar.close, Cause::DayEnd)?
    } else if market.setup.instrument.expiry == Some(candle.open_at.date()) {
        market.expire(candle.end_at)?
    } else {
        return Ok(());
    };
    if let Some(done) = closed {
        desk.flattened(&done);
    }
    desk.finish(candle.end_at);
    Ok(())
}
