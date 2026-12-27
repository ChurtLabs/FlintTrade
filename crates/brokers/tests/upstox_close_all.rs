//! The kill switch's cancel and close over the Upstox adapter, against an
//! account that behaves like Upstox's: it splits an order at the freeze
//! quantity, fills market orders, and may answer late, show fills late or
//! refuse. Nothing reaches a network.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use flinttrade_brokers::AccessToken;
use flinttrade_brokers::emergency::{
    EmergencyDispatcher, EmergencyEnv, EmergencyTarget, Readiness, activate_kill_switch,
};
use flinttrade_brokers::live::LiveBand;
use flinttrade_brokers::router::{AccountAcls, WriteLatches, WriteRouter};
use flinttrade_brokers::transport::{Method, Request, Response, Transport, TransportError};
use flinttrade_brokers::upstox::{InstrumentResolver, UpstoxAdapter, UpstoxSession};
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
    /// The exchange refuses it.
    Refused,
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
    /// A cancel is refused.
    cancels_refused: Cell<bool>,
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
                Fills::FirstPiece => ("cancelled", 0),
                Fills::Refused => ("rejected", 0),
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

    fn answer(&self, request: &Request) -> Result<(u16, Value), TransportError> {
        let success = |data: Value| Ok((200, json!({"status": "success", "data": data})));
        let body = request
            .body
            .as_deref()
            .map(|body| serde_json::from_str::<Value>(body).unwrap());
        match (request.method, request.path) {
            (Method::Get, "/v2/order/retrieve-all") => success(
                self.orders
                    .borrow()
                    .iter()
                    .filter(|order| !self.exits_hidden.get() || order.tag.is_empty())
                    .map(|order| {
                        json!({
                            "order_id": order.id, "instrument_token": order.token,
                            "trading_symbol": "SYMBOL", "product": order.product,
                            "transaction_type": if order.buys { "BUY" } else { "SELL" },
                            "order_type": "MARKET", "quantity": order.quantity,
                            "filled_quantity": order.filled,
                            "status": order.status, "tag": order.tag,
                        })
                    })
                    .collect(),
            ),
            (Method::Get, "/v3/order/gtt") => success(
                self.gtt
                    .borrow()
                    .iter()
                    .map(|id| json!({"gtt_order_id": id}))
                    .collect(),
            ),
            (Method::Get, "/v2/portfolio/short-term-positions") => {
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
                success(
                    held.iter()
                        .map(|((token, product), held)| {
                            json!({
                                "instrument_token": token, "trading_symbol": token,
                                "product": product, "quantity": held.net(),
                                "overnight_quantity": held.overnight,
                                "day_buy_quantity": held.bought,
                                "day_sell_quantity": held.sold,
                            })
                        })
                        .collect(),
                )
            }
            (Method::Delete, "/v3/order/cancel") => {
                if self.cancels_refused.get() {
                    return Ok((400, json!({"status": "error", "errors": []})));
                }
                let id = &request.query[0].1;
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
                let ids = self.place(&body.unwrap());
                if self.lose_next.replace(false) {
                    return Err(TransportError::Failed);
                }
                success(json!({"order_ids": ids}))
            }
            (Method::Post, "/v2/order/positions/exit") => {
                assert_eq!(request.query, [("segment", "MCX_FO".to_owned())]);
                for ((token, _), held) in self.held.borrow_mut().iter_mut() {
                    if token.starts_with("MCX_FO|") {
                        *held = Held::default();
                    }
                }
                Ok((
                    200,
                    json!({
                        "status": "success", "data": {"order_ids": ["M1"]},
                        "errors": null,
                        "summary": {"total": 1, "success": 1, "error": 0},
                    }),
                ))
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
    close(account, false)
}

/// The kill switch, after the daily loss limit when `after_loss_limit`.
fn close(account: &Account, after_loss_limit: bool) -> DispatchResult {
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
    let mut dispatcher = EmergencyDispatcher::default();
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
        Some(&mut dispatcher),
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
    let result = close(&account, true);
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
    account.cancels_refused.set(true);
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
