//! Kite's order book, triggers and positions, read into the
//! [`Snapshot`] the emergency close is planned from
//! ([`flatten`](crate::flatten)).
//!
//! Margin-funded shares carried from an earlier day are with the holdings;
//! today's trades in them are with the positions. Kite's documentation does
//! not say how the two move when carried shares are sold, so what is open is
//! what was carried and bought, less the larger of what the holdings call
//! used and what the positions show sold: never more than there is.

use flinttrade_core::brokers::OrderStatus;
use flinttrade_core::brokers::zerodha::from_zerodha_order_status;
use flinttrade_core::codes::Side;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde_json::Value;

use super::orders::{GTT, MOST_SLICES};
use crate::broker::InstrumentResolver;
use crate::error::WriteError;
use crate::flatten::{
    BookOrder, Contract, Position, Snapshot, Style, add_position, ids_are_distinct, waiting,
};
use crate::gated::is_canonical_order_id;
use crate::row::{Row, Stopped};

/// Kite's tag takes only letters and digits, and it has no exit-all.
static STYLE: Style = Style {
    tag_start: "FTE",
    tag_joint: "N",
    commodity: is_commodity,
    swept: |_| None,
};

/// Kite's commodity exchanges: MCX, and NSE's (`NCO`).
fn is_commodity(key: &str) -> bool {
    matches!(key.split_once(':'), Some(("MCX" | "NCO", _)))
}

const MTF: &str = "MTF";

fn units(row: Row<'_>, name: Stopped) -> Result<Option<i64>, Stopped> {
    row.number(name)?
        .map(|units| {
            units
                .is_integer()
                .then(|| units.to_i64())
                .flatten()
                .ok_or(name)
        })
        .transpose()
}

fn contract(row: Row<'_>, product: &str) -> Result<Contract, Stopped> {
    Ok(Contract {
        token: format!("{}:{}", row.text("exchange")?, row.text("tradingsymbol")?),
        product: product.to_owned(),
    })
}

/// Whether an order may still fill, and whether it was refused. A status
/// Kite does not document may still fill.
fn standing(status: &str, quantity: i64, filled: i64) -> (bool, bool) {
    match from_zerodha_order_status(status, Decimal::from(quantity), Decimal::from(filled)) {
        Ok(OrderStatus::Rejected) => (false, true),
        Ok(OrderStatus::Complete | OrderStatus::Cancelled) => (false, false),
        Ok(_) => (true, false),
        Err(_) => (
            !status.trim().to_uppercase().starts_with("CANCELLED"),
            false,
        ),
    }
}

/// The order's tag, ours when it has several.
fn tag(row: &Value) -> String {
    let several = row.get("tags").and_then(Value::as_array);
    let mut texts = several
        .into_iter()
        .flatten()
        .chain(row.get("tag"))
        .filter_map(Value::as_str);
    let ours = texts.clone().find(|text| STYLE.tags(text));
    ours.or_else(|| texts.next()).unwrap_or_default().to_owned()
}

fn order(value: &Value) -> Result<BookOrder, Stopped> {
    let row = Row::new(value.as_object().ok_or("row")?);
    let quantity = units(row, "quantity")?.unwrap_or(0);
    let filled = units(row, "filled_quantity")?.unwrap_or(0);
    let (live, refused) = standing(&row.text("status")?, quantity, filled);
    let id = row.id("order_id")?;
    if !is_canonical_order_id(&id) {
        return Err("order_id");
    }
    Ok(BookOrder {
        id,
        contract: contract(row, &row.maybe("product").unwrap_or_default())?,
        buys: match row.text("transaction_type")?.as_str() {
            "BUY" => true,
            "SELL" => false,
            _ => return Err("transaction_type"),
        },
        quantity,
        filled,
        live,
        refused,
        tag: tag(value),
        variety: Some(row.text("variety")?),
    })
}

/// Whether a row that cannot be read is about an order that is over, filled
/// nothing and is not ours.
fn irrelevant(value: &Value) -> bool {
    let status = value.get("status").and_then(Value::as_str);
    let unfilled = value
        .get("filled_quantity")
        .is_none_or(|filled| filled.is_null() || filled.as_i64() == Some(0));
    status.is_some_and(|status| !standing(status, 0, 0).0) && unfilled && !STYLE.tags(&tag(value))
}

fn position<R: InstrumentResolver>(value: &Value, names: &R) -> Result<Position, Stopped> {
    let row = Row::new(value.as_object().ok_or("row")?);
    let contract = contract(row, &row.text("product")?)?;
    let most = names
        .most_per_order(&contract.token)
        .and_then(|most| i64::try_from(most.checked_mul(MOST_SLICES)?).ok())
        .filter(|most| *most > 0);
    Ok(Position {
        symbol: row.text("tradingsymbol")?,
        exchange: row.text("exchange")?,
        net: units(row, "quantity")?.ok_or("quantity")?,
        day: units(row, "day_buy_quantity")?.zip(units(row, "day_sell_quantity")?),
        most,
        contract,
    })
}

fn list(data: Option<&Value>) -> Result<&Vec<Value>, WriteError> {
    data.and_then(Value::as_array)
        .ok_or(WriteError::ReadInvalid)
}

/// The net positions, but for margin-funded shares carried.
fn positions_of<R: InstrumentResolver>(
    data: &Value,
    names: &R,
) -> Result<Vec<Position>, WriteError> {
    let mut held = Vec::new();
    for value in list(data.get("net"))? {
        match position(value, names) {
            // Nothing is open in it, whatever it is.
            Err(_) if value.get("quantity").and_then(Value::as_i64) == Some(0) => {}
            read => add_position(&mut held, read.map_err(|_| WriteError::ReadInvalid)?)?,
        }
    }
    Ok(held)
}

/// Adds the margin-funded shares carried from an earlier day.
fn add_funded(held: &mut Vec<Position>, holdings: &Value) -> Result<(), WriteError> {
    for value in list(Some(holdings))? {
        let read = || {
            let row = Row::new(value.as_object().ok_or("row")?);
            let Some(part) = row.part("mtf")? else {
                return Ok(None);
            };
            let carried = units(part, "quantity")?.unwrap_or(0);
            if carried == 0 {
                return Ok(None);
            }
            let used = units(part, "used_quantity")?.unwrap_or(0);
            Ok(Some((contract(row, MTF)?, carried, used, row)))
        };
        let Some((contract, carried, used, row)) =
            read().map_err(|_: Stopped| WriteError::ReadInvalid)?
        else {
            continue;
        };
        if let Some(today) = held.iter_mut().find(|held| held.contract == contract) {
            let (bought, sold) = today.day.ok_or(WriteError::ReadInvalid)?;
            // One the positions carry too is the same one.
            if today.net == bought.saturating_sub(sold) {
                today.net = carried
                    .saturating_add(bought)
                    .saturating_sub(used.max(sold))
                    .max(0);
            }
            continue;
        }
        held.push(Position {
            symbol: row.maybe("tradingsymbol").unwrap_or_default(),
            exchange: row.maybe("exchange").unwrap_or_default(),
            net: carried.saturating_sub(used).max(0),
            day: Some((0, 0)),
            most: None,
            contract,
        });
    }
    Ok(())
}

/// Whether a trigger may still place an order. One in a state Kite does not
/// document may.
fn may_trigger(status: &str) -> bool {
    !matches!(
        status,
        "triggered" | "disabled" | "expired" | "cancelled" | "rejected" | "deleted"
    )
}

/// The day's orders, without the ones that cannot matter.
fn orders_of(orders: &Value) -> Result<Vec<BookOrder>, WriteError> {
    list(Some(orders))?
        .iter()
        .map(|row| (row, order(row)))
        .filter(|(row, read)| read.is_ok() || !irrelevant(row))
        .map(|(_, read)| read.map_err(|_| WriteError::ReadInvalid))
        .collect()
}

/// The units that orders still waiting on `side` of one instrument and
/// product may yet fill.
pub(super) fn waiting_units(
    orders: &Value,
    key: &str,
    product: &str,
    side: Side,
) -> Result<i64, WriteError> {
    Ok(waiting(&orders_of(orders)?, key, product, side))
}

/// One read of the account. `holdings` is `None` when they could not be
/// read.
///
/// # Errors
///
/// [`WriteError::ReadInvalid`] when a row that may matter cannot be read.
pub(super) fn snapshot<R: InstrumentResolver>(
    orders: &Value,
    triggers: &Value,
    positions: &Value,
    holdings: Option<&Value>,
    names: &R,
) -> Result<Snapshot, WriteError> {
    let orders = orders_of(orders)?;
    if !ids_are_distinct(&orders) {
        return Err(WriteError::ReadInvalid);
    }
    let mut gtt = Vec::new();
    for row in list(Some(triggers))? {
        if row
            .get("status")
            .and_then(Value::as_str)
            .is_none_or(may_trigger)
        {
            let id = row.get("id").and_then(Value::as_u64);
            gtt.push(id.ok_or(WriteError::ReadInvalid)?.to_string());
        }
    }
    let mut held = positions_of(positions, names)?;
    let mut with_funded = held.clone();
    let mtf_read = holdings.is_some_and(|holdings| add_funded(&mut with_funded, holdings).is_ok());
    if mtf_read {
        held = with_funded;
    }
    Ok(Snapshot {
        style: &STYLE,
        orders,
        gtt,
        gtt_variety: Some(GTT),
        positions: held,
        mtf_read,
    })
}

/// The net units of one instrument in one product, and whether they are a
/// position to close: a delivery holding sold today is not one.
///
/// `holdings` is needed for margin-funded shares only.
pub(super) fn held_in<R: InstrumentResolver>(
    positions: &Value,
    holdings: Option<&Value>,
    names: &R,
    key: &str,
    product: &str,
) -> Result<(i64, bool), WriteError> {
    let mut held = positions_of(positions, names)?;
    if product == MTF {
        add_funded(&mut held, holdings.ok_or(WriteError::ReadInvalid)?)?;
    }
    Ok(held
        .iter()
        .find(|held| held.contract.token == key && held.contract.product == product)
        .map_or((0, false), |held| (held.net, held.open())))
}
