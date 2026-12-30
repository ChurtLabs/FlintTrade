//! Upstox's account answers in FlintTrade's shape.
//!
//! A row either reads whole or names the field that stopped it. A figure
//! that is absent or null is left out; one that is there but is not a number
//! stops the row.

use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade};
use flinttrade_core::brokers::upstox::{
    from_upstox_instrument_key, from_upstox_order_status, from_upstox_order_type,
    from_upstox_product, from_upstox_side, from_upstox_validity,
};
use flinttrade_core::codes::{Exchange, Product, Side};
use flinttrade_core::ist::IstDateTime;
use rust_decimal::Decimal;
use serde_json::{Map, Value};
use time::macros::format_description;

use super::mapping;
use crate::account::ReadError;
use crate::kept::Kept;
use crate::row::{self, Row, Stopped};

fn symbol(row: Row<'_>) -> Result<String, Stopped> {
    row.maybe("trading_symbol")
        .or_else(|| row.maybe("tradingsymbol"))
        .ok_or("trading_symbol")
}

/// The instrument's key and its exchange, which the key names.
fn instrument(row: Row<'_>) -> Result<(String, Exchange), Stopped> {
    let key = row.text("instrument_token")?;
    let (exchange, _) = from_upstox_instrument_key(&key).map_err(|_| "instrument_token")?;
    Ok((key, exchange))
}

fn product(row: Row<'_>, exchange: Exchange) -> Result<Product, Stopped> {
    from_upstox_product(&row.text("product")?, exchange).map_err(|_| "product")
}

fn side(row: Row<'_>) -> Result<Side, Stopped> {
    from_upstox_side(&row.text("transaction_type")?).map_err(|_| "transaction_type")
}

/// A list answer, row by row.
pub(super) fn book<T>(
    answer: &Value,
    read: impl Fn(Row<'_>) -> Result<T, Stopped>,
) -> Result<Book<T>, ReadError> {
    let rows = mapping::rows(answer).map_err(|_| ReadError::Unreadable)?;
    Ok(row::book(rows, read))
}

pub(super) fn holding(row: Row<'_>) -> Result<Holding, Stopped> {
    let (instrument, exchange) = instrument(row)?;
    Ok(Holding {
        symbol: symbol(row)?,
        exchange,
        instrument,
        isin: row.maybe("isin"),
        quantity: row.needed("quantity")?,
        awaiting_delivery: row.or_zero("t1_quantity")?,
        used: row.or_zero("cnc_used_quantity")?,
        pledged: row.or_zero("collateral_quantity")?,
        haircut: row.number("haircut")?,
        average_price: row.number("average_price")?,
        last_price: row.number("last_price")?,
        close_price: row.number("close_price")?,
        pnl: row.number("pnl")?,
    })
}

pub(super) fn position(row: Row<'_>) -> Result<Position, Stopped> {
    let (instrument, exchange) = instrument(row)?;
    Ok(Position {
        symbol: symbol(row)?,
        exchange,
        instrument,
        product: product(row, exchange)?,
        quantity: row.needed("quantity")?,
        overnight: row.number("overnight_quantity")?,
        average_price: row.number("average_price")?,
        last_price: row.number("last_price")?,
        multiplier: row.number("multiplier")?,
        realised: row.number("realised")?,
        unrealised: row.number("unrealised")?,
        pnl: row.number("pnl")?,
        currency: None,
    })
}

pub(super) fn order(row: Row<'_>) -> Result<OrderRow, Stopped> {
    let (instrument, exchange) = instrument(row)?;
    let quantity = row.needed("quantity")?;
    let filled = row.or_zero("filled_quantity")?;
    let broker_status = row.text("status")?;
    Ok(OrderRow {
        order_id: row.text("order_id")?,
        exchange_order_id: row.maybe("exchange_order_id"),
        symbol: symbol(row)?,
        exchange,
        instrument,
        side: side(row)?,
        product: product(row, exchange)?,
        order_type: from_upstox_order_type(&row.text("order_type")?).map_err(|_| "order_type")?,
        validity: row
            .maybe("validity")
            .and_then(|validity| from_upstox_validity(&validity).ok()),
        quantity,
        filled,
        pending: row.or_zero("pending_quantity")?,
        price: row.number("price")?,
        trigger_price: row.number("trigger_price")?,
        average_price: row.number("average_price")?,
        status: from_upstox_order_status(&broker_status, quantity, filled).ok(),
        broker_status,
        message: row.maybe("status_message"),
        tag: row.maybe("tag"),
        placed_at: row.maybe("order_timestamp"),
    })
}

/// A moment Upstox writes in milliseconds, in Indian time:
/// `2026-12-30 09:15:00`. `None` when it is no moment. One sample of Upstox's
/// has the same field in microseconds, which as milliseconds would be tens of
/// thousands of years away.
fn moment(written: Decimal) -> Option<String> {
    let written = i64::try_from(written).ok()?;
    let millis = if written >= 100_000_000_000_000 {
        written / 1_000
    } else {
        written
    };
    let at = IstDateTime::from_unix_millis(millis)?;
    let as_written = format_description!("[year]-[month]-[day] [hour]:[minute]:[second]");
    at.as_offset().format(as_written).ok()
}

/// A GTT order as Upstox lists it: its rules, those of a side together. One
/// that opens a position holds rules of both sides.
pub(super) fn kept(row: Row<'_>) -> Result<Vec<Kept>, Stopped> {
    let (instrument, exchange) = instrument(row)?;
    let (id, symbol, product) = (
        row.text("gtt_order_id")?,
        symbol(row)?,
        product(row, exchange)?,
    );
    let quantity = row.needed("quantity")?;
    let expires_at = row.number("expires_at")?.and_then(moment);
    let mut kept: Vec<Kept> = Vec::new();
    for rule in row.parts("rules")? {
        let (side, trigger) = (side(rule)?, rule.needed("trigger_price")?);
        if let Some(same) = kept.iter_mut().find(|kept| kept.side == side) {
            same.triggers.push(trigger);
            same.triggers.sort_unstable();
            continue;
        }
        kept.push(Kept {
            id: id.clone(),
            symbol: symbol.clone(),
            exchange,
            instrument: instrument.clone(),
            side,
            product,
            quantity,
            triggers: vec![trigger],
            expires_at: expires_at.clone(),
            entry_left: None,
        });
    }
    if kept.is_empty() {
        return Err("rules");
    }
    Ok(kept)
}

pub(super) fn trade(row: Row<'_>) -> Result<Trade, Stopped> {
    let (instrument, exchange) = instrument(row)?;
    Ok(Trade {
        trade_id: row.text("trade_id")?,
        order_id: row.text("order_id")?,
        symbol: symbol(row)?,
        exchange,
        instrument,
        side: side(row)?,
        product: product(row, exchange)?,
        quantity: row.needed("quantity")?,
        price: row.needed("average_price")?,
        traded_at: row
            .maybe("exchange_timestamp")
            .or_else(|| row.maybe("order_timestamp")),
        multiplier: None,
    })
}

/// The version 3 funds answer, which keeps cash and pledged margin apart.
pub(super) fn funds(answer: &Value) -> Result<Funds, ReadError> {
    if answer.get("status").and_then(Value::as_str) != Some("success") {
        return Err(ReadError::Unreadable);
    }
    let empty = Map::new();
    let read = |parent: &str, name: Stopped| {
        let parent = answer
            .pointer(&format!("/data/{parent}"))
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        Row::new(parent)
            .number(name)
            .map_err(|_| ReadError::Unreadable)
    };
    let both = |one: Option<Decimal>, two: Option<Decimal>| match (one, two) {
        (None, None) => Ok(None),
        (one, two) => one
            .unwrap_or_default()
            .checked_add(two.unwrap_or_default())
            .map(Some)
            .ok_or(ReadError::Unreadable),
    };
    const FREE: &str = "available_to_trade";
    const CASH: &str = "available_to_trade/cash_available_to_trade";
    const TODAY: &str = "available_to_trade/cash_available_to_trade/cash";
    const CASH_USED: &str = "available_to_trade/cash_available_to_trade/margin_used";
    const PLEDGE: &str = "available_to_trade/pledge_available_to_trade";
    const PLEDGE_USED: &str = "available_to_trade/pledge_available_to_trade/margin_used";
    const PLEDGE_GIVES: &str = "available_to_trade/pledge_available_to_trade/margin_from_pledge";
    const UNSETTLED: &str = "unavailable_to_trade/cash_unavailable_to_trade/unsettled_profit";
    Ok(Funds {
        available: read(FREE, "total")?.ok_or(ReadError::Unreadable)?,
        cash: read(CASH, "total")?,
        pledged: read(PLEDGE, "total")?,
        used: both(read(CASH_USED, "total")?, read(PLEDGE_USED, "total")?)?,
        used_for_mtf: read(CASH_USED, "mtf")?,
        opening: read(TODAY, "opening_balance")?,
        added: read(TODAY, "added_today")?,
        withdrawn: read(TODAY, "withdrawn_today")?,
        margin_from_pledge: read(PLEDGE_GIVES, "total")?,
        unsettled: both(
            read(UNSETTLED, "todays_profit")?,
            read(UNSETTLED, "previous_days")?,
        )?,
        currency: None,
    })
}
