//! Special sessions read from the exchanges' published calendar.

use flinttrade_core::session::payload::{normalise, scheduler_days};
use flinttrade_core::session::{SpecialSession, Venue, announced_sessions, market_hours};
use serde_json::{Value, json};
use time::macros::{datetime, time};
use time::{Date, OffsetDateTime};

fn ms(at: time::PrimitiveDateTime) -> i64 {
    let at: OffsetDateTime = at.assume_offset(time::macros::offset!(+5:30));
    at.unix_timestamp() * 1000
}

fn open(exchange: &str, from: time::PrimitiveDateTime, to: time::PrimitiveDateTime) -> Value {
    json!({"exchange": exchange, "start_time": ms(from), "end_time": ms(to)})
}

fn read(rows: &Value) -> Vec<SpecialSession> {
    let rows = normalise(&json!({"status": "success", "data": rows})).expect("rows");
    announced_sessions(&scheduler_days(&rows).expect("days"))
}

fn hours(rows: &[SpecialSession], venue: Venue, on: Date) -> Option<(time::Time, time::Time)> {
    market_hours(rows, venue, on)
}

#[test]
fn a_weekend_session_opens_its_exchanges_and_their_indices() {
    let day = time::macros::date!(2027 - 01 - 16);
    let found = read(&json!([{
        "date": "2027-01-16", "holiday_type": "SPECIAL_TIMING", "closed_exchanges": [],
        "open_exchanges": [
            open("NSE", datetime!(2027-01-16 09:15), datetime!(2027-01-16 10:00)),
            open("NSE", datetime!(2027-01-16 11:30), datetime!(2027-01-16 12:30)),
        ]
    }]));
    let whole = Some((time!(09:15), time!(12:30)));
    assert_eq!(hours(&found, Venue::Nse, day), whole);
    assert_eq!(hours(&found, Venue::NseIndex, day), whole);
    assert!(found.iter().all(|s| !s.venues.contains(&Venue::Bse)));
}

#[test]
fn an_evening_session_replaces_a_closed_morning() {
    let day = time::macros::date!(2027 - 01 - 26);
    let found = read(&json!([{
        "date": "2027-01-26", "holiday_type": "TRADING_HOLIDAY",
        "closed_exchanges": ["NSE", "NFO"],
        "open_exchanges": [open("MCX", datetime!(2027-01-26 17:00), datetime!(2027-01-26 23:30))]
    }]));
    assert_eq!(
        hours(&found, Venue::Mcx, day),
        Some((time!(17:00), time!(23:30)))
    );
    assert_eq!(found.len(), 1);
}

#[test]
fn an_ordinary_day_keeps_its_own_hours() {
    // NFO trades until 15:45; a list that still says 15:30 must not cut it.
    let found = read(&json!([{
        "date": "2027-04-01", "holiday_type": "SETTLEMENT_HOLIDAY", "closed_exchanges": [],
        "open_exchanges": [open("NFO", datetime!(2027-04-01 09:15), datetime!(2027-04-01 15:30))]
    }]));
    assert_eq!(found, []);
}
