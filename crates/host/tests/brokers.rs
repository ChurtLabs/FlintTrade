//! The broker account routes in the running host, against a stand-in Flask
//! and a stand-in Upstox on loopback: a person signs in on the broker's page
//! or with a token, reads the account, restarts and removes it. Every key,
//! token and account here is made up.

#![cfg(unix)]

mod support;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use bytes::Bytes;
use flinttrade_brokers::upstox::UpstoxAccount;
use flinttrade_core::ist::IstDateTime;
use flinttrade_host::brokers::{self, Accounts, BrokerLink, Wiring};
use flinttrade_host::link::{
    AccountRef, DeskSession, EngineLink, FlaskLink, LinkRefusal, LinkSecret,
};
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::proxy::full;
use flinttrade_host::signin::SignInRoutes;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_store::{Workspace, WorkspaceLease};
use http::{HeaderMap, Request, Response};
use http_body_util::BodyExt as _;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use support::{Seen, flask, random_secret};
use time::macros::datetime;
use time::{Duration, OffsetDateTime};
use tokio::net::TcpListener;
use tokio::sync::watch;
use upstox_client::apis::configuration::Configuration;

const REDIRECT: &str = "http://127.0.0.1:5100/api/v1/native/oauth/callback";
const START: &str = "/api/v1/native/oauth/start";
const ACCOUNTS: &str = "/api/v1/native/accounts";
const MAIN: &str = "/api/v1/native/accounts/upstox/main";
const TOKEN_PATH: &str = "/v2/login/authorization/token";
const FUNDS_PATH: &str = "/v3/user/get-funds-and-margin";
const PRICE_PATH: &str = "/v3/market-quote/ltp";
const FUNDS: &str = r#"{"status":"success","data":{"available_to_trade":{"total":150000.55}}}"#;

/// A clock the test moves.
#[derive(Clone)]
struct Hands(Arc<Mutex<OffsetDateTime>>);

impl Clock for Hands {
    fn now(&self) -> IstDateTime {
        IstDateTime::from_offset(*self.0.lock().expect("clock"))
    }
}

/// An Upstox that answers by path, and keeps what it was sent. A path with
/// no answer drops the connection.
#[derive(Clone)]
struct Upstox {
    base: String,
    answers: Arc<Mutex<HashMap<&'static str, (u16, String)>>>,
    seen: Arc<Mutex<Vec<(String, String, String)>>>,
}

impl Upstox {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let upstox = Self {
            base: format!("http://{}", listener.local_addr().expect("addr")),
            answers: Arc::default(),
            seen: Arc::default(),
        };
        upstox.will_sign_in("AB1234", "tok-one");
        upstox.will(FUNDS_PATH, 200, FUNDS);
        let served = upstox.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let served = served.clone();
                tokio::spawn(async move {
                    let service = service_fn(move |request: Request<Incoming>| {
                        let served = served.clone();
                        async move { served.answer(request).await }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        upstox
    }

    async fn answer(
        &self,
        request: Request<Incoming>,
    ) -> Result<Response<flinttrade_host::proxy::Body>, std::io::Error> {
        let path = request.uri().path().to_owned();
        let bearer = request
            .headers()
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let body = request.into_body().collect().await.expect("body");
        let body = String::from_utf8(body.to_bytes().to_vec()).expect("text");
        self.seen
            .lock()
            .expect("seen")
            .push((path.clone(), bearer, body));
        let found = self
            .answers
            .lock()
            .expect("answers")
            .get(path.as_str())
            .cloned();
        let (status, body) = found.ok_or_else(|| std::io::Error::other("no answer"))?;
        let mut response = Response::new(full(Bytes::from(body)));
        *response.status_mut() = status.try_into().expect("status");
        Ok(response)
    }

    fn will(&self, path: &'static str, status: u16, body: &str) {
        self.answers
            .lock()
            .expect("answers")
            .insert(path, (status, body.to_owned()));
    }

    fn will_sign_in(&self, user: &str, token: &str) {
        let body = json!({"user_id": user, "access_token": token}).to_string();
        self.will(TOKEN_PATH, 200, &body);
    }

    fn will_hang_up(&self, path: &str) {
        self.answers.lock().expect("answers").remove(path);
    }

    fn sent(&self, path: &str) -> Vec<(String, String)> {
        self.seen
            .lock()
            .expect("seen")
            .iter()
            .filter(|(to, _, _)| to == path)
            .map(|(_, bearer, body)| (bearer.clone(), body.clone()))
            .collect()
    }
}

/// The host, running.
struct Desk {
    addr: SocketAddr,
    seen: Seen,
    link: Arc<BrokerLink>,
    accounts: Arc<Accounts>,
    shutdown: watch::Sender<bool>,
    server: tokio::task::JoinHandle<()>,
    session: String,
}

/// A workspace folder for its owner only, as the app makes it.
fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("dir");
    let private = std::os::unix::fs::PermissionsExt::from_mode(0o700);
    std::fs::set_permissions(dir.path(), private).expect("private");
    // Settings as Flask leaves them on a first start.
    let settings = json!({
        "version": "1.4.0",
        "workspace_instance_id": "3f1c9a52-7f0e-4f63-9d0a-5b1f0f6c2d11",
        "workspace_generation": 1,
        "broker_authority_generation": 1,
        "brokers": {
            "registered": [], "data": {}, "execution": {"default": ""},
            "failover": {"order": []}, "account_acls": {},
        },
        "services": {
            "connection_epoch": 0, "connections": [], "routing": {}, "budgets": {},
            "access_grants": {},
        },
    });
    std::fs::write(dir.path().join("workspace.json"), settings.to_string()).expect("settings");
    dir
}

fn hands() -> Hands {
    Hands(Arc::new(Mutex::new(datetime!(2026-12-29 10:00 +5:30))))
}

async fn desk(dir: &Path, upstox: &Upstox, clock: &Hands) -> Desk {
    let seen: Seen = Arc::default();
    let flask = flask(Arc::clone(&seen)).await;
    let listener = bind_loopback("127.0.0.1:0".parse().expect("addr"))
        .await
        .expect("listen");
    let addr = listener.local_addr().expect("addr");
    let workspace = Workspace::at(dir).expect("workspace");
    let lease = WorkspaceLease::acquire_to_run(&workspace).expect("lease");
    let mut configuration = Configuration::new();
    configuration.base_path.clone_from(&upstox.base);
    configuration.client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("client");
    let (routes, link) = brokers::start(Wiring {
        lease: Arc::new(lease),
        brokers: vec![Arc::new(UpstoxAccount::new(configuration))],
        redirect: brokers::redirect(None, 5100),
        clock: Arc::new(clock.clone()),
        flask: Arc::new(FlaskLink::new(
            flask,
            LinkSecret::generate().expect("secret"),
        )),
    });
    let accounts = Arc::clone(routes.accounts());
    let host = Host::new(None, flask)
        .with_sign_in(SignInRoutes::open(dir).expect("sign-in"))
        .with_brokers(routes);
    let (shutdown, receiver) = watch::channel(false);
    let server = tokio::spawn(host.serve(listener, receiver));
    Desk {
        addr,
        seen,
        link,
        accounts,
        shutdown,
        server,
        session: String::new(),
    }
}

/// A desk whose owner has set up and signed in.
async fn owned(dir: &Path, upstox: &Upstox, clock: &Hands) -> Desk {
    std::fs::write(dir.join("master_password"), random_secret()).expect("password");
    let mut desk = desk(dir, upstox, clock).await;
    let owner = json!({
        "username": "owner", "email": "owner@example.invalid",
        "password": random_secret(), "pin": "",
    });
    let (status, made) = desk.send("POST", "/v1/auth/setup", &[], &owner).await;
    assert_eq!(status, 201, "{made}");
    desk.session = made["data"]["token"].as_str().expect("token").to_owned();
    desk
}

impl Desk {
    async fn send(
        &self,
        method: &str,
        path: &str,
        more: &[(&str, &str)],
        body: &Value,
    ) -> (u16, Value) {
        let bearer = format!("Bearer {}", self.session);
        let mut headers = more.to_vec();
        if !self.session.is_empty() {
            headers.push(("Authorization", &bearer));
        }
        support::send(self.addr, method, path, &headers, body).await
    }

    async fn get(&self, path: &str) -> (u16, Value) {
        self.send("GET", path, &[], &json!({})).await
    }

    /// A change, under a fresh id.
    async fn change(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let id = brokers::accounts::new_operation_id().expect("id");
        self.send(method, path, &[("Idempotency-Key", &id)], body)
            .await
    }

    /// Opens the broker's page, giving the `state` it carries.
    async fn start(&self, body: &Value) -> String {
        let (status, page) = self.send("POST", START, &[], body).await;
        assert_eq!(status, 200, "{page}");
        page["data"]["state"].as_str().expect("state").to_owned()
    }

    /// What the page the person lands on says. The browser has no session.
    async fn land(&self, query: &str) -> (u16, String) {
        let address = format!("http://{}/api/v1/native/oauth/callback?{query}", self.addr);
        let answer = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("client")
            .get(address)
            .send()
            .await
            .expect("page");
        (answer.status().as_u16(), answer.text().await.expect("text"))
    }

    async fn sign_in(&self) {
        let state = self.start(&app("main")).await;
        let (status, page) = self.land(&format!("code=one-use&state={state}")).await;
        assert_eq!(status, 200, "{page}");
    }

    async fn stop(self) {
        let _ = self.shutdown.send(true);
        let _ = self.server.await;
        drop(self.link);
        // A connection just closed lets go of the workspace a moment later.
        for _ in 0..500 {
            if Arc::strong_count(&self.accounts) == 1 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    fn flask_saw(&self, path: &str) -> bool {
        self.seen
            .lock()
            .expect("seen")
            .iter()
            .any(|(_, seen, _)| seen == path)
    }
}

fn app(account: &str) -> Value {
    json!({
        "adapter_id": "upstox", "account_id": account, "label": "Mine",
        "api_key": "app-key", "api_secret": "app-secret",
    })
}

/// A token shaped as Upstox's are, signed by nobody.
fn pasted(user: &str, ends: OffsetDateTime) -> Value {
    let part =
        |value: Value| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value.to_string());
    let token = format!(
        "{}.{}.sig",
        part(json!({"alg": "HS256"})),
        part(json!({"sub": user, "exp": ends.unix_timestamp()}))
    );
    json!({"adapter_id": "upstox", "account_id": "main", "credentials": {"access_token": token}})
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_in_on_the_brokers_page_opens_the_account_for_reading() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &upstox, &clock).await;
    let (status, before) = desk.get(&format!("{MAIN}/funds")).await;
    assert_eq!(status, 409);
    assert_eq!(before["reason"], "sign_in_needed");

    let (status, page) = desk.send("POST", START, &[], &app("main")).await;
    assert_eq!(status, 200, "{page}");
    assert_eq!(page["data"]["redirect_uri"], REDIRECT);
    let url = page["data"]["auth_url"].as_str().expect("url");
    let state = page["data"]["state"].as_str().expect("state");
    assert!(url.contains("client_id=app-key") && url.contains(state));
    assert!(!page.to_string().contains("app-secret"));

    let (status, landed) = desk.land(&format!("code=one-use&state={state}")).await;
    assert_eq!(status, 200, "{landed}");
    assert!(landed.contains("Signed in"));
    assert!(upstox.sent(TOKEN_PATH)[0].1.contains("code=one-use"));

    let (status, funds) = desk.get(&format!("{MAIN}/funds")).await;
    assert_eq!(status, 200, "{funds}");
    assert_eq!(funds["data"]["available"], "150000.55");
    assert_eq!(upstox.sent(FUNDS_PATH)[0].0, "Bearer tok-one");
    // The page's address is spent.
    let (status, again) = desk.land(&format!("code=one-use&state={state}")).await;
    assert_eq!(status, 400);
    assert!(again.contains("expired or was used"));
    assert_eq!(upstox.sent(TOKEN_PATH).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn both_account_lists_say_the_account_is_signed_in() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &upstox, &clock).await;
    let (_, before) = desk.get("/api/v1/accounts/status").await;
    assert_eq!(before["data"]["summary"]["connected"], 0);
    assert_eq!(before["data"]["accounts"][0]["enabled"], true);

    desk.sign_in().await;
    let (_, status) = desk.get("/api/v1/accounts/status").await;
    let row = &status["data"]["accounts"][0];
    assert_eq!(row["connected"], true);
    assert_eq!(row["error"], "");
    let ends = datetime!(2026-12-30 03:30 +5:30).unix_timestamp();
    assert_eq!(row["expires_at"], ends);
    assert_eq!(
        status["data"]["accounts"][1]["connected"], false,
        "not ours"
    );
    assert_eq!(
        status["data"]["summary"],
        json!({"total": 2, "connected": 1, "authenticated": 1, "needs_reauth": 1})
    );
    let (_, list) = desk.get(ACCOUNTS).await;
    let row = &list["data"]["accounts"][0];
    assert_eq!(row["has_session"], true);
    assert_eq!(row["login_error"], json!(null));
    assert!(!list.to_string().contains("tok-one"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_outlives_a_restart_but_not_its_end() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let desk1 = owned(dir.path(), &upstox, &clock).await;
    desk1.sign_in().await;
    let session = desk1.session.clone();
    desk1.stop().await;

    let mut desk2 = desk(dir.path(), &upstox, &clock).await;
    desk2.session = session;
    let (status, funds) = desk2.get(&format!("{MAIN}/funds")).await;
    assert_eq!(status, 200, "{funds}");
    *clock.0.lock().expect("clock") += Duration::hours(18);
    let (status, _) = desk2.get(&format!("{MAIN}/funds")).await;
    assert_eq!(status, 409, "past half past three");
    // The keys are kept, so the page opens without asking for them again.
    desk2
        .start(&json!({"adapter_id": "upstox", "account_id": "main"}))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pasted_token_signs_in_at_once_and_removing_forgets_it() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &upstox, &clock).await;
    upstox.will(PRICE_PATH, 200, r#"{"status":"success","data":{}}"#);
    let body = pasted("AB1234", datetime!(2027-12-29 03:30 +5:30));
    let id = brokers::accounts::new_operation_id().expect("id");
    let key = [("Idempotency-Key", id.as_str())];
    let (status, done) = desk.send("POST", ACCOUNTS, &key, &body).await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(done["receipt"]["kind"], "connect");
    assert_eq!(done["runtimeStatus"], "session_present");
    // Its answer was lost: the same request gets it again, the broker nothing.
    let (status, repeat) = desk.send("POST", ACCOUNTS, &key, &body).await;
    assert_eq!((status, &repeat), (200, &done));
    assert_eq!(upstox.sent(PRICE_PATH).len(), 1);
    let (status, _) = desk.get(&format!("{MAIN}/funds")).await;
    assert_eq!(status, 200);

    // With nothing given, the token the vault keeps signs in again.
    let (status, again) = desk
        .change("POST", &format!("{MAIN}/login"), &json!({}))
        .await;
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["receipt"]["kind"], "reconnect");

    let (status, gone) = desk.change("DELETE", MAIN, &json!({})).await;
    assert_eq!(status, 200, "{gone}");
    let (status, _) = desk.get(&format!("{MAIN}/funds")).await;
    assert_eq!(status, 409);
    let (status, _) = desk.change("DELETE", MAIN, &json!({})).await;
    assert_eq!(status, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_said_to_be_read_only_stays_so() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &upstox, &clock).await;
    upstox.will(PRICE_PATH, 200, r#"{"status":"success","data":{}}"#);
    // Today's end alone would make it a trading one.
    let mut body = pasted("AB1234", datetime!(2026-12-30 03:30 +5:30));
    body["credentials"]["read_only"] = json!("true");
    let (status, done) = desk.change("POST", ACCOUNTS, &body).await;
    assert_eq!(status, 200, "{done}");
    let login = format!("{MAIN}/login");
    let (status, again) = desk.change("POST", &login, &json!({})).await;
    assert_eq!(status, 200, "{again}");
    let (_, list) = desk.get(ACCOUNTS).await;
    assert_eq!(list["data"]["accounts"][0]["read_only"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_or_no_answer_leaves_the_way_open_for_another_try() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &upstox, &clock).await;
    let try_once = async || {
        let state = desk.start(&app("main")).await;
        desk.land(&format!("code=one-use&state={state}")).await
    };
    upstox.will(
        TOKEN_PATH,
        400,
        r#"{"status":"error","errors":[{"errorCode":"UDAPI100057","message":"<b>secret words</b>"}]}"#,
    );
    let (status, page) = try_once().await;
    assert_eq!(status, 400);
    assert!(
        page.contains("refused") && !page.contains("secret words"),
        "{page}"
    );
    upstox.will_hang_up(TOKEN_PATH);
    let (status, page) = try_once().await;
    assert_eq!(status, 400);
    assert!(page.contains("no clear answer"), "{page}");
    let state = desk.start(&app("main")).await;
    let (_, page) = desk
        .land(&format!("error=access_denied&state={state}"))
        .await;
    assert!(page.contains("not finished"), "{page}");
    upstox.will_sign_in("AB1234", "tok-two");
    let (status, page) = try_once().await;
    assert_eq!(status, 200, "{page}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_stays_one_persons() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    upstox.will_sign_in("ZZ9999", "tok-other");
    let state = desk.start(&app("main")).await;
    let (status, page) = desk.land(&format!("code=c&state={state}")).await;
    assert_eq!(status, 400);
    assert!(page.contains("different user"), "{page}");
    upstox.will_sign_in("AB1234", "tok-same");
    let state = desk.start(&app("second")).await;
    let (status, page) = desk.land(&format!("code=c&state={state}")).await;
    assert_eq!(status, 400);
    assert!(page.contains("another account"), "{page}");
    // The first sign-in still stands.
    let (status, _) = desk.get(&format!("{MAIN}/funds")).await;
    assert_eq!(status, 200);
    assert_eq!(upstox.sent(FUNDS_PATH)[0].0, "Bearer tok-one");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_the_broker_ended_is_dropped() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    upstox.will(FUNDS_PATH, 401, "{}");
    let (status, body) = desk.get(&format!("{MAIN}/funds")).await;
    assert_eq!((status, &body["reason"]), (409, &json!("sign_in_needed")));
    let (_, list) = desk.get("/api/v1/accounts/status").await;
    assert_eq!(list["data"]["summary"]["connected"], 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_opens_without_a_session_here() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let mut desk = owned(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    let calls = upstox.seen.lock().expect("seen").len();
    desk.session.clear();
    for (method, path) in [
        ("POST", START),
        ("POST", ACCOUNTS),
        ("POST", &format!("{MAIN}/login")),
        ("DELETE", MAIN),
        ("GET", &format!("{MAIN}/funds")),
    ] {
        let body = pasted("AB1234", datetime!(2027-12-29 03:30 +5:30));
        let (status, answer) = desk.change(method, path, &body).await;
        assert_eq!(status, 401, "{method} {path}: {answer}");
    }
    assert_eq!(upstox.seen.lock().expect("seen").len(), calls);
}

#[tokio::test(flavor = "multi_thread")]
async fn every_other_brokers_requests_still_go_to_flask() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &upstox, &clock).await;
    let dhan = json!({"adapter_id": "dhan", "account_id": "main"});
    for (method, path) in [
        ("POST", START),
        ("POST", ACCOUNTS),
        ("GET", "/api/v1/native/accounts/dhan/main/funds"),
        ("DELETE", "/api/v1/native/accounts/dhan/main"),
    ] {
        let (_, body) = desk.change(method, path, &dhan).await;
        assert_eq!(body["from"], "flask", "{method} {path}");
        assert!(desk.flask_saw(path));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn before_setup_keeps_a_vault_nothing_is_sent_to_the_broker() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &upstox, &clock).await;
    std::fs::remove_file(dir.path().join("master_password")).expect("gone");
    let (status, body) = desk.send("POST", START, &[], &app("main")).await;
    assert_eq!(status, 503);
    assert_eq!(body["error"], "account_setup_vault_closed");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_price_service_gets_the_token_only_for_a_signed_in_desk() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    let main = AccountRef::parse("upstox/main").expect("account");
    let carrying = |token: &str| {
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            format!("Bearer {token}").parse().expect("header"),
        );
        DeskSession::from_headers(&headers).expect("session")
    };
    let credential = desk
        .link
        .feed_session(&carrying(&desk.session), &main)
        .await
        .expect("credential");
    assert_eq!(credential.token.expose(), "tok-one");
    let ends = datetime!(2026-12-30 03:30 +5:30).unix_timestamp();
    assert_eq!(credential.expires_at, ends);
    let refused = desk.link.feed_session(&carrying("nobody"), &main).await;
    assert!(matches!(
        refused.err(),
        Some(LinkRefusal::Refused { status: 401, .. })
    ));
}
