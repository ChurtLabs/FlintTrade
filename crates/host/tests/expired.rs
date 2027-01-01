//! Past candles of expired futures and options, and of crypto, through the
//! running host: a local server stands in for Upstox and Delta Exchange.

#[path = "support/feed.rs"]
mod feed;
mod support;
#[path = "support/upstox.rs"]
mod upstox;

use std::sync::Arc;

use flinttrade_engine::market::Exchange;
use flinttrade_feed::listed::Listed;
use flinttrade_host::history::{History, HistoryRoutes};
use flinttrade_host::listed::ListedBook;
use flinttrade_host::prices::hub::Clock;
use serde_json::{Value, json};
use time::macros::date;
use upstox::Running;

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
        let history = History::new(address, book, clock, workspace)
            .and_then(|history| history.with_accounts(Arc::clone(&rig.service)))
            .map(|history| history.with_crypto(address))
            .expect("history");
        host.with_history(HistoryRoutes::new(Arc::new(history), workspace))
    })
    .await
}

/// The days' contracts as Upstox describes them.
fn nifty(strike: f64, kind: &str, token: u32) -> Value {
    json!({
        "name": "NIFTY", "segment": "NSE_FO", "exchange": "NSE", "expiry": "2026-11-24",
        "instrument_key": format!("NSE_FO|{token}|24-11-2026"), "lot_size": 65,
        "instrument_type": kind, "underlying_key": "NSE_INDEX|Nifty 50",
        "underlying_symbol": "NIFTY", "strike_price": strike,
    })
}

const OPTIONS: &str = "/v2/expired-instruments/option/contract";
const FUTURES: &str = "/v2/expired-instruments/future/contract";
const CANDLES: &str = "/v2/expired-instruments/historical-candle/";
const EXPIRIES: &str = "/v2/expired-instruments/expiries";
const CALL: &str = "/api/v1/prices/history?contract=NFO:NIFTY:2026-11-24:26000:CE";

fn with_contracts(host: &Running) {
    host.set(
        OPTIONS,
        200,
        &json!([
            nifty(26000.0, "PE", 70),
            nifty(26000.0, "CE", 71),
            nifty(26050.0, "CE", 72)
        ]),
    );
    let mut future = nifty(0.0, "FUT", 80);
    future.as_object_mut().expect("row").remove("strike_price");
    host.set(FUTURES, 200, &json!([future]));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_option_is_downloaded_once_with_the_signed_in_account() {
    let host = host().await;
    with_contracts(&host);
    host.set(
        CANDLES,
        200,
        &json!({"candles": [
            ["2026-11-24T09:16:00+05:30", 12.5, 13, 12, 12.05, 650, 1300],
            ["2026-11-24T09:15:00+05:30", 12, 13, 11.5, 12.5, 1300, 1300],
        ]}),
    );
    let ask = format!("{CALL}&interval=1m&from=2026-11-23&to=2026-12-02");
    let (status, answer) = host.get(&ask).await;
    assert_eq!(
        (status, &answer["error"]),
        (409, &json!("history_sign_in_needed")),
        "{answer}"
    );

    host.sign_in().await;
    host.asked();
    let (status, answer) = host.get(&ask).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer["data"],
        json!({
            "contract": "NFO:NIFTY:2026-11-24:26000:CE",
            "adjusted_for": [],
            "candles": [
                ["2026-11-24T09:15:00+05:30", "12", "13", "11.5", "12.5", "1300", "1300"],
                ["2026-11-24T09:16:00+05:30", "12.5", "13", "12", "12.05", "650", "1300"],
            ],
        })
    );
    // Nothing is asked for after the day it expired on.
    assert_eq!(
        host.asked(),
        [
            format!("{OPTIONS}?instrument_key=NSE_INDEX%7CNifty%2050&expiry_date=2026-11-24"),
            format!("{CANDLES}NSE_FO%7C71%7C24-11-2026/1minute/2026-11-24/2026-11-23"),
        ]
    );

    // The next time it is read from the workspace.
    let (status, again) = host.get(&ask).await;
    assert_eq!((status, &again["data"]), (200, &answer["data"]));
    assert_eq!(host.asked(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_future_has_daily_candles_too() {
    let host = host().await;
    with_contracts(&host);
    host.sign_in().await;
    host.set(
        CANDLES,
        200,
        &json!({"candles": [["2026-11-20T00:00:00+05:30", 26010, 26100, 25900, 26050.5, 65, 130]]}),
    );
    let (status, answer) = host
        .get("/api/v1/prices/history?contract=NFO:NIFTY:2026-11-24:FUT&interval=1d&from=2026-11-01&to=2026-11-24")
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["data"]["candles"][0][4], "26050.5");
    assert!(host.asked().contains(&format!(
        "{CANDLES}NSE_FO%7C80%7C24-11-2026/day/2026-11-24/2026-11-01"
    )),);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_cannot_be_given_is_said() {
    let host = host().await;
    with_contracts(&host);
    host.sign_in().await;
    let days = "interval=1d&from=2026-11-02&to=2026-11-24";
    for bad in [
        // Not expired: it is asked for by its instrument.
        "NFO:NIFTY:2026-12-29:26000:CE",
        "NFO:NIFTY:2026-12-18:26000:CE",
        "NFO:NIFTY:2026-11-24:26000",
        "NFO:NIFTY:2026-11-24:-1:CE",
        "NFO:NIFTY:2026-11-24:0:CE",
        "NFO:NIFTY:2026-11-24:26000:XX",
        "NSE:ITC:2026-11-24:FUT",
        "NFO::2026-11-24:FUT",
        // Expired before the first day asked for.
        "NFO:NIFTY:2026-10-27:FUT",
    ] {
        let (status, answer) = host
            .get(&format!("/api/v1/prices/history?contract={bad}&{days}"))
            .await;
        assert_eq!(
            (status, &answer["error"]),
            (400, &json!("history_invalid")),
            "{bad}"
        );
    }
    let both = format!("{CALL}&instrument=NSE:INE154A01025&{days}");
    assert_eq!(host.get(&both).await.0, 400);
    assert_eq!(host.asked(), Vec::<String>::new());

    for unknown in [
        "NFO:NIFTY:2026-11-24:26025:CE",
        "NFO:NOSUCH:2026-11-24:FUT",
        "BFO:SENSEX:2026-11-24:FUT",
    ] {
        let (status, answer) = host
            .get(&format!("/api/v1/prices/history?contract={unknown}&{days}"))
            .await;
        assert_eq!(
            (status, &answer["error"]),
            (404, &json!("no_history")),
            "{unknown}"
        );
    }

    // Upstox gives these to its Plus users, and refuses others as it
    // refuses nothing else an account that is signed in asks.
    for (status, error, code) in [
        (403, "history_plan_needed", 409),
        (401, "history_sign_in_needed", 409),
        (429, "history_busy", 429),
        (500, "history_unavailable", 502),
    ] {
        host.set(CANDLES, status, &json!({}));
        let (told, answer) = host.get(&format!("{CALL}&{days}")).await;
        assert_eq!((told, &answer["error"]), (code, &json!(error)), "{status}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_expired_contracts_of_an_underlying_are_listed() {
    let host = host().await;
    with_contracts(&host);
    host.sign_in().await;
    host.set(
        EXPIRIES,
        200,
        &json!(["2026-11-24", "2026-12-18", "2026-11-17"]),
    );
    let (status, answer) = host
        .get("/api/v1/prices/expired?underlying=NFO:NIFTY")
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer["data"],
        json!({"underlying": "NFO:NIFTY", "expiries": ["2026-11-17", "2026-11-24"]}),
        "one that trades today has not expired"
    );
    let (status, answer) = host
        .get("/api/v1/prices/expired?underlying=NFO:NIFTY&expiry=2026-11-24")
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer["data"],
        json!({"underlying": "NFO:NIFTY", "expiry": "2026-11-24", "contracts": [
            {"contract": "NFO:NIFTY:2026-11-24:FUT", "lot_size": 65},
            {"contract": "NFO:NIFTY:2026-11-24:26000:CE", "lot_size": 65},
            {"contract": "NFO:NIFTY:2026-11-24:26000:PE", "lot_size": 65},
            {"contract": "NFO:NIFTY:2026-11-24:26050:CE", "lot_size": 65},
        ]})
    );
    // A week with no future still has its options.
    host.set(FUTURES, 200, &json!([]));
    host.set(OPTIONS, 400, &json!({}));
    let (status, _) = host
        .get("/api/v1/prices/expired?underlying=NFO:NIFTY&expiry=2026-11-17")
        .await;
    assert_eq!(status, 404);
    for bad in [
        "/api/v1/prices/expired",
        "/api/v1/prices/expired?underlying=NIFTY",
        "/api/v1/prices/expired?underlying=NFO:NIFTY&expiry=2026-12-18",
    ] {
        assert_eq!(host.get(bad).await.0, 400, "{bad}");
    }
}

const DELTA: &str = "/v2/history/candles?resolution=";

/// Delta Exchange's answer: the newest first, a price sometimes as `4.82e4`.
fn delta(rows: &str) -> String {
    format!(r#"{{"success":true,"result":[{rows}]}}"#)
}

#[tokio::test(flavor = "multi_thread")]
async fn crypto_candles_come_from_delta_exchange_with_no_account() {
    let host = host().await;
    // 10:28 and 10:29 on 18 December have ended by 10:30; its next has not.
    host.set_text(
        &format!("{DELTA}1m&symbol=PEPEUSD&start=1797532200"),
        200,
        delta(
            r#"{"close":0.00001234,"high":4.82e4,"low":0.00001,"open":0.000011,"time":1797570000,"volume":7.0},
               {"close":0.00001234,"high":0.000013,"low":0.00001,"open":0.000011,"time":1797569940,"volume":5301.0},
               {"close":0.000011,"high":0.000011,"low":1.1e-5,"open":0.000011,"time":1797569880,"volume":0}"#,
        ),
    );
    host.set_text(
        &format!("{DELTA}1m&symbol=PEPEUSD&start=1797445800"),
        200,
        delta(""),
    );
    let ask = "/api/v1/prices/history?instrument=CRYPTO:PEPEUSD&interval=1m";
    let (status, answer) = host
        .get(&format!("{ask}&from=2026-12-17&to=2026-12-18"))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer["data"],
        json!({"instrument": "CRYPTO:PEPEUSD", "adjusted_for": [], "candles": [
            ["2026-12-18T10:28:00+05:30", "0.000011", "0.000011", "0.000011", "0.000011", "0", null],
            ["2026-12-18T10:29:00+05:30", "0.000011", "0.000013", "0.00001", "0.00001234", "5301", null],
        ]})
    );
    assert_eq!(
        host.asked(),
        [
            format!("{DELTA}1m&symbol=PEPEUSD&start=1797445800&end=1797532199"),
            format!("{DELTA}1m&symbol=PEPEUSD&start=1797532200&end=1797618599"),
        ]
    );

    // A day there is one of UTC.
    host.set_text(
        &format!("{DELTA}1d&symbol=BTCUSD"),
        200,
        delta(
            r#"{"close":48284.5,"high":48284.5,"low":48158.5,"open":4.82e4,"time":1797552000,"volume":9},
               {"close":48284.5,"high":48284.5,"low":48200,"open":4.82e4,"time":1797465600,"volume":9}"#,
        ),
    );
    let ask =
        "/api/v1/prices/history?instrument=CRYPTO:BTCUSD&interval=1d&from=2026-12-16&to=2026-12-18";
    let (status, answer) = host.get(ask).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer["data"]["candles"],
        json!([[
            "2026-12-17T05:30:00+05:30",
            "48200",
            "48284.5",
            "48200",
            "48284.5",
            "9",
            null
        ]]),
        "the day under way is not over"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn crypto_candles_that_cannot_be_given_are_said() {
    let host = host().await;
    let ask = |more: &str| format!("/api/v1/prices/history?instrument=CRYPTO:{more}");
    let day = "interval=1m&from=2026-12-17&to=2026-12-17";
    host.set_text(DELTA, 200, delta(""));
    for (query, code, error) in [
        (format!("NOSUCH&{day}"), 404, "no_history"),
        (format!("BTC%26USD&{day}"), 404, "no_history"),
        (
            "BTCUSD&interval=1m&from=2026-12-01&to=2026-12-17".to_owned(),
            400,
            "history_invalid",
        ),
    ] {
        let (status, answer) = host.get(&ask(&query)).await;
        assert_eq!((status, &answer["error"]), (code, &json!(error)), "{query}");
    }
    for (status, body, code) in [
        (500, String::new(), 502),
        (200, r#"{"success":false}"#.to_owned(), 502),
        // A candle no market can have: one bad row is not a good answer.
        (
            200,
            delta(r#"{"close":5,"high":1,"low":2,"open":3,"time":1797445800,"volume":1}"#),
            502,
        ),
        (429, String::new(), 429),
    ] {
        host.set_text(DELTA, status, body);
        assert_eq!(
            host.get(&ask(&format!("BTCUSD&{day}"))).await.0,
            code,
            "{status}"
        );
    }
}
