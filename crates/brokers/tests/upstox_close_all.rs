//! The kill switch's cancel and close over the Upstox adapter, against an
//! account that behaves like Upstox's: it splits an order at the freeze
//! quantity, fills market orders, and may answer late, show fills late or
//! refuse. Nothing reaches a network.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use flinttrade_brokers::emergency::{
    EmergencyDispatcher, EmergencyEnv, EmergencyTarget, Readiness, activate_kill_switch,
};
use flinttrade_brokers::live::LiveBand;
use flinttrade_brokers::router::{AccountAcls, WriteLatches, WriteRouter};
use flinttrade_brokers::transport::{Method, Request, Response, Transport, TransportError};
use flinttrade_brokers::upstox::{InstrumentResolver, UpstoxAdapter, UpstoxSession};
use flinttrade_brokers::{AccessToken, Broker as _};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::safety::algo_tag::{AlgoTagConfig, AlgoTagGuard};
use flinttrade_core::safety::emergency::{DispatchResult, MTM_EMERGENCY_POLICY};
use flinttrade_core::safety::gate::{ActorType, GateSecret, Mode, RequestIdentity};
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_core::safety::mtm::MtmLatches;
use flinttrade_core::safety::rate::OrderRateLimiter;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use time::macros::{date, time};

fn run<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("a fake future waited"),
    }
}

const NIFTY_CALL: &str = "NSE_FO|1";
const NIFTY_PUT: &str = "NSE_FO|2";
const SHARE: &str = "NSE_EQ|INE000A01011";
const CRUDE: &str = "MCX_FO|9";
const DOLLAR: &str = "NCD_FO|7";

#[derive(Debug, Clone)]
struct Order {
    id: String,
    token: String,
    product: String,
    buys: bool,
    quantity: i64,
    filled: i64,
    status: &'static str,
    tag: String,
}

#[derive(Debug, Clone, Default)]
struct Held {
    overnight: i64,
    bought: i64,
    sold: i64,
}

impl Held {
    const fn net(&self) -> i64 {
        self.overnight + self.bought - self.sold
    }
}

/// How the account answers an exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Fills {
    #[default]
    AtOnce,
    /// Only the first piece fills; the others are cancelled.
    FirstPiece,
    /// Only the first piece fills; the others are refused.
    FirstPieceRestRefused,
    /// The first piece fills; the others rest until `slow` runs out.
    Slowly,
    /// The exchange refuses it.
    Refused,
}

/// How the account answers an exit-all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sweep {
    /// Refused whole: too many positions, or the market is closed.
    Refused,
    /// One position is closed and one is not.
    Partly,
}

#[derive(Default)]
struct Account {
    orders: RefCell<Vec<Order>>,
    gtt: RefCell<Vec<String>>,
    held: RefCell<BTreeMap<(String, String), Held>>,
    sent: RefCell<Vec<Request>>,
    fills: RefCell<BTreeMap<String, Fills>>,
    /// Reads of the positions that still show them as they were before the
    /// last fills.
    late_reads: Cell<u32>,
    before: RefCell<Option<BTreeMap<(String, String), Held>>>,
    /// The next exit is placed but its answer is lost.
    lose_next: Cell<bool>,
    /// The book does not show our exits.
    exits_hidden: Cell<bool>,
    /// Reads of the positions that fail.
    failed_reads: Cell<u32>,
    /// Cancels that are refused.
    cancels_refused: Cell<u32>,
    /// A refused cancel is refused because the order has just filled.
    fills_on_cancel: Cell<bool>,
    /// Statuses the next exits are refused with, before one is placed.
    place_refusals: RefCell<VecDeque<u16>>,
    /// Looks at the order book that show only the first piece of an exit.
    pieces_hidden: Cell<u32>,
    /// Looks at the order book before the resting pieces fill.
    slow: Cell<u32>,
    /// The resting pieces fill just after the next look at the order book
    /// that shows them.
    fills_between_reads: Cell<bool>,
    /// How the next exit-alls of the commodity segment go.
    sweeps: RefCell<VecDeque<Sweep>>,
    /// Rows nothing can be read from, about orders and positions that are
    /// finished.
    junk: Cell<bool>,
    /// The margin-trading positions cannot be read.
    mtf_unread: Cell<bool>,
    /// Reads of the resting triggers that fail.
    gtt_unread: Cell<u32>,
    millis: Cell<u64>,
}

/// The most units of one exchange order.
const FREEZE: i64 = 1_800;

impl Account {
    fn holding(self, token: &str, product: &str, net: i64) -> Self {
        self.held.borrow_mut().insert(
            (token.to_owned(), product.to_owned()),
            Held {
                overnight: net,
                ..Held::default()
            },
        );
        self
    }

    fn resting(self, id: &str, token: &str) -> Self {
        self.orders.borrow_mut().push(Order {
            id: id.to_owned(),
            token: token.to_owned(),
            product: "D".to_owned(),
            buys: true,
            quantity: 75,
            filled: 0,
            status: "open",
            tag: String::new(),
        });
        self
    }

    fn net(&self, token: &str) -> i64 {
        self.held
            .borrow()
            .iter()
            .filter(|((held, _), _)| held == token)
            .map(|(_, held)| held.net())
            .sum()
    }

    fn placed(&self) -> Vec<(String, String, i64)> {
        self.sent
            .borrow()
            .iter()
            .filter(|request| request.path == "/v3/order/place")
            .map(|request| {
                let body: Value = serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
                (
                    body["instrument_token"].as_str().unwrap().to_owned(),
                    body["transaction_type"].as_str().unwrap().to_owned(),
                    body["quantity"].as_i64().unwrap(),
                )
            })
            .collect()
    }

    fn fill(&self, token: &str, product: &str, buys: bool, units: i64) {
        let mut held = self.held.borrow_mut();
        let row = held
            .entry((token.to_owned(), product.to_owned()))
            .or_default();
        if buys {
            row.bought += units;
        } else {
            row.sold += units;
        }
    }

    fn place(&self, body: &Value) -> Vec<String> {
        assert_eq!(body["slice"], true);
        assert_eq!(body["order_type"], "MARKET");
        let token = body["instrument_token"].as_str().unwrap();
        let product = body["product"].as_str().unwrap();
        let buys = body["transaction_type"] == "BUY";
        let fills = self.fills.borrow().get(token).copied().unwrap_or_default();
        let mut left = body["quantity"].as_i64().unwrap();
        *self.before.borrow_mut() = Some(self.held.borrow().clone());
        let mut ids = Vec::new();
        while left > 0 {
            let quantity = left.min(FREEZE);
            left -= quantity;
            let id = format!("X{}", self.orders.borrow().len());
            let (status, filled) = match fills {
                Fills::AtOnce => ("complete", quantity),
                Fills::FirstPiece if ids.is_empty() => ("complete", quantity),
                Fills::FirstPieceRestRefused | Fills::Slowly if ids.is_empty() => {
                    ("complete", quantity)
                }
                Fills::FirstPiece => ("cancelled", 0),
                Fills::Slowly => ("open", 0),
                Fills::FirstPieceRestRefused | Fills::Refused => ("rejected", 0),
            };
            self.fill(token, product, buys, filled);
            self.orders.borrow_mut().push(Order {
                id: id.clone(),
                token: token.to_owned(),
                product: product.to_owned(),
                buys,
                quantity,
                filled,
                status,
                tag: body["tag"].as_str().unwrap().to_owned(),
            });
            ids.push(id);
        }
        ids
    }

    /// The resting pieces of our exits fill.
    fn fill_resting(&self) {
        for order in self.orders.borrow_mut().iter_mut() {
            if order.status == "open" && !order.tag.is_empty() {
                self.fill(
                    &order.token,
                    &order.product,
                    order.buys,
                    order.quantity - order.filled,
                );
                order.filled = order.quantity;
                order.status = "complete";
            }
        }
    }

    fn sweep(&self, segment: &str) -> (u16, Value) {
        let next = self.sweeps.borrow_mut().pop_front();
        if next == Some(Sweep::Refused) {
            return (
                400,
                json!({"status": "error", "errors": [{"errorCode": "UDAPI1112"}]}),
            );
        }
        let mut ids = Vec::new();
        for ((token, product), held) in self.held.borrow_mut().iter_mut() {
            let net = held.net();
            if !token.starts_with(segment) || net == 0 || (next.is_some() && !ids.is_empty()) {
                continue;
            }
            let id = format!("M{}", self.orders.borrow().len());
            self.orders.borrow_mut().push(Order {
                id: id.clone(),
                token: token.clone(),
                product: product.clone(),
                buys: net < 0,
                quantity: net.abs(),
                filled: net.abs(),
                status: "complete",
                tag: String::new(),
            });
            if net < 0 {
                held.bought -= net;
            } else {
                held.sold += net;
            }
            ids.push(id);
        }
        let (status, failed) = if next.is_some() {
            ("partial_success", 1)
        } else {
            ("success", 0)
        };
        let errors: Vec<Value> = (0..failed)
            .map(|_| json!({"errorCode": "UDAPI1000"}))
            .collect();
        (
            if failed == 0 { 200 } else { 207 },
            json!({
                "status": status, "data": {"order_ids": ids}, "errors": errors,
                "summary": {"total": ids.len() + failed, "success": ids.len(), "error": failed},
            }),
        )
    }

    fn answer(&self, request: &Request) -> Result<(u16, Value), TransportError> {
        let success = |data: Value| Ok((200, json!({"status": "success", "data": data})));
        let body = request
            .body
            .as_deref()
            .map(|body| serde_json::from_str::<Value>(body).unwrap());
        match (request.method, request.path) {
            (Method::Get, "/v2/order/retrieve-all") => {
                match self.slow.get() {
                    0 => {}
                    1 => {
                        self.slow.set(0);
                        self.fill_resting();
                    }
                    looks => self.slow.set(looks - 1),
                }
                let hidden = self.pieces_hidden.get();
                let mut exits = 0;
                let mut rows: Vec<Value> = Vec::new();
                for order in self.orders.borrow().iter() {
                    if !order.tag.is_empty() {
                        exits += 1;
                        if self.exits_hidden.get() || (hidden > 0 && exits > 1) {
                            continue;
                        }
                    }
                    rows.push(json!({
                        "order_id": order.id, "instrument_token": order.token,
                        "trading_symbol": "SYMBOL", "product": order.product,
                        "transaction_type": if order.buys { "BUY" } else { "SELL" },
                        "order_type": "MARKET", "quantity": order.quantity,
                        "filled_quantity": order.filled,
                        "status": order.status, "tag": order.tag,
                    }));
                }
                if exits > 1 && hidden > 0 {
                    self.pieces_hidden.set(hidden - 1);
                }
                if exits > 0 && self.fills_between_reads.replace(false) {
                    self.fill_resting();
                }
                if self.junk.get() {
                    rows.push(json!({
                        "order_id": "J1", "status": "rejected", "quantity": 5,
                        "filled_quantity": 0,
                    }));
                }
                success(rows.into())
            }
            (Method::Get, "/v3/order/gtt") if self.gtt_unread.get() > 0 => {
                self.gtt_unread.set(self.gtt_unread.get() - 1);
                Ok((400, json!({"status": "error", "errors": []})))
            }
            (Method::Get, "/v3/order/gtt") => success(
                self.gtt
                    .borrow()
                    .iter()
                    .map(|id| json!({"gtt_order_id": id}))
                    .collect(),
            ),
            (
                Method::Get,
                path @ ("/v2/portfolio/short-term-positions" | "/v3/portfolio/mtf-positions"),
            ) => {
                let mtf = path.contains("mtf");
                if mtf && self.mtf_unread.get() {
                    return Ok((400, json!({"status": "error", "errors": []})));
                }
                let failed = self.failed_reads.get();
                if failed > 0 {
                    self.failed_reads.set(failed - 1);
                    return Ok((503, json!({"status": "error", "errors": []})));
                }
                let late = self.late_reads.get();
                let before = self.before.borrow();
                let held = if late > 0 && before.is_some() {
                    self.late_reads.set(late - 1);
                    before.clone().unwrap()
                } else {
                    self.held.borrow().clone()
                };
                let junk = (self.junk.get() && !mtf).then(|| json!({"quantity": 0}));
                success(
                    held.iter()
                        .filter(|((_, product), _)| (product == "MTF") == mtf)
                        .map(|((token, product), held)| {
                            json!({
                                "instrument_token": token, "trading_symbol": token,
                                "product": product, "quantity": held.net(),
                                "overnight_quantity": held.overnight,
                                "day_buy_quantity": held.bought,
                                "day_sell_quantity": held.sold,
                            })
                        })
                        .chain(junk)
                        .collect(),
                )
            }
            (Method::Delete, "/v3/order/cancel") => {
                let id = &request.query[0].1;
                let refused = self.cancels_refused.get();
                if refused > 0 {
                    self.cancels_refused.set(refused - 1);
                    if self.fills_on_cancel.replace(false) {
                        *self.before.borrow_mut() = Some(self.held.borrow().clone());
                        let mut orders = self.orders.borrow_mut();
                        let order = orders.iter_mut().find(|order| order.id == *id).unwrap();
                        order.filled = order.quantity;
                        order.status = "complete";
                        self.fill(&order.token, &order.product, order.buys, order.quantity);
                    }
                    return Ok((400, json!({"status": "error", "errors": []})));
                }
                for order in self.orders.borrow_mut().iter_mut() {
                    if order.id == *id {
                        order.status = "cancelled";
                    }
                }
                success(json!({"order_id": id}))
            }
            (Method::Delete, "/v3/order/gtt/cancel") => {
                let id = body.unwrap()["gtt_order_id"].as_str().unwrap().to_owned();
                self.gtt.borrow_mut().retain(|held| *held != id);
                success(json!({"gtt_order_ids": [id]}))
            }
            (Method::Post, "/v3/order/place") => {
                if let Some(status) = self.place_refusals.borrow_mut().pop_front() {
                    return Ok((status, json!({"status": "error", "errors": []})));
                }
                let ids = self.place(&body.unwrap());
                if self.lose_next.replace(false) {
                    return Err(TransportError::Failed);
                }
                success(json!({"order_ids": ids}))
            }
            (Method::Post, "/v2/order/positions/exit") => {
                let [("segment", segment)] = request.query.as_slice() else {
                    panic!("{:?}", request.query)
                };
                assert!(["MCX_FO", "NCD_FO"].contains(&segment.as_str()));
                Ok(self.sweep(segment))
            }
            (method, path) => panic!("{method:?} {path}"),
        }
    }
}

impl Transport for &Account {
    async fn send(&self, _: &AccessToken, request: &Request) -> Result<Response, TransportError> {
        self.sent.borrow_mut().push(request.clone());
        let (status, body) = self.answer(request)?;
        Ok(Response {
            status,
            reason: String::new(),
            body: body.to_string(),
        })
    }
}

struct NoKeys;

impl InstrumentResolver for NoKeys {
    fn instrument_key(&self, _: &str, _: &str) -> Option<String> {
        None
    }
}

/// Presses the kill switch on the account. The clock moves only when the
/// dispatch waits.
fn close_everything(account: &Account) -> DispatchResult {
    close(account, &mut EmergencyDispatcher::default(), false)
}

/// The kill switch, after the daily loss limit when `after_loss_limit`.
fn close(
    account: &Account,
    dispatcher: &mut EmergencyDispatcher,
    after_loss_limit: bool,
) -> DispatchResult {
    let session = UpstoxSession::new(AccessToken::new("made-up-token".to_owned()), false);
    let adapter = UpstoxAdapter::new(account, NoKeys, session);
    let secret = GateSecret::new(&[9; 32]).unwrap();
    let mut acls = AccountAcls::new();
    acls.set("upstox", "A1", ["operator"]);
    let mut seed = 0_u16;
    let mut bytes = || {
        seed += 1;
        let mut bytes = [0; 18];
        bytes[..2].copy_from_slice(&seed.to_be_bytes());
        bytes
    };
    let clock = || {
        let millis = account.millis.get();
        let now = IstDateTime::from_offset(
            IstDateTime::new(date!(2026 - 12 - 28), time!(11:00)).as_offset()
                + time::Duration::milliseconds(i64::try_from(millis).unwrap()),
        );
        (now, Decimal::new(i64::try_from(millis).unwrap(), 3))
    };
    let mut env = EmergencyEnv {
        secret: &secret,
        backend_incarnation: Some("backend-1"),
        clock: &clock,
        pause: &|wait: Duration| {
            let millis = u64::try_from(wait.as_millis()).unwrap();
            account.millis.set(account.millis.get() + millis);
            Box::pin(std::future::ready(()))
        },
        acls: &acls,
        gate_bytes: &mut bytes,
    };
    let target = EmergencyTarget {
        request: RequestIdentity {
            jti: "jti-op".to_owned(),
            actor_type: ActorType::Human,
            actor_id: "operator".to_owned(),
            mode: Mode::Live,
            intent_source: None,
            external_nonce_hash: None,
        },
        adapter_id: "upstox".to_owned(),
        account_id: "A1".to_owned(),
    };
    let mut router = WriteRouter::new(
        AlgoTagGuard::new(Vec::<(String, AlgoTagConfig)>::new()),
        OrderRateLimiter::new(Vec::<(String, Option<Decimal>)>::new()),
        LiveBand::l1_default(),
    );
    if after_loss_limit {
        run(dispatcher.dispatch_target(
            &mut router,
            &adapter,
            MTM_EMERGENCY_POLICY,
            &target,
            "loss",
            WriteLatches {
                kill_switch: &KillSwitch::new(),
                mtm: &MtmLatches::new(),
            },
            &mut env,
        ));
    }
    run(activate_kill_switch(
        &mut KillSwitch::new(),
        &MtmLatches::new(),
        "stop",
        Readiness {
            journal_ready: true,
            writes_drained: true,
        },
        Some(dispatcher),
        &mut router,
        &[(target, &adapter)],
        &mut env,
    ))
    .1
}

fn owned(rows: &[(&str, &str, i64)]) -> Vec<(String, String, i64)> {
    rows.iter()
        .map(|(token, side, units)| ((*token).to_owned(), (*side).to_owned(), *units))
        .collect()
}

#[test]
fn it_cancels_what_rests_then_buys_back_shorts_then_sells_longs() {
    let account = Account::default()
        .holding(NIFTY_CALL, "D", 150)
        .holding(NIFTY_PUT, "D", -75)
        .holding(SHARE, "I", 10)
        .resting("R1", NIFTY_CALL)
        .resting("R2", SHARE);
    account
        .gtt
        .borrow_mut()
        .push("GTT-C25010100000001".to_owned());
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(
        account.placed(),
        owned(&[
            (NIFTY_PUT, "BUY", 75),
            (SHARE, "SELL", 10),
            (NIFTY_CALL, "SELL", 150)
        ])
    );
    assert!(account.gtt.borrow().is_empty());
    let writes: Vec<&str> = account
        .sent
        .borrow()
        .iter()
        .filter(|request| request.method != Method::Get)
        .map(|request| request.path)
        .collect();
    assert_eq!(writes.iter().filter(|p| p.contains("cancel")).count(), 3);
    assert!(writes[..3].iter().all(|path| path.contains("cancel")));
}

#[test]
fn a_position_over_the_freeze_is_closed_in_pieces_until_none_is_left() {
    let account = Account::default().holding(NIFTY_CALL, "D", 4_500);
    account
        .fills
        .borrow_mut()
        .insert(NIFTY_CALL.to_owned(), Fills::FirstPiece);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(account.net(NIFTY_CALL), 0);
    // What the first pieces left is asked for again, never more.
    assert_eq!(
        account.placed(),
        owned(&[
            (NIFTY_CALL, "SELL", 4_500),
            (NIFTY_CALL, "SELL", 2_700),
            (NIFTY_CALL, "SELL", 900)
        ])
    );
}

#[test]
fn a_fill_the_positions_do_not_show_yet_is_not_closed_twice() {
    let account = Account::default().holding(NIFTY_CALL, "D", 4_500);
    // The look before the write, then five reads after it.
    account.late_reads.set(5);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(account.placed(), owned(&[(NIFTY_CALL, "SELL", 4_500)]));
    assert_eq!(account.net(NIFTY_CALL), 0);
}

#[test]
fn an_exit_whose_answer_is_lost_is_not_sent_again() {
    let account = Account::default().holding(NIFTY_CALL, "D", 150);
    account.lose_next.set(true);
    account.late_reads.set(4);
    let result = close_everything(&account);
    assert_eq!(account.placed(), owned(&[(NIFTY_CALL, "SELL", 150)]));
    assert_eq!(account.net(NIFTY_CALL), 0);
    assert!(result.complete(), "{:?}", result.failure_codes());
}

#[test]
fn the_kill_switch_waits_for_an_exit_the_loss_limit_sent() {
    let account = Account::default().holding(NIFTY_CALL, "D", 150);
    account.lose_next.set(true);
    account.exits_hidden.set(true);
    account.late_reads.set(10_000);
    let result = close(&account, &mut EmergencyDispatcher::default(), true);
    assert!(!result.complete());
    assert_eq!(account.placed(), owned(&[(NIFTY_CALL, "SELL", 150)]));
}

#[test]
fn a_read_that_fails_is_tried_again() {
    let account = Account::default().holding(NIFTY_CALL, "D", 150);
    account.failed_reads.set(2);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(account.net(NIFTY_CALL), 0);

    let account = Account::default().holding(NIFTY_CALL, "D", 150);
    account.failed_reads.set(u32::MAX);
    assert!(!close_everything(&account).complete());
    assert!(account.placed().is_empty());
}

#[test]
fn an_exit_refused_three_times_is_left_and_the_others_are_closed() {
    let account = Account::default()
        .holding(NIFTY_CALL, "D", -75)
        .holding(NIFTY_PUT, "D", 75);
    account
        .fills
        .borrow_mut()
        .insert(NIFTY_CALL.to_owned(), Fills::Refused);
    let result = close_everything(&account);
    assert!(!result.complete());
    assert_eq!(account.net(NIFTY_PUT), 0);
    assert_eq!(account.net(NIFTY_CALL), -75);
    let refused = account
        .placed()
        .iter()
        .filter(|(token, ..)| token == NIFTY_CALL)
        .count();
    assert_eq!(refused, 3);
}

#[test]
fn a_cancel_that_is_refused_keeps_only_its_own_contract_open() {
    let account = Account::default()
        .holding(NIFTY_CALL, "D", 75)
        .holding(NIFTY_PUT, "D", 75)
        .resting("R1", NIFTY_CALL);
    account.cancels_refused.set(u32::MAX);
    let result = close_everything(&account);
    assert!(!result.complete());
    assert_eq!(account.placed(), owned(&[(NIFTY_PUT, "SELL", 75)]));
}

#[test]
fn shares_sold_from_holdings_are_not_bought_back() {
    let account = Account::default().holding(SHARE, "D", -10);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert!(account.placed().is_empty());
}

#[test]
fn a_commodity_position_is_closed_by_upstoxs_own_exit() {
    let account = Account::default()
        .holding(CRUDE, "D", 1)
        .holding(NIFTY_CALL, "D", 75);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(account.placed(), owned(&[(NIFTY_CALL, "SELL", 75)]));
    let sweeps = account
        .sent
        .borrow()
        .iter()
        .filter(|request| request.path == "/v2/order/positions/exit")
        .count();
    assert_eq!(sweeps, 1);
}

#[test]
fn more_than_ten_writes_wait_for_the_next_second() {
    let mut account = Account::default().holding(NIFTY_CALL, "D", 75);
    for i in 0..25 {
        account = account.resting(&format!("R{i}"), NIFTY_PUT);
    }
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(account.net(NIFTY_CALL), 0);
    assert!(account.millis.get() >= 2_000, "{}", account.millis.get());
}

fn sweeps(account: &Account) -> usize {
    let sent = account.sent.borrow();
    sent.iter()
        .filter(|request| request.path == "/v2/order/positions/exit")
        .count()
}

fn fills(account: &Account, token: &str, how: Fills) {
    account.fills.borrow_mut().insert(token.to_owned(), how);
}

#[test]
fn a_split_exit_waits_until_the_book_shows_every_piece() {
    for lost in [false, true] {
        let account = Account::default().holding(NIFTY_CALL, "D", 4_500);
        fills(&account, NIFTY_CALL, Fills::Slowly);
        account.pieces_hidden.set(3);
        account.slow.set(8);
        account.lose_next.set(lost);
        let result = close_everything(&account);
        assert!(result.complete(), "{:?}", result.failure_codes());
        assert_eq!(account.placed(), owned(&[(NIFTY_CALL, "SELL", 4_500)]));
        assert_eq!(account.net(NIFTY_CALL), 0);
    }
}

#[test]
fn a_position_from_an_order_that_just_filled_is_closed_too() {
    let account = Account::default().resting("R1", NIFTY_CALL);
    account.cancels_refused.set(1);
    account.fills_on_cancel.set(true);
    account.late_reads.set(6);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(account.placed(), owned(&[(NIFTY_CALL, "SELL", 75)]));
    assert_eq!(account.net(NIFTY_CALL), 0);
}

#[test]
fn an_exit_upstox_refuses_outright_is_sent_again_three_times_at_most() {
    let account = Account::default().holding(NIFTY_CALL, "D", 75);
    account.place_refusals.borrow_mut().push_back(400);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(account.placed().len(), 2);

    let account = Account::default().holding(NIFTY_CALL, "D", 75);
    account.place_refusals.borrow_mut().extend([400; 9]);
    assert!(!close_everything(&account).complete());
    assert_eq!(account.placed().len(), 3);
    // Not all in the same second.
    assert!(account.millis.get() >= 2_000, "{}", account.millis.get());
}

#[test]
fn an_exit_over_upstoxs_rate_waits_and_one_with_no_clear_answer_is_never_repeated() {
    let account = Account::default().holding(NIFTY_CALL, "D", 75);
    account.place_refusals.borrow_mut().extend([429; 4]);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert!(account.millis.get() >= 4_000, "{}", account.millis.get());

    let account = Account::default().holding(NIFTY_CALL, "D", 75);
    account.place_refusals.borrow_mut().push_back(503);
    assert!(!close_everything(&account).complete());
    assert_eq!(account.placed().len(), 1);
}

#[test]
fn a_cancel_refused_once_is_tried_again() {
    let account = Account::default()
        .holding(NIFTY_CALL, "D", 75)
        .resting("R1", NIFTY_CALL);
    account.cancels_refused.set(1);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(account.net(NIFTY_CALL), 0);
}

#[test]
fn yesterdays_unanswered_exit_does_not_hold_todays_position() {
    let account = Account::default().holding(NIFTY_CALL, "D", 75);
    account.place_refusals.borrow_mut().push_back(503);
    let mut dispatcher = EmergencyDispatcher::default();
    assert!(!close(&account, &mut dispatcher, false).complete());
    assert!(!close(&account, &mut dispatcher, false).complete());
    assert_eq!(account.placed().len(), 1);
    account.millis.set(account.millis.get() + 86_400_000);
    let result = close(&account, &mut dispatcher, false);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(account.net(NIFTY_CALL), 0);
}

#[test]
fn a_second_press_tries_a_refused_exit_again() {
    let account = Account::default().holding(NIFTY_CALL, "D", 75);
    fills(&account, NIFTY_CALL, Fills::Refused);
    let mut dispatcher = EmergencyDispatcher::default();
    assert!(!close(&account, &mut dispatcher, false).complete());
    fills(&account, NIFTY_CALL, Fills::AtOnce);
    let result = close(&account, &mut dispatcher, false);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(account.net(NIFTY_CALL), 0);
}

#[test]
fn an_exit_that_filled_in_part_does_not_count_as_refused() {
    let account = Account::default().holding(NIFTY_CALL, "D", 8_000);
    fills(&account, NIFTY_CALL, Fills::FirstPieceRestRefused);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(account.net(NIFTY_CALL), 0);
    assert_eq!(account.placed().len(), 5);
}

#[test]
fn a_filling_exit_is_not_cancelled() {
    let account = Account::default().holding(NIFTY_CALL, "D", 4_500);
    fills(&account, NIFTY_CALL, Fills::Slowly);
    account.fills_between_reads.set(true);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(account.placed(), owned(&[(NIFTY_CALL, "SELL", 4_500)]));
    let sent = account.sent.borrow();
    assert!(!sent.iter().any(|request| request.path.contains("cancel")));
}

#[test]
fn commodities_are_swept_again_after_a_refusal_or_a_part() {
    for how in [Sweep::Refused, Sweep::Partly] {
        let account = Account::default()
            .holding(CRUDE, "D", 1)
            .holding("MCX_FO|10", "D", -2);
        account.sweeps.borrow_mut().push_back(how);
        let result = close_everything(&account);
        assert!(result.complete(), "{how:?} {:?}", result.failure_codes());
        assert_eq!(sweeps(&account), 2);
    }
    // More positions than Upstox closes at once: it is said, not hidden.
    let account = Account::default().holding(CRUDE, "D", 1);
    account.sweeps.borrow_mut().extend([Sweep::Refused; 9]);
    assert!(!close_everything(&account).complete());
    assert_eq!(sweeps(&account), 3);
}

#[test]
fn currency_positions_are_closed_with_no_quantity_from_us() {
    let account = Account::default()
        .holding(DOLLAR, "D", 1000)
        .holding(CRUDE, "D", 1);
    assert!(close_everything(&account).complete());
    // One for each segment, and no order that names units.
    assert_eq!(sweeps(&account), 2);
}

#[test]
fn commodities_are_not_swept_while_an_order_rests() {
    let account = Account::default()
        .holding(CRUDE, "D", 1)
        .resting("R1", CRUDE);
    account.cancels_refused.set(u32::MAX);
    assert!(!close_everything(&account).complete());
    assert_eq!(sweeps(&account), 0);
}

#[test]
fn margin_trading_positions_are_closed_and_their_sales_are_not_bought_back() {
    let account = Account::default().holding(SHARE, "MTF", 10);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(account.placed(), owned(&[(SHARE, "SELL", 10)]));

    let account = Account::default().holding(SHARE, "MTF", -10);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert!(account.placed().is_empty());

    // Unread, they may be open: the rest is closed and it is said.
    let account = Account::default().holding(NIFTY_CALL, "D", 75);
    account.mtf_unread.set(true);
    assert!(!close_everything(&account).complete());
    assert_eq!(account.net(NIFTY_CALL), 0);
}

/// Names every share [`SHARE`].
struct OneKey;

impl InstrumentResolver for OneKey {
    fn instrument_key(&self, _symbol: &str, _exchange: &str) -> Option<String> {
        Some(SHARE.to_owned())
    }
}

#[test]
fn an_exit_of_funded_shares_finds_them() {
    let account = Account::default()
        .holding(SHARE, "MTF", 10)
        .holding(SHARE, "D", 3);
    let session = UpstoxSession::new(AccessToken::new("made-up-token".to_owned()), false);
    let adapter = UpstoxAdapter::new(&account, OneKey, session);
    let net = |product| run(adapter.net_position("RELIANCE", "NSE", product));
    assert_eq!(net("MTF"), Ok(10));
    assert_eq!(net("mtf"), Ok(10));
    assert_eq!(net("CNC"), Ok(3));
    account.mtf_unread.set(true);
    assert!(net("MTF").is_err(), "not nothing");
}

#[test]
fn a_row_about_nothing_open_does_not_stop_the_close() {
    let account = Account::default().holding(NIFTY_CALL, "D", 75);
    account.junk.set(true);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(account.net(NIFTY_CALL), 0);

    let account = Account::default().holding(NIFTY_CALL, "D", 75);
    account.failed_reads.set(12);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
}

#[test]
fn triggers_that_cannot_be_read_do_not_hold_back_the_close() {
    let trigger = || "GTT-C25010100000001".to_owned();
    let account = Account::default()
        .holding(NIFTY_CALL, "D", 75)
        .resting("R1", SHARE);
    account.gtt.borrow_mut().push(trigger());
    account.gtt_unread.set(u32::MAX);
    // One may still be waiting, so it is not called finished.
    assert!(!close_everything(&account).complete());
    assert_eq!(account.net(NIFTY_CALL), 0);
    assert!(account.orders.borrow().iter().all(|o| o.status != "open"));

    // One failed read is only asked again: the triggers go first.
    let account = Account::default().holding(NIFTY_CALL, "D", 75);
    account.gtt.borrow_mut().push(trigger());
    account.gtt_unread.set(1);
    let result = close_everything(&account);
    assert!(result.complete(), "{:?}", result.failure_codes());
    let sent = account.sent.borrow();
    let first = sent.iter().find(|request| request.method != Method::Get);
    assert_eq!(
        first.map(|request| request.path),
        Some("/v3/order/gtt/cancel")
    );
}
