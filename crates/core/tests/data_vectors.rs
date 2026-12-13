//! Replays the market-data filter vectors, recorded from the Python copies
//! before the callers moved to these rules (the recorder went with the
//! copies), against `flinttrade_core::data`.
//!
//! Each vector carries `expect`, the Rust answer. Where it differs from a
//! Python copy on purpose, the vector names the register row in
//! `docs/RUST.md` under `differs`.

use std::path::Path;
use std::str::FromStr;

use flinttrade_core::Decimal;
use flinttrade_core::data::bar::{Bar, BarFault, check_ascending, check_bar};
use flinttrade_core::data::fresh::{AgeFault, check_bar_ready, check_live, check_tick};
use flinttrade_core::data::time::{
    BarInterval, TimeFault, bar_end, bar_open, from_unix_micros, instant_from_epoch, parse_instant,
    unix_micros,
};
use flinttrade_core::instrument::PriceSign;
use flinttrade_core::ist::IstDateTime;
use serde_json::Value;
use time::macros::time;

fn vectors(name: &str) -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/data")
        .join(format!("{name}.json"));
    let text = std::fs::read_to_string(&path).expect("read vectors");
    let rows: Vec<Value> = serde_json::from_str(&text).expect("parse vectors");
    assert!(!rows.is_empty(), "{name} has no vectors");
    rows
}

fn instant(value: &Value) -> IstDateTime {
    from_unix_micros(value.as_i64().expect("micros")).expect("in range")
}

fn optional_instant(value: &Value) -> Option<IstDateTime> {
    (!value.is_null()).then(|| instant(value))
}

fn answer<E: Copy>(result: Result<(), E>, code: fn(E) -> &'static str) -> &'static str {
    result.err().map_or("ok", code)
}

/// A decimal from the vector, or `None` when it stands for NaN or infinity.
fn decimal(value: &Value) -> Option<Decimal> {
    Decimal::from_str(value.as_str().expect("decimal text")).ok()
}

fn bar_answer(row: &Value) -> &'static str {
    let bar = &row["bar"];
    let field = |key: &str| (!bar[key].is_null()).then(|| decimal(&bar[key]));
    let prices = [field("open"), field("high"), field("low"), field("close")];
    let (volume, oi) = (field("volume"), field("oi"));
    if prices
        .iter()
        .chain([&volume, &oi])
        .any(|value| matches!(value, Some(None)))
    {
        return BarFault::NotFinite.code();
    }
    let price = |index: usize| prices[index].flatten().expect("price present");
    let bar = Bar {
        open: price(0),
        high: price(1),
        low: price(2),
        close: price(3),
        volume: volume.flatten(),
        oi: oi.flatten(),
    };
    // The vectors name no instrument, so they are checked as one whose
    // prices are positive (anything but a commodity future).
    answer(check_bar(&bar, PriceSign::Positive), BarFault::code)
}

#[test]
fn bars() {
    for row in vectors("bars") {
        assert_eq!(bar_answer(&row), row["expect"], "{}", row["name"]);
    }
}

#[test]
fn bar_order() {
    for row in vectors("sequence") {
        let result = check_ascending(instant(&row["previous"]), instant(&row["current"]));
        assert_eq!(
            answer(result, |fault| fault.code()),
            row["expect"],
            "{}",
            row["name"]
        );
    }
}

#[test]
fn instants() {
    for row in vectors("instants") {
        let text = row["input"].as_str().expect("input");
        let result = parse_instant(text);
        if row["kind"] == "epoch" {
            // A number the Python passed as a float or int reads the same as
            // its text, and through the decimal reader.
            if let Ok(epoch) = Decimal::from_str(text) {
                assert_eq!(instant_from_epoch(epoch), result, "{text}");
            }
        }
        match &row["expect"] {
            Value::String(code) => {
                assert_eq!(
                    result.map(unix_micros).map_err(TimeFault::code),
                    Err(code.as_str()),
                    "{text}"
                );
            }
            expected => assert_eq!(
                result.map(unix_micros),
                Ok(expected.as_i64().unwrap()),
                "{text}"
            ),
        }
    }
}

#[test]
fn ticks() {
    for row in vectors("ticks") {
        let result = check_tick(
            optional_instant(&row["exchange"]),
            instant(&row["received"]),
        );
        assert_eq!(answer(result, AgeFault::code), row["expect"], "{row}");
    }
}

#[test]
fn live() {
    for row in vectors("live") {
        let result = check_live(optional_instant(&row["last"]), instant(&row["now"]));
        assert_eq!(answer(result, AgeFault::code), row["expect"], "{row}");
    }
}

#[test]
fn bar_ready() {
    for row in vectors("bar_ready") {
        let interval =
            BarInterval::from_seconds(u32::try_from(row["interval"].as_u64().unwrap()).unwrap())
                .unwrap();
        let open = instant(&row["open"]);
        let end = bar_end(
            open,
            interval,
            time!(09:15),
            Some(instant(&row["session_close"])),
        );
        assert_eq!(unix_micros(end), row["end"].as_i64().unwrap(), "{row}");
        let result = check_bar_ready(open, end, interval, instant(&row["now"]));
        assert_eq!(answer(result, AgeFault::code), row["expect"], "{row}");
    }
}

#[test]
fn grid() {
    for row in vectors("grid") {
        let interval =
            BarInterval::from_seconds(u32::try_from(row["interval"].as_u64().unwrap()).unwrap())
                .unwrap();
        let open = bar_open(instant(&row["at"]), interval, time!(09:15));
        assert_eq!(unix_micros(open), row["expect"].as_i64().unwrap(), "{row}");
    }
}

#[test]
fn daily_labels() {
    for row in vectors("daily") {
        let open = bar_open(instant(&row["at"]), BarInterval::DAY, time!(09:15));
        assert_eq!(unix_micros(open), row["expect"].as_i64().unwrap(), "{row}");
    }
}

#[test]
fn every_difference_names_a_register_row() {
    let register =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/RUST.md"))
            .expect("read docs/RUST.md");
    for name in ["bars", "instants", "live", "bar_ready", "grid", "daily"] {
        for row in vectors(name) {
            let key = row["differs"].as_str().expect("differs");
            if !key.is_empty() {
                assert!(
                    register.contains(&format!("`{key}`")),
                    "{name}: register has no row for {key}"
                );
            }
        }
    }
}
