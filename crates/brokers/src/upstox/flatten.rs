//! What the kill switch and the daily loss limit still have to do on an
//! Upstox account, worked out from one read of its orders, GTT orders and
//! positions.
//!
//! The gateway's `plan_emergency_reduction` is the starting point. The
//! rules here:
//!
//! - **Cancels first.** Every resting order and GTT order that is not one of
//!   our own exits is cancelled, ten a plan. A contract is not closed while
//!   an order still rests on it.
//! - **Shorts first.** Positions sold are bought back before positions
//!   bought are sold. That is the order they are sent in only: a long is
//!   not held back while a short waits, or is refused.
//! - **Upstox splits.** An exit asks for the whole open quantity with
//!   `slice` on, so Upstox cuts it at the exchange's freeze quantity. Every
//!   piece carries the exit's tag, and what the pieces have not filled is
//!   asked for again under a new tag.
//! - **Nothing is closed twice.** A contract waits until every piece of the
//!   exits sent for it shows in the order book, and the positions have caught
//!   up with the order book's fills for that instrument. The account does not
//!   read quiet before that either.
//! - **Three refusals and stop.** An exit refused whole by the broker or the
//!   exchange is sent again a second later. After three in one press it is
//!   left, and the account never reads quiet.
//! - **Commodities.** Whether Upstox counts a commodity position in lots or
//!   in units is not proven, so its own exit-all closes that segment, with
//!   no quantity from us. It is asked again after a refusal or when it closed
//!   only a part. Upstox refuses it for more than ten positions and outside
//!   market hours: they are then left, and the account never reads quiet.
//! - A delivery or margin-trading holding sold today shows as a sold
//!   position. It is not one, and is never bought back.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::brokers::OrderStatus;
use flinttrade_core::brokers::upstox::from_upstox_order_status;
use flinttrade_core::brokers::upstox_reads::{from_upstox_order, from_upstox_position};
use flinttrade_core::codes::{Exchange, Side};
use flinttrade_core::safety::emergency::{
    EmergencyPlan, EmergencyPolicy, EmergencyWrite, MAX_PLAN_WRITES,
};
use flinttrade_core::safety::gate::{Payload, Value as GateValue};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde_json::Value;

use super::mapping::{is_gtt_order_id, item_text, rows};
use crate::emergency::{ExitAsked, Protections, hash_of};
use crate::error::WriteError;
use crate::gated::is_canonical_order_id;
use crate::number::parse_decimal;
use crate::router::names_commodity;

/// What every emergency exit's tag starts with.
const TAG_PREFIX: &str = "FTE-";
/// Exits of one contract the broker or exchange may refuse before it is left.
const MAX_REFUSED: usize = 3;
/// Looks at the account (four a second) before a refused exit goes again.
const REFUSED_LOOKS: u32 = 4;
/// Looks before a commodity segment is swept again after a sweep that was
/// taken: its orders cannot be compared with its positions.
const SWEEP_LOOKS: u32 = 8;
/// Looks for which an exit whose orders are not in the book keeps an account
/// with nothing open from reading quiet.
const UNSEEN_LOOKS: u32 = 40;

const CANCEL: &str = "cancel_all_orders";
const EXIT: &str = "exit_all_positions";

/// One instrument in one product: what a position is held in.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Contract {
    token: String,
    product: String,
}

impl Contract {
    /// The start of every exit tag for this contract.
    fn tag_stem(&self) -> String {
        let hash = hash_of(vec![
            ("instrument_token", GateValue::Text(self.token.clone())),
            ("product", GateValue::Text(self.product.clone())),
        ]);
        format!("{TAG_PREFIX}{}-", hash.get(..12).unwrap_or(&hash))
    }
}

#[derive(Debug, Clone)]
struct BookOrder {
    id: String,
    contract: Contract,
    buys: bool,
    quantity: i64,
    filled: i64,
    live: bool,
    refused: bool,
    tag: String,
}

#[derive(Debug, Clone)]
struct Position {
    contract: Contract,
    symbol: String,
    exchange: String,
    net: i64,
    /// Units bought and sold today; `None` when Upstox did not give them.
    day: Option<(i64, i64)>,
}

/// One read of the account.
#[derive(Debug, Clone)]
pub struct Snapshot {
    orders: Vec<BookOrder>,
    gtt: Vec<String>,
    positions: Vec<Position>,
    /// Whether the margin-trading positions were read.
    mtf_read: bool,
}

fn units(dict: &Value, key: &str) -> Result<Option<i64>, WriteError> {
    let text = item_text(dict, key);
    if text.is_empty() {
        return Ok(None);
    }
    parse_decimal(&text)
        .filter(|units| units.fract() == Decimal::ZERO)
        .and_then(|units| units.to_i64())
        .map(Some)
        .ok_or(WriteError::ReadInvalid)
}

fn named(text: String) -> Result<String, WriteError> {
    if text.trim().is_empty() {
        Err(WriteError::ReadInvalid)
    } else {
        Ok(text)
    }
}

/// Whether an order may still fill, and whether it was refused. A status
/// Upstox does not document may still fill.
fn standing(status: &str, quantity: i64, filled: i64) -> (bool, bool) {
    match from_upstox_order_status(status, Decimal::from(quantity), Decimal::from(filled)) {
        Ok(OrderStatus::Rejected) => (false, true),
        Ok(OrderStatus::Complete | OrderStatus::Cancelled) => (false, false),
        Ok(_) => (true, false),
        Err(_) => (
            !status.trim().to_lowercase().starts_with("cancelled"),
            false,
        ),
    }
}

fn order(row: &Value) -> Result<BookOrder, WriteError> {
    let read = from_upstox_order(row).map_err(|_| WriteError::ReadInvalid)?;
    let quantity = units(&read, "quantity")?.unwrap_or(0);
    let filled = units(&read, "filled_quantity")?.unwrap_or(0);
    let (live, refused) = standing(&item_text(&read, "status"), quantity, filled);
    let id = item_text(&read, "orderid");
    if live && !is_canonical_order_id(&id) {
        return Err(WriteError::ReadInvalid);
    }
    let buys = match item_text(&read, "action").to_uppercase().as_str() {
        "BUY" => true,
        "SELL" => false,
        _ => return Err(WriteError::ReadInvalid),
    };
    Ok(BookOrder {
        id,
        contract: Contract {
            token: named(item_text(&read, "instrument_token"))?,
            product: item_text(&read, "product").to_uppercase(),
        },
        buys,
        quantity,
        filled,
        live,
        refused,
        tag: item_text(&read, "tag"),
    })
}

/// Whether a row that cannot be read is about an order that is over, filled
/// nothing and is not ours.
fn irrelevant_order(row: &Value) -> bool {
    let text = |key: &str| row.get(key).and_then(Value::as_str).unwrap_or_default();
    let unfilled = row
        .get("filled_quantity")
        .is_none_or(|filled| filled.is_null() || filled.as_i64() == Some(0));
    !text("status").is_empty()
        && !standing(text("status"), 0, 0).0
        && unfilled
        && !text("tag").starts_with(TAG_PREFIX)
}

fn position(row: &Value) -> Result<Position, WriteError> {
    let read = from_upstox_position(row).map_err(|_| WriteError::ReadInvalid)?;
    let day = units(&read, "day_buy_quantity")?.zip(units(&read, "day_sell_quantity")?);
    Ok(Position {
        contract: Contract {
            token: named(item_text(&read, "instrument_token"))?,
            product: named(item_text(&read, "product"))?.to_uppercase(),
        },
        symbol: named(item_text(&read, "symbol"))?,
        exchange: named(item_text(&read, "exchange"))?.to_uppercase(),
        net: units(&read, "quantity")?.ok_or(WriteError::ReadInvalid)?,
        day,
    })
}

fn is_delivery(product: &str, exchange: &str) -> bool {
    matches!(product, "CNC" | "MTF")
        && matches!(
            Exchange::from_code(exchange),
            Ok(Exchange::Nse | Exchange::Bse)
        )
}

impl Position {
    /// Whether there is something to close: a delivery holding sold today
    /// reads as a sold position and is not one.
    fn open(&self) -> bool {
        self.net > 0 || (self.net < 0 && !is_delivery(&self.contract.product, &self.exchange))
    }
}

/// Reads the order book, GTT book and positions answers. `mtf` is the
/// margin-trading positions, `None` when they could not be read.
///
/// # Errors
///
/// [`WriteError::ReadInvalid`] when a row that may matter cannot be read: an
/// account that cannot be read whole is not planned for.
pub fn snapshot(
    orders: &Value,
    gtt: &Value,
    positions: &Value,
    mtf: Option<&Value>,
) -> Result<Snapshot, WriteError> {
    let orders = rows(orders)?
        .iter()
        .map(|row| (row, order(row)))
        .filter(|(row, read)| read.is_ok() || !irrelevant_order(row))
        .map(|(_, read)| read)
        .collect::<Result<Vec<_>, _>>()?;
    let mut seen = BTreeSet::new();
    if !orders
        .iter()
        .filter(|order| !order.id.is_empty())
        .all(|order| seen.insert(order.id.as_str()))
    {
        return Err(WriteError::ReadInvalid);
    }
    let gtt = rows(gtt)?
        .iter()
        .map(|row| match row.get("gtt_order_id") {
            Some(Value::String(id)) if is_gtt_order_id(id) && is_canonical_order_id(id) => {
                Ok(id.clone())
            }
            _ => Err(WriteError::ReadInvalid),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut held = positions_of(positions)?;
    let mtf = mtf.and_then(|answer| positions_of(answer).ok());
    if let Some(mtf) = &mtf {
        // One the day's positions show too is the same one.
        held.retain(|row| !mtf.iter().any(|other| other.contract == row.contract));
        held.extend(mtf.iter().cloned());
    }
    Ok(Snapshot {
        orders,
        gtt,
        positions: held,
        mtf_read: mtf.is_some(),
    })
}

/// The positions, the rows of one instrument and product added up (an
/// intraday and a cover position are both MIS).
fn positions_of(answer: &Value) -> Result<Vec<Position>, WriteError> {
    let mut held: Vec<Position> = Vec::new();
    for row in rows(answer)? {
        let row = match position(row) {
            // Nothing is open in it, whatever it is.
            Err(_) if row.get("quantity").and_then(Value::as_i64) == Some(0) => continue,
            read => read?,
        };
        let Some(first) = held.iter_mut().find(|held| held.contract == row.contract) else {
            held.push(row);
            continue;
        };
        first.net = first
            .net
            .checked_add(row.net)
            .ok_or(WriteError::ReadInvalid)?;
        first.day = first
            .day
            .zip(row.day)
            .map(|(a, b)| (a.0.saturating_add(b.0), a.1.saturating_add(b.1)));
    }
    Ok(held)
}

/// The net units open in one instrument and product.
///
/// # Errors
///
/// [`WriteError::ReadInvalid`] when the positions cannot be read.
pub fn open_units(positions: &Value, token: &str, product: &str) -> Result<i64, WriteError> {
    Ok(positions_of(positions)?
        .iter()
        .find(|row| row.contract.token == token && row.contract.product == product)
        .filter(|row| row.open())
        .map_or(0, |row| row.net))
}

/// The units that orders still waiting on `side` of one instrument and
/// product may yet fill.
///
/// # Errors
///
/// [`WriteError::ReadInvalid`] when an order that may matter cannot be read.
pub fn waiting_units(
    orders: &Value,
    token: &str,
    product: &str,
    side: Side,
) -> Result<i64, WriteError> {
    let mut waiting = 0_i64;
    for row in rows(orders)? {
        let order = match order(row) {
            Ok(order) => order,
            Err(_) if irrelevant_order(row) => continue,
            Err(error) => return Err(error),
        };
        if order.live
            && order.contract.token == token
            && order.contract.product == product.to_uppercase()
            && order.buys == (side == Side::Buy)
        {
            waiting = waiting.saturating_add(order.quantity.saturating_sub(order.filled).max(0));
        }
    }
    Ok(waiting)
}

/// The start of every tag of an exit-all of one commodity segment.
fn segment_stem(segment: &str) -> String {
    format!("{TAG_PREFIX}{segment}-")
}

/// The Upstox segment an instrument key names.
fn segment_of(token: &str) -> &str {
    token.split_once('|').map_or("", |(segment, _)| segment)
}

/// Whether an instrument key is a commodity's, whose orders and positions
/// may not count in the same unit.
fn commodity_token(token: &str) -> bool {
    let segment = segment_of(token);
    segment.starts_with("MCX") || segment.starts_with("NCDEX") || segment == "NSE_COM"
}

/// Whether `plan` cancels an exit of ours.
pub fn cancels_an_exit(plan: &EmergencyPlan) -> bool {
    plan.writes()
        .iter()
        .any(|write| write.parent_verb == EXIT && write.verb == "cancel_order")
}

fn write(parent_verb: &'static str, verb: &str, fields: &[(&str, String)]) -> EmergencyWrite {
    let mut payload = BTreeMap::from([("_op".to_owned(), GateValue::Text(verb.to_owned()))]);
    for (key, value) in fields {
        payload.insert((*key).to_owned(), GateValue::Text(value.clone()));
    }
    EmergencyWrite {
        parent_verb,
        verb: verb.to_owned(),
        payload: Payload::new(payload),
    }
}

/// The number at the end of an exit tag for `stem`.
fn sequence(tag: &str, stem: &str) -> Option<u32> {
    tag.strip_prefix(stem)?.parse().ok()
}

impl Snapshot {
    /// An exit of ours: it carries our tag, an emergency write placed it, or
    /// Upstox placed it for an exit-all of its segment.
    fn ours(order: &BookOrder, protected: &Protections) -> bool {
        order.tag.starts_with(TAG_PREFIX)
            || protected.exit_order_ids.contains(&order.id)
            || (commodity_token(&order.contract.token) && {
                // A sweep whose answer was lost names none of its orders.
                let stem = segment_stem(segment_of(&order.contract.token));
                let mut sweeps = protected.exits.iter();
                sweeps.any(|(tag, sweep)| tag.starts_with(&stem) && sweep.unanswered())
            })
    }

    /// Whether every order an exit asked for shows in the book, or the
    /// broker refused it.
    fn shown(&self, tag: &str, asked: &ExitAsked) -> bool {
        if asked.refused {
            return true;
        }
        if asked.acknowledged {
            let mut ids = asked.order_ids.iter();
            return ids.all(|id| self.orders.iter().any(|order| order.id == *id));
        }
        asked.units.is_some_and(|units| {
            let pieces = self.orders.iter().filter(|order| order.tag == tag);
            pieces.fold(0_i64, |sum, order| sum.saturating_add(order.quantity)) >= units
        })
    }

    /// Whether an exit of this press was refused whole.
    fn refused(&self, tag: &str, asked: &ExitAsked) -> bool {
        let mut pieces = self
            .orders
            .iter()
            .filter(|order| order.tag == tag || asked.order_ids.contains(&order.id))
            .peekable();
        asked.this_press
            && (asked.refused
                || (pieces.peek().is_some()
                    && pieces.clone().any(|order| order.refused)
                    && pieces.all(|order| !order.live && order.filled == 0)))
    }

    /// Whether the account may still change by itself: an order in the book
    /// has fills the positions do not show, an exit is not in the book yet,
    /// or the margin-trading positions are not known.
    fn unsettled(&self, protected: &Protections) -> bool {
        !self.mtf_read
            || self.orders.iter().any(|order| {
                let token = &order.contract.token;
                order.filled > 0 && !commodity_token(token) && !self.caught_up(token)
            })
            || protected
                .exits
                .iter()
                .any(|(tag, asked)| asked.looks < UNSEEN_LOOKS && !self.shown(tag, asked))
    }

    /// Whether the positions show every fill the order book shows for the
    /// instrument. Counted over all its products, as a conversion moves
    /// units between them.
    fn caught_up(&self, token: &str) -> bool {
        let (mut bought, mut sold) = (0_i64, 0_i64);
        for order in self.orders.iter().filter(|o| o.contract.token == token) {
            if order.buys {
                bought = bought.saturating_add(order.filled);
            } else {
                sold = sold.saturating_add(order.filled);
            }
        }
        let mut day = (0_i64, 0_i64);
        for row in self.positions.iter().filter(|p| p.contract.token == token) {
            let Some((buys, sells)) = row.day else {
                return bought == 0 && sold == 0;
            };
            day = (day.0.saturating_add(buys), day.1.saturating_add(sells));
        }
        day.0 >= bought && day.1 >= sold
    }

    /// The next exit for one open position, or the cancels of exits that no
    /// longer fit it. Empty when it has to wait or is left.
    fn close(&self, position: &Position, protected: &Protections) -> Vec<EmergencyWrite> {
        let buys = position.net < 0;
        let contract = &position.contract;
        let stem = contract.tag_stem();
        let exits: Vec<&BookOrder> = self
            .orders
            .iter()
            .filter(|order| order.contract == *contract && Self::ours(order, protected))
            .collect();
        let asked: Vec<(&String, &ExitAsked)> = protected
            .exits
            .iter()
            .filter(|(tag, _)| tag.starts_with(&stem))
            .collect();
        let unseen = asked.iter().any(|(tag, asked)| !self.shown(tag, asked));
        let resting = self.orders.iter().any(|order| {
            order.live && order.contract.token == contract.token && !Self::ours(order, protected)
        });
        if unseen || resting || !self.caught_up(&contract.token) {
            return Vec::new();
        }
        let live: Vec<&&BookOrder> = exits.iter().filter(|order| order.live).collect();
        let pending = live.iter().try_fold(0_i64, |sum, order| {
            (order.buys == buys)
                .then(|| sum.checked_add(order.quantity.saturating_sub(order.filled)))
                .flatten()
        });
        let Some(need) = pending
            .and_then(|pending| position.net.checked_abs()?.checked_sub(pending))
            .filter(|need| *need >= 0)
        else {
            return live
                .iter()
                .filter_map(|order| cancel(EXIT, &order.id, protected))
                .collect();
        };
        let refused: Vec<u32> = asked
            .iter()
            .filter(|(tag, asked)| self.refused(tag, asked))
            .map(|(_, asked)| asked.looks)
            .collect();
        if need == 0
            || refused.len() >= MAX_REFUSED
            || refused.iter().any(|looks| *looks < REFUSED_LOOKS)
        {
            return Vec::new();
        }
        let next = exits
            .iter()
            .map(|order| order.tag.as_str())
            .chain(asked.iter().map(|(tag, _)| tag.as_str()))
            .filter_map(|tag| sequence(tag, &stem))
            .max()
            .map_or(1, |last| last.saturating_add(1));
        vec![write(
            EXIT,
            "place_reducing_order",
            &[
                ("symbol", position.symbol.clone()),
                ("exchange", position.exchange.clone()),
                ("product", contract.product.clone()),
                ("instrument_token", contract.token.clone()),
                ("action", if buys { "BUY" } else { "SELL" }.to_owned()),
                ("quantity", need.to_string()),
                ("emergency_tag", format!("{stem}{next}")),
            ],
        )]
    }

    /// The writes the policy still needs, ten at most, and what is pending.
    ///
    /// # Errors
    ///
    /// [`WriteError::ReadInvalid`] for a plan its own checks refuse.
    pub fn plan(
        &self,
        policy: EmergencyPolicy,
        protected: &Protections,
    ) -> Result<EmergencyPlan, WriteError> {
        let mut writes = Vec::new();
        let mut pending = BTreeSet::new();
        let open: Vec<&Position> = self.positions.iter().filter(|row| row.open()).collect();
        let exits_live = self
            .orders
            .iter()
            .any(|order| order.live && Self::ours(order, protected));
        if policy.verbs.contains(&EXIT)
            && (!open.is_empty() || exits_live || self.unsettled(protected))
        {
            pending.insert(EXIT);
        }
        if policy.verbs.contains(&CANCEL) {
            let resting: Vec<&String> = self
                .orders
                .iter()
                .filter(|order| order.live && !Self::ours(order, protected))
                .map(|order| &order.id)
                .chain(&self.gtt)
                .collect();
            if !resting.is_empty() {
                pending.insert(CANCEL);
            }
            writes.extend(
                resting
                    .into_iter()
                    .filter_map(|id| cancel(CANCEL, id, protected)),
            );
        }
        // Every exit here carries a tag, so one whose answer was lost is held
        // by its tag and `unidentified_exit_inflight` is never about an exit.
        if writes.is_empty() && pending.contains(EXIT) {
            self.exits(&open, protected, &mut writes);
        }
        writes.truncate(MAX_PLAN_WRITES);
        EmergencyPlan::new(writes, pending).map_err(|_| WriteError::ReadInvalid)
    }

    fn exits(&self, open: &[&Position], protected: &Protections, writes: &mut Vec<EmergencyWrite>) {
        for buys_back in [true, false] {
            for position in open.iter().filter(|row| (row.net < 0) == buys_back) {
                if !names_commodity(&position.exchange) {
                    writes.extend(self.close(position, protected));
                }
            }
        }
        // An exit of ours with no position left would open one.
        writes.extend(
            self.orders
                .iter()
                .filter(|order| {
                    order.live
                        && Self::ours(order, protected)
                        && !open.iter().any(|row| row.contract == order.contract)
                })
                .filter_map(|order| cancel(EXIT, &order.id, protected)),
        );
        let segments: BTreeSet<&str> = open
            .iter()
            .filter(|row| names_commodity(&row.exchange))
            .map(|row| segment_of(&row.contract.token))
            .filter(|segment| !segment.is_empty())
            .collect();
        for segment in segments {
            writes.extend(self.sweep(segment, protected));
        }
    }

    /// The next exit-all of one commodity segment, or `None` when it has to
    /// wait or is left.
    fn sweep(&self, segment: &str, protected: &Protections) -> Option<EmergencyWrite> {
        let stem = segment_stem(segment);
        let asked: Vec<(&String, &ExitAsked)> = protected
            .exits
            .iter()
            .filter(|(tag, _)| tag.starts_with(&stem))
            .collect();
        let moving = self
            .orders
            .iter()
            .any(|order| order.live && segment_of(&order.contract.token) == segment);
        let mut fruitless = 0;
        for (tag, asked) in &asked {
            let wait = if asked.refused {
                REFUSED_LOOKS
            } else {
                SWEEP_LOOKS
            };
            if !self.shown(tag, asked) || asked.looks < wait {
                return None;
            }
            let filled = self
                .orders
                .iter()
                .any(|order| order.filled > 0 && asked.order_ids.contains(&order.id));
            fruitless += usize::from(asked.this_press && !filled);
        }
        if moving || fruitless >= MAX_REFUSED {
            return None;
        }
        let next = asked
            .iter()
            .filter_map(|(tag, _)| sequence(tag, &stem))
            .max()
            .map_or(1, |last| last.saturating_add(1));
        Some(write(
            EXIT,
            EXIT,
            &[
                ("segment", segment.to_owned()),
                ("emergency_tag", format!("{stem}{next}")),
            ],
        ))
    }
}

/// The cancel of `id`, unless it was asked for already.
fn cancel(parent: &'static str, id: &str, protected: &Protections) -> Option<EmergencyWrite> {
    (!protected.order_ids.contains(id))
        .then(|| write(parent, "cancel_order", &[("order_id", id.to_owned())]))
}
