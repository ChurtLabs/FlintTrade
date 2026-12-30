//! Dhan's order books and positions, read into the [`Snapshot`] the
//! emergency close is planned from ([`flatten`](crate::flatten)).
//!
//! Margin-funded shares carried from an earlier day are with the holdings;
//! today's trades in them are with the positions ([`add_carried`]).

use flinttrade_core::brokers::OrderStatus;
use flinttrade_core::brokers::dhan::{
    from_dhan_exchange, from_dhan_order_status, from_dhan_product, from_dhan_side,
};
use flinttrade_core::codes::Side;
use rust_decimal::Decimal;
use serde_json::Value;

use super::orders::{Family, Standing};
use super::reads;
use crate::broker::InstrumentResolver;
use crate::error::WriteError;
use crate::flatten::{
    BookOrder, Contract, Position, Snapshot, Style, add_carried, add_position, ids_are_distinct,
    waiting,
};
use crate::gated::is_canonical_order_id;
use crate::row::{Row, Stopped, is_over, whole_units};

/// Dhan's exit-all closes the whole account and cancels every order, our own
/// exits too, so it is not used.
static STYLE: Style = Style {
    tag_start: "FTE",
    tag_joint: "N",
    commodity: is_uncounted,
    swept: |_| None,
    only_closes: false,
};

/// Whether Dhan does not say what the instrument's quantities count.
fn is_uncounted(key: &str) -> bool {
    ["MCX_COMM|", "NSE_CURRENCY|", "BSE_CURRENCY|"]
        .iter()
        .any(|segment| key.starts_with(segment))
}

const MTF: &str = "MTF";

/// The answers one look at the account is made of.
pub(super) struct Answers {
    pub orders: Vec<Value>,
    pub supers: Vec<Value>,
    /// `None` when they could not be read, as the next two.
    pub forever: Option<Vec<Value>>,
    pub alerts: Option<Vec<Value>>,
    /// The holdings, the margin-funded ones among them.
    pub holdings: Option<Vec<Value>>,
    pub positions: Vec<Value>,
}

fn id_of(row: Row<'_>, name: Stopped) -> Result<String, Stopped> {
    Some(row.id(name)?)
        .filter(|id| is_canonical_order_id(id))
        .ok_or(name)
}

fn contract(row: Row<'_>) -> Result<Contract, Stopped> {
    let segment = row.text("exchangeSegment")?;
    Ok(Contract {
        token: format!("{segment}|{}", row.id("securityId")?),
        product: from_dhan_product(&row.text("productType")?)
            .map_err(|_| "productType")?
            .code()
            .to_owned(),
    })
}

/// FlintTrade's status; `None` for one Dhan does not document, which may
/// still fill.
fn standing(status: &str, quantity: i64, filled: i64) -> Option<OrderStatus> {
    from_dhan_order_status(status, Decimal::from(quantity), Decimal::from(filled)).ok()
}

fn order(value: &Value) -> Result<BookOrder, Stopped> {
    let row = Row::of(value)?;
    let quantity = row.units("quantity")?.ok_or("quantity")?;
    let filled = row.units("filledQty")?.unwrap_or(0);
    let status = standing(&row.text("orderStatus")?, quantity, filled);
    let side = from_dhan_side(&row.text("transactionType")?).map_err(|_| "transactionType")?;
    Ok(BookOrder {
        id: id_of(row, "orderId")?,
        contract: contract(row)?,
        buys: side == Side::Buy,
        quantity,
        filled,
        live: !is_over(status),
        refused: status == Some(OrderStatus::Rejected),
        tag: row.maybe("correlationId").unwrap_or_default(),
        variety: Some(Family::Regular.code().to_owned()),
    })
}

/// Whether a row that cannot be read is about an order that is over, filled
/// nothing and is not ours.
fn irrelevant(value: &Value) -> bool {
    let Ok(row) = Row::of(value) else {
        return false;
    };
    let over = row
        .maybe("orderStatus")
        .is_some_and(|status| is_over(standing(&status, 0, 0)));
    let unfilled = row
        .units("filledQty")
        .is_ok_and(|filled| filled.unwrap_or(0) == 0);
    let ours = row
        .maybe("correlationId")
        .is_some_and(|tag| STYLE.tags(&tag));
    over && unfilled && !ours
}

/// The row of `order_id` in one of Dhan's books.
pub(super) fn find<'a>(orders: &'a [Value], order_id: &str) -> Option<&'a Value> {
    orders.iter().find(|value| {
        Row::of(value)
            .and_then(|row| row.id("orderId"))
            .is_ok_and(|id| id == order_id)
    })
}

/// The status of the order in `value`.
pub(super) fn status(value: &Value) -> Result<OrderStatus, WriteError> {
    let read = || {
        let row = Row::of(value)?;
        let (quantity, filled) = (row.needed("quantity")?, row.or_zero("filledQty")?);
        from_dhan_order_status(&row.text("orderStatus")?, quantity, filled)
            .map_err(|_| "orderStatus")
    };
    read().map_err(|_: Stopped| WriteError::ReadInvalid)
}

/// What a change to the order in `value` has to say again.
pub(super) fn stands(value: &Value) -> Result<Standing, WriteError> {
    let read = || {
        let row = Row::of(value)?;
        let disclosed = row.units("disclosedQuantity")?.unwrap_or(0);
        Ok(Standing {
            disclosed: u64::try_from(disclosed).map_err(|_| "disclosedQuantity")?,
            validity: row.maybe("validity"),
        })
    };
    read().map_err(|_: Stopped| WriteError::OrderUnconfirmed)
}

fn position<R: InstrumentResolver>(value: &Value, names: &R) -> Result<Position, Stopped> {
    let row = Row::of(value)?;
    let contract = contract(row)?;
    let exchange =
        from_dhan_exchange(&row.text("exchangeSegment")?).map_err(|_| "exchangeSegment")?;
    // One order at a time, so an answer that is lost is about one order.
    let most = names
        .most_per_order(&contract.token)
        .and_then(|most| i64::try_from(most).ok())
        .filter(|most| *most > 0);
    Ok(Position {
        symbol: row.text("tradingSymbol")?,
        exchange: exchange.code().to_owned(),
        net: row.units("netQty")?.ok_or("netQty")?,
        day: row.units("dayBuyQty")?.zip(row.units("daySellQty")?),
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
            Err(_) if Row::of(value).and_then(|row| row.units("netQty")) == Ok(Some(0)) => {}
            read => add_position(&mut held, read.map_err(|_| WriteError::ReadInvalid)?)?,
        }
    }
    Ok(held)
}

/// Adds the margin-funded shares carried from an earlier day.
fn add_funded(held: &mut Vec<Position>, holdings: &[Value]) -> Result<(), WriteError> {
    for value in holdings {
        let read = || {
            let Some(funded) = reads::mtf(Row::of(value)?)? else {
                return Ok(None);
            };
            Ok(Some(Position {
                contract: Contract {
                    token: funded.instrument,
                    product: MTF.to_owned(),
                },
                symbol: funded.symbol,
                exchange: funded.exchange.code().to_owned(),
                net: whole_units(funded.quantity).ok_or("mtf_qty")?,
                day: None,
                most: None,
            }))
        };
        if let Some(shares) = read().map_err(|_: Stopped| WriteError::ReadInvalid)? {
            // Dhan does not count what was sold of them today apart: the
            // positions show it.
            add_carried(held, shares, 0)?;
        }
    }
    Ok(())
}

/// The ids of the super orders that may still do something: an entry that is
/// not over, or one that is in with an exit that is not.
fn super_orders(rows: &[Value]) -> Result<Vec<String>, WriteError> {
    let read = |value: &Value| {
        let super_order = Row::of(value)?;
        let id = id_of(super_order, "orderId")?;
        let live = match standing(&super_order.text("orderStatus")?, 0, 0) {
            Some(OrderStatus::Complete) => {
                let legs = super_order.parts("legDetails").unwrap_or_default();
                legs.is_empty()
                    || legs.iter().any(|leg| {
                        !leg.maybe("orderStatus")
                            .is_some_and(|status| is_over(standing(&status, 0, 0)))
                    })
            }
            status => !is_over(status),
        };
        Ok(live.then_some(id))
    };
    rows.iter()
        .filter_map(|value| read(value).transpose())
        .collect::<Result<_, Stopped>>()
        .map_err(|_| WriteError::ReadInvalid)
}

/// The ids of the forever orders that rest. A pair of triggers is in the
/// list twice, and the plan cancels it once.
fn forever_orders(rows: &[Value]) -> Result<Vec<String>, Stopped> {
    let mut resting = Vec::new();
    for value in rows {
        let row = Row::of(value)?;
        let id = id_of(row, "orderId")?;
        if !is_over(standing(&row.text("orderStatus")?, 0, 0)) {
            resting.push(id);
        }
    }
    Ok(resting)
}

/// The ids of the alerts that wait. One that has fired is an order by now.
fn alerts(rows: &[Value]) -> Result<Vec<String>, Stopped> {
    let mut waiting = Vec::new();
    for value in rows {
        let row = Row::of(value)?;
        let over = ["TRIGGERED", "EXPIRED", "CANCELLED"];
        if !over.contains(&row.text("alertStatus")?.to_uppercase().as_str()) {
            waiting.push(id_of(row, "alertId")?);
        }
    }
    Ok(waiting)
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
    let mut orders = orders_of(&answers.orders)?;
    if !ids_are_distinct(&orders) {
        return Err(WriteError::ReadInvalid);
    }
    let mut triggers = Vec::new();
    for id in super_orders(&answers.supers)? {
        // An entry still resting is in the day's book too.
        match orders.iter_mut().find(|order| order.live && order.id == id) {
            Some(entry) => entry.variety = Some(Family::Super.code().to_owned()),
            None => triggers.push((id, Some(Family::Super.code()))),
        }
    }
    let mut read_whole = true;
    let forever = answers.forever.as_deref().map(forever_orders);
    let alerts = answers.alerts.as_deref().map(alerts);
    for (family, resting) in [(Family::Forever, forever), (Family::Alert, alerts)] {
        match resting {
            Some(Ok(ids)) => triggers.extend(ids.into_iter().map(|id| (id, Some(family.code())))),
            // The rest is closed all the same, and the account never reads
            // quiet.
            Some(Err(_)) | None => read_whole = false,
        }
    }
    let mut held = positions_of(&answers.positions, names)?;
    let mut with_funded = held.clone();
    let funded = answers.holdings.as_deref();
    if funded.is_some_and(|rows| add_funded(&mut with_funded, rows).is_ok()) {
        held = with_funded;
    } else {
        read_whole = false;
    }
    Ok(Snapshot {
        style: &STYLE,
        orders,
        gtt: triggers,
        positions: held,
        read_whole,
    })
}

/// The net units of one instrument in one product, and whether they are a
/// position to close: a delivery holding sold today is not one.
///
/// `holdings` are needed for margin-funded shares only.
pub(super) fn held_in<R: InstrumentResolver>(
    positions: &[Value],
    holdings: Option<&[Value]>,
    names: &R,
    key: &str,
    product: &str,
) -> Result<(i64, bool), WriteError> {
    let mut held = positions_of(positions, names)?;
    if product == MTF {
        add_funded(&mut held, holdings.ok_or(WriteError::ReadInvalid)?)?;
    }
    Ok(held
        .iter()
        .find(|held| held.contract.token == key && held.contract.product == product)
        .map_or((0, false), |held| (held.net, held.open())))
}
