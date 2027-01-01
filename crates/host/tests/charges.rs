//! What an order costs, asked for before it is sent, and the user's own
//! brokerage for an account.

mod support;

use std::net::SocketAddr;

use flinttrade_host::charges::ChargeRoutes;
use flinttrade_host::signin::SignInRoutes;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_store::Workspace;
use serde_json::{Value, json};
use support::random_secret;
use tokio::sync::watch;

struct Computer {
    addr: SocketAddr,
    bearer: String,
    dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

const ACCOUNT: &str = "/v1/charges/account/upstox:main";

impl Computer {
    async fn new() -> Self {
        let dir = tempfile::tempdir().expect("dir");
        let workspace = Workspace::at(dir.path()).expect("workspace");
        let listener = bind_loopback("127.0.0.1:0".parse().expect("addr"))
            .await
            .expect("listen");
        let addr = listener.local_addr().expect("addr");
        let host = Host::alone(None)
            .with_sign_in(SignInRoutes::open(dir.path()).expect("sign-in"))
            .with_charges(ChargeRoutes::new(&workspace));
        let (shutdown, stopped) = watch::channel(false);
        tokio::spawn(host.serve(listener, stopped));
        let account = json!({
            "username": "owner", "email": "owner@example.invalid",
            "password": random_secret(), "pin": "",
        });
        let (status, made) = support::send(addr, "POST", "/v1/auth/setup", &[], &account).await;
        assert_eq!(status, 201, "{made}");
        let token = made["data"]["token"].as_str().expect("token");
        Self {
            addr,
            bearer: format!("Bearer {token}"),
            dir,
            _shutdown: shutdown,
        }
    }

    async fn ask(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let headers = [("Authorization", self.bearer.as_str())];
        support::send(self.addr, method, path, &headers, body).await
    }

    async fn estimate(&self, account: &str, legs: Value) -> Value {
        let body = json!({"account": account, "legs": legs});
        let (status, answer) = self.ask("POST", "/v1/charges/estimate", &body).await;
        assert_eq!(status, 200, "{answer}");
        answer["data"].clone()
    }

    async fn set(&self, body: Value) -> (u16, Value) {
        self.ask("POST", "/v1/charges/rate", &body).await
    }
}

fn option(side: &str) -> Value {
    json!({"symbol": "NIFTY05JAN2724500CE", "exchange": "NFO", "product": "NRML", "side": side,
        "quantity": 65, "price": "100", "lot_size": 65})
}

fn charge<'a>(leg: &'a Value, code: &str) -> Option<&'a str> {
    let rows = leg["estimate"]["charges"].as_array().expect("charges");
    let row = rows.iter().find(|row| row["code"] == code)?;
    assert!(row["name"].as_str().is_some_and(|name| !name.is_empty()));
    row["amount"].as_str()
}

fn segment<'a>(body: &'a Value, code: &str) -> &'a Value {
    let rows = body["data"]["segments"].as_array().expect("segments");
    rows.iter()
        .find(|row| row["segment"] == code)
        .unwrap_or_else(|| panic!("{code} in {body}"))
}

#[tokio::test]
async fn one_order_is_estimated_in_practice_and_live() {
    let computer = Computer::new().await;
    let live = computer
        .estimate("upstox:main", json!([option("BUY")]))
        .await;
    let leg = &live["legs"][0];
    assert_eq!(charge(leg, "brokerage"), Some("20.00"), "{live}");
    assert_eq!(leg["estimate"]["brokerage_from"], "broker");
    assert!(leg["estimate"]["break_even"].as_str().is_some(), "{live}");
    assert_eq!(live["total"], leg["estimate"]["total"]);

    let practice = computer.estimate("practice", json!([option("BUY")])).await;
    let leg = &practice["legs"][0];
    assert_eq!(leg["estimate"]["brokerage_from"], "practice");
    assert_eq!(charge(leg, "brokerage"), None);
}

#[tokio::test]
async fn several_legs_add_up_only_when_each_is_known() {
    let computer = Computer::new().await;
    let known = json!([option("BUY"), option("SELL")]);
    let both = computer.estimate("upstox:main", known).await;
    let part = |at: usize| -> f64 {
        let text = both["legs"][at]["estimate"]["total"]
            .as_str()
            .expect("total");
        text.parse().expect("number")
    };
    let total: f64 = both["total"]
        .as_str()
        .expect("total")
        .parse()
        .expect("number");
    assert!((part(0) + part(1) - total).abs() < 0.001, "{both}");

    let mut coins = option("BUY");
    coins["symbol"] = json!("BTCUSD");
    coins["exchange"] = json!("DELTA");
    let mixed = computer
        .estimate("upstox:main", json!([option("BUY"), coins]))
        .await;
    assert_eq!(mixed["legs"][1]["estimate"], Value::Null, "{mixed}");
    assert!(mixed["legs"][1]["reason"].as_str().is_some(), "{mixed}");
    assert_eq!(mixed["total"], Value::Null);
}

#[tokio::test]
async fn a_brokerage_nobody_publishes_is_said_and_not_zero() {
    let computer = Computer::new().await;
    let mut order = option("BUY");
    order["symbol"] = json!("USDINR26JANFUT");
    order["exchange"] = json!("CDS");
    let found = computer.estimate("groww:main", json!([order])).await;
    let leg = &found["legs"][0];
    assert_eq!(charge(leg, "brokerage"), None, "{found}");
    assert_eq!(leg["estimate"]["brokerage_from"], Value::Null);
    assert_eq!(leg["estimate"]["left_out"][0]["code"], "brokerage");
    assert!(
        leg["estimate"]["left_out"][0]["message"]
            .as_str()
            .is_some_and(|said| said.contains("Groww"))
    );
    assert_eq!(leg["estimate"]["break_even"], Value::Null);
}

#[tokio::test]
async fn a_price_by_the_lot_needs_the_lot() {
    let computer = Computer::new().await;
    let mut order = option("BUY");
    order.as_object_mut().expect("order").remove("lot_size");
    let account = "tradesmart:main";
    let own = json!({"account": account, "segment": "equity_options", "per_lot": "7"});
    assert_eq!(computer.set(own).await.0, 200);
    let found = computer.estimate(account, json!([order])).await;
    assert_eq!(found["legs"][0]["estimate"], Value::Null, "{found}");
    let found = computer.estimate(account, json!([option("BUY")])).await;
    assert_eq!(charge(&found["legs"][0], "brokerage"), Some("7.00"));
}

#[tokio::test]
async fn an_own_rate_is_used_until_it_is_taken_back() {
    let computer = Computer::new().await;
    let (status, before) = computer.ask("GET", ACCOUNT, &json!({})).await;
    assert_eq!(status, 200, "{before}");
    let row = segment(&before, "equity_options");
    assert_eq!(row["in_use"], "broker", "{before}");
    assert_eq!(row["own"], Value::Null);
    assert_eq!(row["broker"]["flat"], "20");
    assert!(row["broker"]["read_on"].as_str().is_some());

    let own = json!({"account": "upstox:main", "segment": "equity_options", "flat": "10"});
    let (status, set) = computer.set(own).await;
    assert_eq!(status, 200, "{set}");
    let row = segment(&set, "equity_options");
    assert_eq!(
        (&row["in_use"], &row["own"]["flat"]),
        (&json!("own"), &json!("10"))
    );
    assert_eq!(segment(&set, "equity_futures")["in_use"], "broker");

    let found = computer
        .estimate("upstox:main", json!([option("BUY")]))
        .await;
    assert_eq!(charge(&found["legs"][0], "brokerage"), Some("10.00"));
    assert_eq!(found["legs"][0]["estimate"]["brokerage_from"], "own");
    // Another account at the same broker keeps the broker's.
    let other = computer
        .estimate("upstox:second", json!([option("BUY")]))
        .await;
    assert_eq!(charge(&other["legs"][0], "brokerage"), Some("20.00"));

    let back = json!({"account": "upstox:main", "segment": "equity_options"});
    let (status, back) = computer.ask("POST", "/v1/charges/rate/back", &back).await;
    assert_eq!(status, 200, "{back}");
    assert_eq!(segment(&back, "equity_options")["in_use"], "broker");
}

#[tokio::test]
async fn a_rate_that_cannot_be_right_is_refused_in_words() {
    let computer = Computer::new().await;
    let set = |more: Value| {
        let mut body = json!({"account": "upstox:main", "segment": "equity_options"});
        for (key, value) in more.as_object().expect("object") {
            body[key] = value.clone();
        }
        computer.set(body)
    };
    for wrong in [
        json!({}),
        json!({"flat": "-1"}),
        json!({"flat": "abc"}),
        json!({"flat": "20000"}),
        json!({"pct": "3"}),
        json!({"minimum": "5"}),
        json!({"flat": "10", "minimum": "20"}),
        json!({"flat": "10", "segment": "tax"}),
        json!({"flat": "10", "account": "practice"}),
        json!({"flat": "10", "account": "nobody:main"}),
    ] {
        let (status, answer) = set(wrong.clone()).await;
        assert_eq!(status, 400, "{wrong}: {answer}");
        assert!(
            answer["message"]
                .as_str()
                .is_some_and(|said| !said.is_empty())
        );
    }
    // A free account is a price too.
    assert_eq!(set(json!({"flat": 0})).await.0, 200);
}

#[tokio::test]
async fn a_damaged_file_is_said_and_not_passed_over() {
    let computer = Computer::new().await;
    std::fs::write(computer.dir.path().join("own-brokerage.json"), "{").expect("write");
    let body = json!({"account": "upstox:main", "legs": [option("BUY")]});
    let (status, _) = computer.ask("POST", "/v1/charges/estimate", &body).await;
    assert_eq!(status, 500);
    // Practice has no use for it.
    computer.estimate("practice", json!([option("BUY")])).await;
}

#[tokio::test]
async fn a_crypto_order_pays_delta_exchanges_fee() {
    let computer = Computer::new().await;
    let perpetual = json!({"symbol": "BTCUSD", "exchange": "CRYPTO", "product": "NRML",
        "side": "BUY", "quantity": 10, "price": "7650"});
    let mut option = perpetual.clone();
    option["symbol"] = json!("C-BTC-90000-310127");
    option["price"] = json!("459");
    for account in ["practice", "deltaexchange:main"] {
        let told = computer.estimate(account, json!([perpetual])).await;
        let leg = &told["legs"][0];
        assert_eq!(charge(leg, "exchange"), Some("38.25"), "{told}");
        assert_eq!(charge(leg, "gst"), Some("6.89"));
        assert_eq!(told["total"], "45.14");
        assert!(leg["estimate"]["break_even"].as_str() > Some("7650"));
        // An option's fee is not known without its coins' worth.
        let told = computer.estimate(account, json!([perpetual, option])).await;
        assert_eq!(told["legs"][1]["estimate"], Value::Null);
        assert_eq!(told["total"], Value::Null, "{told}");
        let mut whole = option.clone();
        whole["coins_worth"] = json!("7650");
        let told = computer.estimate(account, json!([whole])).await;
        assert_eq!(told["total"], "27.08", "{told}");
    }
    // A share broker sells none of it.
    let told = computer.estimate("upstox:main", json!([perpetual])).await;
    assert_eq!(told["total"], Value::Null, "{told}");
    let bad = json!({"account": "practice", "legs": [
        {"symbol": "C-BTC-90000-310127", "exchange": "CRYPTO", "product": "NRML",
            "side": "BUY", "quantity": 1, "price": "459", "coins_worth": "-1"}]});
    let (status, _) = computer.ask("POST", "/v1/charges/estimate", &bad).await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn an_order_that_is_no_order_is_refused() {
    let computer = Computer::new().await;
    for (key, value) in [
        ("quantity", json!(0)),
        ("price", json!("0")),
        ("side", json!("HOLD")),
        ("symbol", json!("")),
        ("lot_size", json!(0)),
    ] {
        let mut order = option("BUY");
        order[key] = value;
        let body = json!({"account": "practice", "legs": [order]});
        let (status, answer) = computer.ask("POST", "/v1/charges/estimate", &body).await;
        assert_eq!(status, 400, "{key}: {answer}");
    }
    let (status, _) = support::send(
        computer.addr,
        "POST",
        "/v1/charges/estimate",
        &[],
        &json!({"account": "practice", "legs": [option("BUY")]}),
    )
    .await;
    assert_eq!(status, 401);
}
