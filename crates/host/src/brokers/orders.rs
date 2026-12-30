//! Live orders from the accounts signed in here: [`LiveWriter`] is
//! the engine's [`LiveOrders`] over the broker crate's router and adapter.
//!
//! The app does not use it: while [`LIVE_ORDERS_OPEN`] is false the engine
//! keeps its own sender, which answers `live_path_locked` and sends nothing.
//!
//! The engine has checked the order by the time it gets here. Each write is
//! then signed by the gate and goes through [`WriteRouter`], which checks it
//! again at the broker's door: the kill switch and the account's daily-loss
//! latch, who sends it, the signature, the price band, the order rules, the
//! exit cap and the rates. One router serves every account and takes one
//! write at a time; the switch is read once the write has the router.
//!
//! [`LiveWriter::close_for_loss`] is the daily loss limit's close of one
//! account. It has the router from its first read to its last, so no other
//! order goes out in between. What it began is kept in the emergency
//! journal: a close that did not finish is there after a restart too.
//!
//! [`LiveWriter::close_for_stop`] is the kill switch's second button on one
//! account, by the same way.
//!
//! An answer never holds the broker's own words, which may name the account.

use std::cell::Cell;
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use flinttrade_brokers::delta::{DeltaAccount, DeltaAdapter};
use flinttrade_brokers::dhan::{DhanAccount, DhanAdapter};
use flinttrade_brokers::emergency::{
    EmergencyDispatcher, EmergencyEnv, EmergencyTarget, MtmCheck, Readiness, activate_kill_switch,
    trip_mtm_breaker,
};
use flinttrade_brokers::groww::{GrowwAccount, GrowwAdapter};
use flinttrade_brokers::indmoney::{IndMoneyAccount, IndMoneyAdapter};
use flinttrade_brokers::kept::{CANCEL_VARIETY, Kept, VARIETY, WHOLE_VARIETY, keeps};
use flinttrade_brokers::kotakneo::{KotakNeoAccount, KotakNeoAdapter};
use flinttrade_brokers::live::{LiveBand, LiveRefusal};
use flinttrade_brokers::router::{
    AccountAcls, KEPT_OPERATION, RouterRefusal, WriteCall, WriteLatches, WriteRouter,
};
use flinttrade_brokers::tradesmart::{TradeSmartAccount, TradeSmartAdapter};
use flinttrade_brokers::upstox::{SdkTransport, UpstoxAdapter, UpstoxSession};
use flinttrade_brokers::zerodha::{ZerodhaAccount, ZerodhaAdapter};
use flinttrade_brokers::{AccessToken, Broker as Adapter, WriteError};
use flinttrade_core::Decimal;
use flinttrade_core::accounts::book::OrderRow;
use flinttrade_core::ai_orders::{AiSource, is_bound};
use flinttrade_core::brokers::dhan::{DhanRejection, dhan_rejection};
use flinttrade_core::brokers::{Broker, BrokerErrorKind, OrderStatus};
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::rules::{RuleResult, blocking, contract_expiry};
use flinttrade_core::safety::algo_tag::{AlgoTagConfig, AlgoTagGuard};
use flinttrade_core::safety::emergency::{
    DispatchResult, EMERGENCY_POLICY_VERBS, L5_EMERGENCY_POLICY, MTM_EMERGENCY_POLICY,
};
use flinttrade_core::safety::gate::{
    ActorType, Boundary, GATE_ID_BYTES, GateOptions, GateOrder, GateSecret, MIN_SECRET_LEN,
    Minting, Mode, Payload, RequestIdentity, SafetyContext, Value as Field, gate_order,
};
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_core::safety::lifecycle::{
    DispatchAttempt, DispatchState, LifecycleError, LifecycleLedger, ObservedOrder, SETTLE_AFTER,
};
use flinttrade_core::safety::mtm::MtmLatches;
use flinttrade_core::safety::rate::OrderRateLimiter;
use flinttrade_engine::kept::{KeptOrder, WithEntry};
use flinttrade_engine::live::{LiveAccounts as _, OpenOrder, OrderBody};
use flinttrade_engine::live_orders::{LiveOrders, LiveWrite, Settle};
use flinttrade_engine::practice::rate_refusal;
use flinttrade_engine::{Response, words};
use flinttrade_store::LiveAttemptsDb;
use flinttrade_store::emergency_journal::{
    EmergencyJournal, EmergencyJournalError, EmergencySource, IntentState, NewIntent, reason_hash,
};
use http::StatusCode;
use serde_json::{Value, json};
use time::Date;
use time::format_description::well_known::Rfc3339;
use upstox_client::apis::configuration::Configuration;

use super::catalogue;
use super::live::{Desk, LiveReads};
use super::names::{
    DhanKeys, GrowwKeys, IndMoneyKeys, KiteKeys, KotakNeoKeys, TradeSmartKeys, UpstoxKeys,
};

/// Whether the app sends Live orders. Opening it is the owner's decision,
/// once what `docs/ORDER_SAFETY_RUST.md` lists for it is done.
pub const LIVE_ORDERS_OPEN: bool = false;

/// How long one call to the broker may take, so that the few a write makes
/// stay within what the kill switch waits for.
pub const WRITE_LIMIT: Duration = Duration::from_secs(7);

/// How long the price an order was checked at is good for.
const PRICE_FRESH: Duration = Duration::from_secs(2);

/// How often a write looks whether the one before it is done.
const ROUTER_PAUSE: Duration = Duration::from_millis(10);

/// How long a cancel waits when the exchange's orders a second are used up.
const RATE_PAUSE: Duration = Duration::from_millis(250);

/// Where Live orders go out.
#[derive(Debug, Clone)]
pub struct Doors {
    /// Upstox's address and HTTP client.
    pub upstox: Configuration,
    /// Zerodha's.
    pub zerodha: ZerodhaAccount,
    /// TradeSmart's.
    pub tradesmart: TradeSmartAccount,
    /// Delta Exchange's.
    pub delta: DeltaAccount,
    /// Dhan's.
    pub dhan: DhanAccount,
    /// Groww's.
    pub groww: GrowwAccount,
    /// INDmoney's.
    pub indmoney: IndMoneyAccount,
    /// Kotak Neo's.
    pub kotakneo: KotakNeoAccount,
}

/// The verb a whole close of an account is kept in the journal under.
const CLOSE_VERB: &str = "exit_all_positions";
/// Who the daily loss limit's own orders are signed by.
const LOSS_LIMIT: &str = "daily-loss-limit";

/// Runs `$run` with the account's own broker as `$adapter`; `$gone` when
/// orders cannot be sent there. Each broker is a type of its own.
macro_rules! at_the_broker {
    ($writer:expr, $desk:expr, $now:expr, $gone:expr, |$adapter:ident| $run:expr) => {{
        let (session, at) = (&$desk.session, $now);
        let names = $writer.reads.names();
        match $desk.at {
            Broker::Upstox => {
                let token = AccessToken::new(session.token.expose_secret().to_owned());
                let $adapter = UpstoxAdapter::new(
                    $writer.upstox.clone(),
                    UpstoxKeys { names, at },
                    UpstoxSession::new(token, session.read_only),
                );
                $run
            }
            Broker::Zerodha => match $writer.zerodha.wire(&session.token) {
                Ok(wire) => {
                    let keys = KiteKeys { names, at };
                    let $adapter = ZerodhaAdapter::new(wire, keys, session.read_only);
                    $run
                }
                Err(_) => $gone,
            },
            Broker::TradeSmart => match $writer.tradesmart.wire(session) {
                Ok(wire) => {
                    let keys = TradeSmartKeys { names, at };
                    let $adapter = TradeSmartAdapter::new(wire, keys, session.read_only);
                    $run
                }
                Err(_) => $gone,
            },
            Broker::Delta => match $writer.delta.wire(session) {
                Ok(wire) => {
                    let $adapter = DeltaAdapter::new(wire, session.read_only);
                    $run
                }
                Err(_) => $gone,
            },
            Broker::Dhan => {
                let keys = DhanKeys { names, at };
                let $adapter =
                    DhanAdapter::new($writer.dhan.wire(session), keys, session.read_only);
                $run
            }
            Broker::Groww => {
                let wire = $writer.groww.wire(session);
                let keys = GrowwKeys { names, at };
                let $adapter = GrowwAdapter::new(wire, keys, at.date(), session.read_only);
                $run
            }
            Broker::IndMoney => {
                let wire = $writer.indmoney.wire(session);
                let keys = IndMoneyKeys { names, at };
                let $adapter = IndMoneyAdapter::new(wire, keys, session.read_only);
                $run
            }
            Broker::KotakNeo => match $writer.kotakneo.wire(session) {
                Ok(wire) => {
                    let keys = KotakNeoKeys { names, at };
                    let $adapter = KotakNeoAdapter::new(wire, keys, session.read_only);
                    $run
                }
                Err(_) => $gone,
            },
        }
    }};
}

/// One write, before it is signed.
enum Order {
    Place(Payload),
    Modify(Payload),
    Cancel(Payload),
    /// An exit to be kept at the broker.
    Keep {
        payload: Payload,
        exit: KeptOrder,
        /// The units that may be kept, read as it is sent.
        room: Cell<i64>,
    },
}

impl Order {
    const fn payload(&self) -> &Payload {
        match self {
            Self::Place(payload)
            | Self::Modify(payload)
            | Self::Cancel(payload)
            | Self::Keep { payload, .. } => payload,
        }
    }

    /// The units an exit may be kept for.
    const fn room(&self) -> i64 {
        match self {
            Self::Keep { room, .. } => room.get(),
            _ => 0,
        }
    }

    const fn action(&self) -> &'static str {
        match self {
            Self::Place(_) | Self::Keep { .. } => "place",
            Self::Modify(_) => "modify",
            Self::Cancel(_) => "cancel",
        }
    }
}

/// The contract whose last price a write needs, and the price it has.
struct Priced<'a> {
    exchange: &'a str,
    symbol: &'a str,
    last: Option<Decimal>,
    /// It sells delivery shares that are owned.
    sells_shares: bool,
}

/// Why a write was not made, or how it failed.
enum Failed {
    /// The account is not signed in here.
    NotConnected,
    /// The emergency journal could not be read.
    JournalUnavailable,
    /// The daily loss exit is sending its own orders on the account.
    Closing,
    /// A whole account is being closed, or was since the order was checked.
    Busy,
    /// The gate did not sign it, by its code.
    Unsigned(&'static str),
    /// The router or the broker.
    Router(RouterRefusal),
}

/// Sends Live orders to the broker each account is at.
pub struct LiveWriter {
    reads: Arc<LiveReads>,
    upstox: SdkTransport,
    zerodha: ZerodhaAccount,
    tradesmart: TradeSmartAccount,
    delta: DeltaAccount,
    dhan: DhanAccount,
    groww: GrowwAccount,
    indmoney: IndMoneyAccount,
    kotakneo: KotakNeoAccount,
    journal: EmergencyJournal,
    secret: GateSecret,
    incarnation: String,
    started: Instant,
    router: Mutex<WriteRouter>,
    /// How many times closing a whole account has ended. A write that waited
    /// for one was checked against the account as it was before.
    closes: AtomicU64,
    /// Taken only with the router.
    dispatcher: Mutex<EmergencyDispatcher>,
}

impl fmt::Debug for LiveWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveWriter").finish_non_exhaustive()
    }
}

fn random<const N: usize>() -> std::io::Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
    Ok(bytes)
}

fn place_payload(order: &OrderBody) -> GateOrder {
    let mut signed = GateOrder::new(order.symbol.clone(), order.side.code());
    order.exchange.clone_into(&mut signed.exchange);
    order.product.code().clone_into(&mut signed.product);
    order.order_type.code().clone_into(&mut signed.pricetype);
    signed.quantity = order.quantity.to_string();
    signed.price = order.price.normalize().to_string();
    signed.trigger_price = order.trigger_price.normalize().to_string();
    signed.validity.clone_from(&order.validity);
    signed.exit_only = order.exit_only;
    if !order.strategy.is_empty() {
        signed.strategy.clone_from(&order.strategy);
    }
    signed
}

/// An exit the broker keeps, with a stop, a target or both.
fn kept_payload(exit: &KeptOrder) -> Payload {
    let text = |price: Decimal| price.normalize().to_string();
    let mut signed = GateOrder::new(exit.symbol.clone(), exit.side.code());
    exit.exchange.clone_into(&mut signed.exchange);
    exit.product.code().clone_into(&mut signed.product);
    signed.quantity = exit.quantity.to_string();
    VARIETY.clone_into(&mut signed.variety);
    signed.exit_only = true;
    let target = exit.target.map(text).unwrap_or_default();
    if let Some(stop) = exit.stop {
        OrderType::StopLimit
            .code()
            .clone_into(&mut signed.pricetype);
        signed.price = text(stop.limit);
        signed.trigger_price = text(stop.trigger);
        if !target.is_empty() {
            signed.target_price = target;
        }
    } else {
        OrderType::Limit.code().clone_into(&mut signed.pricetype);
        signed.price = target;
    }
    signed.payload()
}

/// What the person must know of a sale of shares on a later day: the
/// depository's approval ends with the day it is given on.
fn approval(exit: &KeptOrder) -> Option<&'static str> {
    let shares = matches!(exit.product, Product::Cnc | Product::Mtf);
    (shares && exit.side == Side::Sell).then_some(
        "When its price comes, the broker can sell these shares only with that day's approval at the depository, unless you signed a DDPI or a power of attorney.",
    )
}

/// The whole order as it is to be: a broker may take a price or trigger left
/// out as 0.
fn modify_payload(order_id: &str, to: &OrderBody) -> Payload {
    let mut fields = vec![
        ("_op", "modify".to_owned()),
        ("order_id", order_id.to_owned()),
        ("symbol", to.symbol.clone()),
        ("exchange", to.exchange.clone()),
        ("action", to.side.code().to_owned()),
        ("product", to.product.code().to_owned()),
        ("pricetype", to.order_type.code().to_owned()),
        ("quantity", to.quantity.to_string()),
        ("price", to.price.normalize().to_string()),
        ("trigger_price", to.trigger_price.normalize().to_string()),
    ];
    fields.extend(to.validity.clone().map(|validity| ("validity", validity)));
    payload(fields)
}

fn cancel_payload(order_id: &str) -> Payload {
    payload(vec![
        ("_op", "cancel".to_owned()),
        ("order_id", order_id.to_owned()),
    ])
}

fn payload(fields: Vec<(&str, String)>) -> Payload {
    Payload::new(
        fields
            .into_iter()
            .map(|(name, value)| (name.to_owned(), Field::Text(value)))
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// Answers
// ---------------------------------------------------------------------------

fn cancel_requested(order_id: &str) -> Response {
    Response::new(
        StatusCode::OK,
        json!({
            "status": "success",
            "order_id": order_id,
            "order_outcome": "cancel_requested",
            "reason": "awaiting_confirmation",
            "message": "Cancellation requested",
            "cancel_confirmed": false,
        }),
    )
}

/// Nothing was sent.
fn not_sent(status: StatusCode, code: &str, message: &str) -> Response {
    let mut answer = Response::coded(status, code, message);
    answer.body["dispatch_outcome"] = json!("refused_before_dispatch");
    answer.body["retry_safe"] = json!(false);
    answer
}

fn rule_answer(results: &[RuleResult], broker: &str) -> Response {
    let rows = |results: Vec<&RuleResult>| -> Vec<Value> {
        results
            .into_iter()
            .map(|result| words::rule_json(result, broker))
            .collect()
    };
    let headline = words::headline(&rows(blocking(results).into_iter().collect()));
    let mut answer = not_sent(StatusCode::BAD_REQUEST, "order_rule_blocked", &headline);
    answer.body["rule_results"] = Value::Array(rows(results.iter().collect()));
    answer
}

fn rejected_words(kind: BrokerErrorKind, broker: &str) -> String {
    match kind {
        BrokerErrorKind::RateLimited => {
            format!("{broker} is taking no more orders for a moment. Try again shortly.")
        }
        BrokerErrorKind::SessionExpired
        | BrokerErrorKind::AuthFailed
        | BrokerErrorKind::CredentialsInvalid => {
            format!("{broker} ended this account's sign-in. Sign in again in Brokers.")
        }
        BrokerErrorKind::InsufficientFunds => {
            format!("{broker} refused it: not enough funds or margin.")
        }
        BrokerErrorKind::InvalidQuantity => format!("{broker} refused the quantity."),
        BrokerErrorKind::InvalidPrice => format!("{broker} refused the price."),
        BrokerErrorKind::InvalidSymbol => format!("{broker} does not know this contract."),
        BrokerErrorKind::MarketClosed => format!("{broker} refused it: the market is closed."),
        _ => format!("{broker} refused it."),
    }
}

/// Zerodha's answer to a sale the depository has no approval for.
const UNAPPROVED: u16 = 428;

/// A refusal the broker's own pages explain, in FlintTrade's words. The
/// broker's words are not shown, as they can name the account. Where each is
/// from: `docs/BROKER_AND_EXCHANGE_RULES.md`.
fn explained(broker: &str, code: &str, message: &str) -> Option<String> {
    match (broker, code) {
        ("Kotak Neo", "100008") => Some(address_words(broker)),
        ("Kotak Neo", "1037") => Some(
            "Kotak Neo refused it: your internet address changed since you signed in. Sign in again in Brokers."
                .to_owned(),
        ),
        ("Dhan", _) => match dhan_rejection(code, message) {
            Some(DhanRejection::StaticIp) => Some(address_words(broker)),
            Some(DhanRejection::StaticIpOrSegment) => Some(
                "Dhan refused it: this computer's internet address is not registered with Dhan, or this market is not switched on in your Dhan account."
                    .to_owned(),
            ),
            None => message
                .to_lowercase()
                .contains("oi is below")
                .then(|| {
                    "Dhan refused it: the strike is outside the range Dhan allows, or the contract's open interest is below 10 lots."
                        .to_owned()
                }),
        },
        _ => None,
    }
}

/// Adds Dhan's limit on far expiries to a refusal it gave no known reason for.
fn with_far_expiry(mut refused: Response, broker: &str, symbol: &str, today: Date) -> Response {
    let plain = rejected_words(BrokerErrorKind::OrderRejected, "Dhan");
    let far = contract_expiry(symbol).is_some_and(|expiry| {
        let month = |day: Date| {
            (
                day.year() * 12 + i32::from(u8::from(day.month())),
                day.day(),
            )
        };
        let (ends, now) = (month(expiry), month(today));
        ends > (now.0 + 18, now.1)
    });
    if broker == "Dhan" && far && refused.body["message"] == json!(plain) {
        refused.body["message"] = json!(
            "Dhan refused it. Dhan takes orders only in contracts that expire within 18 months, and this one expires later."
        );
    }
    refused
}

fn address_words(broker: &str) -> String {
    format!(
        "{broker} refused it: it takes orders only from an internet address registered with it. Check yours in Settings, under Brokers, then sign in again."
    )
}

fn broker_answer(error: &WriteError, broker: &str) -> Response {
    match error {
        WriteError::Broker {
            kind,
            broker_code,
            status: said,
            message,
            ..
        } if error.refused() => {
            let status = if error.too_fast() {
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::BAD_REQUEST
            };
            let mut answer = if *said == UNAPPROVED {
                let words = format!(
                    "{broker} needs your approval to sell these shares. Approve the sale, \
                     then send the order again."
                );
                Response::coded(status, "sell_approval_needed", &words)
            } else {
                let words = explained(broker, broker_code, message)
                    .unwrap_or_else(|| rejected_words(*kind, broker));
                Response::coded(status, kind.code(), &words)
            };
            answer.body["order_outcome"] = json!("rejected");
            answer.body["retry_safe"] = json!(false);
            let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte);
            if broker_code.len() <= 64 && broker_code.bytes().all(plain) {
                answer.body["broker_code"] = json!(broker_code);
            }
            answer
        }
        error if error.sent_nothing() => {
            let unsupported = matches!(
                error,
                WriteError::UnsupportedProduct
                    | WriteError::UnsupportedValidity
                    | WriteError::UnsupportedExchange
                    | WriteError::VarietyNotPorted
            );
            let status = if unsupported {
                StatusCode::NOT_IMPLEMENTED
            } else {
                StatusCode::BAD_REQUEST
            };
            not_sent(
                status,
                error.code(),
                &format!("Not sent. {broker} can't take this order as it is."),
            )
        }
        error => {
            let mut answer = Response::coded(
                StatusCode::INTERNAL_SERVER_ERROR,
                error.code(),
                "Order status unknown. Check Orders before trying again.",
            );
            answer.body["dispatch_outcome"] = json!("unknown_after_dispatch");
            answer.body["order_outcome"] = json!("unknown");
            answer.body["reason"] = json!("response_unconfirmed");
            answer.body["retry_safe"] = json!(false);
            answer
        }
    }
}

fn router_answer(refusal: &RouterRefusal, action: &str, broker: &str) -> Response {
    let words = match refusal {
        RouterRefusal::Broker(error) => return broker_answer(error, broker),
        RouterRefusal::OrderRules(results) | RouterRefusal::ExitPositionClosed(results) => {
            return rule_answer(results, broker);
        }
        RouterRefusal::Rate(_) => return rate_refusal(action),
        RouterRefusal::Budget(_) => {
            return not_sent(
                StatusCode::TOO_MANY_REQUESTS,
                refusal.code(),
                &format!("Not sent. This reaches the number of orders or changes {broker} takes."),
            );
        }
        RouterRefusal::KillSwitchActive => "Not sent. The kill switch is on.",
        RouterRefusal::Mtm(_) => "Not sent. This account has reached its daily loss limit.",
        RouterRefusal::NotAuthorised { .. } => {
            "Not sent. This agent is not allowed to trade this account."
        }
        RouterRefusal::ReadOnlySession => {
            "Not sent. This account is signed in for reading only. Sign in again to trade."
        }
        RouterRefusal::AttemptNotKept
        | RouterRefusal::Lifecycle(LifecycleError::HealthCritical(_)) => {
            "Not sent. FlintTrade could not read or save its record of sent orders. Check that the disk is not full, then restart FlintTrade."
        }
        RouterRefusal::LifecycleFaulted | RouterRefusal::Lifecycle(_) => {
            "Not sent. An earlier order got no clear answer. Check Orders first."
        }
        RouterRefusal::Live(_) => "Not sent. The price is too far from the market.",
        RouterRefusal::QuantityUnit { .. } => {
            let words = format!(
                "Not sent. FlintTrade does not send commodity or currency orders to {broker} yet."
            );
            return not_sent(StatusCode::FORBIDDEN, refusal.code(), &words);
        }
        RouterRefusal::ExitAlreadyWaiting => {
            "Not sent. An order to close this position is already waiting. Change or cancel that one first."
        }
        RouterRefusal::PositionUnreadable => {
            "Not sent. The position this closes could not be read. Try again in a moment."
        }
        _ => "Not sent. The order did not pass its last check.",
    };
    not_sent(StatusCode::FORBIDDEN, refusal.code(), words)
}

/// An exit the broker keeps, as a row of the order book: what it waits for is
/// its first trigger.
fn kept_row(kept: Kept) -> OrderRow {
    OrderRow {
        order_id: kept.id,
        exchange_order_id: None,
        symbol: kept.symbol,
        exchange: kept.exchange,
        instrument: kept.instrument,
        side: kept.side,
        product: kept.product,
        order_type: OrderType::Limit,
        validity: None,
        quantity: kept.quantity,
        filled: Decimal::ZERO,
        pending: kept.quantity,
        price: None,
        trigger_price: kept.triggers.first().copied(),
        average_price: None,
        status: Some(OrderStatus::Open),
        broker_status: "KEPT".to_owned(),
        message: None,
        tag: None,
        placed_at: None,
    }
}

/// An order of the account's book, named as an attempt names its own. A
/// contract FlintTrade has no name for may be any.
fn observed((symbol, order): &(Option<String>, OrderRow)) -> ObservedOrder {
    ObservedOrder {
        broker_order_id: order.order_id.clone(),
        symbol: symbol.clone(),
        exchange: Some(order.exchange.code().to_owned()),
        action: Some(order.side.code().to_owned()),
        quantity: Some(order.quantity),
        price: order.price,
        trigger_price: order.trigger_price,
        status: order.broker_status.clone(),
        ..ObservedOrder::default()
    }
}

/// An order with no clear answer, for the person who settles it, with the
/// orders of `book` that may be it.
fn unclear_order(
    ledger: &LifecycleLedger,
    attempt: &DispatchAttempt,
    book: &[(Option<String>, OrderRow)],
    now: IstDateTime,
) -> Value {
    let intent = &attempt.intent;
    let sent = attempt.invoked_at.unwrap_or(attempt.prepared_at);
    let seen: Vec<ObservedOrder> = book.iter().map(observed).collect();
    let may_be: Vec<&str> = ledger
        .may_be(attempt, &seen)
        .into_iter()
        .map(|order| order.broker_order_id.as_str())
        .collect();
    let rows = (book.iter())
        .filter(|(_, order)| may_be.contains(&order.order_id.as_str()))
        .map(|(symbol, order)| {
            json!({
                "order_id": order.order_id,
                "symbol": symbol.as_ref().unwrap_or(&order.symbol),
                "exchange": order.exchange.code(),
                "action": order.side.code(),
                "product": order.product.code(),
                "quantity": order.quantity,
                "filled": order.filled,
                "price": order.price,
                "trigger_price": order.trigger_price,
                "average_price": order.average_price,
                "status": order.broker_status,
                "message": order.message,
                "placed_at": order.placed_at,
            })
        });
    let asked = intent.items.iter().map(|item| {
        json!({
            "symbol": item.symbol,
            "exchange": item.exchange,
            "action": item.action,
            "product": item.product,
            "pricetype": item.price_type,
            "quantity": item.quantity,
            "price": item.price,
            "trigger_price": item.trigger_price,
        })
    });
    json!({
        "id": attempt.attempt_id,
        "operation": intent.operation,
        "sent_at": sent.as_offset().format(&Rfc3339).unwrap_or_default(),
        "orders": asked.collect::<Vec<_>>(),
        "order_id": intent.target_order_id,
        "may_be": rows.collect::<Vec<_>>(),
        // A broker's book has only today's: one that ended before it is in
        // the positions, not here.
        "sent_before_today": attempt.business_date < now.date(),
        "can_settle": now.as_offset() - sent.as_offset() >= SETTLE_AFTER,
    })
}

/// Why an order was not settled. Nothing changed.
fn not_settled(refused: &LifecycleError) -> Response {
    let (status, words) = match refused {
        LifecycleError::TooSoon => (
            StatusCode::CONFLICT,
            "Too soon to tell. The order may still be on its way. Look again in half a minute.",
        ),
        LifecycleError::OrdersChanged => (
            StatusCode::CONFLICT,
            "The orders at the broker have changed since you looked. Look again.",
        ),
        LifecycleError::DecisionInvalid(_) => (
            StatusCode::BAD_REQUEST,
            "That order is not one of those shown.",
        ),
        _ => (
            StatusCode::NOT_FOUND,
            "This order is not waiting for an answer any more.",
        ),
    };
    Response::coded(status, refused.code(), words)
}

/// The name of the broker an account's selector (`upstox:main`) is at.
fn broker_name(selector: &str) -> &str {
    catalogue::name(selector.split(':').next().unwrap_or(selector))
}

fn answer(failed: &Failed, action: &str, selector: &str) -> Response {
    match failed {
        Failed::NotConnected => not_sent(
            StatusCode::SERVICE_UNAVAILABLE,
            "broker_not_connected",
            "Not sent. This account is not signed in. Sign in again in Brokers.",
        ),
        Failed::JournalUnavailable => not_sent(
            StatusCode::SERVICE_UNAVAILABLE,
            "emergency_journal_unavailable",
            "Not sent. FlintTrade could not read whether trading is stopped.",
        ),
        Failed::Closing => not_sent(
            StatusCode::CONFLICT,
            "daily_loss_closing",
            "Not sent. This account reached its daily loss limit and FlintTrade is closing it now. Check Orders and Positions when it has finished.",
        ),
        Failed::Busy => not_sent(
            StatusCode::SERVICE_UNAVAILABLE,
            "live_account_busy",
            "Not sent. FlintTrade is closing a whole account. Check Orders and Positions, then try again in a moment.",
        ),
        Failed::Unsigned(code) => not_sent(
            StatusCode::FORBIDDEN,
            code,
            "Not sent. The order did not pass its last check.",
        ),
        Failed::Router(refusal) => router_answer(refusal, action, broker_name(selector)),
    }
}

/// One write through the router's checks to `adapter`, and the broker's
/// order numbers.
/// Why a whole account is closed.
#[derive(Clone, Copy)]
enum Why {
    /// The daily loss limit.
    Loss {
        pnl: Decimal,
        limit: Decimal,
        reason: &'static str,
    },
    /// The kill switch's second button.
    Stop,
}

/// Closes a whole account, at one broker.
async fn run(
    dispatcher: &mut EmergencyDispatcher,
    router: &mut WriteRouter,
    adapter: &impl Adapter,
    why: Why,
    target: &EmergencyTarget,
    env: &mut EmergencyEnv<'_>,
) -> Option<DispatchResult> {
    // The latch is kept already, and holding the router every write is in.
    let ready = Readiness {
        journal_ready: true,
        writes_drained: true,
    };
    let (mut switch, mut latches) = (KillSwitch::new(), MtmLatches::new());
    match why {
        Why::Loss { pnl, limit, reason } => {
            let check = MtmCheck {
                pnl,
                limit,
                session: Some((env.clock)().0.date()),
                reason,
            };
            trip_mtm_breaker(
                &switch,
                &mut latches,
                check,
                ready,
                Some(dispatcher),
                router,
                target,
                adapter,
                env,
            )
            .await
        }
        Why::Stop => {
            let targets = [(target.clone(), adapter)];
            let reason = "The kill switch was pressed";
            let (_, result) = activate_kill_switch(
                &mut switch,
                &latches,
                reason,
                ready,
                Some(dispatcher),
                router,
                &targets,
                env,
            )
            .await;
            Some(result)
        }
    }
}

async fn through(
    router: &mut WriteRouter,
    adapter: &impl Adapter,
    context: SafetyContext,
    order: &Order,
    call: &WriteCall<'_>,
) -> Result<Vec<String>, Failed> {
    let sent = match order {
        Order::Place(payload) => router
            .place(adapter, context, payload.clone(), call)
            .await
            .map(|ack| ack.order_ids),
        Order::Modify(payload) => router
            .modify(adapter, context, payload.clone(), call)
            .await
            .map(|_| Vec::new()),
        Order::Cancel(payload) => router
            .cancel(adapter, context, payload.clone(), call)
            .await
            .map(|()| Vec::new()),
        Order::Keep { payload, room, .. } => router
            .place_kept(adapter, context, payload.clone(), call, room.get())
            .await
            .map(|ack| ack.order_ids),
    };
    sent.map_err(Failed::Router)
}

impl LiveWriter {
    /// A writer for the accounts `reads` reads, sending through `doors`.
    /// Orders with no clear answer are kept in the database at `attempts`, and
    /// those already there hold back new orders on their account until the
    /// next day. When it cannot be read, only cancels go.
    ///
    /// # Errors
    ///
    /// When the operating system gives no randomness.
    pub fn new(
        reads: Arc<LiveReads>,
        doors: Doors,
        journal: EmergencyJournal,
        attempts: &Path,
    ) -> std::io::Result<Self> {
        let secret = GateSecret::new(&random::<MIN_SECRET_LEN>()?)
            .map_err(|_| std::io::Error::other("the gate secret is too short"))?;
        // Signed and checked in this process, so both live only as long.
        let incarnation = random::<16>()?
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let no_tags: [(String, AlgoTagConfig); 0] = [];
        let no_rates: [(String, Option<Decimal>); 0] = [];
        let mut router = WriteRouter::new(
            AlgoTagGuard::new(no_tags),
            OrderRateLimiter::new(no_rates),
            LiveBand::l1_default(),
        );
        match LiveAttemptsDb::open(attempts).and_then(|db| Ok((db.kept()?, db))) {
            Ok((kept, db)) => {
                router.restore_lifecycle(LifecycleLedger::of_kept(kept), reads.now());
                router.keep_attempts(Box::new(db));
            }
            Err(_) => router.mark_lifecycle_critical("attempts_unreadable"),
        }
        Ok(Self {
            reads,
            upstox: SdkTransport::new(doors.upstox),
            zerodha: doors.zerodha,
            tradesmart: doors.tradesmart,
            delta: doors.delta,
            dhan: doors.dhan,
            groww: doors.groww,
            indmoney: doors.indmoney,
            kotakneo: doors.kotakneo,
            journal,
            secret,
            incarnation,
            started: Instant::now(),
            router: Mutex::new(router),
            closes: AtomicU64::new(0),
            dispatcher: Mutex::default(),
        })
    }

    fn sign(
        &self,
        order: &Order,
        write: &LiveWrite<'_>,
        (broker, account): (Broker, &str),
        now: IstDateTime,
    ) -> Result<SafetyContext, Failed> {
        let gate_bytes =
            random::<GATE_ID_BYTES>().map_err(|_| Failed::Unsigned("gate_unavailable"))?;
        gate_order(
            order.payload(),
            write.by,
            broker.code(),
            &GateOptions {
                account_id: account.to_owned(),
                ..GateOptions::default()
            },
            &Minting {
                secret: &self.secret,
                backend_incarnation: Some(&self.incarnation),
                gate_bytes,
                now,
            },
        )
        .map_err(|refusal| Failed::Unsigned(refusal.code()))
    }

    /// The person signed in, or an AI the engine let through. Any other
    /// agent is not listed for an account.
    fn allowed(write: &LiveWrite<'_>, broker: Broker, account: &str) -> AccountAcls {
        let let_through = [AiSource::Codex, AiSource::Studio]
            .into_iter()
            .any(|source| is_bound(write.by, source));
        let mut acls = AccountAcls::new();
        if write.by.actor_type == ActorType::Human || let_through {
            acls.set(broker.code(), account, [write.by.actor_id.as_str()]);
        }
        acls
    }

    /// Refuses while a closing order of the daily loss exit may be on its
    /// way: a person's own could then close the position twice. One the
    /// broker has taken is counted by the exit cap instead.
    fn not_closing(&self, selector: &str) -> Result<(), Failed> {
        let open = self
            .journal
            .unresolved(
                selector,
                &EMERGENCY_POLICY_VERBS,
                Some(EmergencySource::Mtm),
            )
            .map_err(|_| Failed::JournalUnavailable)?;
        if open
            .iter()
            .any(|intent| intent.state == IntentState::Reserved)
        {
            return Err(Failed::Closing);
        }
        Ok(())
    }

    /// Whether the account reached its daily loss limit today. An earlier
    /// day's latch is let go: its orders ended with that day.
    ///
    /// # Errors
    ///
    /// When the journal cannot be read or changed; the account must then be
    /// taken as latched.
    pub fn loss_latched(&self, selector: &str) -> Result<bool, EmergencyJournalError> {
        let source = EmergencySource::Mtm;
        let Some(latch) = self.journal.active(source, selector)? else {
            return Ok(false);
        };
        if latch.session_key >= self.reads.now().date().to_string() {
            return Ok(true);
        }
        let open = self
            .journal
            .unresolved(selector, &EMERGENCY_POLICY_VERBS, Some(source))?;
        let open: Vec<i64> = open.iter().map(|intent| intent.id).collect();
        if !open.is_empty() {
            self.journal
                .settle(selector, &EMERGENCY_POLICY_VERBS, source, &open)?;
        }
        self.journal.deactivate(&latch)?;
        Ok(false)
    }

    /// What the daily loss limit did to the account today, for the person:
    /// nothing, closed it, or began to. A record that cannot be read refuses
    /// new orders as a close does, so it is never told as nothing.
    fn loss_close(&self, selector: &str) -> Option<&'static str> {
        match self.loss_latched(selector) {
            Ok(false) => None,
            Ok(true) if !self.loss_close_unfinished(selector) => Some("done"),
            Ok(true) | Err(_) => Some("unfinished"),
        }
    }

    /// Whether a close for the daily loss limit began on the account and did
    /// not finish.
    #[must_use]
    pub fn loss_close_unfinished(&self, selector: &str) -> bool {
        self.loss_latched(selector).unwrap_or(false)
            && self
                .journal
                .unresolved(
                    selector,
                    &EMERGENCY_POLICY_VERBS,
                    Some(EmergencySource::Mtm),
                )
                .is_ok_and(|open| !open.is_empty())
    }

    /// Keeps that the account is being closed, in place of an earlier close
    /// that did not finish.
    fn begin_close(&self, selector: &str, reason: &str) -> Result<i64, EmergencyJournalError> {
        let source = EmergencySource::Mtm;
        let today = self.reads.now().date().to_string();
        self.journal.activate(source, selector, &today, reason)?;
        let open = self
            .journal
            .unresolved(selector, &EMERGENCY_POLICY_VERBS, Some(source))?;
        let open: Vec<i64> = open.iter().map(|intent| intent.id).collect();
        if !open.is_empty() {
            self.journal
                .settle(selector, &EMERGENCY_POLICY_VERBS, source, &open)?;
        }
        let (kept, _) = self.journal.reserve(&NewIntent {
            source,
            selector: selector.to_owned(),
            parent_verb: CLOSE_VERB.to_owned(),
            verb: CLOSE_VERB.to_owned(),
            payload_hash: reason_hash(reason),
            scope: "account".to_owned(),
            target_order_id: String::new(),
            exit_tag: String::new(),
        })?;
        Ok(kept.id)
    }

    /// The daily loss limit was reached: latches the account, cancels its
    /// waiting orders and closes its positions, and answers what came of it.
    ///
    /// While an order it sent has no answer, the journal's record of the
    /// close holds back the person's own; otherwise they can close what is
    /// left themselves. When the journal cannot be written nothing is sent.
    pub fn close_for_loss(&self, selector: &str, pnl: Decimal, limit: Decimal) -> DispatchResult {
        let failed = |code| DispatchResult::failed(MTM_EMERGENCY_POLICY, selector, code, false);
        // The router first, so that an order on its way is closed too.
        let mut router = self.router.lock().unwrap_or_else(PoisonError::into_inner);
        let reason = "The account reached its daily loss limit";
        let Ok(close) = self.begin_close(selector, reason) else {
            return failed("journal_unavailable");
        };
        let Some(desk) = self.reads.desk(selector) else {
            // Nothing was sent, so a person's own close need not wait.
            let _ = self.journal.acknowledge(close, &[]);
            return failed("target_unavailable");
        };
        let mut dispatcher = (self.dispatcher.lock()).unwrap_or_else(PoisonError::into_inner);
        let why = Why::Loss {
            // A close begun earlier is finished though the loss got smaller.
            pnl: pnl.min(limit),
            limit,
            reason,
        };
        let result = self.reduce(&desk, (&mut router, &mut dispatcher), LOSS_LIMIT, why);
        let result = result.unwrap_or_else(|| failed("target_unavailable"));
        // Left as it is when it cannot be written: it is then begun again.
        let _ = if result.complete() {
            self.journal
                .settle(
                    selector,
                    &EMERGENCY_POLICY_VERBS,
                    EmergencySource::Mtm,
                    &[close],
                )
                .map(|_| ())
        } else if dispatcher.unanswered(selector) {
            Ok(())
        } else {
            self.journal.acknowledge(close, &[])
        };
        drop(dispatcher);
        drop(router);
        self.reads.written(&desk, false);
        result
    }

    /// The kill switch's second button, on one account, pressed by `actor`:
    /// cancels its waiting orders and closes its positions, and answers what
    /// came of it. The switch is latched before this is called.
    ///
    /// An order with no clear answer holds back new orders on its account as
    /// any other does, after a restart too, so the journal keeps nothing
    /// that turning the switch off would have to wait for.
    pub fn close_for_stop(&self, selector: &str, actor: &str) -> DispatchResult {
        let gone =
            || DispatchResult::failed(L5_EMERGENCY_POLICY, selector, "target_unavailable", false);
        let mut router = self.router.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(desk) = self.reads.desk(selector) else {
            return gone();
        };
        let mut dispatcher = (self.dispatcher.lock()).unwrap_or_else(PoisonError::into_inner);
        let result = self.reduce(&desk, (&mut router, &mut dispatcher), actor, Why::Stop);
        drop(dispatcher);
        drop(router);
        self.reads.written(&desk, false);
        result.unwrap_or_else(gone)
    }

    /// Cancels and closes everything on the account, signed by `actor`;
    /// `None` when orders cannot be sent there.
    fn reduce(
        &self,
        desk: &Desk,
        (router, dispatcher): (&mut WriteRouter, &mut EmergencyDispatcher),
        actor: &str,
        why: Why,
    ) -> Option<DispatchResult> {
        let now = self.reads.now();
        router.end_past_days(now.date());
        let account = desk.account.account.as_str();
        let target = EmergencyTarget {
            request: RequestIdentity {
                jti: self.incarnation.clone(),
                actor_type: ActorType::Human,
                actor_id: actor.to_owned(),
                mode: Mode::Live,
                intent_source: None,
                external_nonce_hash: None,
            },
            adapter_id: desk.at.code().to_owned(),
            account_id: account.to_owned(),
        };
        let mut acls = AccountAcls::new();
        acls.set(desk.at.code(), account, [actor]);
        let clock = || (self.reads.now(), self.monotonic());
        // One that repeats is refused by the gate.
        let mut gate_bytes = || random::<GATE_ID_BYTES>().unwrap_or([0; GATE_ID_BYTES]);
        let mut env = EmergencyEnv {
            secret: &self.secret,
            backend_incarnation: Some(&self.incarnation),
            clock: &clock,
            pause: &|wait| Box::pin(tokio::time::sleep(wait)),
            acls: &acls,
            gate_bytes: &mut gate_bytes,
        };
        let result = self.reads.runtime().block_on(async {
            at_the_broker!(self, desk, now, None, |adapter| {
                run(dispatcher, router, &adapter, why, &target, &mut env).await
            })
        });
        self.closes.fetch_add(1, Ordering::SeqCst);
        result
    }

    /// The router, waited for no longer than one write may take: the kill
    /// switch waits for the writes on their way, and closing a whole account
    /// can take longer than it does.
    fn router_soon(&self) -> Result<MutexGuard<'_, WriteRouter>, Failed> {
        let started = Instant::now();
        loop {
            match self.router.try_lock() {
                Ok(router) => return Ok(router),
                Err(TryLockError::Poisoned(router)) => return Ok(router.into_inner()),
                Err(TryLockError::WouldBlock) if started.elapsed() < WRITE_LIMIT => {
                    std::thread::sleep(ROUTER_PAUSE);
                }
                Err(TryLockError::WouldBlock) => return Err(Failed::Busy),
            }
        }
    }

    fn monotonic(&self) -> Decimal {
        Decimal::new(
            i64::try_from(self.started.elapsed().as_millis()).unwrap_or(i64::MAX),
            3,
        )
    }

    /// Sends one write and answers the broker's order numbers.
    fn send(
        &self,
        write: &LiveWrite<'_>,
        order: &Order,
        priced: Option<&Priced<'_>>,
    ) -> Result<Vec<String>, Failed> {
        let desk = self
            .reads
            .desk(write.selector)
            .ok_or(Failed::NotConnected)?;
        let given = Instant::now();
        let closes = self.closes.load(Ordering::SeqCst);
        let mut router = self.router_soon()?;
        if let Order::Keep { exit, room, .. } = order {
            room.set(self.room(&desk, write.selector, exit)?);
        }
        let shares = priced
            .filter(|priced| priced.sells_shares)
            .map_or(0, |priced| {
                self.reads
                    .shares(&desk, write.selector, priced.exchange, priced.symbol)
            });
        // Checked against an account that has been closed since.
        if !write.reduces && self.closes.load(Ordering::SeqCst) != closes {
            return Err(Failed::Busy);
        }
        let last_price = priced.and_then(|priced| {
            priced
                .last
                .filter(|_| given.elapsed() < PRICE_FRESH)
                .or_else(|| self.reads.last_price(&desk, priced.exchange, priced.symbol))
        });
        let account = desk.account.account.as_str();
        let acls = Self::allowed(write, desk.at, account);
        let now = self.reads.now();
        router.end_past_days(now.date());
        let context = self.sign(order, write, (desk.at, account), now)?;
        let mut mtm = MtmLatches::new();
        match self.loss_latched(write.selector) {
            Ok(true) if write.reduces => self.not_closing(write.selector)?,
            Ok(true) => mtm.latch(write.selector, None),
            Ok(false) => {}
            Err(_) => return Err(Failed::JournalUnavailable),
        }
        // Asked last of all, once nothing is left to wait for.
        let kill_switch = write.kill_switch();
        let call = WriteCall {
            latches: WriteLatches {
                kill_switch: &kill_switch,
                mtm: &mtm,
            },
            acls: &acls,
            request: write.by,
            adapter_id: desk.at.code(),
            account_id: account,
            boundary: Boundary {
                secret: &self.secret,
                backend_incarnation: Some(&self.incarnation),
                now,
            },
            monotonic: self.monotonic(),
            today: now.date(),
            last_price,
            shares,
        };
        let sent = self.reads.runtime().block_on(async {
            at_the_broker!(self, desk, now, Err(Failed::NotConnected), |adapter| {
                through(&mut router, &adapter, context, order, &call).await
            })
        });
        drop(router);
        self.reads.written(
            &desk,
            matches!(
                &sent,
                Err(Failed::Router(RouterRefusal::Broker(WriteError::Broker {
                    kind: BrokerErrorKind::SessionExpired,
                    ..
                })))
            ),
        );
        sent
    }

    /// The units that may be kept at the broker for `exit`: those open that
    /// nothing else waits to close.
    fn room(&self, desk: &Desk, selector: &str, exit: &KeptOrder) -> Result<i64, Failed> {
        let refused = |refusal| Err(Failed::Router(refusal));
        let contract = (exit.exchange.as_str(), exit.symbol.as_str());
        let free = self
            .reads
            .free_to_close(desk, selector, contract, (exit.side, exit.product));
        match free {
            None => refused(RouterRefusal::PositionUnreadable),
            Some((open, free)) if open > 0 && free < 1 => {
                refused(RouterRefusal::ExitAlreadyWaiting)
            }
            Some((_, free)) => Ok(free),
        }
    }

    /// The account's orders that an attempt with no clear answer may be: its
    /// order book, or for `kept` what the broker keeps.
    fn book_of(&self, desk: &Desk, kept: bool) -> Option<Vec<(Option<String>, OrderRow)>> {
        if !kept {
            return self.reads.order_book(desk);
        }
        let rows = self.reads.kept_at_broker(desk)?.into_iter();
        Some(
            rows.map(|kept| (self.reads.kept_name(desk, &kept), kept_row(kept)))
                .collect(),
        )
    }

    /// Cancels one of many, waiting out the exchange's orders a second.
    fn cancel_in_turn(&self, write: &LiveWrite<'_>, order_id: &str) -> Result<(), Failed> {
        let order = Order::Cancel(cancel_payload(order_id));
        let started = Instant::now();
        loop {
            match self.send(write, &order, None) {
                Err(Failed::Router(RouterRefusal::Rate(_))) if started.elapsed() < WRITE_LIMIT => {
                    std::thread::sleep(RATE_PAUSE);
                }
                sent => return sent.map(|_| ()),
            }
        }
    }
}

impl LiveWriter {
    /// Sends `signed`, which places `order`.
    fn sent(
        &self,
        write: &LiveWrite<'_>,
        order: &OrderBody,
        signed: Payload,
        last: Option<Decimal>,
    ) -> Response {
        let signed = Order::Place(signed);
        let priced = Priced {
            exchange: &order.exchange,
            symbol: &order.symbol,
            last,
            sells_shares: order.exit_only
                && order.side == Side::Sell
                && order.product == Product::Cnc,
        };
        match self.send(write, &signed, Some(&priced)) {
            Ok(order_ids) => {
                let mut body = json!({
                    "status": "success",
                    "order_id": order_ids.first(),
                    "message": format!("Order sent to {}.", broker_name(write.selector)),
                });
                if order_ids.len() > 1 {
                    body["order_ids"] = json!(order_ids);
                }
                Response::new(StatusCode::OK, body)
            }
            Err(failed) => with_far_expiry(
                answer(&failed, signed.action(), write.selector),
                broker_name(write.selector),
                &order.symbol,
                self.reads.now().date(),
            ),
        }
    }
}

impl LiveOrders for LiveWriter {
    fn place(&self, write: &LiveWrite<'_>, order: &OrderBody, last: Option<Decimal>) -> Response {
        let mut order = order.clone();
        // The door then cuts it to what is open.
        order.exit_only |= write.reduces;
        self.sent(write, &order, place_payload(&order).payload(), last)
    }

    fn takes_whole(&self, selector: &str) -> bool {
        let broker = selector.split(':').next().unwrap_or_default();
        Broker::from_code(broker).is_some_and(|broker| keeps(broker).with_entry)
    }

    fn whole_bracket(
        &self,
        write: &LiveWrite<'_>,
        entry: &OrderBody,
        last: Option<Decimal>,
        with: &WithEntry,
    ) -> Response {
        let broker = broker_name(write.selector);
        let (true, Some(stop), Some(target)) = (
            self.takes_whole(write.selector),
            with.exit.stop,
            with.exit.target,
        ) else {
            return not_sent(
                StatusCode::NOT_IMPLEMENTED,
                "broker_held_unsupported",
                &format!(
                    "Not sent. FlintTrade can't leave a stop and a target at {broker} together with an entry yet."
                ),
            );
        };
        let text = |price: Decimal| price.normalize().to_string();
        let mut signed = place_payload(entry);
        WHOLE_VARIETY.clone_into(&mut signed.variety);
        signed.stop_loss_price = text(stop.trigger);
        signed.target_price = text(target);
        signed.trailing_jump = text(with.trail.unwrap_or_default());
        let mut answer = self.sent(write, entry, signed.payload(), last);
        if answer.status.is_success() {
            answer.body["message"] = json!(format!(
                "Order sent to {broker}, which holds its stop and target, also when FlintTrade is closed."
            ));
            answer.body["approval"] = json!(approval(&with.exit));
        }
        answer
    }

    fn modify(
        &self,
        write: &LiveWrite<'_>,
        current: &OpenOrder,
        to: &OrderBody,
        last: Option<Decimal>,
    ) -> Response {
        if (&to.symbol, &to.exchange, to.side, to.product)
            != (
                &current.symbol,
                &current.exchange,
                current.side,
                current.product,
            )
        {
            return not_sent(
                StatusCode::BAD_REQUEST,
                "unsupported_change",
                &format!(
                    "Not sent. {} can't change an order's contract, side or product. Cancel it and place a new one.",
                    broker_name(write.selector)
                ),
            );
        }
        let signed = Order::Modify(modify_payload(&current.order_id, to));
        let priced = Priced {
            exchange: &to.exchange,
            symbol: &to.symbol,
            last,
            sells_shares: false,
        };
        match self.send(write, &signed, Some(&priced)) {
            Ok(_) => Response::new(
                StatusCode::OK,
                json!({
                    "status": "success",
                    "order_id": current.order_id,
                    "message": format!("Change sent to {}.", broker_name(write.selector)),
                }),
            ),
            Err(failed) => answer(&failed, signed.action(), write.selector),
        }
    }

    fn cancel(&self, write: &LiveWrite<'_>, order_id: &str) -> Response {
        let signed = Order::Cancel(cancel_payload(order_id));
        match self.send(write, &signed, None) {
            Ok(_) => cancel_requested(order_id),
            Err(failed) => answer(&failed, signed.action(), write.selector),
        }
    }

    fn cancel_all(&self, write: &LiveWrite<'_>) -> Response {
        let Some(desk) = self.reads.desk(write.selector) else {
            return answer(&Failed::NotConnected, "cancel", write.selector);
        };
        // The orders as they are now, not as an earlier check read them.
        self.reads.written(&desk, false);
        let Some(orders) = self.reads.open_orders(write.selector) else {
            return not_sent(
                StatusCode::SERVICE_UNAVAILABLE,
                "orders_unavailable",
                "Not sent. The open orders could not be read. Try again in a moment.",
            );
        };
        let mut cancelled = 0_usize;
        let mut failed = Vec::new();
        for order in &orders {
            match self.cancel_in_turn(write, &order.order_id) {
                Ok(()) => cancelled += 1,
                Err(why) => failed.push(json!({
                    "order_id": order.order_id,
                    "code": answer(&why, "cancel", write.selector).code(),
                })),
            }
        }
        if failed.is_empty() {
            return Response::new(
                StatusCode::OK,
                json!({
                    "status": "success",
                    "cancelled": cancelled,
                    "cancel_confirmed": false,
                }),
            );
        }
        let mut answer = Response::coded(
            StatusCode::BAD_GATEWAY,
            "cancel_all_incomplete",
            "Some orders may still be open. Check Orders.",
        );
        answer.body["cancelled"] = json!(cancelled);
        answer.body["failed"] = Value::Array(failed);
        answer.body["retry_safe"] = json!(false);
        answer
    }

    fn exit_all(&self, write: &LiveWrite<'_>) -> Response {
        let refused = |failed| answer(&failed, "exit_all", write.selector);
        if self.reads.desk(write.selector).is_none() {
            return refused(Failed::NotConnected);
        }
        match self.loss_latched(write.selector) {
            Ok(true) => {
                if let Err(closing) = self.not_closing(write.selector) {
                    return refused(closing);
                }
            }
            Ok(false) => {}
            Err(_) => return refused(Failed::JournalUnavailable),
        }
        let result = self.close_for_stop(write.selector, &write.by.actor_id);
        let outcomes: Vec<Value> = (result.outcomes.iter())
            .map(|one| {
                json!({
                    "verb": one.verb,
                    "attempted": one.attempted,
                    "succeeded": one.succeeded,
                    "failure_code": Some(one.failure_code).filter(|code| !code.is_empty()),
                })
            })
            .collect();
        let mut told = if result.complete() {
            Response::new(
                StatusCode::OK,
                json!({
                    "status": "success",
                    "message": "Every waiting order is cancelled and every position is closed.",
                }),
            )
        } else {
            Response::coded(
                StatusCode::BAD_GATEWAY,
                "exit_all_incomplete",
                "Not everything is closed yet. Check Orders and Positions, then try again if anything is left.",
            )
        };
        told.body["complete"] = json!(result.complete());
        told.body["outcomes"] = Value::Array(outcomes);
        told
    }

    fn unclear(&self, write: &LiveWrite<'_>) -> Response {
        let Some(desk) = self.reads.desk(write.selector) else {
            return answer(&Failed::NotConnected, "settle", write.selector);
        };
        // Whether any was for the day, and any to be kept.
        let (day, kept) = {
            let mut router = self.router.lock().unwrap_or_else(PoisonError::into_inner);
            router.end_past_days(self.reads.now().date());
            let ledger = router.lifecycle();
            let any = |kept| waiting(ledger, write.selector).any(|one| to_keep(one) == kept);
            (any(false), any(true))
        };
        let told = |unclear: &[Value]| {
            let loss_close = self.loss_close(write.selector);
            Response::new(
                StatusCode::OK,
                json!({"status": "success", "unclear": unclear, "loss_close": loss_close}),
            )
        };
        if !day && !kept {
            return told(&[]);
        }
        // Read with the router free, so that a cancel never waits for it.
        let now = self.reads.now();
        let read = |wanted: bool, kept| {
            if wanted {
                self.book_of(&desk, kept)
            } else {
                Some(Vec::new())
            }
        };
        let (Some(day), Some(kept)) = (read(day, false), read(kept, true)) else {
            return orders_unread();
        };
        let router = self.router.lock().unwrap_or_else(PoisonError::into_inner);
        let ledger = router.lifecycle();
        let unclear: Vec<Value> = waiting(ledger, write.selector)
            .map(|attempt| {
                let book = if to_keep(attempt) { &kept } else { &day };
                unclear_order(ledger, attempt, book, now)
            })
            .collect();
        told(&unclear)
    }

    fn settle(&self, write: &LiveWrite<'_>, said: &Settle) -> Response {
        let Some(desk) = self.reads.desk(write.selector) else {
            return answer(&Failed::NotConnected, "settle", write.selector);
        };
        let kept = {
            let router = self.router.lock().unwrap_or_else(PoisonError::into_inner);
            router.lifecycle().attempt(&said.id).is_some_and(to_keep)
        };
        // From before the read, so the book is never older than it says.
        let read_at = self.reads.now();
        let Some(book) = self.book_of(&desk, kept) else {
            return orders_unread();
        };
        let book: Vec<ObservedOrder> = book.iter().map(observed).collect();
        let mut router = match self.router_soon() {
            Ok(router) => router,
            Err(busy) => return answer(&busy, "settle", write.selector),
        };
        let settled = router.settle(
            &said.id,
            write.selector,
            (&said.seen, said.found.as_deref()),
            (&book, read_at),
        );
        if let Err(refused) = settled {
            return not_settled(&refused);
        }
        let left = waiting(router.lifecycle(), write.selector).count();
        let words = if left == 0 {
            "Settled. New orders can go on this account again."
        } else {
            "Settled. Another order on this account still has no clear answer."
        };
        Response::new(
            StatusCode::OK,
            json!({"status": "success", "message": words, "still_unclear": left}),
        )
    }

    fn keep(&self, write: &LiveWrite<'_>, exit: &KeptOrder) -> Response {
        let broker = broker_name(write.selector);
        let at = write.selector.split(':').next().unwrap_or_default();
        let can = Broker::from_code(at).map(keeps).unwrap_or_default();
        if !can.one {
            return not_sent(
                StatusCode::NOT_IMPLEMENTED,
                "kept_unsupported",
                &format!(
                    "Not sent. FlintTrade can't leave a stop or target at {broker} for days yet. Use a day's stop or target."
                ),
            );
        }
        if exit.stop.is_some() && exit.target.is_some() && !can.pair {
            return not_sent(
                StatusCode::NOT_IMPLEMENTED,
                "kept_pair_unsupported",
                &format!(
                    "Not sent. {broker} keeps a stop or a target for a position, not both together. Choose one."
                ),
            );
        }
        let mut exit = exit.clone();
        if let Some(stop) = exit.stop.as_mut().filter(|_| !can.own_limit) {
            stop.limit = stop.trigger;
        }
        let order = Order::Keep {
            payload: kept_payload(&exit),
            exit: exit.clone(),
            room: Cell::new(0),
        };
        let priced = Priced {
            exchange: &exit.exchange,
            symbol: &exit.symbol,
            last: None,
            sells_shares: false,
        };
        let sent = self.send(write, &order, Some(&priced));
        match sent {
            Ok(ids) => Response::new(
                StatusCode::OK,
                json!({
                    "status": "success",
                    "approval": approval(&exit),
                    "order_id": ids.first(),
                    "quantity": exit.quantity.min(order.room()),
                    "stoploss": exit.stop.map(|stop| stop.trigger),
                    "stoploss_limit": exit.stop.map(|stop| stop.limit),
                    "target": exit.target,
                    "message": format!("{broker} keeps it until its price comes, also when FlintTrade is closed."),
                }),
            ),
            Err(Failed::Router(RouterRefusal::Broker(WriteError::BadPrice))) => not_sent(
                StatusCode::BAD_REQUEST,
                "exit_price_reached",
                "Not sent. The price has already reached this stop or target, so it would go at once. Check the prices.",
            ),
            Err(Failed::Router(RouterRefusal::Live(LiveRefusal::NoReference))) => not_sent(
                StatusCode::SERVICE_UNAVAILABLE,
                "no_last_price",
                "Not sent. The last price could not be read. Try again in a moment.",
            ),
            Err(failed) => answer(&failed, "place", write.selector),
        }
    }

    fn cancel_kept(&self, write: &LiveWrite<'_>, id: &str) -> Response {
        let signed = Order::Cancel(payload(vec![
            ("_op", "cancel".to_owned()),
            ("order_id", id.to_owned()),
            ("variety", CANCEL_VARIETY.to_owned()),
        ]));
        match self.send(write, &signed, None) {
            Ok(_) => cancel_requested(id),
            Err(failed) => answer(&failed, "cancel", write.selector),
        }
    }
}

/// Whether the attempt was for an exit the broker keeps.
fn to_keep(attempt: &DispatchAttempt) -> bool {
    attempt.intent.operation == KEPT_OPERATION
}

/// The account's orders nobody knows the outcome of.
fn waiting<'l>(
    ledger: &'l LifecycleLedger,
    selector: &'l str,
) -> impl Iterator<Item = &'l DispatchAttempt> {
    ledger.attempts().filter(move |attempt| {
        attempt.state == DispatchState::OutcomeUnknown && attempt.selector() == selector
    })
}

fn orders_unread() -> Response {
    Response::coded(
        StatusCode::SERVICE_UNAVAILABLE,
        "orders_unavailable",
        "The orders at the broker could not be read. Try again in a moment.",
    )
}
