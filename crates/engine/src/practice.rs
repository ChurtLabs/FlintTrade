//! The Practice book behind the order routes, its own order budget and the
//! live ticks it fills from.
//!
//! - **Ticks.** Every live tick is kept as its contract's latest price
//!   ([`Ticks`]) and applied to the book at once, so a resting LIMIT, SL or
//!   SL-M order fills as soon as a price meets it. A resting order asks the
//!   feed for its contract's prices; if the feed cannot, the order is
//!   cancelled and the route answers HTTP 503, so nothing rests that cannot
//!   fill. The engine's route refused every LIMIT and stop order with 503
//!   because its tick recorder was never set; here the book always has its
//!   ticks.
//! - **Market orders** fill only at the engine's own latest tick for the
//!   contract, no older than [`MARKET_TICK_MAX_AGE_SECONDS`]. A price the
//!   request carries is never the fill. An option outside its session is
//!   refused even with a tick.
//! - **The MIS square-off** ([`PracticeDesk::square_off`]) prices every open
//!   MIS position on a due exchange from its latest tick, whether or not it
//!   has an exit resting, and leaves open (to try again) only a position
//!   whose tick is older than 120 seconds.
//! - **Order budget** (row 100): place, modify and cancel spend from
//!   Practice's own per-exchange budget, the same 10 a second as Live,
//!   refused with HTTP 429 `order_rule_blocked` (row 99).

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::symbol::parse_option_symbol;
use flinttrade_core::practice::{
    EntryRefusal, IntradaySquareOff, ModifyRequest, PlaceRequest, PracticeBook, PracticeStatus,
    PriceSource, Refusal, SQUARE_OFF_MARK_MAX_AGE_SECONDS,
};
use flinttrade_core::safety::rate::OrderRateLimiter;
use http::StatusCode;
use serde_json::{Value, json};

use crate::http::Response;
use crate::live::{OrderBody, overtrading_response};
use crate::{Body, Market, Marks, TickFeed, words};

/// The oldest tick, in seconds, a Practice market order fills at.
pub const MARKET_TICK_MAX_AGE_SECONDS: i64 = SQUARE_OFF_MARK_MAX_AGE_SECONDS;

/// The refusal for an option market order outside its session.
pub const OPTION_PRICE_STALE: &str =
    "Option prices go stale outside market hours. Try again when the market opens.";

/// The broker key Practice's order budget is kept under.
pub const PRACTICE_BROKER: &str = "practice";

/// The latest tick of each contract.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ticks {
    latest: Marks,
}

impl Ticks {
    /// No ticks yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            latest: BTreeMap::new(),
        }
    }

    /// Keeps `ltp` at `at` for `EXCHANGE:SYMBOL` unless a later tick is
    /// already held. A price that is not positive is not a tick.
    pub fn record(&mut self, exchange: &str, symbol: &str, ltp: Decimal, at: IstDateTime) {
        if ltp <= Decimal::ZERO {
            return;
        }
        let key = format!(
            "{}:{}",
            exchange.trim().to_uppercase(),
            symbol.trim().to_uppercase()
        );
        match self.latest.get(&key) {
            Some(&(_, held)) if held.as_offset() > at.as_offset() => {}
            _ => {
                self.latest.insert(key, (ltp, at));
            }
        }
    }

    /// The latest tick for the contract, if it is positive and no older than
    /// `max_age_seconds` at `now` (and not from the future).
    #[must_use]
    pub fn fresh(
        &self,
        exchange: &str,
        symbol: &str,
        now: IstDateTime,
        max_age_seconds: i64,
    ) -> Option<Decimal> {
        let &(price, at) = self.latest.get(&format!("{exchange}:{symbol}"))?;
        let age = now.as_offset() - at.as_offset();
        (!age.is_negative() && age <= time::Duration::seconds(max_age_seconds)).then_some(price)
    }

    /// Every contract's latest tick.
    #[must_use]
    pub const fn marks(&self) -> &Marks {
        &self.latest
    }
}

/// The Practice book, its order budget and its ticks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PracticeDesk {
    /// The book.
    pub book: PracticeBook,
    /// Practice's own per-exchange order budget.
    pub rate: OrderRateLimiter,
    /// The latest tick of each contract.
    pub ticks: Ticks,
}

/// HTTP 429 `order_rule_blocked` for the eleventh write in a second on one
/// exchange, worded for `action` (`place`, `modify` or `cancel`).
#[must_use]
pub fn rate_refusal(action: &str) -> Response {
    let result = words::order_rate_result(action);
    Response::new(
        StatusCode::TOO_MANY_REQUESTS,
        json!({
            "status": "error",
            "message": words::headline(std::slice::from_ref(&result)),
            "code": "order_rule_blocked",
            "dispatch_outcome": "refused_before_dispatch",
            "retry_safe": false,
            "rule_results": [result],
        }),
    )
}

fn book_refusal(refusal: &Refusal, symbol: &str) -> Response {
    let message = match refusal {
        Refusal::NoLivePrice => words::practice_refusal("practice_price_unavailable", symbol),
        Refusal::NotPending => "Order is not open.".to_owned(),
        Refusal::InsufficientCapital { .. } | Refusal::ModifiedOrderExceedsCapital => {
            "Not placed. Not enough Practice capital for this order.".to_owned()
        }
        Refusal::InsufficientPosition { .. } | Refusal::ModifiedQuantityExceedsPosition => {
            "Not placed. Practice does not open a short; sell only what you hold.".to_owned()
        }
        _ => "Practice order rejected".to_owned(),
    };
    let mut body = json!({
        "status": "error",
        "code": refusal.code(),
        "message": message,
        "order_outcome": "rejected",
    });
    if let Refusal::OrderRules(results) | Refusal::ExitRefused(results) = refusal {
        let rows: Vec<Value> = results.iter().map(|r| words::rule_json(r, "")).collect();
        if !rows.is_empty() {
            body["message"] = Value::String(words::headline(&rows));
        }
        body["rule_results"] = Value::Array(rows);
    }
    Response::new(StatusCode::BAD_REQUEST, body)
}

fn order_id(body: &Body) -> Option<u64> {
    ["order_id", "orderid"]
        .iter()
        .find_map(|key| match body.get(*key) {
            Some(Value::String(text)) => text.trim().parse().ok(),
            Some(Value::Number(number)) => number.as_u64(),
            _ => None,
        })
}

impl PracticeDesk {
    /// Keeps the tick and fills the resting orders it meets.
    pub fn on_tick(
        &mut self,
        exchange: &str,
        symbol: &str,
        ltp: Decimal,
        at: IstDateTime,
    ) -> Vec<u64> {
        self.ticks.record(exchange, symbol, ltp, at);
        self.book.process_tick(exchange, symbol, ltp, at)
    }

    /// The MIS square-off at `now`, on every open MIS position's latest
    /// tick.
    pub fn square_off(&mut self, market: &dyn Market, now: IstDateTime) -> IntradaySquareOff {
        let marks = self.ticks.marks().clone();
        self.book
            .square_off_intraday(&marks, |exchange, on| market.trading_day(exchange, on), now)
    }

    /// Spends one token of Practice's budget on `exchange`.
    ///
    /// # Errors
    ///
    /// The HTTP 429 refusal worded for `action`.
    pub fn spend_rate(
        &mut self,
        exchange: Option<&str>,
        action: &str,
        now: Decimal,
    ) -> Result<(), Response> {
        self.rate
            .admit(PRACTICE_BROKER, exchange, now)
            .map_err(|_| rate_refusal(action))
    }

    /// Places one admitted Practice order: the market price from a fresh
    /// tick, the overtrading guard for an entry, the book, then a feed
    /// subscription for an order left resting.
    #[allow(clippy::too_many_arguments)]
    pub fn place(
        &mut self,
        order: &OrderBody,
        exit: bool,
        market: &dyn Market,
        feed: &dyn TickFeed,
        now: IstDateTime,
    ) -> Response {
        let mut request = PlaceRequest {
            symbol: order.symbol.clone(),
            exchange: order.exchange.clone(),
            side: order.side,
            quantity: order.quantity,
            price: order.price,
            product: order.product,
            order_type: order.order_type,
            trigger_price: order.trigger_price,
            strategy: order.strategy.clone(),
            price_source: None,
            exit_only: order.exit_only,
            fill_price: None,
        };
        if order.order_type == flinttrade_core::codes::OrderType::Market {
            if parse_option_symbol(&order.symbol).is_some()
                && !market.session_open(&order.exchange, &order.symbol, now)
            {
                return Response::error(StatusCode::BAD_REQUEST, OPTION_PRICE_STALE);
            }
            match self.ticks.fresh(
                &order.exchange,
                &order.symbol,
                now,
                MARKET_TICK_MAX_AGE_SECONDS,
            ) {
                Some(price) => {
                    request.price = price;
                    request.price_source = Some(PriceSource::Ltp);
                }
                None if exit => {
                    return Response::coded(
                        StatusCode::BAD_REQUEST,
                        "practice_exit_no_live_price",
                        &words::practice_refusal("practice_exit_no_live_price", &order.symbol),
                    );
                }
                None => {
                    return Response::error(
                        StatusCode::BAD_REQUEST,
                        &words::practice_refusal("practice_price_unavailable", &order.symbol),
                    );
                }
            }
        }
        let placed = if exit {
            self.book.place(&request, now).map_err(EntryRefusal::Book)
        } else {
            self.book.place_entry(&request, now)
        };
        let placed = match placed {
            Ok(placed) => placed,
            Err(EntryRefusal::Overtrading(refusal)) => {
                return overtrading_response(refusal, &order.symbol);
            }
            Err(EntryRefusal::Book(refusal)) => return book_refusal(&refusal, &order.symbol),
        };
        if placed.status == PracticeStatus::Pending
            && !feed.subscribe(&order.exchange, &order.symbol, order.instrument.as_deref())
        {
            let _ = self.book.cancel(placed.order_id, now);
            return Response::error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Practice order was cancelled because its tick subscription failed",
            );
        }
        let exit_results: Vec<Value> = placed
            .exit_results
            .iter()
            .map(|r| words::rule_json(r, ""))
            .collect();
        let mut body = json!({
            "status": "success",
            "order_id": placed.order_id.to_string(),
            "order_status": placed.status.code(),
            "price": placed.price.to_string(),
        });
        if let Some(source) = placed.price_source {
            body["price_source"] = Value::String(source.code().to_owned());
        }
        if !exit_results.is_empty() {
            body["rule_results"] = Value::Array(exit_results);
        }
        Response::new(StatusCode::OK, body)
    }

    /// The exchange of the request, or of the order it changes.
    #[must_use]
    pub fn exchange_of(&self, body: &Body) -> Option<String> {
        let given = body
            .get("exchange")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        given.or_else(|| {
            order_id(body)
                .and_then(|id| self.book.order(id))
                .map(|order| order.exchange.clone())
        })
    }

    /// Cancels one resting order.
    pub fn cancel(&mut self, body: &Body, now: IstDateTime) -> Response {
        let Some(id) = order_id(body) else {
            return Response::error(StatusCode::BAD_REQUEST, "order_id is required");
        };
        let symbol = self
            .book
            .order(id)
            .map(|o| o.symbol.clone())
            .unwrap_or_default();
        match self.book.cancel(id, now) {
            Ok(()) => Response::new(
                StatusCode::OK,
                json!({
                    "status": "success",
                    "order_id": id.to_string(),
                    "order_status": "CANCELLED",
                    "message": "Order cancelled",
                    "cancel_confirmed": true,
                }),
            ),
            Err(refusal) => book_refusal(&refusal, &symbol),
        }
    }

    /// Cancels every resting order.
    pub fn cancel_all(&mut self, now: IstDateTime) -> Response {
        let count = self.book.cancel_all(now);
        Response::new(
            StatusCode::OK,
            json!({"status": "success", "cancelled": count, "cancel_confirmed": true}),
        )
    }

    /// Changes one resting order.
    pub fn modify(&mut self, body: &Body, now: IstDateTime) -> Response {
        let Some(id) = order_id(body) else {
            return Response::error(StatusCode::BAD_REQUEST, "order_id is required");
        };
        let named = ["order_type", "pricetype"]
            .iter()
            .any(|key| body.get(*key).is_some_and(|value| !value.is_null()));
        let order_type = if named {
            match crate::live::order_type_of(body) {
                Ok(order_type) => Some(order_type),
                Err(refused) => return refused,
            }
        } else {
            None
        };
        let quantity = match body.get("quantity") {
            None | Some(Value::Null) => None,
            value => match crate::live::quantity_of(value) {
                Ok(quantity) => Some(quantity),
                Err(refused) => return refused,
            },
        };
        let mut request = ModifyRequest {
            quantity,
            order_type,
            ..ModifyRequest::default()
        };
        for (key, slot) in [
            ("price", &mut request.price),
            ("trigger_price", &mut request.trigger_price),
        ] {
            if let Some(value) = body.get(key).filter(|value| !value.is_null()) {
                match crate::live::price_of(Some(value), key) {
                    Ok(price) => *slot = Some(price),
                    Err(refused) => return refused,
                }
            }
        }
        let symbol = self
            .book
            .order(id)
            .map(|o| o.symbol.clone())
            .unwrap_or_default();
        match self.book.modify(id, &request, now) {
            Ok(()) => Response::new(
                StatusCode::OK,
                json!({"status": "success", "order_id": id.to_string(), "order_status": "PENDING"}),
            ),
            Err(refusal) => book_refusal(&refusal, &symbol),
        }
    }
}
