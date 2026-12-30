//! Dhan's account answers in FlintTrade's shape.

use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade};
use flinttrade_core::accounts::today::Price;
use flinttrade_core::brokers::OrderStatus;
use flinttrade_core::brokers::dhan::{
    from_dhan_exchange, from_dhan_order_status, from_dhan_order_type, from_dhan_product,
    from_dhan_side, from_dhan_validity,
};
use flinttrade_core::codes::{Exchange, Product, Side};
use rust_decimal::Decimal;
use serde_json::Value;

use crate::approval::Approved;
use crate::kept::{Kept, with_entry_id};
use crate::row::{self, Row, Stopped, is_over};

struct Named {
    instrument: String,
    exchange: Exchange,
    symbol: String,
}

fn named_on(row: Row<'_>, segment: &str, field: Stopped) -> Result<Named, Stopped> {
    Ok(Named {
        exchange: from_dhan_exchange(segment).map_err(|_| field)?,
        instrument: format!("{segment}|{}", row.id("securityId")?),
        symbol: row.text("tradingSymbol")?,
    })
}

fn named(row: Row<'_>) -> Result<Named, Stopped> {
    named_on(row, &row.text("exchangeSegment")?, "exchangeSegment")
}

/// A holding names its exchange, not its segment. Shares that trade on both
/// are under `ALL`, with the NSE's id.
fn share(row: Row<'_>) -> Result<Named, Stopped> {
    let segment = match row.text("exchange")?.as_str() {
        "ALL" | "NSE" | "NSE_EQ" => "NSE_EQ",
        "BSE" | "BSE_EQ" => "BSE_EQ",
        _ => return Err("exchange"),
    };
    named_on(row, segment, "exchange")
}

fn side(row: Row<'_>) -> Result<Side, Stopped> {
    from_dhan_side(&row.text("transactionType")?).map_err(|_| "transactionType")
}

fn product(row: Row<'_>) -> Result<Product, Stopped> {
    from_dhan_product(&row.text("productType")?).map_err(|_| "productType")
}

/// The answer that is one object.
fn whole(answer: &Value) -> Result<Row<'_>, Stopped> {
    answer.as_object().map(Row::new).ok_or("answer")
}

pub(super) fn funds(answer: &Value) -> Result<Funds, Stopped> {
    let row = whole(answer)?;
    Ok(Funds {
        // Dhan's spelling.
        available: row.needed("availabelBalance")?,
        cash: None,
        pledged: None,
        used: row.number("utilizedAmount")?,
        used_for_mtf: None,
        opening: row.number("sodLimit")?,
        added: None,
        withdrawn: None,
        margin_from_pledge: row.number("collateralAmount")?,
        unsettled: None,
        currency: None,
    })
}

fn holding(row: Row<'_>) -> Result<Holding, Stopped> {
    let share = share(row)?;
    let quantity = row.needed("totalQty")?;
    let pledged = row.or_zero("collateralQty")?;
    let used = match row.number("availableQty")? {
        None => Decimal::ZERO,
        // What is neither free nor pledged.
        Some(free) => quantity
            .checked_sub(pledged)
            .and_then(|rest| rest.checked_sub(free))
            .filter(|used| *used >= Decimal::ZERO)
            .ok_or("availableQty")?,
    };
    Ok(Holding {
        symbol: share.symbol,
        exchange: share.exchange,
        instrument: share.instrument,
        isin: row.maybe("isin"),
        quantity,
        awaiting_delivery: row.or_zero("t1Qty")?,
        used,
        pledged,
        haircut: None,
        average_price: row.number("avgCostPrice")?,
        last_price: row.number("lastTradedPrice")?,
        close_price: None,
        pnl: None,
    })
}

/// How many of a share are approved for sale.
pub(super) fn approved(row: Row<'_>) -> Result<Approved, Stopped> {
    Ok(Approved {
        isin: row.text("isin")?,
        held: row.needed("totalQty")?,
        approved: row.needed("aprvdQty")?,
    })
}

/// How many of a holding's shares were bought on margin.
fn funded(row: Row<'_>) -> Result<Decimal, Stopped> {
    row.or_zero("mtf_qty")?
        .checked_add(row.or_zero("mtf_t1_qty")?)
        .ok_or("mtf_qty")
}

/// The shares held outright. A row of margin-funded shares alone is
/// [`mtf`]'s.
pub(super) fn held(rows: &[Value]) -> Book<Holding> {
    let book = row::book(rows, |row| {
        let share = holding(row)?;
        let only_funded = share.quantity.is_zero() && !funded(row)?.is_zero();
        Ok((!only_funded).then_some(share))
    });
    Book {
        rows: book.rows.into_iter().flatten().collect(),
        unread: book.unread,
    }
}

/// The margin-funded shares of a holding, as the position they are. Dhan
/// says its total is of delivered shares and ones on their way, and counts
/// these apart.
pub(super) fn mtf(row: Row<'_>) -> Result<Option<Position>, Stopped> {
    let quantity = funded(row)?;
    if quantity.is_zero() {
        return Ok(None);
    }
    let share = share(row)?;
    Ok(Some(Position {
        symbol: share.symbol,
        exchange: share.exchange,
        instrument: share.instrument,
        product: Product::Mtf,
        quantity,
        overnight: Some(quantity),
        average_price: row.number("avgCostPrice")?,
        last_price: row.number("lastTradedPrice")?,
        multiplier: None,
        realised: None,
        unrealised: None,
        pnl: None,
        currency: None,
    }))
}

pub(super) fn position(row: Row<'_>) -> Result<Position, Stopped> {
    // A pair such as EURUSD pays in a currency Dhan does not name.
    if row.flag("crossCurrency")? {
        return Err("crossCurrency");
    }
    let named = named(row)?;
    let carried = (
        row.number("carryForwardBuyQty")?,
        row.number("carryForwardSellQty")?,
    );
    let overnight = match carried {
        (None, None) => None,
        (bought, sold) => Some(
            bought
                .unwrap_or_default()
                .checked_sub(sold.unwrap_or_default())
                .ok_or("carryForwardBuyQty")?,
        ),
    };
    let realised = row.number("realizedProfit")?;
    let unrealised = row.number("unrealizedProfit")?;
    Ok(Position {
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        product: product(row)?,
        quantity: row.needed("netQty")?,
        overnight,
        average_price: row.number("costPrice")?,
        last_price: None,
        multiplier: row.number("multiplier")?,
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
    let quantity = row.needed("quantity")?;
    let filled = row.or_zero("filledQty")?;
    let broker_status = row.text("orderStatus")?;
    let status = from_dhan_order_status(&broker_status, quantity, filled).ok();
    Ok(OrderRow {
        order_id: row.id("orderId")?,
        exchange_order_id: row.maybe("exchangeOrderId"),
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        side: side(row)?,
        product: product(row)?,
        order_type: from_dhan_order_type(&row.text("orderType")?).map_err(|_| "orderType")?,
        validity: row
            .maybe("validity")
            .and_then(|validity| from_dhan_validity(&validity).ok()),
        quantity,
        filled,
        pending: if is_over(status) {
            Decimal::ZERO
        } else {
            quantity.checked_sub(filled).ok_or("filledQty")?
        },
        price: row.number("price")?,
        trigger_price: row.number("triggerPrice")?,
        average_price: row.number("averageTradedPrice")?,
        status,
        broker_status,
        message: row.maybe("omsErrorDescription"),
        tag: row.maybe("correlationId"),
        placed_at: row.maybe("createTime"),
    })
}

/// A forever order; `None` for one that is over. A pair is two rows of one
/// id, which [`one_each`](crate::kept::one_each) puts together. Its trading
/// symbol may be left out.
pub(super) fn kept(row: Row<'_>) -> Result<Option<Kept>, Stopped> {
    let status = from_dhan_order_status(&row.text("orderStatus")?, Decimal::ZERO, Decimal::ZERO);
    if is_over(status.ok()) {
        return Ok(None);
    }
    let segment = row.text("exchangeSegment")?;
    Ok(Some(Kept {
        id: row.id("orderId")?,
        symbol: row.maybe("tradingSymbol").unwrap_or_default(),
        exchange: from_dhan_exchange(&segment).map_err(|_| "exchangeSegment")?,
        instrument: format!("{segment}|{}", row.id("securityId")?),
        side: side(row)?,
        product: product(row)?,
        quantity: row.needed("quantity")?,
        triggers: vec![row.needed("triggerPrice")?],
        expires_at: None,
        entry_left: None,
    }))
}

/// The stop and target of a super order, for the units of its entry that have
/// filled and that neither has closed; `None` once nothing of it can trade any
/// more. Of the two only one ever fills.
pub(super) fn with_entry(row: Row<'_>) -> Result<Option<Kept>, Stopped> {
    let quantity: Decimal = row.needed("quantity")?;
    let status = |row: Row<'_>| -> Result<Option<OrderStatus>, Stopped> {
        let text = row.text("orderStatus")?;
        // One Dhan does not document may still trade.
        Ok(from_dhan_order_status(&text, Decimal::ZERO, Decimal::ZERO).ok())
    };
    let entry = status(row)?;
    let filled = match (entry, row.number("filledQty")?) {
        (_, Some(filled)) => filled,
        (Some(OrderStatus::Complete), None) => quantity,
        _ => return Err("filledQty"),
    };
    let entry_left = if is_over(entry) {
        Decimal::ZERO
    } else {
        (quantity - filled).max(Decimal::ZERO)
    };
    let mut prices = [row.number("stopLossPrice")?, row.number("targetPrice")?];
    let (mut closed, mut waits, mut exits) = (Decimal::ZERO, false, 0);
    for leg in row.parts("legDetails")? {
        let place = match leg.text("legName")?.as_str() {
            "STOP_LOSS_LEG" => 0,
            "TARGET_LEG" => 1,
            _ => continue,
        };
        exits += 1;
        waits |= !is_over(status(leg)?);
        closed += leg.number("filledQty")?.unwrap_or_default();
        // The stop's own price is where it follows to.
        if let Some(price) = leg.number("price")?.filter(|price| !price.is_zero()) {
            prices[place] = Some(price);
        }
    }
    let quantity = (filled - closed).max(Decimal::ZERO);
    // One that says nothing of its exits may still have them.
    let waits = (waits || exits == 0) && !quantity.is_zero();
    if !waits && entry_left.is_zero() {
        return Ok(None);
    }
    let segment = row.text("exchangeSegment")?;
    let mut triggers: Vec<Decimal> = prices.into_iter().flatten().collect();
    triggers.sort_unstable();
    Ok(Some(Kept {
        id: with_entry_id(&row.id("orderId")?),
        symbol: row.maybe("tradingSymbol").unwrap_or_default(),
        exchange: from_dhan_exchange(&segment).map_err(|_| "exchangeSegment")?,
        instrument: format!("{segment}|{}", row.id("securityId")?),
        side: side(row)?.opposite(),
        product: product(row)?,
        quantity,
        triggers,
        expires_at: None,
        entry_left: Some(entry_left),
    }))
}

pub(super) fn trade(row: Row<'_>) -> Result<Trade, Stopped> {
    let named = named(row)?;
    Ok(Trade {
        trade_id: row.id("exchangeTradeId")?,
        order_id: row.id("orderId")?,
        symbol: named.symbol,
        exchange: named.exchange,
        instrument: named.instrument,
        side: side(row)?,
        product: product(row)?,
        quantity: row.needed("tradedQuantity")?,
        price: row.needed("tradedPrice")?,
        traded_at: row
            .maybe("exchangeTime")
            .or_else(|| row.maybe("createTime")),
        multiplier: None,
    })
}

/// An instrument's last price; `None` when it has not traded.
pub(super) fn price(quote: &Value) -> Result<Option<Price>, Stopped> {
    let last = whole(quote)?.needed("last_price")?;
    Ok((last > Decimal::ZERO).then_some(Price {
        last,
        previous_close: None,
    }))
}

pub(super) fn margin(answer: &Value) -> Result<Decimal, Stopped> {
    whole(answer)?.needed("totalMargin")
}

/// The margin of several orders together: `totalMargin` in Dhan's pages and
/// `total_margin` in its SDK. Both at once is not an answer.
pub(super) fn basket_margin(answer: &Value) -> Result<Decimal, Stopped> {
    let row = whole(answer)?;
    match (row.number("totalMargin")?, row.number("total_margin")?) {
        (Some(margin), None) | (None, Some(margin)) if margin >= Decimal::ZERO => Ok(margin),
        _ => Err("total margin"),
    }
}
