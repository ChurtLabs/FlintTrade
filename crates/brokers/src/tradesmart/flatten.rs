//! TradeSmart's order book, alerts and positions, read into the
//! [`Snapshot`] the emergency close is planned from
//! ([`flatten`](crate::flatten)).
//!
//! Margin-funded shares carried from an earlier day are with the holdings;
//! today's trades in them are with the positions ([`add_carried`]).

use flinttrade_core::brokers::OrderStatus;
use flinttrade_core::brokers::tradesmart::{
    from_tradesmart_exchange, from_tradesmart_order_status, from_tradesmart_product,
    from_tradesmart_side,
};
use flinttrade_core::codes::Side;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde_json::Value;

use super::orders::{Changed, Variety};
use super::reads;
use crate::broker::InstrumentResolver;
use crate::error::WriteError;
use crate::flatten::{
    BookOrder, Contract, Position, Snapshot, Style, add_carried, add_position, ids_are_distinct,
    waiting,
};
use crate::gated::is_canonical_order_id;
use crate::row::{Row, Stopped};

/// Letters and digits only, as TradeSmart does not say what a tag may hold;
/// it has no exit-all.
static STYLE: Style = Style {
    tag_start: "FTE",
    tag_joint: "N",
    uncounted: is_uncounted,
    swept: |_| None,
    only_closes: false,
};

fn is_uncounted(key: &str) -> bool {
    ["MCX|", "CDS|", "BCD|"]
        .iter()
        .any(|exchange| key.starts_with(exchange))
}

const MTF: &str = "MTF";

/// The answers one look at the account is made of.
pub(super) struct Answers {
    pub orders: Vec<Value>,
    /// The resting alerts; `None` when they could not be read.
    pub alerts: Option<Vec<Value>>,
    pub positions: Vec<Value>,
    /// The margin-funded holdings; `None` when they could not be read.
    pub funded: Option<Vec<Value>>,
}

fn units(row: Row<'_>, name: Stopped) -> Result<Option<i64>, Stopped> {
    row.number(name)?
        .map(|units| {
            let whole = units.is_integer().then(|| units.to_i64()).flatten();
            whole.ok_or(name)
        })
        .transpose()
}

fn row(value: &Value) -> Result<Row<'_>, Stopped> {
    value.as_object().map(Row::new).ok_or("row")
}

/// FlintTrade's product, a cover or bracket order's kept apart: an order of
/// our own cannot close one.
fn product(row: Row<'_>) -> Result<String, Stopped> {
    let code = row.text("prd")?;
    Ok(match code.as_str() {
        "H" => "CO".to_owned(),
        "B" => "BO".to_owned(),
        _ => from_tradesmart_product(&code)
            .map_err(|_| "prd")?
            .code()
            .to_owned(),
    })
}

fn contract(row: Row<'_>, product: String) -> Result<Contract, Stopped> {
    Ok(Contract {
        token: format!("{}|{}", row.text("exch")?, row.text("token")?),
        product,
    })
}

/// Whether an order may still fill, and whether it was refused. A status
/// TradeSmart does not document may still fill.
fn standing(status: &str, quantity: i64, filled: i64) -> (bool, bool) {
    match from_tradesmart_order_status(status, Decimal::from(quantity), Decimal::from(filled)) {
        Ok(OrderStatus::Rejected) => (false, true),
        Ok(OrderStatus::Complete | OrderStatus::Cancelled) => (false, false),
        _ => (true, false),
    }
}

fn variety_of(row: Row<'_>) -> Variety {
    // The entry of one is an order of its own; its exit legs name it.
    match (row.maybe("prd").as_deref(), row.maybe("snonum")) {
        (Some("H"), Some(_)) => Variety::Cover,
        (Some("B"), Some(_)) => Variety::Bracket,
        _ => Variety::Regular,
    }
}

fn order(value: &Value) -> Result<BookOrder, Stopped> {
    let row = row(value)?;
    let quantity = units(row, "qty")?.ok_or("qty")?;
    let filled = units(row, "fillshares")?.unwrap_or(0);
    let (live, refused) = standing(&row.text("status")?, quantity, filled);
    let id = row.text("norenordno")?;
    if !is_canonical_order_id(&id) {
        return Err("norenordno");
    }
    let side = from_tradesmart_side(&row.text("trantype")?).map_err(|_| "trantype")?;
    Ok(BookOrder {
        id,
        contract: contract(row, product(row)?)?,
        buys: side == Side::Buy,
        quantity,
        filled,
        live,
        refused,
        tag: row.maybe("remarks").unwrap_or_default(),
        variety: Some(variety_of(row).code().to_owned()),
    })
}

/// Whether a row that cannot be read is about an order that is over, filled
/// nothing and is not ours.
fn irrelevant(value: &Value) -> bool {
    let Ok(row) = row(value) else {
        return false;
    };
    let over = row
        .maybe("status")
        .is_some_and(|status| !standing(&status, 0, 0).0);
    let unfilled = units(row, "fillshares").is_ok_and(|filled| filled.unwrap_or(0) == 0);
    over && unfilled && !row.maybe("remarks").is_some_and(|tag| STYLE.tags(&tag))
}

/// The row of `order_id` in the day's book.
pub(super) fn find<'a>(orders: &'a [Value], order_id: &str) -> Option<&'a Value> {
    orders
        .iter()
        .find(|row| row.get("norenordno").and_then(Value::as_str) == Some(order_id))
}

/// The variety of the order in `value`.
pub(super) fn variety(value: &Value) -> Variety {
    row(value).map_or(Variety::Regular, variety_of)
}

/// The status of the order in `value`.
pub(super) fn status(value: &Value) -> Result<OrderStatus, WriteError> {
    let read = || {
        let row = row(value)?;
        let (quantity, filled) = (row.needed("qty")?, row.or_zero("fillshares")?);
        from_tradesmart_order_status(&row.text("status")?, quantity, filled).map_err(|_| "status")
    };
    read().map_err(|_: Stopped| WriteError::ReadInvalid)
}

/// What a change to the order in `value` has to say again.
pub(super) fn changed(value: &Value) -> Result<Changed, WriteError> {
    let read = || {
        let row = row(value)?;
        let product: tradesmart::Product = row.text("prd")?.parse().map_err(|_| "prd")?;
        Ok(Changed {
            exchange: from_tradesmart_exchange(&row.text("exch")?).map_err(|_| "exch")?,
            symbol: row.text("tsym")?,
            product: Some(product)
                .filter(tradesmart::Product::is_known)
                .ok_or("prd")?,
            tag: row.maybe("remarks"),
        })
    };
    read().map_err(|_: Stopped| WriteError::OrderUnconfirmed)
}

fn position<R: InstrumentResolver>(value: &Value, names: &R) -> Result<Position, Stopped> {
    let row = row(value)?;
    let contract = contract(row, product(row)?)?;
    // One order at a time, so an answer that is lost is about one order.
    let most = names
        .most_per_order(&contract.token)
        .and_then(|most| i64::try_from(most).ok())
        .filter(|most| *most > 0);
    Ok(Position {
        // What the exit's order has to call it.
        symbol: row.text("tsym")?,
        exchange: row.text("exch")?,
        net: units(row, "netqty")?.ok_or("netqty")?,
        day: units(row, "daybuyqty")?.zip(units(row, "daysellqty")?),
        most,
        contract,
    })
}

fn positions_of<R: InstrumentResolver>(
    rows: &[Value],
    names: &R,
) -> Result<Vec<Position>, WriteError> {
    let mut held = Vec::new();
    for value in rows {
        match position(value, names) {
            // Nothing is open in it, whatever it is.
            Err(_) if row(value).and_then(|row| units(row, "netqty")) == Ok(Some(0)) => {}
            read => add_position(&mut held, read.map_err(|_| WriteError::ReadInvalid)?)?,
        }
    }
    Ok(held)
}

/// Adds the margin-funded shares carried from an earlier day.
fn add_funded(held: &mut Vec<Position>, holdings: &[Value]) -> Result<(), WriteError> {
    for value in holdings {
        // The same shares, once for each exchange they are listed on.
        let read = || {
            let row = row(value)?;
            let shares = reads::holding(row)?;
            let whole = |units: Decimal| units.to_i64().filter(|_| units.is_integer());
            let carried = whole(shares.quantity).ok_or("holdqty")?;
            let used = whole(shares.used).ok_or("usedqty")?;
            let listed = row
                .parts("exch_tsym")?
                .into_iter()
                .map(|on| {
                    Ok(Position {
                        contract: contract(on, MTF.to_owned())?,
                        symbol: on.text("tsym")?,
                        exchange: on.text("exch")?,
                        net: carried,
                        day: None,
                        most: None,
                    })
                })
                .collect::<Result<Vec<_>, Stopped>>()?;
            Ok((listed, used))
        };
        let (mut listed, used) = read().map_err(|_: Stopped| WriteError::ReadInvalid)?;
        let traded = |on: &Position| held.iter().any(|held| held.contract == on.contract);
        let shares = match listed.iter().filter(|on| traded(on)).count() {
            0 => listed.iter().position(|on| on.exchange == "NSE"),
            1 => listed.iter().position(traded),
            // Traded on both today: how much is left cannot be told.
            _ => return Err(WriteError::ReadInvalid),
        };
        if !listed.is_empty() {
            add_carried(held, listed.swap_remove(shares.unwrap_or(0)), used)?;
        }
    }
    Ok(())
}

/// A resting alert, by its id and what cancels it.
fn alert(value: &Value) -> Result<(String, Option<&'static str>), WriteError> {
    let read = || {
        let row = row(value)?;
        let oco = matches!(
            row.maybe("ai_t").as_deref(),
            Some("LMT_BOS_O" | "LMT_SOB_O")
        );
        let variety = if oco { Variety::Oco } else { Variety::Gtt };
        Ok((row.text("al_id")?, Some(variety.code())))
    };
    read().map_err(|_: Stopped| WriteError::ReadInvalid)
}

/// Which kind of alert `id` is; `None` when it is not in the list.
pub(super) fn alert_kind(alerts: &[Value], id: &str) -> Option<Variety> {
    let mut read = alerts.iter().filter_map(|row| alert(row).ok());
    let (_, code) = read.find(|(alert, _)| alert == id)?;
    Variety::from_code(code?)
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
    Ok(waiting(&orders_of(orders)?, key, product, side))
}

/// One look at the account.
///
/// # Errors
///
/// [`WriteError::ReadInvalid`] when a row that may matter cannot be read.
pub(super) fn snapshot<R: InstrumentResolver>(
    answers: &Answers,
    names: &R,
) -> Result<Snapshot, WriteError> {
    let orders = orders_of(&answers.orders)?;
    if !ids_are_distinct(&orders) {
        return Err(WriteError::ReadInvalid);
    }
    let alerts = answers.alerts.as_deref();
    let gtt: Vec<_> = alerts
        .into_iter()
        .flatten()
        .filter_map(|row| alert(row).ok())
        .collect();
    let gtt_read = alerts.is_some_and(|rows| rows.len() == gtt.len());
    let mut held = positions_of(&answers.positions, names)?;
    let mut with_funded = held.clone();
    let mtf_read = answers
        .funded
        .as_ref()
        .is_some_and(|funded| add_funded(&mut with_funded, funded).is_ok());
    if mtf_read {
        held = with_funded;
    }
    Ok(Snapshot {
        style: &STYLE,
        orders,
        gtt,
        positions: held,
        read_whole: gtt_read && mtf_read,
    })
}

/// The net units of one instrument in one product, and whether they are a
/// position to close: a delivery holding sold today is not one.
///
/// `funded` is needed for margin-funded shares only.
pub(super) fn held_in<R: InstrumentResolver>(
    positions: &[Value],
    funded: Option<&[Value]>,
    names: &R,
    key: &str,
    product: &str,
) -> Result<(i64, bool), WriteError> {
    let mut held = positions_of(positions, names)?;
    if product == MTF {
        add_funded(&mut held, funded.ok_or(WriteError::ReadInvalid)?)?;
    }
    Ok(held
        .iter()
        .find(|held| held.contract.token == key && held.contract.product == product)
        .map_or((0, false), |held| (held.net, held.open())))
}

/// The most units of one order, in whole lots, from TradeSmart's own
/// description of the contract.
pub(super) fn most(security: &Value) -> Option<u64> {
    let row = row(security).ok()?;
    let read = |name| units(row, name).ok().flatten();
    let lot = u64::try_from(read("ls")?).ok()?;
    let freeze = u64::try_from(read("frzqty")?).ok()?;
    let lots = freeze.checked_div(lot)?;
    lots.checked_mul(lot).filter(|most| *most > 0)
}
