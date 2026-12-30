//! INDmoney's account answers in FlintTrade's shape.

use std::collections::BTreeMap;

use flinttrade_core::accounts::book::{Funds, Holding, OrderRow, Position, Trade};
use flinttrade_core::brokers::indmoney::{
    from_indmoney_exchange, from_indmoney_order_status, from_indmoney_order_type,
    from_indmoney_product, from_indmoney_scrip_code, from_indmoney_side, to_indmoney_exchange,
    to_indmoney_scrip_code,
};
use flinttrade_core::brokers::{OrderStatus, Validity};
use flinttrade_core::codes::{Exchange, OrderType};
use flinttrade_core::instrument::index::index_by_code;
use rust_decimal::Decimal;
use serde_json::Value;
use time::Date;
use time::macros::format_description;

use crate::row::{Row, Stopped, is_over};

/// The segment of INDmoney's MCX contracts, and their prefix in its scrip
/// codes. Its commodities came after the tables in the core were settled for
/// orders, so they are only read.
const COMMODITY: &str = "COMMODITY";
const MCX: &str = "MCX";

/// INDmoney's exchange and segment for one of FlintTrade's exchanges.
pub(super) fn market(exchange: Exchange) -> Option<(&'static str, &'static str)> {
    if exchange == Exchange::Mcx {
        return Some((MCX, COMMODITY));
    }
    to_indmoney_exchange(exchange).ok()
}

pub(super) fn exchange(name: &str, segment: &str) -> Option<Exchange> {
    if name.eq_ignore_ascii_case(MCX) && segment.eq_ignore_ascii_case(COMMODITY) {
        return Some(Exchange::Mcx);
    }
    from_indmoney_exchange(name, segment).ok()
}

/// The exchange and the token in a scrip code such as `NSE_3045`.
pub(super) fn scrip(code: &str) -> Option<(Exchange, &str)> {
    let (exchange, token) = match code.split_once('_') {
        Some((MCX, token)) => (Exchange::Mcx, token),
        _ => from_indmoney_scrip_code(code).ok()?,
    };
    (scrip_code(exchange, token)? == code).then_some((exchange, token))
}

pub(super) fn scrip_code(exchange: Exchange, token: &str) -> Option<String> {
    if !token.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    if exchange == Exchange::Mcx {
        let nse = to_indmoney_scrip_code(Exchange::Nse, token).ok()?;
        return Some(format!("{MCX}{}", nse.strip_prefix("NSE")?));
    }
    to_indmoney_scrip_code(exchange, token).ok()
}

fn instrument(row: Row<'_>, exchange: Exchange) -> Result<String, Stopped> {
    scrip_code(exchange, &row.text("security_id")?).ok_or("security_id")
}

/// The rows of a list. INDmoney does not say how it answers when there are
/// none, so a `data` that is there and null is none too.
pub(super) fn list(answer: Value) -> Option<Vec<Value>> {
    match answer {
        Value::Array(rows) => Some(rows),
        Value::Null => Some(Vec::new()),
        _ => None,
    }
}

/// The answer that is one object.
pub(super) fn whole(answer: &Value) -> Result<Row<'_>, Stopped> {
    answer.as_object().map(Row::new).ok_or("data")
}

/// The funds. INDmoney gives what is free for each kind of trade and no
/// total. What a future could use is the margin; an option's buyer may have
/// more, which is not taken for granted.
pub(super) fn funds(answer: &Value) -> Result<Funds, Stopped> {
    let row = whole(answer)?;
    let free = row
        .part("detailed_avl_balance")?
        .ok_or("detailed_avl_balance")?;
    Ok(Funds {
        available: free.needed("future")?,
        cash: None,
        pledged: None,
        used: None,
        used_for_mtf: None,
        opening: row.number("sod_balance")?,
        added: row.number("funds_added")?,
        withdrawn: row.number("funds_withdrawn")?,
        margin_from_pledge: None,
        unsettled: None,
        currency: None,
    })
}

/// A holding. INDmoney names no exchange for one, so it goes by the NSE's.
pub(super) fn holding(row: Row<'_>) -> Result<Holding, Stopped> {
    Ok(Holding {
        symbol: row.text("symbol")?,
        exchange: Exchange::Nse,
        instrument: instrument(row, Exchange::Nse)?,
        isin: row.maybe("isin"),
        quantity: row.needed("total_qty")?,
        awaiting_delivery: row.or_zero("t1_qty")?,
        used: row.or_zero("used_qty")?,
        pledged: row.or_zero("collateral_qty")?,
        haircut: None,
        average_price: row.number("avg_price")?,
        last_price: None,
        close_price: None,
        pnl: None,
    })
}

/// Where a position trades. INDmoney can leave the exchange out; an index's
/// contracts trade on one exchange only, so its name says which.
pub(super) fn placed(row: Row<'_>) -> Result<Exchange, Stopped> {
    let segment = row.text("segment")?;
    if let Some(name) = row.maybe("exchange") {
        return exchange(&name, &segment).ok_or("exchange");
    }
    let of_index = row
        .maybe("drv_instrument")
        .is_some_and(|kind| matches!(kind.as_str(), "OPTIDX" | "FUTIDX"));
    if !of_index || !segment.eq_ignore_ascii_case("DERIVATIVE") {
        return Err("exchange");
    }
    index_by_code(&row.text("symbol")?)
        .and_then(|index| index.derivatives)
        .ok_or("exchange")
}

/// A position's name. A contract's `symbol` is only what it is on, so its
/// expiry, strike and kind follow.
fn name(row: Row<'_>) -> Result<String, Stopped> {
    let symbol = row.text("symbol")?;
    if row.maybe("drv_instrument").is_none() {
        return Ok(symbol);
    }
    let expiry = row.text("drv_expiry_date")?;
    let day = expiry.split_whitespace().next().unwrap_or_default();
    let expiry = Date::parse(day, format_description!("[month]/[day]/[year]"))
        .map_err(|_| "drv_expiry_date")?;
    let month = expiry.month().to_string()[..3].to_uppercase();
    let expiry = format!("{} {month} {}", expiry.day(), expiry.year());
    Ok(match row.maybe("drv_option_type") {
        Some(kind) => {
            let strike = row.needed("drv_strike_price")?.normalize();
            format!("{symbol} {expiry} {strike} {kind}")
        }
        None => format!("{symbol} {expiry} FUT"),
    })
}

/// What `bought` leaves over `sold`; `None` when both are missing.
fn net(row: Row<'_>, bought: Stopped, sold: Stopped) -> Result<Option<Decimal>, Stopped> {
    Ok(match (row.number(bought)?, row.number(sold)?) {
        (None, None) => None,
        (bought, sold) => bought
            .unwrap_or_default()
            .checked_sub(sold.unwrap_or_default()),
    })
}

pub(super) fn position(row: Row<'_>) -> Result<Position, Stopped> {
    let quantity = row.needed("net_qty")?;
    // INDmoney does not say that a short position's net is below zero. One
    // whose parts add up to its opposite is not guessed at.
    if !quantity.is_zero() && net(row, "buy_qty", "sell_qty")? == Some(-quantity) {
        return Err("net_qty");
    }
    let exchange = placed(row)?;
    Ok(Position {
        symbol: name(row)?,
        exchange,
        instrument: instrument(row, exchange)?,
        product: from_indmoney_product(&row.text("product")?).map_err(|_| "product")?,
        quantity,
        overnight: net(row, "cf_buy_qty", "cf_sell_qty")?,
        average_price: row.number("avg_price")?,
        last_price: None,
        multiplier: None,
        realised: row.number("realized_profit")?,
        unrealised: None,
        pnl: None,
        currency: None,
    })
}

/// FlintTrade's status; `None` for one INDmoney does not document, which may
/// still fill.
pub(super) fn standing(status: &str, quantity: Decimal, filled: Decimal) -> Option<OrderStatus> {
    // Its documents say one is "aborted due to system or validation issues".
    // It came after the core's table was settled.
    if status.trim().eq_ignore_ascii_case("ABORTED") {
        return Some(OrderStatus::Rejected);
    }
    from_indmoney_order_status(status, quantity, filled).ok()
}

/// An order's type. One that waits for a trigger is sent as a limit order
/// once it is there, and so is each leg of a pair (`OCO`).
fn order_type(name: &str) -> Result<OrderType, Stopped> {
    match name {
        "TRIGGER" | "OCO" => Ok(OrderType::StopLimit),
        _ => from_indmoney_order_type(name).map_err(|_| "order_type"),
    }
}

/// An order. A market order reads back as a limit one: INDmoney keeps no
/// sign of which it was.
pub(super) fn order(row: Row<'_>) -> Result<OrderRow, Stopped> {
    let exchange = exchange(&row.text("exchange")?, &row.text("segment")?).ok_or("exchange")?;
    let quantity = row.needed("requested_qty")?;
    let filled = row.or_zero("traded_qty")?;
    let broker_status = row.text("status")?;
    let status = standing(&broker_status, quantity, filled);
    Ok(OrderRow {
        order_id: row.id("id")?,
        exchange_order_id: row.maybe("exch_order_id"),
        symbol: row.text("name")?,
        exchange,
        instrument: instrument(row, exchange)?,
        side: from_indmoney_side(&row.text("txn_type")?).map_err(|_| "txn_type")?,
        product: from_indmoney_product(&row.text("product")?).map_err(|_| "product")?,
        order_type: order_type(&row.text("order_type")?)?,
        validity: row
            .maybe("validity")
            .is_some_and(|validity| validity == "DAY")
            .then_some(Validity::Day),
        quantity,
        filled,
        pending: if is_over(status) {
            Decimal::ZERO
        } else {
            quantity.checked_sub(filled).ok_or("traded_qty")?
        },
        price: row.number("requested_price")?,
        // An entry carries the trigger of the stop that will follow it.
        trigger_price: if status == Some(OrderStatus::TriggerPending) {
            row.number("sl_trigger_price")?
        } else {
            None
        },
        average_price: row.number("traded_price")?,
        status,
        broker_status,
        message: row.maybe("extra_info"),
        tag: row.maybe("remarks"),
        placed_at: row.maybe("created_at"),
    })
}

/// Orders by the segment they are in and the exchange's id for them.
pub(super) type ByExchangeId<'a> = BTreeMap<(&'static str, &'a str), Vec<&'a OrderRow>>;

/// A fill, which names only the exchange's id of its order. The rest comes
/// from that order; when no order or more than one has the id, it is unread.
pub(super) fn trade(row: Row<'_>, orders: &ByExchangeId<'_>) -> Result<Trade, Stopped> {
    let (segment, id) = (row.text("segment")?, row.text("exch_order_id")?);
    let [order] = orders
        .get(&(segment.as_str(), id.as_str()))
        .map_or(&[][..], Vec::as_slice)
    else {
        return Err("exch_order_id");
    };
    Ok(Trade {
        trade_id: row.id("trade_serial_no").or_else(|_| row.id("fill_id"))?,
        order_id: order.order_id.clone(),
        symbol: order.symbol.clone(),
        exchange: order.exchange,
        instrument: order.instrument.clone(),
        side: order.side,
        product: order.product,
        quantity: row.needed("quantity")?,
        price: row.needed("price")?,
        traded_at: row.maybe("trade_date"),
        multiplier: None,
    })
}
