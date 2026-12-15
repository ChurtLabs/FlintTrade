//! Replays the golden vectors recorded from the Python cron scheduler, cron
//! manager and market-calendar reader, and from APScheduler 3's own
//! `CronTrigger`, against `flinttrade_core::schedule` and
//! `flinttrade_core::session::payload`
//! (`scripts/record_core_vectors/schedule.py` wrote them).
//!
//! Instants are RFC 3339 with the IST offset; payloads are tagged JSON.
//! The skip reasons are worded here as the Python scheduler words them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Map, Value, json};
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use time::{Date, OffsetDateTime, Time, Weekday};

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::schedule::{
    BUILTIN_JOBS, CronField, CronTrigger, GateSkip, JobTrigger, fail_closed_year, gate,
    market_closed, next_gated_fire, parse_standard,
};
use flinttrade_core::session::payload::{
    CalendarRow, SchedulerDay, holiday_dates, is_authoritative, normalise, scheduler_days,
};
use flinttrade_core::session::{Calendar, Venue};

fn load(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/schedule")
        .join(format!("{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(&path).expect("read vectors")).expect("parse")
}

fn instant(text: &str) -> IstDateTime {
    IstDateTime::from_offset(OffsetDateTime::parse(text, &Rfc3339).expect("instant"))
}

/// Python's `datetime.isoformat()` in IST.
fn iso(at: IstDateTime) -> String {
    let date = at.date();
    format!("{date}T{}+05:30", clock(at.time()))
}

/// Python's `time.isoformat()`.
fn clock(time: Time) -> String {
    let base = format!(
        "{:02}:{:02}:{:02}",
        time.hour(),
        time.minute(),
        time.second()
    );
    if time.microsecond() == 0 {
        base
    } else {
        format!("{base}.{:06}", time.microsecond())
    }
}

fn fields(value: &Value) -> Vec<(CronField, String)> {
    value
        .as_object()
        .expect("fields")
        .iter()
        .map(|(name, text)| {
            (
                CronField::from_name(name).expect("field name"),
                text.as_str().expect("text").to_owned(),
            )
        })
        .collect()
}

fn trigger(given: &[(CronField, String)]) -> Result<CronTrigger, String> {
    let borrowed: Vec<(CronField, &str)> = given.iter().map(|(f, t)| (*f, t.as_str())).collect();
    CronTrigger::new(&borrowed).map_err(|error| error.message().to_owned())
}

#[test]
fn five_field_expressions() {
    let cases = load("standard");
    for case in cases.as_array().expect("cases") {
        let expr = case["expr"].as_str().expect("expr");
        let python = &case["python"];
        match parse_standard(expr) {
            Err(error) => assert_eq!(
                Some(error.message()),
                python["message"].as_str(),
                "{expr:?}"
            ),
            Ok(parts) => {
                assert!(python.get("parts").is_some(), "{expr:?} refused in Python");
                let mut map = Map::new();
                for (field, text) in &parts {
                    map.insert(field.name().to_owned(), Value::from(text.as_str()));
                }
                assert_eq!(Value::Object(map), python["parts"], "{expr:?}");
                match trigger(&parts) {
                    Ok(_) => assert_eq!(python["trigger"], json!({"ok": true}), "{expr:?}"),
                    Err(message) => assert_eq!(
                        Some(message.as_str()),
                        python["trigger"]["message"].as_str(),
                        "{expr:?}"
                    ),
                }
            }
        }
    }
}

#[test]
fn cron_trigger_fields() {
    let cases = load("fields");
    for case in cases.as_array().expect("cases") {
        let given = fields(&case["fields"]);
        let python = &case["python"];
        match trigger(&given) {
            Ok(trigger) => {
                assert_eq!(python["ok"], json!(true), "{given:?}");
                assert_eq!(
                    Some(trigger.expression().as_str()),
                    python["str"].as_str(),
                    "{given:?}"
                );
            }
            Err(message) => assert_eq!(
                Some(message.as_str()),
                python["message"].as_str(),
                "{given:?}"
            ),
        }
    }
}

#[test]
fn next_fire_times() {
    let cases = load("fires");
    let mut checked = 0;
    for case in cases.as_array().expect("cases") {
        let given = fields(&case["fields"]);
        let trigger = trigger(&given).expect("valid trigger");
        for chain in case["chains"].as_array().expect("chains") {
            let now = instant(chain["now"].as_str().expect("now"));
            let mut previous: Option<IstDateTime> = None;
            for expected in chain["fires"].as_array().expect("fires") {
                let fire = trigger.next_fire(previous, previous.unwrap_or(now));
                assert_eq!(
                    fire.map(iso).as_deref(),
                    expected.as_str(),
                    "{given:?} from {now:?}"
                );
                checked += 1;
                let Some(fire) = fire else { break };
                previous = Some(fire);
            }
        }
        for late in case["late"].as_array().expect("late") {
            let previous = instant(late["previous"].as_str().expect("previous"));
            let now = instant(late["now"].as_str().expect("now"));
            let fire = trigger.next_fire(Some(previous), now);
            assert_eq!(
                fire.map(iso).as_deref(),
                late["fire"].as_str(),
                "{given:?} late"
            );
        }
    }
    assert!(checked > 1000);
}

/// What `TimeScheduler.set_holidays(payload, year=year)` keeps, from a
/// fresh scheduler whose clock reads 2026.
fn scheduler_state(
    payload: &Value,
    year: Option<&str>,
) -> (
    Vec<String>,
    Vec<SchedulerDay>,
    BTreeMap<String, Vec<String>>,
) {
    let rows = normalise(payload).expect("rows");
    let days = scheduler_days(&rows).expect("days");
    let values = holiday_dates(payload, "NSE").expect("holidays");
    let mut holidays: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for value in &values {
        holidays
            .entry(value[..4].to_owned())
            .or_default()
            .push(value.clone());
    }
    if values.is_empty() {
        holidays.insert(year.unwrap_or("2026").to_owned(), Vec::new());
    } else if let Some(year) = year
        && !holidays.contains_key(year)
    {
        holidays.insert(year.to_owned(), Vec::new());
    }
    (values, days, holidays)
}

/// `TimeScheduler.session_calendar()`, built the way the binding builds it.
fn session_calendar(days: &[SchedulerDay], holidays: &BTreeMap<String, Vec<String>>) -> Calendar {
    let mut calendar = Calendar::default();
    for day in days {
        calendar.note_day(day.date);
        for code in &day.closed {
            if code == "*" {
                calendar.close_all(day.date);
            } else if let Ok(venue) = Venue::from_code(code) {
                calendar.close(day.date, venue);
            }
        }
        for session in &day.sessions {
            if let Ok(venue) = Venue::from_code(&session.exchange) {
                let whole =
                    |t: Time| Time::from_hms(t.hour(), t.minute(), t.second()).expect("time");
                let symbols: Vec<&str> = session.symbols.iter().map(String::as_str).collect();
                calendar.open_session(
                    day.date,
                    venue,
                    whole(session.start),
                    whole(session.end),
                    &symbols,
                );
            }
        }
    }
    let all: BTreeSet<&String> = holidays.values().flatten().collect();
    for on in all {
        calendar.add_holiday(
            Date::parse(on, format_description!("[year]-[month]-[day]")).expect("date"),
        );
    }
    calendar
}

fn calendars() -> BTreeMap<String, Calendar> {
    let file = load("gate");
    file["calendars"]
        .as_object()
        .expect("calendars")
        .iter()
        .map(|(name, spec)| {
            let (days, mut holidays) = match spec["payload"].as_str() {
                Some(text) => {
                    let payload: Value = serde_json::from_str(text).expect("payload");
                    let (_, days, holidays) = scheduler_state(&payload, Some("2026"));
                    (days, holidays)
                }
                None => (Vec::new(), BTreeMap::new()),
            };
            for (year, dates) in spec["holidays"].as_object().expect("holidays") {
                holidays.insert(
                    year.clone(),
                    dates
                        .as_array()
                        .expect("dates")
                        .iter()
                        .map(|d| d.as_str().expect("date").to_owned())
                        .collect(),
                );
            }
            (name.clone(), session_calendar(&days, &holidays))
        })
        .collect()
}

fn weekday_name(on: Date) -> &'static str {
    match on.weekday() {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    }
}

fn hms(time: Time) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        time.hour(),
        time.minute(),
        time.second()
    )
}

/// The scheduler's `last_skipped_reason`.
fn reason(skip: GateSkip, exchange: &str, at: IstDateTime) -> String {
    match skip {
        GateSkip::UnknownExchange => format!("unknown exchange '{exchange}'"),
        GateSkip::Weekend { date } => format!("weekend ({})", weekday_name(date)),
        GateSkip::Holiday { date } => format!("market holiday on {date}"),
        GateSkip::OutsideHours { open, close } => format!(
            "outside market hours for {exchange} ({}-{} IST), current={}",
            hms(open),
            hms(close),
            hms(at.time())
        ),
    }
}

#[test]
fn cron_gate() {
    let calendars = calendars();
    let file = load("gate");
    let cases = file["cases"].as_array().expect("cases");
    assert!(cases.len() > 2000);
    for case in cases {
        let calendar = &calendars[case["calendar"].as_str().expect("calendar")];
        let exchange = case["exchange"].as_str().expect("exchange");
        let symbol = case["symbol"].as_str();
        let at = instant(case["at"].as_str().expect("at"));
        let answer = match gate(calendar, exchange, symbol, at) {
            Ok(()) => json!({"fired": true, "reason": ""}),
            Err(skip) => json!({"fired": false, "reason": reason(skip, exchange, at)}),
        };
        assert_eq!(answer, case["python"], "{case}");
    }
}

#[test]
fn first_fire_the_gate_lets_through() {
    let calendars = calendars();
    let cases = load("gated");
    for case in cases.as_array().expect("cases") {
        let calendar = &calendars[case["calendar"].as_str().expect("calendar")];
        let parts = parse_standard(case["expr"].as_str().expect("expr")).expect("expr");
        let trigger = trigger(&parts).expect("trigger");
        let limit = usize::try_from(case["limit"].as_u64().expect("limit")).expect("limit");
        let fire = next_gated_fire(
            &trigger,
            calendar,
            case["exchange"].as_str().expect("exchange"),
            case["symbol"].as_str(),
            instant(case["now"].as_str().expect("now")),
            limit,
        );
        assert_eq!(fire.map(iso).as_deref(), case["python"].as_str(), "{case}");
    }
}

fn day_value(day: &SchedulerDay) -> Value {
    json!({
        "date": day.date.to_string(),
        "closed": day.closed.iter().collect::<Vec<_>>(),
        "sessions": day.sessions.iter().map(|s| json!([
            s.exchange, clock(s.start), clock(s.end), s.symbols
        ])).collect::<Vec<_>>(),
    })
}

#[test]
fn market_calendar_payloads() {
    let cases = load("calendar");
    for case in cases.as_array().expect("cases") {
        let payload = &case["payload"];
        for (year, expected) in case["authoritative"].as_object().expect("years") {
            let year = year.parse::<i64>().ok();
            assert_eq!(
                Value::from(is_authoritative(payload, year).expect("reads")),
                *expected,
                "{payload} {year:?}"
            );
        }
        let rows: Vec<Value> = normalise(payload)
            .expect("rows")
            .iter()
            .map(CalendarRow::to_value)
            .collect();
        assert_eq!(Value::from(rows), case["rows"], "{payload}");
        for pair in case["holidays"].as_array().expect("holidays") {
            let exchange = match pair[0].as_str() {
                Some(text) if !text.is_empty() => text,
                _ => "NSE",
            };
            let dates = holiday_dates(payload, exchange).expect("dates");
            assert_eq!(Value::from(dates), pair[1], "{payload} {exchange:?}");
        }
        for (year, expected) in case["scheduler"].as_object().expect("scheduler") {
            let year = (year != "None").then_some(year.as_str());
            let (values, days, holidays) = scheduler_state(payload, year);
            let answer = json!({
                "values": values,
                "days": days.iter().map(day_value).collect::<Vec<_>>(),
                "holidays": holidays,
            });
            assert_eq!(answer, *expected, "{payload} {year:?}");
        }
    }
}

#[test]
fn cron_manager_jobs() {
    let file = load("jobs");
    let mut builtin = Map::new();
    for (name, trigger) in BUILTIN_JOBS {
        let spec = match *trigger {
            JobTrigger::Cron {
                hour,
                minute,
                weekdays_only,
            } => {
                let mut args = Map::new();
                args.insert("hour".into(), hour.into());
                args.insert("minute".into(), minute.into());
                if weekdays_only {
                    args.insert("day_of_week".into(), "mon-fri".into());
                }
                args.insert("timezone".into(), "Asia/Kolkata".into());
                json!({"trigger_type": "cron", "trigger_args": args})
            }
            JobTrigger::Interval { minutes } => {
                json!({"trigger_type": "interval", "trigger_args": {"minutes": minutes}})
            }
        };
        builtin.insert((*name).to_owned(), spec);
    }
    assert_eq!(Value::Object(builtin), file["builtin"]);
    for case in file["market_holiday"].as_array().expect("cases") {
        let on = Date::parse(
            case["date"].as_str().expect("date"),
            format_description!("[year]-[month]-[day]"),
        )
        .expect("date");
        let holidays: Vec<&str> = case["holidays"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| d.as_str().expect("date"))
            .collect();
        assert_eq!(
            Value::from(market_closed(on, holidays)),
            case["python"],
            "{case}"
        );
    }
    for case in file["fail_closed_year"].as_array().expect("cases") {
        let year = i32::try_from(case["year"].as_i64().expect("year")).expect("year");
        let answer = match fail_closed_year(year) {
            Some(days) => json!({
                "count": days.len(),
                "first": days[0].to_string(),
                "last": days[days.len() - 1].to_string(),
            }),
            None => json!({
                "error": "ValueError",
                "message": "calendar year must be between 2020 and 2050",
            }),
        };
        assert_eq!(answer, case["python"], "{case}");
    }
}
