//! Kite's account answers in FlintTrade's shape.

use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade};
use flinttrade_core::accounts::today::Price;
use flinttrade_core::brokers::zerodha::{
    from_zerodha_exchange, from_zerodha_order_status, from_zerodha_order_type,
    from_zerodha_product, from_zerodha_side, from_zerodha_validity,
};
use flinttrade_core::codes::{Exchange, Product, Side};
use rust_decimal::Decimal;
use serde_json::Value;
use time::Date;

use super::flatten::may_trigger;
use crate::account::{BasketMargin, ReadError};
use crate::approval::Approved;
use crate::kept::Kept;
use crate::row::{self, Row, Stopped};

struct Named {
    instrument: String,
    exchange: Exchange,
    symbol: String,
}

fn named(row: Row<'_>) -> Result<Named, Stopped> {
    let (code, symbol) = (row.text("exchange")?, row.text("tradingsymbol")?);
    Ok(Named {
        exchange: from_zerodha_exchange(&code).map_err(|_| "exchange")?,
        instrument: format!("{code}:{symbol}"),
        symbol,
    })
}

fn side(row: Row<'_>) -> Result<Side, Stopped> {
    from_zerodha_side(&row.text("transaction_type")?).map_err(|_| "transaction_type")
}

fn product(row: Row<'_>) -> Result<Product, Stopped> {
    from_zerodha_product(&row.text("product")?).map_err(|_| "product")
}

/// The rows of a list answer.
pub(super) fn book<T>(
    data: Option<&Value>,
    read: impl Fn(Row<'_>) -> Result<T, Stopped>,
) -> Result<Book<T>, ReadError> {
    let rows = data
        .and_then(Value::as_array)
        .ok_or(ReadError::Unreadable)?;
    Ok(row::book(rows, read))
}

/// How many of a holding may be sold on `today`. Kite keeps an approval's
/// date beside it, and one of another day is over.
pub(super) fn approved(row: Row<'_>, today: Date) -> Result<Approved, Stopped> {
    let on = row.maybe("authorised_date");
    let over = on.is_some_and(|on| on.get(..10) != Some(today.to_string().as_str()));
    Ok(Approved {
        isin: row.text("isin")?,
        held: row.needed("quantity")?,
        approved: if over {
            Decimal::ZERO
        } else {
            row.needed("authorised_quantity")?
        },
    })
}

/// A holding. Kite's `quantity` is only what has reached the demat account;
/// shares bought and not delivered yet are `t1_quantity` beside it, and
/// margin-funded ones are in `mtf` ([`mtf`]). Its documentation does not say
/// whether pledged shares are inside `quantity`, so they are not added.
pub(super) fn holding(row: Row<'_>) -> Result<Holding, Stopped> {
    let named = named(row)?;
    let awaiting_delivery = row.or_zero("t1_quantity")?;
    Ok(Holding {
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        isin: row.maybe("isin"),
        quantity: row
            .needed("quantity")?
            .checked_add(awaiting_delivery)
            .ok_or("quantity")?,
        awaiting_delivery,
        used: row.or_zero("used_quantity")?,
        pledged: row.or_zero("collateral_quantity")?,
        haircut: None,
        average_price: row.number("average_price")?,
        last_price: row.number("last_price")?,
        close_price: row.number("close_price")?,
        pnl: row.number("pnl")?,
    })
}

/// The margin-funded part of a holding, as the position it is. `None` when
/// there is none.
pub(super) fn mtf(row: Row<'_>) -> Result<Option<Position>, Stopped> {
    let Some(part) = row.part("mtf")? else {
        return Ok(None);
    };
    let quantity = part.or_zero("quantity")?;
    if quantity.is_zero() {
        return Ok(None);
    }
    let named = named(row)?;
    Ok(Some(Position {
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        product: Product::Mtf,
        quantity,
        overnight: Some(quantity),
        average_price: part.number("average_price")?,
        last_price: row.number("last_price")?,
        multiplier: None,
        realised: None,
        unrealised: None,
        pnl: None,
        currency: None,
    }))
}

pub(super) fn position(row: Row<'_>) -> Result<Position, Stopped> {
    let named = named(row)?;
    Ok(Position {
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        product: product(row)?,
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
    let named = named(row)?;
    let quantity = row.needed("quantity")?;
    let filled = row.or_zero("filled_quantity")?;
    let broker_status = row.text("status")?;
    Ok(OrderRow {
        order_id: row.text("order_id")?,
        exchange_order_id: row.maybe("exchange_order_id"),
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        side: side(row)?,
        product: product(row)?,
        order_type: from_zerodha_order_type(&row.text("order_type")?).map_err(|_| "order_type")?,
        validity: row
            .maybe("validity")
            .and_then(|validity| from_zerodha_validity(&validity).ok()),
        quantity,
        filled,
        pending: row.or_zero("pending_quantity")?,
        price: row.number("price")?,
        trigger_price: row.number("trigger_price")?,
        average_price: row.number("average_price")?,
        status: from_zerodha_order_status(&broker_status, quantity, filled).ok(),
        broker_status,
        message: row.maybe("status_message"),
        tag: row.maybe("tag"),
        placed_at: row.maybe("order_timestamp"),
    })
}

/// A trigger as Kite lists it; `None` for one that is over.
pub(super) fn kept(row: Row<'_>) -> Result<Option<Kept>, Stopped> {
    if row
        .maybe("status")
        .is_some_and(|status| !may_trigger(&status))
    {
        return Ok(None);
    }
    let condition = row.part("condition")?.ok_or("condition")?;
    let named = named(condition)?;
    let legs = row.parts("orders")?;
    let first = *legs.first().ok_or("orders")?;
    let (side, product) = (side(first)?, product(first)?);
    let mut quantity = Decimal::ZERO;
    for leg in &legs {
        // Only one leg ever fires.
        quantity = quantity.max(leg.needed("quantity")?);
        if self::side(*leg)? != side || self::product(*leg)? != product {
            return Err("orders");
        }
    }
    let mut triggers = condition.numbers("trigger_values")?;
    triggers.sort_unstable();
    Ok(Some(Kept {
        id: row.id("id")?,
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        side,
        product,
        quantity,
        triggers,
        expires_at: row.maybe("expires_at"),
        entry_left: None,
    }))
}

pub(super) fn trade(row: Row<'_>) -> Result<Trade, Stopped> {
    let named = named(row)?;
    Ok(Trade {
        trade_id: row.text("trade_id")?,
        order_id: row.text("order_id")?,
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        side: side(row)?,
        product: product(row)?,
        quantity: row.needed("quantity")?,
        price: row.needed("average_price")?,
        traded_at: row
            .maybe("fill_timestamp")
            .or_else(|| row.maybe("exchange_timestamp")),
        multiplier: None,
    })
}

/// The equity segment's money. Kite keeps commodity money apart where the
/// two are not joined, and it cannot pay for shares, futures or options on
/// NSE or BSE, so it is not counted.
pub(super) fn funds(data: &Value) -> Result<Funds, ReadError> {
    let read = || {
        let data = Row::new(data.as_object().ok_or("data")?);
        let equity = data.part("equity")?.ok_or("equity")?;
        let free = equity.part("available")?.ok_or("available")?;
        let used = equity.part("utilised")?.ok_or("utilised")?;
        let pledged = free.number("collateral")?;
        Ok(Funds {
            available: equity.needed("net")?,
            cash: free.number("live_balance")?,
            pledged,
            used: used.number("debits")?,
            used_for_mtf: None,
            opening: free.number("opening_balance")?,
            added: free.number("intraday_payin")?,
            withdrawn: used.number("payout")?,
            margin_from_pledge: pledged,
            unsettled: None,
            currency: None,
        })
    };
    read().map_err(|_: Stopped| ReadError::Unreadable)
}

/// One instrument's price in a quote answer.
pub(super) fn price(data: &Value) -> Result<Price, Stopped> {
    let row = Row::new(data.as_object().ok_or("row")?);
    let previous_close = match row.part("ohlc")? {
        Some(day) => day.number("close")?,
        None => None,
    };
    Ok(Price {
        last: row.needed("last_price")?,
        previous_close: previous_close.filter(|close| *close > Decimal::ZERO),
    })
}

/// The margin of the one order that was asked about.
pub(super) fn margin(data: &Value) -> Option<Decimal> {
    let [row] = data.as_array()?.as_slice() else {
        return None;
    };
    Row::new(row.as_object()?).needed("total").ok()
}

/// What Kite blocks for a basket, before and after its hedge.
pub(super) fn basket_margin(data: &Value) -> Option<BasketMargin> {
    let total = |name| {
        let row = Row::new(data.get(name)?.as_object()?);
        let total = row.needed("total").ok()?;
        (total >= Decimal::ZERO).then_some(total)
    };
    Some(BasketMargin {
        together: total("final")?,
        apart: Some(total("initial")?),
    })
}
