//! Delta's account answers in FlintTrade's shape.

use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade};
use flinttrade_core::accounts::today::Price;
use flinttrade_core::brokers::delta::{
    from_delta_order_status, from_delta_order_type, from_delta_side,
};
use flinttrade_core::brokers::{OrderStatus, Validity};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use rust_decimal::Decimal;
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::row::{self, Row, Stopped};

/// The currencies trading money is kept in, the one funds are told in first.
const MONEY: [&str; 3] = ["USD", "USDT", "INR"];

/// Delta has no product codes. Its contracts are carried until they are
/// closed, and its spot pairs (`BTC_INR`) are bought outright.
pub(super) fn product(symbol: &str) -> Product {
    if symbol.contains('_') {
        Product::Cnc
    } else {
        Product::Nrml
    }
}

fn side(row: Row<'_>) -> Result<Side, Stopped> {
    from_delta_side(&row.text("side")?).map_err(|_| "side")
}

/// When something happened, in RFC 3339. Delta writes some times so and
/// others in microseconds.
fn at(row: Row<'_>) -> Option<String> {
    let text = row.id("created_at").ok()?;
    let Ok(micros) = text.parse::<i128>() else {
        return Some(text);
    };
    OffsetDateTime::from_unix_timestamp_nanos(micros.checked_mul(1_000)?)
        .ok()?
        .format(&Rfc3339)
        .ok()
}

/// The place of the wallet money is kept in.
fn money(wallets: &[Value]) -> Option<usize> {
    MONEY.iter().find_map(|currency| {
        wallets
            .iter()
            .position(|wallet| wallet["asset_symbol"] == *currency)
    })
}

/// The money free to trade with, from the first wallet of [`MONEY`]. Wallets
/// are never added up: they are in different currencies. An account with
/// none of them has no money.
pub(super) fn funds(wallets: &[Value]) -> Result<Funds, Stopped> {
    let wallet = money(wallets)
        .map(|index| wallets[index].as_object().map(Row::new).ok_or("row"))
        .transpose()?;
    Ok(Funds {
        available: match wallet {
            Some(wallet) => wallet.needed("available_balance")?,
            None => Decimal::ZERO,
        },
        cash: None,
        pledged: None,
        used: match wallet {
            Some(wallet) => wallet.number("blocked_margin")?,
            None => None,
        },
        used_for_mtf: None,
        opening: None,
        added: None,
        withdrawn: None,
        margin_from_pledge: None,
        unsettled: None,
        currency: wallet.and_then(|wallet| wallet.maybe("asset_symbol")),
    })
}

/// The wallets [`funds`] leaves out, coins and other money alike, each as
/// what is held of it.
pub(super) fn coins(wallets: &[Value]) -> Book<Holding> {
    let told = money(wallets);
    let mut book = row::book(wallets, |row| {
        let symbol = row.text("asset_symbol")?;
        Ok(Holding {
            exchange: Exchange::Crypto,
            instrument: symbol.clone(),
            symbol,
            isin: None,
            quantity: row.needed("balance")?,
            awaiting_delivery: Decimal::ZERO,
            used: Decimal::ZERO,
            pledged: Decimal::ZERO,
            haircut: None,
            average_price: None,
            last_price: None,
            close_price: None,
            pnl: None,
        })
    });
    let money = told.and_then(|index| wallets[index]["asset_symbol"].as_str());
    book.rows
        .retain(|coin| !coin.quantity.is_zero() && Some(coin.symbol.as_str()) != money);
    book
}

/// A position, in contracts. Its price is Delta's mark price, which is what
/// it works the profit and the margin out from.
pub(super) fn position(row: Row<'_>) -> Result<Position, Stopped> {
    let symbol = row.text("product_symbol")?;
    let contract = row.part("product")?.ok_or("product")?;
    // An inverse contract pays in the coin, so its profit is not the price's
    // move times a fixed amount.
    if contract.text("notional_type")? != "vanilla" {
        return Err("notional_type");
    }
    let worth = contract.needed("contract_value")?;
    let currency = contract
        .part("quoting_asset")?
        .ok_or("quoting_asset")?
        .text("symbol")?;
    let unrealised = row.number("unrealized_pnl")?;
    Ok(Position {
        exchange: Exchange::Crypto,
        instrument: symbol.clone(),
        product: product(&symbol),
        symbol,
        quantity: row.needed("size")?,
        overnight: None,
        average_price: row.number("entry_price")?,
        last_price: row.number("mark_price")?,
        multiplier: Some(worth),
        realised: row.number("realized_pnl")?,
        unrealised,
        pnl: unrealised,
        currency: Some(currency),
    })
}

/// An order. A take-profit is not one of FlintTrade's order types, so such a
/// row says that it could not be read.
pub(super) fn order(row: Row<'_>) -> Result<OrderRow, Stopped> {
    let symbol = row.text("product_symbol")?;
    let quantity = row.needed("size")?;
    let pending = row.needed("unfilled_size")?;
    let order_type = from_delta_order_type(
        &row.text("order_type")?,
        &row.maybe("stop_order_type").unwrap_or_default(),
    )
    .map_err(|_| "stop_order_type")?;
    let broker_status = row.text("state")?;
    let waits = matches!(order_type, OrderType::StopLimit | OrderType::StopMarket)
        && broker_status == "pending";
    let status = if waits {
        Some(OrderStatus::TriggerPending)
    } else {
        from_delta_order_status(&broker_status, quantity, pending).ok()
    };
    Ok(OrderRow {
        order_id: row.id("id")?,
        exchange_order_id: None,
        exchange: Exchange::Crypto,
        instrument: symbol.clone(),
        side: side(row)?,
        product: product(&symbol),
        symbol,
        order_type,
        validity: (row.maybe("time_in_force").as_deref() == Some("ioc")).then_some(Validity::Ioc),
        quantity,
        filled: quantity.checked_sub(pending).ok_or("unfilled_size")?,
        pending,
        price: row.number("limit_price")?,
        trigger_price: row.number("stop_price")?,
        average_price: row.number("average_fill_price")?,
        status,
        broker_status,
        message: row.maybe("cancellation_reason"),
        tag: row.maybe("client_order_id"),
        placed_at: at(row),
    })
}

pub(super) fn trade(row: Row<'_>) -> Result<Trade, Stopped> {
    let symbol = row.text("product_symbol")?;
    Ok(Trade {
        trade_id: row.id("id")?,
        order_id: row.id("order_id")?,
        exchange: Exchange::Crypto,
        instrument: symbol.clone(),
        side: side(row)?,
        product: product(&symbol),
        symbol,
        quantity: row.needed("size")?,
        price: row.needed("price")?,
        traded_at: at(row),
    })
}

/// A ticker's last trade. Delta never closes, so there is no day's close.
pub(super) fn price(ticker: &Value) -> Result<Price, Stopped> {
    let row = Row::new(ticker.as_object().ok_or("row")?);
    Ok(Price {
        last: row.needed("close")?,
        previous_close: None,
    })
}
