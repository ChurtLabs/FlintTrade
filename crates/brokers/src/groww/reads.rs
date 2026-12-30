//! Groww's account answers in FlintTrade's shape.

use flinttrade_core::accounts::book::{Funds, Holding, OrderRow, Position, Trade};
use flinttrade_core::brokers::groww::{
    from_groww_exchange, from_groww_order_status, from_groww_order_type, from_groww_product,
    from_groww_side, from_groww_validity,
};
use flinttrade_core::codes::{Exchange, Product, Side};
use rust_decimal::Decimal;
use serde_json::Value;

use crate::row::{Row, Stopped, is_over};

struct Named {
    instrument: String,
    exchange: Exchange,
    symbol: String,
}

fn named(row: Row<'_>) -> Result<Named, Stopped> {
    let (exchange, segment) = (row.text("exchange")?, row.text("segment")?);
    let symbol = row.text("trading_symbol")?;
    Ok(Named {
        exchange: from_groww_exchange(&exchange, &segment).map_err(|_| "exchange")?,
        instrument: format!(
            "{}_{}|{symbol}",
            exchange.to_uppercase(),
            segment.to_uppercase()
        ),
        symbol,
    })
}

fn side(row: Row<'_>) -> Result<Side, Stopped> {
    from_groww_side(&row.text("transaction_type")?).map_err(|_| "transaction_type")
}

fn product(row: Row<'_>) -> Result<Product, Stopped> {
    from_groww_product(&row.text("product")?).map_err(|_| "product")
}

/// The answer that is one object.
pub(super) fn whole(answer: &Value) -> Result<Row<'_>, Stopped> {
    answer.as_object().map(Row::new).ok_or("payload")
}

pub(super) fn funds(answer: &Value) -> Result<Funds, Stopped> {
    let row = whole(answer)?;
    let cash = row.needed("clear_cash")?;
    let pledged = row.needed("collateral_available")?;
    // Groww's own example has 96.21 of clear cash, 1.8 of it in use and
    // 94.41 to trade with, so what is in use is still in the cash.
    let used = row.needed("net_margin_used")?;
    let whole = cash.checked_add(pledged).ok_or("clear_cash")?;
    Ok(Funds {
        available: whole.checked_sub(used).ok_or("net_margin_used")?,
        cash: Some(cash),
        pledged: Some(pledged),
        used: Some(used),
        used_for_mtf: None,
        opening: Some(cash),
        added: None,
        withdrawn: None,
        margin_from_pledge: None,
        unsettled: None,
        currency: None,
    })
}

/// A holding. Groww names no exchange for one, so it goes by the NSE's.
pub(super) fn holding(row: Row<'_>) -> Result<Holding, Stopped> {
    let symbol = row.text("trading_symbol")?;
    Ok(Holding {
        exchange: Exchange::Nse,
        instrument: format!("NSE_CASH|{symbol}"),
        symbol,
        isin: row.maybe("isin"),
        quantity: row.needed("quantity")?,
        awaiting_delivery: row.or_zero("t1_quantity")?,
        used: row
            .or_zero("demat_locked_quantity")?
            .checked_add(row.or_zero("groww_locked_quantity")?)
            .ok_or("groww_locked_quantity")?,
        pledged: row.or_zero("pledge_quantity")?,
        haircut: None,
        average_price: row.number("average_price")?,
        last_price: None,
        close_price: None,
        pnl: None,
    })
}

/// The net a position's parts add up to: what was carried in, and what was
/// bought and sold today. `None` when a part is missing.
fn sum_of_parts(row: Row<'_>) -> Result<Option<Decimal>, Stopped> {
    let parts = (
        row.number("net_carry_forward_quantity")?,
        row.number("credit_quantity")?,
        row.number("debit_quantity")?,
    );
    Ok(match parts {
        (Some(carried), Some(bought), Some(sold)) => carried
            .checked_add(bought)
            .and_then(|net| net.checked_sub(sold)),
        _ => None,
    })
}

pub(super) fn position(row: Row<'_>) -> Result<Position, Stopped> {
    let quantity = row.needed("quantity")?;
    // Groww does not say that a short position's net is below zero. One
    // whose parts add up to its opposite is not guessed at.
    if !quantity.is_zero() && sum_of_parts(row)? == Some(-quantity) {
        return Err("quantity");
    }
    let named = named(row)?;
    Ok(Position {
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        product: product(row)?,
        quantity,
        overnight: row.number("net_carry_forward_quantity")?,
        average_price: row.number("net_price")?,
        last_price: None,
        multiplier: None,
        realised: row.number("realised_pnl")?,
        unrealised: None,
        pnl: None,
        currency: None,
    })
}

pub(super) fn order(row: Row<'_>) -> Result<OrderRow, Stopped> {
    let named = named(row)?;
    let quantity = row.needed("quantity")?;
    let filled = row.or_zero("filled_quantity")?;
    let broker_status = row.text("order_status")?;
    let status = from_groww_order_status(&broker_status, quantity, filled).ok();
    Ok(OrderRow {
        order_id: row.id("groww_order_id")?,
        exchange_order_id: None,
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        side: side(row)?,
        product: product(row)?,
        order_type: from_groww_order_type(&row.text("order_type")?).map_err(|_| "order_type")?,
        validity: row
            .maybe("validity")
            .and_then(|validity| from_groww_validity(&validity).ok()),
        quantity,
        filled,
        pending: if is_over(status) {
            Decimal::ZERO
        } else {
            quantity.checked_sub(filled).ok_or("filled_quantity")?
        },
        price: row.number("price")?,
        trigger_price: row.number("trigger_price")?,
        average_price: row.number("average_fill_price")?,
        status,
        broker_status,
        message: row.maybe("remark"),
        tag: row.maybe("order_reference_id"),
        placed_at: row.maybe("created_at"),
    })
}

pub(super) fn trade(row: Row<'_>) -> Result<Trade, Stopped> {
    // Nothing is known of a fill in any other state.
    if row
        .maybe("trade_status")
        .is_some_and(|status| !status.eq_ignore_ascii_case("EXECUTED"))
    {
        return Err("trade_status");
    }
    let named = named(row)?;
    Ok(Trade {
        trade_id: row
            .id("exchange_trade_id")
            .or_else(|_| row.id("groww_trade_id"))?,
        order_id: row.id("groww_order_id")?,
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        side: side(row)?,
        product: product(row)?,
        quantity: row.needed("quantity")?,
        price: row.needed("price")?,
        traded_at: row
            .maybe("trade_date_time")
            .or_else(|| row.maybe("created_at")),
        multiplier: None,
    })
}
