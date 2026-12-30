//! Kotak Neo's order book and positions, read into the [`Snapshot`] the
//! emergency close is planned from ([`flatten`](crate::flatten)).
//!
//! Kotak gives no net: it is what was carried in and traded today, bought
//! less sold.

use flinttrade_core::brokers::OrderStatus;
use flinttrade_core::brokers::kotakneo::{
    from_kotakneo_order_status, from_kotakneo_product, from_kotakneo_side,
};
use flinttrade_core::codes::Side;
use rust_decimal::Decimal;
use serde_json::Value;

use super::orders::Standing;
use super::reads;
use crate::broker::InstrumentResolver;
use crate::error::WriteError;
use crate::flatten::{
    BookOrder, Contract, Position, Snapshot, Style, add_position, ids_are_distinct, waiting,
};
use crate::gated::is_canonical_order_id;
use crate::row::{Row, Stopped, is_over};

/// Letters and digits only, as Kotak does not say what a tag may hold; it
/// has no exit-all.
static STYLE: Style = Style {
    tag_start: "FTE",
    tag_joint: "N",
    // What a commodity or currency position counts in is not documented.
    uncounted: |key| {
        ["mcx_fo|", "cde_fo|", "bcs-fo|"]
            .iter()
            .any(|segment| key.starts_with(segment))
    },
    swept: |_| None,
    only_closes: false,
};

/// FlintTrade's product, a cover or bracket order's kept apart: an order of
/// our own cannot close one.
fn product(row: Row<'_>) -> Result<String, Stopped> {
    let code = row.text("prod")?.to_uppercase();
    if matches!(code.as_str(), "CO" | "BO") {
        return Ok(code);
    }
    let product = from_kotakneo_product(&code).map_err(|_| "prod")?;
    Ok(product.code().to_owned())
}

fn contract(row: Row<'_>) -> Result<Contract, Stopped> {
    let (segment, _) = reads::placed(row, "exSeg")?;
    Ok(Contract {
        token: reads::key(row, &segment, "tok")?,
        product: product(row)?,
    })
}

fn id_of(row: Row<'_>) -> Result<String, Stopped> {
    Some(row.id("nOrdNo")?)
        .filter(|id| is_canonical_order_id(id))
        .ok_or("nOrdNo")
}

fn status_of(row: Row<'_>, quantity: i64, filled: i64) -> Option<OrderStatus> {
    let said = row.maybe("ordSt")?;
    from_kotakneo_order_status(&said, Decimal::from(quantity), Decimal::from(filled)).ok()
}

/// Whether an order is for after the market.
fn is_amo(row: Row<'_>) -> bool {
    row.maybe("ordGenTp")
        .is_some_and(|said| said.eq_ignore_ascii_case("AMO"))
}

fn order(value: &Value) -> Result<BookOrder, Stopped> {
    let row = Row::of(value)?;
    let quantity = row.units("qty")?.ok_or("qty")?;
    let filled = row.units("fldQty")?.unwrap_or(0);
    let _ = row.text("ordSt")?;
    let status = status_of(row, quantity, filled);
    let side = from_kotakneo_side(&row.text("trnsTp")?).map_err(|_| "trnsTp")?;
    let variety = if is_amo(row) { "amo" } else { "regular" };
    Ok(BookOrder {
        id: id_of(row)?,
        contract: contract(row)?,
        buys: side == Side::Buy,
        quantity,
        filled,
        live: !is_over(status),
        refused: status == Some(OrderStatus::Rejected),
        tag: row.maybe("GuiOrdId").unwrap_or_default(),
        variety: Some(variety.to_owned()),
    })
}

/// Whether a row that cannot be read is about an order that is over, filled
/// nothing and is not ours.
fn irrelevant(value: &Value) -> bool {
    let Ok(row) = Row::of(value) else {
        return false;
    };
    let unfilled = row
        .units("fldQty")
        .is_ok_and(|filled| filled.unwrap_or(0) == 0);
    let ours = row.maybe("GuiOrdId").is_some_and(|tag| STYLE.tags(&tag));
    is_over(status_of(row, 0, 0)) && unfilled && !ours
}

/// The row of `order_id` in the day's book.
pub(super) fn find<'a>(orders: &'a [Value], order_id: &str) -> Option<&'a Value> {
    orders.iter().find(|value| {
        Row::of(value)
            .and_then(id_of)
            .is_ok_and(|id| id == order_id)
    })
}

/// Whether the order in `value` is for after the market.
pub(super) fn waits_for_market(value: &Value) -> bool {
    Row::of(value).is_ok_and(is_amo)
}

/// The status of the order in `value`.
pub(super) fn status(value: &Value) -> Result<OrderStatus, WriteError> {
    let read = || {
        let row = Row::of(value)?;
        let quantity = row.units("qty")?.ok_or("qty")?;
        let filled = row.units("fldQty")?.unwrap_or(0);
        status_of(row, quantity, filled).ok_or("ordSt")
    };
    read().map_err(|_: Stopped| WriteError::ReadInvalid)
}

/// What a change to the order in `value` leaves as it is, and the key of its
/// instrument.
pub(super) fn standing(value: &Value) -> Result<(String, Standing), WriteError> {
    let read = || {
        let row = Row::of(value)?;
        let contract = contract(row)?;
        // Kotak's way to change a leg of one is not documented.
        if matches!(contract.product.as_str(), "CO" | "BO") {
            return Err("prod");
        }
        let disclosed = row.units("dscQty")?.unwrap_or(0);
        let standing = Standing {
            amo: is_amo(row),
            disclosed: u64::try_from(disclosed).map_err(|_| "dscQty")?,
            validity: row.maybe("vldt"),
        };
        Ok((contract.token, standing))
    };
    read().map_err(|_: Stopped| WriteError::OrderUnconfirmed)
}

/// The units bought and sold today, and the net with what was carried in.
fn units(row: Row<'_>) -> Result<(i64, (i64, i64)), Stopped> {
    let leg = |name: Stopped| row.units(name)?.filter(|units| *units >= 0).ok_or(name);
    let (bought, sold) = (leg("flBuyQty")?, leg("flSellQty")?);
    let net = leg("cfBuyQty")?
        .checked_add(bought)
        .zip(leg("cfSellQty")?.checked_add(sold))
        .and_then(|(bought, sold)| bought.checked_sub(sold))
        .ok_or("legs")?;
    Ok((net, (bought, sold)))
}

fn position<R: InstrumentResolver>(value: &Value, names: &R) -> Result<Position, Stopped> {
    let row = Row::of(value)?;
    let contract = contract(row)?;
    let (_, exchange) = reads::placed(row, "exSeg")?;
    let (net, today) = units(row)?;
    // One order at a time, so an answer that is lost is about one order.
    let most = names
        .most_per_order(&contract.token)
        .and_then(|most| i64::try_from(most).ok())
        .filter(|most| *most > 0);
    Ok(Position {
        // What an order has to call it.
        symbol: row.text("trdSym")?,
        exchange: exchange.code().to_owned(),
        net,
        day: Some(today),
        most,
        contract,
    })
}

/// The positions, and whether every open one could be read. One that could
/// not be is not guessed at, and does not hold the rest up.
fn positions_of<R: InstrumentResolver>(
    rows: &[Value],
    names: &R,
) -> Result<(Vec<Position>, bool), WriteError> {
    let (mut held, mut all) = (Vec::new(), true);
    for value in rows {
        match position(value, names) {
            Ok(position) => add_position(&mut held, position)?,
            // Nothing is open in it, whatever it is.
            Err(_)
                if Row::of(value)
                    .and_then(units)
                    .is_ok_and(|(net, _)| net == 0) => {}
            Err(_) => all = false,
        }
    }
    Ok((held, all))
}

/// The day's orders, without the ones that cannot matter.
fn orders_of(answers: &[Value]) -> Result<Vec<BookOrder>, WriteError> {
    answers
        .iter()
        .map(|row| (row, order(row)))
        .filter(|(row, read)| read.is_ok() || !irrelevant(row))
        .map(|(_, read)| read.map_err(|_| WriteError::ReadInvalid))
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
/// [`WriteError::ReadInvalid`] when an order that may matter cannot be read.
pub(super) fn snapshot<R: InstrumentResolver>(
    answers: &[Value],
    positions: &[Value],
    names: &R,
) -> Result<Snapshot, WriteError> {
    let orders = orders_of(answers)?;
    if !ids_are_distinct(&orders) {
        return Err(WriteError::ReadInvalid);
    }
    let (positions, read_whole) = positions_of(positions, names)?;
    Ok(Snapshot {
        style: &STYLE,
        orders,
        // Kotak has no resting triggers of its own.
        gtt: Vec::new(),
        positions,
        read_whole,
    })
}

/// What is held of one instrument in one product; `None` when nothing is.
pub(super) fn held_in<R: InstrumentResolver>(
    rows: &[Value],
    names: &R,
    key: &str,
    product: &str,
) -> Result<Option<Position>, WriteError> {
    let (held, all) = positions_of(rows, names)?;
    let found = held
        .into_iter()
        .find(|held| held.contract.token == key && held.contract.product == product);
    // It may be the one that could not be read.
    if found.is_none() && !all {
        return Err(WriteError::ReadInvalid);
    }
    Ok(found)
}
