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
//!   bought are sold, so a hedge is not lost while the short stands.
//! - **Upstox splits.** An exit asks for the whole open quantity with
//!   `slice` on, so Upstox cuts it at the exchange's freeze quantity. Every
//!   piece carries the exit's tag, and what the pieces have not filled is
//!   asked for again under a new tag.
//! - **Nothing is closed twice.** A contract waits while an exit tag already
//!   used for it has not shown in the order book, and while the positions
//!   have not caught up with the order book's fills for that instrument.
//! - **Three refusals and stop.** An exit refused by the broker or the
//!   exchange three times is left, and the account never reads quiet.
//! - **Commodities.** Whether Upstox counts a commodity position in lots or
//!   in units is not proven, so its own exit-all closes that segment, with
//!   no quantity from us.
//! - A delivery holding sold today shows as a sold position. It is not one,
//!   and is never bought back.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::brokers::OrderStatus;
use flinttrade_core::brokers::upstox::from_upstox_order_status;
use flinttrade_core::brokers::upstox_reads::{from_upstox_order, from_upstox_position};
use flinttrade_core::codes::Exchange;
use flinttrade_core::safety::emergency::{
    EmergencyPlan, EmergencyPolicy, EmergencyWrite, MAX_PLAN_WRITES,
};
use flinttrade_core::safety::gate::{Payload, Value as GateValue};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde_json::Value;

use super::mapping::{is_gtt_order_id, item_text, rows};
use crate::emergency::{Protections, hash_of};
use crate::error::WriteError;
use crate::gated::is_canonical_order_id;
use crate::number::parse_decimal;
use crate::router::names_commodity;

/// What every emergency exit's tag starts with.
const TAG_PREFIX: &str = "FTE-";
/// Exits of one contract the broker or exchange may refuse before it is left.
const MAX_REFUSED: usize = 3;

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
    product == "CNC"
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

/// Reads the order book, GTT book and positions answers.
///
/// # Errors
///
/// [`WriteError::ReadInvalid`] when any row cannot be read: an account that
/// cannot be read whole is not planned for.
pub fn snapshot(orders: &Value, gtt: &Value, positions: &Value) -> Result<Snapshot, WriteError> {
    let orders = rows(orders)?
        .iter()
        .map(order)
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
    Ok(Snapshot {
        orders,
        gtt,
        positions: positions_of(positions)?,
    })
}

/// The positions, the rows of one instrument and product added up (an
/// intraday and a cover position are both MIS).
fn positions_of(answer: &Value) -> Result<Vec<Position>, WriteError> {
    let mut held: Vec<Position> = Vec::new();
    for row in rows(answer)? {
        let row = position(row)?;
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

/// The tag of the exit-all of one commodity segment.
fn segment_tag(segment: &str) -> String {
    format!("{TAG_PREFIX}{segment}")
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
            || order
                .contract
                .token
                .split_once('|')
                .is_some_and(|(segment, _)| protected.exit_tags.contains(&segment_tag(segment)))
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
        let asked: Vec<&String> = protected
            .exit_tags
            .iter()
            .filter(|tag| tag.starts_with(&stem))
            .collect();
        let unseen = asked
            .iter()
            .any(|tag| !exits.iter().any(|order| order.tag == **tag));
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
        let refused: BTreeSet<&str> = exits
            .iter()
            .filter(|order| order.refused)
            .map(|order| order.tag.as_str())
            .collect();
        if need == 0 || refused.len() >= MAX_REFUSED {
            return Vec::new();
        }
        let next = exits
            .iter()
            .map(|order| order.tag.as_str())
            .chain(asked.iter().map(|tag| tag.as_str()))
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
        if policy.verbs.contains(&EXIT) && (!open.is_empty() || exits_live) {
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
            .filter_map(|row| row.contract.token.split_once('|'))
            .map(|(segment, _)| segment)
            .collect();
        for segment in segments {
            let tag = segment_tag(segment);
            if !protected.exit_tags.contains(&tag) {
                writes.push(write(
                    EXIT,
                    EXIT,
                    &[("segment", segment.to_owned()), ("emergency_tag", tag)],
                ));
            }
        }
    }
}

/// The cancel of `id`, unless it was asked for already.
fn cancel(parent: &'static str, id: &str, protected: &Protections) -> Option<EmergencyWrite> {
    (!protected.order_ids.contains(id))
        .then(|| write(parent, "cancel_order", &[("order_id", id.to_owned())]))
}
