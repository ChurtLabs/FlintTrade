//! One run of the agent: what it holds and what it does.
//!
//! The AI model only names a side. Everything else is decided here: whether
//! it may enter, how much, and when a position closes. A stop, a target, the
//! day's loss, the end of the session, a stop by the person and the kill
//! switch close it, whatever the model says.
//!
//! On an index it buys one lot of a call when the model expects a rise and of a
//! put when it expects a fall ([`super::options`]); everything above holds for
//! the option's own price.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use flinttrade_core::Decimal;
use flinttrade_core::codes::Product;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::Engine;
use flinttrade_engine::practice::MARKET_TICK_MAX_AGE_SECONDS;
use flinttrade_store::agent_runs::{AgentRunsDb, stamp};
use flinttrade_strategy::file::Side;
use flinttrade_strategy::orders::FillReason;
use flinttrade_strategy::plain::{Desk as _, ToTrade};
use serde_json::{Value, json};
use time::{Date, Duration};

use super::lock;
use super::options::Pair;
use super::plan::{Plan, Trades};
use super::question::{Act, Choice};
use crate::strategy_runs::desk::{Contract, Fills, PracticeAccount};

/// How long an exit that was not done waits before it is tried again.
const TRY_AGAIN: Duration = Duration::seconds(5);
/// How long before the Practice account's own square-off it closes all.
const BEFORE_SQUARE_OFF: Duration = Duration::minutes(3);

/// Why it is over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// By the kill switch.
    Killed,
    /// By something it can't go on after, in words.
    Failed(String),
}

/// Why a position is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Stop,
    Target,
    DayLoss,
    Session,
    Asked,
    KillSwitch,
    Fault,
}

impl Why {
    const fn code(self) -> &'static str {
        match self {
            Self::Stop => "stop_loss",
            Self::Target => "take_profit",
            Self::DayLoss => "day_loss",
            Self::Session => "session_end",
            Self::Asked => "stop_requested",
            Self::KillSwitch => "kill_switch",
            Self::Fault => "fault",
        }
    }

    /// For the order's note.
    const fn words(self) -> &'static str {
        match self {
            Self::Stop => "its stop-loss was reached",
            Self::Target => "its target was reached",
            Self::DayLoss => "the agent reached its loss for the day",
            Self::Session => "the session is ending",
            Self::Asked => "the person stopped the agent",
            Self::KillSwitch => "the kill switch is on",
            Self::Fault => "the agent can't go on",
        }
    }
}

/// A position the agent opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub long: bool,
    /// It gains when the share or the index rises: so a bought share or call.
    pub rises: bool,
    pub units: i64,
    pub entry: Decimal,
    pub stop: Decimal,
    pub target: Decimal,
}

impl Held {
    pub fn new((long, rises): (bool, bool), units: i64, entry: Decimal, plan: &Plan) -> Self {
        let away = |percent: Decimal, up: bool| {
            let part = percent / Decimal::ONE_HUNDRED;
            let factor = if up {
                Decimal::ONE + part
            } else {
                Decimal::ONE - part
            };
            (entry * factor).round_dp(2)
        };
        Self {
            long,
            rises,
            units,
            entry,
            stop: away(plan.stop_loss_pct, !long),
            target: away(plan.take_profit_pct, long),
        }
    }

    /// What `units` of it made at `price`, before charges.
    fn profit(&self, price: Decimal, units: i64) -> Decimal {
        let each = if self.long {
            price - self.entry
        } else {
            self.entry - price
        };
        each * Decimal::from(units)
    }

    /// Whether `price` closes it.
    fn done_at(&self, price: Decimal) -> Option<Why> {
        let (lost, won) = if self.long {
            (price <= self.stop, price >= self.target)
        } else {
            (price >= self.stop, price <= self.target)
        };
        lost.then_some(Why::Stop).or(won.then_some(Why::Target))
    }
}

/// One share it may trade, or one index whose options it may buy.
pub struct Share {
    /// For what it trades. On an index that is the option it holds, or else the
    /// last one it looked at.
    account: PracticeAccount,
    /// The options it may buy now; only on an index.
    pair: Option<Pair>,
    held: Option<Held>,
    entries: u64,
    wait_until: Option<IstDateTime>,
}

/// A share or an index as it stands before a look.
pub struct Look {
    pub name: String,
    /// What it trades there now.
    pub contract: Contract,
    /// The live price of that.
    pub price: Option<Decimal>,
    pub held: Option<Held>,
    pub entries_left: u64,
}

/// Why an order is sent.
struct Said<'a> {
    /// The order's note.
    note: String,
    /// The model's reason, or a rule's code.
    why: &'a str,
    /// The direction the model chose; `None` for a rule.
    act: Option<Act>,
}

/// The run's record.
#[derive(Clone)]
pub struct Ledger {
    pub db: Arc<Mutex<AgentRunsDb>>,
    pub run_id: String,
}

impl Ledger {
    fn record(&self, kind: &str, data: &Value, now: IstDateTime) -> Result<(), End> {
        lock(&self.db)
            .record(&self.run_id, kind, data, now)
            .map_err(|_| End::Failed(NOT_RECORDED.to_owned()))
    }
}

const NOT_RECORDED: &str = "The agent's record could not be saved, and it does not trade without one. Check the free space of your disk.";
const UNCLEAR: &str =
    "The last order's outcome could not be read. Look at your Practice orders and positions.";

/// Everything one run knows.
pub struct Work {
    engine: Arc<Engine>,
    pub plan: Plan,
    pub ledger: Ledger,
    shares: BTreeMap<String, Share>,
    /// The day the counts are of.
    day: Option<Date>,
    closed_today: Decimal,
    closed_before: Decimal,
    looks: u64,
    calls_today: u64,
    day_loss_hit: bool,
    squared_off: bool,
    signals: BTreeMap<String, &'static str>,
    began: String,
}

impl Work {
    pub fn new(
        engine: &Arc<Engine>,
        plan: Plan,
        ledger: Ledger,
        contracts: Vec<(String, Contract)>,
        stop: &Arc<std::sync::atomic::AtomicBool>,
        now: IstDateTime,
    ) -> Self {
        let shares = contracts.into_iter().map(|(name, contract)| {
            let account = PracticeAccount {
                engine: Arc::clone(engine),
                name: "Agent".to_owned(),
                note: None,
                stopped: Arc::clone(stop),
                closing: false,
                refusal: None,
                unclear: false,
                fills: Fills::default(),
                contract,
            };
            let share = Share {
                pair: None,
                held: None,
                entries: 0,
                wait_until: None,
                account,
            };
            (name, share)
        });
        Self {
            engine: Arc::clone(engine),
            shares: shares.collect(),
            plan,
            ledger,
            day: None,
            closed_today: Decimal::ZERO,
            closed_before: Decimal::ZERO,
            looks: 0,
            calls_today: 0,
            day_loss_hit: false,
            squared_off: false,
            signals: BTreeMap::new(),
            began: stamp(now),
        }
    }

    fn price_of(&self, contract: &Contract, now: IstDateTime) -> Option<Decimal> {
        let Contract {
            exchange, symbol, ..
        } = contract;
        self.engine.with_state(|state| {
            let ticks = &state.practice.ticks;
            ticks.fresh(exchange, symbol, now, MARKET_TICK_MAX_AGE_SECONDS)
        })
    }

    /// The live price of what it trades in `symbol`.
    fn price(&self, symbol: &str, now: IstDateTime) -> Option<Decimal> {
        self.price_of(&self.shares.get(symbol)?.account.contract, now)
    }

    pub fn holds_any(&self) -> bool {
        self.shares.values().any(|share| share.held.is_some())
    }

    pub fn closed_today(&self) -> Decimal {
        self.closed_today
    }

    /// Whether the market is open and it may look at it.
    pub fn trades_now(&self, now: IstDateTime) -> bool {
        let open = |share: &Share| {
            let Contract {
                exchange, symbol, ..
            } = &share.account.contract;
            self.engine.session_open(exchange, symbol, now)
        };
        !self.squared_off && self.shares.values().any(open)
    }

    /// Whether each of its shares has a live price. An index's options are
    /// chosen in the look itself.
    pub fn has_prices(&self, now: IstDateTime) -> bool {
        self.plan.trades == Trades::IndexOptions
            || self
                .shares
                .keys()
                .all(|symbol| self.price(symbol, now).is_some())
    }

    /// The options it may buy on the index `name` from now on.
    pub fn offer(&mut self, name: &str, pair: Pair) {
        if let Some(share) = self.shares.get_mut(name) {
            if share.held.is_none() {
                // Its session is the one of an option still to expire.
                share.account.contract = pair.call.clone();
            }
            share.pair = Some(pair);
        }
    }

    /// The shares worth a question now.
    pub fn to_look_at(&self, now: IstDateTime) -> Vec<Look> {
        if self.day_loss_hit || self.squared_off {
            return Vec::new();
        }
        self.shares
            .iter()
            .filter_map(|(symbol, share)| {
                let left = self
                    .plan
                    .max_trades_per_symbol
                    .saturating_sub(share.entries);
                (left > 0 || share.held.is_some()).then(|| Look {
                    name: symbol.clone(),
                    contract: share.account.contract.clone(),
                    price: self.price(symbol, now),
                    held: share.held.clone(),
                    entries_left: left,
                })
            })
            .collect()
    }

    /// Counts one question to the model; `false` when it has none left
    /// today.
    pub fn may_ask(&mut self, now: IstDateTime) -> Result<bool, End> {
        if self.calls_today >= self.plan.model_call_limit {
            return Ok(false);
        }
        self.calls_today += 1;
        self.ledger
            .record("model_attempt_reserved", &self.usage(), now)?;
        if self.calls_today == self.plan.model_call_limit {
            self.ledger
                .record("model_limit_exhausted", &self.usage(), now)?;
        }
        Ok(true)
    }

    /// Something it lacked for a look.
    pub fn lacked(&self, kind: &str, data: &Value, now: IstDateTime) -> Result<(), End> {
        self.ledger.record(kind, data, now)
    }

    /// Between two looks: a new day, what was closed elsewhere, the end of
    /// the session, the stops and targets, and the day's loss.
    pub fn step(&mut self, now: IstDateTime) -> Result<(), End> {
        self.let_go(now)?;
        if self.day != Some(now.date()) && !self.holds_any() {
            self.day = Some(now.date());
            self.closed_before += std::mem::take(&mut self.closed_today);
            self.calls_today = 0;
            (self.day_loss_hit, self.squared_off) = (false, false);
            for share in self.shares.values_mut() {
                share.entries = 0;
            }
        }
        if self
            .engine
            .with_state(|state| state.kill.switch.is_active())
        {
            self.ledger
                .record("safety_brake", &json!({"code": "kill_switch"}), now)?;
            return Err(End::Killed);
        }
        let ends = self.engine.with_state(|state| {
            let config = &state.practice.book.config;
            let then = IstDateTime::from_offset(now.as_offset() + BEFORE_SQUARE_OFF);
            let mut symbols = self.shares.keys();
            symbols.any(|symbol| config.square_off_due(self.plan.venue(symbol), then))
        });
        if ends && !self.squared_off {
            self.squared_off = true;
            if self.holds_any() || self.looks > 0 {
                self.ending("Market session boundary", now)?;
                if !self.holds_any() {
                    self.flat(now)?;
                }
            }
        }
        if self.squared_off {
            if self.holds_any() {
                self.close_all(Why::Session, now)?;
                if !self.holds_any() {
                    self.flat(now)?;
                }
            }
            return Ok(());
        }
        let symbols: Vec<_> = self.shares.keys().cloned().collect();
        for symbol in &symbols {
            let held = self.shares[symbol].held.as_ref();
            let done = held
                .zip(self.price(symbol, now))
                .and_then(|(held, price)| held.done_at(price));
            if let Some(why) = done {
                self.close(symbol, why, now)?;
            }
        }
        let open = self.open_profit(now);
        if !self.day_loss_hit && self.closed_today + open <= -self.plan.day_loss() {
            self.day_loss_hit = true;
            self.ledger.record(
                "cycle_finished",
                &json!({"cycle": self.looks, "actions": {}, "reason": "stop_loss_hit"}),
                now,
            )?;
        }
        if self.day_loss_hit {
            self.close_all(Why::DayLoss, now)?;
        }
        Ok(())
    }

    /// Does what the model chose, as far as the limits let it.
    pub fn act(&mut self, choices: &BTreeMap<String, Choice>, now: IstDateTime) -> Result<(), End> {
        let mut actions = serde_json::Map::new();
        for (symbol, choice) in choices {
            let signal = choice.act.code(self.plan.trades);
            self.signals.insert(symbol.clone(), signal);
            let order = match choice.act {
                Act::Hold => Value::Null,
                Act::Buy | Act::Sell => self.choose(symbol, choice, now)?,
            };
            actions.insert(
                symbol.clone(),
                json!({"signal": signal, "reason": choice.reason, "order": order}),
            );
        }
        self.looks += 1;
        self.ledger.record(
            "cycle_finished",
            &json!({"cycle": self.looks, "actions": actions}),
            now,
        )
    }

    fn choose(&mut self, symbol: &str, choice: &Choice, now: IstDateTime) -> Result<Value, End> {
        let blocked = |reason: String| Ok(json!({"status": "blocked", "reason": reason}));
        let rises = choice.act == Act::Buy;
        let most = self.plan.max_trades_per_symbol;
        let Some(share) = self.shares.get(symbol) else {
            return Ok(Value::Null);
        };
        let said = |note| Said {
            note,
            why: &choice.reason,
            act: Some(choice.act),
        };
        if let Some(held) = &share.held {
            if held.rises == rises {
                return blocked(format!("Already in position for {symbol}"));
            }
            let note = format!(
                "The AI model chose to close the {} position in {}: {}",
                if held.long { "bought" } else { "sold" },
                share.account.contract.symbol,
                choice.reason
            );
            let (buy, units) = (!held.long, held.units);
            return self.send(symbol, (buy, units, FillReason::Close), said(note), now);
        }
        if share
            .account
            .stopped
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return blocked("stop_requested".to_owned());
        }
        if self.day_loss_hit {
            return blocked("Daily stop-loss already hit".to_owned());
        }
        if self.squared_off {
            return blocked("Already squared off for today".to_owned());
        }
        if share.entries >= most {
            return blocked(format!("Max trades ({most}) reached for {symbol}"));
        }
        let (buy, units, note) = match self.plan.trades {
            Trades::Shares => {
                let units = i64::try_from(self.plan.max_position_size).unwrap_or(i64::MAX);
                let does = if rises { "buy" } else { "sell" };
                let note = format!("The AI model chose to {does} {symbol}: {}", choice.reason);
                (rises, units, note)
            }
            Trades::IndexOptions => {
                let Some(pair) = &share.pair else {
                    return blocked("Today's options on it are not known.".to_owned());
                };
                let option = if rises { &pair.call } else { &pair.put }.clone();
                let lot = pair.lot;
                if let Some(why) = self.beyond_the_day(&option, lot, now) {
                    return blocked(why);
                }
                let note = format!(
                    "The AI model expects {symbol} to {}, so the agent buys one lot of {}: {}",
                    if rises { "rise" } else { "fall" },
                    option.symbol,
                    choice.reason
                );
                if let Some(share) = self.shares.get_mut(symbol) {
                    share.account.contract = option;
                }
                (true, lot, note)
            }
        };
        let account = self.shares.get(symbol).map(|share| &share.account);
        if let Some(account) = account.filter(|account| account.net() != 0) {
            return blocked(format!(
                "Your Practice account holds {} already, from outside this run.",
                account.contract.symbol
            ));
        }
        self.send(symbol, (buy, units, FillReason::Entry), said(note), now)
    }

    /// Why one lot of `option` is too large for what is left of the day's
    /// loss: its own stop-loss would pass it. `None` when it fits, and when it
    /// has no price, as no order goes out without one.
    fn beyond_the_day(&self, option: &Contract, lot: i64, now: IstDateTime) -> Option<String> {
        let price = self.price_of(option, now)?;
        let part = self.plan.stop_loss_pct / Decimal::ONE_HUNDRED;
        let risk = (price * part * Decimal::from(lot)).round_dp(2);
        let left = self.plan.day_loss() + self.closed_today + self.open_profit(now);
        (risk > left).then(|| {
            format!(
                "At its stop-loss one lot of {} would lose ₹{}, more than the ₹{} left of your loss for the day.",
                option.symbol,
                risk.normalize(),
                left.max(Decimal::ZERO).round_dp(2).normalize()
            )
        })
    }

    /// What its open positions made so far, before charges.
    fn open_profit(&self, now: IstDateTime) -> Decimal {
        self.shares
            .iter()
            .filter_map(|(symbol, share)| {
                let held = share.held.as_ref()?;
                Some(held.profit(self.price(symbol, now)?, held.units))
            })
            .sum()
    }

    /// Sends one order and records how it ended.
    fn send(
        &mut self,
        symbol: &str,
        (buy, units, reason): (bool, i64, FillReason),
        Said { note, why, act }: Said<'_>,
        now: IstDateTime,
    ) -> Result<Value, End> {
        let action = if buy { "BUY" } else { "SELL" };
        let price = self.price(symbol, now);
        let is_entry = reason == FillReason::Entry;
        let trades = self.plan.trades;
        let Some(share) = self.shares.get_mut(symbol) else {
            return Ok(Value::Null);
        };
        let traded = &share.account.contract.symbol;
        let order = json!({"symbol": traded, "action": action, "quantity": units});
        let told = |response: Value| {
            let by = if act.is_some() { "model" } else { "rule" };
            let mut told = json!({"order": order, "response": response, "by": by, "reason": why, "entry": is_entry});
            if let Some(act) = act.filter(|_| trades == Trades::IndexOptions) {
                told["index"] = json!(symbol);
                told["view"] = json!(act.code(trades));
            }
            told
        };
        let Some(price) = price else {
            share.wait_until = Some(later(now, TRY_AGAIN));
            let message = "There is no live price for it now.";
            let response = json!({"status": "error", "code": "no_live_price", "message": message});
            self.ledger
                .record("dispatch_result", &told(response), now)?;
            return Ok(json!({"status": "refused", "reason": message}));
        };
        // Before it is sent: an order there is no word of can't be explained.
        self.ledger.record("dispatch_intent", &order, now)?;
        share.account.note = Some(note);
        share.account.refusal = None;
        share.account.closing = !is_entry;
        let trade = ToTrade {
            side: if buy { Side::Buy } else { Side::Sell },
            units: Decimal::from(units),
            limit: None,
            price,
            reason,
        };
        let done = share.account.trade(&trade);
        share.account.closing = false;
        match done {
            Ok(fill) => {
                if is_entry {
                    share.entries += 1;
                    let rises = act.map_or(buy, |act| act == Act::Buy);
                    share.held = Some(Held::new((buy, rises), units, fill, &self.plan));
                } else if let Some(held) = share.held.take() {
                    self.closed_today += held.profit(fill, units);
                }
                let response = json!({"status": "COMPLETE", "fill_price": fill.to_string()});
                self.ledger
                    .record("dispatch_result", &told(response), now)?;
                Ok(json!({"status": "filled"}))
            }
            Err(_) if share.account.unclear => {
                let response = json!({"status": "error", "order_outcome": "unknown"});
                self.ledger
                    .record("dispatch_result", &told(response), now)?;
                Err(End::Failed(UNCLEAR.to_owned()))
            }
            Err(_) => {
                share.wait_until = Some(later(now, TRY_AGAIN));
                let (code, message) = share.account.refusal.take().unwrap_or_default();
                let response = json!({"status": "error", "code": code, "message": message});
                self.ledger
                    .record("dispatch_result", &told(response), now)?;
                Ok(json!({"status": "refused", "reason": message}))
            }
        }
    }

    fn close(&mut self, symbol: &str, why: Why, now: IstDateTime) -> Result<(), End> {
        let Some(share) = self.shares.get(symbol) else {
            return Ok(());
        };
        let Some(held) = &share.held else {
            return Ok(());
        };
        let is_last = matches!(why, Why::Asked | Why::KillSwitch | Why::Fault);
        if !is_last && share.wait_until.is_some_and(|until| now < until) {
            return Ok(());
        }
        let (buy, units) = (!held.long, held.units);
        let reason = match why {
            Why::Stop => FillReason::Stop,
            Why::Target => FillReason::Target,
            _ => FillReason::Close,
        };
        let traded = &share.account.contract.symbol;
        let said = Said {
            note: format!("The agent closes {traded}: {}.", why.words()),
            why: why.code(),
            act: None,
        };
        self.send(symbol, (buy, units, reason), said, now)?;
        Ok(())
    }

    fn close_all(&mut self, why: Why, now: IstDateTime) -> Result<(), End> {
        let symbols: Vec<_> = self.shares.keys().cloned().collect();
        for symbol in &symbols {
            self.close(symbol, why, now)?;
        }
        Ok(())
    }

    /// Forgets what the account no longer holds: the person or the account's
    /// own square-off closed it.
    fn let_go(&mut self, now: IstDateTime) -> Result<(), End> {
        let mut gone = HashMap::new();
        for share in self.shares.values_mut() {
            let Some(held) = &mut share.held else {
                continue;
            };
            let net = share.account.net();
            let there = if held.long { net } else { -net }.max(0);
            if there >= held.units {
                continue;
            }
            let units = held.units - there;
            // What it got is on the account; the last price stands in here.
            let traded = &share.account.contract;
            let last = self.engine.with_state(|state| {
                let ticks = &state.practice.ticks;
                ticks.last(&traded.exchange, &traded.symbol)
            });
            self.closed_today += held.profit(last.unwrap_or(held.entry), units);
            held.units = there;
            if there == 0 {
                share.held = None;
            }
            gone.insert(traded.symbol.clone(), units);
        }
        for (symbol, units) in gone {
            self.ledger.record(
                "closed_elsewhere",
                &json!({"symbol": symbol, "quantity": units}),
                now,
            )?;
        }
        Ok(())
    }

    fn ending(&self, reason: &str, now: IstDateTime) -> Result<(), End> {
        self.ledger
            .record("session_ending", &json!({ "reason": reason }), now)
    }

    fn flat(&self, now: IstDateTime) -> Result<(), End> {
        self.ledger.record(
            "session_flat",
            &json!({"daily_pnl": self.closed_today.normalize().to_string()}),
            now,
        )
    }

    /// Closes what it holds because the person stopped it, or because it
    /// can't go on. Answers what is still open, in words.
    pub fn finish(&mut self, why: Why, now: IstDateTime) -> Option<String> {
        // The end goes on even when it can't be recorded: closing matters more.
        let _ = self.let_go(now);
        if why == Why::Asked {
            let _ = self.ending("Stop requested", now);
        }
        let symbols: Vec<_> = self.shares.keys().cloned().collect();
        let held = self.holds_any();
        for symbol in &symbols {
            let _ = self.close(symbol, why, now);
        }
        let left: Vec<_> = self
            .shares
            .values()
            .filter(|share| share.held.is_some())
            .map(|share| share.account.contract.symbol.as_str())
            .collect();
        if left.is_empty() {
            if held {
                let _ = self.flat(now);
            }
            return None;
        }
        Some(format!(
            "Still open in your Practice account: {}. Close it in Positions, as the agent no longer watches its stop-loss.",
            left.join(", ")
        ))
    }

    fn usage(&self) -> Value {
        json!({
            "model_call_limit": self.plan.model_call_limit,
            "model_calls_used": self.calls_today,
            "model_calls_remaining": self.plan.model_call_limit.saturating_sub(self.calls_today),
        })
    }

    /// How it stands, but for the run's state.
    pub fn shown(&self) -> Value {
        let positions: serde_json::Map<_, _> = self
            .shares
            .values()
            .filter_map(|share| {
                let held = share.held.as_ref()?;
                let row = json!({
                    "action": if held.long { "BUY" } else { "SELL" },
                    "quantity": held.units,
                    "entry_price": held.entry.normalize().to_string(),
                    "stop_loss": held.stop.normalize().to_string(),
                    "take_profit": held.target.normalize().to_string(),
                });
                Some((share.account.contract.symbol.clone(), row))
            })
            .collect();
        let counts: BTreeMap<_, _> = self
            .shares
            .iter()
            .filter(|(_, share)| share.entries > 0)
            .map(|(symbol, share)| (symbol, share.entries))
            .collect();
        json!({
            "started_at": self.began,
            "params": self.plan,
            "cycle_count": self.looks,
            "daily_pnl": self.closed_today.normalize().to_string(),
            "closed_pnl": (self.closed_before + self.closed_today).normalize().to_string(),
            "position_details": positions,
            "trade_counts": counts,
            "last_signals": self.signals,
            "squared_off": self.squared_off,
            "stop_loss_hit": self.day_loss_hit,
            "model_usage": self.usage(),
        })
    }
}

pub fn later(at: IstDateTime, by: Duration) -> IstDateTime {
    IstDateTime::from_offset(at.as_offset() + by)
}

/// The product of everything it trades.
pub const PRODUCT: Product = Product::Mis;
