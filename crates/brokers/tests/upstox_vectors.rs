//! What goes to Upstox for an order, against the cases in
//! `vectors/upstox_writes.json`. Bodies are compared as JSON values, numbers
//! by value.

use std::collections::BTreeMap;

use flinttrade_brokers::WriteError;
use flinttrade_brokers::gated::PlaceFields;
use flinttrade_brokers::transport::{Method, Request, Response};
use flinttrade_brokers::upstox::mapping::{
    broker_error, cancel_request, modify_request, order_ids,
};
use flinttrade_brokers::upstox::{InstrumentResolver, build_place};
use flinttrade_core::safety::gate::Value as GateValue;
use serde_json::Value;

const VECTORS: &str = include_str!("vectors/upstox_writes.json");

struct Fixed(String);

impl InstrumentResolver for Fixed {
    fn instrument_key(&self, _symbol: &str, _exchange: &str) -> Option<String> {
        Some(self.0.clone())
    }
}

fn text(case: &Value, key: &str) -> String {
    case[key].as_str().unwrap_or_default().to_owned()
}

fn place_fields(order: &Value) -> PlaceFields {
    PlaceFields {
        symbol: text(order, "symbol"),
        action: text(order, "action"),
        exchange: text(order, "exchange"),
        product: text(order, "product"),
        pricetype: text(order, "pricetype"),
        quantity: text(order, "quantity"),
        price: text(order, "price"),
        trigger_price: text(order, "trigger_price"),
        disclosed_quantity: text(order, "disclosed_quantity"),
        variety: text(order, "variety"),
        validity: order["validity"].as_str().map(str::to_owned),
        market_protection: order["market_protection"].as_bool(),
        stop_loss_price: text(order, "stop_loss_price"),
        target_price: text(order, "target_price"),
        trailing_jump: text(order, "trailing_jump"),
        exit_only: order["exit_only"].as_bool().unwrap_or(false),
    }
}

fn gate_value(value: &Value) -> GateValue {
    match value {
        Value::Null => GateValue::Null,
        Value::Bool(flag) => GateValue::Bool(*flag),
        Value::Number(number) => GateValue::Int(i128::from(number.as_i64().expect("whole number"))),
        Value::String(text) => GateValue::Text(text.clone()),
        Value::Array(items) => GateValue::List(items.iter().map(gate_value).collect()),
        Value::Object(fields) => GateValue::Map(
            fields
                .iter()
                .map(|(key, value)| (key.clone(), gate_value(value)))
                .collect(),
        ),
    }
}

fn same_json(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|other| same_json(value, other)))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same_json(x, y))
        }
        (a, b) => a == b,
    }
}

fn path_of(call: &str) -> &'static str {
    match call {
        "place_order" | "place_order_v3" => "/v3/order/place",
        "modify_order" => "/v3/order/modify",
        other => panic!("unexpected call {other}"),
    }
}

/// The recorded request in its version 3 form: a place says `slice`, and a
/// modify leaves out a quantity it does not change.
fn version_3(expect: &Value, exit_only: bool) -> Value {
    let mut params = expect["params"].clone();
    let fields = params.as_object_mut().unwrap();
    match expect["call"].as_str().unwrap() {
        "place_order" => {
            fields.insert("slice".to_owned(), Value::Bool(exit_only));
        }
        "modify_order" => {
            fields.retain(|key, value| {
                !(matches!(key.as_str(), "quantity" | "disclosed_quantity")
                    && value.as_i64() == Some(0))
            });
        }
        _ => {}
    }
    params
}

fn check_body(note: &str, request: &Request, expect: &Value, exit_only: bool) {
    assert_eq!(
        request.path,
        path_of(expect["call"].as_str().unwrap()),
        "{note}"
    );
    let body: Value = serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
    let params = version_3(expect, exit_only);
    assert!(same_json(&body, &params), "{note}: body {body} != {params}");
}

fn check_place(case: &Value) {
    let note = text(case, "note");
    let order = place_fields(&case["order"]);
    let resolver = Fixed(text(case, "instrument_key"));
    let built = build_place(&resolver, &order, &text(case, "tag"));
    let expect = &case["want"];
    match (expect.get("error"), expect.get("call")) {
        (Some(error), None) => {
            let code = error.as_str().unwrap();
            assert_eq!(built.map_err(|e| e.code()), Err(code), "{note}");
        }
        (error, Some(_)) => {
            let request = built.unwrap_or_else(|e| panic!("{note}: {e:?}"));
            assert_eq!(request.method, Method::Post, "{note}");
            check_body(&note, &request, expect, order.exit_only);
            let ids = order_ids(&case["reply"]);
            match error {
                Some(_) => assert_eq!(ids, Err(WriteError::AckInvalid), "{note}"),
                None => {
                    let want: Vec<String> = serde_json::from_value(expect["ids"].clone()).unwrap();
                    assert_eq!(ids, Ok(want), "{note}");
                }
            }
        }
        _ => panic!("{note}: malformed case"),
    }
}

fn check_modify(case: &Value) {
    let note = text(case, "note");
    let changes: BTreeMap<String, GateValue> = case["changes"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| (key.clone(), gate_value(value)))
        .collect();
    let built = modify_request(&text(case, "order_id"), &changes);
    let expect = &case["want"];
    if let Some(error) = expect.get("error") {
        let code = error.as_str().unwrap();
        assert_eq!(built.map_err(|e| e.code()), Err(code), "{note}");
    } else {
        let request = built.unwrap_or_else(|e| panic!("{note}: {e:?}"));
        assert_eq!(request.method, Method::Put, "{note}");
        check_body(&note, &request, expect, false);
    }
}

fn check_cancel(case: &Value) {
    let note = text(case, "note");
    let request = cancel_request(&text(case, "order_id")).unwrap();
    let expect = &case["want"];
    assert_eq!(request.method, Method::Delete);
    if expect["call"] == "cancel_gtt_order" {
        assert_eq!(request.path, "/v3/order/gtt/cancel", "{note}");
        let body: Value = serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
        assert_eq!(body, expect["params"], "{note}");
        return;
    }
    assert_eq!(expect["call"], "cancel_order", "{note}");
    assert_eq!(request.path, "/v3/order/cancel");
    assert_eq!(
        request.query,
        vec![("order_id", expect["params"].as_str().unwrap().to_owned())],
        "{note}"
    );
}

fn check_ack(case: &Value) {
    let note = text(case, "note");
    let expect = &case["want"];
    let ids = order_ids(&case["reply"]);
    if expect.get("error").is_some() {
        assert_eq!(ids, Err(WriteError::AckInvalid), "{note}");
    } else {
        let want: Vec<String> = serde_json::from_value(expect["ids"].clone()).unwrap();
        assert_eq!(ids, Ok(want), "{note}");
    }
}

fn check_error(case: &Value) {
    let note = text(case, "note");
    let response = Response {
        status: u16::try_from(case["status"].as_u64().unwrap()).unwrap(),
        reason: text(case, "reason"),
        body: text(case, "body"),
    };
    let expect = &case["want"];
    let WriteError::Broker {
        kind,
        broker_code,
        message,
        status,
    } = broker_error(&response)
    else {
        panic!("{note}: not a broker error");
    };
    assert_eq!(kind.code(), text(expect, "error"), "{note}");
    assert_eq!(status, response.status, "{note}");
    assert_eq!(broker_code, text(expect, "broker_code"), "{note}");
    assert_eq!(message, text(expect, "message"), "{note}");
}

#[test]
fn upstox_write_vectors() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for case in cases {
        let kind = text(case, "kind");
        match kind.as_str() {
            "place" => check_place(case),
            "modify" => check_modify(case),
            "cancel" => check_cancel(case),
            "ack" => check_ack(case),
            "error" => check_error(case),
            other => panic!("unknown kind {other}"),
        }
        *seen.entry(kind).or_default() += 1;
    }
    let counts: BTreeMap<String, usize> =
        serde_json::from_value(vectors["counts"].clone()).unwrap();
    assert_eq!(seen, counts);
    assert!(cases.len() > 150, "{} cases", cases.len());
}
