//! Fakes for the engine's services: sessions by token, a clock set by hand,
//! a decision model, Live account reads, a market calendar and a tick feed,
//! each recording what it was asked.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::{Arc, Mutex};

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::ContractTerms;
use flinttrade_core::orders::nse_daily::Measures;
use flinttrade_core::practice::Expired;
use flinttrade_core::practice::PracticeConfig;
use flinttrade_core::practice::crypto::Perpetual;
use flinttrade_core::practice::crypto_options::CoinOption;
use flinttrade_core::safety::closed::Fill;
use flinttrade_core::safety::gate::{ActorType, Mode, RequestIdentity};
use flinttrade_core::safety::kill::Authorisation;
use flinttrade_core::session::Calendar;
use flinttrade_engine::contracts::ContractListings;
use flinttrade_engine::crypto::CryptoPrices;
use flinttrade_engine::day_limits::DayLimits;
use flinttrade_engine::http::{InProcess, Request, Response};
use flinttrade_engine::kept::{KeptOrder, WithEntry};
use flinttrade_engine::kill::{
    AuditEntry, EmergencyReport, EmergencyRunner, KillAudit, Principal, ResetAnswer,
};
use flinttrade_engine::live::{
    DecisionModel, LiveAccounts, LiveInputs, LivePosition, OpenOrder, OrderBody, Proposal, Unread,
    Verdict,
};
use flinttrade_engine::live_orders::{LiveOrders, LiveWrite, Settle};
use flinttrade_engine::margins::{BrokerMargins, Opening};
use flinttrade_engine::mode_switch::ScreenModeSwitch;
use flinttrade_engine::pin::{PinAnswer, PinCheck};
use flinttrade_engine::session::TokenVerifier;
use flinttrade_engine::settlement::{ClosingPrices, FinalLevel};
use flinttrade_engine::{Clock, ClockCheck, Engine, MakersHold, Market, Services, TickFeed};
use flinttrade_store::EmergencyJournal;
use flinttrade_store::emergency_journal::EmergencySource;
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use serde_json::{Map, Value, json};
use time::Date;
use time::macros::{date, time};

pub fn d(text: &str) -> Decimal {
    Decimal::from_str(text).expect("decimal")
}

/// Monday 21 December 2026, 10:30 IST.
pub fn open_market() -> IstDateTime {
    IstDateTime::new(date!(2026 - 12 - 21), time!(10:30))
}

/// Shared, changeable state behind the fakes.
#[derive(Default)]
pub struct World {
    pub now: Option<IstDateTime>,
    pub monotonic: Decimal,
    /// How many seconds the clock is ahead of the true time, when known.
    pub clock_ahead: Option<f64>,
    /// Today's profit or loss over every Live account, when known.
    pub together: Option<Decimal>,
    /// The broker new Live orders are on hold at, and why.
    pub held_at: Option<(&'static str, &'static str)>,
    pub decision: Option<Verdict>,
    pub proposals: Vec<Proposal>,
    pub positions: Vec<LivePosition>,
    pub live_reads: usize,
    pub open_order: Option<OpenOrder>,
    pub margin_per_unit: Decimal,
    pub inputs_unavailable: bool,
    /// The Live account's money is dollars.
    pub dollars: bool,
    /// The Live last price; ₹2,500 when not set.
    pub ltp: Option<Decimal>,
    pub feed_up: bool,
    pub subscribed: Vec<String>,
    /// The instrument each of those named.
    pub instruments: Vec<Option<String>>,
    /// The broker's keys in the day's file, by `EXCHANGE:SYMBOL`.
    pub keys: BTreeMap<String, String>,
    pub session_open: bool,
    pub switch_calls: Vec<String>,
    pub emergency_complete: Option<bool>,
    pub emergency_runs: usize,
    pub authorise: Option<Authorisation>,
    pub reset_asks: usize,
    /// The writes' owner shares this journal and ends its latch on a reset.
    pub owner_journal: Option<EmergencyJournal>,
    /// Someone presses the switch again just after the owner's reset.
    pub pressed_again: bool,
    pub audits: Vec<AuditEntry>,
    pub audit_down: bool,
    pub pin_tries: usize,
    /// Runs once while a PIN is checked.
    pub at_pin: Option<Box<dyn FnOnce() + Send>>,
    /// Runs once while the writes' owner is asked for a reset, before it
    /// ends anything.
    pub at_reset: Option<Box<dyn FnOnce() + Send>>,
    /// Runs once while the decision model is asked.
    pub while_asked: Option<Box<dyn FnOnce() + Send>>,
    /// The broker's contract file, by `EXCHANGE:SYMBOL`.
    pub terms: BTreeMap<String, ContractTerms>,
    /// The same contract's later expiries, by `EXCHANGE:SYMBOL`.
    pub later: BTreeMap<String, Vec<(Date, String)>>,
    /// The step prices move in, by `EXCHANGE:SYMBOL`.
    /// Whether the broker holds a stop and target with their entry.
    pub takes_whole: bool,
    pub price_steps: BTreeMap<String, Decimal>,
    /// The closing prices by broker key, and what was asked for.
    pub closes: BTreeMap<String, Decimal>,
    /// The exchange's own level; none unless set.
    pub final_level: Option<FinalLevel>,
    pub close_asks: Vec<(String, Date)>,
    /// Today's price ranges, by broker key.
    pub ranges: BTreeMap<String, (Decimal, Decimal)>,
    /// The measures NSE's shares are under.
    pub measures: BTreeMap<String, Measures>,
    /// The stocks in the F&O ban.
    pub banned: Vec<String>,
    /// The day's Live fills.
    pub fills: Vec<Fill>,
    /// The shares Upstox does not take intraday.
    pub no_intraday: Vec<String>,
    /// The broker's margin for each unit sold first; `None` when it cannot
    /// be read.
    pub unit_margin: Option<Decimal>,
    pub margin_asks: Vec<Opening>,
    /// The crypto exchange's contracts, by symbol.
    pub perpetuals: BTreeMap<String, Perpetual>,
    /// Its options, by symbol.
    pub coin_options: BTreeMap<String, CoinOption>,
    /// Every resting Live order; `None` when they cannot be read.
    pub open_orders: Option<Vec<OpenOrder>>,
    /// The Live writes that reached the sender.
    pub sent: Vec<Sent>,
    /// Runs once while a Live write is on its way.
    pub while_sending: Option<Box<dyn FnOnce() + Send>>,
    /// Runs once while a Live account is read.
    pub while_read: Option<Box<dyn FnOnce() + Send>>,
    /// What happened, in order: `read`, `sent`, `emergency`.
    pub order_of: Vec<&'static str>,
}

/// One Live write as the sender was given it.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub what: &'static str,
    pub selector: String,
    pub by: RequestIdentity,
    pub order: Option<OrderBody>,
    pub exit: Option<OrderBody>,
    pub kept: Option<KeptOrder>,
    /// How a stop that went with its entry follows the price.
    pub trail: Option<Decimal>,
    pub current: Option<OpenOrder>,
    pub order_id: String,
    pub last: Option<Decimal>,
    /// Whether the kill switch was on just before it left.
    pub stopped: bool,
}

#[derive(Clone)]
pub struct Shared(pub Arc<Mutex<World>>);

impl Shared {
    pub fn with<T>(&self, f: impl FnOnce(&mut World) -> T) -> T {
        f(&mut self.0.lock().expect("world"))
    }
}

/// Tokens are JSON claims written in the token itself, prefixed `t:`.
struct Tokens;

impl TokenVerifier for Tokens {
    fn verify(&self, token: &str) -> Option<Map<String, Value>> {
        let claims = token.strip_prefix("t:")?;
        serde_json::from_str::<Value>(claims)
            .ok()?
            .as_object()
            .cloned()
    }
}

impl Clock for Shared {
    fn now(&self) -> IstDateTime {
        self.with(|w| w.now.unwrap_or_else(open_market))
    }

    fn monotonic(&self) -> Decimal {
        self.with(|w| w.monotonic)
    }
}

impl ClockCheck for Shared {
    fn ahead(&self) -> Option<f64> {
        self.with(|w| w.clock_ahead)
    }
}

impl MakersHold for Shared {
    fn why(&self, broker: &str) -> Option<String> {
        let held = self.with(|w| w.held_at);
        held.filter(|(at, _)| *at == broker)
            .map(|(_, why)| why.to_owned())
    }
}

impl DecisionModel for Shared {
    fn admit(&self, proposal: &Proposal) -> Verdict {
        if let Some(meanwhile) = self.with(|w| w.while_asked.take()) {
            meanwhile();
        }
        self.with(|w| {
            w.proposals.push(proposal.clone());
            w.decision.clone().unwrap_or(Verdict {
                allow: true,
                reason: "ok".to_owned(),
                max_quantity: None,
                applied_quantity: proposal.quantity,
            })
        })
    }
}

impl LiveAccounts for Shared {
    fn together(&self) -> Option<Decimal> {
        self.with(|w| w.together)
    }

    fn safety_inputs(&self, _selector: &str, _order: &OrderBody) -> Result<LiveInputs, Unread> {
        if let Some(meanwhile) = self.with(|w| w.while_read.take()) {
            meanwhile();
        }
        self.with(|w| {
            w.live_reads += 1;
            w.order_of.push("read");
            if w.inputs_unavailable {
                return Err(Unread::Positions);
            }
            Ok(LiveInputs {
                rupees: !w.dollars,
                ltp: Some(w.ltp.unwrap_or_else(|| d("2500"))),
                positions: w.positions.clone(),
                waiting: 0,
                used_margin: Decimal::ZERO,
                total_balance: d("1000000"),
                net_delta: 0.0,
                net_vega: 0.0,
                daily_pnl: Some(Decimal::ZERO),
                starting_capital: Some(d("1000000")),
                carried: Vec::new(),
                fills: w.fills.clone(),
                calendar: Calendar::default(),
                expiry_calendar: None,
            })
        })
    }

    fn open_order(&self, _selector: &str, _order_id: &str) -> Option<OpenOrder> {
        self.with(|w| w.open_order.clone())
    }

    fn open_orders(&self, _selector: &str) -> Option<Vec<OpenOrder>> {
        self.with(|w| w.open_orders.clone())
    }

    fn required_margin(&self, _selector: &str, order: &OrderBody) -> Option<Decimal> {
        self.with(|w| Some(w.margin_per_unit * Decimal::from(order.quantity) * order.price))
    }

    fn positions(&self, _selector: &str) -> Option<Vec<LivePosition>> {
        self.with(|w| (!w.inputs_unavailable).then(|| w.positions.clone()))
    }
}

/// Answers every write as the broker would, and keeps it.
impl Shared {
    fn send(&self, write: &LiveWrite<'_>, what: &'static str, sent: Sent) -> Response {
        if let Some(meanwhile) = self.with(|w| w.while_sending.take()) {
            meanwhile();
        }
        let stopped = write.kill_switch().is_active();
        self.with(|w| {
            w.order_of.push("sent");
            w.sent.push(Sent {
                what,
                selector: write.selector.to_owned(),
                by: write.by.clone(),
                stopped,
                ..sent
            });
        });
        Response::new(
            StatusCode::OK,
            json!({"status": "success", "order_id": "B1"}),
        )
    }
}

fn nothing_sent() -> Sent {
    Sent {
        what: "",
        selector: String::new(),
        by: RequestIdentity {
            jti: String::new(),
            actor_type: ActorType::Human,
            actor_id: String::new(),
            mode: Mode::Live,
            intent_source: None,
            external_nonce_hash: None,
        },
        order: None,
        exit: None,
        kept: None,
        trail: None,
        current: None,
        order_id: String::new(),
        last: None,
        stopped: false,
    }
}

impl LiveOrders for Shared {
    fn place(&self, write: &LiveWrite<'_>, order: &OrderBody, last: Option<Decimal>) -> Response {
        let sent = Sent {
            order: Some(order.clone()),
            last,
            ..nothing_sent()
        };
        self.send(write, "place", sent)
    }

    fn modify(
        &self,
        write: &LiveWrite<'_>,
        current: &OpenOrder,
        to: &OrderBody,
        last: Option<Decimal>,
    ) -> Response {
        let sent = Sent {
            order: Some(to.clone()),
            current: Some(current.clone()),
            order_id: current.order_id.clone(),
            last,
            ..nothing_sent()
        };
        self.send(write, "modify", sent)
    }

    fn cancel(&self, write: &LiveWrite<'_>, order_id: &str) -> Response {
        let sent = Sent {
            order_id: order_id.to_owned(),
            ..nothing_sent()
        };
        self.send(write, "cancel", sent)
    }

    fn cancel_all(&self, write: &LiveWrite<'_>) -> Response {
        self.send(write, "cancel_all", nothing_sent())
    }

    fn exit_all(&self, write: &LiveWrite<'_>) -> Response {
        self.send(write, "exit_all", nothing_sent())
    }

    fn unclear(&self, write: &LiveWrite<'_>) -> Response {
        self.send(write, "unclear", nothing_sent())
    }

    fn settle(&self, write: &LiveWrite<'_>, said: &Settle) -> Response {
        let order_id = format!("{} {:?} {:?}", said.id, said.seen, said.found);
        let sent = Sent {
            order_id,
            ..nothing_sent()
        };
        self.send(write, "settle", sent)
    }

    fn bracket(
        &self,
        write: &LiveWrite<'_>,
        entry: &OrderBody,
        last: Option<Decimal>,
        exit: &OrderBody,
    ) -> Response {
        let sent = Sent {
            order: Some(entry.clone()),
            exit: Some(exit.clone()),
            last,
            ..nothing_sent()
        };
        self.send(write, "bracket", sent)
    }

    fn takes_whole(&self, _: &str) -> bool {
        self.with(|w| w.takes_whole)
    }

    fn whole_bracket(
        &self,
        write: &LiveWrite<'_>,
        entry: &OrderBody,
        last: Option<Decimal>,
        with: &WithEntry,
    ) -> Response {
        let sent = Sent {
            order: Some(entry.clone()),
            kept: Some(with.exit.clone()),
            trail: with.trail,
            last,
            ..nothing_sent()
        };
        self.send(write, "whole_bracket", sent)
    }

    fn brackets(&self, write: &LiveWrite<'_>) -> Response {
        self.send(write, "brackets", nothing_sent())
    }

    fn keep(&self, write: &LiveWrite<'_>, exit: &KeptOrder) -> Response {
        let sent = Sent {
            kept: Some(exit.clone()),
            ..nothing_sent()
        };
        self.send(write, "keep", sent)
    }

    fn kept(&self, write: &LiveWrite<'_>) -> Response {
        self.send(write, "kept", nothing_sent())
    }

    fn cancel_kept(&self, write: &LiveWrite<'_>, id: &str) -> Response {
        let sent = Sent {
            order_id: id.to_owned(),
            ..nothing_sent()
        };
        self.send(write, "cancel_kept", sent)
    }

    fn loss_exit(&self, write: &LiveWrite<'_>, on: Option<bool>) -> Response {
        let what = match on {
            None => "loss_exit",
            Some(true) => "loss_exit_on",
            Some(false) => "loss_exit_off",
        };
        self.send(write, what, nothing_sent())
    }
}

impl Market for Shared {
    fn session_open(&self, _exchange: &str, _symbol: &str, _at: IstDateTime) -> bool {
        self.with(|w| w.session_open)
    }

    fn trading_day(&self, _exchange: &str, on: Date) -> Option<bool> {
        Some(on.weekday().number_from_monday() < 6)
    }
}

impl ContractListings for Shared {
    fn terms(&self, exchange: &str, symbol: &str, _at: IstDateTime) -> Option<ContractTerms> {
        self.with(|w| w.terms.get(&format!("{exchange}:{symbol}")).copied())
    }

    fn key(&self, exchange: &str, symbol: &str, _at: IstDateTime) -> Option<String> {
        self.with(|w| w.keys.get(&format!("{exchange}:{symbol}")).cloned())
    }

    fn later(&self, exchange: &str, symbol: &str, _at: IstDateTime) -> Vec<(Date, String)> {
        let later = self.with(|w| w.later.get(&format!("{exchange}:{symbol}")).cloned());
        later.unwrap_or_default()
    }

    fn price_step(&self, exchange: &str, symbol: &str, _at: IstDateTime) -> Option<Decimal> {
        self.with(|w| w.price_steps.get(&format!("{exchange}:{symbol}")).copied())
    }

    fn underlying_key(&self, exchange: &str, underlying: &str) -> Option<String> {
        (exchange == "NFO").then(|| match underlying {
            "NIFTY" => "NSE_INDEX|Nifty 50".to_owned(),
            stock => format!("NSE_EQ|{stock}"),
        })
    }

    fn banned(&self, underlying: &str, _at: IstDateTime) -> bool {
        self.with(|w| w.banned.iter().any(|name| name == underlying))
    }

    fn no_intraday(&self, _exchange: &str, symbol: &str, _at: IstDateTime) -> bool {
        self.with(|w| w.no_intraday.iter().any(|name| name == symbol))
    }
}

impl DayLimits for Shared {
    fn range(&self, key: &str) -> Option<(Decimal, Decimal)> {
        self.with(|w| {
            w.order_of.push("range");
            w.ranges.get(key).copied()
        })
    }

    fn measures(&self, symbol: &str) -> Option<Measures> {
        self.with(|w| w.measures.get(symbol).cloned())
    }
}

impl ClosingPrices for Shared {
    fn final_level(&self, _expired: &Expired, _today: Date) -> FinalLevel {
        self.with(|w| w.final_level.unwrap_or(FinalLevel::Unavailable))
    }

    fn close_on(&self, key: &str, expiry: Date, _today: Date) -> Option<Decimal> {
        self.with(|w| {
            w.close_asks.push((key.to_owned(), expiry));
            w.closes.get(key).copied()
        })
    }
}

impl CryptoPrices for Shared {
    fn perpetual(&self, symbol: &str) -> Option<Perpetual> {
        self.with(|w| w.perpetuals.get(symbol).cloned())
    }

    fn option(&self, symbol: &str) -> Option<CoinOption> {
        self.with(|w| w.coin_options.get(symbol).cloned())
    }
}

impl BrokerMargins for Shared {
    fn required(&self, sale: &Opening) -> Option<Decimal> {
        self.with(|w| {
            w.margin_asks.push(sale.clone());
            w.unit_margin.map(|each| each * Decimal::from(sale.units))
        })
    }
}

/// The option the tests trade: 65 units a lot, 1,800 frozen.
pub const NIFTY_CALL: &str = "NIFTY29DEC2624500CE";

/// A limit buy of [`NIFTY_CALL`] at ₹118.
pub fn call_buy(quantity: i64) -> Value {
    json!({
        "symbol": NIFTY_CALL, "exchange": "NFO", "action": "BUY", "quantity": quantity,
        "product": "MIS", "order_type": "LIMIT", "price": "118", "broker": "upstox",
        "account_id": "A1"
    })
}

/// The account's PIN.
pub const PIN: &str = "4821";

impl PinCheck for Shared {
    fn check(&self, pin: &str, _peer: &str) -> PinAnswer {
        let meanwhile = self.with(|w| {
            w.pin_tries += 1;
            w.at_pin.take()
        });
        if let Some(meanwhile) = meanwhile {
            meanwhile();
        }
        if pin == PIN {
            PinAnswer::Right
        } else {
            PinAnswer::Wrong
        }
    }
}

impl TickFeed for Shared {
    fn subscribe(&self, exchange: &str, symbol: &str, instrument: Option<&str>) -> bool {
        self.with(|w| {
            w.instruments.push(instrument.map(ToOwned::to_owned));
            w.subscribed.push(format!("{exchange}:{symbol}"));
            // The crypto exchange's prices need no broker's feed.
            w.feed_up || exchange == "CRYPTO"
        })
    }
}

impl ScreenModeSwitch for Shared {
    fn to_practice(&self, _request: &Request) -> Response {
        self.with(|w| w.switch_calls.push("practice".to_owned()));
        Response::new(StatusCode::OK, json!({"status": "success"}))
    }

    fn to_live(&self, _request: &Request) -> Response {
        self.with(|w| w.switch_calls.push("live".to_owned()));
        Response::new(StatusCode::OK, json!({"status": "success"}))
    }
}

impl EmergencyRunner for Shared {
    fn bound(&self) -> bool {
        self.with(|w| w.emergency_complete.is_some())
    }

    fn run(&self, _principal: &Principal, _request: &Request) -> EmergencyReport {
        self.with(|w| {
            w.emergency_runs += 1;
            w.order_of.push("emergency");
            let complete = w.emergency_complete.unwrap_or(false);
            EmergencyReport {
                complete,
                actions: json!({"complete": complete}),
                recorded_by_owner: false,
            }
        })
    }

    fn authorise_reset(&self, _principal: &Principal, _request: &Request) -> ResetAnswer {
        if let Some(meanwhile) = self.with(|w| w.at_reset.take()) {
            meanwhile();
        }
        self.with(|w| {
            w.reset_asks += 1;
            if let Some(journal) = &w.owner_journal {
                for latch in journal.all_active().expect("journal") {
                    journal.deactivate(&latch).expect("ends");
                }
                if w.pressed_again {
                    journal
                        .activate(EmergencySource::L5, "*", "manual", "again")
                        .expect("pressed");
                }
            }
            w.authorise.unwrap_or(Authorisation::Unverifiable)
        })
        .into()
    }
}

impl KillAudit for Shared {
    fn record(&self, entry: &AuditEntry) -> bool {
        self.with(|w| {
            if w.audit_down {
                return false;
            }
            w.audits.push(entry.clone());
            true
        })
    }
}

/// An engine on the fakes, with a feed that is up and a ₹10,00,000 book.
pub fn engine() -> (Engine, Shared) {
    engine_on(None)
}

/// The same, with `decision` as its decision model when given.
pub fn engine_on(decision: Option<Box<dyn DecisionModel>>) -> (Engine, Shared) {
    build(decision, None, None, None, None, false)
}

/// The same, with the kill switch's durable latch in the workspace `root`.
pub fn engine_in(root: &std::path::Path) -> (Engine, Shared) {
    build(
        None,
        Some(EmergencyJournal::new(root)),
        None,
        None,
        None,
        false,
    )
}

/// The same, trading the saved Practice account at `path`.
pub fn engine_trading(path: &std::path::Path) -> (Engine, Shared) {
    build(None, None, Some(path.to_path_buf()), None, None, false)
}

/// The same, keeping its order limits at `path`.
pub fn engine_keeping(path: &std::path::Path) -> (Engine, Shared) {
    build(None, None, None, Some(path.to_path_buf()), None, false)
}

/// The same, keeping the user's strategies at `path`.
pub fn engine_saving(path: &std::path::Path) -> (Engine, Shared) {
    build(None, None, None, None, Some(path.to_path_buf()), false)
}

/// The same, with everything it saves: the durable latch in the workspace
/// `root`, the Practice account at `account` and the limits at `limits`.
pub fn engine_with(
    root: &std::path::Path,
    account: &std::path::Path,
    limits: &std::path::Path,
) -> (Engine, Shared) {
    build(
        None,
        Some(EmergencyJournal::new(root)),
        Some(account.to_path_buf()),
        Some(limits.to_path_buf()),
        None,
        false,
    )
}

/// The same, with Live open: its writes go to [`World::sent`].
pub fn engine_sending() -> (Engine, Shared) {
    build(None, None, None, None, None, true)
}

/// The Practice account the store's tests use, copied into `dir`.
pub fn saved_account(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("state.sqlite");
    let recorded = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../store/tests/fixtures/practice/state.sqlite");
    std::fs::copy(recorded, &path).expect("copy");
    path
}

fn build(
    decision: Option<Box<dyn DecisionModel>>,
    journal: Option<EmergencyJournal>,
    practice: Option<std::path::PathBuf>,
    limits: Option<std::path::PathBuf>,
    strategies: Option<std::path::PathBuf>,
    sending: bool,
) -> (Engine, Shared) {
    let shared = Shared(Arc::new(Mutex::new(World {
        feed_up: true,
        session_open: true,
        margin_per_unit: Decimal::ONE,
        open_orders: Some(Vec::new()),
        banned: Vec::new(),
        no_intraday: Vec::new(),
        fills: Vec::new(),
        later: BTreeMap::new(),
        terms: BTreeMap::from([(
            format!("NFO:{NIFTY_CALL}"),
            ContractTerms {
                lot_size: 65,
                freeze: Some(1_800),
            },
        )]),
        ..World::default()
    })));
    let mut services = Services::new(Box::new(shared.clone()));
    services.verifier = Box::new(Tokens);
    services.clock_check = Box::new(shared.clone());
    services.makers_hold = Box::new(shared.clone());
    services.decision = decision.unwrap_or_else(|| Box::new(shared.clone()));
    services.live = Box::new(shared.clone());
    if sending {
        services.live_orders = Box::new(shared.clone());
    }
    services.market = Box::new(shared.clone());
    services.feed = Box::new(shared.clone());
    services.contracts = Box::new(shared.clone());
    services.day_limits = Box::new(shared.clone());
    services.margins = Box::new(shared.clone());
    services.crypto = Box::new(shared.clone());
    services.closes = Box::new(shared.clone());
    services.mode_switch = Box::new(shared.clone());
    services.emergency = Box::new(shared.clone());
    services.audit = Box::new(shared.clone());
    services.journal = journal;
    services.practice = practice;
    services.limits = limits;
    services.strategies = strategies;
    services.pin = Box::new(shared.clone());
    let engine = Engine::new(services, PracticeConfig::default()).expect("engine");
    (engine, shared)
}

/// A token whose claims are `claims`.
pub fn token(claims: &Value) -> String {
    format!("t:{claims}")
}

pub fn practice_token() -> String {
    token(&json!({"mode": "practice", "sub": "owner", "jti": "j1", "type": "session"}))
}

pub fn live_token() -> String {
    token(&json!({
        "mode": "live", "live_mode_unlocked": true, "sub": "owner", "jti": "j2", "type": "session"
    }))
}

pub fn locked_live_token() -> String {
    token(&json!({"mode": "live", "sub": "owner", "jti": "j3", "type": "session"}))
}

/// A request with a bearer token (when given), extra headers and a JSON
/// body.
pub fn request(
    method: Method,
    path: &str,
    bearer: Option<&str>,
    headers: &[(&'static str, &str)],
    body: &Value,
) -> Request {
    let mut map = HeaderMap::new();
    if let Some(bearer) = bearer {
        map.insert(
            "Authorization",
            HeaderValue::from_str(&format!("Bearer {bearer}")).expect("header"),
        );
    }
    for (name, value) in headers {
        map.insert(*name, HeaderValue::from_str(value).expect("header"));
    }
    Request::new(
        method,
        path,
        map,
        body.to_string().into_bytes(),
        "127.0.0.1",
    )
}

pub fn post(path: &str, bearer: Option<&str>, body: &Value) -> Request {
    request(Method::POST, path, bearer, &[], body)
}

pub fn in_process(mut request: Request) -> Request {
    request.in_process = Some(InProcess::PracticeAgent);
    request
}

/// The same request from an independent run of the engine's own.
pub fn independent_run(mut request: Request) -> Request {
    request.in_process = Some(InProcess::ExecutionBinding);
    request
}

/// A plain NSE cash limit buy at ₹2,500.
pub fn limit_buy(quantity: i64) -> Value {
    json!({
        "symbol": "RELIANCE", "exchange": "NSE", "action": "BUY", "quantity": quantity,
        "product": "MIS", "order_type": "LIMIT", "price": "2500", "broker": "upstox",
        "account_id": "A1"
    })
}

/// A plain NSE cash market order.
pub fn market(action: &str, quantity: i64) -> Value {
    json!({
        "symbol": "RELIANCE", "exchange": "NSE", "action": action, "quantity": quantity,
        "product": "MIS", "order_type": "MARKET", "price": "1", "price_basis": "ltp"
    })
}

pub fn position(symbol: &str, quantity: &str) -> LivePosition {
    LivePosition {
        symbol: symbol.to_owned(),
        exchange: "NSE".to_owned(),
        product: "MIS".to_owned(),
        quantity: quantity.to_owned(),
    }
}

pub fn resting(quantity: i64, price: &str) -> OpenOrder {
    OpenOrder {
        order_id: "77".to_owned(),
        symbol: "RELIANCE".to_owned(),
        exchange: "NSE".to_owned(),
        side: Side::Buy,
        product: Product::Mis,
        order_type: OrderType::Limit,
        quantity,
        price: d(price),
        trigger_price: Decimal::ZERO,
    }
}

/// How many orders the Practice book holds.
pub fn book_orders(engine: &Engine) -> usize {
    engine.with_state(|state| state.practice.book.orders.len())
}

pub const PLACE: &str = "/api/v1/orders/place";
pub const MODIFY: &str = "/api/v1/orders/modify";
pub const CANCEL: &str = "/api/v1/orders/cancel";
pub const CANCEL_ALL: &str = "/api/v1/orders/cancel-all";
pub const ROUTED_PLACE: &str = "/api/v1/orders/upstox/place";
pub const BRACKET: &str = "/api/v1/orders/bracket";
pub const EXIT_ALL: &str = "/api/v1/positions/exit-all";
pub const KILL: &str = "/api/v1/safety/kill-switch";
pub const SMART: &str = "/api/v1/orders/smart-route";

pub fn bracket_body(extra: &serde_json::Value) -> serde_json::Value {
    let mut body = json!({
        "entry": {
            "symbol": "RELIANCE", "exchange": "NSE", "action": "BUY", "quantity": 1,
            "price": "2500", "product": "MIS"
        },
        "broker": "upstox", "account_id": "A1"
    });
    for (key, value) in extra.as_object().expect("object") {
        body[key] = value.clone();
    }
    body
}

pub fn latch(engine: &flinttrade_engine::Engine) {
    engine.with_state(|state| {
        state.kill.switch.activate("test");
    });
}
