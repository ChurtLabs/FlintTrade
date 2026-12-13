//! Replays the golden vectors recorded from the Python copies before the
//! cutover. The Python copies and their recorder are gone; the vectors stay
//! as committed.
//!
//! Each vector expects its `rust` answer where it has one (a difference listed
//! in the known-failures register in docs/RUST.md) and its `python` answer
//! otherwise.

use std::path::Path;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, OptionKind};
use flinttrade_core::instrument::contracts::{
    ContractLot, ContractRow, contract_lot_size, last_listed_lot, near_month_lot_size,
    reconcile_contracts,
};
use flinttrade_core::instrument::expiry::{
    ExpiryFormat, format_day_month_year, month_abbreviation, parse_expiry,
};
use flinttrade_core::instrument::index::{INDICES, resolve_index};
use flinttrade_core::instrument::symbol::{
    classify_symbol, format_future_symbol, format_option_symbol, normalise_symbol,
    parse_canonical_future, parse_canonical_option,
};
use flinttrade_core::instrument::{InstrumentError, Segment};
use serde_json::{Value, json};
use time::Date;
use time::format_description::well_known::Iso8601;

const REGISTER: &[&str] = &[
    "canonical-impossible-contracts",
    "canonical-month-in-name",
    "hyphenated-underlyings",
    "index-names",
    "segments",
];

fn load(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/instrument")
        .join(format!("{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).expect("read vectors")).expect("json")
}

fn expected(vector: &Value) -> &Value {
    if let Some(register) = vector.get("register") {
        assert!(
            REGISTER.contains(&register.as_str().expect("register")),
            "unknown register row {register}"
        );
        &vector["rust"]
    } else {
        &vector["python"]
    }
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
        let want = expected(vector);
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
            expected(vector).as_str().expect("answer"),
            "{input:?}"
        );
    }
    let python: Vec<&str> = file["index_underlyings"]
        .as_array()
        .expect("list")
        .iter()
        .map(|code| code.as_str().expect("code"))
        .collect();
    let rust: Vec<&str> = INDICES.iter().map(|entry| entry.code).collect();
    assert_eq!(
        rust, python,
        "the index table's codes are today's INDEX_UNDERLYINGS"
    );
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
            vector["python"].as_str(),
            "{input:?} {formats:?}"
        );
    }
    for vector in file["format"].as_array().expect("format") {
        let date = day(vector["date"].as_str().expect("date"));
        assert_eq!(
            format_day_month_year(date),
            vector["python"].as_str().expect("text")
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
        assert_eq!(got, vector["python"].as_str().expect("symbol"));
    }
    for vector in file["futures"].as_array().expect("futures") {
        let got = format_future_symbol(
            vector["underlying"].as_str().expect("underlying"),
            vector["expiry"].as_str().expect("expiry"),
        );
        assert_eq!(got, vector["python"].as_str().expect("symbol"));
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
        assert_eq!(got, expected(vector).as_str(), "{input:?}");
    }
}

fn rows(vector: &Value) -> Vec<ContractRow> {
    vector["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| ContractRow {
            security_id: row["security_id"].as_str().expect("id").to_owned(),
            underlying: row["underlying"].as_str().expect("underlying").to_owned(),
            expiry: row["expiry"].as_str().map(day),
            lot_size: row["lot_size"].as_u64().expect("lot"),
            class: row["class"].as_str().expect("class").to_owned(),
        })
        .collect()
}

fn contract_json(contract: &ContractLot) -> Value {
    json!({
        "security_ids": contract.security_ids,
        "underlying": contract.underlying,
        "expiry": contract.expiry.map(iso),
        "lot_size": contract.lot_size,
        "class": contract.class,
    })
}

#[test]
fn lot_sizes_as_recorded() {
    let file = load("lots");
    for vector in file["vectors"].as_array().expect("vectors") {
        let name = vector["name"].as_str().expect("name");
        let python = &vector["python"];
        let result = reconcile_contracts(&rows(vector));
        if let Some(conflict) = python.get("conflict") {
            let Err(InstrumentError::LotConflict { underlying, expiry }) = result else {
                panic!("{name}: expected a conflict, got {result:?}");
            };
            assert_eq!(
                underlying,
                conflict["underlying"].as_str().expect("underlying")
            );
            assert_eq!(
                expiry.map(iso).as_deref(),
                conflict["expiry"].as_str(),
                "{name}"
            );
            continue;
        }
        let contracts = result.expect("contracts");
        let got: Vec<Value> = contracts.iter().map(contract_json).collect();
        assert_eq!(Value::from(got), python["contracts"], "{name}");
        for lookup in python["lookups"].as_array().expect("lookups") {
            let as_of = day(lookup["as_of"].as_str().expect("as_of"));
            for (token, want) in lookup["contract_lot_size"].as_object().expect("ids") {
                assert_eq!(
                    contract_lot_size(&contracts, token, as_of),
                    want.as_u64(),
                    "{name} {token:?} {as_of}"
                );
            }
            for (underlying, want) in lookup["near_month_lot_size"].as_object().expect("near") {
                assert_eq!(
                    near_month_lot_size(&contracts, underlying, as_of),
                    want.as_u64(),
                    "{name} {underlying} {as_of}"
                );
            }
            for (underlying, want) in lookup["last_listed_lot"].as_object().expect("last") {
                let got = last_listed_lot(&contracts, underlying, as_of)
                    .map(|(lot, expiry)| json!([lot, month_abbreviation(expiry.month())]));
                let want = want
                    .as_array()
                    .map(|pair| json!([pair[0], pair[1].as_str().expect("month").to_uppercase()]));
                assert_eq!(got, want, "{name} {underlying} {as_of}");
            }
        }
    }
}
