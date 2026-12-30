//! One stop for a group of Practice positions: which positions can be put
//! in one, what is asked of the engine, and what there is to tell when a
//! group moves on. The engine watches the groups and closes them; nothing
//! here does.

use std::collections::BTreeSet;

use flinttrade_core::Decimal;
use flinttrade_view::{
    en_in,
    engine::{PracticePosition, PracticePositions},
    group_stops::{GroupReason, GroupState, GroupStop, GroupStops, MOST_LEGS},
    words::group_stop as w,
};
use serde_json::{Value, json};

use crate::ticket_view::read_price;

/// What is asked of the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupChange {
    /// One more group.
    Set(Value),
    /// The amounts of the group with this number, set again.
    Amounts(i64, Value),
    /// The group with this number is taken off.
    Remove(i64),
}

/// Whether nothing more happens to it.
#[must_use]
pub const fn over(state: GroupState) -> bool {
    matches!(state, GroupState::Closed | GroupState::Ended)
}

/// Whether its positions are being closed.
#[must_use]
pub const fn closing(state: GroupState) -> bool {
    matches!(state, GroupState::Closing | GroupState::NotClosed)
}

/// What it is called.
#[must_use]
pub fn name(group: &GroupStop) -> String {
    if group.name.is_empty() {
        w::unnamed(group.id)
    } else {
        group.name.clone()
    }
}

/// What tells a position from every other one.
#[must_use]
pub fn key(exchange: &str, symbol: &str, product: &str) -> String {
    format!("{exchange}:{symbol}:{product}")
}

/// The open positions that can be put in a group: not expired, and in no
/// group that still has them.
#[must_use]
pub fn free<'a>(
    positions: &'a PracticePositions,
    groups: &GroupStops,
) -> Vec<(String, &'a PracticePosition)> {
    let taken: BTreeSet<String> = groups
        .groups
        .iter()
        .flat_map(|group| &group.legs)
        .filter(|leg| leg.quantity != 0)
        .map(|leg| key(&leg.exchange, &leg.symbol, &leg.product))
        .collect();
    positions
        .positions
        .iter()
        .filter(|held| held.net_qty != 0 && held.expired != Some(true))
        .map(|held| (key(&held.exchange, &held.symbol, &held.product), held))
        .filter(|(key, _)| !taken.contains(key))
        .collect()
}

/// The amount in `text`, when it holds one or nothing.
#[must_use]
pub fn amount(text: &str) -> Option<Option<Decimal>> {
    let text = text.trim();
    if text.is_empty() {
        return Some(None);
    }
    read_price(text, None).ok().map(Some)
}

/// Both amounts, for the engine.
///
/// # Errors
///
/// What is wrong with them, in words.
pub fn amounts(loss: &str, profit: &str) -> Result<Value, &'static str> {
    let (Some(loss), Some(profit)) = (amount(loss), amount(profit)) else {
        return Err(w::NOT_AN_AMOUNT);
    };
    if loss.is_none() && profit.is_none() {
        return Err(w::NO_AMOUNT);
    }
    let text = |amount: Option<Decimal>| amount.map(|amount| amount.to_string());
    Ok(json!({ "loss": text(loss), "profit": text(profit) }))
}

/// One more group, of the `chosen` positions.
///
/// # Errors
///
/// What is wrong with it, in words.
pub fn new_group(
    name: &str,
    loss: &str,
    profit: &str,
    chosen: &[&PracticePosition],
) -> Result<GroupChange, &'static str> {
    if chosen.is_empty() {
        return Err(w::NO_LEGS);
    }
    if chosen.len() > MOST_LEGS {
        return Err(w::TOO_MANY);
    }
    let mut body = amounts(loss, profit)?;
    body["name"] = Value::String(name.trim().to_owned());
    body["legs"] = chosen
        .iter()
        .map(|held| {
            json!({"exchange": held.exchange, "symbol": held.symbol, "product": held.product})
        })
        .collect();
    Ok(GroupChange::Set(body))
}

/// How far it has come, in words.
#[must_use]
pub fn state_words(group: &GroupStop) -> String {
    let profit = group.reason == Some(GroupReason::Profit);
    match group.state {
        GroupState::Watching => closes_at(group),
        GroupState::WaitingForPrices => format!("{} {}", closes_at(group), w::WAITING),
        GroupState::Closing => w::closing(profit),
        GroupState::Closed => w::closed(profit),
        GroupState::NotClosed => {
            let stuck: Vec<&str> = group
                .legs
                .iter()
                .filter(|leg| leg.quantity != 0 && leg.needs_price)
                .map(|leg| leg.symbol.as_str())
                .collect();
            w::not_closed(&stuck.join(", "))
        }
        GroupState::Ended => w::ENDED.to_owned(),
        GroupState::Unknown => w::UNKNOWN.to_owned(),
    }
}

fn closes_at(group: &GroupStop) -> String {
    let rupees = |amount: Option<Decimal>| amount.map(|amount| en_in::rupees(amount, 0));
    w::closes_at(
        rupees(group.loss).as_deref(),
        rupees(group.profit).as_deref(),
    )
}

/// The groups that moved on to something the person should hear of since
/// `before`: closing, closed, or not closed in time.
#[must_use]
pub fn news<'a>(before: &GroupStops, now: &'a GroupStops) -> Vec<&'a GroupStop> {
    now.groups
        .iter()
        .filter(|group| {
            matches!(
                group.state,
                GroupState::Closing | GroupState::Closed | GroupState::NotClosed
            ) && before
                .groups
                .iter()
                .any(|old| old.id == group.id && old.state != group.state)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups(value: Value) -> GroupStops {
        serde_json::from_value(json!({ "groups": value })).expect("groups")
    }

    fn group(state: &str) -> Value {
        json!({"id": 4, "name": "", "state": state, "loss": "2500", "profit": null,
            "pnl": "-120.50", "reason": "loss", "reached_pnl": null, "set_ms": 1,
            "legs": [
                {"exchange": "NFO", "symbol": "SOLD", "product": "NRML", "quantity": -75,
                 "average": "100", "price": null, "needs_price": true},
                {"exchange": "NFO", "symbol": "GONE", "product": "NRML", "quantity": 0,
                 "average": null, "price": null, "needs_price": false}]})
    }

    fn positions(rows: &[(&str, i64, bool)]) -> PracticePositions {
        let rows: Vec<Value> = rows
            .iter()
            .map(|(symbol, qty, expired)| {
                json!({"symbol": symbol, "exchange": "NFO", "product": "NRML", "net_qty": qty,
                    "avg_price": 100.0, "realised_pnl": 0.0, "unrealised_pnl": 0.0,
                    "updated_at": "", "expired": expired})
            })
            .collect();
        serde_json::from_value(json!({ "positions": rows })).expect("positions")
    }

    #[test]
    fn a_position_is_free_unless_it_is_closed_expired_or_in_a_group() {
        let held = positions(&[
            ("SOLD", -75, false),
            ("GONE", 75, false),
            ("FLAT", 0, false),
            ("OLD", 75, true),
            ("NEW", 75, false),
        ]);
        let groups = groups(json!([group("watching")]));
        let free: Vec<&str> = free(&held, &groups)
            .iter()
            .map(|(_, p)| p.symbol.as_str())
            .collect();
        assert_eq!(
            free,
            ["GONE", "NEW"],
            "one its group has closed can be chosen"
        );
    }

    #[test]
    fn a_group_needs_a_position_and_an_amount() {
        let held = positions(&[("A", 75, false), ("B", -75, false)]);
        let both: Vec<_> = held.positions.iter().collect();
        assert_eq!(new_group("", "2500", "", &[]), Err(w::NO_LEGS));
        assert_eq!(new_group("", " ", "", &both), Err(w::NO_AMOUNT));
        assert_eq!(new_group("", "0", "", &both), Err(w::NOT_AN_AMOUNT));
        assert_eq!(new_group("", "x", "10", &both), Err(w::NOT_AN_AMOUNT));
        assert_eq!(new_group("", "1", "", &[both[0]; 21]), Err(w::TOO_MANY));
        assert_eq!(
            new_group(" Condor ", "\u{20b9}2,500", "", &both),
            Ok(GroupChange::Set(json!({
                "name": "Condor", "loss": "2500", "profit": null,
                "legs": [
                    {"exchange": "NFO", "symbol": "A", "product": "NRML"},
                    {"exchange": "NFO", "symbol": "B", "product": "NRML"}],
            })))
        );
    }

    #[test]
    fn a_group_that_moves_on_is_told_of_once() {
        let at = |state: &str| groups(json!([group(state)]));
        let told = |before: &str, now: &str| news(&at(before), &at(now)).len();
        assert_eq!(told("watching", "closing"), 1);
        assert_eq!(told("watching", "closed"), 1);
        assert_eq!(told("closing", "not_closed"), 1);
        assert_eq!(told("closing", "closing"), 0);
        assert_eq!(told("watching", "waiting_for_prices"), 0);
        assert_eq!(told("watching", "ended"), 0);
        // One never seen before was told of before the desk was opened.
        assert!(news(&GroupStops::default(), &at("closed")).is_empty());
    }

    #[test]
    fn what_could_not_be_closed_is_named() {
        let group = |state: &str| groups(json!([group(state)])).groups.remove(0);
        assert_eq!(name(&group("watching")), "Group 4");
        assert!(state_words(&group("not_closed")).contains("SOLD"));
        assert!(!state_words(&group("not_closed")).contains("GONE"));
        assert!(state_words(&group("watching")).contains("2,500"));
        assert_eq!(state_words(&group("a_new_one")), w::UNKNOWN);
    }
}
