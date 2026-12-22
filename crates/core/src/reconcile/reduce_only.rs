//! The reduce-only decision (`flinttrade_engine.reduce_only`): whether an
//! order only reduces an open position, how much exit is already pending,
//! and the process's holds on exits it has placed but cannot yet see.
//!
//! The rows are raw position and order-book rows, read under the field names
//! the brokers use (`symbol`, `trading_symbol` or `tradingsymbol`; `action` or
//! `transaction_type`; `status`, `order_status` or `orderStatus`; four order
//! id names; five net quantity names; four filled quantity names). Wherever
//! two names answer differently, or a quantity is not a whole number, the
//! decision refuses with a zero cap: missing or ambiguous evidence never
//! widens an exit. A client's own reduce-only flag is never an input.
//!
//! [`ExitHolds`] is the engine's process-local reservation table as a value
//! the caller owns (the engine kept it in module globals behind a lock).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::py::{norm, py_str};
use crate::brokers::reads::pydecimal::{Parsed, PyDecimal};
use crate::brokers::reads::pyvalue::{parse_float, py_strip};

const EXIT_OPEN: [&str; 11] = [
    "PENDING",
    "OPEN",
    "TRIGGER PENDING",
    "TRIGGER_PENDING",
    "VALIDATION PENDING",
    "OPEN PENDING",
    "MODIFY PENDING",
    "MODIFICATION PENDING",
    "AMO REQ RECEIVED",
    "PUT ORDER REQ RECEIVED",
    "AFTER MARKET ORDER REQ RECEIVED",
];
const EXIT_CLOSED: [&str; 8] = [
    "COMPLETE",
    "COMPLETED",
    "FILLED",
    "CANCELLED",
    "CANCELED",
    "REJECTED",
    "TRADED",
    "EXPIRED",
];
const CANCELLING: [&str; 4] = [
    "CANCEL_PENDING",
    "CANCEL_REQUESTED",
    "CANCEL PENDING",
    "PENDING_CANCEL",
];
const FULLY_DONE: [&str; 4] = ["COMPLETE", "COMPLETED", "FILLED", "TRADED"];

const SYMBOLS: [&str; 3] = ["symbol", "trading_symbol", "tradingsymbol"];
const SIDES: [&str; 2] = ["action", "transaction_type"];
const POSITION_SIDES: [&str; 3] = ["side", "transaction_type", "action"];
const STATUSES: [&str; 3] = ["status", "order_status", "orderStatus"];
const ORDER_IDS: [&str; 4] = ["order_id", "orderid", "orderId", "broker_order_id"];
const NET_QUANTITIES: [&str; 5] = ["net_qty", "netQty", "net_quantity", "quantity", "qty"];
const NET_ONLY: [&str; 3] = ["net_qty", "netQty", "net_quantity"];
const FILLED: [&str; 4] = ["filled_qty", "filled_quantity", "filledQty", "tradedQty"];
const TOTALS: [&str; 2] = ["quantity", "qty"];

type Row = Map<String, Value>;

/// Whether one place is only a reduction of an open position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReduceOnlyDecision {
    /// The order is on the closing side and within the cap.
    pub qualifies: bool,
    /// The absolute open quantity on the contract (0 when none).
    pub open_quantity: i128,
    /// Unfilled closing quantity already counted against the cap.
    pub pending_exits: i128,
    /// Quantity still allowed as a reduce-only exit.
    pub cap: i128,
}

const REFUSED: ReduceOnlyDecision = ReduceOnlyDecision {
    qualifies: false,
    open_quantity: 0,
    pending_exits: 0,
    cap: 0,
};

/// One contract: symbol, exchange and product (a blank product is `MIS`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    symbol: String,
    exchange: String,
    product: String,
}

impl Contract {
    /// The contract, each field trimmed and upper-cased.
    #[must_use]
    pub fn new(symbol: &str, exchange: &str, product: &str) -> Self {
        let up = |t: &str| py_strip(t).to_uppercase();
        let product = up(product);
        Self {
            symbol: up(symbol),
            exchange: up(exchange),
            product: if product.is_empty() {
                "MIS".to_owned()
            } else {
                product
            },
        }
    }
}

/// A row's value under `name`, unless it is null or `""`.
fn present<'a>(row: &'a Row, name: &str) -> Option<&'a Value> {
    row.get(name)
        .filter(|v| !v.is_null() && v.as_str() != Some(""))
}

/// The first of `names` with a value, normalised.
fn row_text(row: &Row, names: &[&str]) -> String {
    names
        .iter()
        .find_map(|name| present(row, name))
        .map(|v| norm(Some(v)))
        .unwrap_or_default()
}

/// A whole number as the engine reads one; `None` when it is not.
fn whole(value: Option<&Value>) -> Option<i128> {
    match value? {
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
        Value::Number(number) => {
            if let Some(i) = number.as_i64() {
                return Some(i128::from(i));
            }
            if let Some(u) = number.as_u64() {
                return Some(i128::from(u));
            }
            float_whole(number.as_f64()?)
        }
        Value::String(text) => {
            let text = py_strip(text);
            if text.is_empty() {
                return None;
            }
            float_whole(parse_float(text)?)
        }
    }
}

/// `int(f)` for a float with no fraction; past i128 is refused (register:
/// `reconcile-quantity-range`).
fn float_whole(f: f64) -> Option<i128> {
    if !f.is_finite() || f.fract() != 0.0 || f.abs() >= 1.7e38 {
        return None;
    }
    // A finite whole float inside i128's range converts exactly.
    Some(f as i128)
}

fn same_contract(row: &Row, contract: &Contract) -> bool {
    let product = row_text(row, &["product"]);
    let product = if product.is_empty() {
        "MIS".to_owned()
    } else {
        product
    };
    row_text(row, &SYMBOLS) == contract.symbol
        && row_text(row, &["exchange"]) == contract.exchange
        && product == contract.product
}

fn position_quantity(row: &Row) -> Option<i128> {
    let raw = NET_QUANTITIES.iter().find_map(|name| present(row, name));
    let quantity = whole(raw)?;
    let side = row_text(row, &POSITION_SIDES);
    if side == "SELL" && quantity > 0 && !NET_ONLY.iter().any(|n| row.contains_key(*n)) {
        return Some(-quantity);
    }
    Some(quantity)
}

fn remaining_quantity(row: &Row) -> i128 {
    let total = if row.contains_key("quantity") {
        whole(row.get("quantity"))
    } else {
        whole(row.get("qty"))
    };
    let Some(total) = total.filter(|q| *q >= 1) else {
        return 0;
    };
    let filled = match FILLED.iter().find_map(|name| present(row, name)) {
        Some(raw) => whole(Some(raw)).filter(|f| *f >= 0).unwrap_or(0),
        None => 0,
    };
    (total - filled).max(0)
}

fn order_is_open(row: &Row) -> bool {
    let status = row_text(row, &STATUSES);
    status.is_empty() || !EXIT_CLOSED.contains(&status.as_str())
}

fn order_id(row: &Row) -> String {
    ORDER_IDS
        .iter()
        .find_map(|name| present(row, name))
        .map(|v| py_strip(&py_str(v)).to_owned())
        .unwrap_or_default()
}

/// Agreeing whole-number aliases: `default` when none is there, `None` when
/// one is not a whole number (a text one must be exactly whole) or two
/// disagree.
fn quantity_aliases(row: &Row, names: &[&str], default: Option<i128>) -> Option<i128> {
    let mut values = Vec::new();
    for name in names {
        let Some(raw) = row.get(*name) else {
            continue;
        };
        let value = whole(Some(raw))?;
        if let Value::String(text) = raw {
            match PyDecimal::parse(py_strip(text)) {
                Parsed::Finite(exact)
                    if exact.is_integral() && exact.int_text() == value.to_string() => {}
                _ => return None,
            }
        }
        values.push(value);
    }
    match values.first() {
        None => default,
        Some(first) if values.iter().all(|v| v == first) => Some(*first),
        Some(_) => None,
    }
}

fn text_aliases_agree(row: &Row, names: &[&str]) -> bool {
    let values: BTreeSet<String> = names
        .iter()
        .filter_map(|name| present(row, name))
        .map(|v| norm(Some(v)))
        .collect();
    values.len() <= 1
}

fn identity_aliases_agree(row: &Row, id: &str) -> bool {
    ORDER_IDS
        .iter()
        .filter_map(|name| row.get(*name))
        .all(|value| match value {
            Value::String(text) => py_strip(text) == id,
            Value::Number(_) if super::py::is_int(value) => py_str(value) == id,
            _ => false,
        })
}

fn could_match_contract(row: &Row, contract: &Contract) -> bool {
    let product = row_text(row, &["product"]);
    let product = if product.is_empty() {
        "MIS".to_owned()
    } else {
        product
    };
    SYMBOLS
        .iter()
        .any(|name| norm(row.get(*name)) == contract.symbol)
        && row_text(row, &["exchange"]) == contract.exchange
        && product == contract.product
}

fn quantity_evidence_is_valid(
    positions: &[Value],
    orders: &[&Row],
    contract: &Contract,
    exit_action: &str,
) -> bool {
    let matching: Vec<&Row> = positions
        .iter()
        .filter_map(Value::as_object)
        .filter(|row| could_match_contract(row, contract))
        .collect();
    if matching.len() > 1 {
        return false;
    }
    for row in matching {
        if !text_aliases_agree(row, &SYMBOLS)
            || !text_aliases_agree(row, &POSITION_SIDES)
            || quantity_aliases(row, &NET_QUANTITIES, None).is_none()
        {
            return false;
        }
    }

    let mut by_id: BTreeMap<String, Vec<&Row>> = BTreeMap::new();
    let mut executable: BTreeSet<String> = BTreeSet::new();
    for order in orders {
        let id = order_id(order);
        let ids: BTreeSet<String> = ORDER_IDS
            .iter()
            .filter_map(|name| present(order, name))
            .map(|v| py_strip(&py_str(v)).to_owned())
            .filter(|t| !t.is_empty())
            .collect();
        for identity in &ids {
            by_id.entry(identity.clone()).or_default().push(order);
        }
        if !could_match_contract(order, contract) {
            continue;
        }
        if !text_aliases_agree(order, &SYMBOLS) {
            return false;
        }
        let side = row_text(order, &SIDES);
        if (order_is_open(order) || !text_aliases_agree(order, &STATUSES))
            && (!text_aliases_agree(order, &SIDES) || (side != "BUY" && side != "SELL"))
        {
            return false;
        }
        if !SIDES
            .iter()
            .any(|name| norm(order.get(*name)) == exit_action)
        {
            continue;
        }
        if !text_aliases_agree(order, &SIDES)
            || !text_aliases_agree(order, &STATUSES)
            || (!ids.is_empty() && !identity_aliases_agree(order, &id))
        {
            return false;
        }
        if order_is_open(order) {
            if id.is_empty() {
                return false;
            }
            executable.insert(id);
        }
    }

    for id in executable {
        let mut evidence = None;
        for order in by_id.get(&id).map(Vec::as_slice).unwrap_or_default() {
            if !text_aliases_agree(order, &SYMBOLS)
                || !text_aliases_agree(order, &SIDES)
                || !text_aliases_agree(order, &STATUSES)
                || !identity_aliases_agree(order, &id)
            {
                return false;
            }
            let total = quantity_aliases(order, &TOTALS, None);
            let filled = quantity_aliases(order, &FILLED, Some(0));
            let (Some(total), Some(filled)) = (total, filled) else {
                return false;
            };
            if total < 0 || filled < 0 || filled > total {
                return false;
            }
            let product = row_text(order, &["product"]);
            let current = (
                row_text(order, &SYMBOLS),
                row_text(order, &["exchange"]),
                if product.is_empty() {
                    "MIS".to_owned()
                } else {
                    product
                },
                row_text(order, &SIDES),
                row_text(order, &STATUSES),
                total,
                filled,
            );
            if evidence.as_ref().is_some_and(|seen| *seen != current) {
                return false;
            }
            evidence = Some(current);
        }
    }
    true
}

/// The unfilled closing quantity on one contract, skipping order ids in
/// `seen` and adding the ones it counts, so a broker row that repeats one of
/// FlintTrade's orders is counted once.
pub fn pending_exit_quantity(
    orders: &[Value],
    contract: &Contract,
    exit_action: &str,
    seen: &mut BTreeSet<String>,
) -> i128 {
    let rows: Vec<&Row> = orders.iter().filter_map(Value::as_object).collect();
    pending_of(&rows, contract, exit_action, seen)
}

fn pending_of(
    orders: &[&Row],
    contract: &Contract,
    exit_action: &str,
    seen: &mut BTreeSet<String>,
) -> i128 {
    let mut total = 0;
    for order in orders {
        if !same_contract(order, contract)
            || row_text(order, &SIDES) != exit_action
            || !order_is_open(order)
        {
            continue;
        }
        let id = order_id(order);
        if !id.is_empty() {
            if seen.contains(&id) {
                continue;
            }
            seen.insert(id);
        }
        total += remaining_quantity(order);
    }
    total
}

/// The net position on the contract from the first row for it.
fn net_position(positions: &[Value], contract: &Contract) -> Option<i128> {
    positions
        .iter()
        .filter_map(Value::as_object)
        .find(|row| same_contract(row, contract))
        .and_then(position_quantity)
}

/// The order's side, `BUY` or `SELL`, trimmed and upper-cased.
fn side(action: &str) -> Option<String> {
    let action = py_strip(action).to_uppercase();
    (action == "BUY" || action == "SELL").then_some(action)
}

/// What the reduce-only decision reads: the account's positions,
/// FlintTrade's own orders, and the broker's order book (`None` when it
/// could not be read).
#[derive(Debug, Clone, Copy)]
pub struct Books<'a> {
    /// Position rows.
    pub positions: &'a [Value],
    /// FlintTrade's own order rows.
    pub our_orders: &'a [Value],
    /// The broker's order-book rows; `None` when the book could not be read.
    pub broker_orders: Option<&'a [Value]>,
}

/// Whether this order only reduces the open position on `contract`
/// (`classify_reduce_only`).
///
/// It qualifies when it is on the closing side of a position that is not
/// flat and `quantity` (at least 1) fits under the cap: the open quantity
/// less FlintTrade's unfilled exits, on Live the broker's too (each order id
/// counted once), and `extra_pending` reserved by this process. On Live, a
/// book that could not be read refuses; ambiguous evidence on either side
/// refuses too.
#[must_use]
pub fn classify_reduce_only(
    contract: &Contract,
    action: &str,
    quantity: i128,
    books: Books<'_>,
    live: bool,
    extra_pending: i128,
) -> ReduceOnlyDecision {
    let Books {
        positions,
        our_orders,
        broker_orders,
    } = books;
    let Some(action) = side(action) else {
        return REFUSED;
    };
    if quantity < 1 || extra_pending < 0 {
        return REFUSED;
    }
    let ours: Vec<&Row> = our_orders.iter().filter_map(Value::as_object).collect();
    let theirs: Option<Vec<&Row>> =
        broker_orders.map(|rows| rows.iter().filter_map(Value::as_object).collect());
    let combined: Vec<&Row> = match (&theirs, live) {
        (None, true) => return REFUSED,
        (Some(theirs), true) => ours.iter().chain(theirs).copied().collect(),
        _ => ours.clone(),
    };
    if !quantity_evidence_is_valid(positions, &combined, contract, &action) {
        return REFUSED;
    }
    let net = match net_position(positions, contract) {
        Some(net) if net != 0 => net,
        _ => return REFUSED,
    };
    let exit_action = if net > 0 { "SELL" } else { "BUY" };
    if action != exit_action {
        return REFUSED;
    }
    let open_quantity = net.abs();
    let mut seen = BTreeSet::new();
    let mut pending = pending_of(&ours, contract, exit_action, &mut seen);
    if live && let Some(theirs) = &theirs {
        pending += pending_of(theirs, contract, exit_action, &mut seen);
    }
    pending += extra_pending.max(0);
    let cap = open_quantity - pending;
    if cap < 1 || quantity > cap {
        return ReduceOnlyDecision {
            qualifies: false,
            open_quantity,
            pending_exits: pending,
            cap: cap.max(0),
        };
    }
    ReduceOnlyDecision {
        qualifies: true,
        open_quantity,
        pending_exits: pending,
        cap,
    }
}

/// Whether this order is another exit while one of FlintTrade's own is still
/// unfilled (`own_exit_already_pending`). Broker orders are not an input: an
/// unreadable book invents no pending exit.
#[must_use]
pub fn own_exit_already_pending(
    contract: &Contract,
    action: &str,
    positions: &[Value],
    our_orders: &[Value],
    extra_pending: i128,
) -> bool {
    let Some(action) = side(action) else {
        return false;
    };
    let net = match net_position(positions, contract) {
        Some(net) if net != 0 => net,
        _ => return false,
    };
    let exit_action = if net > 0 { "SELL" } else { "BUY" };
    if action != exit_action {
        return false;
    }
    let ours: Vec<&Row> = our_orders.iter().filter_map(Value::as_object).collect();
    let mut pending = pending_of(&ours, contract, exit_action, &mut BTreeSet::new());
    if extra_pending > 0 {
        pending += extra_pending;
    }
    pending > 0
}

/// The identity of one contract for the exit lock and holds: mode, adapter,
/// account, symbol, exchange and product. Two brokers that both use account
/// `default` do not share a hold.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContractKey {
    /// Upper-cased mode.
    pub mode: String,
    /// Upper-cased adapter id.
    pub adapter: String,
    /// The account id exactly as given.
    pub account: String,
    /// Upper-cased symbol.
    pub symbol: String,
    /// Upper-cased exchange.
    pub exchange: String,
    /// Upper-cased product, `MIS` when blank.
    pub product: String,
}

/// An adapter or account id outside the broker-selector rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadSelector;

impl ContractKey {
    /// The key (`contract_key`). The adapter is trimmed and lower-cased and
    /// must be 1 to 64 of `a-z`, `0-9`, `_` and `-`, starting with a letter
    /// or digit; the account is opaque and kept exactly, 1 to 128 of
    /// `A-Za-z0-9._:@+-` with a letter or digit among them.
    ///
    /// # Errors
    ///
    /// [`BadSelector`] when either is outside those rules.
    pub fn new(
        mode: &str,
        adapter: &str,
        account: &str,
        contract: &Contract,
    ) -> Result<Self, BadSelector> {
        let adapter = py_strip(adapter).to_lowercase();
        let adapter_ok = adapter.len() <= 64
            && adapter
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && adapter
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
        let account_ok = (1..=128).contains(&account.len())
            && account
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:@+-".contains(&b))
            && account.bytes().any(|b| b.is_ascii_alphanumeric());
        if !adapter_ok || !account_ok {
            return Err(BadSelector);
        }
        Ok(Self {
            mode: py_strip(mode).to_uppercase(),
            adapter: adapter.to_uppercase(),
            account: account.to_owned(),
            symbol: contract.symbol.clone(),
            exchange: contract.exchange.clone(),
            product: contract.product.clone(),
        })
    }

    fn contract(&self) -> Contract {
        Contract {
            symbol: self.symbol.clone(),
            exchange: self.exchange.clone(),
            product: self.product.clone(),
        }
    }
}

/// One successful reduce-only place still holding reserved quantity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundExit {
    /// The broker's order id; empty while unresolved.
    pub order_id: String,
    /// The quantity reserved for it.
    pub quantity: i128,
    /// The net position when it was placed (its sign gives the exit's side).
    pub position_net: i128,
    /// Whether a book row now shows it, so its hold is released to the book.
    pub covered: bool,
}

/// The process's in-flight exit holds: quantity reserved against each
/// contract's cap until the broker's book shows it, and the exits that hold it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExitHolds {
    reserved: BTreeMap<ContractKey, i128>,
    bound: BTreeMap<ContractKey, Vec<BoundExit>>,
}

impl ExitHolds {
    /// No holds.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The reserved quantity not yet released for `key`.
    #[must_use]
    pub fn reserved(&self, key: &ContractKey) -> i128 {
        self.reserved.get(key).copied().unwrap_or(0)
    }

    /// The exits holding quantity on `key`.
    #[must_use]
    pub fn bound(&self, key: &ContractKey) -> &[BoundExit] {
        self.bound.get(key).map_or(&[], Vec::as_slice)
    }

    /// Holds `quantity` against the cap until the place finishes or shows.
    pub fn reserve(&mut self, key: &ContractKey, quantity: i128) {
        if quantity < 1 {
            return;
        }
        *self.reserved.entry(key.clone()).or_insert(0) += quantity;
    }

    /// Returns a reserved quantity to the cap.
    pub fn release(&mut self, key: &ContractKey, quantity: i128) {
        if quantity < 1 {
            return;
        }
        let left = self.reserved(key) - quantity;
        if left <= 0 {
            self.reserved.remove(key);
        } else {
            self.reserved.insert(key.clone(), left);
        }
    }

    /// Remembers an acknowledged (or uncertain) exit against its existing
    /// hold. An empty id is unresolved, not proof the exit did not happen.
    pub fn note(&mut self, key: &ContractKey, order_id: &str, quantity: i128, position_net: i128) {
        if quantity < 1 {
            return;
        }
        self.bound.entry(key.clone()).or_default().push(BoundExit {
            order_id: py_strip(order_id).to_owned(),
            quantity,
            position_net,
            covered: false,
        });
    }

    /// Reconciles the holds on `key` against an order book (`None` when it
    /// could not be read). A coherent row for exactly an exit's id and
    /// quantity that is still working covers its hold (the book now counts
    /// it); a coherent finished row ends it; anything else, or no book,
    /// puts a covered hold back. Position changes and book totals prove
    /// nothing.
    pub fn reconcile(&mut self, key: &ContractKey, orders: Option<&[Value]>) {
        let bound = self.bound.get(key).cloned().unwrap_or_default();
        let mut kept = Vec::with_capacity(bound.len());
        for item in bound {
            let status = orders.and_then(|rows| observation(key, &item, rows));
            if status.as_deref().is_some_and(|s| EXIT_CLOSED.contains(&s)) {
                if !item.covered {
                    self.release(key, item.quantity);
                }
                continue;
            }
            let covered = status.is_some();
            if covered && !item.covered {
                self.release(key, item.quantity);
            } else if !covered && item.covered {
                self.reserve(key, item.quantity);
            }
            kept.push(BoundExit { covered, ..item });
        }
        if kept.is_empty() {
            self.bound.remove(key);
        } else {
            self.bound.insert(key.clone(), kept);
        }
    }
}

/// The status of a coherent book row for exactly this exit, or `None` when
/// the rows prove nothing.
fn observation(key: &ContractKey, item: &BoundExit, orders: &[Value]) -> Option<String> {
    if item.order_id.is_empty() {
        return None;
    }
    let rows: Vec<&Row> = orders
        .iter()
        .filter_map(Value::as_object)
        .filter(|row| {
            ORDER_IDS
                .iter()
                .any(|name| row.get(*name).and_then(Value::as_str) == Some(&item.order_id))
        })
        .collect();
    if rows.is_empty() {
        return None;
    }
    let contract = key.contract();
    let action = if item.position_net > 0 { "SELL" } else { "BUY" };
    let mut observed: Option<(String, i128, i128)> = None;
    for row in rows {
        let ids_exact = ORDER_IDS
            .iter()
            .filter_map(|name| row.get(*name))
            .all(|v| v.as_str() == Some(&item.order_id));
        let account_ok = ["account_id", "accountId"]
            .iter()
            .filter_map(|name| row.get(*name))
            .all(|v| v.as_str() == Some(key.account.as_str()));
        let adapter_ok = ["broker", "broker_id", "adapter_id"]
            .iter()
            .filter_map(|name| row.get(*name))
            .all(|v| norm(Some(v)) == key.adapter);
        if !same_contract(row, &contract)
            || row_text(row, &SIDES) != action
            || !text_aliases_agree(row, &SYMBOLS)
            || !text_aliases_agree(row, &SIDES)
            || !text_aliases_agree(row, &STATUSES)
            || !ids_exact
            || !account_ok
            || !adapter_ok
        {
            return None;
        }
        let total = quantity_aliases(row, &TOTALS, None)?;
        let filled = quantity_aliases(row, &FILLED, Some(0))?;
        let status = row_text(row, &STATUSES);
        if total != item.quantity || !(0..=total).contains(&filled) {
            return None;
        }
        if FULLY_DONE.contains(&status.as_str())
            && FILLED.iter().any(|name| row.contains_key(*name))
            && filled != total
        {
            return None;
        }
        let s = status.as_str();
        if !EXIT_OPEN.contains(&s) && !EXIT_CLOSED.contains(&s) && !CANCELLING.contains(&s) {
            return None;
        }
        let current = (status, total, filled);
        if observed.as_ref().is_some_and(|seen| *seen != current) {
            return None;
        }
        observed = Some(current);
    }
    observed.map(|(status, _, _)| status)
}
