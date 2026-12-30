//! One stop for a group of Practice positions: `/api/v1/group-stops`.
//!
//! - `GET` lists the groups with what each has made together;
//! - `POST {"name", "legs", "loss", "profit"}` sets one on positions that are
//!   open, each leg by its `exchange`, `symbol` and `product`;
//! - `PUT /{id} {"loss", "profit"}` changes the two amounts while it watches;
//! - `DELETE /{id}` takes it off, also while it closes.
//!
//! A group's profit or loss is that of its positions as the screens show it:
//! what each has made on its open units since it was opened, before charges,
//! and what it has realised since the stop was set. It is judged only while
//! every open leg's market is open and has given a price that day. Once an
//! amount is reached the group closes whatever prices do next, by market:
//! what was sold first and bought options last, each step only after the one
//! before it ([`flinttrade_core::practice::PracticeBook::close_group`]). A leg
//! without a price young enough is tried again on each check.
//!
//! The engine watches, so a group is held with every window shut, and it is
//! kept with the order limits, so a restart goes on where it was. Practice
//! only, and set by a person only. A Live position is not watched here.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Product;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::PracticePosition;
use flinttrade_store::order_limits::{GroupLeg, GroupReached, GroupReason, GroupStop};
use http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::http::{Request, Response};
use crate::live::price_of;
use crate::mode_switch::automation_caller;
use crate::order_limits::full_session;
use crate::session::{Mode, order_mode};
use crate::{Body, Market, Services, State, not_allowed};

/// Where the routes are.
pub const GROUPS_PATH: &str = "/api/v1/group-stops";

/// The most positions one group has.
pub const MOST_LEGS: usize = 20;

/// How long a group may take to close before it is said not to have.
pub const CLOSES_WITHIN_MS: i64 = 60_000;

/// The oldest price, in milliseconds, a position closes at.
const PRICE_MAX_AGE_MS: i64 = flinttrade_core::practice::SQUARE_OFF_MARK_MAX_AGE_SECONDS * 1_000;

/// One of the routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The list.
    Groups,
    /// One group.
    Group(i64),
}

impl Route {
    /// Whether it answers `method`.
    #[must_use]
    pub fn takes(self, method: &Method) -> bool {
        match self {
            Self::Groups => matches!(*method, Method::GET | Method::POST),
            Self::Group(_) => matches!(*method, Method::PUT | Method::DELETE),
        }
    }
}

/// The route at `path`.
#[must_use]
pub fn route_of(path: &str) -> Option<Route> {
    let rest = path.strip_prefix(GROUPS_PATH)?;
    if rest.is_empty() {
        return Some(Route::Groups);
    }
    let id = rest.strip_prefix('/')?;
    let digits = id.bytes().all(|byte| byte.is_ascii_digit());
    let id = id.parse().ok().filter(|&id: &i64| digits && id > 0)?;
    Some(Route::Group(id))
}

/// Answers one request on `route`.
pub fn handle(state: &mut State, services: &Services, request: &Request, route: Route) -> Response {
    if !route.takes(&request.method) {
        return not_allowed();
    }
    answer(state, services, request, route).unwrap_or_else(|refused| refused)
}

fn refused(status: StatusCode, code: &str, message: &str) -> Response {
    Response::coded(status, code, message)
}

fn bad(code: &str, message: &str) -> Response {
    refused(StatusCode::BAD_REQUEST, code, message)
}

fn not_saved() -> Response {
    refused(
        StatusCode::SERVICE_UNAVAILABLE,
        "group_stops_unavailable",
        "Nothing was changed. The stops for groups could not be read or saved. Try again in a moment.",
    )
}

/// A person on Practice, for a change.
fn person(services: &Services, request: &Request) -> Result<(), Response> {
    let (mode, _) = order_mode(services.verifier.as_ref(), request)?;
    if mode == Mode::Live {
        return Err(refused(
            StatusCode::FORBIDDEN,
            "group_stop_practice_only",
            "Not set. A stop for a group works on Practice only for now.",
        ));
    }
    if automation_caller(request).is_some() {
        return Err(refused(
            StatusCode::FORBIDDEN,
            "person_only",
            "Not set. Only a person can set, change or remove a stop for a group.",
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
    if !state.open_limits() {
        return Err(not_saved());
    }
    let now = services.clock.now();
    state.practice.sync(now)?;
    state.follow_legs(now);
    let market = services.market.as_ref();
    let done = |status, data| {
        Ok(Response::new(
            status,
            json!({"status": "success", "data": data}),
        ))
    };
    match route {
        Route::Groups if change => {
            let stop = state.new_group(&request.json_object(), market, now)?;
            let id = state.remembered.add_group(stop).ok_or_else(not_saved)?;
            done(StatusCode::CREATED, state.group(id, market, now))
        }
        Route::Groups => {
            let ids: Vec<i64> = state.remembered.groups.keys().copied().collect();
            let groups: Vec<Value> = ids.iter().map(|&id| state.group(id, market, now)).collect();
            done(StatusCode::OK, json!({ "groups": groups }))
        }
        Route::Group(id) => {
            let Some(held) = state.remembered.groups.get(&id).cloned() else {
                return Err(refused(
                    StatusCode::NOT_FOUND,
                    "group_stop_not_found",
                    "This stop for a group is not there any more.",
                ));
            };
            if request.method == Method::DELETE {
                if !state.remembered.change_group(id, None) {
                    return Err(not_saved());
                }
                return done(StatusCode::OK, json!({ "id": id }));
            }
            if held.reached.is_some() || held.finished_ms.is_some() {
                return Err(refused(
                    StatusCode::CONFLICT,
                    "group_stop_over",
                    "Not changed. This group is already closing or closed.",
                ));
            }
            let (loss, profit) = amounts(&request.json_object())?;
            let changed = GroupStop {
                loss,
                profit,
                ..held
            };
            state.not_reached(&changed, market, now)?;
            if !state.remembered.change_group(id, Some(changed)) {
                return Err(not_saved());
            }
            done(StatusCode::OK, state.group(id, market, now))
        }
    }
}

/// The two amounts of a body, at least one of them.
fn amounts(body: &Body) -> Result<(Option<Decimal>, Option<Decimal>), Response> {
    let amount = |key: &str| match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        value => price_of(value, key)
            .ok()
            .filter(|amount| *amount > Decimal::ZERO)
            .map(Some)
            .ok_or_else(|| {
                bad(
                    "group_stop_amount",
                    "Not set. The loss and the profit must each be an amount in rupees above 0.",
                )
            }),
    };
    let (loss, profit) = (amount("loss")?, amount("profit")?);
    if loss.is_none() && profit.is_none() {
        return Err(bad(
            "group_stop_empty",
            "Not set. Give a loss, a profit, or both, at which the group closes.",
        ));
    }
    Ok((loss, profit))
}

/// The positions a body names, each once.
fn legs(body: &Body) -> Result<Vec<(String, String, Product)>, Response> {
    let refused = || {
        bad(
            "group_stop_legs",
            "Not set. Choose from 1 to 20 open positions, each of them once.",
        )
    };
    let rows = body.get("legs").and_then(Value::as_array);
    let rows = rows.filter(|rows| (1..=MOST_LEGS).contains(&rows.len()));
    let mut legs = Vec::new();
    for row in rows.ok_or_else(refused)? {
        let text = |key: &str| {
            let text = row.get(key)?.as_str()?.trim().to_uppercase();
            (!text.is_empty()).then_some(text)
        };
        let product = text("product")
            .and_then(|code| serde_json::from_value::<Product>(Value::String(code)).ok());
        let leg = text("exchange").zip(text("symbol")).zip(product);
        let ((exchange, symbol), product) = leg.ok_or_else(refused)?;
        let leg = (exchange, symbol, product);
        if legs.contains(&leg) {
            return Err(refused());
        }
        legs.push(leg);
    }
    Ok(legs)
}

fn is_of(leg: &GroupLeg, held: &PracticePosition) -> bool {
    (&leg.exchange, &leg.symbol, leg.product) == (&held.exchange, &held.symbol, held.product)
}

impl State {
    fn position(&self, leg: &GroupLeg) -> Option<&PracticePosition> {
        self.practice
            .book
            .positions
            .iter()
            .find(|held| is_of(leg, held))
    }

    fn new_group(
        &self,
        body: &Body,
        market: &dyn Market,
        now: IstDateTime,
    ) -> Result<GroupStop, Response> {
        let (loss, profit) = amounts(body)?;
        let mut group = GroupStop {
            name: body
                .get("name")
                .and_then(Value::as_str)
                .map(|name| name.trim().chars().take(60).collect())
                .unwrap_or_default(),
            legs: Vec::new(),
            loss,
            profit,
            set_ms: now.unix_millis(),
            reached: None,
            finished_ms: None,
        };
        for (exchange, symbol, product) in legs(body)? {
            let mut leg = GroupLeg {
                exchange,
                symbol,
                product,
                bought: true,
                realised_before: Decimal::ZERO,
                ended: None,
            };
            let Some(held) = self.position(&leg).filter(|held| held.net_qty != 0) else {
                return Err(refused(
                    StatusCode::CONFLICT,
                    "group_stop_not_held",
                    &format!("Not set. {} is not an open position.", leg.symbol),
                ));
            };
            let taken = self.remembered.groups.values().any(|group| {
                let mut legs = group.legs.iter().filter(|leg| leg.ended.is_none());
                group.finished_ms.is_none() && legs.any(|leg| is_of(leg, held))
            });
            if taken {
                return Err(refused(
                    StatusCode::CONFLICT,
                    "group_stop_in_another",
                    &format!("Not set. {} is already in a group with a stop.", leg.symbol),
                ));
            }
            leg.bought = held.net_qty > 0;
            leg.realised_before = held.realised_pnl;
            group.legs.push(leg);
        }
        self.not_reached(&group, market, now)?;
        Ok(group)
    }

    /// Refuses amounts the group is past now: it would close at once.
    fn not_reached(
        &self,
        group: &GroupStop,
        market: &dyn Market,
        now: IstDateTime,
    ) -> Result<(), Response> {
        let Some(pnl) = self.group_pnl(group, market, now) else {
            return Ok(());
        };
        if reached(group, pnl).is_none() {
            return Ok(());
        }
        Err(refused(
            StatusCode::CONFLICT,
            "group_stop_reached",
            "Not set. The group has already made or lost that much, so it would close at once.",
        ))
    }

    /// What the group has made; `None` while a leg's market is closed or it
    /// has no price of today.
    fn group_pnl(
        &self,
        group: &GroupStop,
        market: &dyn Market,
        now: IstDateTime,
    ) -> Option<Decimal> {
        let mut pnl = Decimal::ZERO;
        for leg in &group.legs {
            if let Some(ended) = leg.ended {
                pnl += ended;
                continue;
            }
            let held = self.position(leg)?;
            let (price, at) = self.practice.latest_mark(&leg.exchange, &leg.symbol)?;
            if at.date() != now.date() || !market.session_open(&leg.exchange, &leg.symbol, now) {
                return None;
            }
            pnl += held.realised_pnl - leg.realised_before
                + (price - held.avg_price) * Decimal::from(held.net_qty);
        }
        Some(pnl)
    }

    /// Ends the legs the account no longer holds as they were, and the groups
    /// with none left. A finished group of an earlier day is forgotten.
    fn follow_legs(&mut self, now: IstDateTime) {
        let ids: Vec<i64> = self.remembered.groups.keys().copied().collect();
        for id in ids {
            let Some(before) = self.remembered.groups.get(&id) else {
                continue;
            };
            if let Some(finished) = before.finished_ms {
                let day = IstDateTime::from_unix_millis(finished).map(|at| at.date());
                if day.is_some_and(|day| day < now.date()) {
                    self.remembered.change_group(id, None);
                }
                continue;
            }
            let mut group = before.clone();
            for leg in group.legs.iter_mut().filter(|leg| leg.ended.is_none()) {
                let held = self.position(leg);
                let open =
                    held.is_some_and(|held| held.net_qty != 0 && (held.net_qty > 0) == leg.bought);
                if !open {
                    leg.ended = Some(held.map_or(Decimal::ZERO, |held| {
                        held.realised_pnl - leg.realised_before
                    }));
                }
            }
            if group.legs.iter().all(|leg| leg.ended.is_some()) {
                group.finished_ms = Some(now.unix_millis());
            }
            if group != *before || self.remembered.groups_unsaved.contains(&id) {
                self.remembered.step_group(id, group);
            }
        }
    }

    /// Checks each group against its stop, and goes on closing those that
    /// reached it.
    pub fn watch_groups(&mut self, market: &dyn Market, now: IstDateTime) {
        if self.remembered.groups.is_empty() {
            return;
        }
        self.follow_legs(now);
        let ids: Vec<i64> = self.remembered.groups.keys().copied().collect();
        for id in ids {
            let Some(group) = self.remembered.groups.get(&id) else {
                continue;
            };
            if group.finished_ms.is_some() {
                continue;
            }
            if group.reached.is_none() {
                let Some(pnl) = self.group_pnl(group, market, now) else {
                    continue;
                };
                let Some(reason) = reached(group, pnl) else {
                    continue;
                };
                let at_ms = now.unix_millis();
                let closing = GroupStop {
                    reached: Some(GroupReached { reason, pnl, at_ms }),
                    ..group.clone()
                };
                self.remembered.step_group(id, closing);
            }
            let Some(group) = self.remembered.groups.get(&id) else {
                continue;
            };
            let open: Vec<_> = group
                .legs
                .iter()
                .filter(|leg| leg.ended.is_none())
                .map(|leg| (leg.exchange.clone(), leg.symbol.clone(), leg.product))
                .collect();
            let _ = self.practice.close_group(&open, market, now);
        }
        self.follow_legs(now);
    }

    /// One group as the routes give it.
    fn group(&self, id: i64, market: &dyn Market, now: IstDateTime) -> Value {
        let Some(group) = self.remembered.groups.get(&id) else {
            return Value::Null;
        };
        let pnl = self.group_pnl(group, market, now);
        let now_ms = now.unix_millis();
        let state = match (&group.reached, group.finished_ms) {
            (Some(_), Some(_)) => "closed",
            (None, Some(_)) => "ended",
            (Some(reached), None) if now_ms - reached.at_ms > CLOSES_WITHIN_MS => "not_closed",
            (Some(_), None) => "closing",
            (None, None) if pnl.is_none() => "waiting_for_prices",
            (None, None) => "watching",
        };
        let legs: Vec<Value> = group
            .legs
            .iter()
            .map(|leg| {
                let held = self.position(leg).filter(|_| leg.ended.is_none());
                let mark = self.practice.latest_mark(&leg.exchange, &leg.symbol);
                let fresh = mark.is_some_and(|(_, at)| {
                    (0..=PRICE_MAX_AGE_MS).contains(&(now_ms - at.unix_millis()))
                });
                json!({
                    "exchange": leg.exchange, "symbol": leg.symbol,
                    "product": leg.product.code(),
                    "quantity": held.map_or(0, |held| held.net_qty),
                    "average": held.map(|held| held.avg_price.to_string()),
                    "price": held.and(mark).map(|(price, _)| price.to_string()),
                    "needs_price": held.is_some() && !fresh,
                })
            })
            .collect();
        let text = |amount: Option<Decimal>| amount.map(|amount| amount.to_string());
        let reached = group.reached.as_ref();
        json!({
            "id": id, "name": group.name, "state": state, "legs": legs,
            "loss": text(group.loss), "profit": text(group.profit), "pnl": text(pnl),
            "set_ms": group.set_ms,
            "reason": reached.map(|reached| reached.reason),
            "reached_pnl": reached.map(|reached| reached.pnl.to_string()),
            "reached_ms": reached.map(|reached| reached.at_ms),
            "finished_ms": group.finished_ms,
        })
    }
}

/// Which amount `pnl` has reached.
fn reached(group: &GroupStop, pnl: Decimal) -> Option<GroupReason> {
    if group.loss.is_some_and(|loss| pnl <= -loss) {
        Some(GroupReason::Loss)
    } else if group.profit.is_some_and(|profit| pnl >= profit) {
        Some(GroupReason::Profit)
    } else {
        None
    }
}
