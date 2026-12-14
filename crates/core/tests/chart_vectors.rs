//! Replays the chart and link-bus golden vectors.
//!
//! `scripts/record_core_vectors/chart.py` built these payloads from today's
//! Python routes and models and from the terminal's TypeScript. Each Rust
//! contract must read them and write them back value-equal: numbers compare
//! by value, so `24000.0` from Python equals `24000` from Rust.

use std::path::Path;

use flinttrade_core::Decimal;
use flinttrade_core::chart::bar::{Bar, IndicatorBar, validate_indicator_bars, validate_series};
use flinttrade_core::chart::drawing::{self, DrawingKind, DrawingSet};
use flinttrade_core::chart::indicator::{
    ComputeRequest, ComputeResponse, IndicatorErrorCode, PlotStyle, validate_response,
};
use flinttrade_core::chart::layout::{Preferences, ViewState};
use flinttrade_core::chart::oi::{OiLean, OiProfile, overlay_bar};
use flinttrade_core::codes::Exchange;
use flinttrade_core::contract::{self, Fault};
use flinttrade_core::link::{self, Channel, Context, InstrumentContext, Intent};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

fn load(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/chart")
        .join(format!("{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).expect("read vector")).expect("parse")
}

/// JSON equality with numbers compared by value.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

fn assert_same(got: &Value, want: &Value, what: &str) {
    assert!(same(got, want), "{what}:\n got  {got}\n want {want}");
}

/// Reads `payload` as `T`, writes it back and checks it is value-equal.
fn round_trip<T: DeserializeOwned + Serialize>(payload: &Value, what: &str) -> T {
    let text = payload.to_string();
    let parsed: T = contract::parse(&text).unwrap_or_else(|e| panic!("{what}: {e}"));
    let back: Value = serde_json::from_str(&contract::to_json(&parsed)).expect("json");
    assert_same(&back, payload, what);
    parsed
}

#[test]
fn bars_round_trip_and_validate() {
    for case in load("bars").as_array().expect("cases") {
        let name = case["name"].as_str().expect("name");
        match case["contract"].as_str().expect("contract") {
            "bars" => {
                let bars: Vec<Bar> = round_trip(&case["payload"], name);
                validate_series(&bars).expect(name);
            }
            "indicator_bars" => {
                let bars: Vec<IndicatorBar> = round_trip(&case["payload"], name);
                validate_indicator_bars(&bars).expect(name);
            }
            other => panic!("unknown contract {other}"),
        }
    }
}

#[test]
fn indicator_requests_and_answers_round_trip() {
    for case in load("indicators").as_array().expect("cases") {
        let name = case["name"].as_str().expect("name");
        let request: ComputeRequest = round_trip(&case["request"], name);
        let response: ComputeResponse = round_trip(&case["response"], name);
        validate_response(&request, &response).expect(name);
        assert_eq!(response.len(), request.indicators.len(), "{name}");
        if let Some(output) = response.get("not_an_indicator") {
            assert_eq!(
                output.error_code(),
                Some(IndicatorErrorCode::UnknownIndicator)
            );
        }
        if let Some(output) = response.get("bollinger_bands_5") {
            let styles: Vec<_> = output.plots().iter().map(|p| p.style).collect();
            assert!(
                styles.contains(&PlotStyle::BandUpper) && styles.contains(&PlotStyle::BandLower)
            );
        }
        if let Some(output) = response.get("squeeze_momentum")
            && output.error_code().is_none()
        {
            let styles: Vec<_> = output.plots().iter().map(|p| p.style).collect();
            assert_eq!(styles, vec![PlotStyle::Histogram, PlotStyle::Flags]);
        }
        if name == "short_history" {
            assert_eq!(
                response["macd"].error_code(),
                Some(IndicatorErrorCode::CalculationFailed)
            );
        }
    }
}

const OI_KEYS: &[&str] = &[
    "underlying",
    "expiry",
    "spot_price",
    "atm_strike",
    "max_pain_strike",
    "strikes",
    "total_ce_oi",
    "total_pe_oi",
    "pcr",
];

#[test]
fn the_oi_overlay_contract_round_trips() {
    for case in load("oi").as_array().expect("cases") {
        let name = case["name"].as_str().expect("name");
        let payload = &case["payload"];
        let projected: serde_json::Map<String, Value> = OI_KEYS
            .iter()
            .map(|&key| (key.to_owned(), payload[key].clone()))
            .collect();
        let profile: OiProfile = round_trip(&Value::Object(projected), name);
        profile.validate().expect(name);
        if let Some(candles) = payload.get("futures_ohlcv") {
            let bars: Vec<Bar> = round_trip(candles, name);
            validate_series(&bars).expect(name);
        }
    }
}

#[test]
fn the_oi_overlay_bar_matches_the_terminal() {
    for case in load("oi_bars").as_array().expect("cases") {
        let input = &case["input"];
        let number = |key: &str| Decimal::from(input[key].as_i64().expect("number"));
        let bar = overlay_bar(
            input["latestTime"].as_i64().expect("time"),
            number("totalCeOi"),
            number("totalPeOi"),
        );
        let want = &case["terminal"];
        match bar {
            None => assert!(want.is_null(), "{case}"),
            Some(bar) => {
                assert_eq!(Some(bar.time), want["time"].as_i64());
                let value = want["value"].as_f64().expect("value");
                assert!(
                    (bar.value - value).abs() <= 1e-9 * value.abs().max(1.0),
                    "{case}"
                );
                let colour = want["color"].as_str().expect("colour");
                let lean = if colour.starts_with("rgba(239,68,68") {
                    OiLean::CallHeavy
                } else {
                    OiLean::PutHeavy
                };
                assert_eq!(bar.lean, lean, "{case}");
            }
        }
    }
}

#[test]
fn saved_preferences_round_trip() {
    for case in load("preferences").as_array().expect("cases") {
        let _: Preferences = round_trip(&case["payload"], case["name"].as_str().expect("name"));
    }
}

#[test]
fn stored_drawings_normalise_as_the_terminal_reads_them() {
    for case in load("drawings").as_array().expect("cases") {
        let name = case["name"].as_str().expect("name");
        let stored = case["stored"].as_str().expect("stored");
        let want = if case.get("differs").is_some() {
            &case["rust"]
        } else {
            &case["terminal"]
        };
        let out = drawing::normalise(stored);
        let got: Value = serde_json::from_str(&contract::to_json(&out.set)).expect("json");
        assert_same(&got, want, name);
        // What the terminal writes back reads strictly and round-trips,
        // except where the register says the Rust contract is stricter.
        if case.get("differs").is_none() {
            let set: DrawingSet = round_trip(&case["terminal"], name);
            drawing::validate_set(&set).expect(name);
        }
    }
}

#[test]
fn normalise_reports_what_it_drops() {
    let cases = load("drawings");
    let unreadable = cases
        .as_array()
        .expect("cases")
        .iter()
        .find(|c| c["name"] == "unreadable_drawings_dropped")
        .expect("case");
    let out = drawing::normalise(unreadable["stored"].as_str().expect("stored"));
    let faults: Vec<Fault> = out.dropped.iter().map(|&(_, fault)| fault).collect();
    assert_eq!(
        faults,
        vec![
            Fault::UnknownDrawingKind,
            Fault::EmptyId,
            Fault::InvalidShape,
            Fault::PointCount,
            Fault::PointCount,
            Fault::InvalidShape,
            Fault::InvalidShape,
        ]
    );
}

#[test]
fn every_kind_reads_strictly_and_validates() {
    let cases = load("drawings");
    let every = cases
        .as_array()
        .expect("cases")
        .iter()
        .find(|c| c["name"] == "envelope_every_kind")
        .expect("case");
    let set = drawing::parse_set(every["stored"].as_str().expect("stored")).expect("parse");
    let kinds: std::collections::BTreeSet<_> = set.drawings.iter().map(|d| d.kind()).collect();
    assert_eq!(kinds.len(), DrawingKind::ALL.len(), "every kind is covered");
    drawing::validate_set(&set).expect("valid");
}

#[test]
fn default_styles_match_the_terminal() {
    for case in load("default_styles").as_array().expect("cases") {
        let kind = DrawingKind::from_code(case["kind"].as_str().expect("kind")).expect("known");
        let got = serde_json::to_value(kind.default_style()).expect("json");
        assert_same(&got, &case["style"], kind.code());
    }
}

#[test]
fn saved_views_round_trip() {
    for case in load("view_states").as_array().expect("cases") {
        let name = case["name"].as_str().expect("name");
        let view: ViewState = round_trip(&case["stored"], name);
        match case.get("differs") {
            None => {
                view.validate().expect(name);
                assert_same(&case["terminal"], &case["stored"], name);
            }
            Some(_) => {
                let fault = view.validate().expect_err(name).fault;
                assert_eq!(Some(fault.code()), case["rust"].as_str(), "{name}");
            }
        }
    }
}

#[test]
fn link_channels_and_intents_match_the_terminal() {
    let link = load("link");
    let channels = link["channels"].as_array().expect("channels");
    assert_eq!(channels.len(), Channel::ALL.len());
    for (channel, want) in Channel::ALL.iter().zip(channels) {
        assert_eq!(Some(channel.code()), want["id"].as_str());
        assert_eq!(
            Some(channel.rgb().to_hex().as_str()),
            want["colour"].as_str()
        );
    }
    assert_eq!(
        Some(Channel::DEFAULT.code()),
        link["default_channel"].as_str()
    );
    let intents = link["intents"].as_array().expect("intents");
    assert_eq!(intents.len(), Intent::ALL.len());
    for (intent, want) in Intent::ALL.iter().zip(intents) {
        assert_eq!(Some(intent.code()), want["intent"].as_str());
        assert_eq!(Some(intent.target().code()), want["target"].as_str());
    }
}

#[test]
fn instrument_contexts_match_the_terminal() {
    let link = load("link");
    for case in link["instrument_contexts"].as_array().expect("cases") {
        let symbol = case["instrument"]["symbol"].as_str().expect("symbol");
        let exchange =
            Exchange::from_code(case["instrument"]["exchange"].as_str().expect("exchange"))
                .expect("known");
        let built = serde_json::to_value(link::instrument_context(symbol, exchange)).expect("json");
        assert_same(&built, &case["context"], symbol);
        let _: InstrumentContext = round_trip(&case["context"], symbol);
    }
    for case in link["instruments_from_contexts"].as_array().expect("cases") {
        let got = link::instrument_from_context(&case["context"]);
        match &case["instrument"] {
            Value::Null => assert!(got.is_err(), "{case}"),
            want => {
                let (symbol, exchange) = got.expect("instrument");
                assert_eq!(Some(symbol.as_str()), want["symbol"].as_str());
                assert_eq!(Some(exchange.code()), want["exchange"].as_str());
            }
        }
    }
    for position in link["positions"].as_array().expect("positions") {
        let context: Context = round_trip(position, "position");
        context.instrument().validate().expect("instrument");
    }
}
