//! Replays the golden vectors recorded from the Python historical-data
//! package before the cut-over (`scripts/record_core_vectors/historical.py`,
//! run at commit 8ce6261) against `flinttrade_core::history`.
//!
//! Values JSON cannot hold are written `{"$v": kind, ...}`. A case holding a
//! `decimal`, a `datetime`, a dict with keys that are not text or a tuple is
//! left to the Python replay (`packages/core/native/tests/test_native_history.py`),
//! which builds every value again and runs every case through the real
//! bindings; so are the publication's cases, whose inputs the Python
//! contract readers validate first, and the normaliser's text-to-number
//! cases, which need Python's `float()`. A case may carry a `rust` answer and
//! a `register` row where the port deliberately differs.

use std::fmt;
use std::path::Path;
use std::str::FromStr;

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use time::macros::format_description;
use time::{Date, Time};

use flinttrade_core::Decimal;
use flinttrade_core::data::bar::BarFault;
use flinttrade_core::data::time::{BarInterval, instant_from_epoch, parse_instant, unix_micros};
use flinttrade_core::history::aggregate::{Num, PlainBar, aggregate};
use flinttrade_core::history::chunks::{ChunkFault, combine, date_chunks, plan_download};
use flinttrade_core::history::expiry::{
    dated_expiries, futures_symbol, monthly_expiries, nearest_expiry, read_expiry, roll_plan,
    weekly_expiries,
};
use flinttrade_core::history::intervals::{
    canonical_interval, common_intervals, interval_choices, is_intraday,
};
use flinttrade_core::history::normalise::{Host, Item, Note, Options, Stop, normalise};
use flinttrade_core::history::{DateFault, add_days};
use flinttrade_core::ist::IstDateTime;

/// Register rows (docs/RUST.md) a vector may name where Rust differs.
const REGISTER: &[&str] = &["history-chunk-days", "history-weekly-zip"];

fn text(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/historical")
        .join(format!("{name}.json"));
    std::fs::read_to_string(path).expect("read vectors")
}

fn load(name: &str) -> Vec<Value> {
    serde_json::from_str(&text(name)).expect("parse vectors")
}

/// Whether a case's input holds a value only Python can build again (or an
/// int past 64 bits).
fn foreign(case: &Value) -> bool {
    let mut input = case.clone();
    if let Some(object) = input.as_object_mut() {
        object.remove("python");
        object.remove("rust");
    }
    let encoded = input.to_string();
    [
        "\"decimal\"",
        "\"datetime\"",
        "\"dict\"",
        "\"tuple\"",
        "\"int\"",
    ]
    .iter()
    .any(|kind| encoded.contains(&format!("\"$v\":{kind}")))
}

fn date(value: &Value) -> Date {
    Date::parse(
        value.as_str().expect("date"),
        format_description!("[year]-[month]-[day]"),
    )
    .expect("date")
}

fn iso(day: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        day.year(),
        u8::from(day.month()),
        day.day()
    )
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .expect("list")
        .iter()
        .map(|item| item.as_str().expect("text").to_owned())
        .collect()
}

fn raises(value: &Value) -> Option<&str> {
    value.get("raises").and_then(Value::as_str)
}

// ---------------------------------------------------------------------------
// intervals
// ---------------------------------------------------------------------------

#[test]
fn intervals_match_python() {
    let cases = load("intervals");
    assert_eq!(cases.len(), 24);
    for case in cases {
        match case["kind"].as_str() {
            Some("choices") => {
                let minutes: Vec<i64> = case["minutes"]
                    .as_array()
                    .expect("minutes")
                    .iter()
                    .map(|m| m.as_i64().expect("minute"))
                    .collect();
                let calendar = strings(&case["calendar"]);
                let calendar: Vec<&str> = calendar.iter().map(String::as_str).collect();
                assert_eq!(
                    interval_choices(&minutes, &calendar),
                    strings(&case["python"]),
                    "{case}"
                );
            }
            Some("common") => {
                // The broker lookup (strip, lower-case, unknown is empty) stays
                // with the caller.
                let table = case["table"].as_object().expect("table");
                let lists: Vec<Vec<String>> = strings(&case["brokers"])
                    .iter()
                    .map(|broker| {
                        table
                            .get(&broker.trim().to_lowercase())
                            .map(strings)
                            .unwrap_or_default()
                    })
                    .collect();
                assert_eq!(common_intervals(&lists), strings(&case["python"]), "{case}");
            }
            other => panic!("unknown kind {other:?}"),
        }
    }
}

// ---------------------------------------------------------------------------
// downloader
// ---------------------------------------------------------------------------

fn chunk_answer(result: Result<Vec<(Date, Date)>, ChunkFault>) -> Value {
    match result {
        Ok(chunks) => chunks
            .into_iter()
            .map(|(a, b)| serde_json::json!([iso(a), iso(b)]))
            .collect(),
        Err(ChunkFault::NoDays) => serde_json::json!({"raises": "ValueError"}),
        Err(ChunkFault::Date(DateFault::OutOfRange)) => {
            serde_json::json!({"raises": "OverflowError", "message": "date value out of range"})
        }
        Err(ChunkFault::Date(DateFault::TooManyDays(days))) => serde_json::json!({
            "raises": "OverflowError",
            "message": format!("days={days}; must have magnitude <= 999999999"),
        }),
    }
}

/// The Rust answer a case expects: its `rust` answer where the port
/// differs (with a known register row), else Python's.
fn expected(case: &Value) -> &Value {
    match case.get("rust") {
        Some(answer) => {
            let row = case["register"].as_str().expect("register row");
            assert!(REGISTER.contains(&row), "unknown register row {row}");
            answer
        }
        None => &case["python"],
    }
}

#[test]
fn downloader_matches_python() {
    let cases = load("downloader");
    assert_eq!(cases.len(), 54);
    for case in &cases {
        match case["kind"].as_str() {
            Some("interval") => {
                let code = case["interval"].as_str().expect("interval");
                let canonical = canonical_interval(code);
                assert_eq!(canonical, case["python"]["canonical"], "{case}");
                assert_eq!(
                    is_intraday(canonical),
                    case["python"]["intraday"].as_bool().expect("bool"),
                    "{case}"
                );
            }
            Some("chunks") => {
                let answer = chunk_answer(date_chunks(
                    date(&case["start"]),
                    date(&case["end"]),
                    case["days"].as_i64().expect("days"),
                ));
                let want = expected(case);
                match raises(want) {
                    Some(kind) => {
                        assert_eq!(raises(&answer), Some(kind), "{case}");
                        if let Some(message) = want.get("message") {
                            assert_eq!(&answer["message"], message, "{case}");
                        }
                    }
                    None => assert_eq!(&answer, want, "{case}"),
                }
            }
            Some("combine") => {
                let stamps = strings(&case["timestamps"]);
                let kept: Vec<Value> = combine(&stamps).into_iter().map(Value::from).collect();
                assert_eq!(Value::from(kept), case["python"], "{case}");
            }
            Some("download") => {
                let input = &case["input"];
                let plan = plan_download(
                    input["interval"].as_str().expect("interval"),
                    date(&input["start"]),
                    date(&input["end"]),
                    30,
                    365,
                )
                .expect("plan");
                assert_eq!(plan.interval, case["python"]["interval"], "{case}");
                let calls: Vec<Value> = plan
                    .chunks
                    .iter()
                    .map(|(a, b)| {
                        serde_json::json!([
                            input["symbol"],
                            input["exchange"],
                            plan.interval,
                            iso(*a),
                            iso(*b)
                        ])
                    })
                    .collect();
                assert_eq!(Value::from(calls), case["python"]["calls"], "{case}");
                assert_eq!(
                    plan.backwards,
                    !case["python"]["errors"]
                        .as_array()
                        .expect("errors")
                        .is_empty()
                        && plan.chunks.is_empty(),
                    "{case}"
                );
                // Combine what the fake client answered, chunk by chunk.
                let mut bars: Vec<Value> = Vec::new();
                for (a, b) in &plan.chunks {
                    let key = serde_json::json!([input["symbol"], iso(*a), iso(*b)]);
                    let answer = case["answers"]
                        .as_array()
                        .expect("answers")
                        .iter()
                        .find(|answer| answer["key"] == key)
                        .map(|answer| &answer["value"]);
                    if let Some(Value::Array(rows)) = answer {
                        bars.extend(rows.iter().cloned());
                    }
                }
                let stamps: Vec<String> = bars
                    .iter()
                    .map(|bar| bar["timestamp"].as_str().expect("timestamp").to_owned())
                    .collect();
                let kept: Vec<Value> = combine(&stamps)
                    .into_iter()
                    .map(|i| bars[i].clone())
                    .collect();
                assert_eq!(Value::from(kept), case["python"]["bars"], "{case}");
            }
            other => panic!("unknown kind {other:?}"),
        }
    }
}

// ---------------------------------------------------------------------------
// expiry
// ---------------------------------------------------------------------------

#[test]
fn expiry_matches_python() {
    let cases = load("expiry");
    assert_eq!(cases.len(), 66);
    for case in &cases {
        match case["kind"].as_str() {
            Some("parse") => {
                let read = read_expiry(case["value"].as_str().expect("value"));
                match raises(&case["python"]) {
                    Some(_) => assert_eq!(read, None, "{case}"),
                    None => assert_eq!(read.map(iso).as_deref(), case["python"].as_str(), "{case}"),
                }
            }
            Some("info") => info_case(case),
            Some("symbol") => {
                let underlying = case["underlying"].as_str().expect("underlying");
                let expiry = read_expiry(case["value"].as_str().expect("value"));
                assert_eq!(futures_symbol(underlying, expiry), case["python"], "{case}");
            }
            Some("continuous") => continuous_case(case),
            other => panic!("unknown kind {other:?}"),
        }
    }
}

fn info_case(case: &Value) {
    let listed = strings(&case["dates"]);
    let python = &case["python"];
    let dated: Vec<Value> = dated_expiries(&listed)
        .into_iter()
        .map(|(index, day)| serde_json::json!([iso(day), listed[index]]))
        .collect();
    assert_eq!(Value::from(dated.clone()), python["dated"], "{case}");
    for pair in python["nearest"].as_array().expect("nearest") {
        let found = nearest_expiry(&listed, date(&pair[0])).map(|i| listed[i].clone());
        assert_eq!(found.as_deref(), pair[1].as_str(), "{case}");
    }
    let picked = |indices: Vec<usize>| -> Value {
        indices
            .into_iter()
            .map(|i| Value::from(listed[i].clone()))
            .collect()
    };
    let weekly = picked(weekly_expiries(&listed));
    if raises(&python["weekly"]).is_some() {
        // Python's `zip(strict=True)` over a list and its tail raises for two
        // or more expiries (register row history-weekly-zip); the port keeps
        // the documented rule: the first, then each within eight days of the
        // one before.
        let days: Vec<Date> = dated.iter().map(|pair| date(&pair[0])).collect();
        let mut want = vec![dated[0][1].clone()];
        for i in 1..days.len() {
            if (days[i] - days[i - 1]).whole_days() <= 8 {
                want.push(dated[i][1].clone());
            }
        }
        assert_eq!(weekly, Value::from(want), "{case}");
    } else {
        assert_eq!(weekly, python["weekly"], "{case}");
    }
    assert_eq!(
        picked(monthly_expiries(&listed)),
        python["monthly"],
        "{case}"
    );
}

fn continuous_case(case: &Value) {
    let input = &case["input"];
    let listed = strings(&input["expiries"]);
    let python = &case["python"];
    if listed.is_empty() {
        assert_eq!(python["calls"], serde_json::json!([]));
        return;
    }
    let (periods, fault) = roll_plan(&listed, date(&input["start"]), date(&input["end"]));
    let underlying = input["underlying"].as_str().expect("underlying");
    let calls: Vec<Value> = periods
        .iter()
        .map(|period| {
            serde_json::json!([
                futures_symbol(underlying, Some(period.date)),
                "NFO",
                input["interval"],
                iso(period.start),
                iso(period.end)
            ])
        })
        .collect();
    assert_eq!(Value::from(calls), python["calls"], "{case}");
    match raises(python) {
        Some(kind) => {
            assert_eq!(kind, "OverflowError", "{case}");
            assert_eq!(fault, Some(DateFault::OutOfRange), "{case}");
            return;
        }
        None => assert_eq!(fault, None, "{case}"),
    }
    let mut bars = Vec::new();
    for period in &periods {
        let symbol = futures_symbol(underlying, Some(period.date));
        let key = serde_json::json!([symbol, iso(period.start), iso(period.end)]);
        let answer = case["answers"]
            .as_array()
            .expect("answers")
            .iter()
            .find(|answer| answer["key"] == key)
            .map(|answer| &answer["value"]);
        if let Some(Value::Array(rows)) = answer {
            for (position, row) in rows.iter().enumerate() {
                let mut bar = row.clone();
                bar["oi"] = Value::from(0);
                bar["contract"] = Value::from(symbol.clone());
                bar["is_roll"] = Value::from(period.roll && position == 0);
                bars.push(bar);
            }
        }
    }
    assert_eq!(Value::from(bars), python["bars"], "{case}");
}

#[test]
fn add_days_follows_python_dates() {
    let max = Date::from_calendar_date(9999, time::Month::December, 31).expect("max");
    assert_eq!(add_days(max, 1), Err(DateFault::OutOfRange));
    assert_eq!(
        add_days(max, 1_000_000_000),
        Err(DateFault::TooManyDays(1_000_000_000))
    );
    let min = Date::from_calendar_date(1, time::Month::January, 1).expect("min");
    assert_eq!(add_days(min, -1), Err(DateFault::OutOfRange));
}

// ---------------------------------------------------------------------------
// normaliser
// ---------------------------------------------------------------------------

/// A JSON value with its object keys in file order, standing for the
/// Python value the recorder wrote.
#[derive(Debug, Clone, PartialEq)]
enum Py {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Py>),
    Dict(Vec<(String, Py)>),
}

impl<'de> Deserialize<'de> for Py {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PyVisitor;
        impl<'de> Visitor<'de> for PyVisitor {
            type Value = Py;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON")
            }
            fn visit_unit<E>(self) -> Result<Py, E> {
                Ok(Py::None)
            }
            fn visit_bool<E>(self, v: bool) -> Result<Py, E> {
                Ok(Py::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Py, E> {
                Ok(Py::Int(v))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Py, E> {
                i64::try_from(v).map(Py::Int).map_err(E::custom)
            }
            fn visit_f64<E>(self, v: f64) -> Result<Py, E> {
                Ok(Py::Float(v))
            }
            fn visit_str<E>(self, v: &str) -> Result<Py, E> {
                Ok(Py::Str(v.to_owned()))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Py, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Py::List(items))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Py, A::Error> {
                let mut items: Vec<(String, Py)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Py>()? {
                    items.push((key, value));
                }
                // `{"$v": "float", "text": "nan"}` and the like.
                if let [(tag, Py::Str(kind)), (_, Py::Str(text))] = items.as_slice()
                    && tag == "$v"
                    && kind == "float"
                {
                    return Ok(Py::Float(text.parse().expect("float text")));
                }
                Ok(Py::Dict(items))
            }
        }
        deserializer.deserialize_any(PyVisitor)
    }
}

impl Py {
    fn get(&self, key: &str) -> Option<&Py> {
        match self {
            Py::Dict(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn type_name(&self) -> &'static str {
        match self {
            Py::None => "NoneType",
            Py::Bool(_) => "bool",
            Py::Int(_) => "int",
            Py::Float(_) => "float",
            Py::Str(_) => "str",
            Py::List(_) => "list",
            Py::Dict(_) => "dict",
        }
    }

    /// Python's `repr` for the values these vectors hold (floats as Rust's
    /// shortest text, which agrees with Python's for the values used).
    fn repr(&self) -> String {
        match self {
            Py::None => "None".to_owned(),
            Py::Bool(true) => "True".to_owned(),
            Py::Bool(false) => "False".to_owned(),
            Py::Int(i) => i.to_string(),
            Py::Float(f) if f.is_nan() => "nan".to_owned(),
            Py::Float(f) => float_repr(*f),
            Py::Str(s) if s.contains('\'') && !s.contains('"') => format!("\"{s}\""),
            Py::Str(s) => format!("'{}'", s.replace('\'', "\\'")),
            Py::List(items) => {
                let inner: Vec<String> = items.iter().map(Py::repr).collect();
                format!("[{}]", inner.join(", "))
            }
            Py::Dict(items) => {
                let inner: Vec<String> = items
                    .iter()
                    .map(|(k, v)| format!("{}: {}", Py::Str(k.clone()).repr(), v.repr()))
                    .collect();
                format!("{{{}}}", inner.join(", "))
            }
        }
    }

    fn str(&self) -> String {
        match self {
            Py::Str(s) => s.clone(),
            other => other.repr(),
        }
    }
}

/// Python's `repr(float)` for finite values: Rust's shortest digits, in
/// Python's layout.
fn float_repr(f: f64) -> String {
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let sci = format!("{f:e}");
    let (mantissa, exponent) = sci.split_once('e').expect("exponent");
    let exponent: i32 = exponent.parse().expect("exponent");
    if (-4..16).contains(&exponent) {
        return format!("{f:?}");
    }
    format!(
        "{mantissa}e{}{:02}",
        if exponent < 0 { '-' } else { '+' },
        exponent.abs()
    )
}

#[derive(Debug)]
enum PyError {
    Value(String),
    Type(String),
    Attribute(String),
}

struct TestHost;

impl Host for TestHost {
    type Value = Py;
    type Error = PyError;

    fn items(&mut self, row: &Py) -> Result<Vec<Item<Py>>, PyError> {
        match row {
            Py::Dict(items) => Ok(items
                .iter()
                .map(|(k, v)| (Some(k.clone()), v.clone()))
                .collect()),
            other => Err(PyError::Attribute(format!(
                "'{}' object has no attribute 'items'",
                other.type_name()
            ))),
        }
    }

    fn truth(&mut self, value: &Py) -> Result<bool, PyError> {
        Ok(match value {
            Py::None => false,
            Py::Bool(b) => *b,
            Py::Int(i) => *i != 0,
            Py::Float(f) => *f != 0.0,
            Py::Str(s) => !s.is_empty(),
            Py::List(items) => !items.is_empty(),
            Py::Dict(items) => !items.is_empty(),
        })
    }

    fn float(&mut self, value: &Py) -> Result<f64, PyError> {
        match value {
            Py::Bool(b) => Ok(f64::from(u8::from(*b))),
            #[allow(clippy::cast_precision_loss)]
            Py::Int(i) => Ok(*i as f64),
            Py::Float(f) => Ok(*f),
            Py::Str(s) => s.trim().parse().map_err(|_| {
                PyError::Value(format!(
                    "could not convert string to float: {}",
                    value.repr()
                ))
            }),
            other => Err(PyError::Type(format!(
                "float() argument must be a string or a real number, not '{}'",
                other.type_name()
            ))),
        }
    }

    fn text(&mut self, value: Option<&Py>) -> Result<Py, PyError> {
        Ok(Py::Str(value.map(Py::str).unwrap_or_default()))
    }

    fn display(&mut self, value: &Py) -> Result<String, PyError> {
        Ok(value.str())
    }

    fn repr(&mut self, value: &Py) -> Result<String, PyError> {
        Ok(value.repr())
    }

    fn strip_upper(&mut self, value: &Py) -> Result<String, PyError> {
        Ok(value.str().trim().to_uppercase())
    }

    fn instant(&mut self, value: &Py) -> Result<Option<i64>, PyError> {
        let read = match value {
            Py::Str(s) => parse_instant(s).ok(),
            Py::Int(i) => instant_from_epoch(Decimal::from(*i)).ok(),
            Py::Float(f) if f.is_finite() => Decimal::from_str(&format!("{f}"))
                .ok()
                .and_then(|d| instant_from_epoch(d).ok()),
            _ => None,
        };
        Ok(read.map(unix_micros))
    }

    fn caught(&self, error: &PyError, type_errors: bool) -> Option<String> {
        match error {
            PyError::Value(text) => Some(text.clone()),
            PyError::Type(text) if type_errors => Some(text.clone()),
            _ => None,
        }
    }
}

/// The normaliser cases left to the Python replay, with why.
const NORMALISE_IN_PYTHON: &[&str] = &[
    // Python's float() reads underscores and Unicode digits.
    "numeric text",
];

fn fault_text(fault: BarFault) -> &'static str {
    match fault {
        BarFault::NotFinite => "Price, volume or OI is not a finite number",
        BarFault::PriceNotPositive => "Price not positive",
        BarFault::HighBelowLow => "high < low",
        BarFault::OpenOutsideRange => "open outside [low, high]",
        BarFault::CloseOutsideRange => "close outside [low, high]",
        BarFault::VolumeNegative => "Negative volume",
        BarFault::OiNegative => "Negative OI",
    }
}

/// The note's text as the Python wrapper writes it, up to the numbers.
fn note_prefix(note: &Note) -> String {
    match note {
        Note::MissingTimestamp { row } => format!("Bar missing timestamp: {row}"),
        Note::BadTimestamp { repr, reason } => match reason {
            Some(reason) => format!("Bad timestamp {repr}: {reason}"),
            None => format!("Bad timestamp {repr}: Cannot parse timestamp: {repr}"),
        },
        Note::NonNumeric { timestamp, reason } => {
            format!("Non-numeric field in bar at {timestamp}: {reason}")
        }
        Note::Invalid {
            timestamp, fault, ..
        } => format!("Invalid bar at {timestamp}: {}: open=", fault_text(*fault)),
    }
}

#[test]
fn normaliser_matches_python() {
    let cases: Vec<Py> = serde_json::from_str(&text("normalise")).expect("parse");
    let raw = load("normalise");
    assert_eq!(cases.len(), 51);
    let mut replayed = 0;
    for (case, raw) in cases.iter().zip(&raw) {
        let note = raw["note"].as_str().expect("note");
        if foreign(raw) || NORMALISE_IN_PYTHON.contains(&note) {
            continue;
        }
        replayed += 1;
        let options = &raw["options"];
        let flag = |name: &str| options[name].as_bool().expect("flag");
        let opts = Options::new(
            options["interval"].as_str(),
            flag("cutoff"),
            flag("drop_invalid"),
            flag("forward_fill"),
        );
        let Some(Py::List(rows)) = case.get("bars") else {
            panic!("rows")
        };
        let label = |name: &str| {
            case.get("options")
                .and_then(|o| o.get(name))
                .cloned()
                .expect("label")
        };
        let python = &raw["python"];
        let rows = rows.iter().cloned().map(Ok);
        match normalise(
            &mut TestHost,
            rows,
            &label("symbol"),
            &label("exchange"),
            opts,
        ) {
            Ok(result) => {
                assert_eq!(python["error"], "", "{note}");
                assert_eq!(
                    result.dropped,
                    python["dropped"].as_u64().expect("dropped") as usize,
                    "{note}"
                );
                let bars: Vec<Value> = result
                    .bars
                    .iter()
                    .map(|bar| {
                        serde_json::json!({
                            "timestamp": bar.timestamp,
                            "open": bar.open, "high": bar.high, "low": bar.low, "close": bar.close,
                            "volume": num_json(Num::Int(bar.volume as i128)),
                            "oi": num_json(Num::Int(bar.oi as i128)),
                            "symbol": bar.symbol.str(), "exchange": bar.exchange.str(),
                        })
                    })
                    .collect();
                assert_eq!(Value::from(bars), python["bars"], "{note}");
                let warnings = python["warnings"].as_array().expect("warnings");
                assert_eq!(result.notes.len(), warnings.len(), "{note}");
                for (got, want) in result.notes.iter().zip(warnings) {
                    let want = want.as_str().expect("warning");
                    let prefix = note_prefix(got);
                    if matches!(got, Note::Invalid { .. }) {
                        assert!(want.starts_with(&prefix), "{note}: {prefix} / {want}");
                    } else {
                        assert_eq!(prefix, want, "{note}");
                    }
                }
            }
            Err(stop) => {
                let message = match stop {
                    Stop::Host(PyError::Value(m) | PyError::Type(m) | PyError::Attribute(m)) => m,
                    Stop::InfiniteInt => "cannot convert float infinity to integer".to_owned(),
                    Stop::NotDecimal => "not a decimal number".to_owned(),
                };
                assert_eq!(python["error"], message.as_str(), "{note}");
            }
        }
    }
    assert!(replayed >= 35, "replayed {replayed}");
}

// ---------------------------------------------------------------------------
// aggregation
// ---------------------------------------------------------------------------

fn num(value: Option<&Py>) -> Num {
    match value {
        None | Some(Py::None) => Num::Int(0),
        Some(Py::Int(i)) => Num::Int(i128::from(*i)),
        Some(Py::Float(f)) => Num::Float(*f),
        Some(Py::Bool(b)) => Num::Int(i128::from(*b)),
        Some(other) => panic!("not a number: {other:?}"),
    }
}

fn num_json(value: Num) -> Value {
    match value {
        Num::Int(i) => i64::try_from(i).map_or_else(
            |_| serde_json::json!({"$v": "int", "text": i.to_string()}),
            Value::from,
        ),
        Num::Float(f) if f.is_nan() => serde_json::json!({"$v": "float", "text": "nan"}),
        Num::Float(f) => Value::from(f),
    }
}

fn instant_of(value: &Py) -> Option<IstDateTime> {
    match value {
        Py::Str(s) => parse_instant(s).ok(),
        Py::Int(i) => instant_from_epoch(Decimal::from(*i)).ok(),
        _ => None,
    }
}

fn ist_text(at: IstDateTime) -> String {
    let (day, clock) = (at.date(), at.time());
    format!(
        "{} {:02}:{:02}:{:02}",
        iso(day),
        clock.hour(),
        clock.minute(),
        clock.second()
    )
}

#[test]
fn aggregation_matches_python() {
    let cases: Vec<Py> = serde_json::from_str(&text("aggregate")).expect("parse");
    let raw = load("aggregate");
    assert_eq!(cases.len(), 39);
    let mut replayed = 0;
    for (case, raw) in cases.iter().zip(&raw) {
        let note = raw["note"].as_str().expect("note");
        if foreign(raw) {
            continue;
        }
        replayed += 1;
        let Some(Py::List(rows)) = case.get("bars") else {
            panic!("rows")
        };
        let python = &raw["python"];
        if rows.is_empty() {
            assert_eq!(python, &serde_json::json!([]), "{note}");
            continue;
        }
        let Ok(interval) = BarInterval::from_code(raw["interval"].as_str().expect("interval"))
        else {
            assert_eq!(raises(python), Some("ValueError"), "{note}");
            continue;
        };
        let session = raw["session_open"].as_str().expect("session open");
        let session_open = Time::parse(session, format_description!("[hour]:[minute]"))
            .or_else(|_| Time::parse(session, format_description!("[hour]:[minute]:[second]")))
            .expect("session open");
        let times: Option<Vec<IstDateTime>> = rows
            .iter()
            .map(|row| row.get("timestamp").and_then(instant_of))
            .collect();
        let Some(times) = times else {
            assert_eq!(raises(python), Some("ValueError"), "{note}");
            continue;
        };
        let bars: Vec<PlainBar> = rows
            .iter()
            .zip(times)
            .map(|(row, at)| PlainBar {
                at,
                open: num(row.get("open")),
                high: num(row.get("high")),
                low: num(row.get("low")),
                close: num(row.get("close")),
                volume: num(row.get("volume")),
                oi: num(row.get("oi")),
            })
            .collect();
        let merged = aggregate(&bars, interval, session_open).expect("aggregate");
        let want = python.as_array().expect("bars");
        assert_eq!(merged.len(), want.len(), "{note}");
        for (got, want) in merged.iter().zip(want) {
            assert_eq!(want["timestamp"], ist_text(got.at), "{note}");
            for (name, value) in [
                ("open", got.open),
                ("high", got.high),
                ("low", got.low),
                ("close", got.close),
                ("volume", got.volume),
                ("oi", got.oi),
            ] {
                assert_eq!(want[name], num_json(value), "{note}: {name}");
            }
        }
    }
    assert!(replayed >= 30, "replayed {replayed}");
}

#[test]
fn manifest_vectors_are_present() {
    // The publication's cases replay in Python, where the contract readers
    // validate the inputs; here, only their count.
    assert_eq!(load("manifest").len(), 64);
}
