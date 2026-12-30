//! A user's Practice order sent in parts, one place request at a time.
//!
//! The first part says how large the whole order is (`parts_total`), and each
//! later one names the first (`part_of`). They are one decision, so the
//! overtrading guard counts them as one entry; every other check runs on each
//! part. A part that does not belong to the order it names, or goes past its
//! size, is a new entry like any other. The orders are kept in memory only: a
//! part sent after a restart is a new entry too.

use std::collections::HashMap;

use flinttrade_core::codes::{Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::lots::Trader;
use http::StatusCode;
use serde_json::Value;

use crate::Body;
use crate::http::Response;
use crate::live::{OrderBody, quantity_of};

/// What an order says about the one it is a part of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// The first part of an order for so many units.
    First(i64),
    /// A later part of the order whose first part has this id.
    Of(String),
}

impl Part {
    /// Reads `part_of` or `parts_total`; `None` with neither.
    ///
    /// # Errors
    ///
    /// A 400 when `parts_total` is not a whole number past the part's own
    /// quantity.
    pub(crate) fn read(body: &Body) -> Result<Option<Self>, Response> {
        let named = body.get("part_of").and_then(Value::as_str).map(str::trim);
        if let Some(id) = named.filter(|id| !id.is_empty()) {
            return Ok(Some(Self::Of(id.to_owned())));
        }
        let total = match body.get("parts_total") {
            None | Some(Value::Null) => return Ok(None),
            total => quantity_of(total).ok(),
        };
        let first = quantity_of(body.get("quantity"))?;
        total
            .filter(|total| *total > first)
            .map(|total| Some(Self::First(total)))
            .ok_or_else(|| {
                Response::error(
                    StatusCode::BAD_REQUEST,
                    "parts_total must be a whole number larger than quantity",
                )
            })
    }
}

/// An order under way.
#[derive(Debug)]
struct Started {
    symbol: String,
    exchange: String,
    side: Side,
    product: Product,
    /// Units still to come.
    left: i64,
    /// The overtrading guard has counted it. An order whose first parts only
    /// closed a position is counted when one first opens something.
    counted: bool,
    at: IstDateTime,
}

/// The orders being sent in parts, by their first part's id.
#[derive(Debug, Default)]
pub struct InParts(HashMap<String, Started>);

impl InParts {
    /// The order the user started today that `order` is one more part of, and
    /// whether that has been counted as an entry; `None` when there is none.
    pub(crate) fn counted(
        &self,
        order: &OrderBody,
        trader: Trader,
        now: IstDateTime,
    ) -> Option<bool> {
        let Some(Part::Of(id)) = &order.part else {
            return None;
        };
        let started = self.0.get(id).filter(|_| trader == Trader::User)?;
        let same = started.at.date() == now.date()
            && started.symbol == order.symbol
            && started.exchange == order.exchange
            && started.side == order.side
            && started.product == order.product
            && order.quantity <= started.left;
        same.then_some(started.counted)
    }

    /// `order`, a part of an order [`Self::counted`] found, was placed, as an
    /// `entry` or not.
    pub(crate) fn took(&mut self, order: &OrderBody, entry: bool) {
        if let Some(Part::Of(id)) = &order.part
            && let Some(started) = self.0.get_mut(id)
        {
            started.counted |= entry;
            started.left -= order.quantity;
            if started.left <= 0 {
                self.0.remove(id);
            }
        }
    }

    /// `order` was placed as `id`, as an `entry` or not. It is kept when it is
    /// the first part of a larger one.
    pub(crate) fn started(&mut self, id: String, order: &OrderBody, entry: bool, now: IstDateTime) {
        self.0.retain(|_, started| started.at.date() == now.date());
        if let Some(Part::First(total)) = order.part {
            let started = Started {
                symbol: order.symbol.clone(),
                exchange: order.exchange.clone(),
                side: order.side,
                product: order.product,
                left: total - order.quantity,
                counted: entry,
                at: now,
            };
            self.0.insert(id, started);
        }
    }
}
