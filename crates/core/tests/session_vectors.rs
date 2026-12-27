//! Replays the golden vectors recorded from the Python market hours before
//! the cut-over against `flinttrade_core::session`. The recorder went with
//! the Python copy; the committed vectors stay.
//!
//! The encodings: instants are the IST wall clock, times are `HH:MM:SS`,
//! and a decision is
//! `phase|order_entry|order_close|square_off|reason`. Where Rust
//! deliberately differs, a file's `rust` list gives the Rust answer at a
//! JSON pointer and its register row, and the tests expect that answer.

use std::path::Path;

use serde_json::Value;
use time::macros::format_description;
use time::{Date, PrimitiveDateTime, Time};

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{
    AmoNote, AmoStage, Calendar, Contract, DeploySegment, Instrument, SessionDecision, SpecialKind,
    SpecialSession, Underlying, Venue, admit_session, authoritative_expiry,
    builtin_special_sessions, cash_auction_order_entry, derivative_contract_close,
    fo_session_state, is_deploy_frozen, is_market_open, market_hours, muhurat_amo_note,
    muhurat_equity_phase, muhurat_funds_note_applies, nse_cash_phase, session_decision,
    special_session, standard_hours, upcoming_sessions,
};

/// Register rows (docs/RUST.md) a vector may name where Rust differs.
const REGISTER: &[&str] = &[
    "session (pre-open)",
    "session (closing auction)",
    "session (weekday special session)",
    "session (MCX hours)",
];

/// A vector file with the Rust answers put in where Rust deliberately
/// differs from today's Python.
fn load(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/session")
        .join(format!("{name}.json"));
    let mut vectors: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("read vectors"))
            .expect("parse");
    let overrides = vectors
        .as_object_mut()
        .and_then(|object| object.remove("rust"));
    for entry in overrides
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let register = entry["register"].as_str().expect("register");
        assert!(
            REGISTER.contains(&register),
            "unknown register row {register}"
        );
        let pointer = entry["pointer"].as_str().expect("pointer");
        *vectors.pointer_mut(pointer).expect("pointer into the file") = entry["value"].clone();
    }
    vectors
}

fn date(value: &Value) -> Date {
    Date::parse(
        value.as_str().expect("date"),
        format_description!("[year]-[month]-[day]"),
    )
    .expect("date")
}

fn clock(value: &Value) -> Time {
    Time::parse(
        value.as_str().expect("time"),
        format_description!("[hour]:[minute]:[second]"),
    )
    .expect("time")
}

fn instant(value: &Value) -> IstDateTime {
    let parsed = PrimitiveDateTime::parse(
        value.as_str().expect("instant"),
        format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]"),
    )
    .expect("instant");
    IstDateTime::new(parsed.date(), parsed.time())
}

fn hhmmss(time: Time) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        time.hour(),
        time.minute(),
        time.second()
    )
}

fn wall(at: IstDateTime) -> String {
    format!("{}T{}", at.date(), hhmmss(at.time()))
}

fn opt_wall(at: Option<IstDateTime>) -> Value {
    at.map_or(Value::Null, |at| Value::String(wall(at)))
}

fn encode(decision: &SessionDecision) -> String {
    let at = |value: Option<IstDateTime>| value.map(|at| hhmmss(at.time())).unwrap_or_default();
    format!(
        "{}|{}|{}|{}|{}",
        decision.phase.map(|p| p.code()).unwrap_or_default(),
        decision.order_entry.code(),
        at(decision.order_close),
        at(decision.square_off),
        decision.reason.code()
    )
}

fn contract(value: &Value) -> Contract {
    let expiry = (!value["expiry"].is_null()).then(|| date(&value["expiry"]));
    let listed = |underlying| Contract::Listed { underlying, expiry };
    match value["kind"].as_str().expect("kind") {
        "segment" => Contract::Segment,
        "unreadable" => Contract::Unreadable,
        "equity" => listed(Underlying::Equity),
        "index" => listed(Underlying::Index),
        "other" => listed(Underlying::Other),
        other => panic!("unknown contract kind {other}"),
    }
}

fn special(value: &Value) -> SpecialSession {
    let name = value["name"].as_str().expect("name");
    assert!(name.starts_with("Muhurat Trading"), "{name}");
    SpecialSession {
        date: date(&value["date"]),
        kind: SpecialKind::Muhurat,
        open: clock(&value["open"]),
        close: clock(&value["close"]),
        venues: value["exchanges"]
            .as_array()
            .expect("exchanges")
            .iter()
            .map(|code| Venue::from_code(code.as_str().expect("code")).expect("venue"))
            .collect(),
        pre_open: (!value["pre_open"].is_null()).then(|| clock(&value["pre_open"])),
    }
}

/// The scheduler's loaded calendar, as recorded.
fn calendar(value: &Value) -> Calendar {
    let mut calendar = Calendar::default();
    for day in value["days"].as_array().expect("days") {
        let on = date(&day["date"]);
        calendar.note_day(on);
        for closed in day["closed"].as_array().expect("closed") {
            match closed.as_str().expect("code") {
                "*" => calendar.close_all(on),
                code => {
                    if let Ok(venue) = Venue::from_code(code) {
                        calendar.close(on, venue);
                    }
                }
            }
        }
        for session in day["sessions"].as_array().expect("sessions") {
            let Ok(venue) = Venue::from_code(session["exchange"].as_str().expect("code")) else {
                continue;
            };
            let symbols: Vec<&str> = session["symbols"]
                .as_array()
                .expect("symbols")
                .iter()
                .map(|s| s.as_str().expect("symbol"))
                .collect();
            calendar.open_session(
                on,
                venue,
                clock(&session["start"]),
                clock(&session["end"]),
                &symbols,
            );
        }
    }
    for holiday in value["holidays"].as_array().expect("holidays") {
        calendar.add_holiday(date(holiday));
    }
    calendar
}

fn opt_time(value: Option<Time>) -> Value {
    value.map_or(Value::Null, |t| Value::String(hhmmss(t)))
}

fn opt_date(value: Option<Date>) -> Value {
    value.map_or(Value::Null, |d| Value::String(d.to_string()))
}

fn hours_value(hours: Option<(Time, Time)>) -> Value {
    hours.map_or(Value::Null, |(open, close)| {
        Value::Array(vec![
            Value::String(hhmmss(open)),
            Value::String(hhmmss(close)),
        ])
    })
}

#[test]
fn builtin_special_sessions_match() {
    let hours = load("hours");
    let recorded: Vec<_> = hours["builtin"]
        .as_array()
        .unwrap()
        .iter()
        .map(special)
        .collect();
    assert_eq!(builtin_special_sessions(), recorded);
}

#[test]
fn standard_and_market_hours_match() {
    let hours = load("hours");
    let specials = builtin_special_sessions();
    for (key, market) in [("standard_hours", false), ("market_hours", true)] {
        for row in hours[key].as_array().unwrap() {
            // Python looks these up by the exact code.
            let venue = Venue::from_code(row[0].as_str().unwrap()).ok();
            let on = date(&row[1]);
            let got = venue.and_then(|venue| {
                if market {
                    market_hours(&specials, venue, on)
                } else {
                    standard_hours(venue, on)
                }
            });
            assert_eq!(hours_value(got), row[2], "{key} {row}");
        }
    }
}

#[test]
fn special_session_lookup_matches() {
    let hours = load("hours");
    let specials = builtin_special_sessions();
    for row in hours["special_session"].as_array().unwrap() {
        let on = date(&row[0]);
        let found = match row[1].as_str() {
            None => special_session(&specials, on, None),
            Some(code) => match Venue::from_code(code) {
                Ok(venue) => special_session(&specials, on, Some(venue)),
                // An unknown name only matches a session for every venue.
                Err(_) => specials
                    .iter()
                    .find(|s| s.date == on && s.venues.is_empty()),
            },
        };
        let expected = (!row[2].is_null()).then(|| special(&row[2]));
        assert_eq!(found.cloned(), expected, "{row}");
    }
    for row in hours["upcoming"].as_array().unwrap() {
        let got: Vec<_> = upcoming_sessions(
            &specials,
            date(&row["from"]),
            usize::try_from(row["limit"].as_u64().unwrap()).unwrap(),
        )
        .into_iter()
        .cloned()
        .collect();
        let expected: Vec<_> = row["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(special)
            .collect();
        assert_eq!(got, expected, "{row}");
    }
}

#[test]
fn market_sessions_match_the_scheduler() {
    let hours = load("hours");
    let calendar = calendar(&load("calendar")["calendar"]);
    for row in hours["market_session"].as_array().unwrap() {
        let venue = Venue::parse(row["exchange"].as_str().unwrap());
        let symbol = row["symbol"].as_str();
        let instrument = Instrument {
            symbol,
            contract: contract(&row["contract"]),
            expiry_calendar: None,
            risk_increasing: row["risk_increasing"].as_bool().unwrap(),
            pre_open: false,
        };
        let on = date(&row["date"]);
        let session = venue.and_then(|venue| calendar.market_session(venue, on, &instrument));
        assert_eq!(hours_value(session), row["session"], "{row}");
        // is_trading_day asks for a new order with no expiry calendar.
        let new_order = Instrument {
            risk_increasing: true,
            ..instrument
        };
        let trading = venue.is_some_and(|venue| calendar.is_trading_day(venue, on, &new_order));
        assert_eq!(Value::Bool(trading), row["trading_day"], "{row}");
    }
}

#[test]
fn cash_phases_match() {
    let phases = load("phases");
    for (day, codes) in phases["cash"].as_object().unwrap() {
        let on = date(&Value::String(day.clone()));
        for (minute, code) in codes.as_array().unwrap().iter().enumerate() {
            let minute = u32::try_from(minute).unwrap();
            assert_eq!(nse_cash_phase(minute, on).code(), code, "{day} {minute}");
        }
    }
    for (minute, code) in phases["muhurat"].as_array().unwrap().iter().enumerate() {
        let minute = u32::try_from(minute).unwrap();
        assert_eq!(muhurat_equity_phase(minute).code(), code, "{minute}");
    }
    for row in phases["auction"].as_array().unwrap() {
        let got = cash_auction_order_entry(instant(&row[0]));
        assert_eq!(got.map_or(Value::Null, Value::Bool), row[1], "{row}");
    }
}

#[test]
fn contract_closes_match() {
    let vectors = load("contract_close");
    let table = load("calendar");
    let contracts = table["contracts"].as_array().unwrap();
    let calendars: Vec<Option<Vec<Date>>> = vectors["calendars"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_array().map(|dates| dates.iter().map(date).collect()))
        .collect();
    let specials = builtin_special_sessions();
    for row in vectors["rows"].as_array().unwrap() {
        let venue = Venue::parse(row[0].as_str().unwrap());
        let on = date(&row[1]);
        let contract = contract(&contracts[usize::try_from(row[2].as_u64().unwrap()).unwrap()]);
        let expiry_calendar =
            calendars[usize::try_from(row[3].as_u64().unwrap()).unwrap()].as_deref();
        let risk_increasing = row[4] == 1;
        let apply_special = row[5] == 1;
        let instrument = Instrument {
            symbol: None,
            contract,
            expiry_calendar,
            risk_increasing,
            pre_open: false,
        };
        let close = venue.and_then(|venue| {
            derivative_contract_close(&specials, venue, on, &instrument, apply_special)
        });
        assert_eq!(opt_time(close), row[6], "close {row}");
        let expiry = authoritative_expiry(contract, expiry_calendar, risk_increasing);
        assert_eq!(opt_date(expiry), row[7], "expiry {row}");
    }
}

/// session_active, time_to_square_off, should_square_off, next_open, next_close.
fn check_runner(
    calendar: &Calendar,
    venue: Venue,
    at: IstDateTime,
    instrument: &Instrument<'_>,
    runner: &[Value],
    context: &Value,
) {
    let exit = Instrument {
        risk_increasing: false,
        ..*instrument
    };
    assert_eq!(
        u64::from(calendar.session_active(venue, at, &exit)),
        runner[0].as_u64().unwrap(),
        "session_active {context}"
    );
    let remaining = calendar.time_to_square_off(venue, at, instrument.symbol, instrument.contract);
    assert_eq!(
        remaining.map(|d| d.whole_seconds()),
        runner[1].as_i64(),
        "time_to_square_off {context}"
    );
    assert_eq!(
        u64::from(calendar.should_square_off(venue, at, instrument)),
        runner[2].as_u64().unwrap(),
        "should_square_off {context}"
    );
    assert_eq!(
        opt_wall(calendar.next_open(venue, at, instrument)),
        runner[3],
        "next_open {context}"
    );
    assert_eq!(
        opt_wall(calendar.next_close(venue, at, instrument)),
        runner[4],
        "next_close {context}"
    );
}

#[test]
fn grid_matches() {
    let grid = load("grid");
    let calendar = calendar(&load("calendar")["calendar"]);
    let builtin = Calendar::default();
    let dates: Vec<Date> = grid["dates"].as_array().unwrap().iter().map(date).collect();
    let times: Vec<Time> = grid["times"]
        .as_array()
        .unwrap()
        .iter()
        .map(clock)
        .collect();
    let venues: Vec<Venue> = grid["exchanges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| Venue::from_code(c.as_str().unwrap()).unwrap())
        .collect();
    let rows = grid["rows"].as_array().unwrap();
    assert!(rows.len() > 10_000);
    for row in rows {
        let index = |i: usize| usize::try_from(row[i].as_u64().unwrap()).unwrap();
        let at = IstDateTime::new(dates[index(0)], times[index(1)]);
        let venue = venues[index(2)];
        let segment = Instrument::SEGMENT;
        assert_eq!(
            encode(&session_decision(&builtin, venue, at, &segment, true)),
            row[3],
            "decision {row}"
        );
        assert_eq!(
            encode(&admit_session(&calendar, venue, at, &segment)),
            row[4],
            "admit {row}"
        );
        assert_eq!(
            u64::from(is_market_open(&calendar, venue, at, &segment)),
            row[5].as_u64().unwrap(),
            "market_open {row}"
        );
        check_runner(
            &calendar,
            venue,
            at,
            &segment,
            &row.as_array().unwrap()[6..],
            row,
        );
    }
}

#[test]
fn contracts_match() {
    let vectors = load("contracts");
    let table = load("calendar");
    let calendar = calendar(&table["calendar"]);
    let builtin = Calendar::default();
    let symbols = table["symbols"].as_array().unwrap();
    let contracts = table["contracts"].as_array().unwrap();
    let dates: Vec<Date> = vectors["dates"]
        .as_array()
        .unwrap()
        .iter()
        .map(date)
        .collect();
    let times: Vec<Time> = vectors["times"]
        .as_array()
        .unwrap()
        .iter()
        .map(clock)
        .collect();
    let venues: Vec<Venue> = vectors["exchanges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| Venue::from_code(c.as_str().unwrap()).unwrap())
        .collect();
    for row in vectors["rows"].as_array().unwrap() {
        let index = |i: usize| usize::try_from(row[i].as_u64().unwrap()).unwrap();
        let on = dates[index(0)];
        let at = IstDateTime::new(on, times[index(1)]);
        let venue = venues[index(2)];
        let listed = [on];
        let instrument = Instrument {
            symbol: symbols[index(3)].as_str(),
            contract: contract(&contracts[index(3)]),
            expiry_calendar: (row[4] == 1).then_some(&listed[..]),
            risk_increasing: row[5] == 1,
            pre_open: false,
        };
        assert_eq!(
            encode(&session_decision(&builtin, venue, at, &instrument, true)),
            row[6],
            "decision {row}"
        );
        assert_eq!(
            encode(&admit_session(&calendar, venue, at, &instrument)),
            row[7],
            "admit {row}"
        );
        assert_eq!(
            u64::from(is_market_open(&calendar, venue, at, &instrument)),
            row[8].as_u64().unwrap(),
            "market_open {row}"
        );
        if let Some(runner) = row[9].as_array() {
            check_runner(&calendar, venue, at, &instrument, runner, row);
        }
    }
}

/// Today's Python words the note like this; the UI will own the wording.
fn word_note(note: &AmoNote) -> String {
    let hm = |minutes: i32| format!("{:02}:{:02}", minutes / 60, minutes % 60);
    let (open, pre, equity, fo_pre, fo_normal) = (
        hm(note.open),
        hm(note.pre_open),
        hm(note.equity_cutoff),
        hm(note.fo_pre_open_cutoff),
        hm(note.fo_normal_cutoff),
    );
    match note.stage {
        AmoStage::Collecting => format!(
            "F&O after-market orders for the Muhurat session are collected until {fo_pre} IST, 3 minutes before pre-open, and until {fo_normal} IST, 4 minutes before the {open} normal open. Equity after-market orders are collected until {equity} IST, 2 minutes before the {pre} equity pre-open."
        ),
        AmoStage::FoPreOpenClosed => format!(
            "F&O after-market orders for Muhurat pre-open have closed. Orders for the {open} normal open are collected until {fo_normal} IST. Equity after-market orders are collected until {equity} IST."
        ),
        AmoStage::EquityClosed => format!(
            "Equity after-market orders for the Muhurat session have closed. F&O after-market orders for the {open} normal open are collected until {fo_normal} IST."
        ),
        AmoStage::Closed => format!(
            "After-market orders for the Muhurat session have closed. F&O opens at {open} IST."
        ),
    }
}

#[test]
fn muhurat_notes_match() {
    let vectors = load("muhurat");
    let notes = vectors["notes"].as_array().unwrap();
    let sets = vectors["sessions"].as_object().unwrap();
    for row in vectors["rows"].as_array().unwrap() {
        let sessions: Vec<SpecialSession> = sets
            .get(row[0].as_str().unwrap())
            .map(|list| list.as_array().unwrap().iter().map(special).collect())
            .unwrap_or_default();
        let venue = Venue::parse(row[1].as_str().unwrap());
        let at = instant(&row[2]);
        assert_eq!(
            fo_session_state(at, &sessions, venue).code(),
            row[3],
            "{row}"
        );
        let note = muhurat_amo_note(at, &sessions, venue).map(|note| word_note(&note));
        let expected = row[4].as_u64().map(|i| {
            notes[usize::try_from(i).unwrap()]
                .as_str()
                .unwrap()
                .to_owned()
        });
        assert_eq!(note, expected, "{row}");
        assert_eq!(
            u64::from(muhurat_funds_note_applies(at, &sessions, venue)),
            row[5].as_u64().unwrap(),
            "{row}"
        );
    }
}

#[test]
fn deploy_freeze_matches() {
    for row in load("deploy").as_array().unwrap() {
        let segments: Vec<DeploySegment> = row[0]
            .as_array()
            .map(|codes| {
                codes
                    .iter()
                    .map(|code| {
                        // Python looks the segment up by the exact code and
                        // falls back to equity.
                        Venue::from_code(code.as_str().unwrap())
                            .map_or(DeploySegment::Equity, Venue::deploy_segment)
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            u64::from(is_deploy_frozen(&segments, instant(&row[1]))),
            row[2].as_u64().unwrap(),
            "{row}"
        );
    }
}
