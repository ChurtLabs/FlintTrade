//! The Agent widget's view model: whether the engine's Practice agent is
//! trading, what it holds, what it may do, and what it did and why.
//!
//! Built from three of the engine's answers ([`crate::engine::route`]): the
//! agent's state ([`AgentState`]), its runs ([`AgentRun`]) and one run's
//! record ([`AgentEvent`]). The record is the engine's own, written before
//! and after each order, so the story here is what happened and not what
//! the AI says happened. Where the AI model gave a reason for its choice it is
//! shown as the model's own words; where it gave none, none is made up.
//!
//! The engine's codes are worded here. A refusal's own sentence is shown as
//! the engine wrote it, because it names the figures.

use std::collections::BTreeMap;

use flinttrade_core::{Decimal, ist::IstDateTime};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    ai_models::{provider_name, reason},
    en_in,
    system::{Tone, engine_time},
    words::{agent as w, ai_models as ai},
};

/// The agent's state, as `GET /api/v1/ai/agent/status` answers it in a
/// Practice session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentState {
    /// The mode it answers for: `practice`.
    #[serde(default)]
    pub mode: String,
    /// The agent is switched on in the engine's own settings.
    #[serde(default)]
    pub enabled: bool,
    /// Where it is, by code.
    #[serde(default)]
    pub status: String,
    /// The run it is in, or the last one.
    #[serde(default)]
    pub run_id: Option<String>,
    /// When that run began.
    #[serde(default)]
    pub started_at: String,
    /// What it was told to do.
    #[serde(default)]
    pub params: AgentPlan,
    /// What went wrong, by code or in the engine's words.
    #[serde(default)]
    pub error: String,
    /// Why its positions could not be closed.
    #[serde(default)]
    pub stop_failure: String,
    /// How many times it has looked at the market.
    #[serde(default)]
    pub cycle_count: u64,
    /// The profit or loss of the positions it closed today.
    #[serde(default)]
    pub daily_pnl: Option<Decimal>,
    /// The same over the whole run, when the engine adds it up.
    #[serde(default)]
    pub closed_pnl: Option<Decimal>,
    /// It stopped entering at its loss for the day.
    #[serde(default)]
    pub stop_loss_hit: bool,
    /// What it holds, by symbol.
    #[serde(default)]
    pub position_details: BTreeMap<String, AgentPosition>,
    /// Its entries today, by symbol.
    #[serde(default)]
    pub trade_counts: BTreeMap<String, u64>,
    /// The AI calls it made and may still make.
    #[serde(default)]
    pub model_usage: ModelUsage,
}

/// What the agent was told to do. Every number is the one it was started
/// with; it cannot change them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentPlan {
    /// What kind of thing it trades; empty or `shares` for shares.
    #[serde(default)]
    pub trades: String,
    /// The symbols it may trade.
    #[serde(default)]
    pub symbols: Vec<String>,
    /// Their exchange.
    #[serde(default)]
    pub exchange: String,
    /// The most units in one position.
    #[serde(default)]
    pub max_position_size: Option<u64>,
    /// Its stop-loss under an entry, in per cent.
    #[serde(default)]
    pub stop_loss_pct: Option<Decimal>,
    /// Its target over an entry, in per cent.
    #[serde(default)]
    pub take_profit_pct: Option<Decimal>,
    /// The day's loss it stops at, below zero.
    #[serde(default)]
    pub daily_stop_loss: Option<Decimal>,
    /// The most entries in one symbol in a day.
    #[serde(default)]
    pub max_trades_per_symbol: Option<u64>,
    /// Seconds between two looks at the market.
    #[serde(default)]
    pub cycle_interval_sec: Option<u64>,
    /// The person's own plan, kept with the run.
    #[serde(default)]
    pub entry_rationale: String,
    /// The AI model it asks.
    #[serde(default)]
    pub model: String,
    /// Whose it is, by code; empty for the one loaded in Unsloth Studio.
    #[serde(default)]
    pub provider: String,
}

/// One position the agent opened.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentPosition {
    /// `BUY` or `SELL`.
    #[serde(default)]
    pub action: String,
    /// Units.
    #[serde(default)]
    pub quantity: i64,
    /// The price it got.
    #[serde(default)]
    pub entry_price: Option<Decimal>,
    /// Where it gets out with a loss.
    #[serde(default)]
    pub stop_loss: Option<Decimal>,
    /// Where it gets out with a profit.
    #[serde(default)]
    pub take_profit: Option<Decimal>,
}

/// The AI calls of one run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelUsage {
    /// The most it may make.
    #[serde(default)]
    pub model_call_limit: Option<u64>,
    /// How many it made.
    #[serde(default)]
    pub model_calls_used: Option<u64>,
}

/// One run, as `GET /api/v1/ai/agent/practice/runs` lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentRun {
    /// Its id, to read its record with.
    pub run_id: String,
    /// How it stands, by code.
    pub status: String,
    /// When it began.
    #[serde(default)]
    pub created_at: String,
    /// When it last changed.
    #[serde(default)]
    pub updated_at: String,
    /// What it was told to do.
    #[serde(default)]
    pub config: AgentPlan,
    /// How it last stood.
    #[serde(default)]
    pub snapshot: AgentState,
}

/// One entry in a run's record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentEvent {
    /// Its place in the record; later entries are higher.
    pub seq: u64,
    /// What it records, by code.
    pub kind: String,
    /// What it holds.
    #[serde(default)]
    pub data: Value,
    /// When it was written.
    #[serde(default)]
    pub created_at: String,
}

/// Where the agent is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// It has never run, or its last run ended as it should.
    Off,
    /// It is getting ready.
    Starting,
    /// It waits for the market to open.
    Waiting,
    /// It looks at the market and may trade.
    Trading,
    /// It is closing what it holds.
    Stopping,
    /// Its last run ended in a fault.
    Failed,
    /// It ended without the engine being sure of its positions.
    Unsure,
    /// A state this desk does not know.
    Unknown,
}

impl Stage {
    /// The stage of an engine's status code.
    #[must_use]
    pub fn of(code: &str) -> Self {
        match code {
            "" | "idle" | "stopped" | "completed" => Self::Off,
            "starting" => Self::Starting,
            "waiting" => Self::Waiting,
            "running" => Self::Trading,
            "stopping" => Self::Stopping,
            "failed" | "error" => Self::Failed,
            "stop_failed" | "reconciliation_required" => Self::Unsure,
            _ => Self::Unknown,
        }
    }

    /// It is at work, so it can be stopped and not started.
    #[must_use]
    pub const fn at_work(self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Waiting | Self::Trading | Self::Stopping
        )
    }

    /// A new run may be asked for.
    #[must_use]
    pub const fn may_start(self) -> bool {
        matches!(self, Self::Off | Self::Failed)
    }

    /// The widget's headline.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Off => w::OFF,
            Self::Starting => w::STARTING,
            Self::Waiting => w::WAITING,
            Self::Trading => w::TRADING,
            Self::Stopping => w::STOPPING,
            Self::Failed => w::FAILED,
            Self::Unsure => w::UNSURE,
            Self::Unknown => w::UNKNOWN,
        }
    }

    /// How that looks.
    #[must_use]
    pub const fn tone(self) -> Tone {
        match self {
            Self::Trading => Tone::Good,
            Self::Failed | Self::Unsure => Tone::Bad,
            Self::Unknown | Self::Stopping => Tone::Warn,
            Self::Off | Self::Starting | Self::Waiting => Tone::Plain,
        }
    }
}

impl AgentState {
    /// Where it is.
    #[must_use]
    pub fn stage(&self) -> Stage {
        Stage::of(&self.status)
    }

    /// What it may do, as label and value; none before its first run.
    #[must_use]
    pub fn plan_rows(&self) -> Vec<(&'static str, String)> {
        self.params.rows()
    }

    /// Its entries today.
    #[must_use]
    pub fn entries(&self) -> u64 {
        self.trade_counts.values().sum()
    }
}

impl AgentPlan {
    /// What it may do, as label and value.
    #[must_use]
    pub fn rows(&self) -> Vec<(&'static str, String)> {
        let options = self.trades == Trades::IndexOptions.code();
        let mut rows = Vec::new();
        if !self.symbols.is_empty() {
            let symbols = self.symbols.join(", ");
            let traded = if options {
                w::options_on(&symbols)
            } else {
                symbols
            };
            rows.push((w::MAY_TRADE, traded));
        }
        if let Some(units) = self.max_position_size {
            let largest = if options {
                w::ONE_LOT.to_owned()
            } else {
                w::units(units)
            };
            rows.push((w::LARGEST, largest));
        }
        if let Some(stop) = self.stop_loss_pct {
            rows.push((w::STOP, percent(stop)));
        }
        if let Some(target) = self.take_profit_pct {
            rows.push((w::TARGET, percent(target)));
        }
        if let Some(entries) = self.max_trades_per_symbol {
            rows.push((w::ENTRIES_EACH, entries.to_string()));
        }
        if let Some(loss) = self.daily_stop_loss {
            rows.push((w::DAY_LOSS, en_in::rupees(loss.abs(), 0)));
        }
        if !self.model.is_empty() {
            let model = if self.provider.is_empty() {
                self.model.clone()
            } else {
                ai::model_at(&self.model, provider_name(&self.provider))
            };
            rows.push((w::MODEL, model));
        }
        rows
    }
}

fn percent(value: Decimal) -> String {
    format!("{}%", value.normalize())
}

/// One thing the agent did, newest first in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deed {
    /// The place in the record it was read from.
    pub seq: u64,
    /// When, in IST.
    pub at: Option<IstDateTime>,
    /// What happened.
    pub what: String,
    /// Why, or what it means. Empty when there is nothing more to say.
    pub why: String,
    /// How it looks.
    pub tone: Tone,
    /// How many times in a row.
    pub times: u32,
}

fn text<'a>(data: &'a Value, key: &str) -> &'a str {
    data.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The amount under `key`, exactly as the engine wrote it.
fn amount(data: &Value, key: &str) -> Option<Decimal> {
    match data.get(key)? {
        Value::Number(n) => {
            let written = n.to_string();
            written
                .parse()
                .ok()
                .or_else(|| Decimal::from_scientific(&written).ok())
        }
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// The orders one look at the market placed because the AI model chose
/// them, by order id, with the model's choice.
fn chosen(events: &[AgentEvent]) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    for event in events.iter().filter(|e| e.kind == "cycle_finished") {
        let Some(actions) = event.data.get("actions").and_then(Value::as_object) else {
            continue;
        };
        for action in actions.values() {
            let id = text(&action["order"]["data"], "orderid");
            if !id.is_empty() {
                found.insert(id.to_owned(), text(action, "signal").to_owned());
            }
        }
    }
    found
}

/// The deeds in a run's record, newest first. The same thing done again and
/// again, such as leaving a share alone every minute, is one deed with a
/// count.
#[must_use]
pub fn deeds(events: &[AgentEvent]) -> Vec<Deed> {
    let chosen = chosen(events);
    let mut told: Vec<Deed> = Vec::new();
    let mut lacked = None;
    for event in events {
        match event.kind.as_str() {
            "data_unavailable" => lacked = Some(w::FAULT_PRICE),
            "model_unavailable" => lacked = Some(why_silent(&event.data).unwrap_or(w::FAULT_MODEL)),
            _ => {}
        }
        for (what, mut why, tone) in event_deeds(event, &chosen) {
            // The engine names no cause; what it lacked just before is it.
            if let Some(lacked) = lacked.filter(|_| what == w::DID_FAIL) {
                lacked.clone_into(&mut why);
            }
            let at = engine_time(&event.created_at);
            match told.last_mut() {
                Some(last) if last.what == what && last.why == why => {
                    last.times += 1;
                    last.at = at;
                    last.seq = event.seq;
                }
                _ => told.push(Deed {
                    seq: event.seq,
                    at,
                    what,
                    why,
                    tone,
                    times: 1,
                }),
            }
        }
    }
    told.reverse();
    told
}

/// Why the AI gave no answer, where the engine knows.
fn why_silent(data: &Value) -> Option<&'static str> {
    Some(text(data, "reason"))
        .filter(|code| !code.is_empty())
        .map(reason)
}

type Told = (String, String, Tone);

fn event_deeds(event: &AgentEvent, chosen: &BTreeMap<String, String>) -> Vec<Told> {
    let data = &event.data;
    let one = |what: &str, why: &str, tone: Tone| vec![(what.to_owned(), why.to_owned(), tone)];
    match event.kind.as_str() {
        "run_started" => one(w::DID_START, "", Tone::Plain),
        "dispatch_result" => vec![order_deed(data, chosen)],
        "cycle_finished" => looks(data),
        "session_ending" => {
            let why = match text(data, "reason") {
                "Stop requested" => w::ENDING_ASKED,
                "Market session boundary" => w::ENDING_DAY,
                _ => "",
            };
            one(w::DID_END, why, Tone::Plain)
        }
        "session_flat" => {
            let why = amount(data, "daily_pnl").map_or_else(String::new, w::day_result);
            vec![(w::DID_FLAT.to_owned(), why, Tone::Plain)]
        }
        "data_unavailable" => {
            let symbol = text(data, "symbol");
            if text(data, "lacks") == "options" {
                let what = w::no_options(symbol);
                return vec![(what, w::NO_OPTIONS_WHY.to_owned(), Tone::Warn)];
            }
            if text(data, "lacks") == "candles" {
                let what = w::no_candles(symbol);
                return vec![(what, w::NO_CANDLES_WHY.to_owned(), Tone::Warn)];
            }
            let what = if symbol.is_empty() {
                w::NO_PRICES.to_owned()
            } else {
                w::no_price(symbol)
            };
            vec![(what, w::NO_PRICE_WHY.to_owned(), Tone::Warn)]
        }
        "closed_elsewhere" => {
            let quantity = data.get("quantity").and_then(Value::as_u64).unwrap_or(0);
            vec![(
                w::closed_elsewhere(quantity, text(data, "symbol")),
                w::CLOSED_ELSEWHERE_WHY.to_owned(),
                Tone::Plain,
            )]
        }
        "model_unavailable" => {
            let why = why_silent(data).unwrap_or(w::NO_MODEL_WHY);
            one(w::NO_MODEL, why, Tone::Warn)
        }
        "model_limit_exhausted" => one(w::NO_CALLS, w::NO_CALLS_WHY, Tone::Warn),
        "safety_brake" => one(w::BRAKE, w::BRAKE_WHY, Tone::Bad),
        "status_changed" => match Stage::of(text(data, "status")) {
            Stage::Failed => one(w::DID_FAIL, w::DID_FAIL_WHY, Tone::Bad),
            Stage::Unsure => one(w::UNSURE, w::UNSURE_WHY, Tone::Bad),
            _ => Vec::new(),
        },
        // The rest are the engine's own bookkeeping: an order about to go,
        // an AI call counted, a look begun, its lessons written down.
        _ => Vec::new(),
    }
}

/// An order it sent and how that ended.
fn order_deed(data: &Value, chosen: &BTreeMap<String, String>) -> Told {
    let (order, response) = (&data["order"], &data["response"]);
    let symbol = text(order, "symbol");
    let buy = text(order, "action") == "BUY";
    let quantity = order.get("quantity").and_then(Value::as_u64).unwrap_or(0);
    let unknown = text(response, "order_outcome") == "unknown"
        || text(response, "code") == "practice_reconciliation_required";
    match text(response, "status") {
        "COMPLETE" => {}
        "error" if !unknown => {
            return (
                w::not_placed(buy, quantity, symbol),
                text(response, "message").to_owned(),
                Tone::Warn,
            );
        }
        _ => {
            return (
                w::unclear(buy, quantity, symbol),
                w::UNSURE_WHY.to_owned(),
                Tone::Bad,
            );
        }
    }
    let price = amount(response, "fill_price").map(|p| en_in::rupees(p, 2));
    let reason = text(data, "reason");
    let why = match text(data, "by") {
        "model" => match direction(text(data, "view")) {
            Some(rises) => w::model_expected(rises, text(data, "index"), reason),
            None => w::model_said(buy, reason),
        },
        "rule" => by_rule(reason).to_owned(),
        _ if chosen.contains_key(text(response, "orderid")) => w::model_chose(buy).to_owned(),
        _ => w::BY_RULE.to_owned(),
    };
    (
        w::filled(buy, quantity, symbol, price.as_deref()),
        why,
        Tone::Good,
    )
}

/// Whether the model expected an index to rise; `None` where it chose a side
/// of a share.
fn direction(signal: &str) -> Option<bool> {
    match signal {
        "RISE" => Some(true),
        "FALL" => Some(false),
        _ => None,
    }
}

/// The rule that closed a position, in words.
fn by_rule(code: &str) -> &'static str {
    match code {
        "stop_loss" => w::RULE_STOP,
        "take_profit" => w::RULE_TARGET,
        "day_loss" => w::DAY_DONE_WHY,
        "session_end" => w::ENDING_DAY,
        "stop_requested" => w::ENDING_ASKED,
        "kill_switch" => w::RULE_KILL,
        "fault" => w::RULE_FAULT,
        _ => w::BY_RULE,
    }
}

/// What one look at the market came to, but for the orders that filled,
/// which have their own entries.
fn looks(data: &Value) -> Vec<Told> {
    if text(data, "reason") == "stop_loss_hit" {
        return vec![(
            w::DAY_DONE.to_owned(),
            w::DAY_DONE_WHY.to_owned(),
            Tone::Warn,
        )];
    }
    let Some(actions) = data.get("actions").and_then(Value::as_object) else {
        return Vec::new();
    };
    // The shares it left alone are one line, whatever their number.
    let mut held: Vec<&str> = Vec::new();
    let mut told = Vec::new();
    for (symbol, action) in actions {
        let signal = text(action, "signal");
        let order = &action["order"];
        match (signal, text(order, "status")) {
            ("HOLD", _) => held.push(symbol),
            ("BUY" | "SELL" | "RISE" | "FALL", "blocked") => {
                let reason = text(order, "reason");
                told.push((
                    match direction(signal) {
                        Some(rises) => w::skipped_index(rises, symbol),
                        None => w::skipped(signal == "BUY", symbol),
                    },
                    blocked(reason).map_or_else(|| reason.to_owned(), str::to_owned),
                    Tone::Plain,
                ));
            }
            _ => {}
        }
    }
    if !held.is_empty() {
        told.insert(
            0,
            (w::left_alone(&held), w::MODEL_HELD.to_owned(), Tone::Plain),
        );
    }
    told
}

/// Why its own rules held an entry back, in words.
fn blocked(reason: &str) -> Option<&'static str> {
    Some(match reason {
        "stop_requested" => w::BLOCKED_STOPPING,
        "market_closed" => w::BLOCKED_CLOSED,
        "admission_closed" => w::BLOCKED_LATE,
        "Daily stop-loss already hit" => w::DAY_DONE_WHY,
        "Already squared off for today" => w::BLOCKED_LATE,
        r if r.starts_with("Daily P&L ") => w::DAY_DONE_WHY,
        r if r.starts_with("Max trades (") => w::BLOCKED_ENTRIES,
        r if r.starts_with("Already in position for ") => w::BLOCKED_HOLDS,
        r if r.starts_with("LTP is zero") => w::NO_PRICE_WHY,
        _ => return None,
    })
}

/// The fault an agent's state gives, in words; `None` when it gives none,
/// or only a code.
#[must_use]
pub fn fault(error: &str) -> Option<String> {
    let said = error.trim();
    Some(match said {
        e if e.starts_with("Configured market data unavailable") => w::FAULT_PRICE.to_owned(),
        e if e.starts_with("Configured model unavailable") => w::FAULT_MODEL.to_owned(),
        // The name of an exception says nothing to a trader.
        e if e.starts_with("Practice worker stopped: ") => w::DID_FAIL_WHY.to_owned(),
        e if e.contains(' ') => e.to_owned(),
        _ => return None,
    })
}

/// What the engine said to a start or a stop, in words; its own sentence
/// when this desk has none for it.
#[must_use]
pub fn refusal(message: Option<&str>) -> String {
    match message.map(str::trim).unwrap_or_default() {
        "" => w::REFUSED.to_owned(),
        "A Practice agent worker is still owned; stop it first"
        | "A Practice run is active or requires reconciliation" => w::REFUSED_OWNED.to_owned(),
        "Practice positions and pending orders must be flat before starting" => {
            w::REFUSED_NOT_FLAT.to_owned()
        }
        "Practice agent dependencies or durable evidence are unavailable" => {
            w::REFUSED_NEEDS.to_owned()
        }
        "No Practice agent worker is running for this operator" => {
            w::REFUSED_NOT_RUNNING.to_owned()
        }
        "Enable ai.autonomous_agent.enabled in workspace settings first" => {
            w::SWITCHED_OFF_DETAIL.to_owned()
        }
        other => other.to_owned(),
    }
}

/// What the agent is started with: the body of
/// [`crate::engine::route::AGENT_START`]. The engine's own defaults stand
/// for what is not here.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AgentStart {
    /// `practice`, the only mode this starts in.
    pub mode: &'static str,
    /// What it trades, by code.
    pub trades: &'static str,
    /// The symbols it may trade.
    pub symbols: Vec<String>,
    /// Their exchange.
    pub exchange: &'static str,
    /// Bought and sold in a day.
    pub product: &'static str,
    /// The most units in one position.
    pub max_position_size: u64,
    /// Its stop-loss, in per cent.
    pub stop_loss_pct: f64,
    /// Its target, in per cent.
    pub take_profit_pct: f64,
    /// The day's loss it stops at, below zero.
    pub daily_stop_loss: f64,
    /// The most entries in one symbol in a day.
    pub max_trades_per_symbol: u64,
    /// The person's own plan.
    pub entry_rationale: String,
}

/// What the agent is started to trade.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Trades {
    /// Shares, bought and sold short.
    #[default]
    Shares,
    /// One lot of a bought call or put on an index.
    IndexOptions,
}

impl Trades {
    /// Both, in order.
    pub const ALL: [Self; 2] = [Self::Shares, Self::IndexOptions];

    /// The engine's code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Shares => "shares",
            Self::IndexOptions => "index_options",
        }
    }

    /// Its name.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Shares => w::TRADE_SHARES,
            Self::IndexOptions => w::TRADE_OPTIONS,
        }
    }
}

/// The indices it can trade options on.
pub const INDICES: [&str; 2] = ["NIFTY", "SENSEX"];

/// One box of the start form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartBox {
    /// The symbols.
    Symbols,
    /// The most units.
    Units,
    /// The stop-loss.
    Stop,
    /// The target.
    Target,
    /// The day's loss.
    DayLoss,
    /// The entries.
    Entries,
    /// The plan.
    Plan,
}

impl StartBox {
    /// The boxes, in order.
    pub const ALL: [Self; 7] = [
        Self::Symbols,
        Self::Units,
        Self::Entries,
        Self::Stop,
        Self::Target,
        Self::DayLoss,
        Self::Plan,
    ];

    /// What it posts.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Symbols => "symbols",
            Self::Units => "units",
            Self::Stop => "stop-loss",
            Self::Target => "target",
            Self::DayLoss => "day-loss",
            Self::Entries => "entries",
            Self::Plan => "plan",
        }
    }

    /// The label over it.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Symbols => w::BOX_SYMBOLS,
            Self::Units => w::BOX_UNITS,
            Self::Stop => w::BOX_STOP,
            Self::Target => w::BOX_TARGET,
            Self::DayLoss => w::BOX_DAY_LOSS,
            Self::Entries => w::BOX_ENTRIES,
            Self::Plan => w::BOX_PLAN,
        }
    }

    /// The line under it.
    #[must_use]
    pub const fn note(self) -> Option<&'static str> {
        match self {
            Self::Symbols => Some(w::NOTE_SYMBOLS),
            Self::Plan => Some(w::NOTE_PLAN),
            _ => None,
        }
    }
}

/// The start form's boxes, as typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartForm {
    trades: Trades,
    /// Which of [`INDICES`] are picked.
    picked: [bool; 2],
    symbols: String,
    units: String,
    stop: String,
    target: String,
    day_loss: String,
    entries: String,
    plan: String,
}

impl Default for StartForm {
    /// No symbol, and the engine's own careful limits: one share, 2% and
    /// 4%, ₹10,000 and five entries.
    fn default() -> Self {
        Self {
            trades: Trades::Shares,
            picked: [true; 2],
            symbols: String::new(),
            units: "1".to_owned(),
            stop: "2".to_owned(),
            target: "4".to_owned(),
            day_loss: "10,000".to_owned(),
            entries: "5".to_owned(),
            plan: String::new(),
        }
    }
}

/// The most symbols one run may trade.
const MOST_SYMBOLS: usize = 20;
/// The longest symbol the engine takes.
const LONGEST_SYMBOL: usize = 64;
/// The longest plan the engine keeps.
const LONGEST_PLAN: usize = 2000;
/// The most units in one position, and entries in one symbol, it takes.
const MOST_UNITS: u64 = 1_000_000;
const MOST_ENTRIES: u64 = 1000;

impl StartForm {
    /// What it is to trade.
    #[must_use]
    pub const fn trades(&self) -> Trades {
        self.trades
    }

    /// Trades `trades` instead. An option moves much faster than a share, so
    /// a stop-loss or target nobody typed changes with it.
    pub fn trade(&mut self, trades: Trades) {
        let usual = |trades| match trades {
            Trades::Shares => ("2", "4"),
            Trades::IndexOptions => ("20", "40"),
        };
        let (before, now) = (usual(self.trades), usual(trades));
        if self.stop == before.0 && self.target == before.1 {
            self.stop = now.0.to_owned();
            self.target = now.1.to_owned();
        }
        self.trades = trades;
    }

    /// Whether `index` is picked.
    #[must_use]
    pub fn is_picked(&self, index: &str) -> bool {
        let mut both = INDICES.iter().zip(self.picked);
        both.any(|(name, picked)| *name == index && picked)
    }

    /// Picks `index`, or leaves it out.
    pub fn pick(&mut self, index: &str) {
        if let Some(at) = INDICES.iter().position(|name| *name == index) {
            self.picked[at] = !self.picked[at];
        }
    }

    /// The boxes the form shows.
    #[must_use]
    pub const fn asks(&self, one: StartBox) -> bool {
        matches!(self.trades, Trades::Shares) || !matches!(one, StartBox::Symbols | StartBox::Units)
    }

    /// Options are chosen and no index is.
    #[must_use]
    pub fn needs_index(&self) -> bool {
        self.trades == Trades::IndexOptions && self.picked == [false; 2]
    }

    /// What stands in `one`.
    #[must_use]
    pub fn text(&self, one: StartBox) -> &str {
        match one {
            StartBox::Symbols => &self.symbols,
            StartBox::Units => &self.units,
            StartBox::Stop => &self.stop,
            StartBox::Target => &self.target,
            StartBox::DayLoss => &self.day_loss,
            StartBox::Entries => &self.entries,
            StartBox::Plan => &self.plan,
        }
    }

    /// `text` was typed in the box `id`.
    pub fn typed(&mut self, id: &str, text: String) {
        let Some(one) = StartBox::ALL.into_iter().find(|b| b.id() == id) else {
            return;
        };
        *match one {
            StartBox::Symbols => &mut self.symbols,
            StartBox::Units => &mut self.units,
            StartBox::Stop => &mut self.stop,
            StartBox::Target => &mut self.target,
            StartBox::DayLoss => &mut self.day_loss,
            StartBox::Entries => &mut self.entries,
            StartBox::Plan => &mut self.plan,
        } = text;
    }

    /// What is wrong in `one`.
    #[must_use]
    pub fn fault(&self, one: StartBox) -> Option<&'static str> {
        let text = self.text(one);
        match one {
            StartBox::Symbols => symbols(text).is_none().then_some(w::FAULT_SYMBOLS),
            StartBox::Units => whole(text, MOST_UNITS).is_none().then_some(w::FAULT_WHOLE),
            StartBox::Entries => whole(text, MOST_ENTRIES)
                .is_none()
                .then_some(w::FAULT_WHOLE),
            StartBox::Stop | StartBox::Target => above_zero(text)
                .is_none_or(|n| n > 100.0)
                .then_some(w::FAULT_PERCENT),
            StartBox::DayLoss => above_zero(text).is_none().then_some(w::FAULT_AMOUNT),
            StartBox::Plan => (text.trim().chars().count() > LONGEST_PLAN).then_some(w::FAULT_PLAN),
        }
    }

    /// What to start it with, once no box has a fault.
    #[must_use]
    pub fn start(&self) -> Option<AgentStart> {
        let wrong = |&one: &StartBox| self.asks(one) && self.fault(one).is_some();
        if self.needs_index() || StartBox::ALL.iter().any(wrong) {
            return None;
        }
        let (symbols, units) = match self.trades {
            Trades::Shares => (symbols(&self.symbols)?, whole(&self.units, MOST_UNITS)?),
            Trades::IndexOptions => {
                let picked = INDICES.iter().filter(|index| self.is_picked(index));
                (picked.map(|&index| index.to_owned()).collect(), 1)
            }
        };
        Some(AgentStart {
            mode: "practice",
            trades: self.trades.code(),
            symbols,
            exchange: "NSE",
            product: "MIS",
            max_position_size: units,
            stop_loss_pct: above_zero(&self.stop)?,
            take_profit_pct: above_zero(&self.target)?,
            daily_stop_loss: -above_zero(&self.day_loss)?,
            max_trades_per_symbol: whole(&self.entries, MOST_ENTRIES)?,
            entry_rationale: self.plan.trim().to_owned(),
        })
    }
}

/// The symbols typed, each once; none when there are too few, too many or
/// one the engine would not take.
fn symbols(text: &str) -> Option<Vec<String>> {
    let mut found: Vec<String> = Vec::new();
    for one in text.split([',', '\n']).map(str::trim) {
        if one.is_empty() {
            continue;
        }
        let one = one.to_ascii_uppercase();
        let fits = one.len() <= LONGEST_SYMBOL
            && one.starts_with(|c: char| c.is_ascii_alphanumeric())
            && one
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "&._+- ".contains(c));
        if !fits {
            return None;
        }
        if !found.contains(&one) {
            found.push(one);
        }
    }
    (1..=MOST_SYMBOLS).contains(&found.len()).then_some(found)
}

/// A number as people type it here: grouping commas, spaces, and a leading
/// rupee or trailing per cent sign are taken off.
fn bare(text: &str) -> String {
    text.trim()
        .trim_start_matches('₹')
        .trim_end_matches('%')
        .chars()
        .filter(|c| !matches!(c, ',' | ' '))
        .collect()
}

fn whole(text: &str, most: u64) -> Option<u64> {
    bare(text).parse().ok().filter(|n| (1..=most).contains(n))
}

fn above_zero(text: &str) -> Option<f64> {
    let text = bare(text);
    // No exponent, sign or "inf": figures and one point.
    if !text.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    text.parse()
        .ok()
        .filter(|n: &f64| *n > 0.0 && n.is_finite())
}
