//! A strategy file on the replay: the runner decides, and its entries, exits
//! and closes fill here at the replay's prices and costs.

use std::collections::VecDeque;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};
use flinttrade_strategy::file::{self, CandleSize, Clock, Holding, StrategyFile};
use flinttrade_strategy::orders::{
    self as asked, Account, Ask, ExitLevel, ExitLevels, FillReason, OrderRequest, OrderState,
    OrderUpdate, PART_TOO_SMALL, Part, Quantity, TOO_MANY_ENTRIES, WaitingEntry,
};
use flinttrade_strategy::runner::{Runner, Skipped};
use time::{Date, Duration};

use super::fill::{Terms, Touch};
use super::market::{Done, Market};
use super::run::{Desk, Moment, walk};
use super::{Candle, Cause, Fill, PlayError, Refusal, Replay, Setup};
use crate::money;

/// What a strategy file did on the replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrategyReplay {
    /// The result. Each of its fills is one order, named by the request's
    /// number, and its `updates` are empty: they are in `orders`.
    pub replay: Replay,
    /// What became of every request, with one fill for each entry opened and
    /// each entry, or part of one, closed.
    /// [`trades`](flinttrade_strategy::plain::trades) pairs them.
    pub orders: Vec<OrderUpdate>,
    /// Entries the rules wanted that were not asked for, and when.
    pub skipped: Vec<(IstDateTime, Skipped)>,
}

impl StrategyReplay {
    /// Runs a strategy file over `candles`, which must be of its own size.
    ///
    /// The file's own test rules (`fill`, `path` and `tick`) are for matching
    /// another platform and are not used here. Candles before
    /// [`Setup::trade_from`] only start its calculations, as they would when
    /// it is started on a live market. A candle in which nothing traded is
    /// not shown to it, except the first one at its square-off time.
    ///
    /// # Errors
    ///
    /// As [`Replay::run`], and when the file has a problem, does not fit the
    /// setup or the candles, or its rules had to be stopped.
    pub fn run(setup: &Setup, candles: &[Candle], file: &StrategyFile) -> Result<Self, PlayError> {
        let runner = Runner::new(file, setup.instrument.id.clone()).map_err(PlayError::Strategy)?;
        let intraday = setup.product == Product::Mis;
        if intraday != (file.prices.holding == Holding::Intraday) {
            return Err(PlayError::Setting(
                "the product must be MIS for an intraday strategy and only for one",
            ));
        }
        if !runner.others().is_empty() {
            return Err(PlayError::Setting(
                "the strategy reads another instrument, and this has only its own candles",
            ));
        }
        if file.picks_options() {
            return Err(PlayError::Setting(
                "the strategy chooses options, and this has only its instrument's own candles",
            ));
        }
        check_size(file.prices.candle, candles)?;
        let mut desk = Orders {
            runner,
            square_off: file.exits.square_off,
            squared_on: None,
            open: Vec::new(),
            opened_at: None,
            waiting: Vec::new(),
            closing: Vec::new(),
            coming: VecDeque::new(),
            updates: Vec::new(),
            told: 0,
            skipped: Vec::new(),
        };
        let replay = walk(setup, candles, candles.len(), &mut desk)?;
        Ok(Self {
            replay,
            orders: desk.updates,
            skipped: desk.skipped,
        })
    }
}

/// Refuses candles of another size. The last one of a session may be short.
fn check_size(size: CandleSize, candles: &[Candle]) -> Result<(), PlayError> {
    let longest = match size {
        CandleSize::Minutes(minutes) => Duration::minutes(i64::from(minutes)),
        CandleSize::Day => Duration::DAY,
        CandleSize::Week => Duration::WEEK,
        CandleSize::Months(months) => Duration::days(31 * i64::from(months)),
    };
    let period = |candle: &Candle| {
        let date = candle.open_at.date();
        match size {
            CandleSize::Minutes(_) => None,
            CandleSize::Day => Some((date.year(), date.ordinal())),
            CandleSize::Week => {
                let (year, week, _) = date.to_iso_week_date();
                Some((year, u16::from(week)))
            }
            CandleSize::Months(months) => {
                let month = u8::from(date.month()) - 1;
                Some((date.year(), u16::from(month / months.max(1))))
            }
        }
    };
    let length = |candle: &Candle| candle.end_at.as_offset() - candle.open_at.as_offset();
    for (index, candle) in candles.iter().enumerate() {
        let repeats = index > 0
            && period(candle).is_some_and(|this| period(&candles[index - 1]) == Some(this));
        if length(candle) > longest || repeats {
            return Err(PlayError::CandleSize { candle: index });
        }
    }
    if matches!(size, CandleSize::Minutes(_))
        && !candles.is_empty()
        && candles.iter().all(|candle| length(candle) < longest)
    {
        return Err(PlayError::CandleSize { candle: 0 });
    }
    Ok(())
}

/// An entry that filled and is not closed yet.
#[derive(Debug, Clone)]
struct Open {
    number: u64,
    id: String,
    side: Side,
    /// All it filled, and what is left of it.
    filled: u64,
    units: u64,
    price: Decimal,
    /// The market's price when it filled, without slippage.
    from: Decimal,
    /// In the order they were first named.
    exits: Vec<Exit>,
    /// It filled inside the current candle, so only its stops may act there.
    new_inside: bool,
}

/// One of an open entry's exits.
#[derive(Debug, Clone)]
struct Exit {
    name: Option<String>,
    /// The most it closes; everything left when `None`.
    units: Option<u64>,
    stop: Option<Decimal>,
    target: Option<Decimal>,
    trail: Option<Trailing>,
    /// Its stop was reached and too little traded to fill it.
    set_off: Option<FillReason>,
    /// It has filled and does nothing more for this entry.
    is_spent: bool,
}

#[derive(Debug, Clone, Copy)]
struct Trailing {
    distance: Decimal,
    /// The price it starts at, until it has.
    after: Option<Decimal>,
    best: Decimal,
}

/// Exits as they were asked for.
#[derive(Debug, Clone)]
struct Protect {
    number: u64,
    name: Option<String>,
    part: Option<Part>,
    levels: ExitLevels,
}

#[derive(Debug, Clone)]
struct Waiting {
    number: u64,
    id: String,
    quantity: Quantity,
    terms: Terms,
    group: Option<String>,
    exits: Vec<Protect>,
    open_entries: u32,
}

/// A close waiting for the next price.
#[derive(Debug, Clone)]
struct Closing {
    number: u64,
    /// The entries that were open when it was asked.
    entries: Vec<u64>,
    part: Option<Part>,
}

/// A request on its way to the market.
#[derive(Debug, Clone)]
enum Sent {
    Enter(Waiting),
    Protect(Option<String>, Protect),
    Close(Closing),
    Cancel(Option<String>),
}

/// What was asked on one candle.
#[derive(Debug, Clone)]
struct Batch {
    /// Candles still to let pass.
    wait: u32,
    sent: Vec<Sent>,
}

/// Where and when an order fills.
#[derive(Debug, Clone, Copy)]
struct Spot {
    price: Decimal,
    /// The price without slippage.
    from: Decimal,
    at: IstDateTime,
    day: Date,
    volume: Option<Decimal>,
}

impl Spot {
    fn new(candle: &Candle, at_open: bool, price: Decimal, from: Decimal) -> Self {
        Self {
            price,
            from,
            at: if at_open {
                candle.open_at
            } else {
                candle.end_at
            },
            day: candle.open_at.date(),
            volume: candle.bar.volume,
        }
    }

    /// Whether the candle traded this many units.
    fn has(&self, units: u64) -> bool {
        self.volume
            .is_none_or(|volume| Decimal::from(units) <= volume)
    }
}

struct Orders {
    runner: Runner,
    /// The strategy's own square-off time.
    square_off: Option<Clock>,
    /// The last day a candle at or after that time was shown.
    squared_on: Option<Date>,
    open: Vec<Open>,
    opened_at: Option<IstDateTime>,
    waiting: Vec<Waiting>,
    closing: Vec<Closing>,
    coming: VecDeque<Batch>,
    updates: Vec<OrderUpdate>,
    /// Updates the runner has been told.
    told: usize,
    skipped: Vec<(IstDateTime, Skipped)>,
}

impl Desk for Orders {
    fn decide(&mut self, market: &mut Market<'_>, moment: &Moment<'_>) -> Result<(), PlayError> {
        let index = moment.candles.len() - 1;
        let candle = &moment.candles[index];
        let warming = market
            .setup
            .trade_from
            .is_some_and(|from| moment.now.date() < from);
        if self.hides(candle) {
            market.hidden_candles += usize::from(!warming);
            return Ok(());
        }
        let seen = asked::Candle {
            open_time: candle.open_at,
            close_time: candle.end_at,
            open: candle.bar.open,
            high: candle.bar.high,
            low: candle.bar.low,
            close: candle.bar.close,
            volume: candle.bar.volume.unwrap_or_default(),
        };
        let stopped = |reason| PlayError::Stopped {
            candle: index,
            reason,
        };
        if warming {
            return self.runner.warm_up(&seen).map_err(stopped);
        }
        let account = self.account(market, candle, moment.now.date())?;
        let decision = self
            .runner
            .on_candle(&seen, &account, &self.updates[self.told..])
            .map_err(stopped)?;
        self.told = self.updates.len();
        let skipped = decision.skipped.into_iter();
        self.skipped.extend(skipped.map(|skip| (moment.now, skip)));
        if decision.requests.is_empty() {
            return Ok(());
        }
        let tick = market.setup.instrument.tick_size;
        let sent = decision
            .requests
            .into_iter()
            .map(|request| self.send(request, tick))
            .collect();
        self.coming.push_back(Batch {
            wait: market.setup.late_candles,
            sent,
        });
        self.arrive(market, moment.now.date());
        Ok(())
    }

    fn pass(&mut self, _candle: &Candle) {}

    fn trade(&mut self, market: &mut Market<'_>, candle: &Candle) -> Result<(), PlayError> {
        self.at_open(market, candle)?;
        self.stops_inside(market, candle)?;
        self.entries_inside(market, candle)?;
        self.targets_inside(market, candle)?;
        self.follow_to_the_end(market, candle)?;
        for open in &mut self.open {
            open.new_inside = false;
        }
        for batch in &mut self.coming {
            batch.wait = batch.wait.saturating_sub(1);
        }
        self.arrive(market, candle.open_at.date());
        Ok(())
    }

    fn flattened(&mut self, done: &Done) {
        let parts: Vec<(u64, u64)> = self.open.iter().map(|o| (o.number, o.units)).collect();
        self.report(&parts, done, FillReason::Close, None);
    }

    fn squared_off(&mut self, _at: IstDateTime) {
        self.finish_with(&OrderState::Refused {
            code: Refusal::AfterSquareOff.code().to_owned(),
        });
    }

    fn finish(&mut self, _at: IstDateTime) {
        self.finish_with(&OrderState::Cancelled);
    }
}

impl Orders {
    /// Whether the runner is not shown this candle.
    fn hides(&mut self, candle: &Candle) -> bool {
        let day = candle.open_at.date();
        let (hour, minute) = (candle.end_at.time().hour(), candle.end_at.time().minute());
        let is_square_off = self.square_off.is_some_and(|clock| {
            candle.end_at.date() != day
                || u16::from(hour) * 60 + u16::from(minute) >= clock.minutes()
        }) && self.squared_on != Some(day);
        if is_square_off {
            self.squared_on = Some(day);
        }
        candle.is_quiet() && !is_square_off
    }

    fn account(
        &self,
        market: &Market<'_>,
        candle: &Candle,
        day: Date,
    ) -> Result<Account, PlayError> {
        let position = match (self.open.first(), self.opened_at) {
            (Some(first), Some(opened_at)) => {
                let mut units = Decimal::ZERO;
                let mut cost = Decimal::ZERO;
                for open in &self.open {
                    let held = Decimal::from(open.units);
                    units = money::add(units, held).ok_or(PlayError::Overflow)?;
                    cost = money::mul(open.price, held)
                        .and_then(|more| money::add(cost, more))
                        .ok_or(PlayError::Overflow)?;
                }
                Some(asked::Position {
                    side: theirs(first.side),
                    units,
                    average_price: cost.checked_div(units).ok_or(PlayError::Overflow)?,
                    entries: u32::try_from(self.open.len()).unwrap_or(u32::MAX),
                    opened_at,
                })
            }
            _ => None,
        };
        // An entry on its way replaces one of the same name when it arrives.
        let coming = self.coming.iter().flat_map(|batch| &batch.sent);
        let coming = coming.filter_map(|sent| match sent {
            Sent::Enter(entry) => Some(entry),
            _ => None,
        });
        let mut waiting: Vec<WaitingEntry> = Vec::new();
        for entry in self.waiting.iter().chain(coming) {
            waiting.retain(|old| old.id != entry.id);
            waiting.push(WaitingEntry {
                number: entry.number,
                id: entry.id.clone(),
                side: theirs(entry.terms.side),
            });
        }
        let equity = market
            .book
            .equity(candle.bar.close, market.per_unit(day)?)?;
        Ok(Account {
            position,
            waiting,
            equity: Some(equity),
            lot_size: Decimal::from(lot(market, day)),
            legs: Vec::new(),
        })
    }

    fn say(&mut self, number: u64, state: OrderState) {
        self.updates.push(OrderUpdate { number, state });
    }

    fn refuse(&mut self, number: u64, code: &str) {
        let code = code.to_owned();
        self.say(number, OrderState::Refused { code });
    }

    /// Reads a request, noting what is open now.
    fn send(&self, request: OrderRequest, tick: Decimal) -> Sent {
        let number = request.number;
        match request.ask {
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
                let side = ours(side);
                Sent::Enter(Waiting {
                    number,
                    id,
                    quantity,
                    terms: Terms {
                        side,
                        order_type: match (limit, trigger) {
                            (None, None) => OrderType::Market,
                            (Some(_), None) => OrderType::Limit,
                            (None, Some(_)) => OrderType::StopMarket,
                            (Some(_), Some(_)) => OrderType::StopLimit,
                        },
                        price: limit.map(|price| limit_on_tick(price, side, tick)),
                        trigger: trigger.map(|price| stop_on_tick(price, side, tick)),
                        triggered: false,
                    },
                    group,
                    exits: if exits.is_empty() {
                        Vec::new()
                    } else {
                        vec![Protect {
                            number,
                            name: None,
                            part: None,
                            levels: exits,
                        }]
                    },
                    open_entries,
                })
            }
            Ask::Protect {
                id,
                name,
                part,
                exits,
            } => Sent::Protect(
                id,
                Protect {
                    number,
                    name,
                    part,
                    levels: exits,
                },
            ),
            Ask::Close { id, part } => {
                let open = self.open.iter();
                let wanted = open.filter(|open| id.as_ref().is_none_or(|id| *id == open.id));
                Sent::Close(Closing {
                    number,
                    entries: wanted.map(|open| open.number).collect(),
                    part,
                })
            }
            Ask::Cancel { id } => Sent::Cancel(id),
        }
    }

    /// Takes the requests that have reached the market.
    fn arrive(&mut self, market: &Market<'_>, day: Date) {
        while self.coming.front().is_some_and(|batch| batch.wait == 0) {
            let batch = self.coming.pop_front();
            for sent in batch.into_iter().flat_map(|batch| batch.sent) {
                match sent {
                    Sent::Enter(entry) => {
                        self.cancel(|waiting| waiting.id == entry.id);
                        if entry.terms.order_type != OrderType::Market {
                            self.say(entry.number, OrderState::Waiting);
                        }
                        self.waiting.push(entry);
                    }
                    Sent::Protect(id, protect) => {
                        self.protect_all(market, day, id.as_deref(), &protect);
                    }
                    Sent::Close(closing) => self.closing.push(closing),
                    Sent::Cancel(id) => {
                        self.cancel(|waiting| id.as_ref().is_none_or(|id| *id == waiting.id));
                    }
                }
            }
        }
    }

    fn cancel(&mut self, wanted: impl Fn(&Waiting) -> bool) {
        while let Some(index) = self.waiting.iter().position(&wanted) {
            let number = self.waiting.remove(index).number;
            self.say(number, OrderState::Cancelled);
        }
    }

    /// Ends every request that has not filled.
    fn finish_with(&mut self, state: &OrderState) {
        let coming = std::mem::take(&mut self.coming);
        let sent = coming.into_iter().flat_map(|batch| batch.sent);
        let mut closing = std::mem::take(&mut self.closing);
        for entry in std::mem::take(&mut self.waiting) {
            self.say(entry.number, state.clone());
        }
        for sent in sent {
            match sent {
                Sent::Enter(entry) => self.say(entry.number, state.clone()),
                Sent::Close(close) => closing.push(close),
                Sent::Protect(..) | Sent::Cancel(_) => {}
            }
        }
        for close in closing {
            self.refuse(close.number, Refusal::NothingToClose.code());
        }
    }

    fn protect_all(&mut self, market: &Market<'_>, day: Date, id: Option<&str>, protect: &Protect) {
        let wanted = |own: &str| id.is_none_or(|id| id == own);
        for waiting in self.waiting.iter_mut().filter(|w| wanted(&w.id)) {
            match waiting.exits.iter_mut().find(|e| e.name == protect.name) {
                Some(old) => *old = protect.clone(),
                None => waiting.exits.push(protect.clone()),
            }
        }
        for index in 0..self.open.len() {
            if wanted(&self.open[index].id) {
                self.protect(market, day, index, protect);
            }
        }
    }

    /// Gives the open entry at `index` an exit, in place of its own of the
    /// same name.
    fn protect(&mut self, market: &Market<'_>, day: Date, index: usize, protect: &Protect) {
        let open = &self.open[index];
        let units = protect
            .part
            .map(|part| units_of(part, open.filled, lot(market, day)));
        if units == Some(0) {
            self.refuse(protect.number, PART_TOO_SMALL);
            return;
        }
        let tick = market.setup.instrument.tick_size;
        let place = open.exits.iter().position(|exit| exit.name == protect.name);
        let old = place.map(|place| &open.exits[place]);
        let (long, out) = (open.side == Side::Buy, open.side.opposite());
        let levels = &protect.levels;
        let trail = levels.trail.and_then(|trail| {
            let old = old.and_then(|old| old.trail);
            Some(Trailing {
                distance: trail.by.distance(open.price)?,
                after: match (old, trail.after) {
                    (Some(old), _) if old.after.is_none() => None,
                    (_, Some(after)) => Some(after.price(open.price, long)?),
                    (_, None) => None,
                },
                best: old.map_or(open.from, |old| old.best),
            })
        });
        let exit = Exit {
            name: protect.name.clone(),
            units,
            stop: levels
                .stop
                .and_then(|stop: ExitLevel| stop.price(open.price, !long))
                .map(|stop| stop_on_tick(stop, out, tick)),
            target: levels
                .target
                .and_then(|target| target.price(open.price, long))
                .map(|target| limit_on_tick(target, out, tick)),
            trail,
            set_off: old.and_then(|old| old.set_off),
            is_spent: old.is_some_and(|old| old.is_spent),
        };
        let exits = &mut self.open[index].exits;
        match place {
            Some(place) => exits[place] = exit,
            None => exits.push(exit),
        }
    }

    /// Every exit of every open entry, by the entry's number and its place.
    fn exits(&self) -> Vec<(u64, usize)> {
        let open = self.open.iter();
        open.flat_map(|open| (0..open.exits.len()).map(|exit| (open.number, exit)))
            .collect()
    }

    /// An exit that is still at work, with the units it closes: exits claim
    /// theirs in the order they were first named.
    fn at_work(&self, (number, place): (u64, usize)) -> Option<(&Open, &Exit, u64)> {
        let open = self.open.iter().find(|open| open.number == number)?;
        let mut left = open.units;
        for (at, exit) in open.exits.iter().enumerate() {
            if exit.is_spent {
                continue;
            }
            let units = exit.units.map_or(left, |units| units.min(left));
            if at == place {
                return (units > 0).then_some((open, exit, units));
            }
            left -= units;
        }
        None
    }

    /// Exits whose price the first trade has reached or jumped over.
    fn exits_at_open(&mut self, market: &mut Market<'_>, candle: &Candle) -> Result<(), PlayError> {
        let open_price = candle.bar.open;
        let tick = market.setup.instrument.tick_size;
        for job in self.exits() {
            let Some((open, exit, _)) = self.at_work(job) else {
                continue;
            };
            let out = open.side.opposite();
            let stop = match exit.set_off {
                Some(reason) => Some((None, reason)),
                None => stop_of(open, exit, tick).map(|(level, reason)| (Some(level), reason)),
            };
            if let Some((level, reason)) = stop {
                let terms = stop_terms(out, level);
                if let Touch::Fills { price, from } = terms.at_open(open_price, &market.slip)? {
                    let spot = Spot::new(candle, true, price, from);
                    self.exit(market, job, &spot, reason)?;
                    continue;
                }
            }
            if let Some(target) = exit.target
                && let Touch::Fills { price, from } =
                    limit_terms(out, target).at_open(open_price, &market.slip)?
            {
                let spot = Spot::new(candle, true, price, from);
                self.exit(market, job, &spot, FillReason::Target)?;
            }
        }
        Ok(())
    }

    /// Everything that trades at the candle's open: exits, then what was
    /// asked for, first asked first.
    fn at_open(&mut self, market: &mut Market<'_>, candle: &Candle) -> Result<(), PlayError> {
        for open in &mut self.open {
            follow(open, candle.bar.open);
        }
        self.exits_at_open(market, candle)?;
        let mut numbers: Vec<u64> = self.closing.iter().map(|close| close.number).collect();
        numbers.extend(self.waiting.iter().map(|entry| entry.number));
        numbers.sort_unstable();
        for number in numbers {
            if let Some(index) = self.closing.iter().position(|c| c.number == number) {
                self.close(market, index, candle)?;
            } else if let Some(entry) = self.waiting.iter().find(|w| w.number == number) {
                let touch = entry.terms.at_open(candle.bar.open, &market.slip)?;
                if self.touched(market, number, touch, candle, true)? {
                    // The jump that set it off may have passed its stop too.
                    self.exits_at_open(market, candle)?;
                }
            }
        }
        Ok(())
    }

    /// Stops reached after the first trade.
    fn stops_inside(&mut self, market: &mut Market<'_>, candle: &Candle) -> Result<(), PlayError> {
        let tick = market.setup.instrument.tick_size;
        for job in self.exits() {
            let Some((open, exit, _)) = self.at_work(job) else {
                continue;
            };
            let out = open.side.opposite();
            let Some((mut level, reason)) = stop_of(open, exit, tick) else {
                continue;
            };
            if open.new_inside {
                // A stop on the wrong side of the entry is set off by it.
                level = worse(open.side, level, open.from);
            }
            let touch = stop_terms(out, Some(level)).inside(&candle.bar, &market.slip)?;
            let Touch::Fills { price, from } = touch else {
                continue;
            };
            let target = exit.target.map(|target| limit_terms(out, target));
            let target_too = match target {
                Some(target) => matches!(
                    target.inside(&candle.bar, &market.slip)?,
                    Touch::Fills { .. }
                ),
                None => false,
            };
            // The candle's best price may have come first and moved the stop.
            let moved = reason == FillReason::Trail && {
                let mut after = open.clone();
                follow(&mut after, best_of(open, candle));
                stop_of(&after, &after.exits[job.1], tick)
                    .is_some_and(|(moved, _)| worse(open.side, moved, level) != moved)
            };
            let spot = Spot::new(candle, false, price, from);
            if self.exit(market, job, &spot, reason)? {
                market.assumed_worst += usize::from(target_too || moved);
            }
        }
        Ok(())
    }

    /// Entries reached after the first trade, the nearest to the open first.
    fn entries_inside(
        &mut self,
        market: &mut Market<'_>,
        candle: &Candle,
    ) -> Result<(), PlayError> {
        let mut order: Vec<(Decimal, u64)> = Vec::new();
        for entry in &self.waiting {
            let terms = &entry.terms;
            let level = terms.trigger.filter(|_| !terms.triggered).or(terms.price);
            if let Some(level) = level {
                let distance = money::sub(level, candle.bar.open).ok_or(PlayError::Overflow)?;
                order.push((distance.abs(), entry.number));
            }
        }
        order.sort_unstable();
        for (_, number) in order {
            let Some(entry) = self.waiting.iter().find(|w| w.number == number) else {
                continue;
            };
            let touch = entry.terms.inside(&candle.bar, &market.slip)?;
            if self.touched(market, number, touch, candle, false)? {
                self.stops_inside(market, candle)?;
            }
        }
        Ok(())
    }

    fn targets_inside(
        &mut self,
        market: &mut Market<'_>,
        candle: &Candle,
    ) -> Result<(), PlayError> {
        for job in self.exits() {
            let Some((open, exit, _)) = self.at_work(job) else {
                continue;
            };
            let Some(target) = exit.target.filter(|_| !open.new_inside) else {
                continue;
            };
            let terms = limit_terms(open.side.opposite(), target);
            if let Touch::Fills { price, from } = terms.inside(&candle.bar, &market.slip)? {
                let spot = Spot::new(candle, false, price, from);
                self.exit(market, job, &spot, FillReason::Target)?;
            }
        }
        Ok(())
    }

    /// Moves trailing stops with the finished candle's best price. The candle
    /// does not say when that price came, so a stop moved past the close is
    /// sold at the close.
    fn follow_to_the_end(
        &mut self,
        market: &mut Market<'_>,
        candle: &Candle,
    ) -> Result<(), PlayError> {
        let tick = market.setup.instrument.tick_size;
        for open in &mut self.open {
            let best = best_of(open, candle);
            follow(open, best);
        }
        for job in self.exits() {
            let Some((open, exit, _)) = self.at_work(job) else {
                continue;
            };
            let Some(level) = trail_stop(open, exit, tick) else {
                continue;
            };
            let out = open.side.opposite();
            let worst = match open.side {
                _ if open.new_inside => candle.bar.close,
                Side::Buy => candle.bar.low,
                Side::Sell => candle.bar.high,
            };
            if worse(open.side, level, worst) != worst {
                continue;
            }
            market.assumed_worst += 1;
            let close = candle.bar.close;
            if worse(open.side, level, close) == close {
                let price = market.slip.apply(close, out)?;
                let spot = Spot::new(candle, false, price, close);
                self.exit(market, job, &spot, FillReason::Trail)?;
            }
        }
        Ok(())
    }

    /// Fills an exit, or keeps it set off when too little traded.
    fn exit(
        &mut self,
        market: &mut Market<'_>,
        job: (u64, usize),
        spot: &Spot,
        reason: FillReason,
    ) -> Result<bool, PlayError> {
        let Some((open, _, units)) = self.at_work(job) else {
            return Ok(false);
        };
        let (number, place) = job;
        let side = open.side.opposite();
        let fits = spot.has(units);
        if let Some(open) = self.open.iter_mut().find(|open| open.number == number) {
            let exit = &mut open.exits[place];
            exit.is_spent = fits;
            if !fits && reason != FillReason::Target {
                exit.set_off = Some(reason);
            }
        }
        if fits {
            self.fill_exits(market, &[(number, units)], side, spot, reason, None)?;
        }
        Ok(fits)
    }

    /// Closes these units of these entries with one order.
    fn fill_exits(
        &mut self,
        market: &mut Market<'_>,
        parts: &[(u64, u64)],
        side: Side,
        spot: &Spot,
        reason: FillReason,
        number: Option<u64>,
    ) -> Result<(), PlayError> {
        let units = parts.iter().map(|(_, units)| units).sum();
        let cause = match reason {
            FillReason::Stop => Cause::Stop,
            FillReason::Target => Cause::Target,
            FillReason::Trail => Cause::Trail,
            FillReason::Entry | FillReason::Close | FillReason::Reverse | FillReason::Expired => {
                Cause::Order
            }
        };
        let named = number.or_else(|| parts.first().map(|(entry, _)| *entry));
        let fill = Fill {
            order: named.unwrap_or_default().to_string(),
            cause,
            at: spot.at,
            side,
            units,
            price: spot.price,
            charges: market.charges(spot.price, units, side, spot.day)?,
        };
        let done = market.fill(fill, spot.from, spot.day)?;
        self.report(parts, &done, reason, number);
        Ok(())
    }

    /// Tells what one order closed, entry by entry. They share its cost by
    /// units; the last takes what rounding leaves.
    fn report(
        &mut self,
        parts: &[(u64, u64)],
        done: &Done,
        reason: FillReason,
        number: Option<u64>,
    ) {
        let total = Decimal::from(done.fill.units);
        let mut charges = done.fill.charges;
        let mut slippage = done.slippage;
        for (at, (entry, units)) in parts.iter().enumerate() {
            let share = |whole: Decimal, left: &mut Decimal| {
                let part = whole
                    .checked_mul(Decimal::from(*units))
                    .and_then(|part| part.checked_div(total))
                    .map_or(*left, |part| part.round_dp(2));
                let part = if at + 1 == parts.len() { *left } else { part };
                *left -= part;
                part
            };
            let fill = asked::Fill {
                time: done.fill.at,
                side: theirs(done.fill.side),
                price: done.fill.price,
                units: Decimal::from(*units),
                reason,
                entry: *entry,
                slippage: share(done.slippage, &mut slippage),
                charges: share(done.fill.charges, &mut charges),
            };
            self.say(number.unwrap_or(*entry), OrderState::Filled(fill));
            if let Some(index) = self.open.iter().position(|open| open.number == *entry) {
                self.open[index].units -= units;
                if self.open[index].units == 0 {
                    self.open.remove(index);
                }
            }
        }
    }

    /// Fills the close at `index`, or leaves it when too little traded.
    fn close(
        &mut self,
        market: &mut Market<'_>,
        index: usize,
        candle: &Candle,
    ) -> Result<(), PlayError> {
        let close = &self.closing[index];
        let number = close.number;
        let lot = lot(market, candle.open_at.date());
        let open = self.open.iter();
        let wanted: Vec<&Open> = open
            .filter(|open| close.entries.contains(&open.number))
            .collect();
        let Some(side) = wanted.first().map(|open| open.side.opposite()) else {
            self.closing.remove(index);
            self.refuse(number, Refusal::NothingToClose.code());
            return Ok(());
        };
        let mut part = close.part;
        let parts: Vec<(u64, u64)> = wanted
            .iter()
            .map(|open| {
                let units = match &mut part {
                    None => open.units,
                    // Shared out from the oldest entry on.
                    Some(all @ Part::TotalUnits(_)) => {
                        let units = units_of(*all, open.units, lot);
                        if let Part::TotalUnits(left) = all {
                            *left -= Decimal::from(units);
                        }
                        units
                    }
                    // Each is a part of every entry by itself.
                    Some(part @ (Part::Percent(_) | Part::Units(_) | Part::Lots(_))) => {
                        units_of(*part, open.units, lot)
                    }
                };
                (open.number, units)
            })
            .filter(|(_, units)| *units > 0)
            .collect();
        if parts.is_empty() {
            self.closing.remove(index);
            self.refuse(number, PART_TOO_SMALL);
            return Ok(());
        }
        let price = market.slip.apply(candle.bar.open, side)?;
        let spot = Spot::new(candle, true, price, candle.bar.open);
        if !spot.has(parts.iter().map(|(_, units)| units).sum()) {
            return Ok(());
        }
        self.closing.remove(index);
        self.fill_exits(market, &parts, side, &spot, FillReason::Close, Some(number))
    }

    /// Carries out what a candle did to a waiting entry. Says whether it
    /// filled.
    fn touched(
        &mut self,
        market: &mut Market<'_>,
        number: u64,
        touch: Touch,
        candle: &Candle,
        at_open: bool,
    ) -> Result<bool, PlayError> {
        let Some(index) = self.waiting.iter().position(|w| w.number == number) else {
            return Ok(false);
        };
        let (price, from) = match touch {
            Touch::Waits => return Ok(false),
            Touch::Triggered => {
                self.waiting[index].terms.triggered = true;
                return Ok(false);
            }
            Touch::Fills { price, from } => (price, from),
        };
        let spot = Spot::new(candle, at_open, price, from);
        match self.enter(market, index, &spot, !at_open)? {
            Entered::Filled => Ok(true),
            Entered::Refused(code) => {
                self.waiting.remove(index);
                self.refuse(number, code);
                Ok(false)
            }
            Entered::Waits => {
                // Too little traded for it. A stop stays set off.
                self.waiting[index].terms.set_off_for_good();
                Ok(false)
            }
        }
    }

    fn enter(
        &mut self,
        market: &mut Market<'_>,
        index: usize,
        spot: &Spot,
        new_inside: bool,
    ) -> Result<Entered, PlayError> {
        let entry = &self.waiting[index];
        let side = entry.terms.side;
        let units = match entry_units(market, entry.quantity, spot.day) {
            Ok(units) => units,
            Err(refusal) => return Ok(Entered::Refused(refusal.code())),
        };
        let against: Vec<(u64, u64)> = self
            .open
            .iter()
            .filter(|open| open.side != side)
            .map(|open| (open.number, open.units))
            .collect();
        if !against.is_empty() {
            if !spot.has(against.iter().map(|(_, units)| units).sum()) {
                return Ok(Entered::Waits);
            }
            self.fill_exits(market, &against, side, spot, FillReason::Reverse, None)?;
        }
        let entry = &self.waiting[index];
        if self.open.len() >= entry.open_entries as usize {
            return Ok(Entered::Refused(TOO_MANY_ENTRIES));
        }
        if market.delivers() && side == Side::Sell {
            return Ok(Entered::Refused(Refusal::ShortDelivery.code()));
        }
        if !spot.has(units) {
            return Ok(Entered::Waits);
        }
        let charges = market.charges(spot.price, units, side, spot.day)?;
        if !market.can_pay(side, units, spot.price, charges, spot.day)? {
            return Ok(Entered::Refused(Refusal::NotEnoughMoney.code()));
        }
        let entry = self.waiting.remove(index);
        let fill = Fill {
            order: entry.number.to_string(),
            cause: Cause::Order,
            at: spot.at,
            side,
            units,
            price: spot.price,
            charges,
        };
        let done = market.fill(fill, spot.from, spot.day)?;
        if self.open.is_empty() {
            self.opened_at = Some(spot.at);
        }
        self.say(
            entry.number,
            OrderState::Filled(asked::Fill {
                time: spot.at,
                side: theirs(side),
                price: spot.price,
                units: Decimal::from(units),
                reason: FillReason::Entry,
                entry: entry.number,
                slippage: done.slippage,
                charges,
            }),
        );
        self.open.push(Open {
            number: entry.number,
            id: entry.id,
            side,
            filled: units,
            units,
            price: spot.price,
            from: spot.from,
            exits: Vec::new(),
            new_inside,
        });
        for exit in &entry.exits {
            self.protect(market, spot.day, self.open.len() - 1, exit);
        }
        if let Some(group) = entry.group {
            self.cancel(|waiting| waiting.group.as_ref() == Some(&group));
        }
        Ok(Entered::Filled)
    }
}

/// What became of an entry whose price was reached.
enum Entered {
    Filled,
    Refused(&'static str),
    /// Too little traded.
    Waits,
}

/// Units in one lot that day; 1 before the first size is known, when nothing
/// can be entered anyway.
fn lot(market: &Market<'_>, day: Date) -> u64 {
    market.lots(day).map_or(1, |terms| terms.lot_size)
}

fn units_of(part: Part, whole: u64, lot: u64) -> u64 {
    // Whole lots of a whole number of units, so nothing is cut off.
    u64::try_from(part.units(Decimal::from(whole), Decimal::from(lot))).unwrap_or(0)
}

fn entry_units(market: &Market<'_>, quantity: Quantity, day: Date) -> Result<u64, Refusal> {
    let lot = market.lots(day).ok_or(Refusal::NoLotSize)?.lot_size;
    let units = match quantity {
        Quantity::Units(units) => Some(units),
        Quantity::Lots(lots) => lots.checked_mul(Decimal::from(lot)),
    };
    let units = units.ok_or(Refusal::NotEnoughMoney)?;
    if units <= Decimal::ZERO {
        return Err(Refusal::NoQuantity);
    }
    if !units.fract().is_zero() {
        return Err(Refusal::PartLot);
    }
    let units = u64::try_from(units).map_err(|_| Refusal::NotEnoughMoney)?;
    if units.is_multiple_of(lot) {
        Ok(units)
    } else {
        Err(Refusal::PartLot)
    }
}

const fn stop_terms(side: Side, level: Option<Decimal>) -> Terms {
    Terms {
        side,
        // One already set off trades at the market.
        order_type: if level.is_some() {
            OrderType::StopMarket
        } else {
            OrderType::Market
        },
        price: None,
        trigger: level,
        triggered: false,
    }
}

const fn limit_terms(side: Side, level: Decimal) -> Terms {
    Terms {
        side,
        order_type: OrderType::Limit,
        price: Some(level),
        trigger: None,
        triggered: false,
    }
}

/// The lower price for a long position, the higher for a short one.
fn worse(side: Side, one: Decimal, other: Decimal) -> Decimal {
    match side {
        Side::Buy => one.min(other),
        Side::Sell => one.max(other),
    }
}

/// The best price the candle certainly gave this entry.
fn best_of(open: &Open, candle: &Candle) -> Decimal {
    match open.side {
        // What came before it filled does not count.
        _ if open.new_inside => candle.bar.close,
        Side::Buy => candle.bar.high,
        Side::Sell => candle.bar.low,
    }
}

/// Moves trailing stops along with a better price.
fn follow(open: &mut Open, price: Decimal) {
    let side = open.side;
    let reached = |level: Decimal| worse(side, level, price) == level;
    for trail in open.exits.iter_mut().filter_map(|e| e.trail.as_mut()) {
        if trail.after.is_some_and(reached) {
            trail.after = None;
            trail.best = price;
        } else if trail.after.is_none() && reached(trail.best) {
            trail.best = price;
        }
    }
}

fn trail_stop(open: &Open, exit: &Exit, tick: Decimal) -> Option<Decimal> {
    let trail = exit.trail.filter(|trail| trail.after.is_none())?;
    let stop = match open.side {
        Side::Buy => trail.best.checked_sub(trail.distance)?,
        Side::Sell => trail.best.checked_add(trail.distance)?,
    };
    Some(stop_on_tick(stop, open.side.opposite(), tick))
}

/// The stop the price meets first, and which kind it is.
fn stop_of(open: &Open, exit: &Exit, tick: Decimal) -> Option<(Decimal, FillReason)> {
    let fixed = exit.stop.map(|stop| (stop, FillReason::Stop));
    let trail = trail_stop(open, exit, tick).map(|stop| (stop, FillReason::Trail));
    match (fixed, trail) {
        (Some(fixed), Some(trail)) if worse(open.side, fixed.0, trail.0) == trail.0 => Some(fixed),
        (fixed, trail) => trail.or(fixed),
    }
}

/// A stop's price on a tick, on the side that fills worse.
fn stop_on_tick(price: Decimal, side: Side, tick: Decimal) -> Decimal {
    on_tick(price, tick, side == Side::Buy)
}

/// A limit's price on a tick, never worse than asked.
fn limit_on_tick(price: Decimal, side: Side, tick: Decimal) -> Decimal {
    on_tick(price, tick, side == Side::Sell)
}

fn on_tick(price: Decimal, tick: Decimal, up: bool) -> Decimal {
    let rounding = if up {
        TickRounding::Up
    } else {
        TickRounding::Down
    };
    round_to_tick(price, tick, rounding).unwrap_or(price)
}

const fn theirs(side: Side) -> file::Side {
    match side {
        Side::Buy => file::Side::Buy,
        Side::Sell => file::Side::Sell,
    }
}

const fn ours(side: file::Side) -> Side {
    match side {
        file::Side::Buy => Side::Buy,
        file::Side::Sell => Side::Sell,
    }
}
