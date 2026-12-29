//! A plain filler for comparing an imported strategy with the platform it
//! came from.
//!
//! It fills at the prices that platform's test would use, with no charges, no
//! slippage and no limit on size. That makes two lists of trades comparable;
//! it does not make a result anyone could have traded. `flinttrade-backtest`
//! is for that.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};

use crate::file::{FillTime, PricePath, Side, StrategyFile};
use crate::orders::{
    Account, Ask, Candle, ExitLevel, ExitLevels, Fill, FillReason, Filler, OrderRequest,
    OrderState, OrderUpdate, Position, Quantity, TOO_MANY_ENTRIES, WaitingEntry,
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
            lot_size,
            equity,
        }
    }
}

#[derive(Debug, Clone)]
struct Open {
    number: u64,
    id: String,
    side: Side,
    units: Decimal,
    price: Decimal,
    levels: Levels,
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
    exits: ExitLevels,
    open_entries: u32,
}

/// Fills orders as another platform's test would.
#[derive(Debug, Clone)]
pub struct PlainFiller {
    rules: PlainRules,
    open: Vec<Open>,
    waiting: Vec<Waiting>,
    closing: Vec<(u64, Option<String>)>,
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
        Self {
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

    fn trail_stop(&self, open: &Open) -> Option<Decimal> {
        let trail = open.levels.trail.filter(|trail| trail.after.is_none())?;
        let stop = match open.side {
            Side::Buy => trail.best.checked_sub(trail.distance)?,
            Side::Sell => trail.best.checked_add(trail.distance)?,
        };
        Some(self.stop_on_tick(stop, opposite(open.side)))
    }

    /// Fills everything asked for at market, in the order it was asked.
    fn fill_market(&mut self, price: Decimal, time: IstDateTime) {
        let mut numbers: Vec<u64> = self.closing.iter().map(|(number, _)| *number).collect();
        let market = |w: &&Waiting| w.limit.is_none() && w.trigger.is_none();
        numbers.extend(self.waiting.iter().filter(market).map(|w| w.number));
        numbers.sort_unstable();
        for number in numbers {
            if let Some(index) = self.closing.iter().position(|(n, _)| *n == number) {
                let (_, id) = self.closing.remove(index);
                let wanted = |open: &Open| id.as_ref().is_none_or(|id| *id == open.id);
                let mut closed = false;
                while let Some(index) = self.open.iter().position(wanted) {
                    self.exit(index, Some(number), price, time, FillReason::Close);
                    closed = true;
                }
                if !closed {
                    self.refuse(number, NOTHING_TO_CLOSE);
                }
            } else if let Some(index) = self.waiting.iter().position(|w| w.number == number) {
                self.enter(index, price, time);
            }
        }
    }

    fn enter(&mut self, index: usize, price: Decimal, time: IstDateTime) {
        let entry = self.waiting.remove(index);
        while let Some(other) = self.open.iter().position(|open| open.side != entry.side) {
            self.exit(other, None, price, time, FillReason::Reverse);
        }
        if self.open.len() >= entry.open_entries as usize {
            self.refuse(entry.number, TOO_MANY_ENTRIES);
            return;
        }
        if self.open.is_empty() {
            self.opened_at = Some(time);
        }
        self.say(
            entry.number,
            OrderState::Filled(Fill {
                time,
                side: entry.side,
                price,
                units: entry.units,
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
            units: entry.units,
            price,
            levels: self.levels(entry.side, price, &entry.exits, None),
        });
    }

    fn exit(
        &mut self,
        index: usize,
        number: Option<u64>,
        price: Decimal,
        time: IstDateTime,
        reason: FillReason,
    ) {
        let open = self.open.remove(index);
        let gain = match open.side {
            Side::Buy => price - open.price,
            Side::Sell => open.price - price,
        };
        self.profit = gain
            .checked_mul(open.units)
            .and_then(|gain| self.profit.checked_add(gain))
            .unwrap_or(self.profit);
        self.say(
            number.unwrap_or(open.number),
            OrderState::Filled(Fill {
                time,
                side: opposite(open.side),
                price,
                units: open.units,
                reason,
                entry: open.number,
                slippage: Decimal::ZERO,
                charges: Decimal::ZERO,
            }),
        );
    }

    /// Fills everything that `price` sets off: exits first, then entries.
    fn settle(&mut self, price: Decimal, time: IstDateTime) {
        loop {
            let exit = self.open.iter().enumerate().find_map(|(index, open)| {
                let worse = |stop: Decimal| match open.side {
                    Side::Buy => price <= stop,
                    Side::Sell => price >= stop,
                };
                let better = |target: Decimal| match open.side {
                    Side::Buy => price >= target,
                    Side::Sell => price <= target,
                };
                if open.levels.stop.is_some_and(worse) {
                    Some((index, FillReason::Stop))
                } else if self.trail_stop(open).is_some_and(worse) {
                    Some((index, FillReason::Trail))
                } else if open.levels.target.is_some_and(better) {
                    Some((index, FillReason::Target))
                } else {
                    None
                }
            });
            if let Some((index, reason)) = exit {
                self.exit(index, None, price, time, reason);
                continue;
            }
            for waiting in &mut self.waiting {
                let set_off = waiting.trigger.is_some_and(|trigger| match waiting.side {
                    Side::Buy => price >= trigger,
                    Side::Sell => price <= trigger,
                });
                // A set-off order without a limit takes the price it gets.
                if set_off {
                    waiting.trigger = None;
                    waiting.limit.get_or_insert(price);
                }
            }
            let entry = self.waiting.iter().position(|waiting| {
                waiting.trigger.is_none()
                    && waiting.limit.is_some_and(|limit| match waiting.side {
                        Side::Buy => price <= limit,
                        Side::Sell => price >= limit,
                    })
            });
            match entry {
                Some(index) => self.enter(index, price, time),
                None => return,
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
            self.settle(at, time);
        }
    }

    /// The first level after `at` on the way to `to`.
    fn next_level(&self, at: Decimal, to: Decimal, up: bool) -> Option<Decimal> {
        let exits = self.open.iter().flat_map(|open| {
            // Going up, a long reaches its target and a short its stops.
            if (open.side == Side::Buy) == up {
                [open.levels.target, None]
            } else {
                [open.levels.stop, self.trail_stop(open)]
            }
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
            let Some(trail) = &mut open.levels.trail else {
                continue;
            };
            let long = open.side == Side::Buy;
            let reached = |level: Decimal| {
                if long { price >= level } else { price <= level }
            };
            if trail.after.is_some_and(reached) {
                trail.after = None;
                trail.best = price;
            } else if trail.after.is_none() && reached(trail.best) {
                trail.best = price;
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

impl Filler for PlainFiller {
    fn candle(&mut self, candle: &Candle) -> Vec<OrderUpdate> {
        // Only the candle is known, so everything in it is timed at its open.
        let time = candle.open_time;
        self.fill_market(candle.open, time);
        self.follow(candle.open);
        self.settle(candle.open, time);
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
                    if limit.is_some() || trigger.is_some() {
                        self.say(number, OrderState::Waiting);
                    }
                    self.waiting.push(Waiting {
                        number,
                        id: id.clone(),
                        side: *side,
                        units,
                        limit: limit.map(|price| self.limit_on_tick(price, *side)),
                        trigger: trigger.map(|price| self.stop_on_tick(price, *side)),
                        exits: *exits,
                        open_entries: *open_entries,
                    });
                }
                Ask::Protect { id, exits } => {
                    let wanted = |own: &String| id.as_ref().is_none_or(|id| id == own);
                    for waiting in self.waiting.iter_mut().filter(|w| wanted(&w.id)) {
                        waiting.exits = *exits;
                    }
                    for index in 0..self.open.len() {
                        let open = &self.open[index];
                        if wanted(&open.id) {
                            let levels =
                                self.levels(open.side, open.price, exits, open.levels.trail);
                            self.open[index].levels = levels;
                        }
                    }
                }
                Ask::Close { id } => self.closing.push((number, id.clone())),
                Ask::Cancel { id } => self.cancel(id.as_ref()),
            }
        }
        if self.rules.fill == FillTime::SameClose {
            self.fill_market(candle.close, candle.close_time);
        }
        std::mem::take(&mut self.updates)
    }
}

impl PlainFiller {
    /// Cancels the waiting entry called `id`, or every one.
    fn cancel(&mut self, id: Option<&String>) {
        let wanted = |waiting: &Waiting| id.is_none_or(|id| *id == waiting.id);
        while let Some(index) = self.waiting.iter().position(wanted) {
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

/// One entry and its exit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trade {
    /// The entry.
    pub entry: Fill,
    /// The exit.
    pub exit: Fill,
}

/// Pairs each exit with its entry, in the order the exits filled. Entries
/// still open are left out.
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
            trades.push(Trade {
                entry: entries.remove(index),
                exit: fill.clone(),
            });
        }
    }
    trades
}
