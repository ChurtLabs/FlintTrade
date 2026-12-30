//! INDmoney's order book and positions, read into the [`Snapshot`] the
//! emergency close is planned from ([`flatten`](crate::flatten)).
//!
//! INDmoney does not say that a short position's net is below zero, nor
//! whether the totals bought and sold count what was carried in, so both are
//! worked out from the parts ([`signed`]).

use flinttrade_core::brokers::OrderStatus;
use flinttrade_core::brokers::indmoney::{from_indmoney_product, from_indmoney_side};
use flinttrade_core::codes::{Exchange, Side};
use rust_decimal::Decimal;
use serde_json::Value;

use super::orders::{Desk, MOST_SHARES, Place, Standing};
use super::reads;
use crate::broker::InstrumentResolver;
use crate::error::WriteError;
use crate::flatten::{
    BookOrder, Contract, Position, Snapshot, Style, add_position, ids_are_distinct, waiting,
};
use crate::gated::is_canonical_order_id;
use crate::row::{Row, Stopped, is_over};

static STYLE: Style = Style {
    tag_start: "FTE",
    tag_joint: "N",
    // What a commodity position counts in is not documented.
    commodity: |key| key.starts_with("MCX_"),
    swept: |_| None,
    only_closes: false,
};

fn id_of(row: Row<'_>) -> Result<String, Stopped> {
    Some(row.id("id")?)
        .filter(|id| is_canonical_order_id(id))
        .ok_or("id")
}

fn contract(row: Row<'_>, exchange: Exchange) -> Result<Contract, Stopped> {
    Ok(Contract {
        token: reads::scrip_code(exchange, &row.id("security_id")?).ok_or("security_id")?,
        product: from_indmoney_product(&row.text("product")?)
            .map_err(|_| "product")?
            .code()
            .to_owned(),
    })
}

fn exchange_of(row: Row<'_>) -> Result<Exchange, Stopped> {
    reads::exchange(&row.text("exchange")?, &row.text("segment")?).ok_or("exchange")
}

/// How the order in `row` stands. One with a trigger, a stop-loss or a
/// target is at the smart desk, and cancelling it there ends its legs too.
fn stands(row: Row<'_>) -> Result<Standing, Stopped> {
    let exchange = exchange_of(row)?;
    let (_, segment) = reads::market(exchange).ok_or("segment")?;
    let kind = row.text("order_type")?;
    let plain = matches!(kind.as_str(), "LIMIT" | "MARKET");
    let legs = [
        "child_order_id",
        "parent_order_id",
        "sl_trigger_price",
        "tgt_trigger_price",
    ];
    let has_legs = legs.iter().any(|name| match row.number(name) {
        Ok(price) => price.is_some_and(|price| !price.is_zero()),
        Err(_) => row.maybe(name).is_some(),
    });
    let smart = !plain || has_legs || id_of(row)?.starts_with("GTT-");
    Ok(Standing {
        place: Place {
            desk: if smart { Desk::Smart } else { Desk::Plain },
            segment,
        },
        exchange,
        triggered: kind == "TRIGGER",
    })
}

/// [`stands`] of the order in `value`.
pub(super) fn standing(value: &Value) -> Result<Standing, WriteError> {
    Row::of(value)
        .and_then(stands)
        .map_err(|_| WriteError::OrderUnconfirmed)
}

fn order(value: &Value) -> Result<BookOrder, Stopped> {
    let row = Row::of(value)?;
    let quantity = row.units("requested_qty")?.ok_or("requested_qty")?;
    let filled = row.units("traded_qty")?.unwrap_or(0);
    let status = reads::standing(
        &row.text("status")?,
        Decimal::from(quantity),
        Decimal::from(filled),
    );
    let side = from_indmoney_side(&row.text("txn_type")?).map_err(|_| "txn_type")?;
    let place = stands(row)?.place;
    Ok(BookOrder {
        id: id_of(row)?,
        contract: contract(row, exchange_of(row)?)?,
        buys: side == Side::Buy,
        quantity,
        filled,
        live: !is_over(status),
        refused: status == Some(OrderStatus::Rejected),
        tag: row.maybe("remarks").unwrap_or_default(),
        variety: place.code().map(ToOwned::to_owned),
    })
}

/// Whether a row that cannot be read is about an order that is over, filled
/// nothing and is not ours.
fn irrelevant(value: &Value) -> bool {
    let Ok(row) = Row::of(value) else {
        return false;
    };
    let over = row
        .maybe("status")
        .is_some_and(|status| is_over(reads::standing(&status, Decimal::ZERO, Decimal::ZERO)));
    let unfilled = row
        .units("traded_qty")
        .is_ok_and(|filled| filled.unwrap_or(0) == 0);
    let ours = row.maybe("remarks").is_some_and(|tag| STYLE.tags(&tag));
    over && unfilled && !ours
}

/// The row of `order_id` in the order book.
pub(super) fn find<'a>(orders: &'a [Value], order_id: &str) -> Option<&'a Value> {
    orders.iter().find(|value| {
        Row::of(value)
            .and_then(id_of)
            .is_ok_and(|id| id == order_id)
    })
}

/// The status of the order in `value`.
pub(super) fn status(value: &Value) -> Result<OrderStatus, WriteError> {
    let read = || {
        let row = Row::of(value)?;
        let (quantity, filled) = (row.needed("requested_qty")?, row.or_zero("traded_qty")?);
        reads::standing(&row.text("status")?, quantity, filled).ok_or("status")
    };
    read().map_err(|_: Stopped| WriteError::ReadInvalid)
}

/// A position's net, below zero for a short, and what was bought and sold in
/// it today, which is `None` when the parts do not tell.
type Units = (i64, Option<(i64, i64)>);

fn signed(row: Row<'_>) -> Result<Units, Stopped> {
    let net = row.units("net_qty")?.ok_or("net_qty")?;
    let bought = row.units("buy_qty")?.ok_or("buy_qty")?;
    let sold = row.units("sell_qty")?.ok_or("sell_qty")?;
    let carried_in = row.units("cf_buy_qty")?.unwrap_or(0);
    let carried_out = row.units("cf_sell_qty")?.unwrap_or(0);
    let carried = carried_in.checked_sub(carried_out).ok_or("cf_buy_qty")?;
    let total = bought.checked_sub(sold).ok_or("buy_qty")?;
    let added = total.checked_add(carried).ok_or("buy_qty")?;
    let fits = |sum: i64| sum.checked_abs() == net.checked_abs();
    let nothing_carried = carried_in == 0 && carried_out == 0;
    match (fits(total), !nothing_carried && fits(added)) {
        (true, _) if nothing_carried => Ok((total, Some((bought, sold)))),
        // As much was carried bought as sold, so either may be meant.
        (true, true) if carried == 0 => Ok((total, None)),
        // The totals count what was carried.
        (true, false) => {
            let today = bought
                .checked_sub(carried_in)
                .zip(sold.checked_sub(carried_out));
            Ok((
                total,
                today.filter(|(bought, sold)| *bought >= 0 && *sold >= 0),
            ))
        }
        // They are the day's alone.
        (false, true) => Ok((added, Some((bought, sold)))),
        _ => Err("net_qty"),
    }
}

/// Where a position trades. A share's contract may come with no exchange;
/// the one whose file lists its id is then meant, if only one does.
fn placed<R: InstrumentResolver>(row: Row<'_>, names: &R) -> Result<Exchange, Stopped> {
    if let Ok(exchange) = reads::placed(row) {
        return Ok(exchange);
    }
    if row.maybe("exchange").is_some() || !row.text("segment")?.eq_ignore_ascii_case("DERIVATIVE") {
        return Err("exchange");
    }
    let id = row.id("security_id")?;
    let listed = |exchange: &Exchange| {
        reads::scrip_code(*exchange, &id).is_some_and(|key| names.most_per_order(&key).is_some())
    };
    let mut at = [Exchange::Nfo, Exchange::Bfo].into_iter().filter(listed);
    match (at.next(), at.next()) {
        (Some(exchange), None) => Ok(exchange),
        _ => Err("exchange"),
    }
}

fn position<R: InstrumentResolver>(value: &Value, names: &R) -> Result<Position, Stopped> {
    let row = Row::of(value)?;
    let exchange = placed(row, names)?;
    let contract = contract(row, exchange)?;
    let (net, day) = signed(row)?;
    let most = match exchange {
        Exchange::Nse | Exchange::Bse => Some(MOST_SHARES),
        // One order at a time, so an answer that is lost is about one order.
        _ => names.most_per_order(&contract.token),
    };
    Ok(Position {
        symbol: row.text("symbol")?,
        exchange: exchange.code().to_owned(),
        net,
        day,
        most: most
            .and_then(|most| i64::try_from(most).ok())
            .filter(|most| *most > 0),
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
            Err(_) if Row::of(value).and_then(|row| row.units("net_qty")) == Ok(Some(0)) => {}
            Err(_) => all = false,
        }
    }
    Ok((held, all))
}

/// The orders but for the legs of those that still wait: cancelling one ends
/// its legs with it.
fn without_legs(orders: Vec<BookOrder>, answers: &[Value]) -> Vec<BookOrder> {
    let waits = |id: &str| orders.iter().any(|order| order.live && order.id == id);
    let legs: Vec<String> = answers
        .iter()
        .filter_map(|value| {
            let row = Row::of(value).ok()?;
            let parent = row.maybe("parent_order_id")?;
            waits(&parent).then(|| id_of(row).ok()).flatten()
        })
        .collect();
    orders
        .into_iter()
        .filter(|order| !legs.contains(&order.id))
        .collect()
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
    Ok(waiting(
        &without_legs(orders_of(orders)?, orders),
        key,
        product,
        side,
    ))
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
    let orders = without_legs(orders, answers);
    let (positions, read_whole) = positions_of(positions, names)?;
    Ok(Snapshot {
        style: &STYLE,
        orders,
        // The book lists the triggers too.
        gtt: Vec::new(),
        positions,
        read_whole,
    })
}

/// The net units of one instrument in one product, and whether they are a
/// position to close: a delivery holding sold today is not one.
pub(super) fn held_in<R: InstrumentResolver>(
    rows: &[Value],
    names: &R,
    key: &str,
    product: &str,
) -> Result<(i64, bool), WriteError> {
    let (held, all) = positions_of(rows, names)?;
    let found = held
        .iter()
        .find(|held| held.contract.token == key && held.contract.product == product);
    match found {
        Some(held) => Ok((held.net, held.open())),
        // It may be the one that could not be read.
        None if !all => Err(WriteError::ReadInvalid),
        None => Ok((0, false)),
    }
}
