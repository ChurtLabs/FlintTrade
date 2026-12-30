//! TradeSmart's account answers in FlintTrade's shape.

use flinttrade_core::accounts::book::{Funds, Holding, OrderRow, Position, Trade};
use flinttrade_core::accounts::today::Price;
use flinttrade_core::brokers::OrderStatus;
use flinttrade_core::brokers::tradesmart::{
    from_tradesmart_exchange, from_tradesmart_order_status, from_tradesmart_order_type,
    from_tradesmart_product, from_tradesmart_side, from_tradesmart_symbol,
    from_tradesmart_validity,
};
use flinttrade_core::codes::{Exchange, Product, Side};
use rust_decimal::Decimal;
use serde_json::{Map, Value};
use tradesmart::{RawObject, RawValue};

use crate::account::ReadError;
use crate::kept::Kept;
use crate::row::{Row, Stopped};

/// An answer as the SDK kept it, its numbers still text.
pub(super) fn value(raw: &RawObject) -> Value {
    fn one(raw: &RawValue) -> Value {
        match raw {
            RawValue::Null => Value::Null,
            RawValue::Bool(is) => Value::Bool(*is),
            RawValue::Number(number) => Value::String(number.as_str().to_owned()),
            RawValue::String(text) => Value::String(text.clone()),
            RawValue::Array(list) => Value::Array(list.iter().map(one).collect()),
            RawValue::Object(object) => value(object),
            // Neither text nor a number, so the row it is in is not read.
            _ => Value::Bool(false),
        }
    }
    let mut object = Map::new();
    for key in raw.keys() {
        if let Some(field) = raw.get(key) {
            object.insert(key.to_owned(), one(field));
        }
    }
    Value::Object(object)
}

struct Named {
    instrument: String,
    exchange: Exchange,
    symbol: String,
}

fn named(row: Row<'_>) -> Result<Named, Stopped> {
    let (code, token) = (row.text("exch")?, row.text("token")?);
    let exchange = from_tradesmart_exchange(&code).map_err(|_| "exch")?;
    Ok(Named {
        exchange,
        instrument: format!("{code}|{token}"),
        symbol: from_tradesmart_symbol(exchange, &row.text("tsym")?).to_owned(),
    })
}

fn side(row: Row<'_>) -> Result<Side, Stopped> {
    from_tradesmart_side(&row.text("trantype")?).map_err(|_| "trantype")
}

fn product(row: Row<'_>) -> Result<Product, Stopped> {
    from_tradesmart_product(&row.text("prd")?).map_err(|_| "prd")
}

/// The sum of the figures `names`, each nothing when it is left out.
fn sum(row: Row<'_>, names: &[Stopped]) -> Result<Decimal, Stopped> {
    names.iter().try_fold(Decimal::ZERO, |sum, name| {
        sum.checked_add(row.or_zero(name)?).ok_or(*name)
    })
}

/// A holding. TradeSmart keeps its shares in separate piles; the total is
/// the one its platform's documentation gives for a holding's value, before
/// today's sales are taken off.
pub(super) fn holding(row: Row<'_>) -> Result<Holding, Stopped> {
    // The same shares on each exchange they trade on.
    let listed = row.parts("exch_tsym")?;
    let on = listed
        .iter()
        .find(|on| on.maybe("exch").as_deref() == Some("NSE"))
        .or_else(|| listed.first())
        .ok_or("exch_tsym")?;
    let named = named(*on)?;
    let piles = sum(
        row,
        &["holdqty", "btstqty", "brkcolqty", "unplgdqty", "benqty"],
    )?;
    let depository = row.or_zero("npoadqty")?.max(row.or_zero("dpqty")?);
    Ok(Holding {
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        isin: on.maybe("isin"),
        quantity: piles.checked_add(depository).ok_or("holdqty")?,
        awaiting_delivery: row.or_zero("btstqty")?,
        used: row.or_zero("usedqty")?,
        pledged: row.or_zero("brkcolqty")?,
        haircut: None,
        average_price: row.number("upldprc")?,
        last_price: None,
        close_price: None,
        pnl: None,
    })
}

/// Shares held on margin, as the position they are.
pub(super) fn mtf(row: Row<'_>) -> Result<Position, Stopped> {
    let held = holding(row)?;
    Ok(Position {
        symbol: held.symbol,
        exchange: held.exchange,
        instrument: held.instrument,
        product: Product::Mtf,
        quantity: held.quantity,
        overnight: Some(held.quantity),
        average_price: held.average_price,
        last_price: None,
        multiplier: None,
        realised: None,
        unrealised: None,
        pnl: None,
        currency: None,
    })
}

pub(super) fn position(row: Row<'_>) -> Result<Position, Stopped> {
    let named = named(row)?;
    let overnight = match (row.number("cfbuyqty")?, row.number("cfsellqty")?) {
        (None, None) => None,
        (bought, sold) => Some(
            bought
                .unwrap_or_default()
                .checked_sub(sold.unwrap_or_default())
                .ok_or("cfbuyqty")?,
        ),
    };
    let multiplier = match (row.number("mult")?, row.number("prcftr")?) {
        (None, None) => None,
        (contract, price) => Some(
            contract
                .unwrap_or(Decimal::ONE)
                .checked_mul(price.unwrap_or(Decimal::ONE))
                .ok_or("mult")?,
        ),
    };
    let (realised, unrealised) = (row.number("rpnl")?, row.number("urmtom")?);
    Ok(Position {
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        product: product(row)?,
        quantity: row.needed("netqty")?,
        overnight,
        average_price: row.number("netavgprc")?,
        last_price: row.number("lp")?,
        multiplier,
        realised,
        unrealised,
        pnl: realised
            .zip(unrealised)
            .and_then(|(booked, open)| booked.checked_add(open)),
        currency: None,
    })
}

pub(super) fn order(row: Row<'_>) -> Result<OrderRow, Stopped> {
    let named = named(row)?;
    let quantity = row.needed("qty")?;
    let filled = row.or_zero("fillshares")?;
    let broker_status = row.text("status")?;
    let status = from_tradesmart_order_status(&broker_status, quantity, filled).ok();
    Ok(OrderRow {
        order_id: row.text("norenordno")?,
        exchange_order_id: row.maybe("exchordid"),
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        side: side(row)?,
        product: product(row)?,
        order_type: from_tradesmart_order_type(&row.text("prctyp")?).map_err(|_| "prctyp")?,
        validity: row
            .maybe("ret")
            .and_then(|validity| from_tradesmart_validity(&validity).ok()),
        quantity,
        filled,
        // TradeSmart does not give it. An order in a state FlintTrade does
        // not know may still be working.
        pending: if matches!(
            status,
            Some(OrderStatus::Complete | OrderStatus::Cancelled | OrderStatus::Rejected)
        ) {
            Decimal::ZERO
        } else {
            quantity.checked_sub(filled).ok_or("fillshares")?
        },
        price: row.number("prc")?,
        trigger_price: row.number("trgprc")?,
        average_price: row.number("avgprc")?,
        status,
        broker_status,
        message: row.maybe("rejreason"),
        tag: row.maybe("remarks"),
        placed_at: row.maybe("norentm"),
    })
}

/// An alert that sends an order. What wakes it is told only where that is a
/// price; one woken by anything else waits all the same.
pub(super) fn kept(row: Row<'_>) -> Result<Kept, Stopped> {
    let named = named(row)?;
    let kind = row.text("ai_t")?;
    let pair = matches!(kind.as_str(), "LMT_BOS_O" | "LMT_SOB_O");
    let mut triggers = Vec::new();
    let mut leg = row;
    let mut quantity = Decimal::ZERO;
    if pair {
        leg = row
            .part("place_order_params")?
            .ok_or("place_order_params")?;
        let other = row.part("place_order_params_leg2")?;
        let other = other.ok_or("place_order_params_leg2")?;
        if side(other)? != side(leg)? || product(other)? != product(leg)? {
            return Err("place_order_params_leg2");
        }
        // Only one leg ever fires.
        quantity = other.needed("qty")?;
        for trigger in row.parts("oivariable")? {
            triggers.push(trigger.needed("d")?);
        }
        triggers.sort_unstable();
    } else if matches!(kind.as_str(), "LTP_A_O" | "LTP_B_O") {
        triggers.push(row.needed("d")?);
    }
    Ok(Kept {
        id: row.text("al_id")?,
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        side: side(leg)?,
        product: product(leg)?,
        quantity: quantity.max(leg.needed("qty")?),
        triggers,
        expires_at: None,
        entry_left: None,
    })
}

pub(super) fn trade(row: Row<'_>) -> Result<Trade, Stopped> {
    let named = named(row)?;
    Ok(Trade {
        trade_id: row.text("flid")?,
        order_id: row.text("norenordno")?,
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        side: side(row)?,
        product: product(row)?,
        quantity: row.needed("flqty")?,
        price: row.needed("flprc")?,
        traded_at: row.maybe("fltm"),
        multiplier: None,
    })
}

/// The account's money. TradeSmart gives no figure for what is free to trade
/// with, so it is worked out: cash, money added today and margin from
/// pledges, less what is withdrawn and what is in use. Cheques not cleared
/// yet are not counted.
///
/// Since what is added, withdrawn and used today is apart from it, the cash
/// is what the day began with.
pub(super) fn funds(data: &Value) -> Result<Funds, ReadError> {
    let read = || {
        let row = Row::new(data.as_object().ok_or("data")?);
        let cash = row.needed("cash")?;
        let free = cash
            .checked_add(sum(row, &["payin", "brkcollamt"])?)
            .ok_or("cash")?;
        Ok(Funds {
            available: free
                .checked_sub(sum(row, &["payout", "marginused"])?)
                .ok_or("cash")?,
            cash: Some(cash),
            pledged: None,
            used: row.number("marginused")?,
            used_for_mtf: None,
            opening: Some(cash),
            added: row.number("payin")?,
            withdrawn: row.number("payout")?,
            margin_from_pledge: row.number("brkcollamt")?,
            unsettled: None,
            currency: None,
        })
    };
    read().map_err(|_: Stopped| ReadError::Unreadable)
}

/// One instrument's price.
pub(super) fn price(data: &Value) -> Result<Price, Stopped> {
    let row = Row::new(data.as_object().ok_or("row")?);
    Ok(Price {
        last: row.needed("lp")?,
        previous_close: row.number("c")?.filter(|close| *close > Decimal::ZERO),
    })
}

/// The field `name` of an answer that is one object.
pub(super) fn needed(data: &Value, name: Stopped) -> Result<Decimal, ReadError> {
    data.as_object()
        .and_then(|data| Row::new(data).needed(name).ok())
        .ok_or(ReadError::Unreadable)
}

/// The text `name` of an answer that is one object.
pub(super) fn text(data: &Value, name: Stopped) -> Result<String, ReadError> {
    data.as_object()
        .and_then(|data| Row::new(data).maybe(name))
        .ok_or(ReadError::Unreadable)
}
