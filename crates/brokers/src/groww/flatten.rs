//! Groww's order books, triggers and positions, read into the [`Snapshot`]
//! the emergency close is planned from ([`flatten`](crate::flatten)).

use flinttrade_core::brokers::OrderStatus;
use flinttrade_core::brokers::groww::{
    from_groww_exchange, from_groww_order_status, from_groww_product, from_groww_side,
};
use flinttrade_core::codes::{Exchange, Side};
use rust_decimal::Decimal;
use serde_json::Value;

use crate::broker::InstrumentResolver;
use crate::error::WriteError;
use crate::flatten::{
    BookOrder, Contract, Position, Snapshot, Style, add_position, ids_are_distinct, waiting,
};
use crate::gated::is_canonical_order_id;
use crate::row::{Row, Stopped, is_over};

/// Groww has no exit-all, and its API trades no commodity.
static STYLE: Style = Style {
    tag_start: "FTE",
    tag_joint: "N",
    commodity: |_| false,
    swept: |_| None,
    only_closes: false,
};

/// The answers one look at the account is made of.
pub(super) struct Answers {
    pub orders: Vec<Value>,
    /// The triggers that rest, each by its id and the code of its book.
    pub triggers: Vec<(String, &'static str)>,
    /// Whether every trigger was read.
    pub read_whole: bool,
    pub positions: Vec<Value>,
}

fn id_of(row: Row<'_>, name: Stopped) -> Result<String, Stopped> {
    Some(row.id(name)?)
        .filter(|id| is_canonical_order_id(id))
        .ok_or(name)
}

fn exchange(row: Row<'_>) -> Result<Exchange, Stopped> {
    from_groww_exchange(&row.text("exchange")?, &row.text("segment")?).map_err(|_| "exchange")
}

fn contract(row: Row<'_>) -> Result<Contract, Stopped> {
    Ok(Contract {
        token: format!(
            "{}_{}|{}",
            row.text("exchange")?.to_uppercase(),
            row.text("segment")?.to_uppercase(),
            row.text("trading_symbol")?
        ),
        product: from_groww_product(&row.text("product")?)
            .map_err(|_| "product")?
            .code()
            .to_owned(),
    })
}

/// FlintTrade's status; `None` for one Groww does not document, which may
/// still fill.
fn standing(status: &str, quantity: i64, filled: i64) -> Option<OrderStatus> {
    from_groww_order_status(status, Decimal::from(quantity), Decimal::from(filled)).ok()
}

/// Whether an order may still fill. One whose shares are still
/// to be delivered has filled.
const fn rests(status: Option<OrderStatus>) -> bool {
    !is_over(status) && !matches!(status, Some(OrderStatus::DeliveryAwaited))
}

fn order(value: &Value) -> Result<BookOrder, Stopped> {
    let row = Row::of(value)?;
    exchange(row)?;
    let quantity = row.units("quantity")?.ok_or("quantity")?;
    let filled = row.units("filled_quantity")?.unwrap_or(0);
    let status = standing(&row.text("order_status")?, quantity, filled);
    let side = from_groww_side(&row.text("transaction_type")?).map_err(|_| "transaction_type")?;
    Ok(BookOrder {
        id: id_of(row, "groww_order_id")?,
        contract: contract(row)?,
        buys: side == Side::Buy,
        quantity,
        filled,
        live: rests(status),
        refused: status == Some(OrderStatus::Rejected),
        tag: row.maybe("order_reference_id").unwrap_or_default(),
        variety: row.maybe("segment").map(|segment| segment.to_uppercase()),
    })
}

/// Whether a row that cannot be read is about an order that is over, filled
/// nothing and is not ours.
fn irrelevant(value: &Value) -> bool {
    let Ok(row) = Row::of(value) else {
        return false;
    };
    let over = row
        .maybe("order_status")
        .is_some_and(|status| is_over(standing(&status, 0, 0)));
    let unfilled = row
        .units("filled_quantity")
        .is_ok_and(|filled| filled.unwrap_or(0) == 0);
    let ours = row
        .maybe("order_reference_id")
        .is_some_and(|tag| STYLE.tags(&tag));
    over && unfilled && !ours
}

/// The row of `order_id` in one of Groww's books.
pub(super) fn find<'a>(orders: &'a [Value], order_id: &str) -> Option<&'a Value> {
    orders.iter().find(|value| {
        Row::of(value)
            .and_then(|row| row.id("groww_order_id"))
            .is_ok_and(|id| id == order_id)
    })
}

/// The status of the order in `value`.
pub(super) fn status(value: &Value) -> Result<OrderStatus, WriteError> {
    let read = || {
        let row = Row::of(value)?;
        let (quantity, filled) = (row.needed("quantity")?, row.or_zero("filled_quantity")?);
        from_groww_order_status(&row.text("order_status")?, quantity, filled)
            .map_err(|_| "order_status")
    };
    read().map_err(|_: Stopped| WriteError::ReadInvalid)
}

/// The ids of the triggers in one answer that rest.
pub(super) fn resting(rows: &[Value]) -> Result<Vec<String>, Stopped> {
    let mut resting = Vec::new();
    for value in rows {
        let row = Row::of(value)?;
        let id = id_of(row, "smart_order_id")?;
        let over = [
            "CANCELLED",
            "COMPLETED",
            "TRIGGERED",
            "EXPIRED",
            "REJECTED",
            "FAILED",
        ];
        if !over.contains(&row.text("status")?.to_uppercase().as_str()) {
            resting.push(id);
        }
    }
    Ok(resting)
}

/// The net units open. Groww does not say that a short position's net is
/// below zero, so the sign is that of what was bought less what was sold,
/// carried in and today, and both have to agree on the size.
fn net(row: Row<'_>) -> Result<i64, Stopped> {
    let size = row.units("quantity")?.ok_or("quantity")?;
    if size == 0 {
        return Ok(0);
    }
    let part = |name| row.units(name)?.ok_or(name);
    let sum = part("carry_forward_credit_quantity")?
        .checked_sub(part("carry_forward_debit_quantity")?)
        .and_then(|carried| carried.checked_add(part("credit_quantity").ok()?))
        .and_then(|bought| bought.checked_sub(part("debit_quantity").ok()?))
        .ok_or("credit_quantity")?;
    if sum.unsigned_abs() == size.unsigned_abs() {
        Ok(sum)
    } else {
        Err("quantity")
    }
}

fn position<R: InstrumentResolver>(value: &Value, names: &R) -> Result<Position, Stopped> {
    let row = Row::of(value)?;
    let contract = contract(row)?;
    // One order at a time, so an answer that is lost is about one order.
    let most = names
        .most_per_order(&contract.token)
        .and_then(|most| i64::try_from(most).ok())
        .filter(|most| *most > 0);
    Ok(Position {
        symbol: row.text("trading_symbol")?,
        exchange: exchange(row)?.code().to_owned(),
        net: net(row)?,
        day: row
            .units("credit_quantity")?
            .zip(row.units("debit_quantity")?),
        most,
        contract,
    })
}

fn positions_of<R: InstrumentResolver>(
    rows: &[Value],
    names: &R,
) -> Result<Vec<Position>, WriteError> {
    let mut held = Vec::new();
    for value in rows {
        match position(value, names) {
            // Nothing is open in it, whatever it is.
            Err(_) if Row::of(value).and_then(|row| row.units("quantity")) == Ok(Some(0)) => {}
            read => add_position(&mut held, read.map_err(|_| WriteError::ReadInvalid)?)?,
        }
    }
    Ok(held)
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
/// [`WriteError::ReadInvalid`] when a row that may matter cannot be read.
pub(super) fn snapshot<R: InstrumentResolver>(
    answers: Answers,
    names: &R,
) -> Result<Snapshot, WriteError> {
    let orders = orders_of(&answers.orders)?;
    if !ids_are_distinct(&orders) {
        return Err(WriteError::ReadInvalid);
    }
    Ok(Snapshot {
        style: &STYLE,
        orders,
        gtt: answers
            .triggers
            .into_iter()
            .map(|(id, book)| (id, Some(book)))
            .collect(),
        positions: positions_of(&answers.positions, names)?,
        read_whole: answers.read_whole,
    })
}

/// The net units of one instrument in one product, and whether they are a
/// position to close: a delivery holding sold today is not one.
pub(super) fn held_in<R: InstrumentResolver>(
    positions: &[Value],
    names: &R,
    key: &str,
    product: &str,
) -> Result<(i64, bool), WriteError> {
    let held = positions_of(positions, names)?;
    Ok(held
        .iter()
        .find(|held| held.contract.token == key && held.contract.product == product)
        .map_or((0, false), |held| (held.net, held.open())))
}
