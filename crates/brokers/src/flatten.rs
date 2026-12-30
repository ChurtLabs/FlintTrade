//! What the kill switch and the daily loss limit still have to do on an
//! account, worked out from one read of its orders, resting triggers and
//! positions. Each broker reads its own answers into a [`Snapshot`] and says
//! in a [`Style`] how it differs.
//!
//! - **Cancels first.** Every resting order and GTT order that is not one of
//!   our own exits is cancelled, ten a plan. A contract is not closed while
//!   an order still rests on it.
//! - **Shorts first.** Positions sold are bought back before positions
//!   bought are sold. That is the order they are sent in only: a long is
//!   not held back while a short waits, or is refused.
//! - **The broker splits.** An exit asks for the whole open quantity, or the
//!   most one request may close ([`Position::most`]), and the broker cuts it
//!   at the exchange's freeze quantity. Every
//!   piece carries the exit's tag, and what the pieces have not filled is
//!   asked for again under a new tag.
//! - **Nothing is closed twice.** A contract waits until every piece of the
//!   exits sent for it shows in the order book, and the positions have caught
//!   up with the order book's fills for that instrument. The account does not
//!   read quiet before that either.
//! - **Three refusals and stop.** An exit refused whole by the broker or the
//!   exchange is sent again a second later. After three in one press it is
//!   left, and the account never reads quiet.
//! - **Commodities and currency.** Whether a broker counts such a position in
//!   lots or in units is not proven. Upstox's own exit-all closes that segment, with
//!   no quantity from us; a broker with no exit-all has the position left, and
//!   the account never reads quiet. It is asked again after a refusal or when it closed
//!   only a part. Upstox refuses it for more than ten positions and outside
//!   market hours: they are then left, and the account never reads quiet.
//! - A delivery or margin-trading holding sold today shows as a sold
//!   position. It is not one, and is never bought back.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::codes::{Exchange, Side};
use flinttrade_core::safety::emergency::{
    EmergencyPlan, EmergencyPolicy, EmergencyWrite, MAX_PLAN_WRITES,
};
use flinttrade_core::safety::gate::{Payload, Value as GateValue};

use crate::emergency::{ExitAsked, Protections, hash_of};
use crate::error::WriteError;
use crate::router::names_uncounted;

/// Exits of one contract the broker or exchange may refuse before it is left.
const MAX_REFUSED: usize = 3;
/// Looks at the account (four a second) before a refused exit goes again.
const REFUSED_LOOKS: u32 = 4;
/// Looks before such a segment is swept again after a sweep that was
/// taken: its orders cannot be compared with its positions.
const SWEEP_LOOKS: u32 = 8;
/// Looks for which an exit whose orders are not in the book keeps an account
/// with nothing open from reading quiet.
const UNSEEN_LOOKS: u32 = 40;

const CANCEL: &str = "cancel_all_orders";
const EXIT: &str = "exit_all_positions";

/// Hex digits of a contract's hash in an exit's tag.
const TAG_HASH: usize = 12;

/// How a broker differs.
#[derive(Debug)]
pub(crate) struct Style {
    /// What every exit's tag starts with.
    pub tag_start: &'static str,
    /// What stands between the contract and the number in an exit's tag. Not
    /// a hex digit.
    pub tag_joint: &'static str,
    /// Whether an instrument is a commodity or a currency contract, whose
    /// orders and positions may
    /// not count in the same unit.
    pub uncounted: fn(&str) -> bool,
    /// The segment of an instrument that the broker's own exit-all closes;
    /// `None` when it has none.
    pub swept: fn(&str) -> Option<&str>,
    /// Whether the broker refuses whatever of an exit would do more than
    /// close, and its positions are read as they are now, after its orders.
    /// It then need not say how much was traded in the day.
    pub only_closes: bool,
}

impl Style {
    /// Whether `tag` is one of an exit of ours.
    pub fn tags(&self, tag: &str) -> bool {
        tag.strip_prefix(self.tag_start)
            .and_then(|rest| rest.split_at_checked(TAG_HASH))
            .is_some_and(|(hash, rest)| {
                hash.bytes().all(|byte| byte.is_ascii_hexdigit())
                    && rest.starts_with(self.tag_joint)
            })
    }

    /// The start of every exit tag for `contract`.
    fn stem(&self, contract: &Contract) -> String {
        let hash = hash_of(vec![
            ("instrument_token", GateValue::Text(contract.token.clone())),
            ("product", GateValue::Text(contract.product.clone())),
        ]);
        format!(
            "{}{}{}",
            self.tag_start,
            hash.get(..TAG_HASH).unwrap_or(&hash),
            self.tag_joint
        )
    }

    /// The start of every tag of an exit-all of one such segment.
    fn segment_stem(&self, segment: &str) -> String {
        format!("{}{segment}{}", self.tag_start, self.tag_joint)
    }
}

/// One instrument in one product: what a position is held in.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Contract {
    pub token: String,
    pub product: String,
}

#[derive(Debug, Clone)]
pub(crate) struct BookOrder {
    pub id: String,
    pub contract: Contract,
    pub buys: bool,
    pub quantity: i64,
    pub filled: i64,
    pub live: bool,
    pub refused: bool,
    /// The exit's tag, or whatever the order carries.
    pub tag: String,
    /// The broker's variety, where a cancel has to name it.
    pub variety: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct Position {
    pub contract: Contract,
    pub symbol: String,
    pub exchange: String,
    pub net: i64,
    /// Units bought and sold today; `None` when the broker did not give them.
    pub day: Option<(i64, i64)>,
    /// The most units one exit may ask for, when there is such a limit.
    pub most: Option<i64>,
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
    pub fn open(&self) -> bool {
        self.net > 0 || (self.net < 0 && !is_delivery(&self.contract.product, &self.exchange))
    }
}

/// One read of the account.
#[derive(Debug, Clone)]
pub(crate) struct Snapshot {
    pub style: &'static Style,
    pub orders: Vec<BookOrder>,
    /// The resting triggers (GTT orders), each by its id and the variety its
    /// cancel has to name.
    pub gtt: Vec<(String, Option<&'static str>)>,
    pub positions: Vec<Position>,
    /// Whether everything was read. Where a broker's margin-funded shares, or
    /// its resting triggers, could not be, the rest is closed and the account
    /// never reads quiet.
    pub read_whole: bool,
}

/// The units that orders still waiting on `side` of one instrument and
/// product may yet fill.
pub(crate) fn waiting(orders: &[BookOrder], token: &str, product: &str, side: Side) -> i64 {
    orders
        .iter()
        .filter(|order| {
            order.live
                && order.contract.token == token
                && order.contract.product.eq_ignore_ascii_case(product)
                && order.buys == (side == Side::Buy)
        })
        .fold(0, |sum, order| {
            sum.saturating_add(order.quantity.saturating_sub(order.filled).max(0))
        })
}

/// Whether `plan` cancels an exit of ours.
pub(crate) fn cancels_an_exit(plan: &EmergencyPlan) -> bool {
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
    /// The segment the broker's exit-all closes `contract` in.
    fn segment<'a>(&self, contract: &'a Contract) -> Option<&'a str> {
        (self.style.swept)(&contract.token)
    }

    fn uncounted(&self, position: &Position) -> bool {
        names_uncounted(&position.exchange) || (self.style.uncounted)(&position.contract.token)
    }

    /// An exit of ours: it carries our tag, an emergency write placed it, or
    /// Upstox placed it for an exit-all of its segment.
    fn ours(&self, order: &BookOrder, protected: &Protections) -> bool {
        self.style.tags(&order.tag)
            || protected.exit_order_ids.contains(&order.id)
            || self.segment(&order.contract).is_some_and(|segment| {
                // A sweep whose answer was lost names none of its orders.
                let stem = self.style.segment_stem(segment);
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
        !self.read_whole
            || self.orders.iter().any(|order| {
                let token = &order.contract.token;
                order.filled > 0 && !(self.style.uncounted)(token) && !self.caught_up(token)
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
        if self.style.only_closes {
            return true;
        }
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
        let stem = self.style.stem(contract);
        let exits: Vec<&BookOrder> = self
            .orders
            .iter()
            .filter(|order| order.contract == *contract && self.ours(order, protected))
            .collect();
        let asked: Vec<(&String, &ExitAsked)> = protected
            .exits
            .iter()
            .filter(|(tag, _)| tag.starts_with(&stem))
            .collect();
        let unseen = asked.iter().any(|(tag, asked)| !self.shown(tag, asked));
        let resting = self.orders.iter().any(|order| {
            order.live && order.contract.token == contract.token && !self.ours(order, protected)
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
                .filter_map(|order| cancel_order(EXIT, order, protected))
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
        let need = position.most.map_or(need, |most| need.min(most));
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
            .any(|order| order.live && self.ours(order, protected));
        if policy.verbs.contains(&EXIT)
            && (!open.is_empty() || exits_live || self.unsettled(protected))
        {
            pending.insert(EXIT);
        }
        if policy.verbs.contains(&CANCEL) {
            let resting: Vec<(&String, Option<&str>)> = self
                .orders
                .iter()
                .filter(|order| order.live && !self.ours(order, protected))
                .map(|order| (&order.id, order.variety.as_deref()))
                .chain(self.gtt.iter().map(|(id, variety)| (id, *variety)))
                .collect();
            if !resting.is_empty() {
                pending.insert(CANCEL);
            }
            writes.extend(
                resting
                    .into_iter()
                    .filter_map(|(id, variety)| cancel(CANCEL, id, variety, protected)),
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
                if !self.uncounted(position) {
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
                        && self.ours(order, protected)
                        && !open.iter().any(|row| row.contract == order.contract)
                })
                .filter_map(|order| cancel_order(EXIT, order, protected)),
        );
        let segments: BTreeSet<&str> = open
            .iter()
            .filter(|row| self.uncounted(row))
            .filter_map(|row| self.segment(&row.contract))
            .filter(|segment| !segment.is_empty())
            .collect();
        for segment in segments {
            writes.extend(self.sweep(segment, protected));
        }
    }

    /// The next exit-all of one such segment, or `None` when it has to
    /// wait or is left.
    fn sweep(&self, segment: &str, protected: &Protections) -> Option<EmergencyWrite> {
        let stem = self.style.segment_stem(segment);
        let asked: Vec<(&String, &ExitAsked)> = protected
            .exits
            .iter()
            .filter(|(tag, _)| tag.starts_with(&stem))
            .collect();
        let moving = self
            .orders
            .iter()
            .any(|order| order.live && self.segment(&order.contract) == Some(segment));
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
fn cancel(
    parent: &'static str,
    id: &str,
    variety: Option<&str>,
    protected: &Protections,
) -> Option<EmergencyWrite> {
    let mut fields = vec![("order_id", id.to_owned())];
    fields.extend(variety.map(|variety| ("variety", variety.to_owned())));
    (!protected.order_ids.contains(id)).then(|| write(parent, "cancel_order", &fields))
}

fn cancel_order(
    parent: &'static str,
    order: &BookOrder,
    protected: &Protections,
) -> Option<EmergencyWrite> {
    cancel(parent, &order.id, order.variety.as_deref(), protected)
}

/// Adds `row` to `held`, with an earlier row of the same instrument and
/// product when there is one.
pub(crate) fn add_position(held: &mut Vec<Position>, row: Position) -> Result<(), WriteError> {
    let Some(first) = held.iter_mut().find(|held| held.contract == row.contract) else {
        held.push(row);
        return Ok(());
    };
    first.net = first
        .net
        .checked_add(row.net)
        .ok_or(WriteError::ReadInvalid)?;
    first.day = first
        .day
        .zip(row.day)
        .map(|(a, b)| (a.0.saturating_add(b.0), a.1.saturating_add(b.1)));
    Ok(())
}

/// Adds `carried`, margin-funded shares held from an earlier day (`net`) of
/// which the broker calls `used` sold.
///
/// No broker's documentation says how these and today's trades in them move
/// when carried shares are sold, so what is open is what was carried and
/// bought, less the larger of what is used and what the positions show sold:
/// never more than there is.
pub(crate) fn add_carried(
    held: &mut Vec<Position>,
    carried: Position,
    used: i64,
) -> Result<(), WriteError> {
    if carried.net == 0 {
        return Ok(());
    }
    let Some(today) = held
        .iter_mut()
        .find(|held| held.contract == carried.contract)
    else {
        held.push(Position {
            net: carried.net.saturating_sub(used).max(0),
            day: Some((0, 0)),
            ..carried
        });
        return Ok(());
    };
    let (bought, sold) = today.day.ok_or(WriteError::ReadInvalid)?;
    // One the positions carry too is the same one.
    if today.net == bought.saturating_sub(sold) {
        today.net = carried
            .net
            .saturating_add(bought)
            .saturating_sub(used.max(sold))
            .max(0);
    }
    Ok(())
}

/// Whether no two orders share an id.
pub(crate) fn ids_are_distinct(orders: &[BookOrder]) -> bool {
    let mut seen = BTreeSet::new();
    orders
        .iter()
        .filter(|order| !order.id.is_empty())
        .all(|order| seen.insert(order.id.as_str()))
}
