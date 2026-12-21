//! The engine's snapshot comparison (`flinttrade_engine.reconciliation`):
//! `ReconciliationEngine.reconcile_positions` and `reconcile_orders`, and the
//! external closes `BackgroundReconciler` reports.
//!
//! It is older than the gateway's report ([`super::report`]) and nothing in
//! the engine calls it today; it is ported so the cut-over keeps its rules.
//! It only compares: a position FlintTrade holds that the broker no longer
//! lists is reported as closed outside FlintTrade (`closed_manual`), and the
//! caller decides what to do. Prices are exact decimals here (register:
//! `reconcile-price-decimal`).

use rust_decimal::Decimal;
use serde_json::{Map, Value};

use super::py::{py_float, py_str};
use crate::brokers::reads::pydecimal::{Parsed, PyDecimal};
use crate::brokers::reads::pyvalue::{float_repr, py_strip};

crate::codes::codes! {
    /// What one comparison found.
    MismatchKind, "snapshot mismatch" {
        /// The broker has it and FlintTrade does not.
        MissingInLocal => "missing_in_local",
        /// FlintTrade has a working order the broker does not.
        MissingInBroker => "missing_in_broker",
        /// The quantities differ.
        QuantityMismatch => "quantity_mismatch",
        /// The order statuses differ.
        StatusMismatch => "status_mismatch",
        /// The average prices differ by more than the tolerance.
        PriceMismatch => "price_mismatch",
        /// FlintTrade holds a position the broker no longer lists: it was
        /// closed outside FlintTrade.
        ClosedManual => "closed_manual",
    }
}

/// A value one side reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observed {
    /// A whole quantity.
    Quantity(i128),
    /// An order status, upper-cased.
    Status(String),
    /// An average price.
    Price(Decimal),
}

/// One mismatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    /// What was found.
    pub kind: MismatchKind,
    /// The position's symbol (empty for orders).
    pub symbol: String,
    /// The order id (empty for positions).
    pub order_id: String,
    /// The broker's value, when it has one here.
    pub broker_value: Option<Observed>,
    /// FlintTrade's value, when it has one here.
    pub local_value: Option<Observed>,
    /// The key of a missing row, or the price difference.
    pub detail: Detail,
}

/// The extra fact a mismatch carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detail {
    /// Nothing more.
    None,
    /// The row's key (`SYMBOL:EXCHANGE:PRODUCT`, or the order id).
    Key(String),
    /// The relative price difference, `|broker - local| / broker`.
    Difference(Decimal),
}

/// The comparison's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison {
    /// How many broker rows were checked.
    pub checked: usize,
    /// What differs, in key order.
    pub mismatches: Vec<Mismatch>,
}

/// Why a snapshot could not be compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotFault {
    /// A position row without a symbol.
    NoSymbol,
    /// An order row without an order id.
    NoOrderId,
    /// Two rows with one key.
    Duplicate,
    /// A quantity that is not a number.
    QuantityNotInteger,
    /// A quantity that is not a finite whole number.
    QuantityNotWhole,
    /// A price that is not a number (or is out of a decimal's range).
    InvalidNumber,
    /// A price that is infinite or not a number.
    NonFinite,
}

/// A tolerance below zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadTolerance;

/// How far apart two average prices may be, in percent of the broker's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tolerance(Decimal);

impl Tolerance {
    /// A tolerance of `percent` percent.
    ///
    /// # Errors
    ///
    /// [`BadTolerance`] for a negative tolerance.
    pub fn new(percent: Decimal) -> Result<Self, BadTolerance> {
        if percent < Decimal::ZERO {
            Err(BadTolerance)
        } else {
            Ok(Self(percent))
        }
    }

    /// The tolerance in percent.
    #[must_use]
    pub const fn percent(self) -> Decimal {
        self.0
    }
}

impl Default for Tolerance {
    /// The engine's default, 0.1 %.
    fn default() -> Self {
        Self(Decimal::new(1, 1))
    }
}

const TERMINAL: [&str; 4] = ["COMPLETE", "CANCELLED", "REJECTED", "EXPIRED"];

struct Observation {
    identity: String,
    symbol: String,
    quantity: i128,
    price: Decimal,
    status: String,
}

/// The first of `names` that holds something other than null or `""`.
fn field<'a>(row: Option<&'a Map<String, Value>>, names: &[&str]) -> Option<&'a Value> {
    let row = row?;
    names.iter().find_map(|name| {
        row.get(*name)
            .filter(|v| !v.is_null() && v.as_str() != Some(""))
    })
}

fn field_text(row: Option<&Map<String, Value>>, names: &[&str]) -> String {
    field(row, names).map(py_str).unwrap_or_default()
}

fn quantity(row: Option<&Map<String, Value>>) -> Result<i128, SnapshotFault> {
    let raw = field(row, &["quantity", "qty"]);
    let text = match raw {
        None => "0".to_owned(),
        Some(Value::Bool(_)) => return Err(SnapshotFault::QuantityNotInteger),
        Some(value) => py_str(value),
    };
    match PyDecimal::parse(&text) {
        Parsed::Invalid => Err(SnapshotFault::QuantityNotInteger),
        Parsed::NotFinite => Err(SnapshotFault::QuantityNotWhole),
        Parsed::Finite(number) => {
            if !number.is_integral() {
                return Err(SnapshotFault::QuantityNotWhole);
            }
            // Past i128 is refused (register: `reconcile-price-decimal`).
            number
                .int_text()
                .parse::<i128>()
                .map_err(|_| SnapshotFault::QuantityNotWhole)
        }
    }
}

fn price(row: Option<&Map<String, Value>>) -> Result<Decimal, SnapshotFault> {
    let raw = field(row, &["average_price", "avg_price"]);
    let number = match raw {
        None => 0.0,
        Some(Value::Bool(_)) => return Err(SnapshotFault::InvalidNumber),
        Some(value) => py_float(value).ok_or(SnapshotFault::InvalidNumber)?,
    };
    if !number.is_finite() {
        return Err(SnapshotFault::NonFinite);
    }
    let text = float_repr(number);
    let parsed = if text.contains('e') {
        Decimal::from_scientific(&text)
    } else {
        text.parse::<Decimal>()
    };
    parsed.map_err(|_| SnapshotFault::InvalidNumber)
}

fn project(rows: &[Value], positions: bool) -> Result<Vec<Observation>, SnapshotFault> {
    let mut projected: Vec<Observation> = Vec::with_capacity(rows.len());
    for row in rows {
        let row = row.as_object();
        let symbol = py_strip(&field_text(row, &["symbol"])).to_uppercase();
        let identity = if positions {
            if symbol.is_empty() {
                return Err(SnapshotFault::NoSymbol);
            }
            format!(
                "{symbol}:{}:{}",
                field_text(row, &["exchange"]).to_uppercase(),
                field_text(row, &["product"]).to_uppercase()
            )
        } else {
            let identity = py_strip(&field_text(row, &["orderid", "order_id"])).to_owned();
            if identity.is_empty() {
                return Err(SnapshotFault::NoOrderId);
            }
            identity
        };
        if projected.iter().any(|o| o.identity == identity) {
            return Err(SnapshotFault::Duplicate);
        }
        let quantity = quantity(row)?;
        let (price, status) = if positions {
            (price(row)?, String::new())
        } else {
            (Decimal::ZERO, field_text(row, &["status"]).to_uppercase())
        };
        projected.push(Observation {
            identity,
            symbol,
            quantity,
            price,
            status,
        });
    }
    Ok(projected)
}

fn compare(
    broker: &[Value],
    local: &[Value],
    positions: bool,
    tolerance: Tolerance,
) -> Result<Comparison, SnapshotFault> {
    let tolerance = tolerance.percent() / Decimal::ONE_HUNDRED;
    let actual = project(broker, positions)?;
    let recorded = project(local, positions)?;
    let mut identities: Vec<&str> = actual
        .iter()
        .chain(&recorded)
        .map(|o| o.identity.as_str())
        .collect();
    identities.sort_unstable();
    identities.dedup();
    let find = |rows: &'_ [Observation], id: &str| -> Option<usize> {
        rows.iter().position(|o| o.identity == id)
    };
    let mut mismatches = Vec::new();
    for identity in identities {
        let left = find(&actual, identity).map(|i| &actual[i]);
        let right = find(&recorded, identity).map(|i| &recorded[i]);
        let symbol = left.or(right).map(|o| o.symbol.clone()).unwrap_or_default();
        let (label_symbol, label_order) = if positions {
            (symbol, String::new())
        } else {
            (String::new(), identity.to_owned())
        };
        let mismatch = |kind, broker_value, local_value, detail| Mismatch {
            kind,
            symbol: label_symbol.clone(),
            order_id: label_order.clone(),
            broker_value,
            local_value,
            detail,
        };
        let (left, right) = match (left, right) {
            (None, Some(right)) => {
                if positions && right.quantity != 0 {
                    mismatches.push(mismatch(
                        MismatchKind::ClosedManual,
                        None,
                        Some(Observed::Quantity(right.quantity)),
                        Detail::Key(identity.to_owned()),
                    ));
                } else if !positions && !TERMINAL.contains(&right.status.as_str()) {
                    mismatches.push(mismatch(
                        MismatchKind::MissingInBroker,
                        None,
                        Some(Observed::Status(right.status.clone())),
                        Detail::None,
                    ));
                }
                continue;
            }
            (Some(left), None) => {
                let value = if positions {
                    Observed::Quantity(left.quantity)
                } else {
                    Observed::Status(left.status.clone())
                };
                mismatches.push(mismatch(
                    MismatchKind::MissingInLocal,
                    Some(value),
                    None,
                    Detail::Key(identity.to_owned()),
                ));
                continue;
            }
            (Some(left), Some(right)) => (left, right),
            (None, None) => continue,
        };
        if !positions && left.status != right.status {
            mismatches.push(mismatch(
                MismatchKind::StatusMismatch,
                Some(Observed::Status(left.status.clone())),
                Some(Observed::Status(right.status.clone())),
                Detail::None,
            ));
        }
        if left.quantity != right.quantity {
            mismatches.push(mismatch(
                MismatchKind::QuantityMismatch,
                Some(Observed::Quantity(left.quantity)),
                Some(Observed::Quantity(right.quantity)),
                Detail::None,
            ));
        }
        if positions
            && left.quantity == right.quantity
            && right.quantity != 0
            && left.price > Decimal::ZERO
            && right.price > Decimal::ZERO
        {
            let difference = (left.price - right.price).abs() / left.price;
            if difference > tolerance {
                mismatches.push(mismatch(
                    MismatchKind::PriceMismatch,
                    Some(Observed::Price(left.price)),
                    Some(Observed::Price(right.price)),
                    Detail::Difference(difference),
                ));
            }
        }
    }
    Ok(Comparison {
        checked: actual.len(),
        mismatches,
    })
}

/// Compares broker positions with FlintTrade's, keyed by symbol, exchange
/// and product, average prices within the tolerance of the broker's. Prices
/// are compared only when both quantities agree and are not zero, and both
/// prices are above zero.
///
/// # Errors
///
/// [`SnapshotFault`] for a malformed row on either side (the broker's
/// first).
pub fn compare_positions(
    broker: &[Value],
    local: &[Value],
    tolerance: Tolerance,
) -> Result<Comparison, SnapshotFault> {
    compare(broker, local, true, tolerance)
}

/// Compares broker orders with FlintTrade's by order id: status (upper-cased,
/// not trimmed) and quantity. A FlintTrade order the broker does not list is
/// reported only while it is not complete, cancelled, rejected or expired.
///
/// # Errors
///
/// [`SnapshotFault`] for a malformed row on either side.
pub fn compare_orders(broker: &[Value], local: &[Value]) -> Result<Comparison, SnapshotFault> {
    compare(broker, local, false, Tolerance(Decimal::ZERO))
}

/// The positions closed outside FlintTrade, as `BackgroundReconciler` hands
/// them to its callback: symbol and FlintTrade's quantity.
#[must_use]
pub fn external_closes(comparison: &Comparison) -> Vec<(String, i128)> {
    comparison
        .mismatches
        .iter()
        .filter(|m| m.kind == MismatchKind::ClosedManual)
        .filter_map(|m| match m.local_value {
            Some(Observed::Quantity(q)) => Some((m.symbol.clone(), q)),
            _ => None,
        })
        .collect()
}
