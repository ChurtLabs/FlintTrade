//! Where a Practice position closes by itself: what is asked of the engine,
//! how an exit that is set reads, and what there is to tell when one moves
//! on. The engine watches them and closes the position; nothing here does.

use flinttrade_core::{Decimal, ist::IstDateTime};
use flinttrade_view::{
    en_in,
    engine::PracticePosition,
    position_exits::{ExitState, PositionExit, PositionExits},
    words::{position as w, ticket},
};
use serde_json::{Value, json};
use time::{Date, Time};

use crate::ticket_view::read_price;

/// What is asked of the engine: the same three things as of a group's stop.
pub use crate::group_stops::GroupChange as ExitChange;

/// What was typed for one exit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Typed {
    /// The stop-loss price.
    pub stop: String,
    /// The target price.
    pub target: String,
    /// The time of day.
    pub time: String,
    /// How many lots, or units with no lot known; empty for all.
    pub quantity: String,
}

/// Whether nothing more happens to it.
#[must_use]
pub const fn over(state: ExitState) -> bool {
    matches!(state, ExitState::Closed | ExitState::Ended)
}

/// Whether it is closing the position.
#[must_use]
pub const fn closing(state: ExitState) -> bool {
    matches!(state, ExitState::Closing | ExitState::NotClosed)
}

/// The exits set on `position`, in the order they were set.
#[must_use]
pub fn of<'a>(exits: &'a PositionExits, position: &PracticePosition) -> Vec<&'a PositionExit> {
    let is_of = |exit: &&PositionExit| {
        (&exit.exchange, &exit.symbol, &exit.product)
            == (&position.exchange, &position.symbol, &position.product)
    };
    exits.exits.iter().filter(is_of).collect()
}

/// The price in `text`, when it holds one or nothing.
#[must_use]
pub fn price(text: &str) -> Option<Option<Decimal>> {
    if text.trim().is_empty() {
        return Some(None);
    }
    read_price(text, None).ok().map(Some)
}

/// The time of day in `text`, when it holds one or nothing.
#[must_use]
pub fn clock(text: &str) -> Option<Option<Time>> {
    let text = text.trim();
    if text.is_empty() {
        return Some(None);
    }
    let (hour, minute) = text.split_once([':', '.'])?;
    let figures = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if !figures(hour) || !figures(minute) || minute.len() != 2 {
        return None;
    }
    let time = Time::from_hms(hour.parse().ok()?, minute.parse().ok()?, 0);
    time.ok().map(Some)
}

/// When it closes, for the engine.
///
/// # Errors
///
/// What is wrong with it, in words.
pub fn when(typed: &Typed) -> Result<Value, &'static str> {
    let (Some(stop), Some(target)) = (price(&typed.stop), price(&typed.target)) else {
        return Err(w::NOT_A_PRICE);
    };
    let at = clock(&typed.time).ok_or(w::NOT_A_TIME)?;
    if stop.is_none() && target.is_none() && at.is_none() {
        return Err(w::EMPTY);
    }
    let text = |price: Option<Decimal>| price.map(|price| price.to_string());
    Ok(json!({"stop": text(stop), "target": text(target), "time": at.map(en_in::time_hm)}))
}

/// How many of the `open` units `text` asks for, in lots of `lot`; `None`
/// for all of them, which is what an empty box says.
///
/// # Errors
///
/// That it is not a number of them, in words.
pub fn part(text: &str, open: u64, lot: u32) -> Result<Option<u64>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let lot = u64::from(lot.max(1));
    let most = open / lot;
    let count = text.replace(',', "").parse::<u64>().ok();
    match count.filter(|count| (1..=most).contains(count)) {
        // All of it, also what it has grown to by then, is for an empty box.
        Some(count) => Ok(Some(count * lot)),
        None => Err(w::not_a_quantity(&en_in::quantity(
            i64::try_from(most).unwrap_or(i64::MAX),
        ))),
    }
}

/// One more exit on `position`, whose lot is `lot`.
///
/// # Errors
///
/// What is wrong with it, in words.
pub fn new_exit(
    position: &PracticePosition,
    typed: &Typed,
    lot: u32,
) -> Result<ExitChange, String> {
    let mut body = when(typed)?;
    let units = part(&typed.quantity, position.net_qty.unsigned_abs(), lot)?;
    body["exchange"] = json!(position.exchange);
    body["symbol"] = json!(position.symbol);
    body["product"] = json!(position.product);
    body["quantity"] = json!(units);
    Ok(ExitChange::Set(body))
}

/// What `exit` holds, to be typed again.
#[must_use]
pub fn typed(exit: &PositionExit) -> Typed {
    let text =
        |price: Option<Decimal>| price.map_or_else(String::new, |p| p.normalize().to_string());
    let at = exit.at_ms.and_then(IstDateTime::from_unix_millis);
    Typed {
        stop: text(exit.stop),
        target: text(exit.target),
        time: at.map_or_else(String::new, |at| en_in::time_hm(at.time())),
        quantity: String::new(),
    }
}

/// So many units in words: `2 lots`, or `40` with no lot.
#[must_use]
pub fn units_words(units: u64, lot: u32) -> String {
    let count = |units: u64| en_in::quantity(i64::try_from(units).unwrap_or(i64::MAX));
    let lot = u64::from(lot.max(1));
    if lot > 1 && units.is_multiple_of(lot) {
        return ticket::lots(&count(units / lot), units == lot);
    }
    count(units)
}

/// How far it has come, in words, on `today`.
#[must_use]
pub fn state_words(exit: &PositionExit, lot: u32, today: Date) -> String {
    let closes = || closes(exit, lot, today);
    match (exit.state, exit.reason) {
        (ExitState::WaitingForEntry, _) => format!("{} {}", closes(), w::WAITING_FOR_ENTRY),
        (ExitState::Watching, _) => closes(),
        (ExitState::WaitingForPrices, _) => format!("{} {}", closes(), w::WAITING),
        (ExitState::Closing, Some(reason)) => w::closing(reason),
        (ExitState::Closed, Some(reason)) => w::closed(reason),
        (ExitState::NotClosed, _) => w::NOT_CLOSED.to_owned(),
        (ExitState::Ended, _) => w::ENDED.to_owned(),
        _ => w::UNKNOWN.to_owned(),
    }
}

fn closes(exit: &PositionExit, lot: u32, today: Date) -> String {
    let rupees = |price: Decimal| en_in::rupees(price, 2);
    let at = exit.at_ms.and_then(IstDateTime::from_unix_millis);
    let at = at.map(|at| {
        let clock = en_in::time_hm(at.time());
        if at.date() == today {
            return w::time_at(&clock);
        }
        w::time_at(&format!("{clock} on {}", en_in::day_month(at.date())))
    });
    let stop = match (exit.stop, exit.stop_gap) {
        (Some(stop), _) => Some(w::stop_at(&rupees(stop))),
        (None, gap) => gap.map(|gap| w::stop_gap(&rupees(gap))),
    };
    let target = match (exit.target, exit.target_gap) {
        (Some(target), _) => Some(w::target_at(&rupees(target))),
        (None, gap) => gap.map(|gap| w::target_gap(&rupees(gap))),
    };
    let when: Vec<String> = [stop, target, at].into_iter().flatten().collect();
    let units = exit.quantity.map(|units| units_words(units, lot));
    w::closes(units.as_deref(), &when)
}

/// The exits that moved on to something the person should hear of since
/// `before`: closing, closed, or not closed in time.
#[must_use]
pub fn news<'a>(before: &PositionExits, now: &'a PositionExits) -> Vec<&'a PositionExit> {
    now.exits
        .iter()
        .filter(|exit| {
            (closing(exit.state) || exit.state == ExitState::Closed)
                && before
                    .exits
                    .iter()
                    .any(|old| old.id == exit.id && old.state != exit.state)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, time};

    fn position(units: i64) -> PracticePosition {
        serde_json::from_value(
            json!({"symbol": "CALL", "exchange": "NFO", "product": "NRML",
            "net_qty": units, "avg_price": 100.0, "realised_pnl": 0.0, "unrealised_pnl": 0.0,
            "updated_at": ""}),
        )
        .expect("position")
    }

    fn exits(rows: Value) -> PositionExits {
        serde_json::from_value(json!({ "exits": rows })).expect("exits")
    }

    fn exit(state: &str, more: Value) -> Value {
        let mut exit = json!({"id": 3, "state": state, "exchange": "NFO", "symbol": "CALL",
            "product": "NRML", "bought": true, "quantity": null, "open": 130});
        let more = more.as_object().expect("object").clone();
        exit.as_object_mut().expect("object").extend(more);
        exit
    }

    fn words(state: &str, more: Value) -> String {
        let exits = exits(json!([exit(state, more)]));
        state_words(&exits.exits[0], 65, date!(2026 - 12 - 15))
    }

    fn asked(stop: &str, target: &str, time: &str, quantity: &str) -> Typed {
        Typed {
            stop: stop.to_owned(),
            target: target.to_owned(),
            time: time.to_owned(),
            quantity: quantity.to_owned(),
        }
    }

    #[test]
    fn an_exit_is_asked_for_in_units_with_whatever_was_typed() {
        let set = |typed: &Typed| new_exit(&position(-195), typed, 65);
        assert_eq!(
            set(&asked("\u{20b9}1,120.50", "", "9:45", "2")),
            Ok(ExitChange::Set(json!({
                "exchange": "NFO", "symbol": "CALL", "product": "NRML", "quantity": 130,
                "stop": "1120.50", "target": null, "time": "09:45"})))
        );
        let Ok(ExitChange::Set(all)) = set(&asked("", "80", "", " ")) else {
            panic!("set");
        };
        assert_eq!(all["quantity"], Value::Null, "all there is when it closes");
        for (typed, why) in [
            (asked("", "", " ", "1"), w::EMPTY),
            (asked("0", "", "", ""), w::NOT_A_PRICE),
            (asked("1", "x", "", ""), w::NOT_A_PRICE),
            (asked("", "", "1510", ""), w::NOT_A_TIME),
            (asked("", "", "25:00", ""), w::NOT_A_TIME),
            (asked("", "", "15:5", ""), w::NOT_A_TIME),
        ] {
            assert_eq!(set(&typed), Err(why.to_owned()), "{typed:?}");
        }
        for quantity in ["0", "4", "1.5", "-1", "two"] {
            let refused = set(&asked("90", "", "", quantity));
            assert_eq!(refused, Err(w::not_a_quantity("3")), "{quantity}");
        }
    }

    #[test]
    fn only_a_positions_own_exits_are_shown_with_it() {
        let other = exit("watching", json!({"id": 4, "product": "MIS"}));
        let all = exits(json!([other, exit("watching", json!({}))]));
        let ids: Vec<i64> = of(&all, &position(65)).iter().map(|e| e.id).collect();
        assert_eq!(ids, [3]);
    }

    #[test]
    fn an_exit_says_what_it_closes_and_when() {
        let at = |day, clock| IstDateTime::new(day, clock).unix_millis();
        let today = at(date!(2026 - 12 - 15), time!(15:10));
        let later = at(date!(2026 - 12 - 16), time!(9:30));
        assert_eq!(
            words("watching", json!({"stop": "98", "at_ms": today})),
            "All of it: stop-loss at ₹98.00, or at 15:10."
        );
        assert_eq!(
            words(
                "watching",
                json!({"target": "120.5", "quantity": 65, "at_ms": later})
            ),
            "1 lot: target at ₹120.50, or at 09:30 on 16 Dec."
        );
        assert_eq!(
            words("waiting_for_entry", json!({"stop_gap": "20"})),
            format!(
                "All of it: stop-loss ₹20.00 from the fill. {}",
                w::WAITING_FOR_ENTRY
            )
        );
        assert!(words("waiting_for_prices", json!({"stop": "98"})).ends_with(w::WAITING));
        assert_eq!(
            words("closed", json!({"reason": "time"})),
            "Its time came, and it closed."
        );
        assert_eq!(words("a_new_one", json!({})), w::UNKNOWN);
    }

    #[test]
    fn what_is_set_can_be_typed_again() {
        let today = IstDateTime::new(date!(2026 - 12 - 15), time!(15:10)).unix_millis();
        let all = exits(json!([exit(
            "watching",
            json!({"stop": "98.50", "at_ms": today})
        )]));
        let again = typed(&all.exits[0]);
        assert_eq!(again, asked("98.5", "", "15:10", ""));
        assert_eq!(
            when(&again),
            Ok(json!({"stop": "98.5", "target": null, "time": "15:10"}))
        );
    }

    #[test]
    fn an_exit_that_moves_on_is_told_of_once() {
        let at = |state: &str| exits(json!([exit(state, json!({"reason": "stop"}))]));
        let told = |before: &str, now: &str| news(&at(before), &at(now)).len();
        assert_eq!(told("watching", "closing"), 1);
        assert_eq!(told("watching", "closed"), 1);
        assert_eq!(told("closing", "not_closed"), 1);
        assert_eq!(told("closed", "closed"), 0);
        assert_eq!(told("watching", "ended"), 0);
        assert!(news(&PositionExits::default(), &at("closed")).is_empty());
    }
}
