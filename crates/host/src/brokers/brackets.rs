//! A Live bracket: an entry whose stop or target FlintTrade sends as the
//! entry fills.
//!
//! [`Brackets`] sits in front of the sender of Live orders and keeps the exit
//! of each bracket. An exit sent beside its entry could fill first and open a
//! position the other way, so [`Brackets::round`] reads the orders at the
//! broker every [`EVERY`] and sends an exit for what has filled and no more:
//!
//! - An exit only ever closes. It is never for more than the position still
//!   open, less what other exits already wait to close.
//! - The bracket is kept in `live_attempts.sqlite` before its entry goes, and
//!   before each exit, so a restart goes on with it.
//! - An order nobody knows the outcome of is never sent again, one that a
//!   crash cut off included. The person settles it, and the bracket goes on
//!   from what they said.
//! - An exit that did not go is tried again, waiting longer each time, and
//!   the bracket says what is still unprotected.
//! - When the price is already past the stop, the exit goes as the limit order
//!   the stop would have become.
//! - A bracket is done once its entry can fill no more and the broker has
//!   every exit. An earlier day's is over: its orders ended with that day.
//!
//! An exit rests at the exchange, so it works on when FlintTrade is closed;
//! an entry that fills while FlintTrade is closed has its exit sent at the
//! next start.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use flinttrade_brokers::router::KEPT_OPERATION;
use flinttrade_core::Decimal;
use flinttrade_core::accounts::book::OrderRow;
use flinttrade_core::accounts::today::is_working;
use flinttrade_core::brokers::OrderStatus;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::safety::gate::{ActorType, Mode, RequestIdentity};
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_engine::Response;
use flinttrade_engine::kept::{KeptOrder, WithEntry};
use flinttrade_engine::live::{LiveAccounts as _, LivePosition, OpenOrder, OrderBody};
use flinttrade_engine::live_orders::{LiveOrders, LiveWrite, Settle};
use flinttrade_store::emergency_journal::EmergencyJournal;
use flinttrade_store::live_attempts::{LiveAttemptsDb, LiveAttemptsError};
use http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::Date;

use super::live::LiveReads;

/// How often the entries are looked at while any bracket waits. One read of
/// the orders each time keeps well inside Upstox's 2,000 calls in 30 minutes.
pub const EVERY: Duration = Duration::from_secs(3);
/// The longest wait before an exit is tried again.
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// How long a position may take to show an entry's fill. After that, what is
/// not in it was closed some other way.
const FILL_SHOWS: Duration = Duration::from_secs(30);

/// The order that has gone to the broker without its answer being kept yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Sending {
    Entry,
    /// An exit for this many units.
    Exit(i64),
}

/// One exit the broker has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Sent {
    orders: Vec<String>,
    quantity: i64,
}

/// One bracket, as it is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Bracket {
    id: String,
    selector: String,
    /// The day it was placed; its orders last no longer.
    day: Date,
    /// Who placed it.
    by: String,
    session: String,
    symbol: String,
    exchange: String,
    /// The side of its exit.
    side: Side,
    product: Product,
    order_type: OrderType,
    price: Decimal,
    trigger_price: Decimal,
    strategy: String,
    /// Units of the entry.
    quantity: i64,
    /// The entry's order numbers, once the broker gave them.
    entry: Vec<String>,
    sending: Option<Sending>,
    exits: Vec<Sent>,
    /// Units filled that need no exit any more: closed some other way.
    closed: i64,
    /// Units of the entry filled when it was last read.
    filled: i64,
    /// Why the last exit did not go.
    trouble: Option<String>,
}

impl Bracket {
    /// Units that have an exit, or need none.
    fn covered(&self) -> i64 {
        let sent = self.exits.iter().map(|exit| exit.quantity);
        sent.fold(self.closed, i64::saturating_add)
    }

    fn unprotected(&self) -> i64 {
        self.filled.saturating_sub(self.covered()).max(0)
    }

    fn exit(&self, quantity: i64) -> OrderBody {
        OrderBody {
            symbol: self.symbol.clone(),
            exchange: self.exchange.clone(),
            side: self.side,
            quantity,
            product: self.product,
            order_type: self.order_type,
            price: self.price,
            trigger_price: self.trigger_price,
            validity: None,
            last_price: None,
            strategy: self.strategy.clone(),
            exit_only: true,
            instrument: None,
            note: String::new(),
            leverage: None,
            part: None,
        }
    }

    /// Whether the order with no clear answer is the one this waits for. No
    /// other can be placed on the account meanwhile, but FlintTrade may close
    /// the whole account, so it must be the same order too.
    fn waits_for(&self, asked: &Value) -> bool {
        let (side, quantity) = match self.sending {
            Some(Sending::Entry) => (self.side.opposite(), self.quantity),
            Some(Sending::Exit(quantity)) => (self.side, quantity),
            None => return false,
        };
        let orders = asked["orders"].as_array().map_or(&[][..], Vec::as_slice);
        let sum = orders.iter().try_fold(Decimal::ZERO, |sum, order| {
            let quantity: Decimal = serde_json::from_value(order["quantity"].clone()).ok()?;
            sum.checked_add(quantity)
        });
        asked["operation"]
            .as_str()
            .is_some_and(|verb| verb.starts_with("place_") && verb != KEPT_OPERATION)
            && sum == Some(Decimal::from(quantity))
            && orders
                .iter()
                .all(|order| order["symbol"] == *self.symbol && order["action"] == side.code())
    }

    fn told(&self) -> Value {
        let state = match self.sending {
            Some(_) => "unclear",
            None if self.unprotected() > 0 => "unprotected",
            None if self.filled < self.quantity => "waiting",
            None => "protected",
        };
        json!({
            "id": self.id,
            "symbol": self.symbol,
            "exchange": self.exchange,
            "product": self.product.code(),
            "exit_action": self.side.code(),
            "exit": if self.order_type == OrderType::Limit { "target" } else { "stop_loss" },
            "price": self.price,
            "trigger_price": self.trigger_price,
            "quantity": self.quantity,
            "filled": self.filled,
            "unprotected": self.unprotected(),
            "state": state,
            "code": self.trouble,
            "entry_order_ids": self.entry,
            "exit_order_ids": self.exits.iter().flat_map(|exit| &exit.orders).collect::<Vec<_>>(),
        })
    }
}

/// What is remembered of a bracket between two rounds.
#[derive(Debug, Clone, Copy, Default)]
struct Tries {
    failed: u32,
    /// When an exit may be sent again.
    next: Duration,
    /// Since when units have filled that no open position shows.
    missing: Option<Duration>,
}

/// Live orders, with the brackets' exits sent as their entries fill.
pub struct Brackets<T> {
    orders: T,
    reads: Arc<LiveReads>,
    journal: EmergencyJournal,
    kept: PathBuf,
    /// Held while an unclear order is settled, so that no round works on a
    /// bracket as it was before.
    keeping: Mutex<()>,
    tries: Mutex<HashMap<String, Tries>>,
}

impl<T> fmt::Debug for Brackets<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Brackets").finish_non_exhaustive()
    }
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

fn not_kept() -> Response {
    let mut answer = Response::coded(
        StatusCode::SERVICE_UNAVAILABLE,
        "bracket_not_kept",
        "Not sent. FlintTrade could not save the stop or target this order needs. Try again in a moment.",
    );
    answer.body["dispatch_outcome"] = json!("refused_before_dispatch");
    answer.body["retry_safe"] = json!(false);
    answer
}

/// The order numbers in a sender's answer.
fn numbers(answer: &Response) -> Vec<String> {
    let many = answer.body["order_ids"].as_array();
    let one = || answer.body["order_id"].as_str().map(str::to_owned);
    many.map_or_else(
        || one().into_iter().collect(),
        |ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        },
    )
}

fn unknown(answer: &Response) -> bool {
    answer.body["order_outcome"] == "unknown"
}

fn units(quantity: Decimal) -> i64 {
    i64::try_from(quantity.trunc()).unwrap_or(0)
}

/// Whether the exchange has taken or turned down the order: brokers write one
/// they are still checking as pending or received.
fn settled(order: &OrderRow) -> bool {
    let words = order.broker_status.to_uppercase();
    match order.status {
        None => false,
        Some(OrderStatus::Open) => !["PENDING", "RECEIVED"]
            .iter()
            .any(|word| words.contains(word)),
        Some(_) => true,
    }
}

/// Units of the bracket's position still open, less what exits already wait
/// to close.
fn closable(bracket: &Bracket, positions: &[LivePosition], resting: &[OpenOrder]) -> i64 {
    let ours = |symbol: &str, exchange: &str| {
        symbol.trim().eq_ignore_ascii_case(&bracket.symbol)
            && exchange.trim().eq_ignore_ascii_case(&bracket.exchange)
    };
    let net: i64 = positions
        .iter()
        .filter(|held| ours(&held.symbol, &held.exchange))
        .filter(|held| (held.product.trim()).eq_ignore_ascii_case(bracket.product.code()))
        .filter_map(|held| held.quantity.trim().parse::<Decimal>().ok())
        .map(units)
        .sum();
    let open = match bracket.side {
        Side::Sell => net,
        Side::Buy => net.saturating_neg(),
    };
    let waiting = resting
        .iter()
        .filter(|order| ours(&order.symbol, &order.exchange))
        .filter(|order| order.product == bracket.product && order.side == bracket.side)
        .fold(0_i64, |sum, order| sum.saturating_add(order.quantity));
    open.saturating_sub(waiting).max(0)
}

/// Makes a stop whose price has come already the limit order it would have
/// become, as an exchange turns such a stop down.
pub(super) fn go_at_once(order: &mut OrderBody, last: Option<Decimal>) {
    let reached = last.is_some_and(|last| match order.side {
        Side::Sell => last <= order.trigger_price,
        Side::Buy => last >= order.trigger_price,
    });
    if order.order_type == OrderType::StopLimit && reached {
        order.order_type = OrderType::Limit;
        order.trigger_price = Decimal::ZERO;
    }
}

impl<T: LiveOrders> Brackets<T> {
    /// Brackets sent through `orders`, read with `reads` and kept in the
    /// database at `kept`. `journal` says whether trading is stopped.
    #[must_use]
    pub fn new(orders: T, reads: Arc<LiveReads>, journal: EmergencyJournal, kept: PathBuf) -> Self {
        Self {
            orders,
            reads,
            journal,
            kept,
            keeping: Mutex::default(),
            tries: Mutex::default(),
        }
    }

    fn all(&self) -> Result<Vec<Bracket>, LiveAttemptsError> {
        let rows = LiveAttemptsDb::open(&self.kept)?.brackets()?;
        rows.iter()
            .map(|(_, text)| serde_json::from_str(text).map_err(|_| LiveAttemptsError::Unreadable))
            .collect()
    }

    fn keep(&self, bracket: &Bracket) -> Result<(), LiveAttemptsError> {
        let text = serde_json::to_string(bracket).map_err(|_| LiveAttemptsError::Unreadable)?;
        LiveAttemptsDb::open(&self.kept)?.keep_bracket(&bracket.id, Some(&text))
    }

    fn forget(&self, id: &str) -> Result<(), LiveAttemptsError> {
        held(&self.tries).remove(id);
        LiveAttemptsDb::open(&self.kept)?.keep_bracket(id, None)
    }

    /// The unclear order `id` as the broker was asked for it.
    fn asked(&self, write: &LiveWrite<'_>, id: &str) -> Option<Value> {
        let answer = self.orders.unclear(write);
        let unclear = answer.body["unclear"].as_array()?;
        unclear.iter().find(|one| one["id"] == id).cloned()
    }

    /// Goes on from an order that had no clear answer: `found` is its number,
    /// or `None` when it never reached the broker.
    fn resolved(&self, mut bracket: Bracket, found: Option<&str>) -> Result<(), LiveAttemptsError> {
        match (bracket.sending.take(), found) {
            (Some(Sending::Entry), Some(id)) => bracket.entry = vec![id.to_owned()],
            (Some(Sending::Entry), None) => return self.forget(&bracket.id),
            (Some(Sending::Exit(quantity)), Some(id)) => bracket.exits.push(Sent {
                orders: vec![id.to_owned()],
                quantity,
            }),
            (Some(Sending::Exit(_)) | None, _) => {}
        }
        bracket.trouble = None;
        self.keep(&bracket)
    }

    /// Looks at every bracket once, at `now` on a clock that only moves
    /// forward, and sends the exits that are due.
    pub fn round(&self, now: Duration) {
        let kept = {
            let _keeping = held(&self.keeping);
            self.all().unwrap_or_default()
        };
        let today = self.reads.now().date();
        let mut books: HashMap<String, Option<Vec<OrderRow>>> = HashMap::new();
        for bracket in kept {
            // What could not be kept is looked at again in the next round.
            if bracket.day != today {
                let _ = self.forget(&bracket.id);
                continue;
            }
            // Only the person can say what became of it.
            if bracket.sending.is_some() {
                continue;
            }
            let book = books
                .entry(bracket.selector.clone())
                .or_insert_with(|| self.reads.orders_now(&bracket.selector));
            if let Some(book) = book {
                let _ = self.look(bracket, book, now);
            }
        }
    }

    fn look(
        &self,
        mut bracket: Bracket,
        book: &[OrderRow],
        now: Duration,
    ) -> Result<(), LiveAttemptsError> {
        let by = RequestIdentity {
            jti: bracket.session.clone(),
            actor_type: ActorType::Human,
            actor_id: bracket.by.clone(),
            mode: Mode::Live,
            intent_source: None,
            external_nonce_hash: None,
        };
        // A stop does not hold back what only closes; a stop that cannot be
        // read holds back everything.
        let latch = || {
            let mut switch = KillSwitch::new();
            if self.journal.check().is_err() {
                switch.restore_episode();
            }
            switch
        };
        let selector = bracket.selector.clone();
        let write = LiveWrite::new(&selector, &by, &latch).reducing(true);
        let find = |id: &String| book.iter().find(|order| order.order_id == *id);
        let Some(entries) = (bracket.entry.iter().map(find)).collect::<Option<Vec<&OrderRow>>>()
        else {
            // The book does not have it yet.
            return Ok(());
        };
        let before = bracket.clone();
        bracket.filled = entries.iter().map(|order| units(order.filled)).sum();
        // One the exchange turned down protects nothing.
        let mut seen = true;
        bracket.exits.retain_mut(|exit| {
            let rows: Option<Vec<&OrderRow>> = exit.orders.iter().map(find).collect();
            let Some(rows) = rows else {
                seen = false;
                return true;
            };
            seen &= rows.iter().all(|order| settled(order));
            let turned_down: i64 = rows
                .iter()
                .filter(|order| order.status == Some(OrderStatus::Rejected))
                .map(|order| units(order.quantity - order.filled))
                .sum();
            if turned_down > 0 {
                exit.quantity = exit.quantity.saturating_sub(turned_down).max(0);
                bracket.trouble = Some("exit_rejected".to_owned());
                // Those left are counted by what the turned down did not take.
                let left = |id: &String| {
                    find(id).is_some_and(|order| order.status != Some(OrderStatus::Rejected))
                };
                exit.orders.retain(left);
                self.failed(&bracket.id, now);
            }
            exit.quantity > 0
        });
        if bracket != before {
            self.keep(&bracket)?;
        }
        if bracket.unprotected() > 0 {
            return self.protect(bracket, &write, now);
        }
        let ended = !entries.iter().any(|order| is_working(order));
        if ended && seen {
            return self.forget(&bracket.id);
        }
        Ok(())
    }

    /// Waits longer before the bracket's next exit.
    fn failed(&self, id: &str, now: Duration) {
        let mut tries = held(&self.tries);
        let tries = tries.entry(id.to_owned()).or_default();
        let wait = EVERY
            .saturating_mul(2_u32.saturating_pow(tries.failed))
            .min(LONGEST_WAIT);
        tries.failed = tries.failed.saturating_add(1);
        tries.next = now.saturating_add(wait);
    }

    /// Sends an exit for what has filled and has none.
    fn protect(
        &self,
        mut bracket: Bracket,
        write: &LiveWrite<'_>,
        now: Duration,
    ) -> Result<(), LiveAttemptsError> {
        let due = bracket.unprotected();
        if held(&self.tries)
            .get(&bracket.id)
            .is_some_and(|tries| now < tries.next)
        {
            return Ok(());
        }
        // As they are with the fill in them.
        if let Some(desk) = self.reads.desk(write.selector) {
            self.reads.written(&desk, false);
        }
        let (Some(positions), Some(resting)) = (
            self.reads.positions(write.selector),
            self.reads.open_orders(write.selector),
        ) else {
            return Ok(());
        };
        let quantity = due.min(closable(&bracket, &positions, &resting));
        if quantity == 0 {
            let since = *held(&self.tries)
                .entry(bracket.id.clone())
                .or_default()
                .missing
                .get_or_insert(now);
            if now.saturating_sub(since) >= FILL_SHOWS {
                bracket.closed = bracket.closed.saturating_add(due);
                bracket.trouble = None;
                self.keep(&bracket)?;
            }
            return Ok(());
        }
        if let Some(tries) = held(&self.tries).get_mut(&bracket.id) {
            tries.missing = None;
        }
        let mut order = bracket.exit(quantity);
        let last = (self.reads.desk(write.selector))
            .and_then(|desk| self.reads.last_price(&desk, &order.exchange, &order.symbol));
        go_at_once(&mut order, last);
        bracket.sending = Some(Sending::Exit(quantity));
        self.keep(&bracket)?;
        let answer = self.orders.place(write, &order, last);
        if unknown(&answer) {
            return Ok(());
        }
        bracket.sending = None;
        if answer.status.is_success() {
            bracket.trouble = None;
            bracket.exits.push(Sent {
                orders: numbers(&answer),
                quantity,
            });
            held(&self.tries).remove(&bracket.id);
        } else {
            bracket.trouble = Some(answer.code().to_owned());
            self.failed(&bracket.id, now);
        }
        self.keep(&bracket)
    }
}

impl<T: LiveOrders> LiveOrders for Brackets<T> {
    fn place(&self, write: &LiveWrite<'_>, order: &OrderBody, last: Option<Decimal>) -> Response {
        self.orders.place(write, order, last)
    }

    fn modify(
        &self,
        write: &LiveWrite<'_>,
        current: &OpenOrder,
        to: &OrderBody,
        last: Option<Decimal>,
    ) -> Response {
        self.orders.modify(write, current, to, last)
    }

    fn cancel(&self, write: &LiveWrite<'_>, order_id: &str) -> Response {
        self.orders.cancel(write, order_id)
    }

    fn cancel_all(&self, write: &LiveWrite<'_>) -> Response {
        self.orders.cancel_all(write)
    }

    fn exit_all(&self, write: &LiveWrite<'_>) -> Response {
        self.orders.exit_all(write)
    }

    fn unclear(&self, write: &LiveWrite<'_>) -> Response {
        self.orders.unclear(write)
    }

    fn settle(&self, write: &LiveWrite<'_>, said: &Settle) -> Response {
        let asked = self.asked(write, &said.id);
        let _keeping = held(&self.keeping);
        let waiting: Vec<Bracket> = self
            .all()
            .unwrap_or_default()
            .into_iter()
            .filter(|one| one.selector == write.selector)
            .filter(|one| asked.as_ref().is_some_and(|asked| one.waits_for(asked)))
            .collect();
        // The number first: once the order is settled nothing else would tell
        // its bracket.
        for bracket in &waiting {
            if said.found.is_some()
                && self
                    .resolved(bracket.clone(), said.found.as_deref())
                    .is_err()
            {
                return not_kept();
            }
        }
        let answer = self.orders.settle(write, said);
        for bracket in waiting {
            // What cannot be kept still shows as unclear.
            if !answer.status.is_success() {
                let _ = self.keep(&bracket);
            } else if said.found.is_none() {
                let _ = self.resolved(bracket, None);
            }
        }
        answer
    }

    fn bracket(
        &self,
        write: &LiveWrite<'_>,
        entry: &OrderBody,
        last: Option<Decimal>,
        exit: &OrderBody,
    ) -> Response {
        let mut id = [0_u8; 16];
        if getrandom::fill(&mut id).is_err() {
            return not_kept();
        }
        let id = format!("{:032x}", u128::from_be_bytes(id));
        let mut bracket = Bracket {
            id: id.clone(),
            selector: write.selector.to_owned(),
            day: self.reads.now().date(),
            by: write.by.actor_id.clone(),
            session: write.by.jti.clone(),
            symbol: exit.symbol.clone(),
            exchange: exit.exchange.clone(),
            side: exit.side,
            product: exit.product,
            order_type: exit.order_type,
            price: exit.price,
            trigger_price: exit.trigger_price,
            strategy: exit.strategy.clone(),
            quantity: entry.quantity,
            entry: Vec::new(),
            sending: Some(Sending::Entry),
            exits: Vec::new(),
            closed: 0,
            filled: 0,
            trouble: None,
        };
        if self.keep(&bracket).is_err() {
            not_kept()
        } else {
            let mut answer = self.orders.place(write, entry, last);
            if answer.status.is_success() {
                bracket.entry = numbers(&answer);
                bracket.sending = None;
                answer.body["bracket_id"] = json!(id);
                answer.body["message"] = json!(
                    "Order sent. Its stop or target goes to the exchange as soon as it fills."
                );
                if self.keep(&bracket).is_err() {
                    answer.body["warning"] = json!(
                        "FlintTrade could not save this order's number, so its stop or target may not be sent. Watch it in Orders."
                    );
                }
            } else if !unknown(&answer) {
                let _ = self.forget(&id);
            } else {
                answer.body["bracket_id"] = json!(id);
            }
            answer
        }
    }

    fn keep(&self, write: &LiveWrite<'_>, exit: &KeptOrder) -> Response {
        self.orders.keep(write, exit)
    }

    fn cancel_kept(&self, write: &LiveWrite<'_>, id: &str) -> Response {
        self.orders.cancel_kept(write, id)
    }

    fn takes_whole(&self, selector: &str) -> bool {
        self.orders.takes_whole(selector)
    }

    fn whole_bracket(
        &self,
        write: &LiveWrite<'_>,
        entry: &OrderBody,
        last: Option<Decimal>,
        with: &WithEntry,
    ) -> Response {
        self.orders.whole_bracket(write, entry, last, with)
    }

    fn brackets(&self, write: &LiveWrite<'_>) -> Response {
        let _keeping = held(&self.keeping);
        match self.all() {
            Ok(all) => {
                let ours = all.iter().filter(|one| one.selector == write.selector);
                let told: Vec<Value> = ours.map(Bracket::told).collect();
                Response::new(
                    StatusCode::OK,
                    json!({"status": "success", "brackets": told}),
                )
            }
            Err(_) => Response::coded(
                StatusCode::SERVICE_UNAVAILABLE,
                "brackets_unavailable",
                "The orders waiting for a stop or target could not be read. Try again in a moment.",
            ),
        }
    }
}
