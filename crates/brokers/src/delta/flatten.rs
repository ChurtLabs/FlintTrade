//! Delta's orders and positions, read into the [`Snapshot`] the emergency
//! close is planned from ([`flatten`](crate::flatten)).

use std::collections::BTreeMap;

use flinttrade_core::brokers::OrderStatus;
use flinttrade_core::brokers::delta::{
    from_delta_order_status, from_delta_order_type, from_delta_side,
};
use flinttrade_core::codes::{Exchange, Product, Side};
use rust_decimal::prelude::ToPrimitive;
use serde_json::Value;

use super::orders::Changed;
use super::reads;
use crate::error::WriteError;
use crate::flatten::{BookOrder, Contract, Position, Snapshot, Style, ids_are_distinct, waiting};
use crate::row::{Row, Stopped};

/// Delta closes everything in one call too, but skips contracts it has
/// halted and does not name the orders it makes, so it is not used.
static STYLE: Style = Style {
    tag_start: "FTE",
    tag_joint: "N",
    uncounted: |_| false,
    swept: |_| None,
    only_closes: true,
};

/// The answers one look at the account is made of.
pub(super) struct Answers {
    /// The working orders, then the exits that are over.
    pub orders: Vec<Value>,
    /// By Delta's number for the contract: its symbol, and the contracts
    /// open in it as they are now.
    pub open: BTreeMap<u64, (String, i64)>,
}

fn row(value: &Value) -> Result<Row<'_>, Stopped> {
    value.as_object().map(Row::new).ok_or("row")
}

fn contracts(row: Row<'_>, name: Stopped) -> Result<i64, Stopped> {
    let size = row.needed(name)?;
    let whole = size.is_integer().then(|| size.to_i64()).flatten();
    whole.ok_or(name)
}

fn contract(product_id: u64, symbol: &str) -> Contract {
    Contract {
        token: product_id.to_string(),
        product: reads::product(symbol).code().to_owned(),
    }
}

fn product_number(row: Row<'_>) -> Result<u64, Stopped> {
    row.id("product_id")?.parse().map_err(|_| "product_id")
}

/// The contract a row is about: Delta's number for it, and its symbol.
pub(super) fn contract_of(value: &Value) -> Result<(u64, String), WriteError> {
    let read = || {
        let row = row(value)?;
        Ok((product_number(row)?, row.text("product_symbol")?))
    };
    read().map_err(|_: Stopped| WriteError::ReadInvalid)
}

/// Whether contracts of `symbol` are held as positions; a coin bought in a
/// spot pair is not.
pub(super) fn is_contract(symbol: &str) -> bool {
    reads::product(symbol) == Product::Nrml
}

/// The contracts open, from an answer about one position; `None` when Delta
/// names no position.
pub(super) fn size(position: &Value) -> Result<Option<i64>, WriteError> {
    if position.is_null() {
        return Ok(None);
    }
    let read = || contracts(row(position)?, "size").map(Some);
    read().map_err(|_| WriteError::ReadInvalid)
}

fn order(value: &Value) -> Result<BookOrder, Stopped> {
    let row = row(value)?;
    let quantity = contracts(row, "size")?;
    let filled = quantity.saturating_sub(contracts(row, "unfilled_size")?);
    // A state Delta does not document may still fill.
    let (live, cancelled) = match row.text("state")?.as_str() {
        "closed" => (false, false),
        "cancelled" | "canceled" => (false, true),
        _ => (true, false),
    };
    let side = from_delta_side(&row.text("side")?).map_err(|_| "side")?;
    let product_id = product_number(row)?;
    Ok(BookOrder {
        id: row.id("id")?,
        contract: contract(product_id, &row.text("product_symbol")?),
        buys: side == Side::Buy,
        quantity,
        filled,
        live,
        // An exit Delta takes and then cancels unfilled found nobody to
        // trade with, or was cancelled by hand.
        refused: cancelled && filled == 0,
        tag: row.maybe("client_order_id").unwrap_or_default(),
        // A cancel has to name the contract.
        variety: Some(product_id.to_string()),
    })
}

/// The status of the order in `value`.
pub(super) fn status(value: &Value) -> Result<OrderStatus, WriteError> {
    let read = || {
        let row = row(value)?;
        let (size, unfilled) = (row.needed("size")?, row.needed("unfilled_size")?);
        from_delta_order_status(&row.text("state")?, size, unfilled).map_err(|_| "state")
    };
    read().map_err(|_: Stopped| WriteError::ReadInvalid)
}

/// What a change to the order in `value` has to know of it.
pub(super) fn changed(value: &Value) -> Result<Changed, WriteError> {
    let read = || {
        let row = row(value)?;
        let stop = row.maybe("stop_order_type").unwrap_or_default();
        Ok(Changed {
            product_id: product_number(row)?,
            kind: from_delta_order_type(&row.text("order_type")?, &stop)
                .map_err(|_| "stop_order_type")?,
            validity: row.maybe("time_in_force"),
            trails: row
                .number("trail_amount")?
                .is_some_and(|trail| !trail.is_zero()),
            post_only: matches!(value.get("post_only"), Some(Value::Bool(true)))
                || row.maybe("post_only").as_deref() == Some("true"),
        })
    };
    read().map_err(|_: Stopped| WriteError::OrderUnconfirmed)
}

/// The day's orders.
fn orders_of(answers: &[Value]) -> Result<Vec<BookOrder>, WriteError> {
    answers
        .iter()
        .map(|row| order(row).map_err(|_| WriteError::ReadInvalid))
        .collect()
}

/// The units that orders still waiting on `side` of one instrument and
/// product may yet fill.
pub(super) fn waiting_units(
    orders: &[Value],
    key: &str,
    product: &str,
    side: Side,
) -> Result<i64, WriteError> {
    Ok(waiting(&orders_of(orders)?, key, product, side))
}

/// One look at the account.
///
/// # Errors
///
/// [`WriteError::ReadInvalid`] when a row cannot be read.
pub(super) fn snapshot(answers: &Answers) -> Result<Snapshot, WriteError> {
    let orders = orders_of(&answers.orders)?;
    if !ids_are_distinct(&orders) {
        return Err(WriteError::ReadInvalid);
    }
    let positions = answers
        .open
        .iter()
        .map(|(product_id, (symbol, net))| Position {
            contract: contract(*product_id, symbol),
            symbol: symbol.clone(),
            exchange: Exchange::Crypto.code().to_owned(),
            net: *net,
            day: None,
            most: None,
        })
        .collect();
    Ok(Snapshot {
        style: &STYLE,
        orders,
        gtt: Vec::new(),
        positions,
        read_whole: true,
    })
}
