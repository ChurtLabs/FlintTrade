//! Replays the journal golden vectors recorded from the Python journal
//! (`scripts/record_core_vectors/journal.py`) against `flinttrade_core::journal`.
//!
//! A case expects its `rust` answer where it names a register row, and its
//! `python` answer otherwise.

use std::path::Path;

use flinttrade_core::journal::{
    Raise, analytics, csv, entry, import, isotime, logger, money, notes, pytext, screenshot, stats,
    tags, tracker,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const IST: i64 = isotime::IST_OFFSET_US;

fn load() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/journal/journal.json");
    let text = std::fs::read_to_string(path).expect("read journal vectors");
    let file: Value = serde_json::from_str(&text).expect("journal vectors are JSON");
    file["cases"].as_array().expect("cases").clone()
}

/// A float as the vectors write it: a number, or a tagged float when it is
/// not finite.
fn fj(value: f64) -> Value {
    if value.is_nan() {
        json!({"$py": "float", "value": "nan"})
    } else if value.is_infinite() {
        json!({"$py": "float", "value": if value > 0.0 { "inf" } else { "-inf" }})
    } else {
        serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

fn opt_fj(value: Option<f64>) -> Value {
    value.map_or(Value::Null, fj)
}

/// A float the vectors wrote.
fn num(value: &Value) -> f64 {
    match value {
        Value::Number(n) => n.as_f64().expect("number"),
        Value::Object(map) => match map["value"].as_str().expect("tagged float") {
            "nan" => f64::NAN,
            "inf" => f64::INFINITY,
            "-inf" => f64::NEG_INFINITY,
            other => other.parse().expect("float text"),
        },
        other => panic!("not a float: {other}"),
    }
}

/// An int the vectors wrote, as decimal text.
fn int_text(value: &Value) -> String {
    match value {
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => u8::from(*b).to_string(),
        Value::Object(map) => map["value"].as_str().expect("tagged int").to_owned(),
        other => panic!("not an int: {other}"),
    }
}

fn parts(time: &isotime::PyDateTime) -> Value {
    json!([
        time.year,
        time.month,
        time.day,
        time.hour,
        time.minute,
        time.second,
        time.microsecond,
        time.offset_us
    ])
}

fn from_parts(value: &Value) -> isotime::PyDateTime {
    let p = value.as_array().expect("datetime parts");
    let n = |i: usize| p[i].as_i64().expect("part");
    isotime::PyDateTime {
        year: i32::try_from(n(0)).expect("year"),
        month: u8::try_from(n(1)).expect("month"),
        day: u8::try_from(n(2)).expect("day"),
        hour: u8::try_from(n(3)).expect("hour"),
        minute: u8::try_from(n(4)).expect("minute"),
        second: u8::try_from(n(5)).expect("second"),
        microsecond: u32::try_from(n(6)).expect("microsecond"),
        offset_us: p[7].as_i64(),
    }
}

/// The Python exception's class name.
fn class(raise: Raise) -> &'static str {
    match raise {
        Raise::Type | Raise::ObjectText => "TypeError",
        Raise::Value => "ValueError",
        Raise::Attribute => "AttributeError",
        Raise::Overflow => "OverflowError",
        Raise::Os => "OSError",
    }
}

/// The short kind the time cases write (`value`, `overflow`).
fn short(raise: Raise) -> Value {
    json!({"error": raise.code().trim_end_matches("_error")})
}

fn error(name: &str) -> Value {
    json!({"error": name})
}

fn amount(value: &Value) -> money::Amount {
    match value {
        Value::Number(n) if n.is_f64() => money::Amount::of(num(value)),
        Value::Object(map) if map["$py"] == "float" => money::Amount::of(num(value)),
        _ => money::Amount::of_int(&int_text(value)),
    }
}

fn import_answer(input: &Value) -> Value {
    let now = isotime::PyDateTime {
        year: 2026,
        month: 4,
        day: 7,
        hour: 11,
        minute: 22,
        second: 33,
        microsecond: 444_555,
        offset_us: Some(IST),
    };
    let row = match import::read_row(input, now) {
        Err(raise) => return error(class(raise)),
        Ok(Err(_skip)) => return json!("skipped"),
        Ok(Ok(row)) => row,
    };
    // What the Python service does with the row: the entry model checks the
    // side and the strategy, and SQLite refuses an int past 64 bits and a NaN
    // price (stored as NULL).
    if entry::side(&row.side).is_none() || row.side != row.side.to_uppercase() {
        return error("ValidationError");
    }
    let strategy = match &row.strategy {
        Value::String(s) => s.clone(),
        _ => return error("ValidationError"),
    };
    let Ok(quantity) = row.quantity.parse::<i64>() else {
        return error("OverflowError");
    };
    if row.price.is_nan() {
        return error("IntegrityError");
    }
    let order = match &row.orderid {
        None => "N/A".to_owned(),
        Some(value) => pytext::text(value).expect("orderid text"),
    };
    json!({
        "symbol": row.symbol,
        "exchange": row.exchange,
        "side": row.side,
        "quantity": quantity,
        "entry_price": fj(row.price),
        "entry_time": row.entry_time.map(|t| parts(&t.or_offset(IST))),
        "strategy": strategy,
        "notes": format!("Auto-imported from tradebook. OrderID: {order}"),
        "tags": ["imported"],
    })
}

fn stats_answer(input: &Value) -> Value {
    let entries: Vec<stats::StatsEntry> = input
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| stats::StatsEntry {
            pnl: (!e["pnl"].is_null()).then(|| num(&e["pnl"])),
            restored: e["strategy"] == "Restored from backup",
            strategy: e["strategy"].as_str().map(str::to_owned),
            entry_time: e["entry_time"].as_str().map(str::to_owned),
            setup_quality: e["setup_quality"].as_i64(),
            execution_quality: e["execution_quality"].as_i64(),
        })
        .collect();
    let s = stats::stats(&entries);
    let pairs = |rows: &[(String, f64)]| -> Value {
        rows.iter().map(|(k, v)| json!([k, fj(*v)])).collect()
    };
    json!({
        "total_entries": s.total_entries,
        "closed_entries": s.closed_entries,
        "win_count": s.win_count,
        "loss_count": s.loss_count,
        "win_rate": fj(s.win_rate),
        "avg_pnl": fj(s.avg_pnl),
        "total_pnl": fj(s.total_pnl),
        "best_trade_pnl": opt_fj(s.best_trade_pnl),
        "worst_trade_pnl": opt_fj(s.worst_trade_pnl),
        "avg_setup_quality": opt_fj(s.avg_setup_quality),
        "avg_execution_quality": opt_fj(s.avg_execution_quality),
        "by_strategy": pairs(&s.by_strategy),
        "by_day_of_week": pairs(&s.by_day_of_week),
    })
}

fn screenshot_input(input: &Value) -> String {
    match input {
        Value::String(s) => s.clone(),
        Value::Object(map) if map.contains_key("png_zero_bytes") => {
            let n = usize::try_from(map["png_zero_bytes"].as_u64().expect("count")).expect("count");
            format!("data:image/png;base64,{}", screenshot::encode(&vec![0; n]))
        }
        Value::Object(map) => {
            let count = usize::try_from(map["count"].as_u64().expect("count")).expect("count");
            format!(
                "{}{}",
                map["prefix"].as_str().expect("prefix"),
                map["repeat"].as_str().expect("repeat").repeat(count)
            )
        }
        other => panic!("bad screenshot input {other}"),
    }
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

/// Python's order-analytics answers as the vectors write them: each
/// method's value, or `{"error": class}`.
fn analytics_answer(input: &Value) -> Value {
    let orders = input.as_array().expect("orders");
    let answers = analytics::analyse(orders).to_json();
    let mut out = serde_json::Map::new();
    for (method, answer) in answers.as_object().expect("answers") {
        let value = match (answer.get("ok"), answer.get("error")) {
            (Some(ok), _) => ok.clone(),
            (None, Some(code)) => {
                let raise = [
                    Raise::Type,
                    Raise::Value,
                    Raise::Attribute,
                    Raise::Overflow,
                    Raise::Os,
                    Raise::ObjectText,
                ]
                .into_iter()
                .find(|r| r.code() == code)
                .expect("known code");
                error(class(raise))
            }
            _ => panic!("bad answer"),
        };
        out.insert(method.clone(), value);
    }
    Value::Object(out)
}

fn answer(kind: &str, input: &Value) -> Value {
    match kind {
        "entry_pnl" => {
            let side = entry::side(input["side"].as_str().expect("side")).expect("a side");
            let got = entry::entry_pnl(
                side,
                amount(&input["quantity"]),
                num(&input["entry_price"]),
                num(&input["exit_price"]),
            );
            json!({"pnl": fj(got.pnl), "pnl_pct": opt_fj(got.pnl_pct)})
        }
        "side" => entry::side(input.as_str().expect("text"))
            .map_or_else(|| error("side"), |side| json!(side.code())),
        "quality" => {
            let ok = int_text(input).parse::<i128>().is_ok_and(entry::quality_ok);
            if ok { input.clone() } else { error("quality") }
        }
        "update_clears_pnl" => json!(entry::update_clears_pnl(
            input
                .as_array()
                .expect("keys")
                .iter()
                .map(|k| k.as_str().expect("key"))
        )),
        "fromisoformat" => isotime::fromisoformat(input.as_str().expect("text"))
            .map_or_else(|| short(Raise::Value), |t| parts(&t)),
        "isoformat" => json!(isotime::isoformat(&from_parts(input))),
        "fromtimestamp" => {
            let text;
            let timestamp = match input {
                Value::Number(n) if n.is_f64() => isotime::Timestamp::Float(num(input)),
                Value::Object(map) if map["$py"] == "float" => {
                    isotime::Timestamp::Float(num(input))
                }
                _ => {
                    text = int_text(input);
                    isotime::Timestamp::Int(&text)
                }
            };
            isotime::from_timestamp_ist(timestamp).map_or_else(short, |t| parts(&t))
        }
        "tags_read" => {
            let read = tags::read_stored(input.as_str());
            match read.as_array() {
                Some(items) if items.iter().all(Value::is_string) => read,
                _ => error("ValidationError"),
            }
        }
        "tags_write" => {
            let list: Vec<String> = serde_json::from_value(input.clone()).expect("tags");
            json!(tags::write_stored(&list))
        }
        "stored_time" => match input.as_str() {
            Some(text) => {
                isotime::fromisoformat(text).map_or(Value::Null, |t| parts(&t.or_offset(IST)))
            }
            None => Value::Null,
        },
        "stats" => stats_answer(input),
        "csv" => {
            let rows: Vec<serde_json::Map<String, Value>> = input
                .as_array()
                .expect("rows")
                .iter()
                .map(|r| r.as_object().expect("row").clone())
                .collect();
            csv::export(&rows).map_or_else(|r| error(class(r)), Value::String)
        }
        "import_row" => import_answer(input),
        "note_date" => json!(notes::valid_date(input.as_str().expect("text"))),
        "note_listing" => {
            let content = input.as_str().expect("text");
            if content.is_empty() {
                Value::Null
            } else {
                json!({"word_count": notes::word_count(content), "preview": notes::preview(content)})
            }
        }
        "screenshot_data_url" => {
            let url = screenshot_input(input);
            match screenshot::decode_data_url(&url) {
                Ok((content_type, bytes)) => json!({
                    "content_type": content_type,
                    "size": bytes.len(),
                    "sha256": Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect::<String>(),
                }),
                // The service's message for each refusal code.
                Err(refusal) => json!({"error": match refusal {
                    screenshot::Refusal::NotDataUrl => {
                        "data_url must be a base64 data URL (data:image/...;base64,...)"
                    }
                    screenshot::Refusal::ContentType => {
                        "Unsupported screenshot type \u{2014} PNG, JPEG, WebP, or GIF required"
                    }
                    screenshot::Refusal::TooLarge => "Screenshot exceeds the 2 MiB size limit",
                    screenshot::Refusal::Base64 => "data_url payload is not valid base64",
                    screenshot::Refusal::Empty => "Screenshot payload is empty",
                    screenshot::Refusal::TradeKey => "trade_key",
                }}),
            }
        }
        "screenshot_trade_key" => json!(screenshot::trade_key_ok(input.as_str().expect("key"))),
        "base64_encode" => json!(screenshot::encode(&hex(input.as_str().expect("hex")))),
        "tracker" => {
            let list = |v: &Value| v.as_array().expect("list").clone();
            match tracker::snapshot(
                &list(&input["trades"]),
                &list(&input["positions"]),
                &input["ltp"],
            ) {
                Ok(s) => json!({
                    "realized": fj(s.realized),
                    "unrealized": fj(s.unrealized),
                    "total": fj(s.total),
                    "trade_count": s.trade_count,
                }),
                Err(raise) => error(class(raise)),
            }
        }
        "tracker_summary" => {
            let snapshots: Vec<tracker::Snapshot> = input
                .as_array()
                .expect("totals")
                .iter()
                .map(|t| tracker::Snapshot {
                    realized: num(t),
                    unrealized: 0.0,
                    total: num(t),
                    trade_count: 1,
                })
                .collect();
            tracker::summary(&snapshots)
        }
        "logger_pnl" => fj(entry::trade_pnl(
            input["action"].as_str().expect("action"),
            amount(&input["quantity"]),
            num(&input["entry_price"]),
            num(&input["exit_price"]),
        )),
        "logger_slippage" => {
            let expected = (!input["expected"].is_null()).then(|| num(&input["expected"]));
            opt_fj(logger::slippage(num(&input["price"]), expected))
        }
        "logger_summary" => {
            let trades: Vec<(Value, Value)> = input
                .as_array()
                .expect("trades")
                .iter()
                .map(|t| {
                    // A dict whose key order matters crosses tagged.
                    let field = |k: &str| {
                        t.get("items")
                            .and_then(Value::as_array)
                            .and_then(|items| items.iter().find(|kv| kv[0] == k))
                            .map(|kv| kv[1].clone())
                            .or_else(|| t.get(k).cloned())
                            .unwrap_or(Value::Null)
                    };
                    (field("pnl"), field("fees"))
                })
                .collect();
            let s = logger::day_summary(&trades).expect("a summary");
            json!({
                "total_trades": s.total_trades,
                "winning_trades": s.winning_trades,
                "losing_trades": s.losing_trades,
                "gross_pnl": fj(s.gross_pnl),
                "fees": fj(s.fees),
                "net_pnl": fj(s.net_pnl),
                "max_drawdown": fj(s.max_drawdown),
                "win_rate": fj(logger::win_rate(s.total_trades, s.winning_trades)),
                "avg_pnl_per_trade": fj(logger::average_per_trade(s.net_pnl, s.total_trades)),
            })
        }
        "logger_win_rate" => {
            let n = |i: usize| usize::try_from(input[i].as_u64().expect("count")).expect("count");
            fj(logger::win_rate(n(0), n(1)))
        }
        "analytics" => analytics_answer(input),
        other => panic!("unknown kind {other}"),
    }
}

/// JSON text that tells `-0.0` from `0.0` and `1` from `1.0`.
fn canonical(value: &Value) -> String {
    serde_json::to_string(value).expect("JSON")
}

#[test]
fn journal_vectors_replay() {
    let cases = load();
    assert!(cases.len() > 400, "the journal vectors are missing cases");
    let mut failures = Vec::new();
    for case in &cases {
        let kind = case["kind"].as_str().expect("kind");
        let want = case.get("rust").unwrap_or(&case["python"]);
        let got = answer(kind, &case["input"]);
        if canonical(&got) != canonical(want) {
            failures.push(format!(
                "{kind} / {}:\n  want {}\n  got  {}",
                case["note"].as_str().unwrap_or(""),
                canonical(want).chars().take(600).collect::<String>(),
                canonical(&got).chars().take(600).collect::<String>(),
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} journal vectors differ:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}

#[test]
fn every_register_row_is_known() {
    for case in load() {
        if let Some(row) = case.get("register") {
            assert!(
                ["journal-money-decimal", "journal-analytics-naive-ist"]
                    .contains(&row.as_str().unwrap_or("")),
                "unknown register row {row}"
            );
            assert!(
                case.get("rust").is_some(),
                "a register case without its Rust answer"
            );
        }
    }
}
