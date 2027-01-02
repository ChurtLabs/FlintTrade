//! Upstox's order book, GTT book and positions, read into the
//! [`Snapshot`] the emergency close is planned from
//! ([`flatten`](crate::flatten)).

use flinttrade_core::brokers::OrderStatus;
use flinttrade_core::brokers::upstox::from_upstox_order_status;
use flinttrade_core::codes::{Product, Side};
use rust_decimal::Decimal;
use serde_json::Value;

use super::book;
use super::mapping::{is_gtt_order_id, rows};
use crate::error::WriteError;
use crate::flatten::{
    BookOrder, Contract, Position, Snapshot, Style, add_position, ids_are_distinct, waiting,
};
use crate::gated::is_canonical_order_id;

/// Upstox closes a commodity or a currency segment itself.
static STYLE: Style = Style {
    tag_start: "FTE-",
    tag_joint: "-",
    uncounted: |token| uncounted_segment(token).is_some(),
    swept: uncounted_segment,
    only_closes: false,
};

/// The Upstox segment an instrument key names, when it is a commodity's or
/// a currency's.
fn uncounted_segment(token: &str) -> Option<&str> {
    let (segment, _) = token.split_once('|')?;
    (segment.starts_with("MCX")
        || segment.starts_with("NCDEX")
        || matches!(segment, "NSE_COM" | "NCD_FO" | "BCD_FO"))
    .then_some(segment)
}

fn named(text: String) -> Result<String, WriteError> {
    if text.trim().is_empty() {
        Err(WriteError::ReadInvalid)
    } else {
        Ok(text)
    }
}

/// Whether an order may still fill, and whether it was refused. A status
/// Upstox does not document may still fill.
fn standing(status: &str, quantity: i64, filled: i64) -> (bool, bool) {
    match from_upstox_order_status(status, Decimal::from(quantity), Decimal::from(filled)) {
        Ok(OrderStatus::Rejected) => (false, true),
        Ok(OrderStatus::Complete | OrderStatus::Cancelled) => (false, false),
        Ok(_) => (true, false),
        Err(_) => (
            !status.trim().to_lowercase().starts_with("cancelled"),
            false,
        ),
    }
}

fn order(row: &Value) -> Result<BookOrder, WriteError> {
    let read = book::order(row)?;
    let (live, refused) = standing(&read.status, read.quantity, read.filled);
    if live && !is_canonical_order_id(&read.id) {
        return Err(WriteError::ReadInvalid);
    }
    let buys = match read.side.to_uppercase().as_str() {
        "BUY" => true,
        "SELL" => false,
        _ => return Err(WriteError::ReadInvalid),
    };
    Ok(BookOrder {
        id: read.id,
        contract: Contract {
            token: named(read.token)?,
            product: read.product.map_or("", Product::code).to_owned(),
        },
        buys,
        quantity: read.quantity,
        filled: read.filled,
        live,
        refused,
        tag: read.tag,
        variety: None,
    })
}

/// Whether a row that cannot be read is about an order that is over, filled
/// nothing and is not ours.
fn irrelevant_order(row: &Value) -> bool {
    let text = |key: &str| row.get(key).and_then(Value::as_str).unwrap_or_default();
    let unfilled = row
        .get("filled_quantity")
        .is_none_or(|filled| filled.is_null() || filled.as_i64() == Some(0));
    !text("status").is_empty()
        && !standing(text("status"), 0, 0).0
        && unfilled
        && !STYLE.tags(text("tag"))
}

fn position(row: &Value) -> Result<Position, WriteError> {
    let read = book::position(row)?;
    Ok(Position {
        contract: Contract {
            token: named(read.token)?,
            product: read
                .product
                .ok_or(WriteError::ReadInvalid)?
                .code()
                .to_owned(),
        },
        symbol: named(read.symbol)?,
        exchange: named(read.exchange)?.to_uppercase(),
        net: read.quantity,
        day: read.day,
        most: None,
    })
}

/// The day's orders, without the ones that cannot matter.
fn orders_of(answer: &Value) -> Result<Vec<BookOrder>, WriteError> {
    rows(answer)?
        .iter()
        .map(|row| (row, order(row)))
        .filter(|(row, read)| read.is_ok() || !irrelevant_order(row))
        .map(|(_, read)| read)
        .collect()
}

/// Reads the order book, positions and GTT book answers. `mtf` is the
/// margin-trading positions; each is `None` when it could not be read.
///
/// # Errors
///
/// [`WriteError::ReadInvalid`] when a row that may matter cannot be read: an
/// account that cannot be read whole is not planned for.
pub(super) fn snapshot(
    orders: &Value,
    gtt: Option<&Value>,
    positions: &Value,
    mtf: Option<&Value>,
) -> Result<Snapshot, WriteError> {
    let orders = orders_of(orders)?;
    if !ids_are_distinct(&orders) {
        return Err(WriteError::ReadInvalid);
    }
    let triggers = gtt.and_then(|answer| rows(answer).ok());
    let gtt: Vec<_> = triggers
        .into_iter()
        .flatten()
        .filter_map(|row| row.get("gtt_order_id")?.as_str())
        .filter(|id| is_gtt_order_id(id) && is_canonical_order_id(id))
        .map(|id| (id.to_owned(), None))
        .collect();
    let gtt_read = triggers.is_some_and(|rows| rows.len() == gtt.len());
    let mut held = positions_of(positions)?;
    let mtf = mtf.and_then(|answer| positions_of(answer).ok());
    if let Some(mtf) = &mtf {
        // One the day's positions show too is the same one.
        held.retain(|row| !mtf.iter().any(|other| other.contract == row.contract));
        held.extend(mtf.iter().cloned());
    }
    Ok(Snapshot {
        style: &STYLE,
        orders,
        gtt,
        positions: held,
        read_whole: gtt_read && mtf.is_some(),
    })
}

/// The positions, the rows of one instrument and product added up (an
/// intraday and a cover position are both MIS).
fn positions_of(answer: &Value) -> Result<Vec<Position>, WriteError> {
    let mut held: Vec<Position> = Vec::new();
    for row in rows(answer)? {
        let row = match position(row) {
            // Nothing is open in it, whatever it is.
            Err(_) if row.get("quantity").and_then(Value::as_i64) == Some(0) => continue,
            read => read?,
        };
        add_position(&mut held, row)?;
    }
    Ok(held)
}

/// The net units open in one instrument and product.
///
/// # Errors
///
/// [`WriteError::ReadInvalid`] when the positions cannot be read.
pub fn open_units(positions: &Value, token: &str, product: &str) -> Result<i64, WriteError> {
    Ok(positions_of(positions)?
        .iter()
        .find(|row| row.contract.token == token && row.contract.product == product)
        .filter(|row| row.open())
        .map_or(0, |row| row.net))
}

/// The units that orders still waiting on `side` of one instrument and
/// product may yet fill.
///
/// # Errors
///
/// [`WriteError::ReadInvalid`] when an order that may matter cannot be read.
pub fn waiting_units(
    orders: &Value,
    token: &str,
    product: &str,
    side: Side,
) -> Result<i64, WriteError> {
    Ok(waiting(&orders_of(orders)?, token, product, side))
}
