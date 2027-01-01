//! One strategy at work.

use std::collections::VecDeque;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::journal::forward::What;
use flinttrade_engine::Engine;
use flinttrade_engine::practice::MARKET_TICK_MAX_AGE_SECONDS;
use flinttrade_strategy::file::{CandleSize, Side};
use flinttrade_strategy::legs::{Legs, OptionContract};
use flinttrade_strategy::orders::{
    Account, Ask, Candle, Filler as _, OptionAsk, OrderState, OrderUpdate,
};
use flinttrade_strategy::plain::PlainFiller;
use flinttrade_strategy::runner::Runner;
use serde_json::{Value, json};
use time::format_description::well_known::Rfc3339;
use time::{Date, Duration};

use super::desk::{Contract, PracticeAccount};
use super::record::Recorder;

/// The lines kept of what it did.
const KEPT_LINES: usize = 200;
/// How long an exit that was not done waits before it is tried again.
const TRY_AGAIN: Duration = Duration::seconds(5);
/// How long after a candle shorter than a day an entry may still follow it,
/// besides the candle's own length.
const LATE: Duration = Duration::minutes(2);

/// Why it is over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// Stopped by the user or the kill switch.
    Stopped(&'static str),
    /// Something it can't go on after.
    Failed(&'static str, String),
}

/// What a reader is told, kept apart so reading never waits for an order.
#[derive(Debug, Clone, Default)]
pub struct Shown {
    pub position: Value,
    /// The options it holds, when it chooses its own.
    pub legs: Vec<Value>,
    pub waiting: usize,
    pub last_candle: Option<String>,
    pub price: Option<String>,
    pub profit: Option<String>,
    /// The newest first.
    pub lines: VecDeque<Value>,
}

/// Finds the option an entry asks for on a day, and where its orders go.
pub type Choose =
    dyn Fn(&OptionAsk, Date) -> Result<(OptionContract, PracticeAccount), String> + Send;

/// What a strategy trades.
pub enum Book {
    /// The contract or share it was started on.
    One(Box<PlainFiller<PracticeAccount>>),
    /// The options its entries choose.
    Options(Legs<PracticeAccount>, Box<Choose>),
}

impl Book {
    fn account(&self) -> Account {
        match self {
            Self::One(filler) => filler.account(),
            Self::Options(legs, _) => legs.account(),
        }
    }

    /// What each contract's orders go through.
    fn fillers(&mut self) -> Vec<&mut PlainFiller<PracticeAccount>> {
        match self {
            Self::One(filler) => vec![filler],
            Self::Options(legs, _) => {
                let legs = legs.legs().iter_mut();
                legs.map(|leg| &mut leg.filler).collect()
            }
        }
    }
}

/// A strategy, its account and what they have done.
pub struct Work {
    pub runner: Runner,
    book: Book,
    pub size: CandleSize,
    /// The days of candles its calculations start from.
    pub days_before: i64,
    pub shown: Shown,
    /// News for the rules' next candle.
    news: Vec<OrderUpdate>,
    last_candle: Option<IstDateTime>,
    /// When the last candle given of each other instrument opened.
    last_others: Vec<Option<IstDateTime>>,
    wait_until: Option<IstDateTime>,
    /// The money it began with.
    money: Option<Decimal>,
    /// Where its fills are kept.
    record: Recorder,
}

pub fn text(at: IstDateTime) -> String {
    at.as_offset().format(&Rfc3339).unwrap_or_default()
}

const fn word(side: Side) -> &'static str {
    match side {
        Side::Buy => "buy",
        Side::Sell => "sell",
    }
}

impl Work {
    pub fn new(
        runner: Runner,
        book: Book,
        days_before: i64,
        money: Option<Decimal>,
        record: Recorder,
    ) -> Self {
        Self {
            size: runner.file().prices.candle,
            last_others: vec![None; runner.others().len()],
            runner,
            book,
            days_before,
            shown: Shown::default(),
            news: Vec::new(),
            last_candle: None,
            wait_until: None,
            money,
            record,
        }
    }

    /// Keeps `what` in the strategy's record, as done in the contract `leg`.
    /// One that can't be written is shown, and the strategy goes on.
    fn keep(&mut self, now: IstDateTime, leg: Option<usize>, what: What) {
        let contract = leg.map(|leg| self.filler(leg).desk().contract.clone());
        if let Err(error) = self.record.add(now, contract.as_ref(), what) {
            let why = format!("This could not be written to the strategy's record: {error}");
            self.line(
                now,
                json!({"state": "not_done", "code": "record_unwritten", "message": why}),
            );
        }
    }

    /// When the last candle it saw opened.
    pub fn last_candle(&self) -> Option<IstDateTime> {
        self.last_candle
    }

    /// Takes the candles before its start: they only prepare its
    /// calculations.
    pub fn warm_up(&mut self, candles: &[Candle], others: &[Vec<Candle>]) -> Result<(), End> {
        self.give(others);
        for candle in candles {
            self.runner.warm_up(candle).map_err(broken)?;
            self.last_candle = Some(candle.open_time);
        }
        self.show();
        Ok(())
    }

    /// Gives the rules the candles of other instruments they have not seen.
    fn give(&mut self, others: &[Vec<Candle>]) {
        for (other, (candles, last)) in others.iter().zip(&mut self.last_others).enumerate() {
            let new = candles.partition_point(|candle| Some(candle.open_time) <= *last);
            for candle in &candles[new..] {
                self.runner.give(other, candle);
                *last = Some(candle.open_time);
            }
        }
    }

    /// Runs the rules on each of `candles` it has not seen, with those of the
    /// other instruments they read.
    pub fn on_candles(
        &mut self,
        candles: &[Candle],
        others: &[Vec<Candle>],
        now: IstDateTime,
    ) -> Result<(), End> {
        self.give(others);
        self.let_go(now);
        let new = candles.partition_point(|candle| Some(candle.open_time) <= self.last_candle);
        for (index, candle) in candles.iter().enumerate().skip(new) {
            for leg in 0..self.book.fillers().len() {
                let given_up = self.filler(leg).give_up_market_entries("no_price");
                self.take(given_up, Some(leg), now);
            }
            let news = std::mem::take(&mut self.news);
            let account = self.book.account();
            let decision = self
                .runner
                .on_candle(candle, &account, &news)
                .map_err(broken)?;
            self.last_candle = Some(candle.open_time);
            for skipped in &decision.skipped {
                self.line(
                    now,
                    json!({"state": "skipped", "id": skipped.id, "code": skipped.reason}),
                );
            }
            // Catching up after a gap, it does not enter on an old signal.
            let is_late = index + 1 < candles.len() || self.is_late(candle, now);
            let (late, asked): (Vec<_>, Vec<_>) = decision
                .requests
                .into_iter()
                .partition(|request| is_late && matches!(request.ask, Ask::Enter { .. }));
            let mut updates: Vec<_> = late
                .iter()
                .map(|request| OrderUpdate {
                    number: request.number,
                    state: OrderState::Refused {
                        code: "too_late".to_owned(),
                    },
                })
                .collect();
            match &mut self.book {
                Book::One(filler) => updates.extend(filler.submit(candle, &asked)),
                Book::Options(legs, choose) => {
                    let day = now.date();
                    updates.extend(legs.submit(candle, &asked, &mut |ask| choose(ask, day)));
                }
            }
            self.take(updates, None, now);
        }
        self.show();
        Ok(())
    }

    fn is_late(&self, candle: &Candle, now: IstDateTime) -> bool {
        match self.size {
            CandleSize::Minutes(minutes) => {
                let age = now.as_offset() - candle.close_time.as_offset();
                age > Duration::minutes(i64::from(minutes)) + LATE
            }
            CandleSize::Day | CandleSize::Week | CandleSize::Months(_) => false,
        }
    }

    /// Looks at the kill switch, the account and the live price, and sends
    /// what they set off.
    pub fn step(&mut self, engine: &Engine, now: IstDateTime) -> Result<(), End> {
        if engine.with_state(|state| state.kill.switch.is_active()) {
            return Err(End::Stopped("kill_switch"));
        }
        self.let_go(now);
        let waits = self.wait_until.is_some_and(|until| until > now);
        if !waits {
            self.wait_until = None;
        }
        self.shown.price = None;
        for leg in 0..self.book.fillers().len() {
            let Some(price) = self.price(leg, now) else {
                continue;
            };
            self.shown.price = Some(price.to_string());
            if waits {
                continue;
            }
            let filler = self.filler(leg);
            filler.desk().refusal = None;
            let updates = filler.tick(price, now);
            let is_told = updates
                .iter()
                .any(|update| matches!(update.state, OrderState::Refused { .. }));
            self.take(updates, Some(leg), now);
            let desk = self.filler(leg).desk();
            if desk.unclear {
                return Err(End::Failed(
                    "order_unclear",
                    "The last order's outcome could not be read. Look at the Practice orders."
                        .to_owned(),
                ));
            }
            if !is_told && let Some((code, why)) = desk.refusal.take() {
                self.wait_until = Some(IstDateTime::from_offset(now.as_offset() + TRY_AGAIN));
                let mut line = json!({"state": "not_done", "code": code, "message": why});
                self.name(leg, &mut line);
                self.line(now, line);
            }
        }
        if let Book::Options(legs, _) = &mut self.book {
            legs.note_opening(now);
        }
        self.show();
        Ok(())
    }

    fn filler(&mut self, leg: usize) -> &mut PlainFiller<PracticeAccount> {
        self.book.fillers().swap_remove(leg)
    }

    /// The contracts it follows besides the one it was started on.
    pub fn options(&mut self) -> Vec<Contract> {
        let Book::Options(legs, _) = &mut self.book else {
            return Vec::new();
        };
        let legs = legs.legs().iter_mut();
        legs.filter(|leg| !leg.filler.is_idle())
            .map(|leg| leg.filler.desk().contract.clone())
            .collect()
    }

    /// Says in `line` which option it is about.
    fn name(&mut self, leg: usize, line: &mut Value) {
        if matches!(self.book, Book::Options(..)) {
            line["symbol"] = json!(self.filler(leg).desk().contract.symbol);
        }
    }

    /// The contract's live price, when it is new enough to trade at.
    fn price(&mut self, leg: usize, now: IstDateTime) -> Option<Decimal> {
        let desk = self.filler(leg).desk();
        let contract = &desk.contract;
        desk.engine.with_state(|state| {
            let ticks = &state.practice.ticks;
            let age = MARKET_TICK_MAX_AGE_SECONDS;
            ticks.fresh(&contract.exchange, &contract.symbol, now, age)
        })
    }

    /// Forgets what the account no longer holds: the user, the kill switch,
    /// the day's end or an expiry closed it.
    pub fn let_go(&mut self, now: IstDateTime) {
        for leg in 0..self.book.fillers().len() {
            self.let_go_of(leg, now);
        }
    }

    fn let_go_of(&mut self, leg: usize, now: IstDateTime) {
        let filler = self.filler(leg);
        let Some(held) = filler.account().position else {
            return;
        };
        let net = Decimal::from(filler.desk().net());
        let there = match held.side {
            Side::Buy => net,
            Side::Sell => -net,
        };
        if filler.hold_at_most(there.max(Decimal::ZERO)) {
            let gone = held.units - there.max(Decimal::ZERO);
            let side = match held.side {
                Side::Buy => Side::Sell,
                Side::Sell => Side::Buy,
            };
            let (price, charges) = filler.desk().closed_elsewhere(side, gone);
            self.keep(
                now,
                Some(leg),
                What::Filled {
                    is_buy: side == Side::Buy,
                    units: gone,
                    price,
                    charges,
                    reason: "closed_elsewhere".to_owned(),
                },
            );
            let gone = gone.normalize().to_string();
            let mut line = json!({"state": "closed_elsewhere", "units": gone});
            self.name(leg, &mut line);
            self.line(now, line);
        }
    }

    /// After it was stopped: closes what it holds. What could not be closed
    /// is still there.
    pub fn close(&mut self, now: IstDateTime) {
        self.let_go(now);
        for leg in 0..self.book.fillers().len() {
            self.close_leg(leg, now);
        }
    }

    fn close_leg(&mut self, leg: usize, now: IstDateTime) {
        if self.filler(leg).account().position.is_none() {
            return;
        }
        let price = self.price(leg, now);
        let filler = self.filler(leg);
        let desk = filler.desk();
        desk.refusal = None;
        let mut left = Some((
            "no_live_price".to_owned(),
            "Not closed. There is no live price for it now.".to_owned(),
        ));
        if let Some(price) = price {
            desk.closing = true;
            let updates = filler.close_all(price, now);
            self.take(updates, Some(leg), now);
            let desk = self.filler(leg).desk();
            desk.closing = false;
            left = desk.refusal.take();
        }
        if self.filler(leg).account().position.is_some()
            && let Some((code, why)) = left
        {
            let mut line = json!({"state": "not_done", "code": code, "message": why});
            self.name(leg, &mut line);
            self.line(now, line);
        }
    }

    /// Keeps `updates` for the rules and shows them.
    /// They came from the contract `leg`, when from one alone.
    fn take(&mut self, updates: Vec<OrderUpdate>, leg: Option<usize>, now: IstDateTime) {
        let refusal = match (&mut self.book, leg) {
            (Book::One(filler), _) => filler.desk().refusal.clone(),
            (Book::Options(..), Some(leg)) => self.filler(leg).desk().refusal.clone(),
            (Book::Options(..), None) => None,
        };
        for update in &updates {
            match &update.state {
                OrderState::Filled(fill) => {
                    let charges = leg.and_then(|leg| {
                        let fills = &mut self.filler(leg).desk().fills;
                        fills.charges.pop_front()
                    });
                    let reason = json!(fill.reason);
                    self.keep(
                        now,
                        leg,
                        What::Filled {
                            is_buy: fill.side == Side::Buy,
                            units: fill.units,
                            price: Some(fill.price),
                            charges: charges.unwrap_or_default(),
                            reason: reason.as_str().unwrap_or_default().to_owned(),
                        },
                    );
                    let mut line = json!({
                        "state": "filled",
                        "side": word(fill.side),
                        "units": fill.units.normalize().to_string(),
                        "price": fill.price.normalize().to_string(),
                        "reason": reason,
                    });
                    if let Some(leg) = leg {
                        self.name(leg, &mut line);
                    }
                    self.line(now, line);
                }
                OrderState::Refused { code } => {
                    self.keep(now, leg, What::Refused { code: code.clone() });
                    let mut line = json!({"state": "refused", "code": code});
                    if let Some((_, why)) = refusal.as_ref().filter(|(other, _)| other == code) {
                        line["message"] = json!(why);
                    }
                    if let Some(leg) = leg {
                        self.name(leg, &mut line);
                    }
                    self.line(now, line);
                }
                OrderState::Waiting | OrderState::Cancelled => {}
            }
        }
        self.news.extend(updates);
    }

    /// Adds a line, unless it only says the newest one again.
    fn line(&mut self, now: IstDateTime, mut line: Value) {
        if let Some(newest) = self.shown.lines.front_mut() {
            line["at"] = newest["at"].clone();
            if line == *newest {
                return;
            }
        }
        line["at"] = json!(text(now));
        self.shown.lines.push_front(line);
        self.shown.lines.truncate(KEPT_LINES);
    }

    /// Brings what a reader is told up to date.
    pub fn show(&mut self) {
        let account = self.book.account();
        self.shown.legs.clear();
        let is_one = matches!(self.book, Book::One(_));
        let position = account.position.filter(|_| is_one);
        for leg in (0..self.book.fillers().len()).filter(|_| !is_one) {
            let filler = self.filler(leg);
            if let Some(held) = filler.account().position {
                let leg = json!({
                    "symbol": filler.desk().contract.symbol,
                    "side": word(held.side),
                    "units": held.units.normalize().to_string(),
                    "average_price": held.average_price.normalize().to_string(),
                });
                self.shown.legs.push(leg);
            }
        }
        self.shown.position = position.map_or(Value::Null, |held| {
            json!({
                "side": word(held.side),
                "units": held.units.normalize().to_string(),
                "average_price": held.average_price.normalize().to_string(),
                "since": text(held.opened_at),
            })
        });
        self.shown.waiting = account.waiting.len();
        self.shown.last_candle = self.last_candle.map(text);
        self.shown.profit = account
            .equity
            .zip(self.money)
            .map(|(equity, money)| (equity - money).normalize().to_string());
    }
}

#[allow(clippy::needless_pass_by_value)] // for map_err
fn broken(error: flinttrade_strategy::runner::RunError) -> End {
    End::Failed("strategy_stopped", error.to_string())
}
