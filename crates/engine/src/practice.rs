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
//! - **Market orders** fill only from the engine's own latest tick for the
//!   contract, no older than [`MARKET_TICK_MAX_AGE_SECONDS`], less
//!   [`MARKET_SLIPPAGE`] against the trader. A price the request carries is
//!   never the fill. A contract nothing watches is asked for, and its first
//!   price waited for up to [`FIRST_PRICE_WAIT`]. An option outside its
//!   session is refused even with a tick.
//! - **Selling first** holds the broker's own margin for the units
//!   ([`crate::margins`]); while it cannot be read no short opens. A future
//!   bought holds it too, or the policy's margin while it cannot be read.
//! - **The MIS square-off** ([`PracticeDesk::square_off`]) prices every open
//!   MIS position on a due exchange from its latest tick, whether or not it
//!   has an exit resting, and leaves open (to try again) only a position
//!   whose tick is older than 120 seconds.
//! - **Order budget** (row 100): place, modify and cancel spend from
//!   Practice's own per-exchange budget, the same 10 a second as Live,
//!   refused with HTTP 429 `order_rule_blocked` (row 99).
//! - **The saved account.** With a [`PracticeStore`] bound, the book is the
//!   account in `sandbox/state.sqlite`, the one the Python engine keeps:
//!   every change is saved before its answer, an order is known by the id
//!   the file gives it, and what the Python engine changed is read first. A
//!   change that cannot be saved is not made: HTTP 503
//!   `practice_account_unavailable`. Without one (the tests) the book lives
//!   in memory and orders are known by their number.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product};
use flinttrade_core::instrument::commodity::in_tables;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::lots::Trader;
use flinttrade_core::orders::symbol::parse_option_symbol;
use flinttrade_core::practice::{
    EntryRefusal, IntradaySquareOff, ModifyRequest, PlaceRequest, Placed, PracticeBook,
    PracticeOrder, PracticeStatus, PriceSource, Refusal,
};
use flinttrade_core::safety::rate::OrderRateLimiter;
use flinttrade_store::practice::{Mark, OrderIds, PracticeRead, PracticeStore, PracticeStoreError};
use http::StatusCode;
use serde_json::{Value, json};

use crate::http::Response;
use crate::live::{OrderBody, overtrading_response};
use crate::orders::Ready;
use crate::parts::InParts;
use crate::{Body, Market, Marks, TickFeed, words};

/// The oldest tick, in seconds, a Practice market order fills at.
pub const MARKET_TICK_MAX_AGE_SECONDS: i64 = 30;

/// What a market fill gives away against the trader, as the backtests count
/// it: 0.1% of the price, and a tenth of that for currency.
pub const MARKET_SLIPPAGE: Decimal = Decimal::from_parts(1, 0, 0, false, 3);

/// How long a market order waits for the first price of a contract nothing
/// was watching.
pub const FIRST_PRICE_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// The refusal for an option market order outside its session.
pub const OPTION_PRICE_STALE: &str =
    "Option prices go stale outside market hours. Try again when the market opens.";

/// The broker key Practice's order budget is kept under.
pub const PRACTICE_BROKER: &str = "practice";

fn contract_key(exchange: &str, symbol: &str) -> String {
    format!(
        "{}:{}",
        exchange.trim().to_uppercase(),
        symbol.trim().to_uppercase()
    )
}

/// The latest tick of each contract.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ticks {
    latest: Marks,
    deltas: BTreeMap<String, f64>,
}

impl Ticks {
    /// No ticks yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            latest: BTreeMap::new(),
            deltas: BTreeMap::new(),
        }
    }

    /// Keeps `ltp` at `at` for `EXCHANGE:SYMBOL` unless a later tick is
    /// already held. A price that is not positive is not a tick.
    pub fn record(&mut self, exchange: &str, symbol: &str, ltp: Decimal, at: IstDateTime) {
        if ltp <= Decimal::ZERO {
            return;
        }
        let key = contract_key(exchange, symbol);
        match self.latest.get(&key) {
            Some(&(_, held)) if held.as_offset() > at.as_offset() => {}
            _ => {
                self.latest.insert(key, (ltp, at));
            }
        }
    }

    /// Keeps an option's delta.
    pub fn record_delta(&mut self, exchange: &str, symbol: &str, delta: f64) {
        if delta.is_finite() {
            self.deltas.insert(contract_key(exchange, symbol), delta);
        }
    }

    /// An option's last delta, if the feed has sent one.
    #[must_use]
    pub fn delta(&self, exchange: &str, symbol: &str) -> Option<f64> {
        self.deltas.get(&contract_key(exchange, symbol)).copied()
    }

    /// The contract's last price, however old.
    #[must_use]
    pub fn last(&self, exchange: &str, symbol: &str) -> Option<Decimal> {
        self.latest
            .get(&contract_key(exchange, symbol))
            .map(|&(price, _)| price)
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

/// The path the Practice account's reads are under.
pub const SANDBOX_PREFIX: &str = "/v1/sandbox/";

/// The read `path` names, when it is one of the Practice account's.
#[must_use]
pub fn read_of(path: &str) -> Option<PracticeRead> {
    PracticeRead::from_name(path.strip_prefix(SANDBOX_PREFIX)?)
}

/// `GET /v1/sandbox/<read>` from the account at `path`.
#[must_use]
pub fn read(path: Option<&std::path::Path>, what: PracticeRead, now: IstDateTime) -> Response {
    let answer = path
        .ok_or(PracticeStoreError::NotReady)
        .and_then(|path| flinttrade_store::practice::read(path, what, now));
    match answer {
        Ok(data) => Response::new(StatusCode::OK, json!({"status": "success", "data": data})),
        Err(_) if what == PracticeRead::Status => Response::error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Practice status unavailable; no balance was inferred.",
        ),
        Err(_) => unavailable(),
    }
}

/// HTTP 503 when the saved account could not be read or written.
#[must_use]
pub fn unavailable() -> Response {
    Response::coded(
        StatusCode::SERVICE_UNAVAILABLE,
        "practice_account_unavailable",
        "The Practice account is not available, so nothing was changed. Try again in a moment.",
    )
}

/// Works one change on the book: on the saved account when there is one.
pub(crate) fn work<T>(
    store: &mut Option<PracticeStore>,
    book: &mut PracticeBook,
    now: IstDateTime,
    mark: Option<Mark<'_>>,
    change: impl FnOnce(&mut PracticeBook, Option<&OrderIds>) -> T,
) -> Result<T, PracticeStoreError> {
    match store {
        Some(store) => store.change(book, now, mark, |book, ids| change(book, Some(ids))),
        None => Ok(change(book, None)),
    }
}

/// What placing on the book came to.
enum Outcome {
    Placed(Placed),
    Refused(EntryRefusal),
    /// It was an exit when it was admitted and is not one now.
    NoLongerExit,
}

/// The Practice book, its order budget and its ticks.
#[derive(Debug)]
pub struct PracticeDesk {
    /// The book.
    pub book: PracticeBook,
    /// The saved account the book is kept in.
    pub store: Option<PracticeStore>,
    /// Practice's own per-exchange order budget.
    pub rate: OrderRateLimiter,
    /// The latest tick of each contract.
    pub ticks: Ticks,
    /// When the crypto exchange's prices were last applied: funding is paid
    /// when one of its times came since.
    pub crypto_seen: Option<IstDateTime>,
    /// The orders being sent in parts.
    pub in_parts: InParts,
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

fn entry_refusal(refusal: EntryRefusal, symbol: &str) -> Response {
    match refusal {
        EntryRefusal::Overtrading(refusal) => overtrading_response(refusal, symbol),
        EntryRefusal::Book(refusal) => book_refusal(&refusal, symbol),
    }
}

fn position_changed() -> Response {
    Response::coded(
        StatusCode::CONFLICT,
        "practice_position_changed",
        "Not placed. The position changed while the order was being placed. Check it and try again.",
    )
}

fn book_refusal(refusal: &Refusal, symbol: &str) -> Response {
    let message = match refusal {
        Refusal::NoLivePrice => words::practice_refusal("practice_price_unavailable", symbol),
        Refusal::NotPending => "Order is not open.".to_owned(),
        Refusal::InsufficientCapital { .. } | Refusal::ModifiedOrderExceedsCapital => {
            "Not placed. Not enough Practice capital for this order.".to_owned()
        }
        Refusal::ModifiedQuantityExceedsPosition => {
            "Not changed. This would sell more than you hold. Place a new order to sell first."
                .to_owned()
        }
        Refusal::InsufficientPosition { .. } => {
            "Not placed. This sells more than you hold. Shares can be sold first only as an intraday order.".to_owned()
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

/// The order a request names: by the account's id for it, or by its number
/// in a book kept in memory. `None` when it names none.
fn order_id(body: &Body) -> Option<String> {
    ["order_id", "orderid"]
        .iter()
        .find_map(|key| match body.get(*key) {
            Some(Value::String(text)) => Some(text.trim().to_owned()),
            Some(Value::Number(number)) => Some(number.to_string()),
            _ => None,
        })
        .filter(|id| !id.is_empty())
}

/// The book's number for `id`; 0, which is no order's, when it has none.
fn number(id: &str, ids: Option<&OrderIds>) -> u64 {
    match ids {
        Some(ids) => ids.number(id),
        None => id.parse().ok(),
    }
    .unwrap_or_default()
}

impl PracticeDesk {
    /// The order in the book a request names.
    #[must_use]
    pub fn named(&self, body: &Body) -> Option<&PracticeOrder> {
        let ids = self.store.as_ref().and_then(PracticeStore::ids);
        self.book.order(number(&order_id(body)?, ids))
    }

    /// The order known outside the book as `id`.
    #[must_use]
    pub fn order_by_id(&self, id: &str) -> Option<&PracticeOrder> {
        let ids = self.store.as_ref().and_then(PracticeStore::ids);
        self.book.order(number(id, ids))
    }

    /// Whether the saved account has been read, so that an order it does not
    /// know is not there.
    #[must_use]
    pub fn knows_orders(&self) -> bool {
        self.store
            .as_ref()
            .is_none_or(|store| store.ids().is_some())
    }

    /// Whether a market order in this contract has a price to fill at.
    #[must_use]
    pub fn has_market_price(&self, order: &OrderBody, now: IstDateTime) -> bool {
        self.ticks
            .fresh(
                &order.exchange,
                &order.symbol,
                now,
                MARKET_TICK_MAX_AGE_SECONDS,
            )
            .is_some()
    }

    /// Reads what the Python engine changed in the saved account.
    ///
    /// # Errors
    ///
    /// HTTP 503 when the account cannot be read.
    pub fn sync(&mut self, now: IstDateTime) -> Result<(), Response> {
        self.synced(now).map_err(|_| unavailable())
    }

    pub(crate) fn synced(&mut self, now: IstDateTime) -> Result<(), PracticeStoreError> {
        match &mut self.store {
            Some(store) => store.sync(&mut self.book, now),
            None => Ok(()),
        }
    }

    /// Starts the account again with its starting capital and nothing in it.
    /// The overtrading guard goes on.
    pub(crate) fn start_again(&mut self, now: IstDateTime) -> Result<(), PracticeStoreError> {
        if let Some(store) = &mut self.store {
            store.start_again(&mut self.book, now)?;
        } else {
            let fresh = PracticeBook::new(self.book.config.clone())
                .map_err(|_| PracticeStoreError::NotReady)?;
            let old = std::mem::replace(&mut self.book, fresh);
            self.book.overtrading = old.overtrading;
            self.book.slippage = old.slippage;
            self.book.coins_worth = old.coins_worth;
        }
        // Nothing is left to be one more part of.
        self.in_parts = InParts::default();
        Ok(())
    }

    /// The id the order is known by outside the book.
    #[must_use]
    pub fn public_id(&self, number: u64) -> String {
        self.store
            .as_ref()
            .and_then(PracticeStore::ids)
            .and_then(|ids| ids.id(number))
            .map_or_else(|| number.to_string(), str::to_owned)
    }

    /// Keeps the tick and fills the resting orders it meets. A tick the
    /// account could not be changed for is kept, and the next one tries
    /// again.
    pub fn on_tick(
        &mut self,
        exchange: &str,
        symbol: &str,
        ltp: Decimal,
        at: IstDateTime,
    ) -> Vec<u64> {
        self.ticks.record(exchange, symbol, ltp, at);
        if self.store.is_none() {
            return self.book.process_tick(exchange, symbol, ltp, at);
        }
        let exchange = exchange.trim().to_uppercase();
        let symbol = symbol.trim().to_uppercase();
        if ltp <= Decimal::ZERO || self.synced(at).is_err() {
            return Vec::new();
        }
        let concerned = self
            .book
            .positions
            .iter()
            .any(|p| p.net_qty != 0 && p.symbol == symbol && p.exchange == exchange)
            || self.book.orders.iter().any(|o| {
                o.status == PracticeStatus::Pending && o.symbol == symbol && o.exchange == exchange
            });
        if !concerned {
            return Vec::new();
        }
        let mark = Mark {
            exchange: &exchange,
            symbol: &symbol,
            ltp,
            at,
        };
        work(
            &mut self.store,
            &mut self.book,
            at,
            Some(mark),
            |book, _| book.process_tick(&exchange, &symbol, ltp, at),
        )
        .unwrap_or_default()
    }

    /// Whether the account holds this contract.
    #[must_use]
    pub fn holds(&self, exchange: &str, symbol: &str) -> bool {
        let (exchange, symbol) = (exchange.trim(), symbol.trim());
        self.book.positions.iter().any(|held| {
            held.net_qty != 0
                && held.symbol.eq_ignore_ascii_case(symbol)
                && held.exchange.eq_ignore_ascii_case(exchange)
        })
    }

    /// Every contract's latest tick, or its last mark in the saved account
    /// when that is later.
    fn latest_marks(&self) -> Marks {
        let mut marks = self.ticks.marks().clone();
        if let Some(saved) = self.store.as_ref().and_then(PracticeStore::marks) {
            for (contract, mark) in saved {
                let held = marks.entry(contract.clone()).or_insert(*mark);
                if held.1 < mark.1 {
                    *held = *mark;
                }
            }
        }
        marks
    }

    /// The contract's latest tick, or its last mark in the saved account when
    /// that is later.
    #[must_use]
    pub fn latest_mark(&self, exchange: &str, symbol: &str) -> Option<(Decimal, IstDateTime)> {
        let key = contract_key(exchange, symbol);
        let tick = self.ticks.marks().get(&key);
        let saved = self
            .store
            .as_ref()
            .and_then(PracticeStore::marks)
            .and_then(|marks| marks.get(&key));
        tick.into_iter()
            .chain(saved)
            .max_by_key(|(_, at)| at.as_offset())
            .copied()
    }

    /// Closes the positions of a group, its hedge last
    /// ([`PracticeBook::close_group`]).
    pub fn close_group(
        &mut self,
        group: &[(String, String, Product)],
        market: &dyn Market,
        now: IstDateTime,
    ) -> IntradaySquareOff {
        let marks = self.latest_marks();
        work(&mut self.store, &mut self.book, now, None, |book, _| {
            let open = |exchange: &str, symbol: &str| market.session_open(exchange, symbol, now);
            book.close_group(group, &marks, open, now)
        })
        .unwrap_or_default()
    }

    /// Closes `units` of one position, or all of it, under `label`
    /// ([`PracticeBook::close_part`]).
    pub fn close_part(
        &mut self,
        label: &str,
        contract: (&str, &str, Product),
        units: Option<u64>,
        market: &dyn Market,
        now: IstDateTime,
    ) -> IntradaySquareOff {
        let marks = self.latest_marks();
        work(&mut self.store, &mut self.book, now, None, |book, _| {
            let open = |exchange: &str, symbol: &str| market.session_open(exchange, symbol, now);
            book.close_part(label, contract, units, &marks, open, now)
        })
        .unwrap_or_default()
    }

    /// Cancels every resting order and closes every position at its latest
    /// tick, where its market is open. A position without a price young
    /// enough stays open: call it again.
    pub fn close_all(&mut self, market: &dyn Market, now: IstDateTime) -> IntradaySquareOff {
        if self.synced(now).is_err() {
            return IntradaySquareOff::default();
        }
        let marks = self.latest_marks();
        work(&mut self.store, &mut self.book, now, None, |book, _| {
            let open = |exchange: &str, symbol: &str| market.session_open(exchange, symbol, now);
            book.close_all(&marks, open, now)
        })
        .unwrap_or_default()
    }

    /// The MIS square-off at `now`, on every open MIS position's latest
    /// tick, or its last mark in the saved account when that is later.
    pub fn square_off(&mut self, market: &dyn Market, now: IstDateTime) -> IntradaySquareOff {
        if self.synced(now).is_err() {
            return IntradaySquareOff::default();
        }
        let marks = self.latest_marks();
        let commodities = self.leave_commodities(&marks, market, now);
        let intraday = self
            .book
            .positions
            .iter()
            .any(|p| p.net_qty != 0 && p.product == Product::Mis)
            || self
                .book
                .orders
                .iter()
                .any(|o| o.status == PracticeStatus::Pending && o.product == Product::Mis);
        if !intraday {
            return commodities;
        }
        let mut done = work(&mut self.store, &mut self.book, now, None, |book, _| {
            book.square_off_intraday(&marks, |exchange, on| market.trading_day(exchange, on), now)
        })
        .unwrap_or_default();
        done.add(commodities);
        done
    }

    /// Closes MCX and currency positions whose contract is about to end.
    fn leave_commodities(
        &mut self,
        marks: &Marks,
        market: &dyn Market,
        now: IstDateTime,
    ) -> IntradaySquareOff {
        let held = self
            .book
            .positions
            .iter()
            .any(|p| p.net_qty != 0 && in_tables(&p.exchange))
            || self
                .book
                .orders
                .iter()
                .any(|o| o.status == PracticeStatus::Pending && in_tables(&o.exchange));
        if !held {
            return IntradaySquareOff::default();
        }
        work(&mut self.store, &mut self.book, now, None, |book, _| {
            book.leave_commodities(marks, |exchange, on| market.trading_day(exchange, on), now)
        })
        .unwrap_or_default()
    }

    /// The contracts of the saved account to ask the feed for:
    /// `(exchange, symbol, instrument)`, the instrument where it was saved.
    pub fn to_watch(&mut self, now: IstDateTime) -> Vec<(String, String, Option<String>)> {
        if self.synced(now).is_err() {
            return Vec::new();
        }
        self.store
            .as_mut()
            .map(|store| store.to_watch(&self.book))
            .unwrap_or_default()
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
    ///
    /// An order let past the decision model as an exit is not placed if the
    /// position it closed is gone.
    pub fn place(
        &mut self,
        ready: &Ready,
        trader: Trader,
        market: &dyn Market,
        feed: &dyn TickFeed,
        now: IstDateTime,
    ) -> Response {
        let order = &ready.order;
        let request = match self.request(ready, trader, market, now) {
            Ok(request) => request,
            Err(refused) => return refused,
        };
        // One left resting needs prices to fill from. Without them nothing is
        // placed, so no entry is counted either.
        let rests = order.order_type != OrderType::Market && request.fill_price.is_none();
        if rests && !feed.subscribe(&order.exchange, &order.symbol, order.instrument.as_deref()) {
            return Response::coded(
                StatusCode::SERVICE_UNAVAILABLE,
                "practice_prices_unavailable",
                &format!(
                    "Not placed. Practice has no live prices for {}, so the order could not fill. Check that your broker is signed in, then try again.",
                    order.symbol
                ),
            );
        }
        let part_of = self.in_parts.counted(order, trader, now);
        let mut entry = false;
        let outcome = work(&mut self.store, &mut self.book, now, None, |book, _| {
            let exit = book.is_exit(&request);
            if !exit && !ready.admitted {
                return Outcome::NoLongerExit;
            }
            let placed = if exit {
                book.place(&request, now).map_err(EntryRefusal::Book)
            } else if part_of == Some(true) {
                book.place_part(&request, now)
            } else {
                entry = true;
                book.place_entry(&request, now)
            };
            match placed {
                Ok(placed) => Outcome::Placed(placed),
                Err(refusal) => Outcome::Refused(refusal),
            }
        });
        match outcome {
            Ok(Outcome::Placed(placed)) => {
                if part_of.is_some() {
                    self.in_parts.took(order, entry);
                } else if trader == Trader::User {
                    let id = self.public_id(placed.order_id);
                    self.in_parts.started(id, order, entry, now);
                }
                self.placed(order, &placed)
            }
            Ok(Outcome::Refused(refusal)) => entry_refusal(refusal, &order.symbol),
            Ok(Outcome::NoLongerExit) => position_changed(),
            Err(_) => unavailable(),
        }
    }

    /// Places two admitted market orders, or neither. They count as one entry
    /// for the overtrading guard.
    ///
    /// # Errors
    ///
    /// The leg that was refused, 0 or 1, and its refusal; the book is as it
    /// was.
    pub fn place_pair(
        &mut self,
        legs: &[Ready; 2],
        trader: Trader,
        market: &dyn Market,
        now: IstDateTime,
    ) -> Result<[Response; 2], (usize, Response)> {
        let request = |leg: usize| {
            self.request(&legs[leg], trader, market, now)
                .map_err(|refused| (leg, refused))
        };
        let requests = [request(0)?, request(1)?];
        let outcome = work(&mut self.store, &mut self.book, now, None, |book, _| {
            let gone = |(leg, ready): (usize, &Ready)| {
                (!ready.admitted && !book.is_exit(&requests[leg])).then_some(leg)
            };
            if let Some(leg) = legs.iter().enumerate().find_map(gone) {
                return Err((leg, None));
            }
            book.place_pair([&requests[0], &requests[1]], now)
                .map_err(|(leg, refusal)| (leg, Some(refusal)))
        });
        match outcome {
            Ok(Ok([first, second])) => Ok([
                self.placed(&legs[0].order, &first),
                self.placed(&legs[1].order, &second),
            ]),
            Ok(Err((leg, Some(refusal)))) => {
                Err((leg, entry_refusal(refusal, &legs[leg].order.symbol)))
            }
            Ok(Err((leg, None))) => Err((leg, position_changed())),
            Err(_) => Err((0, unavailable())),
        }
    }

    /// The book as `ready` would leave it, filled now; this one is unchanged.
    ///
    /// # Errors
    ///
    /// Why it would be refused.
    pub(crate) fn after(
        &self,
        ready: &Ready,
        trader: Trader,
        market: &dyn Market,
        now: IstDateTime,
    ) -> Result<PracticeBook, Response> {
        let request = self.request(ready, trader, market, now)?;
        let mut book = self.book.clone();
        match book.place(&request, now) {
            Ok(_) => Ok(book),
            Err(refusal) => Err(entry_refusal(
                EntryRefusal::Book(refusal),
                &ready.order.symbol,
            )),
        }
    }

    /// What the book is asked for `ready`, at the live price where that is
    /// what it fills at.
    fn request(
        &self,
        ready: &Ready,
        trader: Trader,
        market: &dyn Market,
        now: IstDateTime,
    ) -> Result<PlaceRequest, Response> {
        let order = &ready.order;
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
            unit_margin: ready.unit_margin,
            trader,
        };
        if order.order_type == OrderType::Market {
            if parse_option_symbol(&order.symbol).is_some()
                && !market.session_open(&order.exchange, &order.symbol, now)
            {
                return Err(Response::error(StatusCode::BAD_REQUEST, OPTION_PRICE_STALE));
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
                None if ready.exit => {
                    return Err(Response::coded(
                        StatusCode::BAD_REQUEST,
                        "practice_exit_no_live_price",
                        &words::practice_refusal("practice_exit_no_live_price", &order.symbol),
                    ));
                }
                None => {
                    return Err(Response::error(
                        StatusCode::BAD_REQUEST,
                        &words::practice_refusal("practice_price_unavailable", &order.symbol),
                    ));
                }
            }
        }
        // A limit the live price has already met is filled as the market would
        // fill it. The rest wait for a price that meets them.
        if order.order_type == OrderType::Limit
            && market.session_open(&order.exchange, &order.symbol, now)
            && let Some(ltp) = self.ticks.fresh(
                &order.exchange,
                &order.symbol,
                now,
                MARKET_TICK_MAX_AGE_SECONDS,
            )
        {
            request.fill_price = self.book.crossing_fill(
                &order.exchange,
                &order.symbol,
                order.side,
                order.price,
                ltp,
            );
            request.price_source = request.fill_price.map(|_| PriceSource::Ltp);
        }
        Ok(request)
    }

    /// The answer for an order the book took.
    fn placed(&mut self, order: &OrderBody, placed: &Placed) -> Response {
        if let (Some(store), Some(instrument)) = (&mut self.store, &order.instrument) {
            // Only for after a restart: the order itself is saved and watched.
            let _ = store.watch(&self.book, &order.exchange, &order.symbol, instrument);
        }
        let exit_results: Vec<Value> = placed
            .exit_results
            .iter()
            .map(|r| words::rule_json(r, ""))
            .collect();
        let mut body = json!({
            "status": "success",
            "order_id": self.public_id(placed.order_id),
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
        given.or_else(|| self.named(body).map(|order| order.exchange.clone()))
    }

    /// Cancels one resting order.
    pub fn cancel(&mut self, body: &Body, now: IstDateTime) -> Response {
        let Some(id) = order_id(body) else {
            return Response::error(StatusCode::BAD_REQUEST, "order_id is required");
        };
        let (symbol, done) = match work(&mut self.store, &mut self.book, now, None, |book, ids| {
            let number = number(&id, ids);
            let symbol = book.order(number).map(|order| order.symbol.clone());
            (symbol.unwrap_or_default(), book.cancel(number, now))
        }) {
            Ok(done) => done,
            Err(_) => return unavailable(),
        };
        match done {
            Ok(()) => Response::new(
                StatusCode::OK,
                json!({
                    "status": "success",
                    "order_id": id,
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
        let Ok(count) = work(&mut self.store, &mut self.book, now, None, |book, _| {
            book.cancel_all(now)
        }) else {
            return unavailable();
        };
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
        let (symbol, done) = match work(&mut self.store, &mut self.book, now, None, |book, ids| {
            let number = number(&id, ids);
            let symbol = book.order(number).map(|order| order.symbol.clone());
            (
                symbol.unwrap_or_default(),
                book.modify(number, &request, now),
            )
        }) {
            Ok(done) => done,
            Err(_) => return unavailable(),
        };
        match done {
            Ok(()) => Response::new(
                StatusCode::OK,
                json!({"status": "success", "order_id": id, "order_status": "PENDING"}),
            ),
            Err(refusal) => book_refusal(&refusal, &symbol),
        }
    }
}
