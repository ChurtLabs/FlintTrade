//! Kotak Neo's account answers in FlintTrade's shape.

use std::collections::BTreeMap;

use flinttrade_core::accounts::book::{Funds, Holding, OrderRow, Position, Trade};
use flinttrade_core::brokers::kotakneo::{
    KotakNeoPositionAmounts, KotakNeoPositionLegs, KotakNeoPriceFactors, from_kotakneo_exchange,
    from_kotakneo_order_status, from_kotakneo_order_type, from_kotakneo_position_prices,
    from_kotakneo_position_quantities, from_kotakneo_product, from_kotakneo_side,
    from_kotakneo_validity, is_kotakneo_index_name, to_kotakneo_token,
};
use flinttrade_core::codes::Exchange;
use rust_decimal::Decimal;
use serde_json::Value;

use crate::row::{Row, Stopped, is_over};

/// The segment, exchange and token in a key such as `nse_cm|1333`.
pub(super) fn instrument(key: &str) -> Option<(&str, Exchange, &str)> {
    let (segment, token) = key.split_once('|')?;
    if segment != segment.to_lowercase() {
        return None;
    }
    let exchange = from_kotakneo_exchange(segment).ok()?;
    Some((segment, exchange, to_kotakneo_token(token).ok()?))
}

/// Whether `key` can be priced: an instrument, or an index, which Kotak
/// prices by its name (`nse_cm|Nifty 50`).
pub(super) fn has_price(key: &str) -> bool {
    let is_index = |(segment, name): (&str, &str)| {
        matches!(segment, "nse_cm" | "bse_cm") && is_kotakneo_index_name(name)
    };
    instrument(key).is_some() || key.split_once('|').is_some_and(is_index)
}

pub(super) fn key(row: Row<'_>, segment: &str, token: Stopped) -> Result<String, Stopped> {
    let id = row.id(token)?;
    to_kotakneo_token(&id).map_err(|_| token)?;
    Ok(format!("{}|{id}", segment.to_lowercase()))
}

pub(super) fn placed(row: Row<'_>, name: Stopped) -> Result<(String, Exchange), Stopped> {
    let segment = row.text(name)?;
    let exchange = from_kotakneo_exchange(&segment).map_err(|_| name)?;
    Ok((segment, exchange))
}

/// A text that says something: Kotak fills an empty one with a stand-in.
fn said(row: Row<'_>, name: &str) -> Option<String> {
    row.maybe(name)
        .filter(|text| !matches!(text.as_str(), "NA" | "-" | "--"))
}

/// A price above zero. Kotak writes one that is not there as zero.
fn price(row: Row<'_>, name: Stopped) -> Result<Option<Decimal>, Stopped> {
    Ok(row.number(name)?.filter(|price| *price > Decimal::ZERO))
}

/// The answer that is one object.
pub(super) fn whole(answer: &Value) -> Result<Row<'_>, Stopped> {
    answer.as_object().map(Row::new).ok_or("data")
}

/// The funds. `CollateralValue` is the net and the used margin together in
/// Kotak's own example, and not only what is pledged, so it is left out.
pub(super) fn funds(answer: &Value) -> Result<Funds, Stopped> {
    let row = whole(answer)?;
    Ok(Funds {
        available: row.needed("Net")?,
        cash: None,
        pledged: None,
        used: row.number("MarginUsed")?,
        used_for_mtf: None,
        opening: None,
        added: None,
        withdrawn: None,
        margin_from_pledge: None,
        unsettled: None,
        currency: None,
    })
}

/// A holding. Kotak gives how many can be sold and not why the rest cannot,
/// so what is pledged or not delivered yet is among those in use.
pub(super) fn holding(row: Row<'_>) -> Result<Holding, Stopped> {
    let (segment, exchange) = placed(row, "exchangeSegment")?;
    let quantity = row.needed("quantity")?;
    let free = row.number("sellableQuantity")?.unwrap_or(quantity);
    Ok(Holding {
        symbol: row.text("displaySymbol")?,
        exchange,
        instrument: key(row, &segment, "exchangeIdentifier")?,
        isin: row.maybe("isin"),
        quantity,
        awaiting_delivery: Decimal::ZERO,
        used: quantity
            .checked_sub(free)
            .filter(|used| *used >= Decimal::ZERO)
            .ok_or("sellableQuantity")?,
        pledged: Decimal::ZERO,
        haircut: None,
        average_price: row.number("averagePrice")?,
        last_price: None,
        close_price: price(row, "closingPrice")?,
        pnl: None,
    })
}

/// A position, worked out from what was carried in and what was traded
/// today. Kotak values what was carried at the previous close. For a
/// contract that is the only cost it gives, and the one its margin is
/// settled from; for a share it is not what was paid, so the price is left
/// out.
pub(super) fn position(row: Row<'_>) -> Result<Position, Stopped> {
    let (segment, exchange) = placed(row, "exSeg")?;
    let legs = KotakNeoPositionLegs {
        carry_buy: row.needed("cfBuyQty")?,
        day_buy: row.needed("flBuyQty")?,
        carry_sell: row.needed("cfSellQty")?,
        day_sell: row.needed("flSellQty")?,
    };
    let quantity = from_kotakneo_position_quantities(legs)
        .map_err(|_| "legs")?
        .net;
    let overnight = legs
        .carry_buy
        .checked_sub(legs.carry_sell)
        .ok_or("cfBuyQty")?;
    let amounts = KotakNeoPositionAmounts {
        carry_buy: row.needed("cfBuyAmt")?,
        day_buy: row.needed("buyAmt")?,
        carry_sell: row.needed("cfSellAmt")?,
        day_sell: row.needed("sellAmt")?,
    };
    let factor = |name| Ok::<_, Stopped>(row.number(name)?.unwrap_or(Decimal::ONE));
    let factors = KotakNeoPriceFactors {
        gen_num: factor("genNum")?,
        gen_den: factor("genDen")?,
        prc_num: factor("prcNum")?,
        prc_den: factor("prcDen")?,
        multiplier: factor("multiplier")?,
        precision: row.number("precision")?.unwrap_or(Decimal::TWO),
    };
    let prices = from_kotakneo_position_prices(legs, amounts, factors).map_err(|_| "legs")?;
    let worth = factors
        .multiplier
        .checked_mul(factors.gen_num)
        .and_then(|worth| worth.checked_div(factors.gen_den))
        .and_then(|worth| worth.checked_mul(factors.prc_num))
        .and_then(|worth| worth.checked_div(factors.prc_den))
        .ok_or("multiplier")?;
    let share = matches!(exchange, Exchange::Nse | Exchange::Bse);
    let known = !share || (legs.carry_buy.is_zero() && legs.carry_sell.is_zero());
    Ok(Position {
        symbol: row.text("trdSym")?,
        exchange,
        instrument: key(row, &segment, "tok")?,
        product: from_kotakneo_product(&row.text("prod")?).map_err(|_| "prod")?,
        quantity,
        overnight: Some(overnight),
        average_price: known.then_some(prices.average_price),
        last_price: None,
        multiplier: (worth != Decimal::ONE).then_some(worth),
        realised: known.then_some(prices.realised_pnl),
        unrealised: None,
        pnl: None,
        currency: None,
    })
}

pub(super) fn order(row: Row<'_>) -> Result<OrderRow, Stopped> {
    let (segment, exchange) = placed(row, "exSeg")?;
    let quantity = row.needed("qty")?;
    let filled = row.or_zero("fldQty")?;
    let broker_status = row.text("ordSt")?;
    let status = from_kotakneo_order_status(&broker_status, quantity, filled).ok();
    Ok(OrderRow {
        order_id: row.id("nOrdNo")?,
        exchange_order_id: said(row, "exOrdId"),
        symbol: row.text("trdSym")?,
        exchange,
        instrument: key(row, &segment, "tok")?,
        side: from_kotakneo_side(&row.text("trnsTp")?).map_err(|_| "trnsTp")?,
        product: from_kotakneo_product(&row.text("prod")?).map_err(|_| "prod")?,
        order_type: from_kotakneo_order_type(&row.text("prcTp")?).map_err(|_| "prcTp")?,
        validity: row
            .maybe("vldt")
            .and_then(|validity| from_kotakneo_validity(&validity).ok()),
        quantity,
        filled,
        pending: if is_over(status) {
            Decimal::ZERO
        } else {
            quantity.checked_sub(filled).ok_or("fldQty")?
        },
        price: price(row, "prc")?,
        trigger_price: price(row, "trgPrc")?,
        average_price: price(row, "avgPrc")?,
        status,
        broker_status,
        message: said(row, "rejRsn"),
        tag: said(row, "GuiOrdId"),
        placed_at: said(row, "ordDtTm"),
    })
}

/// A fill. Kotak leaves its token out, so the instrument is its order's.
pub(super) fn trade(row: Row<'_>, orders: &BTreeMap<&str, &OrderRow>) -> Result<Trade, Stopped> {
    // Nothing is known of a report of any other kind.
    if row
        .maybe("rptTp")
        .is_some_and(|kind| !kind.eq_ignore_ascii_case("fill"))
    {
        return Err("rptTp");
    }
    let order_id = row.id("nOrdNo")?;
    let order = orders.get(order_id.as_str()).ok_or("nOrdNo")?;
    let (_, exchange) = placed(row, "exSeg")?;
    if exchange != order.exchange {
        return Err("exSeg");
    }
    Ok(Trade {
        trade_id: row.id("flId")?,
        order_id,
        symbol: row.text("trdSym")?,
        exchange,
        instrument: order.instrument.clone(),
        side: from_kotakneo_side(&row.text("trnsTp")?).map_err(|_| "trnsTp")?,
        product: from_kotakneo_product(&row.text("prod")?).map_err(|_| "prod")?,
        quantity: row.needed("fldQty")?,
        price: row.needed("avgPrc")?,
        traded_at: said(row, "exTm"),
        multiplier: None,
    })
}

/// A quote's key, last price and previous close. Kotak says that `change`
/// is from the previous close, and not of which day its `close` is.
pub(super) fn quote(row: Row<'_>) -> Result<(String, Option<Decimal>, Option<Decimal>), Stopped> {
    let key = format!("{}|{}", row.text("exchange")?, row.id("exchange_token")?);
    let last = price(row, "ltp")?;
    let close = match (last, row.number("change")?) {
        (Some(last), Some(change)) => last.checked_sub(change),
        _ => None,
    };
    Ok((key, last, close.filter(|close| *close > Decimal::ZERO)))
}
