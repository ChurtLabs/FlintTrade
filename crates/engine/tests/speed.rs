//! How long the engine takes over a Practice order and over the stop button,
//! with everything it saves on disk. Run by hand or by the nightly speed run
//! (`scripts/measure-desk.py`), in a release build:
//!
//! ```text
//! cargo test --release -p flinttrade-engine --test speed -- --ignored --nocapture
//! ```
//!
//! It covers every check and save between the request and the answer. The
//! desk, the connection to the engine and a broker are not in it.

mod support;

use std::time::Instant;

use flinttrade_core::Decimal;
use http::StatusCode;
use serde_json::json;
use support::*;

const CONTRACTS: usize = 250;
const STOPS: usize = 50;

/// The time, in milliseconds, that `share` of the runs were within.
fn within(times: &mut [f64], share: f64) -> f64 {
    times.sort_by(f64::total_cmp);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::cast_sign_loss
    )]
    let place = (times.len() as f64 * share).ceil() as usize;
    times[place - 1]
}

#[test]
#[ignore = "a measurement, for a release build"]
fn how_long_an_order_and_the_stop_button_take() {
    // The build folder's disk: the system's temporary folder may be memory.
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("folder");
    let account = saved_account(dir.path());
    let (engine, world) = engine_with(dir.path(), &account, &dir.path().join("limits.json"));
    let token = practice_token();

    let mut orders = Vec::new();
    for contract in 0..CONTRACTS {
        let symbol = format!("SHARE{contract}");
        // Sold at a profit: a row of losses would pause new orders.
        for (side, price) in [("BUY", "100"), ("SELL", "110")] {
            engine.on_tick("NSE", &symbol, d(price), open_market());
            world.with(|w| w.monotonic += Decimal::ONE);
            let mut body = market(side, 1);
            body["symbol"] = json!(symbol);
            let request = post(PLACE, Some(&token), &body);
            let begun = Instant::now();
            let answer = engine.handle(&request);
            orders.push(begun.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
            assert_eq!(answer.body["order_status"], "COMPLETE");
        }
    }

    // From the press to the first order refused, each on its own workspace.
    let mut stops = Vec::new();
    for _ in 0..STOPS {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("folder");
        let account = saved_account(dir.path());
        let (engine, _world) = engine_with(dir.path(), &account, &dir.path().join("limits.json"));
        engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
        let press = post(KILL, Some(&token), &json!({"action": "stop"}));
        let order = post(PLACE, Some(&token), &market("BUY", 1));
        let begun = Instant::now();
        let stopped = engine.handle(&press);
        let refused = engine.handle(&order);
        stops.push(begun.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(stopped.status, StatusCode::OK, "{:?}", stopped.body);
        assert_eq!(refused.code(), "kill_switch_active", "{:?}", refused.body);
    }

    let figures = json!({
        "order_p95_ms": within(&mut orders, 0.95),
        "order_p99_ms": within(&mut orders, 0.99),
        "stop_ms": within(&mut stops, 1.0),
    });
    eprintln!("{figures}");
    if let Some(file) = std::env::var_os("FLINTTRADE_SPEED_OUT") {
        std::fs::write(file, figures.to_string()).expect("written");
    }
}
