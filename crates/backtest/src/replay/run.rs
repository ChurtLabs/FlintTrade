//! The replay itself.

use std::collections::BTreeSet;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::data::bar::check_bar;
use flinttrade_core::instrument::{InstrumentKind, LotTerms, SettlementKind};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::brokerage::{
    BrokerSegment, Channel, Extra, Fee, broker_rate, extra_charge,
};
use flinttrade_core::orders::charges::{
    ChargeExchange, Component, RateSide, Segment, calculate_leg, classify_fill, lookup_rate,
    option_exercise_stt,
};
use flinttrade_core::orders::tick::is_on_tick;
use time::Date;

use super::book::Book;
use super::fill::{Slip, Terms, Touch};
use super::{
    Brokerage, Candle, Cause, Fill, Margin, Order, OrderState, PlayError, Quantity, Refusal,
    Replay, Request, Setup, Strategy, Update, Validity, View,
};
use crate::money;

/// One call to the strategy, for [`super::find_peek`].
#[derive(Debug)]
pub(super) struct Decision {
    /// The newest candle it was shown.
    pub candle: usize,
    pub at: IstDateTime,
    /// The candle that traded next.
    pub before: usize,
    pub requests: Vec<Request>,
}

/// An order in the market or on its way there.
#[derive(Debug, Clone)]
struct Working {
    id: String,
    /// The entry this order protects, or its own id: orders that share one
    /// cancel each other.
    entry: String,
    cause: Cause,
    terms: Terms,
    /// `None` closes the whole position.
    quantity: Option<Quantity>,
    reduce_only: bool,
    validity: Validity,
    stop: Option<Decimal>,
    target: Option<Decimal>,
    made_at: IstDateTime,
    /// Candles still to let pass.
    wait: u32,
    /// The first day it was in the market.
    day: Option<Date>,
    /// It began inside the current candle, so only its stop may act there.
    new_inside: bool,
}

struct Run<'a> {
    setup: &'a Setup,
    slip: Slip,
    charge: (ChargeExchange, Segment),
    working: Vec<Working>,
    ids: BTreeSet<String>,
    updates: Vec<Update>,
    book: Book,
    assumed_worst: usize,
    estimated_charges: usize,
    untraded_closes: usize,
    brokerage_left_out: usize,
    later_brokerage: usize,
    fee: Option<Fee>,
    fee_from: Option<Date>,
    demat_paid: Option<Date>,
}

impl Replay {
    /// Runs `strategy` over `candles`.
    ///
    /// # Errors
    ///
    /// [`PlayError`] when the input is not something a replay can be honest
    /// about. An order the market would not take is not an error: it is
    /// refused, and the strategy is told.
    pub fn run(
        setup: &Setup,
        candles: &[Candle],
        strategy: &mut impl Strategy,
    ) -> Result<Self, PlayError> {
        play(setup, candles, candles.len(), strategy).map(|(replay, _)| replay)
    }
}

fn check(setup: &Setup, candles: &[Candle]) -> Result<(ChargeExchange, Segment), PlayError> {
    let instrument = &setup.instrument;
    instrument.validate()?;
    if instrument.kind == InstrumentKind::Index {
        return Err(PlayError::NotTraded);
    }
    let fits = match setup.product {
        Product::Mis => true,
        Product::Cnc => instrument.kind == InstrumentKind::Equity,
        Product::Nrml => instrument.kind.is_derivative(),
        Product::Mtf => false,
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
    let charge = classify_fill(
        &instrument.symbol,
        instrument.id.exchange().code(),
        setup.product.code(),
    )
    .map_err(PlayError::NoCharges)?;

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

/// The broker's price for an order, and the day it was read when it is a
/// published one.
fn price_of(setup: &Setup, segment: Segment) -> Result<(Option<Fee>, Option<Date>), PlayError> {
    let (broker, plan) = match &setup.brokerage {
        Brokerage::LeftOut => return Ok((None, None)),
        Brokerage::Own(fee) => return Ok((Some(*fee), None)),
        Brokerage::Published { broker, plan } => (broker, plan.as_deref()),
    };
    let Some(segment) = BrokerSegment::of(segment, setup.product.code()) else {
        return Ok((None, None));
    };
    let rate = broker_rate(broker, plan, segment, Channel::Api).map_err(PlayError::NoCharges)?;
    Ok((rate.map(|rate| rate.fee), rate.map(|rate| rate.read_on)))
}

/// Plays the first `length` candles. The rest only tell the replay which
/// candle ends a day, so a day cut short does not look finished.
pub(super) fn play(
    setup: &Setup,
    all: &[Candle],
    length: usize,
    strategy: &mut impl Strategy,
) -> Result<(Replay, Vec<Decision>), PlayError> {
    let charge = check(setup, all)?;
    let (fee, fee_from) = price_of(setup, charge.1)?;
    let candles = &all[..length];
    let mut run = Run {
        setup,
        slip: Slip {
            slippage: setup.slippage,
            multiple: setup.cost_multiple,
            tick: setup.instrument.tick_size,
            positive: !setup.instrument.price_sign().allows(Decimal::ZERO),
        },
        charge,
        working: Vec::new(),
        ids: BTreeSet::new(),
        updates: Vec::new(),
        book: Book::new(setup.capital),
        assumed_worst: 0,
        estimated_charges: 0,
        untraded_closes: 0,
        brokerage_left_out: 0,
        later_brokerage: 0,
        fee,
        fee_from,
        demat_paid: None,
    };
    let mut equity = Vec::with_capacity(candles.len());
    let mut decisions = Vec::with_capacity(candles.len());
    // Candles the strategy has been shown, and updates it has been told.
    let mut shown = 0;
    let mut told = 0;

    // One step past the last candle, for the decisions still due.
    for next in 0..=candles.len() {
        let opens = candles.get(next).map(|candle| candle.open_at);
        while shown < next && opens.is_none_or(|opens| candles[shown].known_at <= opens) {
            // The strategy is asked between candles, when what filled on the
            // last one is settled and known.
            let now = candles[shown].known_at.max(candles[next - 1].end_at);
            let until = run.updates.len();
            let requests = strategy.decide(&View {
                now,
                candles: &candles[..=shown],
                facts: &setup.facts,
                position: run.book.position(),
                updates: &run.updates[told..until],
            });
            told = until;
            for request in &requests {
                run.accept(request, now);
            }
            decisions.push(Decision {
                candle: shown,
                at: now,
                before: next,
                requests,
            });
            shown += 1;
        }
        let Some(candle) = candles.get(next) else {
            break;
        };
        let day = candle.open_at.date();
        let day_ends = all
            .get(next + 1)
            .is_none_or(|after| after.open_at.date() != day);
        run.trade(candle, day_ends)?;
        equity.push((
            candle.end_at,
            run.book.equity(candle.bar.close, run.per_unit(day)?)?,
        ));
    }

    let last = equity.last().map_or(setup.capital, |&(_, equity)| equity);
    let replay = Replay {
        open: run.book.position(),
        net: money::sub(last, setup.capital).ok_or(PlayError::Overflow)?,
        charges: run.book.charges,
        slippage: run.book.slippage,
        fills: run.book.fills,
        trades: run.book.trades,
        updates: run.updates,
        equity,
        assumed_worst: run.assumed_worst,
        estimated_charges: run.estimated_charges,
        untraded_closes: run.untraded_closes,
        brokerage_left_out: run.brokerage_left_out,
        later_brokerage: run.later_brokerage,
    };
    Ok((replay, decisions))
}

impl Run<'_> {
    fn tell(&mut self, id: &str, at: IstDateTime, state: OrderState) {
        self.updates.push(Update {
            id: id.to_owned(),
            at,
            state,
        });
    }

    fn lots(&self, day: Date) -> Option<&LotTerms> {
        self.setup.instrument.lot_terms(self.rules(day))
    }

    /// The day whose rules apply to a trade on `day`.
    fn rules(&self, day: Date) -> Date {
        self.setup.rules_on.unwrap_or(day)
    }

    /// What one unit is worth for each rupee of price. Before the first lot
    /// size nothing can be held, so the answer is not used.
    fn per_unit(&self, day: Date) -> Result<Decimal, PlayError> {
        self.lots(day).map_or(Ok(Decimal::ONE), |terms| {
            terms
                .price_units_per_lot
                .checked_div(Decimal::from(terms.lot_size))
                .ok_or(PlayError::Overflow)
        })
    }

    fn accept(&mut self, request: &Request, now: IstDateTime) {
        match request {
            Request::Place(order) => {
                let state = match self.refusal(order, now) {
                    Some(reason) => OrderState::Refused(reason),
                    None => {
                        self.working.push(Working {
                            id: order.id.clone(),
                            entry: order.id.clone(),
                            cause: Cause::Order,
                            terms: Terms {
                                side: order.side,
                                order_type: order.order_type,
                                price: order.price,
                                trigger: order.trigger,
                                triggered: false,
                            },
                            quantity: Some(order.quantity),
                            reduce_only: order.reduce_only,
                            validity: order.validity,
                            stop: order.stop,
                            target: order.target,
                            made_at: now,
                            wait: self.setup.late_candles,
                            day: None,
                            new_inside: false,
                        });
                        OrderState::Waiting
                    }
                };
                self.tell(&order.id, now, state);
            }
            Request::Close(id) => {
                let state = if !self.ids.insert(id.clone()) {
                    OrderState::Refused(Refusal::RepeatedId)
                } else if let Some(position) = self.book.position() {
                    self.working.push(Working {
                        id: id.clone(),
                        entry: id.clone(),
                        cause: Cause::Order,
                        terms: Terms {
                            side: position.side.opposite(),
                            order_type: OrderType::Market,
                            price: None,
                            trigger: None,
                            triggered: false,
                        },
                        quantity: None,
                        reduce_only: true,
                        validity: Validity::Day,
                        stop: None,
                        target: None,
                        made_at: now,
                        wait: self.setup.late_candles,
                        day: None,
                        new_inside: false,
                    });
                    OrderState::Waiting
                } else {
                    OrderState::Refused(Refusal::NothingToClose)
                };
                self.tell(id, now, state);
            }
            Request::Cancel(id) => {
                self.drop_orders(now, &OrderState::Cancelled, |order| order.id == *id)
            }
            Request::CancelAll => self.drop_orders(now, &OrderState::Cancelled, |_| true),
        }
    }

    /// Why an order is refused before it reaches the market.
    fn refusal(&mut self, order: &Order, now: IstDateTime) -> Option<Refusal> {
        // An attached exit's id is taken with its entry's.
        let ids = [
            Some(order.id.clone()),
            order.stop.map(|_| format!("{}:stop", order.id)),
            order.target.map(|_| format!("{}:target", order.id)),
        ];
        for id in ids.into_iter().flatten() {
            if !self.ids.insert(id) {
                return Some(Refusal::RepeatedId);
            }
        }
        if self.setup.trade_from.is_some_and(|from| now.date() < from) {
            return Some(Refusal::NotYet);
        }
        if matches!(order.quantity, Quantity::Units(0) | Quantity::Lots(0)) {
            return Some(Refusal::NoQuantity);
        }
        let (needs_price, needs_trigger) = match order.order_type {
            OrderType::Market => (false, false),
            OrderType::Limit => (true, false),
            OrderType::StopLimit => (true, true),
            OrderType::StopMarket => (false, true),
        };
        if needs_price != order.price.is_some() || needs_trigger != order.trigger.is_some() {
            return Some(Refusal::BadPrice);
        }
        let sign = self.setup.instrument.price_sign();
        let tick = self.setup.instrument.tick_size;
        for price in [order.price, order.trigger, order.stop, order.target]
            .into_iter()
            .flatten()
        {
            if !sign.allows(price) {
                return Some(Refusal::BadPrice);
            }
            if !is_on_tick(price, tick).unwrap_or(false) {
                return Some(Refusal::OffTick);
            }
        }
        // A stop, the entry and a target run upwards for a buy, downwards
        // for a sale.
        let ladder: Vec<Decimal> = [order.stop, order.trigger.or(order.price), order.target]
            .into_iter()
            .flatten()
            .collect();
        let in_order = ladder.windows(2).all(|pair| match order.side {
            Side::Buy => pair[0] < pair[1],
            Side::Sell => pair[0] > pair[1],
        });
        (!in_order).then_some(Refusal::BadStop)
    }

    fn drop_orders(
        &mut self,
        at: IstDateTime,
        state: &OrderState,
        which: impl Fn(&Working) -> bool,
    ) {
        let (dropped, kept) = std::mem::take(&mut self.working)
            .into_iter()
            .partition(|order| which(order));
        self.working = kept;
        for order in dropped {
            self.tell(&order.id, at, state.clone());
        }
    }

    /// One candle in the market.
    fn trade(&mut self, candle: &Candle, day_ends: bool) -> Result<(), PlayError> {
        let day = candle.open_at.date();
        let intraday = self.setup.product == Product::Mis;
        // Some sources fill a quiet minute with a candle that repeats the
        // last price. Nothing can trade in it or be set off by it.
        let quiet = candle.bar.volume.is_some_and(|volume| volume.is_zero());
        self.drop_orders(candle.open_at, &OrderState::Lapsed, |order| {
            order.validity == Validity::Day && order.day.is_some_and(|first| first != day)
        });

        let squared = intraday
            && self
                .setup
                .square_off
                .is_some_and(|square_off| candle.open_at.time() >= square_off);
        if squared {
            if !quiet {
                self.flatten(candle.open_at, candle.bar.open, Cause::SquareOff)?;
            }
            self.drop_orders(
                candle.open_at,
                &OrderState::Refused(Refusal::AfterSquareOff),
                |_| true,
            );
        } else if quiet {
            self.pass(candle);
        } else {
            self.at_open(candle)?;
            self.inside(candle)?;
        }

        if day_ends {
            if intraday {
                if quiet && self.book.position().is_some() {
                    self.untraded_closes += 1;
                }
                self.flatten(candle.end_at, candle.bar.close, Cause::DayEnd)?;
                self.drop_orders(candle.end_at, &OrderState::Lapsed, |_| true);
            } else if self.setup.instrument.expiry == Some(day) {
                self.expire(candle.end_at)?;
                self.drop_orders(candle.end_at, &OrderState::Lapsed, |_| true);
            }
        }
        Ok(())
    }

    /// A candle in which nothing traded. A day order's day still counts.
    fn pass(&mut self, candle: &Candle) {
        for order in &mut self.working {
            order.new_inside = false;
            if order.made_at <= candle.open_at && order.wait == 0 {
                order.day.get_or_insert(candle.open_at.date());
            }
        }
    }

    /// Orders that trade at the candle's open, first made first.
    fn at_open(&mut self, candle: &Candle) -> Result<(), PlayError> {
        let day = candle.open_at.date();
        let mut ready = Vec::new();
        for order in &mut self.working {
            order.new_inside = false;
            if order.made_at > candle.open_at {
                continue;
            }
            if order.wait > 0 {
                order.wait -= 1;
                continue;
            }
            order.day.get_or_insert(day);
            ready.push(order.id.clone());
        }
        let mut next = 0;
        while let Some(id) = ready.get(next).cloned() {
            next += 1;
            let Some(order) = self.working.iter().find(|order| order.id == id) else {
                continue;
            };
            let touch = order.terms.at_open(candle.bar.open, &self.slip)?;
            let filled = matches!(touch, Touch::Fills { .. });
            self.act(&id, touch, candle, true)?;
            if filled {
                // The jump that set off an entry may have passed its stop or
                // target too: they meet the same open.
                ready.extend(
                    self.working
                        .iter()
                        .filter(|order| order.entry == id && order.id != id)
                        .map(|order| order.id.clone()),
                );
            }
        }
        Ok(())
    }

    /// Orders that trade after the open: exits by stop, then entries, then
    /// exits by limit, so a doubtful candle ends in the loss.
    fn inside(&mut self, candle: &Candle) -> Result<(), PlayError> {
        for step in 0..3 {
            let mut at = 0;
            // Entries add their own stops to the end, which are then tried
            // in the same step.
            while at < self.working.len() {
                let order = &self.working[at];
                let id = order.id.clone();
                let mine = match (order.reduce_only, order.terms.order_type) {
                    (true, OrderType::StopLimit | OrderType::StopMarket) => {
                        step == 0 || order.new_inside
                    }
                    (true, OrderType::Limit) => step == 2 && !order.new_inside,
                    (true, OrderType::Market) => false,
                    (false, _) => step == 1,
                };
                if !mine || order.day.is_none() {
                    at += 1;
                    continue;
                }
                let touch = order.terms.inside(&candle.bar, &self.slip)?;
                if let Touch::Fills { .. } = touch
                    && order.cause == Cause::Stop
                {
                    self.count_doubt(at, candle)?;
                }
                self.act(&id, touch, candle, false)?;
                // A fill takes orders away: look again from the start of
                // this step. A waiting order is passed.
                if self.working.get(at).is_some_and(|order| order.id == id) {
                    at += 1;
                } else {
                    at = 0;
                }
            }
        }
        Ok(())
    }

    /// Counts a stop whose target lay inside the same candle.
    fn count_doubt(&mut self, stop: usize, candle: &Candle) -> Result<(), PlayError> {
        let entry = &self.working[stop].entry;
        for order in &self.working {
            if order.entry == *entry
                && order.cause == Cause::Target
                && matches!(
                    order.terms.inside(&candle.bar, &self.slip)?,
                    Touch::Fills { .. }
                )
            {
                self.assumed_worst += 1;
                break;
            }
        }
        Ok(())
    }

    /// Carries out what a candle did to an order.
    fn act(
        &mut self,
        id: &str,
        touch: Touch,
        candle: &Candle,
        at_open: bool,
    ) -> Result<(), PlayError> {
        let Some(place) = self.working.iter().position(|order| order.id == id) else {
            return Ok(());
        };
        let (price, from) = match touch {
            Touch::Waits => return Ok(()),
            Touch::Triggered => {
                self.working[place].terms.triggered = true;
                return Ok(());
            }
            Touch::Fills { price, from } => (price, from),
        };
        let day = candle.open_at.date();
        let at = if at_open {
            candle.open_at
        } else {
            candle.end_at
        };
        let order = &self.working[place];
        let units = match self.units(order, day) {
            Ok(units) => units,
            Err(reason) => {
                self.working.remove(place);
                self.tell(id, at, OrderState::Refused(reason));
                return Ok(());
            }
        };
        if candle
            .bar
            .volume
            .is_some_and(|volume| Decimal::from(units) > volume)
        {
            // Too little traded for this order. A stop stays set off.
            let terms = &mut self.working[place].terms;
            match terms.order_type {
                OrderType::StopMarket => terms.order_type = OrderType::Market,
                OrderType::StopLimit => terms.triggered = true,
                OrderType::Market | OrderType::Limit => {}
            }
            return Ok(());
        }
        let side = order.terms.side;
        let charges = self.charges(price, units, side, day)?;
        if !self.can_pay(side, units, price, charges, day)? {
            self.working.remove(place);
            self.tell(id, at, OrderState::Refused(Refusal::NotEnoughMoney));
            return Ok(());
        }

        let order = self.working.remove(place);
        self.fill(
            Fill {
                order: order.id.clone(),
                cause: order.cause,
                at,
                side,
                units,
                price,
                charges,
            },
            from,
            day,
        )?;
        self.tell(id, at, OrderState::Filled { units, price });
        if order.cause != Cause::Order {
            self.drop_orders(at, &OrderState::Cancelled, |other| {
                other.entry == order.entry
            });
        }
        self.protect(&order, units, day, !at_open);
        if self.book.signed() == 0 {
            self.drop_orders(at, &OrderState::Cancelled, |other| other.reduce_only);
        }
        Ok(())
    }

    /// Starts the stop and target attached to an entry that filled.
    fn protect(&mut self, entry: &Working, units: u64, day: Date, new_inside: bool) {
        let exits = [
            (entry.stop, OrderType::StopMarket, Cause::Stop, "stop"),
            (entry.target, OrderType::Limit, Cause::Target, "target"),
        ];
        for (level, order_type, cause, name) in exits {
            let Some(level) = level else { continue };
            let is_limit = order_type == OrderType::Limit;
            self.working.push(Working {
                id: format!("{}:{name}", entry.id),
                entry: entry.id.clone(),
                cause,
                terms: Terms {
                    side: entry.terms.side.opposite(),
                    order_type,
                    price: is_limit.then_some(level),
                    trigger: (!is_limit).then_some(level),
                    triggered: false,
                },
                quantity: Some(Quantity::Units(units)),
                reduce_only: true,
                validity: Validity::UntilCancelled,
                stop: None,
                target: None,
                made_at: entry.made_at,
                wait: 0,
                day: Some(day),
                new_inside,
            });
        }
    }

    /// The units an order trades on `day`.
    fn units(&self, order: &Working, day: Date) -> Result<u64, Refusal> {
        let held = self.book.signed();
        let side = i128::from(order.terms.side.sign());
        let to_close = if held * side < 0 {
            u64::try_from(held.unsigned_abs()).unwrap_or(u64::MAX)
        } else {
            0
        };
        if order.reduce_only && to_close == 0 {
            return Err(Refusal::NothingToClose);
        }
        let lot = self.lots(day).ok_or(Refusal::NoLotSize)?.lot_size;
        let units = match order.quantity {
            None => to_close,
            Some(Quantity::Units(units)) => units,
            Some(Quantity::Lots(lots)) => lots.checked_mul(lot).ok_or(Refusal::NotEnoughMoney)?,
        };
        let units = if order.reduce_only {
            units.min(to_close)
        } else {
            units
        };
        // A whole position closes even when the lot size changed under it.
        if units != to_close && !units.is_multiple_of(lot) {
            return Err(Refusal::PartLot);
        }
        if self.setup.product == Product::Cnc && order.terms.side == Side::Sell && units > to_close
        {
            return Err(Refusal::ShortDelivery);
        }
        Ok(units)
    }

    /// Whether the money covers the position this fill would leave. Making a
    /// position smaller is always allowed.
    fn can_pay(
        &self,
        side: Side,
        units: u64,
        price: Decimal,
        charges: Decimal,
        day: Date,
    ) -> Result<bool, PlayError> {
        let held = self.book.signed();
        let after = held + i128::from(side.sign()) * i128::from(units);
        if after == 0 || (after.signum() == held.signum() && after.abs() < held.abs()) {
            return Ok(true);
        }
        let after = u64::try_from(after.unsigned_abs()).map_err(|_| PlayError::Overflow)?;
        let per_unit = self.per_unit(day)?;
        let value = || {
            money::mul(price.abs(), Decimal::from(after))
                .and_then(|value| money::mul(value, per_unit))
                .ok_or(PlayError::Overflow)
        };
        let needed = match self.setup.margin {
            Margin::Full => value()?,
            Margin::Fraction(fraction) => {
                money::mul(value()?, fraction).ok_or(PlayError::Overflow)?
            }
            Margin::PerLot(rupees) => {
                let lot = self.lots(day).map_or(1, |terms| terms.lot_size);
                money::mul(rupees, Decimal::from(after.div_ceil(lot))).ok_or(PlayError::Overflow)?
            }
        };
        let needed = money::add(needed, charges).ok_or(PlayError::Overflow)?;
        Ok(needed <= self.book.equity(price, per_unit)?)
    }

    /// Charges and brokerage for a fill, at the day's rates.
    fn charges(
        &self,
        price: Decimal,
        units: u64,
        side: Side,
        day: Date,
    ) -> Result<Decimal, PlayError> {
        let (exchange, segment) = self.charge;
        let value = money::mul(price.abs(), Decimal::from(units))
            .and_then(|value| money::mul(value, self.per_unit(day).ok()?))
            .ok_or(PlayError::Overflow)?;
        let lots = units / self.lots(day).map_or(1, |terms| terms.lot_size);
        let brokerage = match self.fee {
            Some(fee) => fee.amount(value, lots).map_err(PlayError::NoCharges)?,
            None => Decimal::ZERO,
        };
        let leg = calculate_leg(
            exchange,
            segment,
            value,
            side,
            self.rules(day),
            brokerage,
            lots,
        )
        .map_err(PlayError::NoCharges)?;
        let sold_shares = self.setup.product == Product::Cnc && side == Side::Sell;
        let extra = if sold_shares && self.demat_paid != Some(day) {
            self.extra(Extra::DematSale, day)?
        } else {
            Decimal::ZERO
        };
        self.times(money::add(leg.total, extra).ok_or(PlayError::Overflow)?)
    }

    /// A published broker's other charge; zero when it publishes none.
    fn extra(&self, kind: Extra, day: Date) -> Result<Decimal, PlayError> {
        let Brokerage::Published { broker, plan } = &self.setup.brokerage else {
            return Ok(Decimal::ZERO);
        };
        extra_charge(broker, plan.as_deref(), kind, self.rules(day))
            .map(Option::unwrap_or_default)
            .map_err(PlayError::NoCharges)
    }

    fn times(&self, cost: Decimal) -> Result<Decimal, PlayError> {
        money::mul(cost, Decimal::from(self.setup.cost_multiple)).ok_or(PlayError::Overflow)
    }

    /// Whether the table's rates for this day start later than the day.
    fn is_estimate(&self, side: Side, day: Date) -> Result<bool, PlayError> {
        let (exchange, segment) = self.charge;
        let day = self.rules(day);
        let side = match side {
            Side::Buy => RateSide::Buy,
            Side::Sell => RateSide::Sell,
        };
        for &component in Component::ALL {
            let rate = lookup_rate(exchange, segment, component, side, day)
                .map_err(PlayError::NoCharges)?;
            if rate.is_some_and(|rate| rate.effective_from > day) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn fill(&mut self, fill: Fill, from: Decimal, day: Date) -> Result<(), PlayError> {
        if fill.cause != Cause::Expiry && self.is_estimate(fill.side, day)? {
            self.estimated_charges += 1;
        }
        if fill.cause != Cause::Expiry {
            self.brokerage_left_out += usize::from(self.fee.is_none());
            self.later_brokerage += usize::from(self.fee_from.is_some_and(|from| day < from));
            if self.setup.product == Product::Cnc && fill.side == Side::Sell {
                self.demat_paid = Some(day);
            }
        }
        let per_unit = self.per_unit(day)?;
        self.book.take(fill, from, per_unit)
    }

    /// Closes whatever is held at the market, whatever the candle's volume:
    /// the broker does this, not the strategy.
    fn flatten(&mut self, at: IstDateTime, market: Decimal, cause: Cause) -> Result<(), PlayError> {
        let Some(position) = self.book.position() else {
            return Ok(());
        };
        let day = at.date();
        let side = position.side.opposite();
        let price = self.slip.apply(market, side)?;
        let mut charges = self.charges(price, position.units, side, day)?;
        if cause == Cause::DayEnd {
            // Nobody closed it at the square-off time, so the broker did.
            let extra = self.times(self.extra(Extra::AutoSquareOff, day)?)?;
            charges = money::add(charges, extra).ok_or(PlayError::Overflow)?;
        }
        self.fill(
            Fill {
                order: String::new(),
                cause,
                at,
                side,
                units: position.units,
                price,
                charges,
            },
            market,
            day,
        )?;
        self.drop_orders(at, &OrderState::Cancelled, |order| order.reduce_only);
        Ok(())
    }

    /// Settles whatever is held when the contract expires.
    fn expire(&mut self, at: IstDateTime) -> Result<(), PlayError> {
        let Some(position) = self.book.position() else {
            return Ok(());
        };
        let instrument = &self.setup.instrument;
        if instrument.settlement != Some(SettlementKind::Cash) {
            return Err(PlayError::DeliverySettlement);
        }
        let day = at.date();
        let side = position.side.opposite();
        let final_price = self
            .setup
            .settlement_price
            .ok_or(PlayError::NoSettlementPrice)?;
        let strike = instrument.strike.unwrap_or_default();
        let gap = money::sub(final_price, strike).ok_or(PlayError::Overflow)?;
        let (price, charges) = match instrument.kind {
            InstrumentKind::Call | InstrumentKind::Put => {
                let worth = if instrument.kind == InstrumentKind::Call {
                    gap
                } else {
                    -gap
                }
                .max(Decimal::ZERO);
                // The buyer pays tax when the option is exercised. Settling
                // is not a trade, so nothing else is charged.
                let charges = if position.side == Side::Buy && worth > Decimal::ZERO {
                    let value = money::mul(worth, Decimal::from(position.units))
                        .and_then(|value| money::mul(value, self.per_unit(day).ok()?))
                        .ok_or(PlayError::Overflow)?;
                    let (exchange, segment) = self.charge;
                    let tax = option_exercise_stt(exchange, segment, value, self.rules(day))
                        .map_err(PlayError::NoCharges)?;
                    self.times(tax)?
                } else {
                    Decimal::ZERO
                };
                (worth, charges)
            }
            // A future is charged as an ordinary closing trade, which is the
            // most it could cost.
            _ => (
                final_price,
                self.charges(final_price, position.units, side, day)?,
            ),
        };
        self.fill(
            Fill {
                order: String::new(),
                cause: Cause::Expiry,
                at,
                side,
                units: position.units,
                price,
                charges,
            },
            price,
            day,
        )?;
        self.drop_orders(at, &OrderState::Cancelled, |order| order.reduce_only);
        Ok(())
    }
}
