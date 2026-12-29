//! Upstox's account answers in FlintTrade's shape.
//!
//! A row either reads whole or names the field that stopped it. A figure
//! that is absent or null is left out; one that is there but is not a number
//! stops the row.

use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade, Unread};
use flinttrade_core::brokers::upstox::{
    from_upstox_instrument_key, from_upstox_order_status, from_upstox_order_type,
    from_upstox_product, from_upstox_side, from_upstox_validity,
};
use flinttrade_core::codes::{Exchange, Product, Side};
use rust_decimal::Decimal;
use serde_json::{Map, Value};

use super::mapping;
use crate::account::ReadError;
use crate::number::parse_decimal;

/// The field a row could not be read for.
type Stopped = &'static str;

/// One row of an answer.
#[derive(Clone, Copy)]
pub(super) struct Row<'a>(&'a Map<String, Value>);

impl Row<'_> {
    fn number(self, name: Stopped) -> Result<Option<Decimal>, Stopped> {
        let text = match self.0.get(name) {
            None | Some(Value::Null) => return Ok(None),
            Some(Value::Number(number)) => number.to_string(),
            Some(Value::String(text)) if text.trim().is_empty() => return Ok(None),
            Some(Value::String(text)) => text.clone(),
            Some(_) => return Err(name),
        };
        parse_decimal(&text).map(Some).ok_or(name)
    }

    fn needed(self, name: Stopped) -> Result<Decimal, Stopped> {
        self.number(name)?.ok_or(name)
    }

    fn or_zero(self, name: Stopped) -> Result<Decimal, Stopped> {
        Ok(self.number(name)?.unwrap_or_default())
    }

    fn maybe(self, name: &str) -> Option<String> {
        self.0
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(ToOwned::to_owned)
    }

    fn text(self, name: Stopped) -> Result<String, Stopped> {
        self.maybe(name).ok_or(name)
    }

    fn symbol(self) -> Result<String, Stopped> {
        self.maybe("trading_symbol")
            .or_else(|| self.maybe("tradingsymbol"))
            .ok_or("trading_symbol")
    }

    /// The instrument's key and its exchange, which the key names.
    fn instrument(self) -> Result<(String, Exchange), Stopped> {
        let key = self.text("instrument_token")?;
        let (exchange, _) = from_upstox_instrument_key(&key).map_err(|_| "instrument_token")?;
        Ok((key, exchange))
    }

    fn product(self, exchange: Exchange) -> Result<Product, Stopped> {
        from_upstox_product(&self.text("product")?, exchange).map_err(|_| "product")
    }

    fn side(self) -> Result<Side, Stopped> {
        from_upstox_side(&self.text("transaction_type")?).map_err(|_| "transaction_type")
    }
}

/// A list answer, row by row.
pub(super) fn book<T>(
    answer: &Value,
    read: impl Fn(Row<'_>) -> Result<T, Stopped>,
) -> Result<Book<T>, ReadError> {
    let mut book = Book {
        rows: Vec::new(),
        unread: Vec::new(),
    };
    let rows = mapping::rows(answer).map_err(|_| ReadError::Unreadable)?;
    for (index, row) in rows.iter().enumerate() {
        match row.as_object().ok_or("row").and_then(|row| read(Row(row))) {
            Ok(row) => book.rows.push(row),
            Err(field) => book.unread.push(Unread {
                row: Some(index),
                field,
            }),
        }
    }
    Ok(book)
}

pub(super) fn holding(row: Row<'_>) -> Result<Holding, Stopped> {
    let (instrument, exchange) = row.instrument()?;
    Ok(Holding {
        symbol: row.symbol()?,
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
    let (instrument, exchange) = row.instrument()?;
    Ok(Position {
        symbol: row.symbol()?,
        exchange,
        instrument,
        product: row.product(exchange)?,
        quantity: row.needed("quantity")?,
        overnight: row.number("overnight_quantity")?,
        average_price: row.number("average_price")?,
        last_price: row.number("last_price")?,
        multiplier: row.number("multiplier")?,
        realised: row.number("realised")?,
        unrealised: row.number("unrealised")?,
        pnl: row.number("pnl")?,
    })
}

pub(super) fn order(row: Row<'_>) -> Result<OrderRow, Stopped> {
    let (instrument, exchange) = row.instrument()?;
    let quantity = row.needed("quantity")?;
    let filled = row.or_zero("filled_quantity")?;
    let broker_status = row.text("status")?;
    Ok(OrderRow {
        order_id: row.text("order_id")?,
        exchange_order_id: row.maybe("exchange_order_id"),
        symbol: row.symbol()?,
        exchange,
        instrument,
        side: row.side()?,
        product: row.product(exchange)?,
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

pub(super) fn trade(row: Row<'_>) -> Result<Trade, Stopped> {
    let (instrument, exchange) = row.instrument()?;
    Ok(Trade {
        trade_id: row.text("trade_id")?,
        order_id: row.text("order_id")?,
        symbol: row.symbol()?,
        exchange,
        instrument,
        side: row.side()?,
        product: row.product(exchange)?,
        quantity: row.needed("quantity")?,
        price: row.needed("average_price")?,
        traded_at: row
            .maybe("exchange_timestamp")
            .or_else(|| row.maybe("order_timestamp")),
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
        Row(parent).number(name).map_err(|_| ReadError::Unreadable)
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
    })
}
