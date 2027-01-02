//! Chart drawings and window links against the cases in `vectors/chart/`.

use std::path::Path;

use flinttrade_core::chart::drawing::{self, DrawingKind, DrawingSet};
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
fn stored_drawings_normalise_as_recorded() {
    for case in load("drawings").as_array().expect("cases") {
        let name = case["name"].as_str().expect("name");
        let stored = case["stored"].as_str().expect("stored");
        let want = &case["want"];
        let out = drawing::normalise(stored);
        let got: Value = serde_json::from_str(&contract::to_json(&out.set)).expect("json");
        assert_same(&got, want, name);
        if case.get("differs").is_none() {
            let set: DrawingSet = round_trip(want, name);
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
fn default_styles_match() {
    for case in load("default_styles").as_array().expect("cases") {
        let kind = DrawingKind::from_code(case["kind"].as_str().expect("kind")).expect("known");
        let got = serde_json::to_value(kind.default_style()).expect("json");
        assert_same(&got, &case["style"], kind.code());
    }
}

#[test]
fn link_channels_and_intents_match() {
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
fn instrument_contexts_match() {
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
