//! A plain filler for comparing an imported strategy with the platform it
//! came from.
//!
//! It fills at the prices that platform's test would use, with no charges, no
//! slippage and no limit on size. That makes two lists of trades comparable;
//! it does not make a result anyone could have traded. `flinttrade-backtest`
//! is for that.
//!
//! The same filler works a strategy on live prices: [`PlainFiller::through`]
//! sends each order to a [`Desk`] when its time has come and keeps what the
//! desk filled, and [`PlainFiller::tick`] takes the prices.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};

use crate::file::{FillTime, PricePath, Reversal, Side, StrategyFile};
use crate::orders::{
    Account, Ask, Candle, ExitLevel, ExitLevels, Fill, FillReason, Filler, OrderRequest,
    OrderState, OrderUpdate, PART_TOO_SMALL, Part, Position, Quantity, TOO_MANY_ENTRIES,
    WaitingEntry,
};

/// The refusal code for units that are not whole lots.
pub const PART_LOT: &str = "part_lot";
/// The refusal code for more units than any test needs.
pub const TOO_LARGE: &str = "too_large";
/// The refusal code for a close with nothing open.
pub const NOTHING_TO_CLOSE: &str = "nothing_to_close";

/// How a [`PlainFiller`] fills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlainRules {
    /// When market orders fill.
    pub fill: FillTime,
    /// Which way the price moves inside a candle.
    pub path: PricePath,
    /// The price step; prices are left as they are when `None`.
    pub tick: Option<Decimal>,
    /// How many price steps worse a market order and a stop fill.
    pub slippage: Option<u32>,
    /// When a waiting entry counts what it has to turn round.
    pub reversal: Reversal,
    /// Units in one lot.
    pub lot_size: Decimal,
    /// The money the account starts with.
    pub equity: Option<Decimal>,
}

impl PlainRules {
    /// The strategy's own test rules, for an instrument with lots of
    /// `lot_size`.
    #[must_use]
    pub const fn of(file: &StrategyFile, lot_size: Decimal, equity: Option<Decimal>) -> Self {
        Self {
            fill: file.test.fill,
            path: file.test.path,
            tick: file.test.tick,
            slippage: file.test.slippage,
            reversal: file.test.reversal,
            lot_size,
            equity,
        }
    }
}

/// An order whose time has come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToTrade {
    /// Buy or sell.
    pub side: Side,
    /// How many units.
    pub units: Decimal,
    /// The worst price to take; any when `None`.
    pub limit: Option<Decimal>,
    /// The price that set it off.
    pub price: Decimal,
    /// What it is for. Everything but an entry closes what the strategy
    /// holds.
    pub reason: FillReason,
}

/// Why a trade was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotDone {
    /// Not now: it is tried again at the next price.
    Later(String),
    /// Refused, with a code. An entry is over; an exit is tried again.
    Refused(String),
}

/// Makes a [`PlainFiller`]'s trades.
pub trait Desk {
    /// Trades all of `trade` and answers with the price it got.
    ///
    /// # Errors
    ///
    /// [`NotDone`] when nothing of it was traded.
    fn trade(&mut self, trade: &ToTrade) -> Result<Decimal, NotDone>;
}

/// Trades at the price asked for, as a test does.
#[derive(Debug, Clone, Copy, Default)]
pub struct OnPaper;

impl PlainRules {
    /// The price a trade gets on paper: a market order's and a stop's is
    /// worse by the slippage, a limit's is not.
    fn slipped(&self, price: Decimal, side: Side) -> Decimal {
        let worse = self
            .tick
            .zip(self.slippage)
            .and_then(|(tick, steps)| tick.checked_mul(steps.into()))
            .unwrap_or_default();
        let moved = match side {
            Side::Buy => price.checked_add(worse),
            Side::Sell => price
                .checked_sub(worse)
                .filter(|price| *price > Decimal::ZERO),
        };
        moved.unwrap_or(price)
    }
}

impl Desk for OnPaper {
    fn trade(&mut self, trade: &ToTrade) -> Result<Decimal, NotDone> {
        Ok(trade.price)
    }
}

#[derive(Debug, Clone)]
struct Open {
    number: u64,
    id: String,
    side: Side,
    /// All it filled, and what is left of it.
    filled: Decimal,
    units: Decimal,
    price: Decimal,
    /// In the order they were first named.
    exits: Vec<Exit>,
}

/// One of an open entry's exits.
#[derive(Debug, Clone)]
struct Exit {
    name: Option<String>,
    /// The most it closes; everything left when `None`.
    units: Option<Decimal>,
    levels: Levels,
    /// It has filled and does nothing more for this entry.
    is_spent: bool,
}

impl Open {
    /// The exits still at work, each with the units it closes.
    fn at_work(&self) -> impl Iterator<Item = (usize, Decimal, &Exit)> {
        let mut left = self.units;
        let live = self.exits.iter().enumerate().filter(|(_, e)| !e.is_spent);
        live.filter_map(move |(index, exit)| {
            let units = exit.units.map_or(left, |units| units.min(left));
            left -= units;
            (units > Decimal::ZERO).then_some((index, units, exit))
        })
    }
}

/// Exits as they were asked for.
#[derive(Debug, Clone)]
struct Asked {
    number: u64,
    name: Option<String>,
    part: Option<Part>,
    levels: ExitLevels,
}

/// An open entry's exits as prices.
#[derive(Debug, Clone, Copy, Default)]
struct Levels {
    stop: Option<Decimal>,
    target: Option<Decimal>,
    trail: Option<Trailing>,
}

#[derive(Debug, Clone, Copy)]
struct Trailing {
    distance: Decimal,
    /// The price it starts at, until it has.
    after: Option<Decimal>,
    best: Decimal,
}

#[derive(Debug, Clone)]
struct Waiting {
    number: u64,
    id: String,
    side: Side,
    units: Decimal,
    limit: Option<Decimal>,
    trigger: Option<Decimal>,
    group: Option<String>,
    exits: Vec<Asked>,
    open_entries: u32,
    /// What is left of the whole order, when what it turns round was counted
    /// as it was placed.
    order: Option<Decimal>,
}

impl Waiting {
    const fn is_at_market(&self) -> bool {
        self.limit.is_none() && self.trigger.is_none()
    }
}

/// A close waiting for the next price.
#[derive(Debug, Clone)]
struct Closing {
    number: u64,
    /// The entries it was asked to close, by their orders.
    entries: Vec<u64>,
    part: Option<Part>,
}

/// Fills orders as another platform's test would.
#[derive(Debug, Clone)]
pub struct PlainFiller<D = OnPaper> {
    desk: D,
    rules: PlainRules,
    open: Vec<Open>,
    waiting: Vec<Waiting>,
    closing: Vec<Closing>,
    opened_at: Option<IstDateTime>,
    profit: Decimal,
    /// The last candle's close.
    close: Decimal,
    updates: Vec<OrderUpdate>,
}

impl PlainFiller {
    /// A filler with nothing open.
    #[must_use]
    pub const fn new(rules: PlainRules) -> Self {
        Self::through(rules, OnPaper)
    }
}

impl<D> PlainFiller<D> {
    /// The same, with its orders sent to `desk`.
    #[must_use]
    pub const fn through(rules: PlainRules, desk: D) -> Self {
        Self {
            desk,
            rules,
            open: Vec::new(),
            waiting: Vec::new(),
            closing: Vec::new(),
            opened_at: None,
            profit: Decimal::ZERO,
            close: Decimal::ZERO,
            updates: Vec::new(),
        }
    }

    /// Where its orders go.
    pub const fn desk(&mut self) -> &mut D {
        &mut self.desk
    }
}

impl<D: Desk> PlainFiller<D> {
    /// Takes a live price: what waits for the next price is sent, then
    /// everything this one sets off.
    pub fn tick(&mut self, price: Decimal, time: IstDateTime) -> Vec<OrderUpdate> {
        let is_done = self.fill_market(price, time);
        self.follow(price);
        self.settle(price, time, is_done);
        self.close = price;
        std::mem::take(&mut self.updates)
    }

    /// Forgets what it holds beyond `units`, the oldest entries first: it was
    /// closed by someone else. Answers whether there was any.
    pub fn hold_at_most(&mut self, units: Decimal) -> bool {
        let held: Decimal = self.open.iter().map(|open| open.units).sum();
        let mut gone = (held - units).max(Decimal::ZERO);
        let is_cut = !gone.is_zero();
        for open in &mut self.open {
            let cut = open.units.min(gone);
            open.units -= cut;
            gone -= cut;
        }
        self.open.retain(|open| !open.units.is_zero());
        is_cut
    }

    /// Refuses, with `code`, the entries at market no price has come for.
    pub fn give_up_market_entries(&mut self, code: &str) -> Vec<OrderUpdate> {
        while let Some(index) = self.waiting.iter().position(Waiting::is_at_market) {
            let number = self.waiting.remove(index).number;
            self.refuse(number, code);
        }
        std::mem::take(&mut self.updates)
    }

    /// The last price it was given.
    pub const fn last_price(&self) -> Decimal {
        self.close
    }

    /// Cancels everything that waits.
    pub fn cancel_all(&mut self) -> Vec<OrderUpdate> {
        self.cancel(None);
        std::mem::take(&mut self.updates)
    }

    /// Whether nothing is open and nothing waits.
    pub const fn is_idle(&self) -> bool {
        self.open.is_empty() && self.waiting.is_empty() && self.closing.is_empty()
    }

    /// Ends everything at `price`, what the contract paid when it expired.
    pub fn expire(&mut self, price: Decimal, time: IstDateTime) -> Vec<OrderUpdate> {
        self.cancel(None);
        self.closing.clear();
        self.close = price;
        while let Some(units) = self.open.first().map(|open| open.units) {
            if !self.exit(0, units, None, price, time, FillReason::Expired) {
                break;
            }
        }
        std::mem::take(&mut self.updates)
    }

    /// Cancels what waits and closes everything at market.
    pub fn close_all(&mut self, price: Decimal, time: IstDateTime) -> Vec<OrderUpdate> {
        self.cancel(None);
        self.closing.clear();
        while let Some(units) = self.open.first().map(|open| open.units) {
            if !self.exit(0, units, None, price, time, FillReason::Close) {
                break;
            }
        }
        std::mem::take(&mut self.updates)
    }

    fn say(&mut self, number: u64, state: OrderState) {
        self.updates.push(OrderUpdate { number, state });
    }

    fn refuse(&mut self, number: u64, code: &str) {
        let code = code.to_owned();
        self.say(number, OrderState::Refused { code });
    }

    /// A stop's price on the tick grid, on the side that fills worse.
    fn stop_on_tick(&self, price: Decimal, side: Side) -> Decimal {
        self.on_tick(price, side == Side::Buy)
    }

    /// A limit's price on the tick grid, never worse than asked.
    fn limit_on_tick(&self, price: Decimal, side: Side) -> Decimal {
        self.on_tick(price, side == Side::Sell)
    }

    fn on_tick(&self, price: Decimal, up: bool) -> Decimal {
        let rounding = if up {
            TickRounding::Up
        } else {
            TickRounding::Down
        };
        self.rules
            .tick
            .and_then(|tick| round_to_tick(price, tick, rounding).ok())
            .unwrap_or(price)
    }

    /// The exits of an entry filled at `price`. A trailing stop carries on
    /// from the best price of the one it replaces.
    fn levels(
        &self,
        side: Side,
        price: Decimal,
        exits: &ExitLevels,
        old: Option<Trailing>,
    ) -> Levels {
        let long = side == Side::Buy;
        let out = opposite(side);
        let stop = |level: ExitLevel| level.price(price, !long);
        Levels {
            stop: exits
                .stop
                .and_then(stop)
                .map(|stop| self.stop_on_tick(stop, out)),
            target: exits
                .target
                .and_then(|target| target.price(price, long))
                .map(|target| self.limit_on_tick(target, out)),
            trail: exits.trail.and_then(|trail| {
                Some(Trailing {
                    distance: trail.by.distance(price)?,
                    after: match (old, trail.after) {
                        (Some(old), _) if old.after.is_none() => None,
                        (_, Some(after)) => Some(after.price(price, long)?),
                        (_, None) => None,
                    },
                    best: old.map_or(price, |old| old.best),
                })
            }),
        }
    }

    fn trail_stop(&self, side: Side, levels: &Levels) -> Option<Decimal> {
        let trail = levels.trail.filter(|trail| trail.after.is_none())?;
        let stop = match side {
            Side::Buy => trail.best.checked_sub(trail.distance)?,
            Side::Sell => trail.best.checked_add(trail.distance)?,
        };
        Some(self.stop_on_tick(stop, opposite(side)))
    }

    /// Gives the open entry at `index` an exit, in place of its own of the
    /// same name.
    fn protect(&mut self, index: usize, asked: &Asked) {
        let open = &self.open[index];
        let units = asked
            .part
            .map(|part| part.units(open.filled, self.rules.lot_size));
        if units.is_some_and(|units| units.is_zero()) {
            self.refuse(asked.number, PART_TOO_SMALL);
            return;
        }
        let old = open.exits.iter().position(|exit| exit.name == asked.name);
        let trail = old.and_then(|old| open.exits[old].levels.trail);
        let levels = self.levels(open.side, open.price, &asked.levels, trail);
        let exits = &mut self.open[index].exits;
        match old {
            Some(old) => {
                exits[old].units = units;
                exits[old].levels = levels;
            }
            None => exits.push(Exit {
                name: asked.name.clone(),
                units,
                levels,
                is_spent: false,
            }),
        }
    }

    /// Fills everything asked for at market, in the order it was asked.
    /// Answers whether nothing of it is left.
    fn fill_market(&mut self, price: Decimal, time: IstDateTime) -> bool {
        let mut is_done = true;
        let paid = |side: Side| self.rules.slipped(price, opposite(side));
        let closes_at = [paid(Side::Buy), paid(Side::Sell)];
        let mut numbers: Vec<u64> = self.closing.iter().map(|c| c.number).collect();
        let market = self.waiting.iter().filter(|w| w.is_at_market());
        numbers.extend(market.map(|w| w.number));
        numbers.sort_unstable();
        for number in numbers {
            if let Some(index) = self.closing.iter().position(|c| c.number == number) {
                let Closing { entries, part, .. } = self.closing.remove(index);
                let wanted = |open: &Open| entries.contains(&open.number);
                let mut refused = Some(NOTHING_TO_CLOSE);
                let mut found: Vec<usize> = (0..self.open.len())
                    .filter(|index| wanted(&self.open[*index]))
                    .collect();
                let mut closed = 0;
                let mut part = part;
                for index in &mut found {
                    *index -= closed;
                    let open = &self.open[*index];
                    let units = part.map_or(open.units, |part| {
                        part.units(open.units, self.rules.lot_size)
                    });
                    if let Some(Part::TotalUnits(left)) = &mut part {
                        if left.is_zero() {
                            break;
                        }
                        *left -= units;
                    }
                    if units.is_zero() {
                        refused = refused.and(Some(PART_TOO_SMALL));
                        continue;
                    }
                    refused = None;
                    let is_all = units == open.units;
                    let price = closes_at[usize::from(open.side == Side::Sell)];
                    if !self.exit(*index, units, Some(number), price, time, FillReason::Close) {
                        // The rest of it is asked for again.
                        if let Some(Part::TotalUnits(left)) = &mut part {
                            *left += units;
                        }
                        let left = &self.open[*index..];
                        let entries = left
                            .iter()
                            .map(|open| open.number)
                            .filter(|number| entries.contains(number))
                            .collect();
                        self.closing.push(Closing {
                            number,
                            entries,
                            part,
                        });
                        return false;
                    }
                    closed += usize::from(is_all);
                }
                if let Some(code) = refused {
                    self.refuse(number, code);
                }
            } else if let Some(index) = self.waiting.iter().position(|w| w.number == number) {
                is_done &= self.enter(index, price, time);
            }
        }
        is_done
    }

    /// Answers whether the entry at `index` is over, filled or not.
    fn enter(&mut self, index: usize, price: Decimal, time: IstDateTime) -> bool {
        let entry = self.waiting[index].clone();
        let price = match entry.limit {
            Some(_) => price,
            None => self.rules.slipped(price, entry.side),
        };
        let mut order = entry.order;
        while let Some(other) = self.open.iter().position(|open| open.side != entry.side) {
            let held = self.open[other].units;
            let units = order.map_or(held, |order| order.min(held));
            if units.is_zero() {
                break;
            }
            if !self.exit(other, units, None, price, time, FillReason::Reverse) {
                return false;
            }
            if let Some(order) = &mut order {
                *order -= units;
                self.waiting[index].order = Some(*order);
            }
        }
        if order.is_some_and(|order| order.is_zero()) {
            // All of it went into closing.
            self.waiting.remove(index);
            self.say(entry.number, OrderState::Cancelled);
            return true;
        }
        let units = order.unwrap_or(entry.units);
        let filled = if order.is_none() && self.open.len() >= entry.open_entries as usize {
            Err(NotDone::Refused(TOO_MANY_ENTRIES.to_owned()))
        } else {
            self.desk.trade(&ToTrade {
                side: entry.side,
                units,
                limit: entry.limit,
                price,
                reason: FillReason::Entry,
            })
        };
        if matches!(filled, Err(NotDone::Later(_))) {
            return false;
        }
        self.waiting.remove(index);
        let price = match filled {
            Ok(price) => price,
            Err(NotDone::Refused(code) | NotDone::Later(code)) => {
                self.refuse(entry.number, &code);
                return true;
            }
        };
        if self.open.is_empty() {
            self.opened_at = Some(time);
        }
        self.say(
            entry.number,
            OrderState::Filled(Fill {
                time,
                side: entry.side,
                price,
                units,
                reason: FillReason::Entry,
                entry: entry.number,
                slippage: Decimal::ZERO,
                charges: Decimal::ZERO,
            }),
        );
        self.open.push(Open {
            number: entry.number,
            id: entry.id,
            side: entry.side,
            filled: units,
            units,
            price,
            exits: Vec::new(),
        });
        for exit in &entry.exits {
            self.protect(self.open.len() - 1, exit);
        }
        if let Some(group) = entry.group {
            self.cancel_where(|waiting| waiting.group.as_ref() == Some(&group));
        }
        true
    }

    /// Closes `units` of the open entry at `index`. Answers whether it did.
    fn exit(
        &mut self,
        index: usize,
        units: Decimal,
        number: Option<u64>,
        price: Decimal,
        time: IstDateTime,
        reason: FillReason,
    ) -> bool {
        let Ok(price) = self.desk.trade(&ToTrade {
            side: opposite(self.open[index].side),
            units,
            limit: None,
            price,
            reason,
        }) else {
            return false;
        };
        let open = &mut self.open[index];
        open.units -= units;
        let open = if open.units.is_zero() {
            self.open.remove(index)
        } else {
            open.clone()
        };
        let gain = match open.side {
            Side::Buy => price - open.price,
            Side::Sell => open.price - price,
        };
        self.profit = gain
            .checked_mul(units)
            .and_then(|gain| self.profit.checked_add(gain))
            .unwrap_or(self.profit);
        self.say(
            number.unwrap_or(open.number),
            OrderState::Filled(Fill {
                time,
                side: opposite(open.side),
                price,
                units,
                reason,
                entry: open.number,
                slippage: Decimal::ZERO,
                charges: Decimal::ZERO,
            }),
        );
        true
    }

    /// Fills everything that `price` sets off: exits first, then, unless
    /// `entries` is off, entries. It ends at the first that could not be.
    fn settle(&mut self, price: Decimal, time: IstDateTime, entries: bool) {
        loop {
            let exit = self.open.iter().enumerate().find_map(|(index, open)| {
                let side = open.side;
                let worse = |stop: Decimal| match open.side {
                    Side::Buy => price <= stop,
                    Side::Sell => price >= stop,
                };
                let better = |target: Decimal| match open.side {
                    Side::Buy => price >= target,
                    Side::Sell => price <= target,
                };
                open.at_work().find_map(|(which, units, exit)| {
                    let reason = if exit.levels.stop.is_some_and(worse) {
                        FillReason::Stop
                    } else if self.trail_stop(side, &exit.levels).is_some_and(worse) {
                        FillReason::Trail
                    } else if exit.levels.target.is_some_and(better) {
                        FillReason::Target
                    } else {
                        return None;
                    };
                    Some((index, which, units, reason))
                })
            });
            if let Some((index, which, units, reason)) = exit {
                self.open[index].exits[which].is_spent = true;
                let price = match reason {
                    FillReason::Target => price,
                    _ => self.rules.slipped(price, opposite(self.open[index].side)),
                };
                if !self.exit(index, units, None, price, time, reason) {
                    self.open[index].exits[which].is_spent = false;
                    return;
                }
                continue;
            }
            if !entries {
                return;
            }
            for waiting in &mut self.waiting {
                let set_off = waiting.trigger.is_some_and(|trigger| match waiting.side {
                    Side::Buy => price >= trigger,
                    Side::Sell => price <= trigger,
                });
                if set_off {
                    waiting.trigger = None;
                }
            }
            // One without a limit takes the price it gets.
            let entry = self.waiting.iter().position(|waiting| {
                waiting.trigger.is_none()
                    && waiting.limit.is_none_or(|limit| match waiting.side {
                        Side::Buy => price <= limit,
                        Side::Sell => price >= limit,
                    })
            });
            match entry {
                Some(index) if self.enter(index, price, time) => {}
                _ => return,
            }
        }
    }

    /// Moves the price from `from` to `to`, stopping at every level between.
    fn travel(&mut self, from: Decimal, to: Decimal, time: IstDateTime) {
        let mut at = from;
        let up = to > from;
        while at != to {
            at = self.next_level(at, to, up).unwrap_or(to);
            self.follow(at);
            self.settle(at, time, true);
        }
    }

    /// The first level after `at` on the way to `to`.
    fn next_level(&self, at: Decimal, to: Decimal, up: bool) -> Option<Decimal> {
        let exits = self.open.iter().flat_map(|open| {
            // Going up, a long reaches its target and a short its stops.
            open.at_work().flat_map(move |(_, _, exit)| {
                if (open.side == Side::Buy) == up {
                    [exit.levels.target, None]
                } else {
                    [exit.levels.stop, self.trail_stop(open.side, &exit.levels)]
                }
            })
        });
        let entries = self.waiting.iter().map(|waiting| match waiting.trigger {
            Some(trigger) => ((waiting.side == Side::Buy) == up).then_some(trigger),
            None => waiting.limit.filter(|_| (waiting.side == Side::Sell) == up),
        });
        let ahead = exits.chain(entries).flatten().filter(|&level| {
            if up {
                at < level && level <= to
            } else {
                to <= level && level < at
            }
        });
        if up { ahead.min() } else { ahead.max() }
    }

    /// Moves trailing stops along with a better price.
    fn follow(&mut self, price: Decimal) {
        for open in &mut self.open {
            let long = open.side == Side::Buy;
            let reached = |level: Decimal| {
                if long { price >= level } else { price <= level }
            };
            for trail in open
                .exits
                .iter_mut()
                .filter_map(|e| e.levels.trail.as_mut())
            {
                if trail.after.is_some_and(reached) {
                    trail.after = None;
                    trail.best = price;
                } else if trail.after.is_none() && reached(trail.best) {
                    trail.best = price;
                }
            }
        }
    }

    fn high_first(&self, candle: &Candle) -> bool {
        match (self.rules.path, self.open.first()) {
            (PricePath::WorstFirst, Some(open)) => open.side == Side::Sell,
            _ => candle.high - candle.open < candle.open - candle.low,
        }
    }
}

impl<D: Desk> Filler for PlainFiller<D> {
    fn candle(&mut self, candle: &Candle) -> Vec<OrderUpdate> {
        // Only the candle is known, so everything in it is timed at its open.
        let time = candle.open_time;
        self.fill_market(candle.open, time);
        self.follow(candle.open);
        self.settle(candle.open, time, true);
        let turns = if self.high_first(candle) {
            [candle.high, candle.low, candle.close]
        } else {
            [candle.low, candle.high, candle.close]
        };
        let mut from = candle.open;
        for to in turns {
            self.travel(from, to, time);
            from = to;
        }
        self.close = candle.close;
        std::mem::take(&mut self.updates)
    }

    fn account(&self) -> Account {
        let units: Decimal = self.open.iter().map(|open| open.units).sum();
        let cost = self.open.iter().try_fold(Decimal::ZERO, |cost, open| {
            cost.checked_add(open.units.checked_mul(open.price)?)
        });
        let position = self
            .open
            .first()
            .zip(self.opened_at)
            .map(|(open, opened_at)| Position {
                side: open.side,
                units,
                average_price: cost
                    .and_then(|cost| cost.checked_div(units))
                    .unwrap_or(open.price),
                entries: u32::try_from(self.open.len()).unwrap_or(u32::MAX),
                opened_at,
            });
        Account {
            position,
            waiting: self
                .waiting
                .iter()
                .map(|waiting| WaitingEntry {
                    number: waiting.number,
                    id: waiting.id.clone(),
                    side: waiting.side,
                })
                .collect(),
            equity: self.rules.equity.and_then(|equity| {
                let settled = equity.checked_add(self.profit)?;
                self.open.iter().try_fold(settled, |equity, open| {
                    let gain = match open.side {
                        Side::Buy => self.close - open.price,
                        Side::Sell => open.price - self.close,
                    };
                    equity.checked_add(gain.checked_mul(open.units)?)
                })
            }),
            lot_size: self.rules.lot_size,
            legs: Vec::new(),
        }
    }

    fn submit(&mut self, candle: &Candle, requests: &[OrderRequest]) -> Vec<OrderUpdate> {
        for request in requests {
            let number = request.number;
            match &request.ask {
                Ask::Enter {
                    id,
                    side,
                    quantity,
                    limit,
                    trigger,
                    group,
                    exits,
                    open_entries,
                } => {
                    self.cancel(Some(id));
                    let units = match *quantity {
                        Quantity::Units(units) => Some(units),
                        Quantity::Lots(lots) => lots.checked_mul(self.rules.lot_size),
                    };
                    let whole = |units: &Decimal| {
                        units
                            .checked_rem(self.rules.lot_size)
                            .is_some_and(|rest| rest.is_zero())
                    };
                    let Some(units) = units.filter(whole) else {
                        self.refuse(number, PART_LOT);
                        continue;
                    };
                    // Leaves room to multiply by any price without overflow.
                    if units > Decimal::from(1_000_000_000_000_u64) {
                        self.refuse(number, TOO_LARGE);
                        continue;
                    }
                    let waits = limit.is_some() || trigger.is_some();
                    let order = if waits && self.rules.reversal == Reversal::WhenPlaced {
                        let (held, entries) = self.held_after_market();
                        let against = match side {
                            Side::Buy => -held,
                            Side::Sell => held,
                        };
                        if against < Decimal::ZERO && entries >= *open_entries as usize {
                            self.refuse(number, TOO_MANY_ENTRIES);
                            continue;
                        }
                        Some(units + against.max(Decimal::ZERO))
                    } else {
                        None
                    };
                    if waits {
                        self.say(number, OrderState::Waiting);
                    }
                    self.waiting.push(Waiting {
                        number,
                        id: id.clone(),
                        side: *side,
                        units,
                        limit: limit.map(|price| self.limit_on_tick(price, *side)),
                        trigger: trigger.map(|price| self.stop_on_tick(price, *side)),
                        group: group.clone(),
                        exits: if exits.is_empty() {
                            Vec::new()
                        } else {
                            vec![Asked {
                                number,
                                name: None,
                                part: None,
                                levels: *exits,
                            }]
                        },
                        open_entries: *open_entries,
                        order,
                    });
                }
                Ask::Protect {
                    id,
                    name,
                    part,
                    exits,
                } => {
                    let asked = Asked {
                        number,
                        name: name.clone(),
                        part: *part,
                        levels: *exits,
                    };
                    let wanted = |own: &String| id.as_ref().is_none_or(|id| id == own);
                    for waiting in self.waiting.iter_mut().filter(|w| wanted(&w.id)) {
                        match waiting.exits.iter_mut().find(|e| e.name == asked.name) {
                            Some(old) => *old = asked.clone(),
                            None => waiting.exits.push(asked.clone()),
                        }
                    }
                    for index in 0..self.open.len() {
                        if wanted(&self.open[index].id) {
                            self.protect(index, &asked);
                        }
                    }
                }
                Ask::Close { id, part } => {
                    let open = self.open.iter();
                    let wanted = open.filter(|open| id.as_ref().is_none_or(|id| *id == open.id));
                    self.closing.push(Closing {
                        number,
                        entries: wanted.map(|open| open.number).collect(),
                        part: *part,
                    });
                }
                Ask::Cancel { id } => self.cancel(id.as_ref()),
            }
        }
        if self.rules.fill == FillTime::SameClose {
            self.fill_market(candle.close, candle.close_time);
        }
        std::mem::take(&mut self.updates)
    }
}

impl<D: Desk> PlainFiller<D> {
    /// Cancels the waiting entry called `id`, or every one.
    fn cancel(&mut self, id: Option<&String>) {
        self.cancel_where(|waiting| id.is_none_or(|id| *id == waiting.id));
    }

    /// The units held, below zero when sold, and in how many entries, once the
    /// market orders that wait for the next price have filled.
    fn held_after_market(&self) -> (Decimal, usize) {
        let mut open: Vec<(u64, Side, Decimal)> = self
            .open
            .iter()
            .map(|open| (open.number, open.side, open.units))
            .collect();
        let closing = self.closing.iter().map(|closing| closing.number);
        let market = self.waiting.iter().filter(|w| w.is_at_market());
        let mut numbers: Vec<u64> = closing.chain(market.map(|w| w.number)).collect();
        numbers.sort_unstable();
        for number in numbers {
            if let Some(closing) = self.closing.iter().find(|c| c.number == number) {
                let mut part = closing.part;
                for (entry, _, units) in &mut open {
                    if !closing.entries.contains(entry) {
                        continue;
                    }
                    let closed =
                        part.map_or(*units, |part| part.units(*units, self.rules.lot_size));
                    if let Some(Part::TotalUnits(left)) = &mut part {
                        *left -= closed;
                    }
                    *units -= closed;
                }
                open.retain(|(.., units)| !units.is_zero());
            } else if let Some(entry) = self.waiting.iter().find(|w| w.number == number) {
                open.retain(|(_, side, _)| *side == entry.side);
                if open.len() < entry.open_entries as usize {
                    open.push((number, entry.side, entry.units));
                }
            }
        }
        let held = open.iter().map(|(_, side, units)| match side {
            Side::Buy => *units,
            Side::Sell => -*units,
        });
        (held.sum(), open.len())
    }

    fn cancel_where(&mut self, wanted: impl Fn(&Waiting) -> bool) {
        while let Some(index) = self.waiting.iter().position(&wanted) {
            let number = self.waiting.remove(index).number;
            self.say(number, OrderState::Cancelled);
        }
    }
}

const fn opposite(side: Side) -> Side {
    match side {
        Side::Buy => Side::Sell,
        Side::Sell => Side::Buy,
    }
}

/// An entry, or a part of one, and its exit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trade {
    /// The entry.
    pub entry: Fill,
    /// The exit.
    pub exit: Fill,
}

/// Pairs each exit with the units of its entry it closed, in the order the
/// exits filled. What is still open is left out.
#[must_use]
pub fn trades(updates: &[OrderUpdate]) -> Vec<Trade> {
    let mut entries: Vec<Fill> = Vec::new();
    let mut trades = Vec::new();
    for update in updates {
        let OrderState::Filled(fill) = &update.state else {
            continue;
        };
        if fill.reason == FillReason::Entry {
            entries.push(fill.clone());
        } else if let Some(index) = entries.iter().position(|e| e.entry == fill.entry) {
            // Each part of the entry carries its share of the charges.
            let open = &mut entries[index];
            let mut entry = open.clone();
            entry.units = fill.units.min(open.units);
            entry.charges = open
                .charges
                .checked_mul(entry.units)
                .and_then(|charges| charges.checked_div(open.units))
                .unwrap_or(open.charges);
            open.units -= entry.units;
            open.charges -= entry.charges;
            if open.units.is_zero() {
                entries.remove(index);
            }
            trades.push(Trade {
                entry,
                exit: fill.clone(),
            });
        }
    }
    trades
}
