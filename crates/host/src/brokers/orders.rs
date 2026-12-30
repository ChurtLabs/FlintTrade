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
//! An answer never holds the broker's own words, which may name the account.

use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use flinttrade_brokers::delta::{DeltaAccount, DeltaAdapter};
use flinttrade_brokers::live::LiveBand;
use flinttrade_brokers::router::{
    AccountAcls, RouterRefusal, WriteCall, WriteLatches, WriteRouter,
};
use flinttrade_brokers::tradesmart::{TradeSmartAccount, TradeSmartAdapter};
use flinttrade_brokers::upstox::{SdkTransport, UpstoxAdapter, UpstoxSession};
use flinttrade_brokers::zerodha::{ZerodhaAccount, ZerodhaAdapter};
use flinttrade_brokers::{AccessToken, Broker as Adapter, WriteError};
use flinttrade_core::Decimal;
use flinttrade_core::ai_orders::{AiSource, is_bound};
use flinttrade_core::brokers::{Broker, BrokerErrorKind};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::rules::{RuleResult, blocking};
use flinttrade_core::safety::algo_tag::{AlgoTagConfig, AlgoTagGuard};
use flinttrade_core::safety::emergency::EMERGENCY_POLICY_VERBS;
use flinttrade_core::safety::gate::{
    ActorType, Boundary, GATE_ID_BYTES, GateOptions, GateOrder, GateSecret, MIN_SECRET_LEN,
    Minting, Payload, SafetyContext, Value as Field, gate_order,
};
use flinttrade_core::safety::lifecycle::{LifecycleError, LifecycleLedger};
use flinttrade_core::safety::mtm::MtmLatches;
use flinttrade_core::safety::rate::OrderRateLimiter;
use flinttrade_engine::live::{LiveAccounts as _, OpenOrder, OrderBody};
use flinttrade_engine::live_orders::{LiveOrders, LiveWrite};
use flinttrade_engine::practice::rate_refusal;
use flinttrade_engine::{Response, words};
use flinttrade_store::LiveAttemptsDb;
use flinttrade_store::emergency_journal::{EmergencyJournal, EmergencySource, IntentState};
use http::StatusCode;
use serde_json::{Value, json};
use upstox_client::apis::configuration::Configuration;

use super::catalogue;
use super::live::LiveReads;
use super::names::{KiteKeys, TradeSmartKeys, UpstoxKeys};

/// Whether the app sends Live orders. Opening it is the owner's decision,
/// once what `docs/ORDER_SAFETY_RUST.md` lists for it is done.
pub const LIVE_ORDERS_OPEN: bool = false;

/// How long one call to the broker may take, so that the few a write makes
/// stay within what the kill switch waits for.
pub const WRITE_LIMIT: Duration = Duration::from_secs(7);

/// How long the price an order was checked at is good for.
const PRICE_FRESH: Duration = Duration::from_secs(2);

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
}

/// One write, before it is signed.
enum Order {
    Place(Payload),
    Modify(Payload),
    Cancel(Payload),
}

impl Order {
    const fn payload(&self) -> &Payload {
        match self {
            Self::Place(payload) | Self::Modify(payload) | Self::Cancel(payload) => payload,
        }
    }

    const fn action(&self) -> &'static str {
        match self {
            Self::Place(_) => "place",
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
}

/// Why a write was not made, or how it failed.
enum Failed {
    /// The account is not signed in here.
    NotConnected,
    /// The emergency journal could not be read.
    JournalUnavailable,
    /// The daily loss exit is sending its own orders on the account.
    Closing,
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
    journal: EmergencyJournal,
    secret: GateSecret,
    incarnation: String,
    started: Instant,
    router: Mutex<WriteRouter>,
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

fn place_payload(order: &OrderBody) -> Payload {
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
    signed.payload()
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

fn broker_answer(error: &WriteError, broker: &str) -> Response {
    match error {
        WriteError::Broker {
            kind, broker_code, ..
        } if error.refused() => {
            let status = if error.too_fast() {
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::BAD_REQUEST
            };
            let mut answer = Response::coded(status, kind.code(), &rejected_words(*kind, broker));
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
            let words =
                format!("Not sent. FlintTrade does not send commodity orders to {broker} yet.");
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
            journal,
            secret,
            incarnation,
            started: Instant::now(),
            router: Mutex::new(router),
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
        let mut router = self.router.lock().unwrap_or_else(PoisonError::into_inner);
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
        match self.journal.blocks(EmergencySource::Mtm, write.selector) {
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
            monotonic: Decimal::new(
                i64::try_from(self.started.elapsed().as_millis()).unwrap_or(i64::MAX),
                3,
            ),
            today: now.date(),
            last_price,
        };
        let token = &desk.session.token;
        let read_only = desk.session.read_only;
        let names = self.reads.names();
        let sent = self.reads.runtime().block_on(async {
            match desk.at {
                Broker::Upstox => {
                    let token = AccessToken::new(token.expose_secret().to_owned());
                    let adapter = UpstoxAdapter::new(
                        self.upstox.clone(),
                        UpstoxKeys { names, at: now },
                        UpstoxSession::new(token, read_only),
                    );
                    through(&mut router, &adapter, context, order, &call).await
                }
                Broker::Zerodha => {
                    let wire = self.zerodha.wire(token).map_err(|_| Failed::NotConnected)?;
                    let adapter = ZerodhaAdapter::new(wire, KiteKeys { names, at: now }, read_only);
                    through(&mut router, &adapter, context, order, &call).await
                }
                Broker::TradeSmart => {
                    let wire = self.tradesmart.wire(&desk.session);
                    let wire = wire.map_err(|_| Failed::NotConnected)?;
                    let keys = TradeSmartKeys { names, at: now };
                    let adapter = TradeSmartAdapter::new(wire, keys, read_only);
                    through(&mut router, &adapter, context, order, &call).await
                }
                Broker::Delta => {
                    let wire = self.delta.wire(&desk.session);
                    let wire = wire.map_err(|_| Failed::NotConnected)?;
                    let adapter = DeltaAdapter::new(wire, read_only);
                    through(&mut router, &adapter, context, order, &call).await
                }
                _ => Err(Failed::NotConnected),
            }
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

impl LiveOrders for LiveWriter {
    fn place(&self, write: &LiveWrite<'_>, order: &OrderBody, last: Option<Decimal>) -> Response {
        let mut order = order.clone();
        // The door then cuts it to what is open.
        order.exit_only |= write.reduces;
        let signed = Order::Place(place_payload(&order));
        let priced = Priced {
            exchange: &order.exchange,
            symbol: &order.symbol,
            last,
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
            Err(failed) => answer(&failed, signed.action(), write.selector),
        }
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
            Ok(_) => Response::new(
                StatusCode::OK,
                json!({
                    "status": "success",
                    "order_id": order_id,
                    "order_outcome": "cancel_requested",
                    "reason": "awaiting_confirmation",
                    "message": "Cancellation requested",
                    "cancel_confirmed": false,
                }),
            ),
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
}
