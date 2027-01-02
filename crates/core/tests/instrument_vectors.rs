//! Instrument names, expiries and segments against the cases in
//! `vectors/instrument/`.

use std::path::Path;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, OptionKind};
use flinttrade_core::instrument::Segment;
use flinttrade_core::instrument::expiry::{ExpiryFormat, format_day_month_year, parse_expiry};
use flinttrade_core::instrument::index::{INDICES, resolve_index};
use flinttrade_core::instrument::symbol::{
    classify_symbol, format_future_symbol, format_option_symbol, normalise_symbol,
    parse_canonical_future, parse_canonical_option,
};
use serde_json::{Value, json};
use time::Date;
use time::format_description::well_known::Iso8601;

fn load(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/instrument")
        .join(format!("{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).expect("read vectors")).expect("json")
}

fn day(text: &str) -> Date {
    Date::parse(text, &Iso8601::DATE).expect("iso date")
}

fn iso(date: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    )
}

#[test]
fn symbols_read_as_recorded() {
    let file = load("symbols");
    let vectors = file["vectors"].as_array().expect("vectors");
    assert!(vectors.len() > 60);
    for vector in vectors {
        let symbol = vector["symbol"].as_str().expect("symbol");
        let want = &vector["want"];
        let option = parse_canonical_option(symbol).map(|parsed| {
            json!({
                "underlying": parsed.underlying,
                "expiry": parsed.expiry_token,
                "strike": parsed.strike.expect("strike").to_string(),
                "kind": parsed.kind.code(),
            })
        });
        let future = parse_canonical_future(symbol)
            .map(|parsed| json!({"underlying": parsed.underlying, "expiry": parsed.expiry_token}));
        assert_eq!(
            option.unwrap_or(Value::Null),
            want["option"],
            "option {symbol:?}"
        );
        assert_eq!(
            future.unwrap_or(Value::Null),
            want["future"],
            "future {symbol:?}"
        );
        assert_eq!(
            classify_symbol(symbol).code(),
            want["class"],
            "class {symbol:?}"
        );
    }
}

#[test]
fn normalising_and_index_names() {
    let file = load("normalise");
    for vector in file["vectors"].as_array().expect("vectors") {
        let input = vector["input"].as_str().expect("input");
        assert_eq!(
            normalise_symbol(input),
            vector["want"].as_str().expect("answer"),
            "{input:?}"
        );
    }
    let want: Vec<&str> = file["index_underlyings"]
        .as_array()
        .expect("list")
        .iter()
        .map(|code| code.as_str().expect("code"))
        .collect();
    let got: Vec<&str> = INDICES.iter().map(|entry| entry.code).collect();
    assert_eq!(got, want);
    for alias in file["aliases"].as_array().expect("aliases") {
        let name = alias["name"].as_str().expect("name");
        assert_eq!(
            resolve_index(name).map(|entry| entry.code),
            alias["code"].as_str(),
            "{name}"
        );
    }
}

#[test]
fn expiries_read_as_recorded() {
    let file = load("expiry");
    for vector in file["vectors"].as_array().expect("vectors") {
        let input = vector["input"].as_str().expect("input");
        let formats: Vec<ExpiryFormat> = vector["formats"]
            .as_array()
            .expect("formats")
            .iter()
            .map(|code| ExpiryFormat::from_code(code.as_str().expect("code")).expect("format"))
            .collect();
        let got = parse_expiry(input, &formats).ok().map(iso);
        assert_eq!(
            got.as_deref(),
            vector["want"].as_str(),
            "{input:?} {formats:?}"
        );
    }
    for vector in file["format"].as_array().expect("format") {
        let date = day(vector["date"].as_str().expect("date"));
        assert_eq!(
            format_day_month_year(date),
            vector["want"].as_str().expect("text")
        );
    }
}

#[test]
fn symbols_are_written_as_recorded() {
    let file = load("format");
    for vector in file["options"].as_array().expect("options") {
        let strike: Decimal = vector["strike"]
            .as_str()
            .expect("strike")
            .parse()
            .expect("decimal");
        let kind = OptionKind::from_code(&vector["kind"].as_str().expect("kind").to_uppercase())
            .expect("kind");
        let got = format_option_symbol(
            vector["underlying"].as_str().expect("underlying"),
            vector["expiry"].as_str().expect("expiry"),
            strike,
            kind,
        );
        assert_eq!(got, vector["want"].as_str().expect("symbol"));
    }
    for vector in file["futures"].as_array().expect("futures") {
        let got = format_future_symbol(
            vector["underlying"].as_str().expect("underlying"),
            vector["expiry"].as_str().expect("expiry"),
        );
        assert_eq!(got, vector["want"].as_str().expect("symbol"));
    }
}

#[test]
fn segments_as_recorded() {
    let file = load("segments");
    for vector in file["vectors"].as_array().expect("vectors") {
        let input = vector["input"].as_str().expect("input");
        let got = Exchange::from_code(&input.trim().to_uppercase())
            .ok()
            .and_then(Segment::of)
            .map(Segment::code);
        assert_eq!(got, vector["want"].as_str(), "{input:?}");
    }
}
