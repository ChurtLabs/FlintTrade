//! Replays the golden vectors recorded from the Python reconciliation
//! (`scripts/record_core_vectors/reconcile.py`) against
//! `flinttrade_core::reconcile`.
//!
//! The recorder drove the gateway's `build_report`, the engine runner (with a
//! stand-in clock, stand-in adapters and a temporary workspace), the engine's
//! snapshot comparison, the reduce-only rules and the session-expiry rules.
//! SHA-256 digests are recorded as unpadded base32, so each digest computed
//! here is encoded the same way before it is compared.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::Decimal;
use flinttrade_core::reconcile::positions::{
    Detail, Mismatch, Observed, SnapshotFault, Tolerance, compare_orders, compare_positions,
    external_closes,
};
use flinttrade_core::reconcile::reduce_only::{
    Books, Contract, ContractKey, ExitHolds, classify_reduce_only, own_exit_already_pending,
    pending_exit_quantity,
};
use flinttrade_core::reconcile::report::{Snapshot, build_report, normalise_order_status};
use flinttrade_core::reconcile::runner::{
    MismatchStep, Schedule, account_ref, broker_key, error_payload, history_stem, identity_matches,
    interval_seconds, mismatch_fingerprint, mismatch_step, normalise_payload, report_sha256,
    safe_component, selector_filter,
};
use flinttrade_core::reconcile::session::{
    is_expiring_soon, is_read_only, next_daily_reset, status,
};
use rust_decimal::RoundingStrategy;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

fn load(name: &str) -> Value {
    let text = match name {
        "report" => include_str!("vectors/reconcile/report.json"),
        "payload" => include_str!("vectors/reconcile/payload.json"),
        "runner" => include_str!("vectors/reconcile/runner.json"),
        "positions" => include_str!("vectors/reconcile/positions.json"),
        "reduce_only" => include_str!("vectors/reconcile/reduce_only.json"),
        "session" => include_str!("vectors/reconcile/session.json"),
        _ => unreachable!(),
    };
    serde_json::from_str(text).expect("vectors")
}

fn list<'a>(value: &'a Value, key: &str) -> &'a Vec<Value> {
    value[key]
        .as_array()
        .unwrap_or_else(|| panic!("list {key}"))
}

fn s(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("text: {value}"))
}

fn rows(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// Unpadded RFC 4648 base32 of a lower-case hex digest.
fn b32(hex: &str) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let bytes: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex"))
        .collect();
    let mut out = String::new();
    let (mut buffer, mut bits) = (0_u32, 0_u32);
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(ALPHABET[((buffer >> bits) & 31) as usize]));
        }
    }
    if bits > 0 {
        out.push(char::from(ALPHABET[((buffer << (5 - bits)) & 31) as usize]));
    }
    out
}

fn moment(text: &str) -> OffsetDateTime {
    OffsetDateTime::parse(text, &Rfc3339).unwrap_or_else(|_| panic!("time {text}"))
}

fn snapshot(side: &Value) -> Snapshot {
    Snapshot {
        orders: side["orders"].clone(),
        positions: side["positions"].clone(),
        holdings: side["holdings"].clone(),
    }
}

/// `str(value or "")` for the plain values the vectors use as ids.
fn py_text(value: &Value) -> String {
    match value {
        Value::Null | Value::Bool(false) => String::new(),
        Value::String(text) => text.clone(),
        Value::Number(n) if n.as_i64() == Some(0) => String::new(),
        Value::Number(n) => n.to_string(),
        other => panic!("unexpected id {other}"),
    }
}

#[test]
fn reports_match_the_gateway() {
    let vectors = load("report");
    let cases = list(&vectors, "reports");
    assert!(cases.len() > 200);
    for case in cases {
        let name = s(&case["name"]);
        let report = build_report(
            s(&case["adapter_id"]),
            s(&case["account_id"]),
            moment(s(&case["generated_at"])),
            &snapshot(&case["inputs"]["broker"]),
            &snapshot(&case["inputs"]["local"]),
            s(&case["error_in"]),
        );
        let payload = report.to_payload();
        assert_eq!(payload, case["payload"], "{name}");
        assert_eq!(normalise_payload(&payload), Some(payload.clone()), "{name}");
        assert_eq!(
            b32(&mismatch_fingerprint(&payload)),
            s(&case["fingerprint"]),
            "{name}"
        );
        assert_eq!(
            b32(&report_sha256(&payload)),
            s(&case["report_sha256"]),
            "{name}"
        );
    }
    for case in list(&vectors, "statuses") {
        let status = normalise_order_status(
            s(&case["raw"]),
            case["quantity"].as_f64().expect("quantity"),
            case["filled"].as_f64().expect("filled"),
        );
        assert_eq!(status.code(), s(&case["status"]), "{case}");
    }
}

#[test]
fn persisted_payloads_are_checked_as_the_runner_checks_them() {
    let vectors = load("payload");
    for case in list(&vectors, "payloads") {
        let expected = match &case["normalised"] {
            Value::Null => None,
            other => Some(other.clone()),
        };
        assert_eq!(
            normalise_payload(&case["payload"]),
            expected,
            "{}",
            s(&case["name"])
        );
    }
}

#[test]
fn runner_rules_match() {
    let vectors = load("runner");
    for case in list(&vectors, "components") {
        let raw = py_text(&case["raw"]);
        assert_eq!(
            safe_component(&raw, s(&case["fallback"])),
            s(&case["component"]),
            "{raw:?}"
        );
    }
    for case in list(&vectors, "account_refs") {
        assert_eq!(
            account_ref(&py_text(&case["account"])),
            s(&case["ref"]),
            "{case}"
        );
    }
    for case in list(&vectors, "selectors") {
        let Value::Array(selectors) = &case["selectors"] else {
            assert!(case["filter"].is_null());
            continue;
        };
        let texts: Vec<String> = selectors.iter().map(py_text).collect();
        let result = selector_filter(texts.iter().map(String::as_str));
        match (&case["filter"], &case["error"]) {
            (Value::Array(expected), _) => {
                let expected: Vec<&str> = expected.iter().map(s).collect();
                let got = result.expect("filter");
                assert_eq!(got.iter().map(String::as_str).collect::<Vec<_>>(), expected);
            }
            (_, Value::String(error)) => {
                assert_eq!(
                    error,
                    "reconciliation selectors must be exact broker:account values"
                );
                assert!(result.is_err(), "{case}");
            }
            _ => panic!("{case}"),
        }
    }
    for case in list(&vectors, "intervals") {
        let default = u32::try_from(case["default"].as_u64().expect("default")).expect("u32");
        let recommended = match &case["recommended"] {
            Value::String(text) if text == "no capabilities" => None,
            other => Some(other),
        };
        assert_eq!(
            interval_seconds(recommended, default),
            case["interval"].as_f64().expect("interval"),
            "{case}"
        );
    }
}

fn payload_for(broker: &str, account: &str, adapter: &str, spec: &Value) -> Value {
    let generated = moment("2026-12-21T04:10:00+00:00");
    match spec {
        Value::String(kind) if kind == "raise" => {
            error_payload(broker, account, generated, "RuntimeError")
        }
        Value::String(kind) if kind == "not a report" => {
            error_payload(broker, account, generated, "TypeError")
        }
        Value::Object(plan) => {
            let get = |key: &str| plan.get(key).cloned().unwrap_or_else(|| json!([]));
            let report = build_report(
                &adapter.to_lowercase(),
                account,
                generated,
                &Snapshot {
                    orders: get("broker_orders"),
                    positions: get("broker_positions"),
                    holdings: get("broker_holdings"),
                },
                &Snapshot {
                    orders: get("local_orders"),
                    positions: get("local_positions"),
                    holdings: get("local_holdings"),
                },
                plan.get("error").and_then(Value::as_str).unwrap_or(""),
            );
            if identity_matches(report.adapter_id(), report.account_id(), broker, account) {
                report.to_payload()
            } else {
                error_payload(broker, account, generated, "ValueError")
            }
        }
        other => panic!("spec {other}"),
    }
}

#[test]
fn runner_cycles_match() {
    let vectors = load("runner");
    for sequence in list(&vectors, "cycles") {
        let name = s(&sequence["name"]);
        let default =
            u32::try_from(sequence["default_interval"].as_u64().expect("default")).expect("u32");
        let intervals = sequence["adapters"].as_object().expect("adapters");
        let mut schedule = Schedule::new();
        let mut memory: BTreeMap<String, String> = BTreeMap::new();
        for step in list(sequence, "steps") {
            let now = step["now"].as_f64().expect("now");
            let force = step["force"].as_bool().unwrap_or(false);
            let filter: Option<BTreeSet<String>> = step["selectors"]
                .as_array()
                .map(|items| selector_filter(items.iter().map(s)).expect("selectors"));
            let audit_fails = step["audit_fails"].as_bool().unwrap_or(false);
            let mut reported = Vec::new();
            let mut events = Vec::new();
            for target in list(step, "targets") {
                let adapter = s(&target[0]);
                let account = s(&target[1]);
                let broker = broker_key(adapter);
                if filter
                    .as_ref()
                    .is_some_and(|f| !f.contains(&format!("{broker}:{account}")))
                {
                    continue;
                }
                let interval = interval_seconds(intervals.get(adapter), default);
                if !schedule.take_due(&broker, account, now, interval, force) {
                    continue;
                }
                let payload = payload_for(&broker, account, adapter, &target[2]);
                let normalised = normalise_payload(&payload).expect("persistable");
                let stem = format!(
                    "{}.mismatch.json",
                    history_stem(s(&normalised["adapter_id"]), s(&normalised["account_id"]))
                );
                match mismatch_step(&payload, memory.get(&stem).map_or("", String::as_str)) {
                    MismatchStep::Forget => {
                        memory.remove(&stem);
                    }
                    MismatchStep::AlreadyAudited => {}
                    MismatchStep::Audit { event, fingerprint } => {
                        if !audit_fails {
                            events.push(json!({
                                "event": "RECONCILIATION_MISMATCH",
                                "adapter_id": event.adapter_id,
                                "account_id": event.account_id,
                                "severity": event.severity,
                                "report_sha256": b32(&event.report_sha256),
                                "orders_diffs": event.orders_diffs,
                                "positions_diffs": event.positions_diffs,
                                "holdings_diffs": event.holdings_diffs,
                                "severity_counts": {
                                    "info": event.severity_counts[0],
                                    "warning": event.severity_counts[1],
                                    "critical": event.severity_counts[2],
                                },
                                "error": event.error,
                            }));
                            memory.insert(stem, fingerprint);
                        }
                    }
                }
                reported.push(payload);
            }
            assert_eq!(Value::Array(reported), step["reported"], "{name} at {now}");
            assert_eq!(Value::Array(events), step["events"], "{name} at {now}");
            let paths: Vec<&str> = memory.keys().map(String::as_str).collect();
            let expected: Vec<&str> = list(step, "memory").iter().map(s).collect();
            assert_eq!(paths, expected, "{name} at {now}");
            let booked: Vec<Value> = schedule
                .booked()
                .map(|(b, a, due)| json!([b, a, due]))
                .collect();
            assert_eq!(Value::Array(booked), step["next_due"], "{name} at {now}");
        }
    }
}

fn fault_text(fault: SnapshotFault) -> &'static str {
    match fault {
        SnapshotFault::NoSymbol => "snapshot position requires a symbol",
        SnapshotFault::NoOrderId => "snapshot order requires an order identity",
        SnapshotFault::Duplicate => "snapshot contains a duplicate position or order identity",
        SnapshotFault::QuantityNotInteger => "snapshot quantity must be an integer",
        SnapshotFault::QuantityNotWhole => "snapshot quantity must be a finite integer",
        SnapshotFault::InvalidNumber => "snapshot contains an invalid number",
        SnapshotFault::NonFinite => "snapshot contains a non-finite number",
    }
}

fn decimal_of(value: &Value) -> Decimal {
    let text = value.to_string();
    if text.contains('e') || text.contains('E') {
        Decimal::from_scientific(&text).expect("decimal")
    } else {
        text.parse().expect("decimal")
    }
}

fn observed_matches(observed: Option<&Observed>, recorded: &Value) -> bool {
    match (observed, recorded) {
        (None, Value::Null) => true,
        (Some(Observed::Quantity(q)), Value::Number(n)) => n.as_i64().map(i128::from) == Some(*q),
        (Some(Observed::Status(text)), Value::String(r)) => text == r,
        (Some(Observed::Price(p)), Value::Number(_)) => *p == decimal_of(recorded),
        _ => false,
    }
}

fn detail_text(detail: &Detail) -> String {
    match detail {
        Detail::None => String::new(),
        Detail::Key(key) => format!("key={key}"),
        Detail::Difference(d) => format!(
            "difference={:.6}",
            d.round_dp_with_strategy(6, RoundingStrategy::MidpointNearestEven)
        ),
    }
}

fn mismatch_matches(m: &Mismatch, recorded: &Value) -> bool {
    m.kind.code() == s(&recorded["kind"])
        && m.symbol == s(&recorded["symbol"])
        && m.order_id == s(&recorded["order_id"])
        && observed_matches(m.broker_value.as_ref(), &recorded["broker_value"])
        && observed_matches(m.local_value.as_ref(), &recorded["local_value"])
        && detail_text(&m.detail) == s(&recorded["detail"])
}

#[test]
fn snapshot_comparisons_match_the_engine() {
    let vectors = load("positions");
    for case in list(&vectors, "compare") {
        let name = s(&case["name"]);
        let tolerance = Tolerance::new(decimal_of(&case["tolerance"])).expect("tolerance");
        let result = if s(&case["surface"]) == "positions" {
            compare_positions(rows(&case["broker"]), rows(&case["local"]), tolerance)
        } else {
            compare_orders(rows(&case["broker"]), rows(&case["local"]))
        };
        match (&result, &case["error"]) {
            (Err(fault), Value::String(error)) => assert_eq!(fault_text(*fault), error, "{name}"),
            (Ok(comparison), Value::Null) => {
                assert_eq!(
                    Some(comparison.checked as u64),
                    case["checked"].as_u64(),
                    "{name}"
                );
                let recorded = list(case, "mismatches");
                assert_eq!(comparison.mismatches.len(), recorded.len(), "{name}");
                for (m, r) in comparison.mismatches.iter().zip(recorded) {
                    assert!(mismatch_matches(m, r), "{name}: {m:?} against {r}");
                }
            }
            _ => panic!("{name}: {result:?} against {}", case["error"]),
        }
    }
    for case in list(&vectors, "tolerances") {
        let accepted = case["accepted"].as_bool().expect("accepted");
        match &case["tolerance"] {
            Value::Number(_) => {
                assert_eq!(
                    Tolerance::new(decimal_of(&case["tolerance"])).is_ok(),
                    accepted,
                    "{case}"
                );
            }
            // Not a finite number: no Decimal holds it, so none reaches here.
            _ => assert!(!accepted, "{case}"),
        }
    }
    for case in list(&vectors, "background") {
        let name = s(&case["name"]);
        let closes: Vec<Value> = if case["broker"] == "raise" {
            Vec::new()
        } else {
            match compare_positions(
                rows(&case["broker"]),
                rows(&case["local"]),
                Tolerance::default(),
            ) {
                Ok(comparison) => external_closes(&comparison)
                    .into_iter()
                    .map(|(symbol, q)| json!([symbol, i64::try_from(q).expect("i64")]))
                    .collect(),
                Err(_) => {
                    assert_eq!(s(&case["error"]), "snapshot read or validation failed");
                    Vec::new()
                }
            }
        };
        assert_eq!(Value::Array(closes), case["closed"], "{name}");
    }
}

fn contract(args: &Value) -> Contract {
    Contract::new(
        s(&args["symbol"]),
        s(&args["exchange"]),
        s(&args["product"]),
    )
}

/// A Python `int` (not a bool or float) as i128.
fn int_arg(value: &Value) -> Option<i128> {
    value
        .as_i64()
        .map(i128::from)
        .filter(|_| value.is_i64() || value.is_u64())
}

#[test]
fn reduce_only_rules_match_the_engine() {
    let vectors = load("reduce_only");
    for case in list(&vectors, "classify") {
        let name = s(&case["name"]);
        let contract = contract(&case["contract"]);
        let action = s(&case["action"]);
        let positions = rows(&case["positions"]);
        let ours = rows(&case["our_orders"]);
        let broker = case["broker_orders"].as_array().map(Vec::as_slice);
        let live = case["live"].as_bool().expect("live");
        let expected: Vec<Value> = list(case, "decision").clone();
        let got = match (int_arg(&case["quantity"]), int_arg(&case["extra_pending"])) {
            (Some(quantity), Some(extra)) => {
                let books = Books {
                    positions,
                    our_orders: ours,
                    broker_orders: broker,
                };
                let d = classify_reduce_only(&contract, action, quantity, books, live, extra);
                vec![
                    json!(d.qualifies),
                    json!(i64::try_from(d.open_quantity).expect("i64")),
                    json!(i64::try_from(d.pending_exits).expect("i64")),
                    json!(i64::try_from(d.cap).expect("i64")),
                ]
            }
            // Not a Python int: refused before anything is read.
            _ => vec![json!(false), json!(0), json!(0), json!(0)],
        };
        assert_eq!(got, expected, "{name}");
        let own_extra = int_arg(&case["extra_pending"]).unwrap_or(0);
        assert_eq!(
            own_exit_already_pending(&contract, action, positions, ours, own_extra),
            case["own_exit_pending"].as_bool().expect("own"),
            "{name}"
        );
    }
    let exit = Contract::new("NIFTY26DEC24000CE", "NFO", "NRML");
    for case in list(&vectors, "pending") {
        let mut seen: BTreeSet<String> = case["seen"]
            .as_array()
            .map(|ids| ids.iter().map(|id| s(id).to_owned()).collect())
            .unwrap_or_default();
        let total = pending_exit_quantity(rows(&case["orders"]), &exit, "SELL", &mut seen);
        assert_eq!(
            Some(total),
            int_arg(&case["pending"]),
            "{}",
            s(&case["name"])
        );
        if let Some(after) = case["seen_after"].as_array() {
            let after: BTreeSet<String> = after.iter().map(|id| s(id).to_owned()).collect();
            assert_eq!(seen, after, "{}", s(&case["name"]));
        }
    }
    for case in list(&vectors, "contract_keys") {
        let args: Vec<&str> = list(case, "args").iter().map(s).collect();
        let key = ContractKey::new(
            args[0],
            args[1],
            args[2],
            &Contract::new(args[3], args[4], args[5]),
        );
        match (&key, &case["key"]) {
            (Ok(key), Value::Array(expected)) => {
                let got = [
                    &key.mode,
                    &key.adapter,
                    &key.account,
                    &key.symbol,
                    &key.exchange,
                    &key.product,
                ];
                let expected: Vec<&str> = expected.iter().map(s).collect();
                assert_eq!(got.to_vec(), expected, "{case}");
            }
            (Err(_), Value::Null) => assert_eq!(s(&case["error"]), "broker_selector_invalid"),
            _ => panic!("{case}"),
        }
    }
    let key = ContractKey::new("live", "upstox", "A1", &exit).expect("key");
    for sequence in list(&vectors, "reservations") {
        let name = s(&sequence["name"]);
        let mut holds = ExitHolds::new();
        for step in list(sequence, "steps") {
            let step = step.as_array().expect("step");
            let n = |i: usize| int_arg(&step[i]).expect("int");
            let (reserved, bound) = match s(&step[0]) {
                "reserve" => {
                    holds.reserve(&key, n(1));
                    (&step[2], &step[3])
                }
                "release" => {
                    holds.release(&key, n(1));
                    (&step[2], &step[3])
                }
                "note" => {
                    holds.note(&key, s(&step[1]), n(2), n(3));
                    (&step[4], &step[5])
                }
                "reconcile" => {
                    holds.reconcile(&key, step[1].as_array().map(Vec::as_slice));
                    (&step[3], &step[4])
                }
                other => panic!("{other}"),
            };
            assert_eq!(
                Some(holds.reserved(&key)),
                int_arg(reserved),
                "{name}: {step:?}"
            );
            let got: Vec<Value> = holds
                .bound(&key)
                .iter()
                .map(|b| {
                    json!([
                        b.order_id,
                        i64::try_from(b.quantity).expect("i64"),
                        i64::try_from(b.position_net).expect("i64"),
                        b.covered
                    ])
                })
                .collect();
            assert_eq!(&Value::Array(got), bound, "{name}: {step:?}");
        }
    }
}

#[test]
fn session_rules_match_the_gateway() {
    let vectors = load("session");
    for case in list(&vectors, "reset") {
        let reset = next_daily_reset(moment(s(&case["now"])));
        assert_eq!(
            reset.unix_timestamp() as f64 + f64::from(reset.nanosecond()) / 1e9,
            case["reset"].as_f64().expect("reset"),
            "{case}"
        );
        assert_eq!(reset.offset(), flinttrade_core::ist::IST);
    }
    for case in list(&vectors, "expiring") {
        assert_eq!(
            is_expiring_soon(
                case["expires_at"].as_f64().expect("expires"),
                case["now"].as_f64().expect("now"),
                case["leeway"].as_i64().expect("leeway"),
            ),
            case["expiring"].as_bool().expect("expiring"),
            "{case}"
        );
    }
    for case in list(&vectors, "read_only") {
        assert_eq!(
            is_read_only(
                case["lifetime"].as_bool().expect("lifetime"),
                case["until"].as_f64(),
                case["now"].as_f64().expect("now"),
            ),
            case["read_only"].as_bool().expect("read_only"),
            "{case}"
        );
    }
    for case in list(&vectors, "status") {
        let expires = match &case["expires_at"] {
            Value::Number(n) => n.as_f64(),
            Value::String(text) if text == "inf" => Some(f64::INFINITY),
            Value::String(text) if text == "nan" => Some(f64::NAN),
            _ => None,
        };
        assert_eq!(
            status(expires, case["now"].as_f64().expect("now")).code(),
            s(&case["status"]),
            "{case}"
        );
    }
}
