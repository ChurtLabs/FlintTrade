//! Tests of option strategies through the running host: a local server
//! stands in for Upstox, and for the exchanges' files, of which it has none.

#[path = "support/feed.rs"]
mod feed;
mod support;
#[path = "support/upstox.rs"]
mod upstox;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::data::bar::Bar;
use flinttrade_core::data::time::BarInterval;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::market::Exchange;
use flinttrade_feed::listed::Listed;
use flinttrade_host::history::History;
use flinttrade_host::listed::ListedBook;
use flinttrade_host::nse_days::DailyRoutes;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::strategy_tests::{Download, StrategyTests};
use flinttrade_store::candles::{Candles, Downloaded, Series};
use serde_json::{Value, json};
use time::macros::{date, time};
use time::{Date, Time};
use upstox::Running;

const TESTS: &str = "/api/v1/strategy-tests";
const OPTIONS: &str = "/v2/expired-instruments/option/contract";
const CANDLES: &str = "/v2/expired-instruments/historical-candle/";
const EXPIRIES: &str = "/v2/expired-instruments/expiries";
const MONDAY: Date = date!(2026 - 11 - 23);
const TUESDAY: Date = date!(2026 - 11 - 24);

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
    let host = Running::start(|host, address, rig, workspace| {
        let clock = || Arc::clone(&rig.clock) as Arc<dyn Clock>;
        let history = History::new(address, Arc::clone(&book), clock(), workspace)
            .and_then(|history| history.with_accounts(Arc::clone(&rig.service)))
            .expect("history");
        let files = DailyRoutes::new(address, address, clock(), workspace).expect("files");
        let download = || Download {
            url: "",
            sha256: [0; 32],
            bytes: 0,
        };
        let tests = StrategyTests::new(
            Arc::new(history),
            (book, files),
            workspace,
            PathBuf::new(),
            [download(), download()],
        );
        host.with_strategy_tests(tests.expect("tests"))
    })
    .await;
    for day in [MONDAY, TUESDAY] {
        keep_index(&host, day, BarInterval::from_code("1m").expect("minute"));
        keep_index(&host, day, BarInterval::DAY);
    }
    host.set(EXPIRIES, 200, &json!(["2026-11-24", "2026-11-10"]));
    let option = |strike: u32, kind: &str, token: u32| {
        json!({
            "name": "NIFTY", "segment": "NSE_FO", "exchange": "NSE", "expiry": "2026-11-24",
            "instrument_key": format!("NSE_FO|{token}|24-11-2026"), "lot_size": 65,
            "instrument_type": kind, "underlying_key": "NSE_INDEX|Nifty 50",
            "underlying_symbol": "NIFTY", "strike_price": strike,
        })
    };
    host.set(
        OPTIONS,
        200,
        &json!([
            option(26000, "CE", 71),
            option(26000, "PE", 72),
            option(26500, "CE", 73)
        ]),
    );
    for (token, entry, exit) in [(71, 100, 80), (72, 110, 100)] {
        let of = format!("{CANDLES}NSE_FO%7C{token}%7C24-11-2026");
        // Asked for Tuesday alone, there is nothing.
        let none = json!({"candles": []});
        host.set(&format!("{of}/1minute/{TUESDAY}/{TUESDAY}"), 200, &none);
        host.set(
            &of,
            200,
            &json!({"candles": [
                ["2026-11-23T15:15:00+05:30", exit, exit, exit, exit, 6500, 0],
                ["2026-11-23T09:20:00+05:30", entry, entry, entry, entry, 6500, 0],
            ]}),
        );
    }
    host
}

/// A day on which the index stood at 26,010 and closed at 26,030.
fn keep_index(host: &Running, day: Date, interval: BarInterval) {
    let d = Decimal::from;
    let candle = |from: Time, to: Time, close: i64| Downloaded {
        open_at: IstDateTime::new(day, from),
        end_at: IstDateTime::new(day, to),
        bar: Bar {
            open: d(26_010),
            high: d(26_030),
            low: d(26_010),
            close: d(close),
            volume: None,
            oi: None,
        },
    };
    let candles = if interval.is_daily() {
        vec![candle(Time::MIDNIGHT, time!(15:30), 26_030)]
    } else {
        (0..375)
            .map(|at| {
                let from = time!(9:15) + time::Duration::minutes(at);
                candle(from, from + time::Duration::MINUTE, 26_010)
            })
            .collect()
    };
    let series = Series {
        contract: "NSE_INDEX:Nifty 50",
        interval,
        source: "upstox",
    };
    let at = IstDateTime::new(date!(2026 - 12 - 1), time!(9:00));
    Candles::open(host.dir.path())
        .expect("a store")
        .save(series, (day, day), at, &candles)
        .expect("kept");
}

fn straddle(leave: &str) -> Value {
    json!({
        "underlying": "NFO:NIFTY", "from": "2026-11-23", "to": "2026-11-24",
        "shape": "short_straddle", "enter": "09:20", "leave": leave,
        "slippage_percent": "0",
    })
}

async fn tested(host: &Running, ask: &Value) -> Value {
    let (status, started) = host.post(&format!("{TESTS}/options"), ask).await;
    assert_eq!(status, 202, "{started}");
    ended(host, &started).await
}

async fn ended(host: &Running, started: &Value) -> Value {
    let path = format!("{TESTS}/{}", started["data"]["id"]);
    for _ in 0..500 {
        let (status, answer) = host.get(&path).await;
        assert_eq!(status, 200, "{answer}");
        let state = answer["data"]["state"].as_str().expect("a state");
        if !matches!(state, "prices" | "running") {
            return answer["data"].clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the test did not end");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_straddle_is_tested_on_the_options_of_its_day() {
    let host = host().await;
    let refused = tested(&host, &straddle("15:15")).await;
    assert_eq!(refused["error"], "history_sign_in_needed");

    host.sign_in().await;
    let answer = tested(&host, &straddle("15:15")).await;
    assert_eq!(answer["state"], "done", "{answer}");
    let result = &answer["result"];
    assert_eq!(result["kind"], "options");
    assert_eq!(result["rounds"].as_array().map(Vec::len), Some(1));
    let round = &result["rounds"][0];
    // A tick is lost on each of the four trades.
    assert_eq!(round["premium"], "13643.50");
    assert_eq!(round["gross"], "1937.00");
    assert_eq!(round["ended"], "time");
    assert_eq!(round["expiry"], "2026-11-24");
    assert_eq!(round["legs"][0]["symbol"], "NIFTY24NOV2626000CE");
    assert_eq!(round["legs"][0]["units"], 65);
    // On Tuesday the options have no candles.
    assert_eq!(result["skipped"], json!({"no_price": 1}));
    assert_eq!(result["brokerage_left_out"], 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_held_to_the_expiry_settles_at_the_close_when_the_exchange_says_nothing() {
    let host = host().await;
    host.sign_in().await;
    let answer = tested(&host, &straddle("expiry")).await;
    let result = &answer["result"];
    let round = &result["rounds"][0];
    assert_eq!(round["ended"], "expiry", "{answer}");
    // The call is worth 30 and the put nothing.
    assert_eq!(round["gross"], "11693.50");
    assert_eq!(round["legs"][1]["exit"], "0");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_wheel_says_which_money_it_lacks() {
    let host = host().await;
    host.sign_in().await;
    // The stand-in's index plays the share: a put's 65 units need 16.9 lakh.
    // Its put, a day before the expiry, costs less than the usual 0.5% of the strike.
    let ask = json!({
        "share": "NFO:NIFTY", "from": "2026-11-23", "to": "2026-11-24", "money": "100000",
        "put_percent": "0", "days_left": 1, "enter": "09:20", "least_premium_percent": "0.1",
    });
    let (status, started) = host.post(&format!("{TESTS}/wheel"), &ask).await;
    assert_eq!(status, 202, "{started}");
    let answer = ended(&host, &started).await;
    let result = &answer["result"];
    assert_eq!(result["kind"], "wheel", "{answer}");
    assert_eq!(result["steps"], json!([]));
    assert_eq!(result["skipped"], json!({"no_expiry": 1, "no_money": 1}));

    let mut rich = ask.clone();
    rich["money"] = json!("2000000");
    let (_, started) = host.post(&format!("{TESTS}/wheel"), &rich).await;
    let result = &ended(&host, &started).await["result"];
    let steps: Vec<_> = (0..2).map(|at| &result["steps"][at]["step"]).collect();
    assert_eq!(steps, ["sold_put", "expired"], "{result}");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_makes_no_sense_is_refused() {
    let host = host().await;
    for (field, value) in [
        ("underlying", json!("NIFTY")),
        ("shape", json!("wheel")),
        ("enter", json!("nine")),
        ("expiry", json!("daily")),
        ("slippage_percent", json!("-1")),
        ("near", json!({"strikes": 4})),
        ("unknown", json!(1)),
    ] {
        let mut ask = straddle("15:15");
        ask[field] = value;
        let (status, answer) = host.post(&format!("{TESTS}/options"), &ask).await;
        assert_eq!(
            (status, &answer["error"]),
            (400, &json!("test_invalid")),
            "{field}: {answer}"
        );
    }
    let mut today = straddle("15:15");
    today["to"] = json!("2026-12-18");
    let (status, answer) = host.post(&format!("{TESTS}/options"), &today).await;
    assert_eq!((status, &answer["error"]), (400, &json!("bad_days")));
}
