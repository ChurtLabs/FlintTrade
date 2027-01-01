//! What Upstox charged, through the running host: a local server stands in
//! for Upstox.

#[path = "support/feed.rs"]
mod feed;
mod support;
#[path = "support/upstox.rs"]
mod upstox;

use std::sync::Arc;

use flinttrade_core::codes::Side;
use flinttrade_host::broker_charges::BrokerChargesRoutes;
use flinttrade_host::prices::hub::Clock;
use flinttrade_store::broker_trades::{AccountDay, BrokerFill, BrokerTradesDb, DB_NAME};
use serde_json::{Value, json};
use time::macros::{date, datetime};
use upstox::Running;

const PATH: &str = "/api/v1/journal/charges";
const UPSTOX: &str = "/v2/trade/profit-loss/charges?segment=";

async fn host() -> Running {
    Running::start(|host, address, rig, workspace| {
        let clock = Arc::clone(&rig.clock) as Arc<dyn Clock>;
        let prices = Arc::clone(&rig.service);
        let routes = BrokerChargesRoutes::new(address, prices, clock, workspace);
        host.with_broker_charges(routes.expect("routes"))
    })
    .await
}

/// Upstox's answer in its documented shape, with one amount it leaves out.
fn charged(total: f64, brokerage: f64) -> Value {
    json!({"charges_breakdown": {
        "total": total, "brokerage": brokerage,
        "taxes": {"gst": 3.7, "stt": 15, "stamp_duty": 2},
        "charges": {"transaction": 0.56, "clearing": 0, "ipft": null, "others": 0,
            "sebi_turnover": 0.01, "demat_transaction": 18.5},
    }})
}

fn nothing() -> Value {
    json!({"charges_breakdown": {
        "total": 0, "brokerage": 0,
        "taxes": {"gst": 0, "stt": 0, "stamp_duty": 0},
        "charges": {"transaction": 0, "clearing": 0, "ipft": 0, "others": 0,
            "sebi_turnover": 0, "demat_transaction": 0},
    }})
}

fn keep_a_trade(host: &Running, exchange: &str) {
    let fill = BrokerFill {
        trade_id: format!("{exchange}1"),
        order_id: "1".to_owned(),
        contract: [exchange, "ITC", "CNC"].map(str::to_owned),
        side: Side::Buy,
        quantity: 10,
        price: "400".parse().expect("price"),
        at: flinttrade_core::ist::IstDateTime::from_offset(datetime!(2026-12-17 10:00 +5:30)),
        lot: None,
    };
    let day = AccountDay {
        day: date!(2026 - 12 - 17),
        fills: vec![fill],
        openings: Vec::new(),
        unnamed: Vec::new(),
        ended: true,
    };
    BrokerTradesDb::open(&host.dir.path().join(DB_NAME))
        .and_then(|mut db| db.keep("upstox:main", &day))
        .expect("kept");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_upstox_charged_stands_beside_the_estimate() {
    let host = host().await;
    host.sign_in().await;
    keep_a_trade(&host, "NSE");
    host.set(&format!("{UPSTOX}EQ"), 200, &charged(59.77, 20.0));
    for none in ["FO", "COM", "CD"] {
        host.set(&format!("{UPSTOX}{none}"), 200, &nothing());
    }
    let ask = format!("{PATH}?account=upstox/main&start_date=2026-12-01&end_date=2026-12-17");
    let (status, answer) = host.get(&ask).await;
    assert_eq!(status, 200, "{answer}");
    let data = &answer["data"];
    assert_eq!(data["account"], "upstox/main");
    assert_eq!(
        data["segments"].as_array().map(Vec::len),
        Some(1),
        "only what traded"
    );
    let shares = &data["segments"][0];
    assert_eq!(shares["segment"], "shares");
    assert_eq!(
        shares["charged"],
        json!({
            "total": "59.77", "brokerage": "20", "gst": "3.7", "stt": "15", "stamp_duty": "2",
            "exchange": "0.56", "clearing": "0", "ipft": "0", "sebi": "0.01",
            "depository": "18.5", "others": "0",
        })
    );
    assert_eq!(
        (&shares["trades"], &shares["not_estimated"]),
        (&json!(1), &json!(0))
    );
    let estimated: f64 = shares["estimated"]
        .as_str()
        .expect("text")
        .parse()
        .expect("a number");
    assert!(estimated > 0.0, "{answer}");
    assert_eq!(
        data["total"],
        json!({"charged": "59.77", "estimated": shares["estimated"]})
    );
    assert_eq!(data["unread"], json!([]));
    assert_eq!(
        host.asked(),
        ["EQ", "FO", "COM", "CD"].map(|segment| format!(
            "{UPSTOX}{segment}&financial_year=2627&from_date=01-12-2026&to_date=17-12-2026"
        ))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn days_of_two_financial_years_are_asked_for_apart_and_added() {
    let host = host().await;
    host.sign_in().await;
    for none in ["FO", "COM", "CD"] {
        host.set(&format!("{UPSTOX}{none}"), 200, &nothing());
    }
    host.set(
        &format!("{UPSTOX}EQ&financial_year=2526"),
        200,
        &charged(10.5, 1.0),
    );
    host.set(
        &format!("{UPSTOX}EQ&financial_year=2627"),
        200,
        &charged(20.25, 2.0),
    );
    let ask = format!("{PATH}?account=upstox/main&start_date=2026-03-30&end_date=2026-04-02");
    let (status, answer) = host.get(&ask).await;
    assert_eq!(status, 200, "{answer}");
    let shares = &answer["data"]["segments"][0];
    assert_eq!(
        (&shares["charged"]["total"], &shares["trades"]),
        (&json!("30.75"), &json!(0))
    );
    // FlintTrade kept no trade of those days, which is not an estimate of zero.
    assert_eq!(shares["estimated"], Value::Null);
    let asked = host.asked();
    assert!(asked[0].ends_with("financial_year=2526&from_date=30-03-2026&to_date=31-03-2026"));
    assert!(asked[1].ends_with("financial_year=2627&from_date=01-04-2026&to_date=02-04-2026"));
}

/// Upstox with no answer for currency.
async fn partly() -> Running {
    let host = host().await;
    host.sign_in().await;
    host.set(&format!("{UPSTOX}EQ"), 200, &charged(59.77, 20.0));
    host.set(&format!("{UPSTOX}FO"), 200, &nothing());
    host.set(&format!("{UPSTOX}COM"), 200, &nothing());
    host.set(&format!("{UPSTOX}CD"), 400, &json!({}));
    host
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_not_known_is_never_zero() {
    let host = host().await;
    let days = "start_date=2026-12-01&end_date=2026-12-17";
    let ask = format!("{PATH}?account=upstox/main&{days}");
    let (status, answer) = host.get(&ask).await;
    assert_eq!(
        (status, &answer["error"]),
        (409, &json!("charges_sign_in_needed"))
    );
    host.sign_in().await;
    for bad in [
        PATH.to_owned(),
        format!("{PATH}?account=upstox&{days}"),
        format!("{PATH}?account=upstox/main&start_date=2026-12-18&end_date=2026-12-17"),
        format!("{PATH}?account=upstox/main&start_date=2025-12-01&end_date=2026-12-17"),
        format!("{PATH}?account=upstox/main&start_date=2026-12-01&end_date=2026-12-19"),
    ] {
        let (status, answer) = host.get(&bad).await;
        assert_eq!(
            (status, &answer["error"]),
            (400, &json!("charges_invalid")),
            "{bad}"
        );
    }
    // Only Upstox says.
    let (status, answer) = host
        .get(&format!("{PATH}?account=zerodha/main&{days}"))
        .await;
    assert_eq!((status, &answer["error"]), (404, &json!("no_charges")));
    let (status, answer) = host
        .get(&format!("{PATH}?account=upstox/other&{days}"))
        .await;
    assert_eq!(
        (status, &answer["error"]),
        (409, &json!("charges_sign_in_needed"))
    );
    for (upstox, code, error) in [
        (401, 409, "charges_sign_in_needed"),
        (429, 429, "charges_busy"),
        (400, 502, "charges_unavailable"),
        (500, 502, "charges_unavailable"),
    ] {
        host.set(UPSTOX, upstox, &json!({}));
        let (status, answer) = host.get(&ask).await;
        assert_eq!(
            (status, &answer["error"]),
            (code, &json!(error)),
            "{upstox}"
        );
    }
    // One kind it has no answer for is named, and the others are given.
    host.set(UPSTOX, 200, &charged(59.77, 20.0));
    let held = host.get(&ask).await.1;
    assert_eq!(held["data"]["total"]["charged"], "239.08");
    let host = partly().await;
    let (status, answer) = host.get(&ask).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["data"]["unread"], json!(["currency"]));
    assert_eq!(answer["data"]["total"]["charged"], "59.77");
    host.set(
        &format!("{UPSTOX}EQ"),
        200,
        &json!({"charges_breakdown": {"brokerage": 1}}),
    );
    let (status, answer) = host.get(&ask).await;
    assert_eq!(
        (status, &answer["error"]),
        (502, &json!("charges_unavailable"))
    );
}
