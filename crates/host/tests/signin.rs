//! The Rust sign-in routes in the host, against a stand-in Flask: off by
//! default; when on, what is answered here, what still goes to Flask, and
//! that a session made here is good on the Rust order routes.

mod support;

use std::net::SocketAddr;
use std::sync::Arc;

use flinttrade_host::crypto::Perpetuals;
use flinttrade_host::engine::{self, Wiring};
use flinttrade_host::holidays::Holidays;
use flinttrade_host::link::{FlaskLink, LinkSecret};
use flinttrade_host::nse_lists::NseLists;
use flinttrade_host::price_alerts::PriceAlerts;
use flinttrade_host::prices::hub::SystemClock;
use flinttrade_host::prices::upstox::{UpstoxConnector, UpstoxFeed};
use flinttrade_host::prices::{PriceService, ServiceConfig};
use flinttrade_host::signin::SignInRoutes;
use flinttrade_host::{Host, bind_loopback};
use serde_json::{Value, json};
use support::{Seen, flask, random_secret};
use tokio::sync::watch;

struct Desk {
    addr: SocketAddr,
    seen: Seen,
    dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

/// The host on an empty workspace, with the Rust order routes on.
async fn desk(sign_in: bool) -> Desk {
    let seen: Seen = Arc::default();
    let flask = flask(Arc::clone(&seen)).await;
    let dir = tempfile::tempdir().expect("dir");
    let listener = bind_loopback("127.0.0.1:0".parse().expect("addr"))
        .await
        .expect("listen");
    let addr = listener.local_addr().expect("addr");
    let prices = PriceService::new(
        Arc::new(FlaskLink::new(
            flask,
            LinkSecret::generate().expect("secret"),
        )),
        UpstoxFeed::only(Arc::new(UpstoxConnector::default())),
        Arc::new(SystemClock),
        ServiceConfig::default(),
    );
    let wiring = Wiring {
        clock_check: Arc::default(),
        notices: flinttrade_host::updates::safety_notices(
            &flinttrade_store::Workspace::at(dir.path()).expect("workspace"),
        ),
        workspace: dir.path().to_path_buf(),
        flask: Some(flask),
        prices,
        holidays: Arc::new(
            Holidays::new(
                &format!("http://{flask}"),
                Arc::new(SystemClock),
                dir.path(),
            )
            .expect("holidays"),
        ),
        contract_files: format!("http://{flask}/files"),
        kite_instruments: format!("http://{flask}/files/instruments"),
        tradesmart_files: format!("http://{flask}/files/tradesmart"),
        dhan_instruments: format!("http://{flask}/files/dhan"),
        groww_instruments: format!("http://{flask}/files/groww"),
        indmoney_instruments: format!("http://{flask}/files/indmoney"),
        ban_list: format!("http://{flask}/files/fo_secban.csv"),
        margins: format!("http://{flask}/margin"),
        quotes: format!("http://{flask}/quotes"),
        nse_lists: Arc::new(
            NseLists::new(&format!("http://{flask}"), Arc::new(SystemClock)).expect("lists"),
        ),
        candles: format!("http://{flask}/candles"),
        alerts: PriceAlerts::open(dir.path(), Arc::new(SystemClock)),
        crypto: Perpetuals::new(
            &format!("http://{flask}"),
            Arc::new(SystemClock),
            tokio::runtime::Handle::current(),
        )
        .expect("crypto"),

        daily: None,
        settle_every: engine::SETTLE_EVERY,
        accounts: None,
    };
    let mut host = Host::new(None, flask);
    if sign_in {
        host = host.with_sign_in(SignInRoutes::open(dir.path()).expect("sign-in"));
    }
    let routes = engine::start(&wiring, host.upstream()).expect("engine");
    let (shutdown, receiver) = watch::channel(false);
    tokio::spawn(host.with_engine(routes).serve(listener, receiver));
    Desk {
        addr,
        seen,
        dir,
        _shutdown: shutdown,
    }
}

async fn post(desk: &Desk, path: &str, session: Option<&str>, body: &Value) -> (u16, Value) {
    let bearer = format!("Bearer {}", session.unwrap_or_default());
    let headers = [("Authorization", bearer.as_str())];
    let headers = if session.is_some() { &headers[..] } else { &[] };
    support::send(desk.addr, "POST", path, headers, body).await
}

fn setup() -> Value {
    json!({
        "username": "owner", "email": "owner@example.invalid",
        "password": random_secret(), "pin": "",
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_switch_off_flask_answers_every_sign_in_route() {
    let desk = desk(false).await;
    for path in ["/v1/auth/login", "/v1/auth/setup", "/v1/auth/logout"] {
        let (_, body) = post(&desk, path, None, &json!({})).await;
        assert_eq!(body["from"], "flask", "{path}");
    }
    let (_, body) = support::send(desk.addr, "GET", "/v1/auth/status", &[], &json!({})).await;
    assert_eq!(body["from"], "flask");
    assert!(
        !desk.dir.path().join("jwt_secret").exists(),
        "nothing was made"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_made_here_places_a_practice_order_here() {
    let desk = desk(true).await;
    // The terminal's own prefix reaches the same route.
    let (status, made) = post(&desk, "/ft-api/v1/auth/setup", None, &setup()).await;
    assert_eq!(status, 201, "{made}");
    let session = made["data"]["token"].as_str().expect("a token").to_owned();
    let order = json!({"symbol": "RELIANCE"});
    let place = "/api/v1/orders/place";
    let (signed_out, _) = post(&desk, place, None, &order).await;
    assert_eq!(signed_out, 401);
    let (signed_in, _) = post(&desk, place, Some(&session), &order).await;
    assert_eq!(signed_in, 400, "signed in, and only the order is wrong");

    // The mode change is answered here, not handed on, and ends the session.
    let back = json!({"mode": "practice"});
    let (status, _) = post(&desk, "/v1/auth/mode", Some(&session), &back).await;
    assert_eq!(status, 200);
    let (ended, _) = post(&desk, place, Some(&session), &order).await;
    assert_eq!(ended, 401);
    assert!(
        desk.seen
            .lock()
            .expect("seen")
            .iter()
            .all(|(_, path, _)| !path.contains("/auth/")),
        "Flask saw no sign-in"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn what_needs_flask_still_goes_there() {
    let desk = desk(true).await;
    for path in [
        "/v1/auth/setup/vault",
        "/v1/auth/forgot-password",
        "/v1/auth/reset-password",
    ] {
        let (_, body) = post(&desk, path, None, &json!({})).await;
        assert_eq!(body["from"], "flask", "{path}");
    }
}
