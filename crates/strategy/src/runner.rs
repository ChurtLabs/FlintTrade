//! Runs a strategy, one finished candle at a time.

use std::collections::VecDeque;
use std::fmt;
use std::ops::ControlFlow;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::InstrumentId;
use flinttrade_core::ist::IstDateTime;
use serde::{Deserialize, Serialize};
use time::Date;

use crate::file::{CandleSize, Problem, Reversal, Side, StrategyFile, SymbolRef};
use crate::larger::Builder;
use crate::orders::{
    Account, Ask, Candle, ExitLevel, ExitLevels, FillReason, Filler, Leg, OptionAsk, OrderRequest,
    OrderState, OrderUpdate, Part, Quantity, TrailLevel,
};
use crate::program::{
    ACCOUNT_COLUMN, Code, Do, EQUITY_COLUMN, Edit, Enter, LargerValue, MAX_ITEMS, Measure, OfLeg,
    PartOf, Placed, Prepare, Program, Protect, Share, Sheet, Table, Unit, Value, place,
};
use crate::series::{Bar, Engine};

/// The parts of an expression one candle may work out before the strategy is
/// stopped. A long strategy uses a few thousand; an endless one is caught in
/// well under a second.
const WORK_PER_CANDLE: u32 = 2_000_000;
/// The most orders a strategy may ask for on one candle.
const MAX_REQUESTS: usize = 100;
/// Prices worked out in doubles are rounded to this many places, so
/// 101.30000000000001 is 101.3 before anyone rounds it to a tick.
const PRICE_PLACES: usize = 8;
/// The furthest a strike may be from the one nearest to the price.
const MOST_STRIKES: u32 = 100;

/// What a strategy asks for on one candle.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Decision {
    /// The orders, in the order they were asked for.
    pub requests: Vec<OrderRequest>,
    /// Entries the rules wanted that were not asked for, and why.
    pub skipped: Vec<Skipped>,
}

/// An order the rules wanted that was not asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// The entry's name.
    pub id: String,
    /// Why.
    pub reason: SkipReason,
}

/// Why an order was not asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// Its size was missing, zero or below, or bought less than one lot.
    NoSize,
    /// Its price, or an exit it needs, was missing or not above zero.
    NoPrice,
    /// Its size needs the account's money, which was not given.
    NoEquity,
    /// How many strikes from the price its option is was missing, or more
    /// than any exchange lists.
    NoStrike,
    /// As many entries are open as the strategy allows.
    TooManyOpen,
    /// The day's entries or orders are used up.
    TooManyToday,
    /// It is past the time for new entries.
    TooLate,
    /// The strategy lost as much as its limits allow.
    LostTooMuch,
}

/// Why a strategy was stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunError {
    /// A candle came out of order or twice.
    OutOfOrder,
    /// A candle whose high, low, open and close don't agree.
    BadCandle,
    /// The rules did too much work on one candle.
    TooMuchWork,
    /// The rules asked for too many orders on one candle.
    TooManyOrders,
    /// The lists hold too many values.
    TooManyItems,
    /// The candles given to restore a run are not the ones it saw.
    OtherCandles,
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OutOfOrder => "a candle came out of order",
            Self::BadCandle => "a candle's prices don't agree with each other",
            Self::TooMuchWork => "the rules take too long on one candle",
            Self::TooManyOrders => "the rules ask for too many orders on one candle",
            Self::TooManyItems => {
                "the lists hold over 10,000 values; take old ones out as new ones come"
            }
            Self::OtherCandles => "these are not the candles the strategy ran on",
        })
    }
}

impl std::error::Error for RunError {}

/// A strategy at work on one instrument.
///
/// It gives the same answers for the same candles, account and updates,
/// wherever it runs.
#[derive(Debug, Clone)]
pub struct Runner {
    file: StrategyFile,
    program: Program,
    instrument: InstrumentId,
    /// The other instruments it reads, and their candles that are not over
    /// yet.
    others: Vec<(SymbolRef, VecDeque<Candle>)>,
    /// What is worked out on larger candles.
    larger: Vec<OnLarger>,
    engines: Vec<Engine>,
    table: Table,
    progress: Progress,
}

/// Calculations at work on one size of larger candle.
#[derive(Debug, Clone)]
struct OnLarger {
    builder: Builder,
    engines: Vec<Engine>,
    table: Table,
    candles: u64,
    last_day: Option<Date>,
}

impl OnLarger {
    fn new(size: CandleSize, sheet: &Sheet, exchange: Exchange) -> Self {
        Self {
            builder: Builder::new(size, exchange),
            engines: sheet.engines(),
            table: Table::new(sheet.width, sheet.depth),
            candles: 0,
            last_day: None,
        }
    }

    /// Takes one of the strategy's candles.
    fn add(&mut self, sheet: &Sheet, candle: &Candle) {
        for larger in self.builder.add(candle).into_iter().flatten() {
            let day = larger.open_time.date();
            let new_day = self.last_day.replace(day) != Some(day);
            let bar = start_row(&mut self.table, &larger, self.candles, new_day);
            sheet.work_out(&mut self.table, &mut self.engines, bar, &[]);
            self.candles += 1;
        }
    }

    fn value(&self, from: LargerValue) -> Value {
        let back = usize::from(from.previous && self.builder.is_finished());
        self.table.get(from.column, back)
    }
}

impl Sheet {
    fn engines(&self) -> Vec<Engine> {
        self.series.iter().map(|s| s.engine.clone()).collect()
    }

    /// Works out everything that comes from prices on the candle whose row
    /// was started.
    fn work_out(&self, table: &mut Table, engines: &mut [Engine], bar: Bar, larger: &[OnLarger]) {
        for step in &self.prepare {
            match step {
                Prepare::Column(column, code) => {
                    let value = code.value(table);
                    table.set(*column, value);
                }
                Prepare::Series(index) => {
                    let series = &self.series[*index];
                    let inputs: Vec<Value> = series.inputs.iter().map(|c| c.value(table)).collect();
                    let values = engines[*index].update(bar, &inputs);
                    for (offset, value) in values.into_iter().enumerate() {
                        table.set(series.column + offset, value);
                    }
                }
                Prepare::Larger(column, from) => {
                    let value = larger.get(from.sheet).map(|larger| larger.value(*from));
                    table.set(*column, value.unwrap_or_default());
                }
            }
        }
    }
}

/// Starts a candle's row with the words read from the candle itself.
fn start_row(table: &mut Table, candle: &Candle, number: u64, new_day: bool) -> Bar {
    let date = candle.open_time.date();
    let bar = Bar {
        high: to_f64(candle.high),
        low: to_f64(candle.low),
        close: to_f64(candle.close),
        volume: to_f64(candle.volume),
        new_day,
    };
    #[allow(clippy::cast_precision_loss)] // far below 2^53
    let words = [
        Value::Number(to_f64(candle.open)),
        Value::Number(bar.high),
        Value::Number(bar.low),
        Value::Number(bar.close),
        Value::Number(bar.volume),
        Value::Clock(minute_of(candle.open_time)),
        Value::Clock(minute_of(candle.close_time)),
        Value::Number(f64::from(candle.open_time.time().hour())),
        Value::Number(f64::from(candle.open_time.time().minute())),
        Value::Number(f64::from(date.day())),
        Value::Number(f64::from(u8::from(date.month()))),
        Value::Number(f64::from(date.year())),
        Value::Number(f64::from(date.weekday().number_from_monday())),
        Value::Truth(new_day),
        Value::Number(number as f64),
        Value::Number(candle.open_time.unix_millis().div_euclid(60_000) as f64),
    ];
    const { assert!(ACCOUNT_COLUMN == 16) };
    table.start_row(WORK_PER_CANDLE);
    for (column, value) in words.into_iter().enumerate() {
        table.set(column, value);
    }
    bar
}

/// What a runner keeps besides its table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Progress {
    first_candle: Option<IstDateTime>,
    last_candle: Option<IstDateTime>,
    candles: u64,
    requests: u64,
    /// Entries filled on the day of the last candle.
    entries_today: u32,
    /// Entries, and parts of entries, closed so far.
    closed_trades: u64,
    #[serde(default)]
    results: Results,
    /// When the open position was opened, and the candles since.
    trade: Option<(IstDateTime, u64)>,
    /// Orders filled on the day of the last candle.
    #[serde(default)]
    orders_today: u32,
    /// The money at the last candle, and its highest of the day and in all.
    #[serde(default)]
    money: Option<Decimal>,
    #[serde(default)]
    day_best: Option<Decimal>,
    #[serde(default)]
    best: Option<Decimal>,
    /// Whether a limit ended the day, and the strategy.
    #[serde(default)]
    day_over: Option<SkipReason>,
    #[serde(default)]
    is_over: bool,
    /// The money the day before ended with, and how many days in a row ended
    /// with less than the one before.
    #[serde(default)]
    day_start: Option<Decimal>,
    #[serde(default)]
    losing_days: u32,
}

/// How closed trades went, before charges.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Results {
    /// Entries still open: their numbers, prices and units.
    open: Vec<(u64, Decimal, Decimal)>,
    won: u64,
    lost: u64,
    profit: Decimal,
    last: Option<Decimal>,
    /// When the last one closed, and the candles since.
    closed: Option<(IstDateTime, u64)>,
}

impl Results {
    fn read(&mut self, updates: &[OrderUpdate]) {
        for update in updates {
            let OrderState::Filled(fill) = &update.state else {
                continue;
            };
            if fill.reason == FillReason::Entry {
                self.open.push((fill.entry, fill.price, fill.units));
                continue;
            }
            self.closed = Some((fill.time, 0));
            let Some(at) = self.open.iter().position(|open| open.0 == fill.entry) else {
                continue;
            };
            let (_, entry, units) = &mut self.open[at];
            // The closing order sells what was bought.
            let gain = match fill.side {
                Side::Sell => fill.price.checked_sub(*entry),
                Side::Buy => entry.checked_sub(fill.price),
            };
            let gain = gain.and_then(|gain| gain.checked_mul(fill.units));
            *units -= fill.units.min(*units);
            if units.is_zero() {
                self.open.remove(at);
            }
            let Some(gain) = gain else { continue };
            self.won += u64::from(gain > Decimal::ZERO);
            self.lost += u64::from(gain < Decimal::ZERO);
            self.profit = self.profit.saturating_add(gain);
            self.last = Some(gain);
        }
    }
}

/// A run set aside, to carry on after a restart.
///
/// It holds what the rules changed. Everything worked out from prices is
/// worked out again from the same candles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedRun {
    strategy: StrategyFile,
    progress: Progress,
    /// The rules' values on recent candles, the latest first.
    kept: Vec<Vec<SavedValue>>,
    /// What the lists held.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    lists: Vec<Vec<SavedValue>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SavedValue {
    Missing,
    Number(f64),
    Truth(bool),
    Text(u32),
    Clock(u16),
}

impl From<Value> for SavedValue {
    fn from(value: Value) -> Self {
        match value {
            Value::Missing => Self::Missing,
            Value::Number(v) => Self::Number(v),
            Value::Truth(v) => Self::Truth(v),
            Value::Text(v) => Self::Text(v),
            Value::Clock(v) => Self::Clock(v),
        }
    }
}

impl From<SavedValue> for Value {
    fn from(value: SavedValue) -> Self {
        match value {
            SavedValue::Missing => Self::Missing,
            SavedValue::Number(v) => Self::Number(v),
            SavedValue::Truth(v) => Self::Truth(v),
            SavedValue::Text(v) => Self::Text(v),
            SavedValue::Clock(v) => Self::Clock(v),
        }
    }
}

/// Whether a block ran to its end.
enum Flow {
    On,
    Leave,
}

impl Runner {
    /// A runner for `file` on `instrument`, before its first candle.
    ///
    /// # Errors
    ///
    /// Every [`Problem`] in the strategy, or every line an import left as
    /// [`Action::NotConverted`](crate::file::Action::NotConverted).
    pub fn new(file: &StrategyFile, instrument: InstrumentId) -> Result<Self, Vec<Problem>> {
        let program = Program::compile(file)?;
        let others = file.others().into_iter();
        let others = others.map(|of| (of.clone(), VecDeque::new())).collect();
        if !program.not_converted.is_empty() {
            return Err(program.not_converted);
        }
        let mut table = Table::new(program.main.width, program.main.depth);
        table.lists = vec![Vec::new(); program.lists];
        Ok(Self {
            file: file.clone(),
            larger: program
                .larger
                .iter()
                .map(|(on, sheet)| {
                    let own = || instrument.exchange();
                    let exchange = on.of.as_ref().map_or_else(own, |of| of.exchange);
                    OnLarger::new(on.size, sheet, exchange)
                })
                .collect(),
            engines: program.main.engines(),
            table,
            program,
            instrument,
            others,
            progress: Progress::default(),
        })
    }

    /// The strategy it runs.
    #[must_use]
    pub const fn file(&self) -> &StrategyFile {
        &self.file
    }

    /// The other instruments it reads, each once.
    #[must_use]
    pub fn others(&self) -> Vec<&SymbolRef> {
        self.others.iter().map(|(of, _)| of).collect()
    }

    /// Gives it a finished candle of another instrument, by its place in
    /// [`Runner::others`], of the same size as its own or smaller, in order.
    ///
    /// The rules know it from the first of their own candles that ends no
    /// sooner than it, so a test may give all of them at the start.
    pub fn give(&mut self, other: usize, candle: &Candle) {
        if let Some((_, waiting)) = self.others.get_mut(other) {
            waiting.push_back(candle.clone());
        }
    }

    /// Takes a past candle to start the calculations, without running the
    /// rules.
    ///
    /// # Errors
    ///
    /// [`RunError`] for a candle out of order or with bad prices.
    pub fn warm_up(&mut self, candle: &Candle) -> Result<(), RunError> {
        self.start(candle)?;
        self.carry_remembered();
        self.end()
    }

    /// Takes a finished candle and answers with the orders the rules want.
    ///
    /// `account` is the account after the candle, and `updates` is the news
    /// of orders since the candle before.
    ///
    /// # Errors
    ///
    /// [`RunError`] when the strategy must be stopped. The runner is then of
    /// no further use.
    pub fn on_candle(
        &mut self,
        candle: &Candle,
        account: &Account,
        updates: &[OrderUpdate],
    ) -> Result<Decision, RunError> {
        self.start(candle)?;
        self.read_account(candle, account, updates);
        self.carry_remembered();
        let shut = self.limits(account, updates);
        let mut turn = Turn {
            candle,
            account,
            shut,
            asked: Decision::default(),
        };
        // The rules are lent out while they run, so they can change the
        // runner's values.
        let rules = std::mem::take(&mut self.program.rules);
        let ran = self.block(&rules, &mut turn);
        self.program.rules = rules;
        ran?;
        if self.progress.is_over || self.progress.day_over.is_some() {
            self.flatten(&mut turn);
        }
        self.square_off(&mut turn);
        self.end()?;
        Ok(turn.asked)
    }

    /// Sets the run aside.
    #[must_use]
    pub fn save(&self) -> SavedRun {
        let rows = usize::try_from(self.progress.candles)
            .unwrap_or(usize::MAX)
            .min(self.table.depth());
        SavedRun {
            strategy: self.file.clone(),
            progress: self.progress.clone(),
            kept: (0..rows)
                .map(|back| {
                    let columns = self.program.kept.iter();
                    columns
                        .map(|&column| self.table.get(column, back).into())
                        .collect()
                })
                .collect(),
            lists: (self.table.lists.iter())
                .map(|list| list.iter().map(|&value| value.into()).collect())
                .collect(),
        }
    }

    /// Carries on with a saved run, given every candle it saw, in order.
    ///
    /// # Errors
    ///
    /// [`RestoreError`] when the saved strategy has a problem or the candles
    /// are not the ones it ran on.
    pub fn restore(
        saved: &SavedRun,
        instrument: InstrumentId,
        candles: &[Candle],
    ) -> Result<Self, RestoreError> {
        Self::restore_with(saved, instrument, candles, &[])
    }

    /// As [`Runner::restore`], for a strategy that reads others: `others`
    /// has the candles of each of [`Runner::others`].
    ///
    /// # Errors
    ///
    /// As [`Runner::restore`].
    pub fn restore_with(
        saved: &SavedRun,
        instrument: InstrumentId,
        candles: &[Candle],
        others: &[Vec<Candle>],
    ) -> Result<Self, RestoreError> {
        let mut runner = Self::new(&saved.strategy, instrument).map_err(RestoreError::Strategy)?;
        for (other, candles) in others.iter().enumerate() {
            for candle in candles {
                runner.give(other, candle);
            }
        }
        for candle in candles {
            runner.warm_up(candle).map_err(RestoreError::Run)?;
        }
        let same = runner.progress.candles == saved.progress.candles
            && runner.progress.first_candle == saved.progress.first_candle
            && runner.progress.last_candle == saved.progress.last_candle;
        if !same {
            return Err(RestoreError::Run(RunError::OtherCandles));
        }
        for (back, row) in saved.kept.iter().enumerate() {
            for (&column, &value) in runner.program.kept.iter().zip(row) {
                runner.table.put_back(column, back, value.into());
            }
        }
        for (list, saved) in runner.table.lists.iter_mut().zip(&saved.lists) {
            *list = saved.iter().map(|&value| value.into()).collect();
        }
        runner.progress = saved.progress.clone();
        Ok(runner)
    }

    /// Starts a row for the candle and works out everything that comes from
    /// prices.
    fn start(&mut self, candle: &Candle) -> Result<(), RunError> {
        let progress = &mut self.progress;
        if candle.close_time <= candle.open_time
            || progress
                .last_candle
                .is_some_and(|last| candle.open_time <= last)
        {
            return Err(RunError::OutOfOrder);
        }
        let inside = |price: Decimal| candle.low <= price && price <= candle.high;
        if !inside(candle.open) || !inside(candle.close) || candle.volume < Decimal::ZERO {
            return Err(RunError::BadCandle);
        }
        let date = candle.open_time.date();
        let new_day = progress.last_candle.is_none_or(|last| last.date() != date);
        if new_day {
            progress.entries_today = 0;
            progress.orders_today = 0;
            progress.day_best = progress.money;
            if progress.money < progress.day_start {
                progress.losing_days += 1;
            } else {
                progress.losing_days = 0;
            }
            progress.day_start = progress.money;
            progress.day_over = None;
        }
        progress.first_candle.get_or_insert(candle.open_time);
        progress.last_candle = Some(candle.open_time);

        let number = progress.candles;
        let sheets = self.larger.iter_mut().zip(&self.program.larger);
        for (larger, (on, sheet)) in sheets {
            let Some(of) = &on.of else {
                larger.add(sheet, candle);
                continue;
            };
            let waiting = self.others.iter().find(|(known, _)| known == of);
            let waiting = waiting.into_iter().flat_map(|(_, waiting)| waiting);
            for its in waiting.take_while(|its| its.close_time <= candle.close_time) {
                larger.add(sheet, its);
            }
        }
        for (_, waiting) in &mut self.others {
            while waiting
                .front()
                .is_some_and(|its| its.close_time <= candle.close_time)
            {
                waiting.pop_front();
            }
        }
        let bar = start_row(&mut self.table, candle, number, new_day);
        let main = &self.program.main;
        main.work_out(&mut self.table, &mut self.engines, bar, &self.larger);
        Ok(())
    }

    /// Copies each remembered value from the candle before.
    fn carry_remembered(&mut self) {
        for &(column, start) in &self.program.remembered {
            let value = if self.progress.candles == 0 {
                start
            } else {
                self.table.get(column, 1)
            };
            self.table.set(column, value);
        }
    }

    fn end(&mut self) -> Result<(), RunError> {
        let on_larger = self.larger.iter().map(|larger| &larger.table);
        // A larger candle's table has nothing to spend before its first one.
        let spent = on_larger
            .filter(|table| !table.is_empty())
            .any(Table::is_spent);
        if spent || self.table.is_spent() {
            return Err(RunError::TooMuchWork);
        }
        self.progress.candles += 1;
        Ok(())
    }

    fn read_account(&mut self, candle: &Candle, account: &Account, updates: &[OrderUpdate]) {
        let today = candle.open_time.date();
        self.progress.entries_today += count_entries(updates, today);
        self.progress.closed_trades += count_exits(updates);
        for (id, what, column) in &self.program.legs {
            let leg = account.legs.iter().find(|leg| leg.id == *id);
            let value = match (what, leg) {
                (OfLeg::Units, None) => Some(0.0),
                (OfLeg::Units, Some(leg)) => Some(to_f64(leg.units) * sign(leg.side)),
                (OfLeg::EntryPrice, leg) => leg.map(|leg| to_f64(leg.average_price)),
                (OfLeg::Price, leg) => leg.map(|leg| to_f64(leg.price)),
            };
            self.table.set(*column, Value::from_number(value));
        }
        let equity = account.equity.map(to_f64);
        self.table.set(EQUITY_COLUMN, Value::from_number(equity));
        #[allow(clippy::cast_precision_loss)] // far below 2^53
        let closed = self.progress.closed_trades as f64;
        self.table.set(EQUITY_COLUMN + 1, Value::Number(closed));
        let results = &mut self.progress.results;
        if let Some((closed_at, candles)) = &mut results.closed {
            *candles += u64::from(candle.open_time > *closed_at);
        }
        results.read(updates);
        if let Some((closed_at, candles)) = &mut results.closed
            && *candles == 0
        {
            *candles = u64::from(candle.open_time > *closed_at);
        }
        #[allow(clippy::cast_precision_loss)] // far below 2^53
        let words = [
            Some(results.won as f64),
            Some(results.lost as f64),
            Some(to_f64(results.profit)),
            results.last.map(to_f64),
            results.closed.map(|(_, candles)| candles as f64),
            Some(f64::from(
                account.position.as_ref().map_or(0, |p| p.entries),
            )),
        ];
        for (offset, value) in words.into_iter().enumerate() {
            let value = Value::from_number(value);
            self.table.set(EQUITY_COLUMN + 2 + offset, value);
        }
        let Some(position) = &account.position else {
            self.progress.trade = None;
            self.table.set(ACCOUNT_COLUMN, Value::Number(0.0));
            return;
        };
        let candles = match self.progress.trade {
            Some((opened_at, candles)) if opened_at == position.opened_at => {
                candles + u64::from(candle.open_time > opened_at)
            }
            _ => 0,
        };
        self.progress.trade = Some((position.opened_at, candles));
        let units = to_f64(position.units) * sign(position.side);
        let entry = to_f64(position.average_price);
        let profit = if self.file.picks_options() {
            let gain = |leg: &Leg| {
                (to_f64(leg.price) - to_f64(leg.average_price)) * to_f64(leg.units) * sign(leg.side)
            };
            account.legs.iter().map(gain).sum()
        } else {
            (to_f64(candle.close) - entry) * units
        };
        #[allow(clippy::cast_precision_loss)] // far below 2^53
        let values = [units, entry, profit, candles as f64];
        for (offset, value) in values.into_iter().enumerate() {
            self.table
                .set(ACCOUNT_COLUMN + offset, Value::from_number(Some(value)));
        }
    }

    fn block(&mut self, steps: &[Do], turn: &mut Turn<'_>) -> Result<Flow, RunError> {
        for step in steps {
            if !self.table.spend() {
                return Err(RunError::TooMuchWork);
            }
            match step {
                Do::Set(column, code) => {
                    let value = code.value(&self.table);
                    self.table.set(*column, value);
                }
                Do::Change(list, edit) => self.change(*list, edit)?,
                Do::If(branches, otherwise) => {
                    let table = &self.table;
                    let chosen = branches
                        .iter()
                        .find(|(when, _)| when.value(table).is_yes())
                        .map_or(otherwise, |(_, steps)| steps);
                    if matches!(self.block(chosen, turn)?, Flow::Leave) {
                        return Ok(Flow::Leave);
                    }
                }
                Do::Repeat {
                    counter,
                    from,
                    to,
                    body,
                } => {
                    let bounds = from
                        .value(&self.table)
                        .number()
                        .zip(to.value(&self.table).number());
                    let Some((from, to)) = bounds else { continue };
                    let mut number = from.ceil();
                    while number < to {
                        if !self.table.spend() {
                            return Err(RunError::TooMuchWork);
                        }
                        self.table.set(*counter, Value::Number(number));
                        if matches!(self.block(body, turn)?, Flow::Leave) {
                            break;
                        }
                        number += 1.0;
                    }
                }
                Do::Leave => return Ok(Flow::Leave),
                Do::Enter(entry) => {
                    if let Err(reason) = self.enter(entry, turn) {
                        turn.asked.skipped.push(Skipped {
                            id: entry.id.clone(),
                            reason,
                        });
                    }
                }
                Do::Protect {
                    id,
                    name,
                    part,
                    exits,
                } => {
                    // A missing level is left out: a trailing calculation has
                    // none until it starts.
                    let (exits, _) = self.exits(exits);
                    if !exits.is_empty()
                        && turn.has_entry()
                        && let Some(part) = self.part(part.as_ref())
                    {
                        let (id, name) = (id.clone(), name.clone());
                        let ask = Ask::Protect {
                            id,
                            name,
                            part,
                            exits,
                        };
                        self.ask(turn, ask);
                    }
                }
                Do::Close(id, part) => {
                    if turn.account.position.is_some()
                        && let Some(part) = self.part(part.as_ref())
                    {
                        let id = id.clone();
                        self.ask(turn, Ask::Close { id, part });
                    }
                }
                Do::Cancel(id) => {
                    if !turn.account.waiting.is_empty() {
                        self.ask(turn, Ask::Cancel { id: id.clone() });
                    }
                }
            }
            if turn.asked.requests.len() + turn.asked.skipped.len() > MAX_REQUESTS {
                return Err(RunError::TooManyOrders);
            }
        }
        // An allowance used up part-way leaves values missing, so nothing
        // decided with them may stand.
        if self.table.is_spent() {
            return Err(RunError::TooMuchWork);
        }
        Ok(Flow::On)
    }

    fn change(&mut self, index: usize, edit: &Edit) -> Result<(), RunError> {
        let value = |code: &Code| code.value(&self.table);
        let now = self.table.lists[index].len();
        let at = |code: &Code| place(value(code), now);
        // A copy may be as long as the list it is taken from.
        let mut touched = now;
        match edit {
            Edit::Add(new) => {
                let new = value(new);
                self.table.lists[index].push(new);
                touched = 0;
            }
            Edit::Insert(before, new) => {
                let (before, new) = (value(before), value(new));
                #[allow(clippy::cast_precision_loss)] // at most MAX_ITEMS
                let end = before.number().is_some_and(|n| n.trunc() == now as f64);
                let before = if end { Some(now) } else { place(before, now) };
                if let Some(before) = before {
                    self.table.lists[index].insert(before, new);
                }
            }
            Edit::Replace(old, new) => {
                let (old, new) = (at(old), value(new));
                if let Some(old) = old {
                    self.table.lists[index][old] = new;
                }
                touched = 0;
            }
            Edit::Remove(old) => {
                if let Some(old) = at(old) {
                    self.table.lists[index].remove(old);
                }
            }
            Edit::Clear => self.table.lists[index].clear(),
            Edit::Fill(times, new) => {
                let (times, new) = (value(times).number().unwrap_or(0.0), value(new));
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let times = times.clamp(0.0, MAX_ITEMS as f64 + 1.0) as usize;
                self.table.lists[index] = vec![new; times];
                touched = times;
            }
            Edit::Copy(other, from, to) => {
                let list = &self.table.lists[*other];
                touched = list.len();
                let edge = |at: Value| {
                    #[allow(clippy::cast_precision_loss)] // at most MAX_ITEMS
                    let length = touched as f64;
                    let at = at.number()?.trunc();
                    let at = if at < 0.0 { at + length } else { at };
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    Some(at.clamp(0.0, length) as usize)
                };
                let to = to.as_ref().map_or(Some(touched), |to| edge(value(to)));
                let part = edge(value(from)).zip(to);
                let part = part.and_then(|(from, to)| list.get(from..to));
                self.table.lists[index] = part.unwrap_or_default().to_vec();
            }
            Edit::Sort(down) => {
                let order = |value: &Value| match value {
                    Value::Number(n) => Some(*n),
                    Value::Clock(minutes) => Some(f64::from(*minutes)),
                    _ => None,
                };
                self.table.lists[index].sort_by(|a, b| match (order(a), order(b)) {
                    (Some(a), Some(b)) if *down => b.total_cmp(&a),
                    (Some(a), Some(b)) => a.total_cmp(&b),
                    (a, b) => a.is_none().cmp(&b.is_none()),
                });
            }
            Edit::Reverse => self.table.lists[index].reverse(),
        }
        if !self.table.spend_on(touched) {
            return Err(RunError::TooMuchWork);
        }
        if self.table.lists.iter().map(Vec::len).sum::<usize>() > MAX_ITEMS {
            return Err(RunError::TooManyItems);
        }
        Ok(())
    }

    fn ask(&mut self, turn: &mut Turn<'_>, ask: Ask) {
        self.ask_for(turn, None, ask);
    }

    fn ask_for(&mut self, turn: &mut Turn<'_>, option: Option<OptionAsk>, ask: Ask) {
        self.progress.requests += 1;
        turn.asked.requests.push(OrderRequest {
            number: self.progress.requests,
            instrument: self.instrument.clone(),
            option,
            asked_at: turn.candle.close_time,
            ask,
        });
    }

    fn enter(&mut self, entry: &Enter, turn: &mut Turn<'_>) -> Result<(), SkipReason> {
        if let Some(reason) = turn.shut {
            return Err(reason);
        }
        let rules = &self.program.exits;
        let now = minute_of(turn.candle.close_time);
        // The candle's day, not the clock's: one closing at midnight is late.
        let late = turn.candle.close_time.date() != turn.candle.open_time.date();
        let past = |clock: Option<crate::file::Clock>, at_least: bool| {
            clock.is_some_and(|clock| {
                late || now > clock.minutes() || (at_least && now == clock.minutes())
            })
        };
        if past(rules.last_entry, false) || past(rules.square_off, true) {
            return Err(SkipReason::TooLate);
        }
        let open_entries = rules.open_entries;
        // Each option is a position of its own.
        let same_side = if entry.option.is_some() {
            let legs = turn.account.legs.iter();
            u32::from(legs.into_iter().any(|leg| leg.id == entry.id)) * open_entries
        } else {
            turn.account
                .position
                .as_ref()
                .filter(|position| position.side == entry.side)
                .map_or(0, |position| position.entries)
        };
        let as_placed = self.program.reversal == Reversal::WhenPlaced;
        // A close asked for before it makes room, which only filling shows.
        if same_side >= open_entries && !(as_placed && turn.leaves(entry.side)) {
            if as_placed && turn.account.waiting.iter().any(|w| w.id == entry.id) {
                let id = Some(entry.id.clone());
                self.ask(turn, Ask::Cancel { id });
            }
            return Err(SkipReason::TooManyOpen);
        }
        if let Some(most) = rules.entries_per_day {
            // An order that replaces a waiting one of the same name does not
            // count twice.
            let waiting = turn.account.waiting.iter();
            let waiting = waiting
                .filter(|w| w.id != entry.id && !turn.asks_for(&w.id))
                .count();
            let asked = turn.entries_other_than(&entry.id);
            if self.progress.entries_today as usize + waiting + asked >= most as usize {
                return Err(SkipReason::TooManyToday);
            }
        }
        let option = match &entry.option {
            None => None,
            Some((right, strikes, expiry)) => Some(OptionAsk {
                right: *right,
                strikes: self
                    .decimal(strikes)
                    .map(|strikes| strikes.round())
                    .filter(|strikes| strikes.abs() <= Decimal::from(MOST_STRIKES))
                    .and_then(|strikes| i32::try_from(strikes).ok())
                    .ok_or(SkipReason::NoStrike)?,
                expiry: *expiry,
                price: turn.candle.close,
            }),
        };
        let price = |code: &Option<Code>| match code {
            None => Ok(None),
            Some(code) => self
                .decimal(code)
                .filter(|price| *price > Decimal::ZERO)
                .map(Some)
                .ok_or(SkipReason::NoPrice),
        };
        let limit = price(&entry.limit)?;
        let trigger = price(&entry.trigger)?;
        let quantity = self.quantity(
            entry,
            turn.account,
            limit.or(trigger).unwrap_or(turn.candle.close),
        )?;
        let (exits, whole) = self.exits(&entry.exits);
        if !whole {
            // Never enter without a stop the strategy asked for.
            return Err(SkipReason::NoPrice);
        }
        let ask = Ask::Enter {
            id: entry.id.clone(),
            side: entry.side,
            quantity,
            limit,
            trigger,
            group: entry.group.clone(),
            exits,
            open_entries,
        };
        self.ask_for(turn, option, ask);
        Ok(())
    }

    fn quantity(
        &self,
        entry: &Enter,
        account: &Account,
        price: Decimal,
    ) -> Result<Quantity, SkipReason> {
        let size = self
            .decimal(&entry.size)
            .filter(|size| *size > Decimal::ZERO)
            .ok_or(SkipReason::NoSize)?;
        let money = match entry.unit {
            Unit::Lots => return Ok(Quantity::Lots(size)),
            Unit::Units => return Ok(Quantity::Units(size)),
            Unit::Money => Some(size),
            Unit::EquityPercent => account
                .equity
                .ok_or(SkipReason::NoEquity)?
                .checked_mul(size)
                .and_then(|money| money.checked_div(Decimal::ONE_HUNDRED)),
        };
        let lots = money
            .zip(price.checked_mul(account.lot_size))
            .and_then(|(money, lot)| money.checked_div(lot))
            .map(|lots| lots.floor())
            .filter(|lots| *lots > Decimal::ZERO)
            .ok_or(SkipReason::NoSize)?;
        Ok(Quantity::Lots(lots))
    }

    /// The part as a number: `Some(None)` is everything, `None` a part whose
    /// size is missing.
    #[allow(clippy::option_option)]
    fn part(&self, part: Option<&PartOf>) -> Option<Option<Part>> {
        let Some((share, size)) = part else {
            return Some(None);
        };
        let size = self.decimal(size).filter(|size| *size > Decimal::ZERO)?;
        Some(Some(match share {
            Share::Percent => Part::Percent(size),
            Share::Units => Part::Units(size),
            Share::Lots => Part::Lots(size),
            Share::TotalUnits => Part::TotalUnits(size),
        }))
    }

    /// The exits as numbers, and whether every one had a usable value.
    fn exits(&self, exits: &Protect) -> (ExitLevels, bool) {
        let mut whole = true;
        let mut level = |level: &Placed| {
            let value = self.decimal(&level.1).filter(|v| *v > Decimal::ZERO);
            whole &= value.is_some();
            value.map(match level.0 {
                Measure::Points => ExitLevel::Points,
                Measure::Percent => ExitLevel::Percent,
                Measure::Price => ExitLevel::Price,
            })
        };
        let stop = exits.stop.as_ref().and_then(&mut level);
        let target = exits.target.as_ref().and_then(&mut level);
        let trail = exits.trail.as_ref().and_then(|(by, after)| {
            let by = level(by)?;
            match after {
                None => Some(TrailLevel { by, after: None }),
                Some(after) => level(after).map(|after| TrailLevel {
                    by,
                    after: Some(after),
                }),
            }
        });
        (
            ExitLevels {
                stop,
                target,
                trail,
            },
            whole,
        )
    }

    fn decimal(&self, code: &Code) -> Option<Decimal> {
        code.value(&self.table).number().and_then(to_decimal)
    }

    /// At the square-off time, cancels every waiting entry and closes the
    /// position, whatever the rules asked for.
    fn square_off(&mut self, turn: &mut Turn<'_>) {
        let Some(clock) = self.program.exits.square_off else {
            return;
        };
        let late = turn.candle.close_time.date() != turn.candle.open_time.date();
        if !late && minute_of(turn.candle.close_time) < clock.minutes() {
            return;
        }
        self.flatten(turn);
    }

    /// Follows the account against the strategy's limits, and answers why no
    /// entry may be taken on this candle, if so.
    fn limits(&mut self, account: &Account, updates: &[OrderUpdate]) -> Option<SkipReason> {
        let limits = &self.program.limits;
        let progress = &mut self.progress;
        let day = progress.last_candle.map(|candle| candle.date());
        progress.orders_today += count_orders(updates, day);
        let most = |code: &Code| code.value(&self.table).number().and_then(to_decimal);
        if let Some(code) = &limits.orders_per_day
            && most(code).is_none_or(|most| Decimal::from(progress.orders_today) >= most)
        {
            progress.day_over.get_or_insert(SkipReason::TooManyToday);
        }
        if limits.day_loss.is_none() && limits.drawdown.is_none() && limits.losing_days.is_none() {
            return progress.day_over;
        }
        let Some(money) = account.equity else {
            return Some(SkipReason::NoEquity);
        };
        progress.money = Some(money);
        // The first day starts from what its first candle found.
        progress.day_start.get_or_insert(money);
        let day_best = progress.day_best.map_or(money, |best| best.max(money));
        let best = progress.best.map_or(money, |best| best.max(money));
        progress.day_best = Some(day_best);
        progress.best = Some(best);
        // A limit that can't be worked out counts as reached.
        let is_reached = |limit: &Option<(bool, Code)>, best: Decimal| {
            limit.as_ref().is_some_and(|(is_percent, code)| {
                let most = most(code).and_then(|most| {
                    if *is_percent {
                        most.checked_mul(best)?.checked_div(Decimal::ONE_HUNDRED)
                    } else {
                        Some(most)
                    }
                });
                let lost = best.checked_sub(money);
                most.zip(lost).is_none_or(|(most, lost)| lost >= most)
            })
        };
        if is_reached(&limits.day_loss, day_best) {
            progress.day_over = Some(SkipReason::LostTooMuch);
        }
        progress.is_over |= is_reached(&limits.drawdown, best);
        progress.is_over |= limits.losing_days.as_ref().is_some_and(|code| {
            most(code).is_none_or(|most| Decimal::from(progress.losing_days) >= most)
        });
        if progress.is_over {
            return Some(SkipReason::LostTooMuch);
        }
        progress.day_over
    }

    /// Cancels every waiting entry and closes the position, whatever the
    /// rules asked for.
    fn flatten(&mut self, turn: &mut Turn<'_>) {
        let nothing = Ask::Cancel { id: None };
        if !turn.account.waiting.is_empty() && !turn.has_asked(&nothing) {
            self.ask(turn, nothing);
        }
        let all = Ask::Close {
            id: None,
            part: None,
        };
        if turn.account.position.is_some() && !turn.has_asked(&all) {
            self.ask(turn, all);
        }
    }
}

/// One candle's work.
struct Turn<'a> {
    candle: &'a Candle,
    account: &'a Account,
    /// Why no entry may be taken, if so.
    shut: Option<SkipReason>,
    asked: Decision,
}

impl Turn<'_> {
    /// Whether anything is open, waiting or asked for that exits could
    /// belong to.
    fn has_entry(&self) -> bool {
        self.account.position.is_some()
            || !self.account.waiting.is_empty()
            || self.entry_ids().next().is_some()
    }

    fn has_asked(&self, ask: &Ask) -> bool {
        self.asked.requests.iter().any(|r| r.ask == *ask)
    }

    fn entry_ids(&self) -> impl Iterator<Item = &str> {
        self.asked.requests.iter().filter_map(|r| match &r.ask {
            Ask::Enter { id, .. } => Some(id.as_str()),
            _ => None,
        })
    }

    /// Whether the rules have asked for something that closes what is held on
    /// `side`, at the next price.
    fn leaves(&self, side: Side) -> bool {
        self.asked.requests.iter().any(|r| match &r.ask {
            Ask::Close { .. } => true,
            Ask::Enter {
                side: other,
                limit: None,
                trigger: None,
                ..
            } => *other != side,
            _ => false,
        })
    }

    fn asks_for(&self, id: &str) -> bool {
        self.entry_ids().any(|asked| asked == id)
    }

    fn entries_other_than(&self, id: &str) -> usize {
        self.entry_ids().filter(|asked| *asked != id).count()
    }
}

/// Why a saved run can't carry on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreError {
    /// The saved strategy has problems.
    Strategy(Vec<Problem>),
    /// The candles don't fit the run.
    Run(RunError),
}

/// Runs a strategy over past candles.
///
/// `each` sees every candle's decision and the updates that led to it. The
/// answer is the news that came after the last candle's decision.
///
/// # Errors
///
/// [`RunError`] when the strategy had to be stopped.
pub fn replay(
    runner: &mut Runner,
    filler: &mut dyn Filler,
    candles: &[Candle],
    each: &mut dyn FnMut(&Candle, &[OrderUpdate], &Decision),
) -> Result<Vec<OrderUpdate>, RunError> {
    replay_while(runner, filler, candles, &mut |candle, news, decision| {
        each(candle, news, decision);
        ControlFlow::Continue(())
    })
}

/// Sees a candle, the news that came with it and what was decided on it, and
/// says whether to go on.
pub type Watch<'a> = dyn FnMut(&Candle, &[OrderUpdate], &Decision) -> ControlFlow<()> + 'a;

/// As [`replay`], until `each` breaks off. What the last decision it saw
/// asked for is then not given to `filler`.
///
/// # Errors
///
/// [`RunError`] when the strategy had to be stopped.
pub fn replay_while(
    runner: &mut Runner,
    filler: &mut dyn Filler,
    candles: &[Candle],
    each: &mut Watch<'_>,
) -> Result<Vec<OrderUpdate>, RunError> {
    let mut news = Vec::new();
    for candle in candles {
        news.extend(filler.candle(candle));
        let decision = runner.on_candle(candle, &filler.account(), &news)?;
        if each(candle, &news, &decision).is_break() {
            return Ok(Vec::new());
        }
        news = filler.submit(candle, &decision.requests);
    }
    Ok(news)
}

fn count_entries(updates: &[OrderUpdate], day: Date) -> u32 {
    let entries = updates.iter().filter(|update| {
        matches!(&update.state, OrderState::Filled(fill)
            if fill.reason == FillReason::Entry && fill.time.date() == day)
    });
    u32::try_from(entries.count()).unwrap_or(u32::MAX)
}

/// Orders filled on `day`. An entry the other way fills once, though it also
/// closes, and so does one close of several entries.
fn count_orders(updates: &[OrderUpdate], day: Option<Date>) -> u32 {
    let mut closes = Vec::new();
    let orders = updates.iter().filter(|update| match &update.state {
        OrderState::Filled(fill) if Some(fill.time.date()) == day => match fill.reason {
            FillReason::Reverse => false,
            FillReason::Close => {
                let is_new = !closes.contains(&update.number);
                closes.push(update.number);
                is_new
            }
            _ => true,
        },
        _ => false,
    });
    u32::try_from(orders.count()).unwrap_or(u32::MAX)
}

/// Entries, or parts of them, that were closed.
fn count_exits(updates: &[OrderUpdate]) -> u64 {
    let exits = updates.iter().filter(|update| {
        matches!(&update.state, OrderState::Filled(fill) if fill.reason != FillReason::Entry)
    });
    u64::try_from(exits.count()).unwrap_or(u64::MAX)
}

fn minute_of(moment: IstDateTime) -> u16 {
    let time = moment.time();
    u16::from(time.hour()) * 60 + u16::from(time.minute())
}

/// The double nearest `value`.
const fn sign(side: Side) -> f64 {
    match side {
        Side::Buy => 1.0,
        Side::Sell => -1.0,
    }
}

fn to_f64(value: Decimal) -> f64 {
    value.to_string().parse().unwrap_or(f64::NAN)
}

/// `value` to [`PRICE_PLACES`] places; `None` when it does not fit.
fn to_decimal(value: f64) -> Option<Decimal> {
    if !value.is_finite() {
        return None;
    }
    Decimal::from_str_exact(&format!("{value:.PRICE_PLACES$}"))
        .ok()
        .map(|value| value.normalize())
}
