//! The broker-against-FlintTrade report: the gateway's `build_report` and its
//! `diff_*` helpers (`flinttrade_gateway.reconciliation`).
//!
//! Each snapshot is checked row by row, as the gateway checks it, and a
//! malformed one turns the whole report into an error with no diffs. Then
//! orders are matched by order id, positions by symbol, exchange and product,
//! and holdings by symbol and exchange; rows with no quantity are dropped from
//! both sides before positions and holdings are compared.
//!
//! | surface   | discrepancy                 | severity |
//! |-----------|-----------------------------|----------|
//! | orders    | `exists_only_on_broker`     | warning  |
//! | orders    | `exists_only_in_flinttrade` | critical |
//! | orders    | `status_mismatch`           | warning  |
//! | orders    | `qty_mismatch`              | warning  |
//! | positions | any                         | critical |
//! | holdings  | any                         | warning  |
//!
//! Quantities are compared as the gateway compares them: as floats, equal
//! within 1e-9. They are unit counts, not money, and the persisted report
//! holds them as floats.

use std::cmp::Ordering;

use serde_json::{Map, Value, json};
use time::OffsetDateTime;

use super::py::{format_g, frozen_text_or_empty, py_float, py_str, text_or_empty};
use crate::brokers::reads::pyvalue::py_strip;
use crate::orders::status::OrderStatus;

crate::codes::codes! {
    /// How serious one discrepancy is.
    Severity, "reconciliation severity" {
        /// For the record only.
        Info => "info",
        /// Worth a look: usually trading in the broker's own app.
        Warning => "warning",
        /// Exposure or an order one side is blind to.
        Critical => "critical",
    }
}

impl Severity {
    const fn rank(self) -> u8 {
        match self {
            Self::Info => 0,
            Self::Warning => 1,
            Self::Critical => 2,
        }
    }
}

crate::codes::codes! {
    /// What kind of discrepancy one diff row records.
    Discrepancy, "reconciliation discrepancy" {
        /// The broker has it and FlintTrade does not.
        OnlyOnBroker => "exists_only_on_broker",
        /// FlintTrade has it and the broker does not.
        OnlyInFlinttrade => "exists_only_in_flinttrade",
        /// The quantities differ.
        QtyMismatch => "qty_mismatch",
        /// The order statuses differ.
        StatusMismatch => "status_mismatch",
    }
}

/// One order discrepancy, keyed by order id.
#[derive(Debug, Clone, PartialEq)]
pub struct OrderDiff {
    /// The order id.
    pub order_id: String,
    /// The symbol as the row gave it (the broker's row when both have it).
    pub symbol: String,
    /// What differs.
    pub discrepancy: Discrepancy,
    /// How serious it is.
    pub severity: Severity,
    /// FlintTrade's status; `None` when FlintTrade has no such order.
    pub flinttrade_status: Option<OrderStatus>,
    /// The broker's status; `None` when the broker has no such order.
    pub broker_status: Option<OrderStatus>,
    /// For a quantity mismatch, the quantities that differ, as the gateway
    /// writes them (`quantity: flinttrade=75 broker=150`).
    pub detail: String,
}

/// One position discrepancy, keyed by symbol, exchange and product.
#[derive(Debug, Clone, PartialEq)]
pub struct PositionDiff {
    /// Upper-cased symbol.
    pub symbol: String,
    /// Upper-cased exchange.
    pub exchange: String,
    /// Upper-cased product.
    pub product: String,
    /// FlintTrade's net quantity (0 when it has none).
    pub flinttrade_qty: f64,
    /// The broker's net quantity (0 when it has none).
    pub broker_qty: f64,
    /// What differs.
    pub discrepancy: Discrepancy,
    /// Always critical.
    pub severity: Severity,
}

/// One holding discrepancy, keyed by symbol and exchange.
#[derive(Debug, Clone, PartialEq)]
pub struct HoldingDiff {
    /// Upper-cased symbol.
    pub symbol: String,
    /// Upper-cased exchange.
    pub exchange: String,
    /// FlintTrade's quantity (0 when it has none).
    pub flinttrade_qty: f64,
    /// The broker's quantity (0 when it has none).
    pub broker_qty: f64,
    /// What differs.
    pub discrepancy: Discrepancy,
    /// Always a warning.
    pub severity: Severity,
}

/// One side's rows, each surface as the JSON value the reads produced (a
/// list of row objects; anything else is refused as the gateway refuses it).
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// Order-book rows.
    pub orders: Value,
    /// Position rows.
    pub positions: Value,
    /// Holding rows.
    pub holdings: Value,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            orders: Value::Array(Vec::new()),
            positions: Value::Array(Vec::new()),
            holdings: Value::Array(Vec::new()),
        }
    }
}

/// Which side a snapshot came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The broker's reads.
    Broker,
    /// FlintTrade's own mirror.
    Local,
}

impl Side {
    const fn word(self) -> &'static str {
        match self {
            Self::Broker => "broker",
            Self::Local => "local",
        }
    }
}

/// One of the three things compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// The order book.
    Orders,
    /// Net positions.
    Positions,
    /// Demat holdings.
    Holdings,
}

impl Surface {
    const fn word(self) -> &'static str {
        match self {
            Self::Orders => "orders",
            Self::Positions => "positions",
            Self::Holdings => "holdings",
        }
    }
}

/// Why a snapshot was refused. [`InvalidInput::error_text`] is the text the
/// engine stores in the report's `error` field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidInput {
    /// The side whose snapshot was refused.
    pub side: Side,
    /// The surface that was refused.
    pub surface: Surface,
    /// What was wrong with it.
    pub fault: InputFault,
}

/// What was wrong with a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputFault {
    /// The surface is not a list of rows.
    NotRows,
    /// Row `index` is not an object.
    NotARow(usize),
    /// Row `index` has no order id.
    NoOrderId(usize),
    /// Row `index` lacks the text field.
    MissingText(usize, &'static str),
    /// Row `index` lacks the number field.
    MissingNumber(usize, &'static str),
    /// Row `index` has the number field but it is null or blank.
    BlankNumber(usize, &'static str),
    /// Row `index` has a number field that is not a finite number.
    NotFinite(usize, &'static str),
    /// Row `index` has a negative number where none may be.
    Negative(usize, &'static str),
    /// Row `index` reports more filled than ordered.
    OverFilled(usize),
    /// Row `index` repeats an earlier row's key.
    Duplicate(usize),
}

impl InvalidInput {
    /// The text the engine stores in the report's `error` field and its
    /// JSONL history, as the gateway writes it.
    #[must_use]
    pub fn error_text(&self) -> String {
        let side = self.side.word();
        let surface = self.surface.word();
        let row = |index: &usize| format!("{side} {surface} row {index}");
        let tail = match &self.fault {
            InputFault::NotRows => format!("{side} {surface} is not an iterable of rows"),
            InputFault::NotARow(index) => format!("{} is not a valid row object", row(index)),
            InputFault::NoOrderId(index) => format!("{} missing order id", row(index)),
            InputFault::MissingText(index, key) | InputFault::MissingNumber(index, key) => {
                format!("{} missing {key}", row(index))
            }
            InputFault::BlankNumber(index, key) => format!("{} {key} is missing", row(index)),
            InputFault::NotFinite(index, key) => format!("{} {key} must be finite", row(index)),
            InputFault::Negative(index, key) => {
                format!("{} {key} must not be negative", row(index))
            }
            InputFault::OverFilled(index) => {
                format!("{} filled_quantity exceeds quantity", row(index))
            }
            InputFault::Duplicate(index) => {
                format!("{side} {surface} duplicate {surface} natural key at row {index}")
            }
        };
        format!("invalid reconciliation input: {tail}")
    }
}

/// The report: the diffs of all three surfaces, or an error with none.
///
/// Only [`build_report`] makes one, so its diffs are always the ones its
/// snapshots give (the gateway seals its reports for the same reason).
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    adapter_id: String,
    account_id: String,
    generated_at: OffsetDateTime,
    orders_diff: Vec<OrderDiff>,
    positions_diff: Vec<PositionDiff>,
    holdings_diff: Vec<HoldingDiff>,
    error: String,
}

impl Report {
    /// The adapter's broker id.
    #[must_use]
    pub fn adapter_id(&self) -> &str {
        &self.adapter_id
    }

    /// The broker account.
    #[must_use]
    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    /// When the broker reads were taken (the caller's clock).
    #[must_use]
    pub const fn generated_at(&self) -> OffsetDateTime {
        self.generated_at
    }

    /// Order discrepancies, by order id.
    #[must_use]
    pub fn orders_diff(&self) -> &[OrderDiff] {
        &self.orders_diff
    }

    /// Position discrepancies, by key.
    #[must_use]
    pub fn positions_diff(&self) -> &[PositionDiff] {
        &self.positions_diff
    }

    /// Holding discrepancies, by key.
    #[must_use]
    pub fn holdings_diff(&self) -> &[HoldingDiff] {
        &self.holdings_diff
    }

    /// Why there is no comparison (a failed fetch or a refused snapshot);
    /// empty when there is one.
    #[must_use]
    pub fn error(&self) -> &str {
        &self.error
    }

    /// Whether both sides agree completely and nothing failed.
    #[must_use]
    pub fn clean(&self) -> bool {
        self.error.is_empty()
            && self.orders_diff.is_empty()
            && self.positions_diff.is_empty()
            && self.holdings_diff.is_empty()
    }

    fn severities(&self) -> impl Iterator<Item = Severity> + '_ {
        self.orders_diff
            .iter()
            .map(|d| d.severity)
            .chain(self.positions_diff.iter().map(|d| d.severity))
            .chain(self.holdings_diff.iter().map(|d| d.severity))
    }

    /// The worst severity of any diff; critical for an error (the broker's
    /// state is unknown); `None` when clean.
    #[must_use]
    pub fn severity(&self) -> Option<Severity> {
        if !self.error.is_empty() {
            return Some(Severity::Critical);
        }
        let mut worst: Option<Severity> = None;
        for severity in self.severities() {
            if worst.is_none_or(|w| severity.rank() > w.rank()) {
                worst = Some(severity);
            }
        }
        worst
    }

    /// How many diffs there are of each severity: info, warning, critical.
    #[must_use]
    pub fn severity_counts(&self) -> [usize; 3] {
        let mut counts = [0; 3];
        for severity in self.severities() {
            counts[usize::from(severity.rank())] += 1;
        }
        counts
    }

    /// The report as the engine persists and audits it (`as_dict()`).
    #[must_use]
    pub fn to_payload(&self) -> Value {
        let status = |s: Option<OrderStatus>| s.map_or("", OrderStatus::code);
        let orders: Vec<Value> = self
            .orders_diff
            .iter()
            .map(|d| {
                json!({
                    "order_id": d.order_id,
                    "symbol": d.symbol,
                    "discrepancy": d.discrepancy.code(),
                    "severity": d.severity.code(),
                    "flinttrade_status": status(d.flinttrade_status),
                    "broker_status": status(d.broker_status),
                    "detail": d.detail,
                })
            })
            .collect();
        let positions: Vec<Value> = self
            .positions_diff
            .iter()
            .map(|d| {
                json!({
                    "symbol": d.symbol,
                    "exchange": d.exchange,
                    "product": d.product,
                    "flinttrade_qty": d.flinttrade_qty,
                    "broker_qty": d.broker_qty,
                    "discrepancy": d.discrepancy.code(),
                    "severity": d.severity.code(),
                })
            })
            .collect();
        let holdings: Vec<Value> = self
            .holdings_diff
            .iter()
            .map(|d| {
                json!({
                    "symbol": d.symbol,
                    "exchange": d.exchange,
                    "flinttrade_qty": d.flinttrade_qty,
                    "broker_qty": d.broker_qty,
                    "discrepancy": d.discrepancy.code(),
                    "severity": d.severity.code(),
                })
            })
            .collect();
        let [info, warning, critical] = self.severity_counts();
        json!({
            "adapter_id": self.adapter_id,
            "account_id": self.account_id,
            "generated_at": isoformat(self.generated_at),
            "orders_diff": orders,
            "positions_diff": positions,
            "holdings_diff": holdings,
            "error": self.error,
            "clean": self.clean(),
            "severity": self.severity().map_or("", Severity::code),
            "severity_counts": {"info": info, "warning": warning, "critical": critical},
        })
    }
}

/// Python's `datetime.isoformat()` for an aware moment: microseconds only
/// when there are any, and the offset as `+HH:MM`.
#[must_use]
pub fn isoformat(moment: OffsetDateTime) -> String {
    let date = moment.date();
    let micros = moment.microsecond();
    let fraction = if micros == 0 {
        String::new()
    } else {
        format!(".{micros:06}")
    };
    let offset = moment.offset();
    let (hours, minutes, _) = offset.as_hms();
    let sign = if offset.is_negative() { '-' } else { '+' };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{fraction}{sign}{:02}:{:02}",
        date.year(),
        u8::from(date.month()),
        date.day(),
        moment.hour(),
        moment.minute(),
        moment.second(),
        hours.unsigned_abs(),
        minutes.unsigned_abs(),
    )
}

/// The report for one broker account (the gateway's `build_report`).
///
/// A non-empty `error` (the broker fetch failed) gives an error report with
/// no diffs: diffing against an unknown broker state would invent
/// discrepancies. So does a malformed row on either side, with the
/// [`InvalidInput::error_text`] of the first one found (broker orders,
/// positions and holdings, then FlintTrade's).
#[must_use]
pub fn build_report(
    adapter_id: &str,
    account_id: &str,
    generated_at: OffsetDateTime,
    broker: &Snapshot,
    local: &Snapshot,
    error: &str,
) -> Report {
    let mut report = Report {
        adapter_id: adapter_id.to_owned(),
        account_id: account_id.to_owned(),
        generated_at,
        orders_diff: Vec::new(),
        positions_diff: Vec::new(),
        holdings_diff: Vec::new(),
        error: error.to_owned(),
    };
    if !error.is_empty() {
        return report;
    }
    match validate_all(broker, local) {
        Ok([bo, bp, bh, lo, lp, lh]) => {
            report.orders_diff = diff_orders(&bo, &lo);
            report.positions_diff = diff_positions(&bp, &lp);
            report.holdings_diff = diff_holdings(&bh, &lh);
        }
        Err(invalid) => report.error = invalid.error_text(),
    }
    report
}

type Rows = Vec<Map<String, Value>>;

fn validate_all(broker: &Snapshot, local: &Snapshot) -> Result<[Rows; 6], InvalidInput> {
    Ok([
        validated_rows(&broker.orders, Side::Broker, Surface::Orders)?,
        validated_rows(&broker.positions, Side::Broker, Surface::Positions)?,
        validated_rows(&broker.holdings, Side::Broker, Surface::Holdings)?,
        validated_rows(&local.orders, Side::Local, Surface::Orders)?,
        validated_rows(&local.positions, Side::Local, Surface::Positions)?,
        validated_rows(&local.holdings, Side::Local, Surface::Holdings)?,
    ])
}

/// A row's natural key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Order(String),
    Position(String, String, String),
    Holding(String, String),
}

/// Checks one surface's rows and returns them sorted by their key.
///
/// # Errors
///
/// The first fault found, as the gateway reports it.
pub fn validate_surface(
    rows: &Value,
    side: Side,
    surface: Surface,
) -> Result<Vec<Map<String, Value>>, InvalidInput> {
    validated_rows(rows, side, surface)
}

fn validated_rows(rows: &Value, side: Side, surface: Surface) -> Result<Rows, InvalidInput> {
    let fail = |fault| InvalidInput {
        side,
        surface,
        fault,
    };
    let Value::Array(items) = rows else {
        return Err(fail(InputFault::NotRows));
    };
    let mut keyed: Vec<(Key, Map<String, Value>)> = Vec::with_capacity(items.len());
    for (index, row) in items.iter().enumerate() {
        let mut converted = row_mapping(row).ok_or_else(|| fail(InputFault::NotARow(index)))?;
        if surface == Surface::Orders {
            canonicalise_order_aliases(&mut converted);
        }
        let key = validate_row(&converted, side, surface, index).map_err(fail)?;
        if keyed.iter().any(|(seen, _)| *seen == key) {
            return Err(fail(InputFault::Duplicate(index)));
        }
        keyed.push((key, converted));
    }
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(keyed.into_iter().map(|(_, row)| row).collect())
}

/// The gateway's `_row_mapping` for a JSON row: an object, or a list of
/// `[text, value]` pairs or two-character texts (as `dict()` reads them).
/// Any other row is refused (register: `reconcile-row-shapes`).
fn row_mapping(row: &Value) -> Option<Map<String, Value>> {
    match row {
        Value::Object(map) => Some(map.clone()),
        Value::Array(items) => {
            let mut map = Map::new();
            for item in items {
                let (key, value) = match item {
                    Value::Array(pair) if pair.len() == 2 => match &pair[0] {
                        Value::String(key) => (key.clone(), pair[1].clone()),
                        _ => return None,
                    },
                    Value::String(text) if text.chars().count() == 2 => {
                        let mut chars = text.chars();
                        let first = chars.next().map(String::from)?;
                        let second = chars.next().map(String::from)?;
                        (first, Value::String(second))
                    }
                    _ => return None,
                };
                map.insert(key, value);
            }
            Some(map)
        }
        _ => None,
    }
}

fn canonicalise_order_aliases(row: &mut Map<String, Value>) {
    if !row.contains_key("orderid")
        && let Some(id) = row.get("order_id").cloned()
    {
        row.insert("orderid".to_owned(), id);
    }
    row.remove("order_id");
    if !row.contains_key("price_type")
        && let Some(kind) = row.get("pricetype").cloned()
    {
        row.insert("price_type".to_owned(), kind);
    }
    row.remove("pricetype");
}

/// `str(row.get(key, "") or "").strip()` while a row is checked.
fn text(row: &Map<String, Value>, key: &str) -> String {
    py_strip(&text_or_empty(row.get(key))).to_owned()
}

/// The same once the row is frozen as evidence, as the diffs read it: a list
/// reads as a tuple, a dict as a `mappingproxy`.
fn frozen(row: &Map<String, Value>, key: &str) -> String {
    py_strip(&frozen_text_or_empty(row.get(key))).to_owned()
}

fn order_id_with(
    row: &Map<String, Value>,
    read: fn(&Map<String, Value>, &str) -> String,
) -> String {
    let id = read(row, "orderid");
    if id.is_empty() {
        read(row, "order_id")
    } else {
        id
    }
}

fn order_id(row: &Map<String, Value>) -> String {
    order_id_with(row, text)
}

const ORDER_TEXT: [&str; 9] = [
    "status",
    "symbol",
    "exchange",
    "product",
    "action",
    "price_type",
    "variety",
    "validity",
    "strategy",
];
const ORDER_NUMBERS: [&str; 5] = [
    "quantity",
    "filled_quantity",
    "price",
    "trigger_price",
    "average_price",
];

fn required_text(
    row: &Map<String, Value>,
    key: &'static str,
    index: usize,
) -> Result<String, InputFault> {
    let value = text(row, key);
    if value.is_empty() {
        Err(InputFault::MissingText(index, key))
    } else {
        Ok(value)
    }
}

fn validated_quantity(
    row: &Map<String, Value>,
    key: &'static str,
    index: usize,
    allow_negative: bool,
    required: bool,
) -> Result<f64, InputFault> {
    let Some(value) = row.get(key) else {
        return if required {
            Err(InputFault::MissingNumber(index, key))
        } else {
            Ok(0.0)
        };
    };
    match value {
        Value::Null => return Err(InputFault::BlankNumber(index, key)),
        Value::String(text) if py_strip(text).is_empty() => {
            return Err(InputFault::BlankNumber(index, key));
        }
        Value::Bool(_) => return Err(InputFault::NotFinite(index, key)),
        _ => {}
    }
    let number = py_float(value)
        .filter(|f| f.is_finite())
        .ok_or(InputFault::NotFinite(index, key))?;
    if !allow_negative && number < 0.0 {
        return Err(InputFault::Negative(index, key));
    }
    Ok(number)
}

fn validate_row(
    row: &Map<String, Value>,
    side: Side,
    surface: Surface,
    index: usize,
) -> Result<Key, InputFault> {
    match surface {
        Surface::Orders => {
            let id = order_id(row);
            if id.is_empty() {
                return Err(InputFault::NoOrderId(index));
            }
            let (quantity, filled) = if side == Side::Broker {
                for field in ORDER_TEXT {
                    required_text(row, field, index)?;
                }
                let mut numbers = [0.0; 5];
                for (slot, field) in numbers.iter_mut().zip(ORDER_NUMBERS) {
                    *slot = validated_quantity(row, field, index, false, true)?;
                }
                (numbers[0], numbers[1])
            } else {
                required_text(row, "status", index)?;
                let quantity = validated_quantity(row, "quantity", index, false, true)?;
                let filled = validated_quantity(row, "filled_quantity", index, false, false)?;
                (quantity, filled)
            };
            if filled > quantity {
                return Err(InputFault::OverFilled(index));
            }
            Ok(Key::Order(id))
        }
        Surface::Positions => {
            let symbol = required_text(row, "symbol", index)?.to_uppercase();
            let exchange = required_text(row, "exchange", index)?.to_uppercase();
            let product = required_text(row, "product", index)?.to_uppercase();
            validated_quantity(row, "quantity", index, true, true)?;
            Ok(Key::Position(symbol, exchange, product))
        }
        Surface::Holdings => {
            let symbol = required_text(row, "symbol", index)?.to_uppercase();
            let exchange = required_text(row, "exchange", index)?.to_uppercase();
            validated_quantity(row, "quantity", index, false, true)?;
            Ok(Key::Holding(symbol, exchange))
        }
    }
}

/// `float(str(row.get(key, 0) or 0))`, 0 where that raises.
fn qty(row: &Map<String, Value>, key: &str) -> f64 {
    match row.get(key) {
        Some(value) if super::py::truthy(value) => {
            crate::brokers::reads::pyvalue::parse_float(&py_str(value)).unwrap_or(0.0)
        }
        _ => 0.0,
    }
}

fn qty_equal(a: f64, b: f64) -> bool {
    // math.isclose(a, b, rel_tol=0.0, abs_tol=1e-9)
    a == b || (a - b).abs() <= 1e-9
}

/// The gateway's `normalise_order_status`: the status table's code for the
/// (already stripped) text, with a partly filled open order read as
/// `PARTIALLY_FILLED`; blank text is `UNKNOWN`.
#[must_use]
pub fn normalise_order_status(raw: &str, quantity: f64, filled_quantity: f64) -> OrderStatus {
    let raw = py_strip(raw);
    if raw.is_empty() {
        return OrderStatus::Unknown;
    }
    let (requested, filled) = whole_quantities(quantity, filled_quantity);
    OrderStatus::from_broker(raw, requested, filled)
}

/// The two quantities as whole numbers in one unit, as the gateway hands them
/// to the status table: each float's shortest text read as a decimal, both
/// scaled by ten to the larger count of places (nine at most) and truncated;
/// `(0, 0)` for anything not finite or at 2^62 or past it.
fn whole_quantities(quantity: f64, filled: f64) -> (i64, i64) {
    let (Some(a), Some(b)) = (repr_decimal(quantity), repr_decimal(filled)) else {
        return (0, 0);
    };
    let places = 0.max(-a.2).max(-b.2).min(9);
    let scale = |(negative, coefficient, exponent): (bool, u128, i32)| -> Option<i64> {
        let shift = exponent + places;
        let magnitude = if shift >= 0 {
            10_u128
                .checked_pow(u32::try_from(shift).ok()?)
                .and_then(|p| coefficient.checked_mul(p))?
        } else {
            match 10_u128.checked_pow(shift.unsigned_abs()) {
                Some(p) => coefficient / p,
                None => 0,
            }
        };
        if magnitude >= 1 << 62 {
            return None;
        }
        let value = i64::try_from(magnitude).ok()?;
        Some(if negative { -value } else { value })
    };
    match (scale(a), scale(b)) {
        (Some(x), Some(y)) => (x, y),
        _ => (0, 0),
    }
}

/// `Decimal(str(value))` for a finite float: sign, coefficient and exponent.
fn repr_decimal(value: f64) -> Option<(bool, u128, i32)> {
    if !value.is_finite() {
        return None;
    }
    let text = crate::brokers::reads::pyvalue::float_repr(value);
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.as_str()),
    };
    let (mantissa, exponent) = match text.split_once('e') {
        Some((m, e)) => (m, e.parse::<i32>().ok()?),
        None => (text, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    let coefficient = digits.parse::<u128>().ok()?;
    let places = i32::try_from(fraction.len()).ok()?;
    Some((negative, coefficient, exponent - places))
}

fn order_status(row: &Map<String, Value>) -> OrderStatus {
    normalise_order_status(
        &frozen(row, "status"),
        qty(row, "quantity"),
        qty(row, "filled_quantity"),
    )
}

fn index_orders(rows: &[Map<String, Value>]) -> Vec<(String, &Map<String, Value>)> {
    let mut out: Vec<(String, &Map<String, Value>)> = Vec::new();
    for row in rows {
        let id = order_id_with(row, frozen);
        if id.is_empty() {
            continue;
        }
        match out.iter_mut().find(|(seen, _)| *seen == id) {
            Some(slot) => slot.1 = row,
            None => out.push((id, row)),
        }
    }
    out
}

fn find_order<'a>(
    rows: &[(String, &'a Map<String, Value>)],
    id: &str,
) -> Option<&'a Map<String, Value>> {
    rows.iter()
        .find(|(seen, _)| seen == id)
        .map(|(_, row)| *row)
}

fn union_sorted<K: Ord + Clone>(a: &[(K, f64)], b: &[(K, f64)]) -> Vec<K> {
    let mut keys: Vec<K> = a.iter().chain(b).map(|(k, _)| k.clone()).collect();
    keys.sort();
    keys.dedup();
    keys
}

/// Diffs validated order rows by order id. A matched order can give both a
/// status and a quantity diff; statuses are compared through
/// [`normalise_order_status`].
#[must_use]
pub fn diff_orders(broker: &[Map<String, Value>], local: &[Map<String, Value>]) -> Vec<OrderDiff> {
    let broker = index_orders(broker);
    let local = index_orders(local);
    let mut ids: Vec<&String> = broker.iter().chain(&local).map(|(id, _)| id).collect();
    ids.sort();
    ids.dedup();
    let mut diffs = Vec::new();
    for id in ids {
        let (broker_row, local_row) = (find_order(&broker, id), find_order(&local, id));
        let (broker_row, local_row) = match (broker_row, local_row) {
            (None, Some(local_only)) => {
                diffs.push(OrderDiff {
                    order_id: id.clone(),
                    symbol: frozen(local_only, "symbol"),
                    discrepancy: Discrepancy::OnlyInFlinttrade,
                    severity: Severity::Critical,
                    flinttrade_status: Some(order_status(local_only)),
                    broker_status: None,
                    detail: String::new(),
                });
                continue;
            }
            (Some(broker_only), None) => {
                diffs.push(OrderDiff {
                    order_id: id.clone(),
                    symbol: frozen(broker_only, "symbol"),
                    discrepancy: Discrepancy::OnlyOnBroker,
                    severity: Severity::Warning,
                    flinttrade_status: None,
                    broker_status: Some(order_status(broker_only)),
                    detail: String::new(),
                });
                continue;
            }
            (Some(b), Some(l)) => (b, l),
            (None, None) => continue,
        };
        let local_status = order_status(local_row);
        let broker_status = order_status(broker_row);
        let symbol = frozen(broker_row, "symbol");
        if local_status != broker_status {
            diffs.push(OrderDiff {
                order_id: id.clone(),
                symbol: symbol.clone(),
                discrepancy: Discrepancy::StatusMismatch,
                severity: Severity::Warning,
                flinttrade_status: Some(local_status),
                broker_status: Some(broker_status),
                detail: String::new(),
            });
        }
        let mut details = Vec::new();
        for field in ["quantity", "filled_quantity"] {
            let (l, b) = (qty(local_row, field), qty(broker_row, field));
            if !qty_equal(l, b) {
                details.push(format!(
                    "{field}: flinttrade={} broker={}",
                    format_g(l),
                    format_g(b)
                ));
            }
        }
        if !details.is_empty() {
            diffs.push(OrderDiff {
                order_id: id.clone(),
                symbol,
                discrepancy: Discrepancy::QtyMismatch,
                severity: Severity::Warning,
                flinttrade_status: Some(local_status),
                broker_status: Some(broker_status),
                detail: details.join("; "),
            });
        }
    }
    diffs
}

fn upper(row: &Map<String, Value>, key: &str) -> String {
    frozen(row, key).to_uppercase()
}

/// Rows with a quantity, last row winning a key, as `(key, quantity)`.
fn non_flat<K: PartialEq>(
    rows: &[Map<String, Value>],
    key: impl Fn(&Map<String, Value>) -> K,
) -> Vec<(K, f64)> {
    let mut out: Vec<(K, f64)> = Vec::new();
    for row in rows {
        let quantity = qty(row, "quantity");
        if qty_equal(quantity, 0.0) {
            continue;
        }
        let k = key(row);
        match out.iter_mut().find(|(seen, _)| *seen == k) {
            Some(slot) => slot.1 = quantity,
            None => out.push((k, quantity)),
        }
    }
    out
}

fn compare_keyed<K: Ord + Clone>(
    broker: &[(K, f64)],
    local: &[(K, f64)],
) -> Vec<(K, f64, f64, Discrepancy)> {
    let get = |rows: &[(K, f64)], key: &K| {
        rows.iter()
            .find(|(seen, _)| seen.cmp(key) == Ordering::Equal)
            .map(|(_, q)| *q)
    };
    let mut out = Vec::new();
    for key in union_sorted(broker, local) {
        let (b, l) = (get(broker, &key), get(local, &key));
        let discrepancy = match (b, l) {
            (Some(_), None) => Discrepancy::OnlyOnBroker,
            (None, Some(_)) => Discrepancy::OnlyInFlinttrade,
            (Some(b), Some(l)) if !qty_equal(l, b) => Discrepancy::QtyMismatch,
            _ => continue,
        };
        out.push((key, l.unwrap_or(0.0), b.unwrap_or(0.0), discrepancy));
    }
    out
}

/// Diffs validated position rows by symbol, exchange and product after
/// dropping flat rows. Every position discrepancy is critical.
#[must_use]
pub fn diff_positions(
    broker: &[Map<String, Value>],
    local: &[Map<String, Value>],
) -> Vec<PositionDiff> {
    let key = |row: &Map<String, Value>| {
        (
            upper(row, "symbol"),
            upper(row, "exchange"),
            upper(row, "product"),
        )
    };
    compare_keyed(&non_flat(broker, key), &non_flat(local, key))
        .into_iter()
        .map(
            |((symbol, exchange, product), flinttrade_qty, broker_qty, discrepancy)| PositionDiff {
                symbol,
                exchange,
                product,
                flinttrade_qty,
                broker_qty,
                discrepancy,
                severity: Severity::Critical,
            },
        )
        .collect()
}

/// Diffs validated holding rows by symbol and exchange after dropping flat
/// rows. Every holding discrepancy is a warning.
#[must_use]
pub fn diff_holdings(
    broker: &[Map<String, Value>],
    local: &[Map<String, Value>],
) -> Vec<HoldingDiff> {
    let key = |row: &Map<String, Value>| (upper(row, "symbol"), upper(row, "exchange"));
    compare_keyed(&non_flat(broker, key), &non_flat(local, key))
        .into_iter()
        .map(
            |((symbol, exchange), flinttrade_qty, broker_qty, discrepancy)| HoldingDiff {
                symbol,
                exchange,
                flinttrade_qty,
                broker_qty,
                discrepancy,
                severity: Severity::Warning,
            },
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_quantities_scale_together() {
        assert_eq!(whole_quantities(10.0, 4.0), (100, 40));
        assert_eq!(whole_quantities(1.5, 0.25), (150, 25));
        assert_eq!(whole_quantities(1e20, 1.0), (0, 0));
        assert_eq!(whole_quantities(f64::NAN, 1.0), (0, 0));
        assert_eq!(whole_quantities(-10.0, -4.0), (-100, -40));
    }
}
