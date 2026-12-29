//! Replays the golden vectors recorded from the Python cron manager and
//! post-market report (`scripts/record_core_vectors/automation.py` wrote
//! them) against `flinttrade-automation`.
//!
//! Inputs are `flinttrade_native.tagged` JSON. A case with a `rust` answer
//! (and its Known-failures register rows) expects that answer; the others
//! expect the Python one. Numbers compare by value, bit for bit (`NaN`
//! equals `NaN`, `-0.0` is not `0.0`); the int-or-float distinction is
//! checked through the bindings by `packages/core/native/tests/
//! test_native_automation.py`. Cases whose inputs only the bindings can read
//! (a `Decimal`, a strategy label that is not text) are checked there too.

use std::path::Path;

use serde_json::{Map, Value, json};

use flinttrade_automation::jobs::{self, ArgValue};
use flinttrade_automation::message::{self, NamedTrade, StrategyLine};
use flinttrade_automation::report::{self, Trade};
use flinttrade_automation::trade_row;
use flinttrade_core::journal::Raise;

fn cases() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/automation.json");
    let doc: Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("read vectors")).expect("json");
    doc["cases"].as_array().expect("cases").clone()
}

fn expected(case: &Value) -> &Value {
    case.get("rust").unwrap_or(&case["python"])
}

fn tag(node: &Value) -> Option<&str> {
    node.get("$py").and_then(Value::as_str)
}

/// A number from tagged JSON: an int, a float or a tagged float.
fn num(node: &Value) -> f64 {
    match node {
        Value::Number(n) => n.as_f64().expect("number"),
        Value::Bool(b) => f64::from(u8::from(*b)),
        _ => match (tag(node), node.get("value").and_then(Value::as_str)) {
            (Some("float"), Some("nan")) => f64::NAN,
            (Some("float"), Some("inf")) => f64::INFINITY,
            (Some("float"), Some("-inf")) => f64::NEG_INFINITY,
            (Some("int"), Some(text)) => text.parse().expect("int text"),
            _ => panic!("not a number: {node}"),
        },
    }
}

fn same(a: f64, b: f64) -> bool {
    (a.is_nan() && b.is_nan()) || a.to_bits() == b.to_bits()
}

fn assert_num(got: f64, want: &Value, what: &str) {
    assert!(same(got, num(want)), "{what}: got {got}, want {want}");
}

/// A dict's `(key, value)` pairs in order: a JSON object or a tagged `dict`.
fn items(node: &Value) -> Vec<(Value, Value)> {
    match (node, tag(node)) {
        (_, Some("dict")) => node["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|kv| (kv[0].clone(), kv[1].clone()))
            .collect(),
        (Value::Object(map), None) => map
            .iter()
            .map(|(k, v)| (Value::String(k.clone()), v.clone()))
            .collect(),
        _ => panic!("not a dict: {node}"),
    }
}

fn error_name(raise: Raise) -> &'static str {
    match raise {
        Raise::Type | Raise::ObjectText => "TypeError",
        Raise::Value => "ValueError",
        Raise::Attribute => "AttributeError",
        Raise::Overflow | Raise::Os => "OverflowError",
    }
}

fn check_default_jobs(case: &Value) {
    let want = expected(case).as_array().expect("jobs");
    let got = jobs::default_jobs();
    assert_eq!(got.len(), want.len());
    for (job, row) in got.iter().zip(want) {
        assert_eq!(row[0], job.name);
        assert_eq!(row[1], job.description);
        assert_eq!(row[2], job.trigger_type);
        let args: Vec<(Value, Value)> = job
            .trigger_args
            .iter()
            .map(|(k, v)| {
                let value = match v {
                    ArgValue::Int(n) => json!(n),
                    ArgValue::Text(t) => json!(t),
                };
                (json!(k), value)
            })
            .collect();
        assert_eq!(args, items(&row[3]), "{}", job.name);
    }
}

fn check_cron_fields(case: &Value) {
    let args = items(&case["input"]["trigger_args"]);
    let keys: Vec<Option<&str>> = args.iter().map(|(k, _)| k.as_str()).collect();
    let timezone_is_ist = args
        .iter()
        .any(|(k, v)| k == "timezone" && v.as_str() == Some(jobs::IST_ZONE));
    let got = jobs::ist_cron_fields(&keys, timezone_is_ist);
    let want = &expected(case)["fields"];
    match got {
        None => assert!(want.is_null(), "{}", case["note"]),
        Some(fields) => {
            let want: Vec<Value> = items(want).into_iter().map(|(k, _)| k).collect();
            let got: Vec<Value> = fields.iter().map(|f| json!(f)).collect();
            assert_eq!(got, want, "{}", case["note"]);
        }
    }
}

fn check_run(case: &Value) {
    let input = &case["input"];
    let want = expected(case);
    let int = |key: &str| input[key].as_i64().expect(key);
    let history_len = usize::try_from(int("history_len")).expect("len");
    let success = input["success"].as_bool().expect("success");
    let status = input["status"].as_str().expect("status");
    let ran = input["has_handler"].as_bool().expect("handler") && jobs::may_run(status);
    assert_eq!(want["ran"], ran, "{}", case["note"]);
    if !ran {
        assert_eq!(want["run_count"], int("run_count"));
        assert_eq!(want["error_count"], int("error_count"));
        assert_eq!(want["kept"], int("history_len"));
        assert!(want["entry"].is_null());
        return;
    }
    let ledger = jobs::record_run(
        int("run_count"),
        int("error_count"),
        history_len,
        int("max_history"),
        success,
        num(&input["duration"]),
    )
    .expect("counts fit");
    assert_eq!(want["run_count"], ledger.run_count, "{}", case["note"]);
    assert_eq!(want["error_count"], ledger.error_count, "{}", case["note"]);
    assert_eq!(want["last_success"], success);
    let kept = history_len.saturating_sub(ledger.keep_from);
    let kept_from = if kept == 0 {
        history_len
    } else {
        ledger.keep_from
    };
    assert_eq!(want["kept"], kept, "{}", case["note"]);
    assert_eq!(want["kept_from"], kept_from, "{}", case["note"]);
    if ledger.keep_from > history_len {
        assert!(want["entry"].is_null(), "{}", case["note"]);
    } else {
        let entry = &want["entry"];
        assert_eq!(entry["success"], success);
        assert_eq!(entry["error"], if success { "" } else { "job failed" });
        assert_num(
            ledger.duration_seconds,
            &entry["duration_seconds"],
            "duration",
        );
    }
}

fn check_trade_row(case: &Value) {
    let want = expected(case);
    match trade_row::read(&case["input"]["row"]) {
        Err(raise) => assert_eq!(want["error"], error_name(raise), "{}", case["note"]),
        Ok(row) => {
            let fields: Map<String, Value> = items(want)
                .into_iter()
                .map(|(k, v)| (k.as_str().expect("key").to_owned(), v))
                .collect();
            assert_eq!(fields["symbol"], row.symbol, "{}", case["note"]);
            assert_eq!(fields["exchange"], row.exchange);
            assert_eq!(fields["action"], row.action);
            assert_eq!(fields["strategy"], row.strategy);
            let quantity = match &fields["quantity"] {
                Value::Number(n) => n.to_string(),
                node => node["value"].as_str().expect("int").to_owned(),
            };
            assert_eq!(quantity, row.quantity, "{}", case["note"]);
            assert_num(row.entry_price, &fields["entry_price"], "entry_price");
            assert_num(row.exit_price, &fields["exit_price"], "exit_price");
            assert_num(row.pnl, &fields["pnl"], "pnl");
        }
    }
}

/// Whether only the bindings can read the input (a foreign object, or a
/// strategy label that is neither text nor None).
fn bindings_only(trades: &[Value]) -> Option<&'static str> {
    for trade in trades {
        if tag(&trade["pnl"]) == Some("foreign") {
            return Some("foreign");
        }
        if !(trade["strategy"].is_string() || trade["strategy"].is_null()) {
            return Some("TypeError");
        }
    }
    None
}

fn check_report(case: &Value) {
    let want = expected(case);
    let input = &case["input"];
    let trades = input["trades"].as_array().expect("trades");
    match bindings_only(trades) {
        Some("TypeError") => {
            assert_eq!(want["error"], "TypeError", "{}", case["note"]);
            return;
        }
        Some(_) => return,
        None => {}
    }
    let read: Vec<Trade<'_>> = trades
        .iter()
        .map(|t| Trade {
            pnl: num(&t["pnl"]),
            strategy: t["strategy"].as_str(),
        })
        .collect();
    let figures = report::build(&read);
    let note = &case["note"];
    assert_eq!(want["total_trades"], figures.total_trades, "{note}");
    assert_eq!(want["winning_trades"], figures.winning_trades, "{note}");
    assert_eq!(want["losing_trades"], figures.losing_trades, "{note}");
    assert_num(figures.gross_pnl, &want["gross_pnl"], "gross_pnl");
    assert_num(figures.net_pnl, &want["net_pnl"], "net_pnl");
    assert_num(figures.fees, &want["fees"], "fees");
    let rate = report::win_rate(figures.winning_trades, figures.total_trades);
    assert_num(rate, &want["win_rate"], "win_rate");
    assert_eq!(want["best"], json!(figures.best), "{note}");
    assert_eq!(want["worst"], json!(figures.worst), "{note}");
    let breakdown = want["breakdown"].as_array().expect("breakdown");
    assert_eq!(breakdown.len(), figures.breakdown.len(), "{note}");
    for (s, w) in figures.breakdown.iter().zip(breakdown) {
        assert_eq!(w["strategy"], s.strategy, "{note}");
        assert_eq!(w["total_trades"], s.total_trades);
        assert_eq!(w["winning_trades"], s.winning_trades);
        assert_eq!(w["losing_trades"], s.losing_trades);
        assert_num(s.gross_pnl, &w["gross_pnl"], "strategy gross");
        assert_num(s.net_pnl, &w["net_pnl"], "strategy net");
        assert_num(
            report::win_rate(s.winning_trades, s.total_trades),
            &w["win_rate"],
            "strategy win rate",
        );
    }
    let to_dict: Map<String, Value> = items(&want["to_dict"])
        .into_iter()
        .map(|(k, v)| (k.as_str().expect("key").to_owned(), v))
        .collect();
    let pnl_of = |index: Option<usize>| index.map_or(0.0, |i| read[i].pnl);
    assert_num(
        pnl_of(figures.best),
        &to_dict["best_trade_pnl"],
        "best_trade_pnl",
    );
    assert_num(
        pnl_of(figures.worst),
        &to_dict["worst_trade_pnl"],
        "worst_trade_pnl",
    );
    assert_eq!(to_dict["strategy_count"], figures.breakdown.len());
    assert_num(figures.gross_pnl, &to_dict["gross_pnl"], "to_dict gross");

    let named = |index: Option<usize>| {
        index.map(|i| NamedTrade {
            symbol: trades[i]["symbol"].as_str().expect("symbol"),
            pnl: read[i].pnl,
        })
    };
    let text = message::daily_report(&message::DailyReport {
        report_date: "2026-03-16",
        total_trades: figures.total_trades,
        winning_trades: figures.winning_trades,
        losing_trades: figures.losing_trades,
        gross_pnl: figures.gross_pnl,
        net_pnl: figures.net_pnl,
        best: named(figures.best),
        worst: named(figures.worst),
        breakdown: figures
            .breakdown
            .iter()
            .map(|s| StrategyLine {
                strategy: &s.strategy,
                net_pnl: s.net_pnl,
                total_trades: s.total_trades,
                winning_trades: s.winning_trades,
            })
            .collect(),
        analysis: input["llm_analysis"].as_str().expect("analysis"),
    });
    // Adding both infinities gives a NaN whose sign is the processor's choice:
    // minus on Intel, where the cases were recorded, plus on Apple's.
    let unsigned = |text: &str| text.replace("-nan", "+nan");
    let recorded = want["text"].as_str().expect("text");
    assert_eq!(unsigned(recorded), unsigned(&text), "{note}");
}

fn check_message(case: &Value) {
    let input = &case["input"];
    let int = |key: &str| input[key].as_i64().expect(key);
    fn named(node: &Value) -> Option<NamedTrade<'_>> {
        (!node.is_null()).then(|| NamedTrade {
            symbol: node["symbol"].as_str().expect("symbol"),
            pnl: num(&node["pnl"]),
        })
    }
    let text = message::daily_report(&message::DailyReport {
        report_date: input["report_date"].as_str().expect("date"),
        total_trades: int("total_trades"),
        winning_trades: int("winning_trades"),
        losing_trades: int("losing_trades"),
        gross_pnl: num(&input["gross_pnl"]),
        net_pnl: num(&input["net_pnl"]),
        best: named(&input["best"]),
        worst: named(&input["worst"]),
        breakdown: input["breakdown"]
            .as_array()
            .expect("breakdown")
            .iter()
            .map(|s| StrategyLine {
                strategy: s["strategy"].as_str().expect("strategy"),
                net_pnl: num(&s["net_pnl"]),
                total_trades: s["total_trades"].as_i64().expect("total"),
                winning_trades: s["winning_trades"].as_i64().expect("wins"),
            })
            .collect(),
        analysis: input["llm_analysis"].as_str().expect("analysis"),
    });
    assert_eq!(expected(case)["text"], text, "{}", case["note"]);
}

fn check_win_rate(case: &Value) {
    let input = &case["input"];
    let rate = report::win_rate(
        input["winning"].as_i64().expect("winning"),
        input["total"].as_i64().expect("total"),
    );
    assert_num(rate, expected(case), "win rate");
}

fn check_health(case: &Value) {
    let input = &case["input"];
    let hour = u8::try_from(input["hour"].as_u64().expect("hour")).expect("hour");
    let minute = u8::try_from(input["minute"].as_u64().expect("minute")).expect("minute");
    let text = message::health_check_failed(hour, minute, input["error"].as_str().expect("error"));
    assert_eq!(expected(case)["text"], text, "{}", case["note"]);
}

#[test]
fn replays_every_case() {
    let cases = cases();
    assert!(cases.len() > 100);
    let mut seen = std::collections::BTreeMap::<String, usize>::new();
    for case in &cases {
        let kind = case["kind"].as_str().expect("kind");
        *seen.entry(kind.to_owned()).or_default() += 1;
        match kind {
            "default_jobs" => check_default_jobs(case),
            "cron_fields" => check_cron_fields(case),
            "run" => check_run(case),
            "trade_row" => check_trade_row(case),
            "report" => check_report(case),
            "message" => check_message(case),
            "win_rate" => check_win_rate(case),
            "health" => check_health(case),
            "square_off" => assert_eq!(expected(case)["text"], message::SQUARE_OFF_WARNING),
            other => panic!("unknown kind {other}"),
        }
    }
    assert_eq!(seen.len(), 9, "{seen:?}");
}

#[test]
fn register_rows_carry_a_rust_answer() {
    for case in cases() {
        assert_eq!(
            case.get("register").is_some(),
            case.get("rust").is_some(),
            "{}",
            case["note"]
        );
    }
}
