//! Dhan's binary market feed: golden vectors recorded from the Python
//! decoder before it moved to this crate.
//!
//! `tests/vectors/feed/dhan.json` holds each packet as hex, what Python
//! answered and what the Rust port answers (`expected`), in the dict shapes
//! the Python adapter still hands on. They differ only on cases that name a
//! row of the Known-failures register in docs/RUST.md.

use std::path::Path;

use flinttrade_core::brokers::dhan_feed::{self, DepthMessage, Ohlc, Tick, TickDetail};
use flinttrade_core::codes::Exchange;
use rust_decimal::Decimal;
use serde_json::{Map, Value, json};

fn number(value: Decimal) -> Value {
    let float: f64 = value.to_string().parse().expect("decimal as float");
    json!(float)
}

fn exchange(value: Option<Exchange>) -> Value {
    json!(value.map_or("", Exchange::code))
}

fn put_ohlc(map: &mut Map<String, Value>, ohlc: &Ohlc) {
    map.insert("open".into(), number(ohlc.open));
    map.insert("close".into(), number(ohlc.close));
    map.insert("high".into(), number(ohlc.high));
    map.insert("low".into(), number(ohlc.low));
}

fn tick(tick: &Tick) -> Value {
    let mut map = Map::new();
    map.insert("code".into(), json!(tick.code));
    map.insert("security_id".into(), json!(tick.security_id.to_string()));
    map.insert("exchange".into(), exchange(tick.exchange));
    map.insert("ltp".into(), number(tick.ltp));
    match &tick.detail {
        TickDetail::Ticker => {}
        TickDetail::Quote { volume, ohlc } => {
            map.insert("volume".into(), json!(volume));
            put_ohlc(&mut map, ohlc);
        }
        TickDetail::Full {
            volume,
            open_interest,
            ohlc,
            depth,
        } => {
            map.insert("volume".into(), json!(volume));
            map.insert("oi".into(), json!(open_interest));
            put_ohlc(&mut map, ohlc);
            let levels: Vec<Value> = depth
                .iter()
                .map(|level| {
                    json!({
                        "bid_quantity": level.bid_quantity,
                        "ask_quantity": level.ask_quantity,
                        "bid_orders": level.bid_orders,
                        "ask_orders": level.ask_orders,
                        "bid_price": number(level.bid_price),
                        "ask_price": number(level.ask_price),
                    })
                })
                .collect();
            map.insert("depth".into(), Value::Array(levels));
        }
    }
    Value::Object(map)
}

fn depth(message: &DepthMessage) -> Value {
    let rows: Vec<Value> = message
        .depth
        .iter()
        .map(|row| json!({"price": number(row.price), "quantity": row.quantity, "orders": row.orders}))
        .collect();
    json!({
        "code": message.code,
        "side": message.side.code(),
        "security_id": message.security_id.to_string(),
        "exchange": exchange(message.exchange),
        "rows": message.rows,
        "depth": rows,
    })
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).expect("hex packet"))
        .collect()
}

#[test]
fn dhan_feed_replays_its_golden_vectors() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let register = std::fs::read_to_string(root.join("../../docs/RUST.md")).expect("docs/RUST.md");
    let text = std::fs::read_to_string(root.join("tests/vectors/feed/dhan.json")).expect("vectors");
    let data: Value = serde_json::from_str(&text).expect("vector JSON");
    let cases = data["cases"].as_array().expect("cases");
    assert!(cases.len() > 200, "too few cases");
    let mut failures = Vec::new();
    for case in cases {
        let packet = hex(case["packet"].as_str().expect("packet"));
        let got = match case["kind"].as_str().expect("kind") {
            "tick" => dhan_feed::decode_tick(&packet)
                .as_ref()
                .map_or(Value::Null, tick),
            "depth" => Value::Array(dhan_feed::decode_depth(&packet).iter().map(depth).collect()),
            other => panic!("unknown kind {other}"),
        };
        if got != case["expected"] {
            failures.push(format!(
                "{}: expected {} got {got}",
                case["note"], case["expected"]
            ));
        }
        match case.get("register").and_then(Value::as_str) {
            Some(key) => assert!(
                register.contains(&format!("`{key}`")),
                "register row `{key}` is missing from docs/RUST.md"
            ),
            None => assert_eq!(
                case["python"], case["expected"],
                "{} differs from Python without a register row",
                case["note"]
            ),
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
