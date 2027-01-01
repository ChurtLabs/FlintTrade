//! Tests of a strategy that chooses options, through the running host: a
//! local server stands in for Upstox.

#[path = "support/feed.rs"]
mod feed;
mod support;
#[path = "support/upstox.rs"]
mod upstox;

use std::sync::Arc;
use std::time::Duration;

use flinttrade_engine::market::Exchange;
use flinttrade_feed::listed::Listed;
use flinttrade_host::history::History;
use flinttrade_host::listed::ListedBook;
use flinttrade_host::nse_days::DailyRoutes;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::strategy_tests::{Download, StrategyTests};
use flinttrade_strategy::code;
use serde_json::{Value, json};
use time::macros::date;
use upstox::Running;

/// Sells both options on the day's first candle, each with its own stop.
const STRADDLE: &str = r#"strategy("Straddle", candle="15m", holding="overnight")

def on_candle():
    if position == 0 and new_day:
        sell(lots=1, option=call(0, "week"), stop_percent=30, id="CE")
        sell(lots=1, option=put(0, "week"), stop_percent=30, id="PE")
"#;

const OPTIONS: &str = "/v2/expired-instruments/option/contract";
const CANDLES: &str = "/v2/expired-instruments/historical-candle/";
const EXPIRIES: &str = "/v2/expired-instruments/expiries";
const SPOT: &str = "/v3/historical-candle/NSE_INDEX";

async fn host() -> Running {
    let book = Arc::new(ListedBook::default());
    let file = json!([
        {"segment": "NSE_INDEX", "instrument_type": "INDEX", "name": "Nifty 50",
         "trading_symbol": "NIFTY", "instrument_key": "NSE_INDEX|Nifty 50"},
        {"segment": "NSE_EQ", "isin": "INE154A01025", "name": "ITC LTD", "trading_symbol": "ITC",
         "instrument_key": "NSE_EQ|INE154A01025"},
        {"segment": "NSE_FO", "instrument_type": "CE", "instrument_key": "NSE_FO|9",
         "underlying_symbol": "NIFTY", "underlying_key": "NSE_INDEX|Nifty 50", "lot_size": 65,
         "strike_price": 26000, "expiry": 1_798_482_600_000_i64},
    ]);
    let listed = Listed::from_upstox(file.to_string().as_bytes()).expect("file");
    book.load(Exchange::Nse, date!(2026 - 12 - 18), listed);
    Running::start(|host, address, rig, workspace| {
        let clock = Arc::clone(&rig.clock) as Arc<dyn Clock>;
        let files = DailyRoutes::new(address, address, Arc::clone(&clock), workspace);
        let history = History::new(address, Arc::clone(&book), clock, workspace)
            .and_then(|history| history.with_accounts(Arc::clone(&rig.service)))
            .expect("history");
        let download = Download {
            url: "http://127.0.0.1:9/python",
            bytes: 1,
            sha256: [0; 32],
        };
        let tests = StrategyTests::new(
            Arc::new(history),
            (book, files.expect("files")),
            workspace,
            workspace.join("none"),
            [download; 2],
        );
        host.with_strategy_tests(tests.expect("tests"))
    })
    .await
}

/// An hour of minutes from 09:15 on Tuesday 24 November 2026, by `price`.
fn hour(price: impl Fn(i64) -> i64) -> Value {
    let rows = (0..60).rev().map(|minute| {
        let at = 15 + minute;
        let price = price(minute);
        let time = format!("2026-11-24T{:02}:{:02}:00+05:30", 9 + at / 60, at % 60);
        json!([time, price, price, price, price, 65, 0])
    });
    json!({ "candles": rows.collect::<Vec<_>>() })
}

fn with_prices(host: &Running) {
    let option = |strike: u32, kind: &str, token: u32| {
        json!({
            "expiry": "2026-11-24", "instrument_key": format!("NSE_FO|{token}|24-11-2026"),
            "lot_size": 75, "instrument_type": kind, "strike_price": strike,
        })
    };
    host.set(EXPIRIES, 200, &json!(["2026-11-17", "2026-11-24"]));
    host.set(
        OPTIONS,
        200,
        &json!([
            option(25950, "CE", 1),
            option(25950, "PE", 2),
            option(26000, "CE", 3),
            option(26000, "PE", 4),
            option(26050, "CE", 5),
            option(26050, "PE", 6),
        ]),
    );
    host.set(SPOT, 200, &hour(|_| 26_010));
    // The call is stopped in the third candle, at 130.
    let call = hour(|minute| if minute < 30 { 100 } else { 130 });
    host.set(&format!("{CANDLES}NSE_FO%7C3%7C"), 200, &call);
    host.set(&format!("{CANDLES}NSE_FO%7C4%7C"), 200, &hour(|_| 90));
}

fn body(rules: &str, from: &str) -> Value {
    json!({
        "instrument": "NSE_INDEX:Nifty 50", "from": from, "to": "2026-11-24",
        "strategy": code::read(rules).expect("rules"), "money": 100_000,
    })
}

async fn test(host: &Running, body: &Value) -> Value {
    let path = "/api/v1/strategy-tests";
    let (status, answer) = host.ask("POST", path, body).await;
    assert_eq!(status, 202, "{answer}");
    let path = format!("{path}/{}", answer["data"]["id"]);
    for _ in 0..500 {
        let (_, answer) = host.get(&path).await;
        let state = answer["data"]["state"].as_str().expect("state");
        if ["done", "failed"].contains(&state) {
            return answer["data"].clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("it never ended");
}

#[tokio::test(flavor = "multi_thread")]
async fn each_entry_trades_the_option_of_its_moment() {
    let host = host().await;
    with_prices(&host);
    host.sign_in().await;
    let shown = test(&host, &body(STRADDLE, "2026-11-24")).await;
    assert_eq!(shown["state"], "done", "{shown:#}");
    let result = &shown["result"];
    let trades = result["trades"].as_array().expect("trades");
    let told: Vec<_> = trades
        .iter()
        .map(|trade| {
            json!([
                trade["symbol"],
                trade["side"],
                trade["units"],
                trade["entry_price"],
                trade["exit_price"],
                trade["exit_reason"]
            ])
        })
        .collect();
    assert_eq!(
        told,
        [json!([
            "NIFTY 24 Nov 2026 26000 CE",
            "sell",
            "75",
            "100",
            "130",
            "stop"
        ])],
        "{result:#}"
    );
    assert_eq!(trades[0]["entry_time"], "2026-11-24T09:30:00+05:30");
    assert_eq!(trades[0]["exit_time"], "2026-11-24T09:45:00+05:30");
    // The day's candles end before the put expires.
    assert_eq!(result["open_units"], "75");
    assert_eq!(result["options"], 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn says_why_the_options_of_a_day_are_not_known() {
    let host = host().await;
    with_prices(&host);
    let shown = test(&host, &body(STRADDLE, "2026-11-24")).await;
    assert_eq!(shown["error"], "history_sign_in_needed", "{shown}");

    host.sign_in().await;
    let shown = test(&host, &body(STRADDLE, "2026-11-16")).await;
    assert_eq!(shown["error"], "options_too_old", "{shown}");
    assert_eq!(shown["message"], "The first day is 2026-11-17.");

    let mut share = body(STRADDLE, "2026-11-24");
    share["instrument"] = json!("NSE:INE154A01025");
    host.set("/v3/historical-candle/NSE_EQ", 200, &hour(|_| 400));
    let shown = test(&host, &share).await;
    assert_eq!(shown["error"], "no_options", "{shown}");

    let far = "strategy(\"Far\", candle=\"15m\", holding=\"overnight\")\n\ndef on_candle():\n    if new_day:\n        buy(lots=1, option=call(9, \"week\"))\n";
    let shown = test(&host, &body(far, "2026-11-24")).await;
    assert_eq!(
        shown["result"]["refused"],
        json!({"no_such_option": 1}),
        "{shown}"
    );
}
