//! The orders a strategy written in code makes with [`Request`]s.

use std::collections::BTreeSet;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::tick::is_on_tick;
use time::Date;

use super::fill::{Terms, Touch};
use super::market::Market;
use super::run::{Desk, Moment, walk};
use super::{
    Candle, Cause, Fill, Order, OrderState, PlayError, Quantity, Refusal, Replay, Request, Setup,
    Strategy, Update, Validity, View,
};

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

struct Orders<'a, S> {
    setup: &'a Setup,
    strategy: &'a mut S,
    working: Vec<Working>,
    ids: BTreeSet<String>,
    updates: Vec<Update>,
    /// Updates the strategy has been told.
    told: usize,
    decisions: Vec<Decision>,
}

/// Plays the first `length` candles; see [`walk`].
pub(super) fn play(
    setup: &Setup,
    all: &[Candle],
    length: usize,
    strategy: &mut impl Strategy,
) -> Result<(Replay, Vec<Decision>), PlayError> {
    let mut orders = Orders {
        setup,
        strategy,
        working: Vec::new(),
        ids: BTreeSet::new(),
        updates: Vec::new(),
        told: 0,
        decisions: Vec::with_capacity(length),
    };
    let mut replay = walk(setup, all, length, &mut orders)?;
    replay.updates = orders.updates;
    Ok((replay, orders.decisions))
}

impl<S: Strategy> Desk for Orders<'_, S> {
    fn decide(&mut self, market: &mut Market<'_>, moment: &Moment<'_>) -> Result<(), PlayError> {
        let requests = self.strategy.decide(&View {
            now: moment.now,
            candles: moment.candles,
            facts: &self.setup.facts,
            position: market.book.position(),
            updates: &self.updates[self.told..],
        });
        self.told = self.updates.len();
        for request in &requests {
            self.accept(market, request, moment.now);
        }
        self.decisions.push(Decision {
            candle: moment.candles.len() - 1,
            at: moment.now,
            before: moment.next,
            requests,
        });
        Ok(())
    }

    fn begin(&mut self, candle: &Candle) {
        let day = candle.open_at.date();
        self.drop_orders(candle.open_at, &OrderState::Lapsed, |order| {
            order.validity == Validity::Day && order.day.is_some_and(|first| first != day)
        });
    }

    /// A day order's day still counts.
    fn pass(&mut self, candle: &Candle) {
        for order in &mut self.working {
            order.new_inside = false;
            if order.made_at <= candle.open_at && order.wait == 0 {
                order.day.get_or_insert(candle.open_at.date());
            }
        }
    }

    fn trade(&mut self, market: &mut Market<'_>, candle: &Candle) -> Result<(), PlayError> {
        self.at_open(market, candle)?;
        self.inside(market, candle)
    }

    fn flattened(&mut self, fill: &Fill) {
        self.drop_orders(fill.at, &OrderState::Cancelled, |order| order.reduce_only);
    }

    fn squared_off(&mut self, at: IstDateTime) {
        self.drop_orders(at, &OrderState::Refused(Refusal::AfterSquareOff), |_| true);
    }

    fn finish(&mut self, at: IstDateTime) {
        self.drop_orders(at, &OrderState::Lapsed, |_| true);
    }
}

impl<S> Orders<'_, S> {
    fn tell(&mut self, id: &str, at: IstDateTime, state: OrderState) {
        self.updates.push(Update {
            id: id.to_owned(),
            at,
            state,
        });
    }

    fn accept(&mut self, market: &Market<'_>, request: &Request, now: IstDateTime) {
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
                } else if let Some(position) = market.book.position() {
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

    /// Orders that trade at the candle's open, first made first.
    fn at_open(&mut self, market: &mut Market<'_>, candle: &Candle) -> Result<(), PlayError> {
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
            let touch = order.terms.at_open(candle.bar.open, &market.slip)?;
            let filled = matches!(touch, Touch::Fills { .. });
            self.act(market, &id, touch, candle, true)?;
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
    fn inside(&mut self, market: &mut Market<'_>, candle: &Candle) -> Result<(), PlayError> {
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
                let touch = order.terms.inside(&candle.bar, &market.slip)?;
                if let Touch::Fills { .. } = touch
                    && order.cause == Cause::Stop
                {
                    self.count_doubt(market, at, candle)?;
                }
                self.act(market, &id, touch, candle, false)?;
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
    fn count_doubt(
        &mut self,
        market: &mut Market<'_>,
        stop: usize,
        candle: &Candle,
    ) -> Result<(), PlayError> {
        let entry = &self.working[stop].entry;
        for order in &self.working {
            if order.entry == *entry
                && order.cause == Cause::Target
                && matches!(
                    order.terms.inside(&candle.bar, &market.slip)?,
                    Touch::Fills { .. }
                )
            {
                market.assumed_worst += 1;
                break;
            }
        }
        Ok(())
    }

    /// Carries out what a candle did to an order.
    fn act(
        &mut self,
        market: &mut Market<'_>,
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
        let units = match self.units(market, order, day) {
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
        let charges = market.charges(price, units, side, day)?;
        if !market.can_pay(side, units, price, charges, day)? {
            self.working.remove(place);
            self.tell(id, at, OrderState::Refused(Refusal::NotEnoughMoney));
            return Ok(());
        }

        let order = self.working.remove(place);
        market.fill(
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
        if market.book.signed() == 0 {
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
    fn units(&self, market: &Market<'_>, order: &Working, day: Date) -> Result<u64, Refusal> {
        let held = market.book.signed();
        let side = i128::from(order.terms.side.sign());
        let to_close = if held * side < 0 {
            u64::try_from(held.unsigned_abs()).unwrap_or(u64::MAX)
        } else {
            0
        };
        if order.reduce_only && to_close == 0 {
            return Err(Refusal::NothingToClose);
        }
        let lot = market.lots(day).ok_or(Refusal::NoLotSize)?.lot_size;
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
}
