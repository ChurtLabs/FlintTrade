//! Where one Practice position, or a part of it, closes by itself:
//! `/api/v1/position-exits`.
//!
//! - `GET` lists the exits set;
//! - `POST {"exchange", "symbol", "product", "quantity", "stop", "target",
//!   "time"}` sets one on an open position: a stop-loss price, a target
//!   price, a time of day, or several of them, for `quantity` units or all
//!   of it;
//! - `PUT /{id} {"stop", "target", "time"}` sets all three again;
//! - `DELETE /{id}` takes it off, also while it closes.
//!
//! `POST /api/v1/orders/bracket` in Practice places an entry with its stop
//! and target ([`bracket`]): prices, or how far from the entry's own fill they
//! are. They wait until the entry has filled and are dropped if it never does.
//!
//! A price is judged only while the contract's market is open and has given
//! one in the last two minutes; a time as soon as it has come. Once any is
//! reached the position closes by market whatever prices do next, and is
//! tried again on each check until it has. A whole position takes the orders
//! resting on it along; a part leaves them, as they are cut to what is left
//! when they fill. An exit ends with its position, so it never closes one
//! that was opened later.
//!
//! The engine watches, so an exit holds with every window shut, and it is
//! kept with the order limits, so a restart goes on where it was. Practice
//! only, and on an open position set by a person only. A Live position is not
//! watched here.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::{EXIT_STRATEGY, PracticePosition, PracticeStatus};
use flinttrade_store::order_limits::{ExitReached, ExitReason, PositionExit};
use http::{Method, StatusCode};
use serde_json::{Value, json};
use time::Time;

use crate::bracket::optional_price;
use crate::gtt;
use crate::http::{Request, Response};
use crate::live::{OrderBody, quantity_of};
use crate::mode_switch::{automation_caller, trader};
use crate::order_limits::full_session;
use crate::orders::{Beside, practice_admit, practice_done, rate_identity};
use crate::session::{Mode, order_mode};
use crate::{Body, Held, Market, Services, State, not_allowed};

/// Where the routes are.
pub const EXITS_PATH: &str = "/api/v1/position-exits";

/// The most exits one position has.
pub const MOST_EXITS: usize = 20;

/// How long a position may take to close before it is said not to have.
pub const CLOSES_WITHIN_MS: i64 = 60_000;

/// The oldest price, in milliseconds, a position is judged and closes at.
const PRICE_MAX_AGE_MS: i64 = flinttrade_core::practice::SQUARE_OFF_MARK_MAX_AGE_SECONDS * 1_000;

/// How many days ahead an open market is looked for.
const DAYS_AHEAD: i64 = 14;

/// The smallest price a distance from a fill leads to.
const LEAST_PRICE: Decimal = Decimal::from_parts(1, 0, 0, false, 2);

/// One of the routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The list.
    Exits,
    /// One exit.
    Exit(i64),
}

impl Route {
    /// Whether it answers `method`.
    #[must_use]
    pub fn takes(self, method: &Method) -> bool {
        match self {
            Self::Exits => matches!(*method, Method::GET | Method::POST),
            Self::Exit(_) => matches!(*method, Method::PUT | Method::DELETE),
        }
    }
}

/// The route at `path`.
#[must_use]
pub fn route_of(path: &str) -> Option<Route> {
    let rest = path.strip_prefix(EXITS_PATH)?;
    if rest.is_empty() {
        return Some(Route::Exits);
    }
    let id = rest.strip_prefix('/')?;
    let digits = id.bytes().all(|byte| byte.is_ascii_digit());
    let id = id.parse().ok().filter(|&id: &i64| digits && id > 0)?;
    Some(Route::Exit(id))
}

/// Answers one request on `route`.
pub fn handle(state: &mut State, services: &Services, request: &Request, route: Route) -> Response {
    if !route.takes(&request.method) {
        return not_allowed();
    }
    answer(state, services, request, route).unwrap_or_else(|refused| refused)
}

fn bad(code: &str, message: &str) -> Response {
    Response::coded(StatusCode::BAD_REQUEST, code, message)
}

fn conflict(code: &str, message: &str) -> Response {
    Response::coded(StatusCode::CONFLICT, code, message)
}

fn not_saved(nothing: &str) -> Response {
    Response::coded(
        StatusCode::SERVICE_UNAVAILABLE,
        "position_exits_unavailable",
        &format!(
            "{nothing} The exits of positions could not be read or saved. Try again in a moment."
        ),
    )
}

/// A person on Practice, for a change.
fn person(services: &Services, request: &Request) -> Result<(), Response> {
    let (mode, _) = order_mode(services.verifier.as_ref(), request)?;
    if mode == Mode::Live {
        return Err(Response::coded(
            StatusCode::FORBIDDEN,
            "position_exit_practice_only",
            "Not set. FlintTrade closes a position by itself on Practice only for now.",
        ));
    }
    if automation_caller(request).is_some() {
        return Err(Response::coded(
            StatusCode::FORBIDDEN,
            "person_only",
            "Not set. Only a person can set, change or remove where a position closes by itself.",
        ));
    }
    Ok(())
}

fn answer(
    state: &mut State,
    services: &Services,
    request: &Request,
    route: Route,
) -> Result<Response, Response> {
    if full_session(services, request).is_none() {
        return Err(Response::error(StatusCode::UNAUTHORIZED, "Unauthorized"));
    }
    let change = request.method != Method::GET;
    if change {
        person(services, request)?;
    }
    let unsaved = || not_saved("Nothing was changed.");
    if !state.open_limits() {
        return Err(unsaved());
    }
    let now = services.clock.now();
    state.practice.sync(now)?;
    state.follow_exits(now);
    let market = services.market.as_ref();
    let done = |status, data| {
        Ok(Response::new(
            status,
            json!({"status": "success", "data": data}),
        ))
    };
    match route {
        Route::Exits if change => {
            let exit = state.new_exit(&request.json_object(), services, now)?;
            let id = state.remembered.add_exit(exit).ok_or_else(unsaved)?;
            done(StatusCode::CREATED, state.exit(id, market, now))
        }
        Route::Exits => {
            let ids: Vec<i64> = state.remembered.exits.keys().copied().collect();
            let exits: Vec<Value> = ids.iter().map(|&id| state.exit(id, market, now)).collect();
            done(StatusCode::OK, json!({ "exits": exits }))
        }
        Route::Exit(id) => {
            let Some(held) = state.remembered.exits.get(&id).cloned() else {
                return Err(Response::coded(
                    StatusCode::NOT_FOUND,
                    "position_exit_not_found",
                    "This exit is not there any more.",
                ));
            };
            if request.method == Method::DELETE {
                if !state.remembered.change_exit(id, None) {
                    return Err(unsaved());
                }
                return done(StatusCode::OK, json!({ "id": id }));
            }
            if held.reached.is_some() || held.finished_ms.is_some() {
                return Err(conflict(
                    "position_exit_over",
                    "Not changed. This position is already closing or closed.",
                ));
            }
            if held.entry.is_some() {
                return Err(conflict(
                    "position_exit_waiting",
                    "Not changed. Its order has not filled yet. Change it once it has, or cancel the order.",
                ));
            }
            let (stop, target, at_ms) = when(
                &request.json_object(),
                (&held.exchange, &held.symbol, held.product),
                state,
                market,
                now,
            )?;
            let changed = PositionExit {
                stop,
                target,
                at_ms,
                ..held
            };
            state.not_past(&changed, now)?;
            if !state.remembered.change_exit(id, Some(changed)) {
                return Err(unsaved());
            }
            done(StatusCode::OK, state.exit(id, market, now))
        }
    }
}

/// When a body says the position closes: the stop, the target and the time,
/// at least one of them.
type When = (Option<Decimal>, Option<Decimal>, Option<i64>);

fn when(
    body: &Body,
    contract: (&str, &str, Product),
    state: &State,
    market: &dyn Market,
    now: IstDateTime,
) -> Result<When, Response> {
    let price = |key| {
        optional_price(body, key).map_err(|_| {
            bad(
                "position_exit_price",
                "Not set. The stop-loss and the target must each be a price above 0.",
            )
        })
    };
    let (stop, target) = (price("stop")?, price("target")?);
    let at_ms = match body.get("time") {
        None | Some(Value::Null) => None,
        Some(value) => Some(moment(value, contract, state, market, now)?.unix_millis()),
    };
    if stop.is_none() && target.is_none() && at_ms.is_none() {
        return Err(bad(
            "position_exit_empty",
            "Not set. Give a stop-loss, a target or a time at which the position closes.",
        ));
    }
    Ok((stop, target, at_ms))
}

/// The next moment the clock says `value` while the contract trades.
fn moment(
    value: &Value,
    (exchange, symbol, product): (&str, &str, Product),
    state: &State,
    market: &dyn Market,
    now: IstDateTime,
) -> Result<IstDateTime, Response> {
    let clock = || {
        let (hour, minute) = value.as_str()?.trim().split_once(':')?;
        let two = |part: &str| part.len() == 2 && part.bytes().all(|byte| byte.is_ascii_digit());
        if !two(hour) || !two(minute) {
            return None;
        }
        Time::from_hms(hour.parse().ok()?, minute.parse().ok()?, 0).ok()
    };
    let clock = clock().ok_or_else(|| {
        bad(
            "position_exit_time",
            "Not set. Write the time as hours and minutes, such as 15:10.",
        )
    })?;
    if product == Product::Mis {
        let ends = state.practice.book.config.square_off_time(exchange);
        let at = IstDateTime::new(now.date(), clock);
        let coming = at.unix_millis() > now.unix_millis() && clock < ends;
        return (coming && market.session_open(exchange, symbol, at))
            .then_some(at)
            .ok_or_else(|| {
                bad(
                    "position_exit_time",
                    &format!(
                        "Not set. Give a time later today, before {:02}:{:02}, when an intraday position is closed anyway.",
                        ends.hour(),
                        ends.minute()
                    ),
                )
            });
    }
    (0..=DAYS_AHEAD)
        .filter_map(|days| now.date().checked_add(time::Duration::days(days)))
        .map(|day| IstDateTime::new(day, clock))
        .find(|at| {
            at.unix_millis() > now.unix_millis() && market.session_open(exchange, symbol, *at)
        })
        .ok_or_else(|| {
            bad(
                "position_exit_time",
                "Not set. Its market isn't open at that time.",
            )
        })
}

fn is_of(exit: &PositionExit, held: &PracticePosition) -> bool {
    (&exit.exchange, &exit.symbol, exit.product) == (&held.exchange, &held.symbol, held.product)
}

/// Which price of `exit` the `price` is at or past.
fn past(exit: &PositionExit, price: Decimal) -> Option<ExitReason> {
    let at_or_below = |level: Option<Decimal>| level.is_some_and(|level| price <= level);
    let at_or_above = |level: Option<Decimal>| level.is_some_and(|level| price >= level);
    let (stop, target) = if exit.bought {
        (at_or_below(exit.stop), at_or_above(exit.target))
    } else {
        (at_or_above(exit.stop), at_or_below(exit.target))
    };
    if stop {
        Some(ExitReason::Stop)
    } else if target {
        Some(ExitReason::Target)
    } else {
        None
    }
}

/// The price of an exit `gap` away from `fill`; `up` for one above it.
fn from_fill(fill: Decimal, gap: Decimal, up: bool) -> Decimal {
    let price = if up { fill + gap } else { fill - gap };
    price.max(LEAST_PRICE)
}

impl State {
    fn position_of(&self, exit: &PositionExit) -> Option<&PracticePosition> {
        let positions = &self.practice.book.positions;
        positions.iter().find(|held| is_of(exit, held))
    }

    fn new_exit(
        &self,
        body: &Body,
        services: &Services,
        now: IstDateTime,
    ) -> Result<PositionExit, Response> {
        let text = |key: &str| {
            let text = body.get(key).and_then(Value::as_str).unwrap_or_default();
            text.trim().to_uppercase()
        };
        let (exchange, symbol) = (text("exchange"), text("symbol"));
        let product = serde_json::from_value::<Product>(Value::String(text("product")));
        let held = product.ok().and_then(|product| {
            self.practice.book.positions.iter().find(|held| {
                (&held.exchange, &held.symbol, held.product) == (&exchange, &symbol, product)
                    && held.net_qty != 0
            })
        });
        let Some(held) = held else {
            return Err(conflict(
                "position_exit_not_held",
                &format!("Not set. {symbol} is not an open position."),
            ));
        };
        let open = held.net_qty.unsigned_abs();
        let units = match body.get("quantity") {
            None | Some(Value::Null) => None,
            value => {
                let units = quantity_of(value)
                    .ok()
                    .and_then(|units| u64::try_from(units).ok())
                    .filter(|units| (1..=open).contains(units))
                    .ok_or_else(|| {
                        bad(
                            "position_exit_quantity",
                            &format!("Not set. Give from 1 to {open}, the quantity that is open."),
                        )
                    })?;
                let lot = services
                    .contracts
                    .terms(&exchange, &symbol, now)
                    .map_or(1, |terms| terms.lot_size.max(1));
                if units != open && units % lot != 0 {
                    return Err(bad(
                        "position_exit_quantity",
                        &format!("Not set. {symbol} trades in lots of {lot}. Give whole lots."),
                    ));
                }
                Some(units)
            }
        };
        let others = self
            .remembered
            .exits
            .values()
            .filter(|exit| exit.finished_ms.is_none() && is_of(exit, held));
        if units.is_none() && others.clone().any(|exit| exit.units.is_none()) {
            return Err(conflict(
                "position_exit_exists",
                "Not set. This whole position already closes by itself. Change that one instead.",
            ));
        }
        if others.count() >= MOST_EXITS {
            return Err(conflict(
                "position_exit_many",
                "Not set. This position already has 20 exits. Remove one first.",
            ));
        }
        let (stop, target, at_ms) = when(
            body,
            (&exchange, &symbol, held.product),
            self,
            services.market.as_ref(),
            now,
        )?;
        let exit = PositionExit {
            exchange,
            symbol,
            product: held.product,
            bought: held.net_qty > 0,
            units,
            entry: None,
            stop,
            target,
            stop_gap: None,
            target_gap: None,
            at_ms,
            set_ms: now.unix_millis(),
            reached: None,
            finished_ms: None,
        };
        self.not_past(&exit, now)?;
        Ok(exit)
    }

    /// Refuses prices that are the wrong way round, or that today's price is
    /// past already: the position would close at once.
    fn not_past(&self, exit: &PositionExit, now: IstDateTime) -> Result<(), Response> {
        if let Some((stop, target)) = exit.stop.zip(exit.target)
            && (stop >= target) == exit.bought
        {
            let (low, high) = if exit.bought {
                ("stop-loss", "target")
            } else {
                ("target", "stop-loss")
            };
            return Err(bad(
                "position_exit_order",
                &format!("Not set. For this position the {low} must be below the {high}."),
            ));
        }
        let mark = self.practice.latest_mark(&exit.exchange, &exit.symbol);
        let price = mark.filter(|(_, at)| at.date() == now.date());
        let Some((price, reason)) = price.and_then(|(price, _)| Some((price, past(exit, price)?)))
        else {
            return Ok(());
        };
        let what = if reason == ExitReason::Stop {
            "stop-loss"
        } else {
            "target"
        };
        Err(conflict(
            "position_exit_reached",
            &format!(
                "Not set. The price is {} now, already past that {what}, so the position would close at once.",
                price.normalize()
            ),
        ))
    }

    /// The contract's price, when it can be judged and closed at now.
    fn price_now(
        &self,
        exit: &PositionExit,
        market: &dyn Market,
        now: IstDateTime,
    ) -> Option<Decimal> {
        let (price, at) = self.practice.latest_mark(&exit.exchange, &exit.symbol)?;
        let age = now.unix_millis() - at.unix_millis();
        ((0..=PRICE_MAX_AGE_MS).contains(&age)
            && market.session_open(&exit.exchange, &exit.symbol, now))
        .then_some(price)
    }

    /// Gives each exit that waited for its order what the order came to, and
    /// ends those whose position is closed or turned round. One whose order
    /// never filled is dropped, and a finished one is forgotten the next day.
    pub(crate) fn follow_exits(&mut self, now: IstDateTime) {
        let ids: Vec<i64> = self.remembered.exits.keys().copied().collect();
        for id in ids {
            let Some(before) = self.remembered.exits.get(&id) else {
                continue;
            };
            if let Some(finished) = before.finished_ms {
                let day = IstDateTime::from_unix_millis(finished).map(|at| at.date());
                if day.is_some_and(|day| day < now.date()) {
                    self.remembered.change_exit(id, None);
                }
                continue;
            }
            let mut exit = before.clone();
            if let Some(entry) = &exit.entry {
                let Some(order) = self.practice.order_by_id(entry) else {
                    // Unless the account could not be read yet.
                    if self.practice.knows_orders() {
                        self.remembered.change_exit(id, None);
                    }
                    continue;
                };
                match (order.status, order.fill_price) {
                    (PracticeStatus::Pending, _) => continue,
                    (PracticeStatus::Complete, Some(fill)) => {
                        exit.units = Some(order.filled_qty);
                        exit.entry = None;
                        let away =
                            |gap: Option<Decimal>, up| gap.map(|gap| from_fill(fill, gap, up));
                        exit.stop = exit.stop.or_else(|| away(exit.stop_gap, !exit.bought));
                        exit.target = exit.target.or_else(|| away(exit.target_gap, exit.bought));
                    }
                    _ => {
                        self.remembered.change_exit(id, None);
                        continue;
                    }
                }
            }
            let held = self.position_of(&exit).map_or(0, |held| held.net_qty);
            if held == 0 || (held > 0) != exit.bought {
                exit.finished_ms = Some(now.unix_millis());
            } else if let Some(units) = exit.units {
                exit.units = Some(units.min(held.unsigned_abs()));
            }
            if exit != *before || self.remembered.exits_unsaved.contains(&id) {
                self.remembered.step_exit(id, exit);
            }
        }
    }

    /// Checks each exit against the price and the clock, and goes on closing
    /// what has reached one.
    pub fn watch_exits(&mut self, market: &dyn Market, now: IstDateTime) {
        if self.remembered.exits.is_empty() {
            return;
        }
        self.follow_exits(now);
        let ids: Vec<i64> = self.remembered.exits.keys().copied().collect();
        for id in ids {
            let Some(exit) = self.remembered.exits.get(&id) else {
                continue;
            };
            if exit.finished_ms.is_some() || exit.entry.is_some() {
                continue;
            }
            let mut exit = exit.clone();
            let at_ms = now.unix_millis();
            let reached = exit.reached.clone().or_else(|| {
                let price = self.price_now(&exit, market, now);
                let by_price = price.and_then(|price| past(&exit, price));
                let by_time = || {
                    let due = exit.at_ms.is_some_and(|due| due <= at_ms);
                    due.then_some(ExitReason::Time)
                };
                by_price.or_else(by_time).map(|reason| ExitReached {
                    reason,
                    price,
                    at_ms,
                })
            });
            let Some(reached) = reached else {
                continue;
            };
            if exit.reached.is_none() {
                exit.reached = Some(reached.clone());
                self.remembered.step_exit(id, exit.clone());
            }
            // One closed just before a restart is not closed twice.
            let label = format!("{EXIT_STRATEGY}-{id}");
            let closed = self.practice.book.orders.iter().rev().any(|order| {
                order.strategy == label && order.created_at.unix_millis() >= reached.at_ms
            });
            let contract = (exit.exchange.as_str(), exit.symbol.as_str(), exit.product);
            if closed
                || !self
                    .practice
                    .close_part(&label, contract, exit.units, market, now)
                    .closed
                    .is_empty()
            {
                exit.finished_ms = Some(at_ms);
                self.remembered.step_exit(id, exit);
            }
        }
        self.follow_exits(now);
    }

    /// One exit as the routes give it.
    fn exit(&self, id: i64, market: &dyn Market, now: IstDateTime) -> Value {
        let Some(exit) = self.remembered.exits.get(&id) else {
            return Value::Null;
        };
        let now_ms = now.unix_millis();
        let over = exit.finished_ms.is_some();
        let held = self
            .position_of(exit)
            .filter(|held| !over && exit.entry.is_none() && held.net_qty != 0);
        let needs_price = held.is_some() && self.price_now(exit, market, now).is_none();
        let priced = exit.stop.is_some() || exit.target.is_some();
        let state = match (&exit.reached, exit.finished_ms) {
            (Some(_), Some(_)) => "closed",
            (None, Some(_)) => "ended",
            (Some(reached), None) if now_ms - reached.at_ms > CLOSES_WITHIN_MS => "not_closed",
            (Some(_), None) => "closing",
            (None, None) if exit.entry.is_some() => "waiting_for_entry",
            (None, None) if priced && needs_price => "waiting_for_prices",
            (None, None) => "watching",
        };
        let mark = self.practice.latest_mark(&exit.exchange, &exit.symbol);
        let text = |amount: Option<Decimal>| amount.map(|amount| amount.to_string());
        let reached = exit.reached.as_ref();
        json!({
            "id": id, "state": state,
            "exchange": exit.exchange, "symbol": exit.symbol, "product": exit.product.code(),
            "bought": exit.bought, "quantity": exit.units,
            "open": held.map_or(0, |held| held.net_qty),
            "average": held.map(|held| held.avg_price.to_string()),
            "price": held.and(mark).map(|(price, _)| price.to_string()),
            "needs_price": needs_price,
            "entry": exit.entry,
            "stop": text(exit.stop), "target": text(exit.target),
            "stop_gap": text(exit.stop_gap), "target_gap": text(exit.target_gap),
            "at_ms": exit.at_ms, "set_ms": exit.set_ms,
            "reason": reached.map(|reached| reached.reason),
            "reached_price": reached.and_then(|reached| text(reached.price)),
            "reached_ms": reached.map(|reached| reached.at_ms),
            "finished_ms": exit.finished_ms,
        })
    }
}

/// What a bracket's body says of its exits: the stop and the target, each at
/// a price or that far from the fill.
struct Exits {
    stop: Option<Decimal>,
    target: Option<Decimal>,
    stop_gap: Option<Decimal>,
    target_gap: Option<Decimal>,
}

impl Exits {
    fn read(body: &Body) -> Result<Self, Response> {
        if body
            .get("trailing_sl")
            .is_some_and(|value| !value.is_null())
        {
            return Err(Response::coded(
                StatusCode::UNPROCESSABLE_ENTITY,
                "trailing_unsupported",
                "Not placed. A stop that follows the price isn't available on Practice. Leave out trailing_sl and move the stop yourself.",
            ));
        }
        let exits = Self {
            stop: optional_price(body, "stoploss")?,
            target: optional_price(body, "target")?,
            stop_gap: optional_price(body, "stop_gap")?,
            target_gap: optional_price(body, "target_gap")?,
        };
        let twice = exits.stop.and(exits.stop_gap).is_some()
            || exits.target.and(exits.target_gap).is_some();
        if twice {
            return Err(bad(
                "exit_twice",
                "Not placed. Give the stop-loss and the target each as a price or as a distance from the fill, not both.",
            ));
        }
        let given = [exits.stop, exits.target, exits.stop_gap, exits.target_gap];
        if given.iter().all(Option::is_none) {
            return Err(Response::error(
                StatusCode::BAD_REQUEST,
                "Provide 'stoploss' or 'target' \u{2014} a bracket needs a protective exit leg.",
            ));
        }
        Ok(exits)
    }

    /// The refusal for an exit on the wrong side of `from`, the price the
    /// order is likely to fill at.
    fn misplaced(&self, side: Side, from: Decimal) -> Option<Response> {
        let bought = side == Side::Buy;
        let exits = [
            ("stop-loss", self.stop, self.stop_gap, bought),
            ("target", self.target, self.target_gap, !bought),
        ];
        exits.into_iter().find_map(|(what, price, gap, below)| {
            let price =
                price.or_else(|| gap.map(|gap| if below { from - gap } else { from + gap }))?;
            let right = price > Decimal::ZERO && price != from && (price < from) == below;
            let place = if below { "below" } else { "above" };
            (!right).then(|| {
                bad(
                    "exit_wrong_side",
                    &format!(
                        "Not placed. A {what} for this order must be {place} {} and above 0.",
                        from.normalize()
                    ),
                )
            })
        })
    }
}

/// `POST /api/v1/orders/bracket` in Practice: an entry, and the stop and
/// target the engine watches once it has filled. An order that turns out to
/// close a position is placed without them, as nothing is left to protect.
pub(crate) fn bracket(state: &mut Held<'_>, services: &Services, request: &Request) -> Response {
    let caller = rate_identity(services, request);
    let spent = state
        .bracket_limiter
        .check(&caller, services.clock.monotonic());
    if let Err(refused) = spent {
        return refused;
    }
    place(state, services, request).unwrap_or_else(|refused| refused)
}

fn place(
    state: &mut Held<'_>,
    services: &Services,
    request: &Request,
) -> Result<Response, Response> {
    let body = request.json_object();
    let Some(Value::Object(entry)) = body.get("entry") else {
        return Err(Response::error(
            StatusCode::BAD_REQUEST,
            "'entry' object is required",
        ));
    };
    for named in [&body, entry] {
        if let Some(refused) = gtt::body_refusal(named) {
            return Err(refused);
        }
    }
    let exits = Exits::read(&body)?;
    let mut order = OrderBody::read(entry)?;
    let named = ["order_type", "pricetype"].iter().any(|key| {
        let text = entry.get(*key).and_then(Value::as_str);
        text.is_some_and(|text| !text.trim().is_empty())
    });
    if !named && !order.price.is_zero() {
        order.order_type = OrderType::Limit;
    }
    let unsaved = || not_saved("Not placed.");
    if !state.open_limits() {
        return Err(unsaved());
    }
    let trader = trader(request);
    let mut ready = practice_admit(state, services, order, trader, Beside::Nothing)?;
    let now = services.clock.now();
    let order = &ready.order;
    let mut set = None;
    if !ready.exit {
        let latest = || {
            let mark = state.practice.latest_mark(&order.exchange, &order.symbol);
            mark.map(|(price, _)| price)
        };
        let from = [order.price, order.trigger_price]
            .into_iter()
            .find(|price| *price > Decimal::ZERO && order.order_type != OrderType::Market)
            .or_else(latest);
        if let Some(refused) = from.and_then(|from| exits.misplaced(order.side, from)) {
            return Err(refused);
        }
        // Saved before the order, so that no entry is without it.
        let exit = PositionExit {
            exchange: order.exchange.clone(),
            symbol: order.symbol.clone(),
            product: order.product,
            bought: order.side == Side::Buy,
            units: u64::try_from(order.quantity).ok(),
            entry: Some(String::new()),
            stop: exits.stop,
            target: exits.target,
            stop_gap: exits.stop_gap,
            target_gap: exits.target_gap,
            at_ms: None,
            set_ms: now.unix_millis(),
            reached: None,
            finished_ms: None,
        };
        let id = state
            .remembered
            .add_exit(exit.clone())
            .ok_or_else(unsaved)?;
        set = Some((id, exit));
    }
    let answer = state.practice.place(
        &ready,
        trader,
        services.market.as_ref(),
        services.feed.as_ref(),
        now,
    );
    let order_id = answer.body["order_id"].as_str().map(str::to_owned);
    let placed = answer.status.is_success();
    if let Some((id, exit)) = set.clone() {
        if let Some(entry) = order_id.filter(|_| placed) {
            let entry = Some(entry);
            state
                .remembered
                .step_exit(id, PositionExit { entry, ..exit });
        } else if !state.remembered.change_exit(id, None) {
            // Its empty order is never found, so the next check drops it.
            state.remembered.exits_unsaved.insert(id);
        }
    }
    let mut answer = practice_done(state, services, &mut ready, answer);
    if placed {
        let exit = set.map(|(id, _)| state.exit(id, services.market.as_ref(), now));
        answer.body["exit"] = exit.unwrap_or_default();
    }
    Ok(answer)
}
