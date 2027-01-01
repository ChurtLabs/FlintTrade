//! The broker account routes in the running host, against a stand-in Flask
//! and a stand-in Upstox on loopback: a person signs in on the broker's page
//! or with a token, reads the account, restarts and removes it. Every key,
//! token and account here is made up.

#![cfg(unix)]

mod support;

use std::collections::{BTreeSet, HashMap};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use bytes::Bytes;
use flinttrade_brokers::BrokerAccount;
use flinttrade_brokers::delta::DeltaAccount;
use flinttrade_brokers::dhan::DhanAccount;
use flinttrade_brokers::groww::GrowwAccount;
use flinttrade_brokers::indmoney::IndMoneyAccount;
use flinttrade_brokers::kotakneo::KotakNeoAccount;
use flinttrade_brokers::tradesmart::TradeSmartAccount;
use flinttrade_brokers::upstox::UpstoxAccount;
use flinttrade_brokers::zerodha::ZerodhaAccount;
use flinttrade_core::Decimal;
use flinttrade_core::brokers::Broker;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::ContractListing;
use flinttrade_core::practice::PracticeConfig;
use flinttrade_core::safety::emergency::DispatchResult;
use flinttrade_core::safety::gate::{ActorType, Mode, RequestIdentity};
use flinttrade_core::safety::kill::{Authorisation, KillSwitch};
use flinttrade_core::safety::limits::OrderLimits;
use flinttrade_engine::contracts::{FundedShares, LoadedListings};
use flinttrade_engine::http::Request as EngineRequest;
use flinttrade_engine::kept::{KeptOrder, Stop, WithEntry};
use flinttrade_engine::kill::{EmergencyRunner as _, Principal};
use flinttrade_engine::live::{LiveAccounts, OpenOrder, OrderBody, Unread, reduces};
use flinttrade_engine::live_orders::{LiveOrders, LiveWrite, Settle};
use flinttrade_engine::margins::Opening;
use flinttrade_engine::market::{Exchange, LoadedMarket};
use flinttrade_engine::session::TokenVerifier;
use flinttrade_engine::{Engine, Response as EngineResponse, Services};
use flinttrade_host::brokers::brackets::Brackets;
use flinttrade_host::brokers::kept::KeptExits;
use flinttrade_host::brokers::live::LiveReads;
use flinttrade_host::brokers::loss_exit::LossExits;
use flinttrade_host::brokers::loss_watch::{LiveDesk, LossWatch};
use flinttrade_host::brokers::names::Names;
use flinttrade_host::brokers::news::{self, OrderListener};
use flinttrade_host::brokers::orders::{Doors, LIVE_ORDERS_OPEN, LiveWriter};
use flinttrade_host::brokers::seen::Seen as Look;
use flinttrade_host::brokers::trades::TradeKeeper;
use flinttrade_host::brokers::{self, Accounts, BrokerLink, Wiring};
use flinttrade_host::engine::audit::{AuditedOrders, keep_one, loss_close};
use flinttrade_host::engine::contracts::{
    ContractFiles, WholeFile, keep_indmoney_loaded, keep_kotakneo_loaded, keep_tradesmart_loaded,
    keep_whole_loaded,
};
use flinttrade_host::engine::emergency::{EveryAccount, FlaskEmergency};
use flinttrade_host::link::{
    AccessToken, AccountRef, DeskSession, EngineLink, FlaskLink, LinkRefusal, LinkSecret, NoFlask,
};
use flinttrade_host::nse_days::DailyRoutes;
use flinttrade_host::previous_close::PreviousCloses;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::proxy::full;
use flinttrade_host::signin::SignInRoutes;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_store::broker_trades::{self, BrokerTradesDb};
use flinttrade_store::emergency_journal::{
    EMERGENCY_JOURNAL_FILE, EmergencyJournal, EmergencySource, NewIntent,
};
use flinttrade_store::live_attempts::{self, LiveAttemptsDb};
use flinttrade_store::order_limits::{self, OrderLimitsDb};
use flinttrade_store::{AuditChain, AuditError, Workspace, WorkspaceLease};
use futures_util::{SinkExt as _, StreamExt as _};
use http::{HeaderMap, HeaderValue, Method, Request, Response};
use http_body_util::BodyExt as _;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use support::{Seen, flask, random_secret};
use time::macros::{date, datetime};
use time::{Duration, OffsetDateTime};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use upstox_client::apis::configuration::Configuration;

const REDIRECT: &str = "http://127.0.0.1:5100/api/v1/native/oauth/callback";
const START: &str = "/api/v1/native/oauth/start";
const ACCOUNTS: &str = "/api/v1/native/accounts";
const BROKERS: &str = "/api/v1/native/brokers";
const STATUS: &str = "/api/v1/accounts/status";
const MAIN: &str = "/api/v1/native/accounts/upstox/main";
const CHANGES: &str = "/api/v1/native/accounts/changes";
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

/// A status and a body.
type Answer = (u16, Vec<u8>);
/// Paths and what they answer from then on.
type Changes = Vec<(&'static str, Answer)>;

/// An Upstox that answers by path, and keeps what it was sent: the body, else
/// the query. A path with
/// no answer drops the connection.
#[derive(Clone)]
struct Upstox {
    base: String,
    answers: Arc<Mutex<HashMap<&'static str, Answer>>>,
    /// What changes once a path was asked.
    after: Arc<Mutex<HashMap<&'static str, Changes>>>,
    seen: Arc<Mutex<Vec<(String, String, String)>>>,
    queries: Arc<Mutex<Vec<(String, String)>>>,
}

impl Upstox {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let upstox = Self {
            base: format!("http://{}", listener.local_addr().expect("addr")),
            answers: Arc::default(),
            after: Arc::default(),
            seen: Arc::default(),
            queries: Arc::default(),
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
        let method = request.method().clone();
        let query = request.uri().query().unwrap_or_default().to_owned();
        self.queries
            .lock()
            .expect("queries")
            .push((path.clone(), query));
        let bearer = request
            .headers()
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let query = request.uri().query().unwrap_or_default().to_owned();
        let body = request.into_body().collect().await.expect("body");
        let body = String::from_utf8(body.to_bytes().to_vec()).expect("text");
        let body = if body.is_empty() { query } else { body };
        self.seen
            .lock()
            .expect("seen")
            .push((path.clone(), bearer, body.clone()));
        let meant = |to: &str| {
            to == path
                || to
                    .split_once(' ')
                    .is_some_and(|(to, word)| to == path && (body.contains(word) || method == word))
        };
        // One made for a word in what was asked comes first.
        let found = {
            let answers = self.answers.lock().expect("answers");
            let own = answers.iter().find(|(to, _)| to.contains(' ') && meant(to));
            own.map(|(_, answer)| answer)
                .or_else(|| answers.get(path.as_str()))
                .cloned()
        };
        let mut after = self.after.lock().expect("after");
        let asked: Vec<_> = after.keys().copied().filter(|to| meant(to)).collect();
        let changes = asked.iter().filter_map(|to| after.remove(to)).flatten();
        self.answers.lock().expect("answers").extend(changes);
        drop(after);
        let (status, body) = found.ok_or_else(|| std::io::Error::other("no answer"))?;
        let mut response = Response::new(full(Bytes::from(body)));
        *response.status_mut() = status.try_into().expect("status");
        // The SDK's feeds read no answer that does not say it is JSON.
        let json = HeaderValue::from_static("application/json");
        response.headers_mut().insert("content-type", json);
        Ok(response)
    }

    /// What `path` answers from now on; after a space, only when asked with
    /// that word or by that method.
    fn will(&self, path: &'static str, status: u16, body: &str) {
        self.will_send(path, status, body.as_bytes().to_vec());
    }

    /// What `path` answers once `asked` was asked; after a space, asked with
    /// that word.
    fn will_after(&self, asked: &'static str, path: &'static str, body: &str) {
        let change = (path, (200, body.as_bytes().to_vec()));
        let mut after = self.after.lock().expect("after");
        after.entry(asked).or_default().push(change);
    }

    fn will_send(&self, path: &'static str, status: u16, body: Vec<u8>) {
        self.answers
            .lock()
            .expect("answers")
            .insert(path, (status, body));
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

    fn queries(&self, path: &str) -> Vec<String> {
        self.queries
            .lock()
            .expect("queries")
            .iter()
            .filter(|(to, _)| to == path)
            .map(|(_, query)| query.clone())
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
    desk_with(dir, upstox, clock, None).await
}

/// The host, signing in to one more broker than the app does.
async fn desk_with(
    dir: &Path,
    upstox: &Upstox,
    clock: &Hands,
    more: Option<Arc<dyn BrokerAccount>>,
) -> Desk {
    let seen: Seen = Arc::default();
    let flask = flask(Arc::clone(&seen)).await;
    desk_over(dir, upstox, clock, more, seen, Some(flask)).await
}

/// The host in front of `flask`, or with no Python at all.
async fn desk_over(
    dir: &Path,
    upstox: &Upstox,
    clock: &Hands,
    more: Option<Arc<dyn BrokerAccount>>,
    seen: Seen,
    flask: Option<SocketAddr>,
) -> Desk {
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
    let mut signed_in_here: Vec<Arc<dyn BrokerAccount>> = vec![
        Arc::new(ZerodhaAccount::new(&upstox.base)),
        Arc::new(TradeSmartAccount::new(&upstox.base)),
        Arc::new(UpstoxAccount::new(configuration)),
        Arc::new(
            DeltaAccount::new(&upstox.base, || datetime!(2026-12-29 10:00 +5:30)).expect("client"),
        ),
        Arc::new(DhanAccount::new(&upstox.base).expect("client")),
        Arc::new(GrowwAccount::new(&upstox.base).expect("client")),
        Arc::new(IndMoneyAccount::new(&upstox.base, &upstox.base).expect("client")),
    ];
    if flask.is_none() {
        signed_in_here.push(Arc::new(
            KotakNeoAccount::new(&upstox.base).expect("client"),
        ));
    }
    signed_in_here.extend(more);
    let (routes, link) = brokers::start(Wiring {
        lease: Arc::new(lease),
        brokers: signed_in_here,
        redirect: brokers::redirect(None, 5100),
        clock: Arc::new(clock.clone()),
        flask: match flask {
            Some(flask) => Arc::new(FlaskLink::new(
                flask,
                LinkSecret::generate().expect("secret"),
            )),
            None => Arc::new(NoFlask),
        },
        names: names(),
    });
    let accounts = Arc::clone(routes.accounts());
    let host = flask
        .map_or_else(|| Host::alone(None), |flask| Host::new(None, flask))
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
    owned_with(dir, upstox, clock, None).await
}

async fn owned_with(
    dir: &Path,
    upstox: &Upstox,
    clock: &Hands,
    more: Option<Arc<dyn BrokerAccount>>,
) -> Desk {
    std::fs::write(dir.join("master_password"), random_secret()).expect("password");
    let mut desk = desk_with(dir, upstox, clock, more).await;
    desk.set_up().await;
    desk
}

impl Desk {
    /// Makes the owner, and signs in as them.
    async fn set_up(&mut self) {
        let owner = json!({
            "username": "owner", "email": "owner@example.invalid",
            "password": random_secret(), "pin": "",
        });
        let (status, made) = self.send("POST", "/v1/auth/setup", &[], &owner).await;
        assert_eq!(status, 201, "{made}");
        self.session = made["data"]["token"].as_str().expect("token").to_owned();
    }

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
async fn a_position_carries_the_symbol_an_order_to_close_it_goes_by() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    let mut unlisted = position(65);
    unlisted["instrument_token"] = json!("NSE_FO|99999");
    upstox.will(
        POSITIONS_PATH,
        200,
        &data(&json!([position(-65), unlisted])),
    );
    upstox.will(MTF_PATH, 200, &data(&json!([])));
    let (status, read) = desk.get(&format!("{MAIN}/positions")).await;
    assert_eq!(status, 200, "{read}");
    let rows = &read["data"]["rows"];
    assert_eq!(rows[0]["symbol"], "NIFTY 24500 CE 29 DEC 26");
    assert_eq!(rows[0]["contract"], CALL);
    assert_eq!(rows[1].get("contract"), None, "{rows}");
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

/// The row of `list` for `broker`.
fn row<'a>(list: &'a Value, broker: &str) -> &'a Value {
    list.as_array()
        .and_then(|rows| rows.iter().find(|row| row["adapter_id"] == broker))
        .unwrap_or_else(|| panic!("no {broker} in {list}"))
}

/// The names of the fields each way in asks for, by the way's kind.
fn asked(row: &Value) -> Vec<(String, Vec<String>)> {
    let ways = row["auth_methods"].as_array().expect("ways");
    let text = |value: &Value| value.as_str().expect("text").to_owned();
    ways.iter()
        .map(|way| {
            assert!(!text(&way["label"]).is_empty() && !text(&way["description"]).is_empty());
            let fields = way["fields"].as_array().expect("fields");
            assert!(fields.iter().all(|field| !text(&field["label"]).is_empty()));
            let names = fields.iter().map(|field| text(&field["name"])).collect();
            (text(&way["kind"]), names)
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_broker_list_offers_every_broker_this_app_can_sign_in_to() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &upstox, &clock).await;
    let (status, list) = desk.get("/api/v1/native/brokers").await;
    assert_eq!(status, 200, "{list}");
    let brokers = &list["data"]["brokers"];
    let ids: Vec<_> = brokers
        .as_array()
        .expect("brokers")
        .iter()
        .map(|row| row["adapter_id"].as_str().expect("id"))
        .collect();
    // Flask's own order first, then the ones it does not know.
    assert_eq!(
        ids,
        [
            "kotakneo",
            "upstox",
            "groww",
            "zerodha",
            "tradesmart",
            "deltaexchange",
            "dhan",
            "indmoney"
        ]
    );
    for broker in &ids[1..] {
        let row = row(brokers, broker);
        assert_eq!(row["connectable"], true, "{broker}");
        assert_eq!(row["native_connect_blockers"], json!([]), "{broker}");
        // No Python package stands between the person and these.
        assert_eq!(row["sdk_pin"], json!(null), "{broker}");
        assert_eq!(row["sdk_attestation"]["status"], "not_required", "{broker}");
        assert_eq!(row["oauth_redirect_uri"], REDIRECT, "{broker}");
        assert!(!row["exchanges"].as_array().expect("exchanges").is_empty());
        assert_eq!(row["requires_static_ip"], *broker != "deltaexchange");
        // Until people who use it say that it works.
        assert_eq!(row["tried_with_real_money"], false, "{broker}");
        // Each form names exactly what the broker's sign-in asks for.
        let adapter = desk.accounts.broker(broker).expect("broker");
        let forms = asked(row);
        for way in adapter.ways() {
            let names: Vec<_> = way
                .fields
                .iter()
                .map(|field| field.name.to_owned())
                // On a broker's page the account's own name is the client id.
                .filter(|name| way.code != "browser" || name != "client_id")
                .collect();
            let kind = if way.code == "browser" {
                "oauth"
            } else {
                "direct"
            };
            assert!(
                forms.contains(&(kind.to_owned(), names)),
                "{broker} {}: {forms:?}",
                way.code
            );
        }
        let secret = row["auth_methods"].to_string();
        assert!(secret.contains(r#""secret":true"#), "{broker}");
    }
    assert_eq!(row(brokers, "zerodha")["display_name"], "Zerodha");
    assert_eq!(row(brokers, "tradesmart")["display_name"], "TradeSmart");
    // What Flask says of the rest of a broker it knows is kept.
    let known = row(brokers, "upstox");
    assert_eq!(
        row(brokers, "groww")["exchanges"],
        json!(["NSE", "BSE", "NFO", "BFO"])
    );
    assert_eq!(known["mcp"], json!({"docs_url": "x"}));
    assert_eq!(known["postback_uri"], "http://127.0.0.1/post");
    // Upstox's year-long token reads and never trades.
    let ways = known["auth_methods"].as_array().expect("ways");
    assert_eq!(ways.len(), 3);
    assert_eq!(
        ways[2]["credential_defaults"],
        json!({"read_only": "true"}),
        "{ways:?}"
    );
    assert!(
        ways[..2]
            .iter()
            .all(|way| way["credential_defaults"] == json!({}))
    );
    // Flask signs in to the others, so their rows stay as it wrote them.
    assert_eq!(
        *row(brokers, "kotakneo"),
        json!({"adapter_id": "kotakneo", "display_name": "Kotak Neo", "connectable": true,
               "auth_methods": [{"id": "totp_mpin"}], "sdk_pin": "kotakneoapi",
               "sdk_attestation": {"status": "ok"}})
    );

    let (_, tools) = desk.get("/api/v1/broker/mcp").await;
    let row_of = |broker| row(&tools["brokers"], broker);
    assert_eq!(row_of("groww")["connectable"], true);
    assert_eq!(row_of("groww")["native_connect_blockers"], json!([]));
    assert_eq!(row_of("else")["connectable"], false);
    assert_eq!(tools["brokers"].as_array().expect("rows").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_python_the_lists_come_from_here() {
    const LISTS: [&str; 3] = [BROKERS, ACCOUNTS, STATUS];
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let mut desk = desk_over(dir.path(), &upstox, &clock, None, Arc::default(), None).await;
    for list in LISTS {
        assert_eq!(desk.get(list).await.0, 401, "{list}");
    }
    desk.set_up().await;

    // Before there is a vault: the brokers, and no made-up empty list.
    let (status, list) = desk.get(BROKERS).await;
    assert_eq!(status, 200, "{list}");
    for broker in desk.accounts.brokers() {
        let row = row(&list["data"]["brokers"], broker.broker().code());
        assert_eq!(row["connectable"], true, "{row}");
        assert_eq!(
            asked(row).len(),
            row["auth_methods"].as_array().expect("ways").len()
        );
    }
    for list in [ACCOUNTS, STATUS] {
        let (status, body) = desk.get(list).await;
        assert_eq!(status, 503, "{list}");
        assert_eq!(body["error"], "account_setup_vault_closed");
    }

    // Setup's vault step, with no restart.
    std::fs::write(dir.path().join("master_password"), random_secret()).expect("password");
    let (status, list) = desk.get(ACCOUNTS).await;
    assert_eq!(status, 200, "{list}");
    assert_eq!(list, json!({"status": "success", "data": {"accounts": []}}));
    let (_, list) = desk.get(STATUS).await;
    assert_eq!(list["data"]["accounts"], json!([]));
    let summary = |total: u32, connected: u32| {
        json!({"total": total, "connected": connected, "authenticated": connected,
               "needs_reauth": total - connected})
    };
    assert_eq!(list["data"]["summary"], summary(0, 0));

    desk.sign_in().await;
    let (_, list) = desk.get(ACCOUNTS).await;
    let account = &list["data"]["accounts"][0];
    assert_eq!(account["account_id"], "main");
    assert_eq!(account["label"], "Mine");
    assert_eq!(account["has_session"], true);
    assert!(!list.to_string().contains("tok-one"));
    let (_, list) = desk.get(STATUS).await;
    let account = &list["data"]["accounts"][0];
    assert_eq!(account["broker_display"], "Upstox");
    assert_eq!(account["connected"], true);
    assert_eq!(account["error"], "");
    assert_eq!(list["data"]["summary"], summary(1, 1));

    // The session ends in the night; the account stays.
    *clock.0.lock().expect("clock") += Duration::hours(18);
    let (_, list) = desk.get(STATUS).await;
    assert_eq!(list["data"]["accounts"][0]["needs_reauth"], true);
    assert_eq!(list["data"]["summary"], summary(1, 0));
    // What only Python has is still said to be missing.
    assert_eq!(desk.get("/api/v1/broker/mcp").await.0, 503);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_outlives_a_restart_but_not_its_end() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let desk1 = owned(dir.path(), &upstox, &clock).await;
    desk1.sign_in().await;
    let session = desk1.session.clone();
    desk1.stop().await;

    let mut desk2 = desk(dir.path(), &upstox, &clock).await;
    // The host's own work has it back with no desk signed in.
    let kept = desk2.link.kept_sessions().await.expect("kept here");
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].0, AccountRef::parse("upstox/main").expect("ref"));
    assert_eq!(kept[0].1.token, AccessToken::new("tok-one"));
    desk2.session = session;
    let (status, funds) = desk2.get(&format!("{MAIN}/funds")).await;
    assert_eq!(status, 200, "{funds}");
    *clock.0.lock().expect("clock") += Duration::hours(18);
    let (status, _) = desk2.get(&format!("{MAIN}/funds")).await;
    assert_eq!(status, 409, "past half past three");
    assert_eq!(desk2.link.kept_sessions().await, Some(Vec::new()));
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
    let (_, status) = desk.get(STATUS).await;
    assert_eq!(status["data"]["accounts"][0]["read_only"], true);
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
    let kotak = json!({"adapter_id": "kotakneo", "account_id": "main"});
    for (method, path) in [
        ("POST", START),
        ("POST", ACCOUNTS),
        ("GET", "/api/v1/native/accounts/kotakneo/main/funds"),
        ("DELETE", "/api/v1/native/accounts/kotakneo/main"),
    ] {
        let (_, body) = desk.change(method, path, &kotak).await;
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

// ---------------------------------------------------------------- Zerodha

#[tokio::test(flavor = "multi_thread")]
async fn a_zerodha_account_signs_in_the_same_way_and_outlives_a_restart() {
    let (dir, stand_in, clock) = (workspace(), Upstox::new().await, hands());
    let desk1 = owned(dir.path(), &stand_in, &clock).await;
    let answer = json!({"user_id": "ZR1234", "access_token": "kite-day"});
    stand_in.will("/session/token", 200, &data(&answer));
    let money = json!({"equity": {"net": 90000.5, "available": {}, "utilised": {}}});
    stand_in.will("/user/margins", 200, &data(&money));

    let mut asked = app("main");
    asked["adapter_id"] = json!("zerodha");
    let state = desk1.start(&asked).await;
    // Kite's own way back: its word for the code, and the state we gave it.
    let back = format!("action=login&status=success&request_token=one-use&state={state}");
    let (status, page) = desk1.land(&back).await;
    assert_eq!(status, 200, "{page}");
    let funds = "/api/v1/native/accounts/zerodha/main/funds";
    let (status, read) = desk1.get(funds).await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["data"]["available"], "90000.5");
    assert!(!read.to_string().contains("kite-day"));
    assert_eq!(
        stand_in.sent("/user/margins")[0].0,
        "token app-key:kite-day"
    );
    let session = desk1.session.clone();
    desk1.stop().await;

    let mut desk2 = desk(dir.path(), &stand_in, &clock).await;
    desk2.session = session;
    let (status, read) = desk2.get(funds).await;
    assert_eq!(status, 200, "{read}");
    // Kite's day ends at six, two and a half hours after Upstox's.
    *clock.0.lock().expect("clock") += Duration::hours(19);
    assert_eq!(desk2.get(funds).await.0, 200, "at five in the morning");
    *clock.0.lock().expect("clock") += Duration::hours(1);
    assert_eq!(desk2.get(funds).await.0, 409, "at six");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_at_a_broker_flask_does_not_know_is_listed_too() {
    let (dir, stand_in, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &stand_in, &clock).await;
    let answer = json!({"user_id": "ZR1234", "access_token": "kite-day"});
    stand_in.will("/session/token", 200, &data(&answer));
    // An account Flask lists already is not listed twice.
    desk.sign_in().await;
    let mut asked = app("kite");
    asked["adapter_id"] = json!("zerodha");
    asked["label"] = json!("Long term");
    let state = desk.start(&asked).await;
    let back = format!("action=login&status=success&request_token=one-use&state={state}");
    assert_eq!(desk.land(&back).await.0, 200);

    let ends = datetime!(2026-12-30 06:00 +5:30).unix_timestamp();
    let (_, list) = desk.get(ACCOUNTS).await;
    let rows = &list["data"]["accounts"];
    assert_eq!(rows.as_array().expect("rows").len(), 3, "{rows}");
    assert_eq!(
        *row(rows, "zerodha"),
        json!({"adapter_id": "zerodha", "account_id": "kite", "label": "Long term",
               "is_primary": false, "has_session": true, "expires_at": ends,
               "read_only": false, "read_smoke_ok": true})
    );
    let (_, page) = desk.get("/api/v1/accounts/status").await;
    let rows = page["data"]["accounts"].as_array().expect("rows");
    assert_eq!(rows.len(), 3, "{page}");
    let mut kite = rows[2].clone();
    let looked = kite["checked_at"].take();
    assert_eq!(looked, "2026-12-29T10:00:00+05:30");
    assert_eq!(
        kite,
        json!({"source": "native", "broker": "zerodha", "broker_display": "Zerodha",
               "account_id": "kite", "name": "Long term", "enabled": true,
               "connected": true, "authenticated": true, "needs_reauth": false,
               "login_retryable": false, "latency_ms": 0, "error": "",
               "checked_at": null, "expires_at": ends, "read_only": false,
               "exits_with_entry": false, "tried_with_real_money": false})
    );
    assert_eq!(
        page["data"]["summary"],
        json!({"total": 3, "connected": 2, "authenticated": 2, "needs_reauth": 1})
    );

    // Past Kite's day it is still listed, as one to sign in to again.
    *clock.0.lock().expect("clock") += Duration::days(1);
    let (_, list) = desk.get(ACCOUNTS).await;
    assert_eq!(
        *row(&list["data"]["accounts"], "zerodha"),
        json!({"adapter_id": "zerodha", "account_id": "kite", "label": "Long term",
               "is_primary": false, "has_session": false, "expires_at": null})
    );
    let (_, page) = desk.get("/api/v1/accounts/status").await;
    let kite = &page["data"]["accounts"][2];
    assert_eq!(
        (&kite["connected"], &kite["needs_reauth"]),
        (&json!(false), &json!(true))
    );
    assert_eq!(kite["error"], "Needs a fresh sign-in.");

    let gone = "/api/v1/native/accounts/zerodha/kite";
    assert_eq!(desk.change("DELETE", gone, &json!({})).await.0, 200);
    let (_, list) = desk.get(ACCOUNTS).await;
    assert_eq!(list["data"]["accounts"].as_array().expect("rows").len(), 2);
}

// ---------------------------------------------------------- Delta Exchange

#[tokio::test(flavor = "multi_thread")]
async fn delta_keys_sign_in_at_once_and_its_money_says_its_currency() {
    const WALLETS: &str = "/v2/wallet/balances";
    const FUNDS: &str = "/api/v1/native/accounts/deltaexchange/coins/funds";
    let (dir, stand_in, clock) = (workspace(), Upstox::new().await, hands());
    let desk1 = owned(dir.path(), &stand_in, &clock).await;
    let wallet = json!({"asset_symbol": "USD", "user_id": 42, "balance": "12.5",
        "available_balance": "10.25", "blocked_margin": "2.25"});
    let answer = json!({"success": true, "result": [wallet]});
    stand_in.will(WALLETS, 200, &answer.to_string());

    let mut asked = json!({
        "adapter_id": "deltaexchange", "account_id": "coins", "label": "Coins",
        "credentials": {"api_key": "key", "api_secret": "delta-secret"},
    });
    let (status, said) = desk1.change("POST", ACCOUNTS, &asked).await;
    assert_eq!(
        status, 400,
        "which site a key is for is not guessed: {said}"
    );
    assert!(stand_in.sent(WALLETS).is_empty());
    asked["credentials"]["environment"] = json!("india_prod");
    let (status, said) = desk1.change("POST", ACCOUNTS, &asked).await;
    assert_eq!(status, 200, "{said}");
    let (status, funds) = desk1.get(FUNDS).await;
    assert_eq!(status, 200, "{funds}");
    assert_eq!(funds["data"]["available"], "10.25");
    assert_eq!(funds["data"]["currency"], "USD");
    assert!(!format!("{said}{funds}").contains("delta-secret"));
    let session = desk1.session.clone();
    desk1.stop().await;

    let mut desk2 = desk(dir.path(), &stand_in, &clock).await;
    desk2.session = session;
    *clock.0.lock().expect("clock") += Duration::days(30);
    let read = desk2
        .accounts
        .session(&AccountRef::parse("deltaexchange/coins").expect("name"));
    assert!(read.is_none(), "nothing is read before the vault is opened");
    desk2.accounts.wake().await;
    let read = desk2
        .accounts
        .session(&AccountRef::parse("deltaexchange/coins").expect("name"));
    assert!(read.is_some(), "the keys have no daily end");
}

// ------------------------------------------------------------------- Dhan

#[tokio::test(flavor = "multi_thread")]
async fn dhan_is_asked_for_the_client_id_the_account_is_named_by() {
    const CONSENT: &str = "/app/generate-consent";
    let (dir, stand_in, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &stand_in, &clock).await;
    let consent = json!({"status": "success", "consentAppId": "c-1"});
    stand_in.will(CONSENT, 200, &consent.to_string());
    let token = json!({"dhanClientId": "1000000001", "accessToken": "dhan-day"});
    stand_in.will("/app/consumeApp-consent", 200, &token.to_string());
    stand_in.will("/v2/fundlimit", 200, r#"{"availabelBalance":98440.05}"#);

    let mut asked = app("1000000001");
    asked["adapter_id"] = json!("dhan");
    desk.start(&asked).await;
    let (status, page) = desk.land("tokenId=one-use").await;
    assert_eq!(status, 200, "{page}");
    let (status, read) = desk
        .get("/api/v1/native/accounts/dhan/1000000001/funds")
        .await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["data"]["available"], "98440.05");

    // Another name needs the client id said, and the keys kept are used
    // again when none are given.
    asked["account_id"] = json!("mine");
    asked["client_id"] = json!("1000000002");
    let token = json!({"dhanClientId": "1000000002", "accessToken": "dhan-day"});
    stand_in.will("/app/consumeApp-consent", 200, &token.to_string());
    desk.start(&asked).await;
    let (status, page) = desk.land("tokenId=two").await;
    assert_eq!(status, 200, "{page}");
    let again = json!({"adapter_id": "dhan", "account_id": "mine", "label": "Mine"});
    desk.start(&again).await;
    assert_eq!(desk.land("tokenId=three").await.0, 200);
    assert_eq!(stand_in.sent(CONSENT).len(), 3);
    let queries = stand_in.queries(CONSENT);
    let (first, second) = ("client_id=1000000001", "client_id=1000000002");
    assert_eq!(queries, [first, second, second]);
}

// ----------------------------------------------------------------- Groww

#[tokio::test(flavor = "multi_thread")]
async fn what_is_given_says_the_way_in_and_the_same_way_is_used_again() {
    const MINT: &str = "/v1/token/api/access";
    const AGAIN: &str = "/api/v1/native/accounts/groww/mine/login";
    let (dir, stand_in, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &stand_in, &clock).await;
    stand_in.will(MINT, 200, r#"{"token":"groww-day"}"#);
    let user = json!({"status": "SUCCESS", "payload": {"ucc": "924189"}});
    stand_in.will("/v1/user/detail", 200, &user.to_string());
    let funds = json!({"status": "SUCCESS",
        "payload": {"clear_cash": 5000, "net_margin_used": 0, "collateral_available": 0}});
    stand_in.will("/v1/margins/detail/user", 200, &funds.to_string());

    let mut asked = json!({
        "adapter_id": "groww", "account_id": "mine", "label": "Mine",
        "credentials": {"api_key": "key"},
    });
    let (status, said) = desk.change("POST", ACCOUNTS, &asked).await;
    assert_eq!(status, 400, "half a set of keys: {said}");
    assert!(stand_in.sent(MINT).is_empty());

    asked["credentials"]["api_secret"] = json!("groww-secret");
    let (status, said) = desk.change("POST", ACCOUNTS, &asked).await;
    assert_eq!(status, 200, "{said}");
    let (status, read) = desk.get("/api/v1/native/accounts/groww/mine/funds").await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["data"]["available"], "5000");

    // The next day the kept key asks for a new token, not for the old one.
    *clock.0.lock().expect("clock") += Duration::days(1);
    let (status, said) = desk.change("POST", AGAIN, &json!({"label": "Mine"})).await;
    assert_eq!(status, 200, "{said}");
    let sent = stand_in.sent(MINT);
    assert_eq!(sent.len(), 2);
    for (bearer, proof) in &sent {
        assert_eq!(bearer, "Bearer key");
        assert!(proof.contains(r#""key_type":"approval""#), "{proof}");
    }

    // A one-time code is not kept, so that way needs a new one.
    let code = json!({"label": "Mine", "credentials": {"api_key": "key", "totp": "123456"}});
    let (status, said) = desk.change("POST", AGAIN, &code).await;
    assert_eq!(status, 200, "{said}");
    let (status, said) = desk.change("POST", AGAIN, &json!({"label": "Mine"})).await;
    assert_eq!(status, 409, "{said}");
    assert_eq!(stand_in.sent(MINT).len(), 3);
}

// -------------------------------------------------------------- INDmoney

#[tokio::test(flavor = "multi_thread")]
async fn indmoneys_pin_is_asked_for_again_each_day() {
    const MINT: &str = "/generate/token";
    const AGAIN: &str = "/api/v1/native/accounts/indmoney/mine/login";
    let (dir, stand_in, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &stand_in, &clock).await;
    stand_in.will(MINT, 200, r#"{"token":"ind-day","expires_in":0}"#);
    let user = json!({"status": "success", "data": {"user_id": "1234567"}});
    stand_in.will("/user/profile", 200, &user.to_string());
    let funds = json!({"status": "success", "data": {"detailed_avl_balance": {"future": 5000}}});
    stand_in.will("/funds", 200, &funds.to_string());

    let codes = json!({"client_id": "client-1", "mpin": "2468", "totp": "123456"});
    let asked = json!({
        "adapter_id": "indmoney", "account_id": "mine", "label": "Mine", "credentials": codes,
    });
    let (status, said) = desk.change("POST", ACCOUNTS, &asked).await;
    assert_eq!(status, 200, "{said}");
    let (status, read) = desk
        .get("/api/v1/native/accounts/indmoney/mine/funds")
        .await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["data"]["available"], "5000");

    let (status, said) = desk.change("POST", AGAIN, &json!({"label": "Mine"})).await;
    assert_eq!(status, 409, "{said}");
    assert_eq!(stand_in.sent(MINT).len(), 1, "nothing half is sent");
}

// ------------------------------------------------------------- TradeSmart

#[tokio::test(flavor = "multi_thread")]
async fn a_way_back_without_a_state_answers_only_a_page_of_a_broker_that_has_none() {
    let (dir, stand_in, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &stand_in, &clock).await;
    let answer = json!({"stat": "Ok", "uid": "TS1234", "access_token": "smart-day"});
    stand_in.will("/GenAcsTok", 200, &answer.to_string());
    let limits = json!({"stat": "Ok", "cash": "90000.5"});
    stand_in.will("/Limits", 200, &limits.to_string());

    // An Upstox page is open; its way back must bring its state.
    let upstox = desk.start(&app("main")).await;
    assert_eq!(desk.land("code=one-use").await.0, 400);

    let mut asked = app("main");
    asked["adapter_id"] = json!("tradesmart");
    desk.start(&asked).await;
    // A state that is not ours is never taken for a missing one.
    assert_eq!(desk.land("code=one-use&state=wrong").await.0, 400);
    let (status, page) = desk.land("code=one-use").await;
    assert_eq!(status, 200, "{page}");
    assert_eq!(desk.land("code=one-use").await.0, 400, "good for once");
    let (status, read) = desk
        .get("/api/v1/native/accounts/tradesmart/main/funds")
        .await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["data"]["available"], "90000.5");
    // The Upstox page is still there, but its account's name now belongs to
    // the TradeSmart one, so nobody is sent to Upstox for it.
    let (status, page) = desk.land(&format!("code=one-use&state={upstox}")).await;
    assert_eq!(status, 400);
    assert!(page.contains("another name"), "{page}");
    assert!(stand_in.sent(TOKEN_PATH).is_empty());
    let (status, refused) = desk.send("POST", START, &[], &app("main")).await;
    assert_eq!(status, 409, "{refused}");
    assert_eq!(refused["error"], "account_name_taken");
}

// ------------------------------------------ what a Live order's checks read

const GTT_BOOK_PATH: &str = "/v3/order/gtt";
const POSITIONS_PATH: &str = "/v2/portfolio/short-term-positions";
const MTF_PATH: &str = "/v3/portfolio/mtf-positions";
const HOLDINGS_PATH: &str = "/v2/portfolio/long-term-holdings";
const ORDERS_PATH: &str = "/v2/order/retrieve-all";
const TRADES_PATH: &str = "/v2/order/trades/get-trades-for-day";
const GREEKS_PATH: &str = "/v3/market-quote/option-greek";
const MARGIN_PATH: &str = "/v2/charges/margin";
const CALL: &str = "NIFTY29DEC2624500CE";

fn number(text: &str) -> Decimal {
    text.parse().expect("number")
}

fn data(rows: &Value) -> String {
    json!({"status": "success", "data": rows}).to_string()
}

/// The day's contract file: one NIFTY call and one share.
fn nse_file() -> ContractListing {
    let file = json!([
        {"segment": "NSE_FO", "instrument_type": "CE", "underlying_symbol": "NIFTY",
         "expiry": datetime!(2026-12-29 23:59:59 +5:30).unix_timestamp() * 1_000,
         "strike_price": 24500.0, "lot_size": 65, "freeze_quantity": 1800.0,
         "instrument_key": "NSE_FO|35000", "trading_symbol": "NIFTY 24500 CE 29 DEC 26"},
        {"segment": "NSE_EQ", "instrument_type": "EQ", "trading_symbol": "RELIANCE",
         "instrument_key": "NSE_EQ|INE002A01018"},
    ]);
    ContractListing::from_upstox(file.to_string().as_bytes()).expect("listing")
}

fn listings() -> Arc<LoadedListings> {
    let listings = LoadedListings::new();
    listings.load(Exchange::Nse, date!(2026 - 12 - 29), nse_file());
    Arc::new(listings)
}

/// Zerodha's names for the same two.
fn kite_listings() -> Arc<LoadedListings> {
    let file = "\
exchange,segment,tradingsymbol,name,expiry,strike,lot_size,instrument_type
NSE,INDICES,NIFTY 50,NIFTY 50,,0,0,EQ
NSE,NSE,RELIANCE,RELIANCE INDUSTRIES,,0,1,EQ
NFO,NFO-OPT,NIFTY26DEC24500CE,NIFTY,2026-12-29,24500,65,CE
";
    let nse = flinttrade_core::codes::Exchange::Nse;
    let file = ContractListing::from_zerodha(nse, file.as_bytes()).expect("listing");
    let listings = LoadedListings::new();
    listings.load(Exchange::Nse, date!(2026 - 12 - 29), file);
    Arc::new(listings)
}

const SMART_NSE: &str = "\
Exchange,Token,LotSize,Symbol,TradingSymbol,Instrument,TickSize,
NSE,26000,1,NIFTY,NIFTY INDEX,INDEX,0.05,
NSE,2885,1,RELIANCE,RELIANCE-EQ,EQ,0.05,
";
const SMART_NFO: &str = "\
Exchange,Token,LotSize,Symbol,TradingSymbol,Expiry,Instrument,OptionType,StrikePrice,TickSize,
NFO,43210,65,NIFTY,NIFTY29DEC26C24500,29-DEC-2026,OPTIDX,CE,24500,0.05,
";

/// And TradeSmart's.
fn smart_listings() -> Arc<LoadedListings> {
    let nse = flinttrade_core::codes::Exchange::Nse;
    let file = ContractListing::from_tradesmart(nse, SMART_NSE.as_bytes(), SMART_NFO.as_bytes());
    let listings = LoadedListings::new();
    listings.load(Exchange::Nse, date!(2026 - 12 - 29), file.expect("listing"));
    Arc::new(listings)
}

const DHAN_FILE: &str = "\
SEM_EXM_EXCH_ID,SEM_SEGMENT,SEM_SMST_SECURITY_ID,SEM_INSTRUMENT_NAME,SEM_EXPIRY_CODE,\
SEM_TRADING_SYMBOL,SEM_LOT_UNITS,SEM_CUSTOM_SYMBOL,SEM_EXPIRY_DATE,SEM_STRIKE_PRICE,\
SEM_OPTION_TYPE,SEM_TICK_SIZE,SEM_EXPIRY_FLAG,SEM_EXCH_INSTRUMENT_TYPE,SEM_SERIES,SM_SYMBOL_NAME
NSE,I,13,INDEX,0,NIFTY,1.0,Nifty 50,,,,0.05,NA,INDEX,X,NIFTY
NSE,E,2885,EQUITY,0,RELIANCE,1.0,Reliance,,,,0.05,NA,ES,EQ,RELIANCE
NSE,D,43210,OPTIDX,0,NIFTY-Dec2026-24500-CE,65.0,NIFTY CALL,2026-12-29 14:30:00,24500.0,CE,5.0,M,OP,NA,
NSE,D,43999,OPTIDX,0,NIFTY-Jun2030-24500-CE,65.0,NIFTY CALL,2030-06-25 14:30:00,24500.0,CE,5.0,M,OP,NA,
BSE,D,861,FUTIDX,0,SENSEX-Dec2026-FUT,20.0,SENSEX,2026-12-31,0,XX,5.0,M,FUT,NA,
";

/// And Dhan's.
fn dhan_listings() -> Arc<LoadedListings> {
    let nse = flinttrade_core::codes::Exchange::Nse;
    let file = ContractListing::from_dhan(nse, DHAN_FILE.as_bytes());
    let listings = LoadedListings::new();
    listings.load(Exchange::Nse, date!(2026 - 12 - 29), file.expect("listing"));
    Arc::new(listings)
}

const GROWW_FILE: &str = "\
exchange,exchange_token,trading_symbol,groww_symbol,name,instrument_type,segment,series,isin,\
underlying_symbol,underlying_exchange_token,expiry_date,strike_price,lot_size,tick_size,\
freeze_quantity,is_reserved,buy_allowed,sell_allowed
NSE,NIFTY,NIFTY,NSE-NIFTY,Nifty 50,IDX,CASH,,,,,,,,,,0,0,0
NSE,2885,RELIANCE,NSE-RELIANCE,Reliance,EQ,CASH,EQ,INE002A01018,,,,,1,5,,0,1,1
NSE,43210,NIFTY26DEC24500CE,NSE-NIFTY-29Dec26-24500-CE,,CE,FNO,,,NIFTY,26000,2026-12-29,24500,65,0.05,1801,1,1,1
BSE,861,SENSEX26DECFUT,BSE-SENSEX-31Dec26-FUT,,FUT,FNO,,,SENSEX,1,2026-12-31,,20,0.05,1001,1,1,1
";

/// And Groww's.
fn groww_listings() -> Arc<LoadedListings> {
    let nse = flinttrade_core::codes::Exchange::Nse;
    let file = ContractListing::from_groww(nse, GROWW_FILE.as_bytes());
    let listings = LoadedListings::new();
    listings.load(Exchange::Nse, date!(2026 - 12 - 29), file.expect("listing"));
    Arc::new(listings)
}

const IND_SHARES: &str = "\
EXCH,SEGMENT,SECURITY_ID,INSTRUMENT_NAME,TRADING_SYMBOL,SERIES,SYMBOL_NAME
NSE,E,2885,EQUITY,RELIANCE-EQ,EQ,RELIANCE
";
const IND_CONTRACTS: &str = "\
EXCH,SEGMENT,SECURITY_ID,INSTRUMENT_NAME,TRADING_SYMBOL,LOT_UNITS,EXPIRY_DATE,STRIKE_PRICE,\
OPTION_TYPE,SYMBOL_NAME,FREEZE_QTY
NSE,FNO,43210,OPTIDX,NIFTY26DEC24500CE,65,12/29/2026 14:30,24500.00000,CE,NIFTY,1801
BSE,FNO,861,FUTIDX,SENSEX26DECFUT,20,12/31/2026 14:30,0.00000,,SENSEX,1001
";
const IND_INDICES: &str = "EXCH,SEGMENT,SECURITY_ID\nNSE,NIFTY 50,40000001\n";

/// And INDmoney's.
fn indmoney_listings() -> Arc<LoadedListings> {
    let nse = flinttrade_core::codes::Exchange::Nse;
    let [shares, contracts, indices] = [IND_SHARES, IND_CONTRACTS, IND_INDICES].map(str::as_bytes);
    let file = ContractListing::from_indmoney(nse, shares, contracts, indices);
    let listings = LoadedListings::new();
    listings.load(Exchange::Nse, date!(2026 - 12 - 29), file.expect("listing"));
    Arc::new(listings)
}

const KOTAK_SHARES: &str = "\
pSymbol,pGroup,pExchSeg,pInstType,pSymbolName,pTrdSymbol
2885,EQ,nse_cm,,RELIANCE,RELIANCE-EQ
";
const KOTAK_CONTRACTS: &str = "\
pSymbol,pExchSeg,pSymbolName,pTrdSymbol,pOptionType,lExpiryDate,dStrikePrice;,lLotSize
43210,nse_fo,NIFTY,NIFTY26DEC24500CE,CE,1483025400,2450000,65
861,bse_fo,SENSEX,SENSEX26DECFUT,XX,1798707600,-1,20
";

/// And Kotak Neo's.
fn kotak_listings() -> Arc<LoadedListings> {
    let nse = flinttrade_core::codes::Exchange::Nse;
    let [shares, contracts] = [KOTAK_SHARES, KOTAK_CONTRACTS].map(str::as_bytes);
    let file = ContractListing::from_kotakneo(nse, shares, contracts);
    let listings = LoadedListings::new();
    listings.load(Exchange::Nse, date!(2026 - 12 - 29), file.expect("listing"));
    Arc::new(listings)
}

fn names() -> Names {
    Names {
        upstox: listings(),
        zerodha: kite_listings(),
        tradesmart: smart_listings(),
        dhan: dhan_listings(),
        groww: groww_listings(),
        indmoney: indmoney_listings(),
        kotakneo: kotak_listings(),
    }
}

fn market() -> Arc<LoadedMarket> {
    let market = LoadedMarket::new();
    let holidays = BTreeSet::from([date!(2026 - 12 - 25)]);
    market.load(Exchange::Nse, 2026, &holidays).expect("nse");
    Arc::new(market)
}

fn position(quantity: i64) -> Value {
    json!({
        "exchange": "NFO", "instrument_token": "NSE_FO|35000", "product": "I",
        "trading_symbol": "NIFTY 24500 CE 29 DEC 26", "quantity": quantity,
        "overnight_quantity": 0, "average_price": 100, "last_price": 90, "multiplier": 1.0
    })
}

fn working(quantity: i64) -> Value {
    json!({
        "order_id": "7", "instrument_token": "NSE_FO|35000",
        "trading_symbol": "NIFTY 24500 CE 29 DEC 26", "transaction_type": "BUY", "product": "I",
        "order_type": "SL", "validity": "DAY", "quantity": quantity, "filled_quantity": 0,
        "pending_quantity": quantity, "price": 121, "trigger_price": 120, "average_price": 0,
        "status": "trigger pending"
    })
}

/// An account short one lot of the call, sold today, with ten shares.
fn trading(upstox: &Upstox) {
    let funds = json!({"available_to_trade": {"total": 90000,
        "cash_available_to_trade": {"total": 90000, "cash": {"opening_balance": 120000},
            "margin_used": {"total": 30000}}}});
    upstox.will(FUNDS_PATH, 200, &data(&funds));
    upstox.will(POSITIONS_PATH, 200, &data(&json!([position(-65)])));
    upstox.will(MTF_PATH, 200, &data(&json!([])));
    let shares = json!([{"isin": "INE002A01018", "exchange": "NSE", "quantity": 10,
        "instrument_token": "NSE_EQ|INE002A01018", "trading_symbol": "RELIANCE",
        "t1_quantity": 0, "average_price": 2400, "product": "D"}]);
    upstox.will(HOLDINGS_PATH, 200, &data(&shares));
    upstox.will(ORDERS_PATH, 200, &data(&json!([working(65)])));
    let fill = json!([{"trade_id": "9", "order_id": "1", "instrument_token": "NSE_FO|35000",
        "trading_symbol": "NIFTY 24500 CE 29 DEC 26", "transaction_type": "SELL",
        "product": "I", "quantity": 65, "average_price": 100,
        "exchange_timestamp": "29-Dec-2026 09:31:03"}]);
    upstox.will(TRADES_PATH, 200, &data(&fill));
    let prices = json!({
        "NSE_FO:NIFTY": {"instrument_token": "NSE_FO|35000", "last_price": 90, "cp": 95},
        "NSE_EQ:RELIANCE": {"instrument_token": "NSE_EQ|INE002A01018", "last_price": 2510,
                            "cp": 2500},
    });
    upstox.will(PRICE_PATH, 200, &data(&prices));
    let greeks = json!({"NSE_FO:NIFTY": {"instrument_token": "NSE_FO|35000", "last_price": 90,
        "delta": 0.5, "vega": 10}});
    upstox.will(GREEKS_PATH, 200, &data(&greeks));
    let margin = json!({"required_margin": 150000, "final_margin": 140000.5});
    upstox.will(MARGIN_PATH, 200, &data(&margin));
}

fn call(side: Side, quantity: i64) -> OrderBody {
    OrderBody {
        symbol: CALL.to_owned(),
        exchange: "NFO".to_owned(),
        side,
        quantity,
        product: Product::Mis,
        order_type: OrderType::Limit,
        price: number("90"),
        trigger_price: Decimal::ZERO,
        validity: None,
        last_price: None,
        strategy: String::new(),
        exit_only: false,
        instrument: None,
        note: String::new(),
        leverage: None,
        part: None,
    }
}

/// Asks the reads something, off the runtime's threads as the engine does.
async fn ask<T: Send + 'static>(
    reads: &Arc<LiveReads>,
    question: impl FnOnce(&LiveReads) -> T + Send + 'static,
) -> T {
    let reads = Arc::clone(reads);
    tokio::task::spawn_blocking(move || question(&reads))
        .await
        .expect("asked")
}

fn reads(desk: &Desk, clock: &Hands) -> Arc<LiveReads> {
    Arc::new(LiveReads::new(
        Arc::clone(&desk.accounts),
        names(),
        market(),
        Arc::new(clock.clone()),
        tokio::runtime::Handle::current(),
    ))
}

async fn reading(dir: &Path, upstox: &Upstox, clock: &Hands) -> (Desk, Arc<LiveReads>) {
    trading(upstox);
    let desk = owned(dir, upstox, clock).await;
    let reads = reads(&desk, clock);
    (desk, reads)
}

#[tokio::test(flavor = "multi_thread")]
async fn trades_read_before_the_contract_file_get_their_names_soon_after() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    trading(&upstox);
    let desk = owned(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    let late = Arc::new(LoadedListings::new());
    let reads = Arc::new(LiveReads::new(
        Arc::clone(&desk.accounts),
        Names {
            upstox: Arc::clone(&late),
            ..names()
        },
        market(),
        Arc::new(clock.clone()),
        tokio::runtime::Handle::current(),
    ));
    let keeper = TradeKeeper::new(Arc::clone(&reads), dir.path());
    let keeper = Arc::new(Mutex::new(keeper));
    let round = async |seconds: u64| {
        let keeper = Arc::clone(&keeper);
        let now = std::time::Duration::from_secs(seconds);
        let round = move || keeper.lock().expect("keeper").round(now);
        assert_eq!(tokio::task::spawn_blocking(round).await.expect("round"), 1);
        let path = dir.path().join(broker_trades::DB_NAME);
        let mut db = BrokerTradesDb::open(&path).expect("open");
        let day = date!(2026 - 12 - 29);
        db.journal(day, day).expect("read").remove(0)
    };
    assert_eq!(round(0).await.symbol, "NIFTY 24500 CE 29 DEC 26");
    late.load(Exchange::Nse, date!(2026 - 12 - 29), nse_file());
    // The very next round, not five minutes later.
    let named = round(30).await;
    assert_eq!(named.symbol, CALL);
    assert!(named.fees.is_some());
    drop((keeper, reads));
    desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_days_trades_are_kept_for_the_journal() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let (desk, reads) = reading(dir.path(), &upstox, &clock).await;
    let keeper = TradeKeeper::new(Arc::clone(&reads), dir.path());
    let keeper = Arc::new(Mutex::new(keeper));
    let round = async |minutes: u64| {
        let keeper = Arc::clone(&keeper);
        let now = std::time::Duration::from_secs(minutes * 60);
        let round = move || keeper.lock().expect("keeper").round(now);
        tokio::task::spawn_blocking(round).await.expect("round")
    };
    let kept = || {
        let path = dir.path().join(broker_trades::DB_NAME);
        let mut db = BrokerTradesDb::open(&path).expect("open");
        let day = date!(2026 - 12 - 29);
        db.journal(day, day).expect("read")
    };
    assert_eq!(round(0).await, 0, "not signed in");
    desk.sign_in().await;
    // A trade list with yesterday's fill in it is not today's.
    *clock.0.lock().expect("clock") = datetime!(2026-12-30 09:05 +5:30);
    assert_eq!(round(0).await, 0);
    *clock.0.lock().expect("clock") = datetime!(2026-12-29 08:59 +5:30);
    assert_eq!(round(0).await, 0, "too early");
    *clock.0.lock().expect("clock") = datetime!(2026-12-29 10:00 +5:30);
    assert_eq!(round(0).await, 1);
    assert_eq!(round(4).await, 0, "not due yet");
    assert_eq!(round(5).await, 1);

    let trades = kept();
    assert_eq!(trades.len(), 1, "read twice, kept once");
    let sold = &trades[0];
    assert_eq!(
        (sold.symbol.as_str(), sold.exchange.as_str()),
        (CALL, "NFO")
    );
    assert_eq!((sold.action.as_str(), sold.quantity), ("SELL", 65));
    assert_eq!(sold.account, "upstox:main");
    assert_eq!(sold.pnl, None, "it opened a position");
    assert!(sold.fees.is_some());

    // One book unread: nothing is guessed, and it is tried again next round.
    // The books just read are used again for a second.
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    upstox.will(HOLDINGS_PATH, 500, "{}");
    *clock.0.lock().expect("clock") = datetime!(2026-12-29 16:00 +5:30);
    assert_eq!(round(400).await, 0);
    trading(&upstox);
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    assert_eq!(round(401).await, 1);
    assert_eq!(round(430).await, 0, "half an hour in the evening");
    assert_eq!(round(431).await, 1);
    drop((keeper, reads));
    desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_orders_checks_read_the_whole_account_in_flinttrades_names() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let (desk, reads) = reading(dir.path(), &upstox, &clock).await;
    let entry = call(Side::Sell, 65);
    let asked = entry.clone();
    let before = ask(&reads, move |r| r.safety_inputs("upstox:main", &asked)).await;
    assert_eq!(before, Err(Unread::Account), "not signed in");
    desk.sign_in().await;

    let asked = entry.clone();
    let inputs = ask(&reads, move |r| r.safety_inputs("upstox:main", &asked)).await;
    let inputs = inputs.expect("inputs");
    let mut held: Vec<_> = inputs
        .positions
        .iter()
        .map(|p| {
            (
                p.symbol.as_str(),
                p.exchange.as_str(),
                p.product.as_str(),
                p.quantity.as_str(),
            )
        })
        .collect();
    held.sort_unstable();
    assert_eq!(
        held,
        [
            (CALL, "NFO", "MIS", "-65"),
            ("RELIANCE", "NSE", "CNC", "10")
        ]
    );
    assert_eq!(inputs.ltp, Some(number("90")));
    assert_eq!(inputs.used_margin, number("30000"));
    assert_eq!(inputs.total_balance, number("120000"));
    assert_eq!(inputs.starting_capital, Some(number("120000")));
    // 65 sold at 100 and now at 90, and 10 shares up 10 each.
    assert_eq!(inputs.daily_pnl, Some(number("750")));
    // Short 65 and 65 more. The resting buy would only make it smaller.
    assert_eq!((inputs.net_delta, inputs.net_vega), (-65.0, -1300.0));
    assert_eq!(inputs.carried.len(), 1);
    assert_eq!(
        (
            inputs.carried[0].symbol.as_str(),
            inputs.carried[0].quantity
        ),
        ("RELIANCE", 10)
    );
    assert_eq!(inputs.carried[0].average, number("2400"));
    assert_eq!(
        (inputs.fills[0].symbol.as_str(), inputs.fills[0].side),
        (CALL, Side::Sell)
    );
    assert_eq!(
        inputs.fills[0].at.as_offset(),
        datetime!(2026-12-29 09:31:03 +5:30)
    );

    let resting = ask(&reads, |r| r.open_order("upstox:main", "7"))
        .await
        .expect("resting");
    assert_eq!((resting.symbol.as_str(), resting.quantity), (CALL, 65));
    assert_eq!(resting.trigger_price, number("120"));
    let margin = ask(&reads, move |r| r.required_margin("upstox:main", &entry)).await;
    assert_eq!(margin, Some(number("150000")));
    assert!(upstox.sent(MARGIN_PATH)[0].1.contains("NSE_FO|35000"));
    // One order's checks ask several times; the broker is asked once.
    assert_eq!(upstox.sent(POSITIONS_PATH).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_book_that_is_not_whole_leaves_the_days_result_out_but_not_the_position() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    for (path, status, body) in [
        (
            POSITIONS_PATH,
            200,
            data(&json!([position(-65), {"instrument_token": "NEW|1"}])),
        ),
        (MTF_PATH, 500, "{}".to_owned()),
        (HOLDINGS_PATH, 500, "{}".to_owned()),
        (TRADES_PATH, 500, "{}".to_owned()),
        (FUNDS_PATH, 423, "{}".to_owned()),
        (PRICE_PATH, 500, "{}".to_owned()),
    ] {
        trading(&upstox);
        // No resting order, so buying one lot only closes the short.
        upstox.will(ORDERS_PATH, 200, &data(&json!([])));
        let exit = call(Side::Buy, 65);
        let reads = reads(&desk, &clock);
        let whole = exit.clone();
        let inputs = ask(&reads, move |r| r.safety_inputs("upstox:main", &whole)).await;
        assert!(inputs.is_ok_and(|inputs| inputs.daily_pnl.is_some()));

        upstox.will(path, status, &body);
        let reads = self::reads(&desk, &clock);
        let inputs = ask(&reads, move |r| r.safety_inputs("upstox:main", &exit)).await;
        let inputs = inputs.unwrap_or_else(|_| panic!("{path}: an exit still has its inputs"));
        assert_eq!(inputs.daily_pnl, None, "{path}");
        assert!(
            inputs
                .positions
                .iter()
                .any(|p| p.symbol == CALL && p.quantity == "-65"),
            "{path}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_entry_waits_for_the_options_risk_and_an_exit_does_not() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let (desk, reads) = reading(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    upstox.will(ORDERS_PATH, 200, &data(&json!([])));
    upstox.will(GREEKS_PATH, 500, "{}");
    let entry = call(Side::Sell, 65);
    let entry = ask(&reads, move |r| r.safety_inputs("upstox:main", &entry)).await;
    assert_eq!(entry, Err(Unread::Greeks));
    let exit = call(Side::Buy, 65);
    let exit = ask(&reads, move |r| r.safety_inputs("upstox:main", &exit)).await;
    let exit = exit.expect("an exit");
    assert_eq!((exit.net_delta, exit.net_vega), (0.0, 0.0));
    assert_eq!(exit.daily_pnl, Some(number("750")));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_book_that_is_not_whole_is_unavailable_never_empty() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let (desk, reads) = reading(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    upstox.will(ORDERS_PATH, 200, &data(&json!([{"order_id": "8"}])));
    assert_eq!(ask(&reads, |r| r.open_orders("upstox:main")).await, None);
    assert_eq!(
        ask(&reads, |r| r.open_order("upstox:main", "7")).await,
        None
    );
    let exit = call(Side::Buy, 65);
    let exit = ask(&reads, move |r| r.safety_inputs("upstox:main", &exit)).await;
    assert_eq!(exit, Err(Unread::Orders), "nothing proves it only closes");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_the_broker_ended_and_yesterdays_file_give_nothing() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let (desk, reads) = reading(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    let positions = ask(&reads, |r| r.positions("upstox:main")).await;
    assert_eq!(positions.map(|held| held.len()), Some(2));
    assert_eq!(ask(&reads, |r| r.positions("upstox:other")).await, None);
    assert_eq!(ask(&reads, |r| r.positions("dhan:main")).await, None);

    *clock.0.lock().expect("clock") += Duration::hours(15);
    let entry = call(Side::Sell, 65);
    let entry = ask(&reads, move |r| r.required_margin("upstox:main", &entry)).await;
    assert_eq!(
        entry,
        Some(number("150000")),
        "until half past six the file stands"
    );

    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    upstox.will(POSITIONS_PATH, 401, "{}");
    assert_eq!(ask(&reads, |r| r.positions("upstox:main")).await, None);
    let main = AccountRef::parse("upstox/main").expect("account");
    assert!(desk.accounts.session(&main).is_none(), "forgotten");
}

// ------------------------------------------------ sending a Live order

const PLACE_PATH: &str = "/v3/order/place";
const MODIFY_PATH: &str = "/v3/order/modify";
const CANCEL_PATH: &str = "/v3/order/cancel";

/// A signed-in account, what reads it and what writes to it.
struct Writing {
    selector: &'static str,
    dir: tempfile::TempDir,
    upstox: Upstox,
    desk: Desk,
    reads: Arc<LiveReads>,
    writer: Arc<LiveWriter>,
}

fn person() -> RequestIdentity {
    RequestIdentity {
        jti: "session-1".to_owned(),
        actor_type: ActorType::Human,
        actor_id: "owner".to_owned(),
        mode: Mode::Live,
        intent_source: None,
        external_nonce_hash: None,
    }
}

fn writer(dir: &Path, upstox: &Upstox, reads: &Arc<LiveReads>) -> Arc<LiveWriter> {
    let mut configuration = Configuration::new();
    configuration.base_path.clone_from(&upstox.base);
    configuration.client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("client");
    let writer = LiveWriter::new(
        Arc::clone(reads),
        Doors {
            upstox: configuration,
            zerodha: ZerodhaAccount::new(&upstox.base),
            tradesmart: TradeSmartAccount::new(&upstox.base),
            delta: DeltaAccount::new(&upstox.base, || datetime!(2026-12-29 10:00 +5:30))
                .expect("client"),
            dhan: DhanAccount::new(&upstox.base).expect("client"),
            groww: GrowwAccount::new(&upstox.base).expect("client"),
            indmoney: IndMoneyAccount::new(&upstox.base, &upstox.base).expect("client"),
            kotakneo: KotakNeoAccount::new(&upstox.base).expect("client"),
        },
        EmergencyJournal::new(dir),
        &dir.join(live_attempts::DB_NAME),
    );
    Arc::new(writer.expect("writer"))
}

async fn writing() -> Writing {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let (desk, reads) = reading(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    upstox.will(PLACE_PATH, 200, &data(&json!({"order_ids": ["51"]})));
    upstox.will(MODIFY_PATH, 200, &data(&json!({"order_id": "7"})));
    upstox.will(CANCEL_PATH, 200, &data(&json!({"order_id": "7"})));
    written_to("upstox:main", dir, upstox, desk, reads)
}

fn written_to(
    selector: &'static str,
    dir: tempfile::TempDir,
    upstox: Upstox,
    desk: Desk,
    reads: Arc<LiveReads>,
) -> Writing {
    let writer = writer(dir.path(), &upstox, &reads);
    Writing {
        selector,
        dir,
        upstox,
        desk,
        reads,
        writer,
    }
}

impl Writing {
    /// One write by `by`, off the runtime's threads, the kill switch as
    /// `pressed` says.
    async fn write(
        &self,
        by: RequestIdentity,
        pressed: bool,
        write: impl FnOnce(&LiveWriter, &LiveWrite<'_>) -> EngineResponse + Send + 'static,
    ) -> EngineResponse {
        let (writer, selector) = (Arc::clone(&self.writer), self.selector);
        tokio::task::spawn_blocking(move || {
            let latch = || {
                let mut switch = KillSwitch::new();
                if pressed {
                    switch.restore_episode();
                }
                switch
            };
            write(&writer, &LiveWrite::new(selector, &by, &latch))
        })
        .await
        .expect("written")
    }

    async fn place(&self, order: OrderBody) -> EngineResponse {
        self.write(person(), false, move |writer, write| {
            writer.place(write, &order, Some(number("90")))
        })
        .await
    }

    fn sent(&self, path: &str) -> Vec<Value> {
        self.upstox
            .sent(path)
            .iter()
            .map(|(bearer, body)| {
                assert_eq!(bearer, "Bearer tok-one");
                serde_json::from_str(body).expect("json")
            })
            .collect()
    }
}

fn resting() -> OpenOrder {
    OpenOrder {
        order_id: "7".to_owned(),
        symbol: CALL.to_owned(),
        exchange: "NFO".to_owned(),
        side: Side::Buy,
        product: Product::Mis,
        order_type: OrderType::Limit,
        quantity: 65,
        price: number("80"),
        trigger_price: Decimal::ZERO,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_order_goes_to_upstox_once_as_it_was_checked() {
    let live = writing().await;
    let mut order = call(Side::Buy, 65);
    order.price = number("90.05");
    let answer = live.place(order).await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(answer.body["status"], "success");
    assert_eq!(answer.body["order_id"], "51");
    let sent = live.sent(PLACE_PATH);
    assert_eq!(
        sent,
        [json!({
            "instrument_token": "NSE_FO|35000", "quantity": 65, "product": "I",
            "validity": "DAY", "price": 90.05, "order_type": "LIMIT",
            "transaction_type": "BUY", "disclosed_quantity": 0, "trigger_price": 0,
            "is_amo": false, "slice": false, "tag": ""
        })]
    );
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_sends_the_whole_order_and_only_what_upstox_can_change() {
    let live = writing().await;
    let mut to = call(Side::Buy, 65);
    to.price = number("88");
    let dearer = to.clone();
    let answer = live
        .write(person(), false, move |writer, write| {
            // Not priced by the checks: the last price is read here.
            writer.modify(write, &resting(), &dearer, None)
        })
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(answer.body["order_id"], "7");
    assert_eq!(
        live.sent(MODIFY_PATH),
        [json!({
            "order_id": "7", "order_type": "LIMIT", "price": 88, "trigger_price": 0,
            "validity": "DAY", "quantity": 65
        })]
    );
    to.side = Side::Sell;
    let answer = live
        .write(person(), false, move |writer, write| {
            writer.modify(write, &resting(), &to, Some(number("90")))
        })
        .await;
    assert_eq!(answer.code(), "unsupported_change");
    assert_eq!(live.sent(MODIFY_PATH).len(), 1);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn every_live_order_that_left_is_in_the_audit_log() {
    let live = writing().await;
    let log = live.dir.path().join("audit");
    let folder = log.clone();
    let attempts = live.dir.path().join("live_attempts.sqlite");
    let audited = Arc::new(AuditedOrders::new(
        Arc::clone(&live.writer),
        move || Ok(AuditChain::at(&folder)),
        &attempts,
    ));
    let write = |pressed: bool, f: fn(&dyn LiveOrders, &LiveWrite<'_>) -> EngineResponse| {
        let audited = Arc::clone(&audited);
        live.write(person(), pressed, move |_, write| f(&*audited, write))
    };
    let place = |orders: &dyn LiveOrders, write: &LiveWrite<'_>| {
        orders.place(write, &call(Side::Buy, 65), Some(number("90")))
    };
    assert_eq!(write(false, place).await.status, 200);
    write(false, |orders, write| {
        orders.modify(write, &resting(), &call(Side::Buy, 65), Some(number("90")))
    })
    .await;
    write(false, |orders, write| orders.cancel(write, "7")).await;
    // Never left: nothing to record.
    assert_eq!(write(true, place).await.status, 403);
    live.upstox.will(ORDERS_PATH, 200, &data(&json!([])));
    write(false, |orders, write| orders.cancel_all(write)).await;
    live.upstox.will(PLACE_PATH, 400, r#"{"status":"error"}"#);
    assert_eq!(write(false, place).await.status, 400);
    live.upstox.will(PLACE_PATH, 500, "{}");
    assert_eq!(write(false, place).await.body["order_outcome"], "unknown");
    // Closing the app waits for what is not written yet.
    drop(audited);

    let report = AuditChain::at(&log).verify().expect("verify");
    assert_eq!((report.checked, report.broken), (6, None));
    let day = std::fs::read_dir(&log)
        .expect("log")
        .map(|entry| entry.expect("entry").path())
        .find(|path| path.extension().is_some_and(|kind| kind == "jsonl"))
        .expect("a day");
    let records: Vec<Value> = std::fs::read_to_string(day)
        .expect("text")
        .lines()
        .map(|line| serde_json::from_str(line).expect("json"))
        .collect();
    let types: Vec<_> = records.iter().map(|record| &record["event_type"]).collect();
    assert_eq!(
        types,
        [
            "ORDER_PLACED",
            "ORDER_MODIFIED",
            "ORDER_CANCELLED",
            "ORDERS_CANCELLED_ALL",
            "ORDER_REJECTED",
            "ORDER_OUTCOME_UNKNOWN"
        ]
    );
    let placed = &records[0];
    for (field, value) in [
        ("adapter_id", "upstox"),
        ("account_id", "main"),
        ("actor_id", "owner"),
        ("actor_type", "human"),
        ("operation", "place"),
        ("orderid", "51"),
        ("symbol", CALL),
        ("action", "BUY"),
        ("quantity", "65"),
    ] {
        assert_eq!(placed[field], value, "{field}");
    }
    assert_eq!(records[2]["orderid"], "7");
    assert_eq!(records[5]["operation"], "place");
    live.desk.stop().await;
}

/// What the audit log at `folder` holds, oldest first.
fn audit_records(folder: &Path) -> Vec<Value> {
    let Ok(days) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    days.map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "jsonl"))
        .flat_map(|day| {
            let text = std::fs::read_to_string(day).expect("text");
            text.lines()
                .map(|line| serde_json::from_str(line).expect("json"))
                .collect::<Vec<Value>>()
        })
        .collect()
}

/// Sends an order and notes what was kept about it while it was on its way.
struct Peeks {
    attempts: PathBuf,
    seen: Arc<Mutex<Vec<String>>>,
    answer: EngineResponse,
}

impl LiveOrders for Peeks {
    fn place(&self, _: &LiveWrite<'_>, _: &OrderBody, _: Option<Decimal>) -> EngineResponse {
        let db = LiveAttemptsDb::open(&self.attempts).expect("open");
        let kept = db.audit_records().expect("read");
        *self.seen.lock().expect("seen") = kept.into_iter().map(|kept| kept.1).collect();
        self.answer.clone()
    }

    fn modify(
        &self,
        _: &LiveWrite<'_>,
        _: &OpenOrder,
        _: &OrderBody,
        _: Option<Decimal>,
    ) -> EngineResponse {
        unreachable!("only places")
    }

    fn cancel(&self, _: &LiveWrite<'_>, _: &str) -> EngineResponse {
        unreachable!("only places")
    }

    fn cancel_all(&self, _: &LiveWrite<'_>) -> EngineResponse {
        unreachable!("only places")
    }

    fn exit_all(&self, _: &LiveWrite<'_>) -> EngineResponse {
        unreachable!("only places")
    }

    fn unclear(&self, _: &LiveWrite<'_>) -> EngineResponse {
        unreachable!("only places")
    }

    fn settle(&self, _: &LiveWrite<'_>, _: &Settle) -> EngineResponse {
        unreachable!("only places")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_while_an_order_is_on_its_way_leaves_it_in_the_audit_log() {
    let live = writing().await;
    let log = live.dir.path().join("audit");
    let attempts = live.dir.path().join("live_attempts.sqlite");
    let chain = |folder: PathBuf| move || Ok(AuditChain::at(&folder));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let answered = EngineResponse::new(
        http::StatusCode::OK,
        json!({"status": "success", "order_id": "51"}),
    );
    let peeks = Peeks {
        attempts: attempts.clone(),
        seen: Arc::clone(&seen),
        answer: answered,
    };
    let audited = AuditedOrders::new(peeks, chain(log.clone()), &attempts);
    live.write(person(), false, move |_, write| {
        audited.place(write, &call(Side::Buy, 65), Some(number("90")))
    })
    .await;
    let kept = seen.lock().expect("seen").clone();
    assert_eq!(kept.len(), 1, "kept before it went");
    assert_eq!(audit_records(&log).len(), 1);
    let left = || {
        let db = LiveAttemptsDb::open(&attempts).expect("open");
        db.audit_records().expect("read").len()
    };
    assert_eq!(left(), 0, "and forgotten once it was in the log");

    // The same, had the app stopped there: the next start writes it.
    LiveAttemptsDb::open(&attempts)
        .and_then(|db| db.keep_audit_record(&kept[0]))
        .expect("kept");
    drop(AuditedOrders::new(
        Arc::clone(&live.writer),
        chain(log.clone()),
        &attempts,
    ));
    let records = audit_records(&log);
    assert_eq!(records.len(), 2);
    assert_eq!(records[1]["event_type"], "ORDER_OUTCOME_UNKNOWN");
    assert_eq!(records[1]["code"], "stopped_before_answer");
    for (field, value) in [
        ("adapter_id", "upstox"),
        ("account_id", "main"),
        ("actor_id", "owner"),
        ("operation", "place"),
        ("symbol", CALL),
        ("quantity", "65"),
    ] {
        assert_eq!(records[1][field], value, "{field}");
    }
    assert_eq!(left(), 0);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_the_log_did_not_take_waits_for_the_next_start() {
    let live = writing().await;
    let attempts = live.dir.path().join("live_attempts.sqlite");
    let full = || Err(AuditError::Io(std::io::Error::other("no space")));
    let audited = AuditedOrders::new(Arc::clone(&live.writer), full, &attempts);
    live.write(person(), false, move |_, write| audited.cancel(write, "7"))
        .await;
    let log = live.dir.path().join("audit");
    let folder = log.clone();
    drop(AuditedOrders::new(
        Arc::clone(&live.writer),
        move || Ok(AuditChain::at(&folder)),
        &attempts,
    ));
    let records = audit_records(&log);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["event_type"], "ORDER_CANCELLED");
    assert_eq!(records[0]["orderid"], "7");
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_sends_the_order_number_and_cancel_all_every_one() {
    let live = writing().await;
    let answer = live
        .write(person(), false, |writer, write| writer.cancel(write, "7"))
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    // Upstox has taken the cancel; it has not said that the order is gone.
    assert_eq!(answer.body["cancel_confirmed"], false);
    let asked = |live: &Writing| -> Vec<String> {
        live.upstox
            .sent(CANCEL_PATH)
            .into_iter()
            .map(|(_, query)| query)
            .collect()
    };
    assert_eq!(asked(&live), ["order_id=7"]);

    // More than the ten a second the exchange allows.
    let orders: Vec<Value> = (20..32)
        .map(|id| {
            let mut order = working(65);
            order["order_id"] = json!(id.to_string());
            order
        })
        .collect();
    live.upstox.will(ORDERS_PATH, 200, &data(&json!(orders)));
    let answer = live
        .write(person(), false, |writer, write| writer.cancel_all(write))
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(answer.body["cancelled"], 12);
    assert_eq!(answer.body["cancel_confirmed"], false);
    assert_eq!(asked(&live).len(), 13);

    live.upstox.will(CANCEL_PATH, 400, r#"{"status":"error"}"#);
    let answer = live
        .write(person(), false, |writer, write| writer.cancel_all(write))
        .await;
    assert_eq!(answer.code(), "cancel_all_incomplete");
    assert_eq!(answer.body["cancelled"], 0);
    assert_eq!(answer.body["failed"].as_array().map(Vec::len), Some(12));

    // An order book that is not whole may hide one.
    live.upstox.will(ORDERS_PATH, 500, "{}");
    let answer = live
        .write(person(), false, |writer, write| writer.cancel_all(write))
        .await;
    assert_eq!(answer.status, 503);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_sent_once_the_kill_switch_or_the_daily_loss_limit_holds() {
    let live = writing().await;
    let order = call(Side::Buy, 65);
    let asked = order.clone();
    let answer = live
        .write(person(), true, move |writer, write| {
            writer.place(write, &asked, Some(number("90")))
        })
        .await;
    assert_eq!(answer.status, 403);
    assert_eq!(answer.code(), "kill_switch_active");
    assert_eq!(answer.body["dispatch_outcome"], "refused_before_dispatch");

    let journal = EmergencyJournal::new(live.dir.path());
    journal
        .activate(
            EmergencySource::Mtm,
            "upstox:main",
            "2026-12-29",
            "daily loss",
        )
        .expect("latched");
    let answer = live.place(order.clone()).await;
    assert_eq!(answer.status, 403);
    assert_eq!(answer.code(), "mtm_breaker_active");

    let journal = live.dir.path().join(EMERGENCY_JOURNAL_FILE);
    std::fs::write(journal, "not a database").expect("spoilt");
    let answer = live.place(order).await;
    assert_eq!(answer.code(), "emergency_journal_unavailable");
    assert!(live.sent(PLACE_PATH).is_empty());
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_can_still_cancel_and_close_after_the_daily_loss_limit() {
    let live = writing().await;
    let journal = EmergencyJournal::new(live.dir.path());
    journal
        .activate(
            EmergencySource::Mtm,
            "upstox:main",
            "2026-12-29",
            "daily loss",
        )
        .expect("latched");
    live.upstox
        .will(POSITIONS_PATH, 200, &data(&json!([position(130)])));
    live.upstox.will(ORDERS_PATH, 200, &data(&json!([])));
    let close = || {
        live.write(person(), false, |writer, write| {
            let write = write.reducing(true);
            writer.place(&write, &call(Side::Sell, 195), Some(number("90")))
        })
    };
    let cancel = || {
        live.write(person(), false, |writer, write| {
            writer.cancel(&write.reducing(true), "7")
        })
    };
    assert_eq!(close().await.status, 200);
    // Never more than is open, whatever the order said.
    assert_eq!(live.sent(PLACE_PATH)[0]["quantity"], 130);
    assert_eq!(cancel().await.status, 200);

    // Not while FlintTrade's own closing order may be on its way.
    let (closing, _) = journal
        .reserve(&NewIntent {
            source: EmergencySource::Mtm,
            selector: "upstox:main".to_owned(),
            parent_verb: "exit_all_positions".to_owned(),
            verb: "place_reducing_order".to_owned(),
            payload_hash: "a".repeat(64),
            scope: "position:1".to_owned(),
            target_order_id: String::new(),
            exit_tag: String::new(),
        })
        .expect("kept");
    assert_eq!(close().await.code(), "daily_loss_closing");
    assert_eq!(cancel().await.code(), "daily_loss_closing");
    journal
        .acknowledge(closing.id, &["60".to_owned()])
        .expect("answered");
    assert_eq!(close().await.status, 200);
    live.desk.stop().await;
}

impl Writing {
    /// The daily loss limit's watch on the account, once it was sent an order.
    async fn watched(&self) -> Arc<LiveDesk> {
        assert_eq!(self.place(call(Side::Buy, 65)).await.status, 200);
        let log = self.dir.path().join("audit");
        let record = move |selector: &str, pnl, limit, result: &DispatchResult| {
            let chain = || Ok(AuditChain::at(&log));
            keep_one(&chain, loss_close(selector, pnl, limit, result));
        };
        Arc::new(LiveDesk::new(
            Arc::clone(&self.reads),
            Arc::clone(&self.writer),
            self.dir.path(),
            self.loss_exits(),
            Box::new(record),
        ))
    }

    /// The brokers' own daily loss exits on the account.
    fn loss_exits(&self) -> Arc<LossExits> {
        let kept = self.dir.path().join(live_attempts::DB_NAME);
        Arc::new(LossExits::new(Arc::clone(&self.reads), kept))
    }

    /// Saves a daily loss limit of `rupees`.
    fn limit(&self, rupees: i64) {
        let limits = OrderLimits {
            loss_pause_pct: Decimal::ZERO,
            loss_close_pct: Decimal::ZERO,
            loss_close_rupees: rupees.into(),
            ..OrderLimits::START
        };
        OrderLimitsDb::open(&self.dir.path().join(order_limits::DB_NAME))
            .and_then(|db| db.save_limits(&limits, 1, date!(2026 - 12 - 29)))
            .expect("saved");
    }
}

/// One round of the watch, at `now` seconds.
async fn round(watch: &Arc<Mutex<LossWatch>>, desk: &Arc<LiveDesk>, now: u64) -> Vec<String> {
    let (watch, desk) = (Arc::clone(watch), Arc::clone(desk));
    let now = std::time::Duration::from_secs(now);
    tokio::task::spawn_blocking(move || watch.lock().expect("watch").round(&*desk, now))
        .await
        .expect("round")
}

/// The account a lot short at 100, now at `last`: down 65 times the rise.
fn losing(live: &Writing, last: i64) {
    let mut short = position(-65);
    short["last_price"] = json!(last);
    live.upstox
        .will(POSITIONS_PATH, 200, &data(&json!([short])));
    live.upstox.will(
        PRICE_PATH,
        200,
        &data(&json!({
            "NSE_FO:NIFTY": {"instrument_token": "NSE_FO|35000", "last_price": last, "cp": 95},
            "NSE_EQ:RELIANCE": {"instrument_token": "NSE_EQ|INE002A01018", "last_price": 2500,
                                "cp": 2500},
        })),
    );
    live.upstox.will(GTT_BOOK_PATH, 200, &data(&json!([])));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_daily_loss_limit_cancels_and_closes_the_account_once() {
    let live = writing().await;
    let (desk, watch) = (live.watched().await, Arc::default());
    let before = live.sent(PLACE_PATH).len();
    live.limit(2_000);
    // Down 1,950: inside the limit.
    losing(&live, 130);
    assert_eq!(live.reads.together(), None, "not measured yet");
    assert!(round(&watch, &desk, 0).await.is_empty());
    assert_eq!(live.reads.together(), Some((-1_950).into()));
    assert_eq!(live.sent(PLACE_PATH).len(), before);

    // Down 2,600. The waiting stop goes first, then the lot is bought back.
    losing(&live, 140);
    let over = json!([{"order_id": "7", "instrument_token": "NSE_FO|35000",
        "trading_symbol": "NIFTY 24500 CE 29 DEC 26", "transaction_type": "BUY", "product": "I",
        "order_type": "SL", "validity": "DAY", "quantity": 65, "filled_quantity": 0,
        "pending_quantity": 0, "price": 121, "trigger_price": 120, "average_price": 0,
        "status": "cancelled"}]);
    live.upstox
        .will_after(CANCEL_PATH, ORDERS_PATH, &data(&over));
    live.upstox
        .will_after(PLACE_PATH, POSITIONS_PATH, &data(&json!([])));
    assert_eq!(round(&watch, &desk, 30).await, ["upstox:main"]);
    assert_eq!(live.upstox.sent(CANCEL_PATH).len(), 1);
    let sent = live.sent(PLACE_PATH);
    assert_eq!(sent.len(), before + 1, "{sent:?}");
    assert_eq!(sent[before]["transaction_type"], "BUY");
    assert_eq!(sent[before]["quantity"], 65);

    // No new entry today, and nothing is closed twice.
    let entry = live.place(call(Side::Buy, 65)).await;
    assert_eq!(entry.code(), "mtm_breaker_active");
    assert!(round(&watch, &desk, 900).await.is_empty());
    assert_eq!(live.sent(PLACE_PATH).len(), before + 1);
    assert!(!live.writer.loss_close_unfinished("upstox:main"));
    let log = std::fs::read_dir(live.dir.path().join("audit")).expect("log");
    let log: String = log
        .filter_map(|file| std::fs::read_to_string(file.ok()?.path()).ok())
        .collect();
    assert_eq!(log.matches("DAILY_LOSS_CLOSE").count(), 1, "{log}");
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_close_with_no_answer_holds_the_persons_own_until_it_is_finished() {
    let live = writing().await;
    let (desk, watch) = (live.watched().await, Arc::default());
    live.limit(2_000);
    losing(&live, 140);
    live.upstox.will(ORDERS_PATH, 200, &data(&json!([])));
    live.upstox.will_hang_up(PLACE_PATH);
    let look = || live.write(person(), true, |writer, write| writer.unclear(write));
    assert_eq!(look().await.body["loss_close"], Value::Null);
    assert_eq!(round(&watch, &desk, 0).await, ["upstox:main"]);
    assert!(live.writer.loss_close_unfinished("upstox:main"));
    // The person is told, and that it is not over yet.
    assert_eq!(look().await.body["loss_close"], "unfinished");
    let cancel = || {
        live.write(person(), false, |writer, write| {
            writer.cancel(&write.reducing(true), "7")
        })
    };
    assert_eq!(cancel().await.code(), "daily_loss_closing");

    // It had filled. The next round sees the account flat and ends the close,
    // though the day is no longer past the limit.
    losing(&live, 90);
    live.upstox.will(POSITIONS_PATH, 200, &data(&json!([])));
    assert_eq!(round(&watch, &desk, 60).await, ["upstox:main"]);
    assert!(!live.writer.loss_close_unfinished("upstox:main"));
    assert_eq!(look().await.body["loss_close"], "done");
    assert_eq!(cancel().await.status, 200);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_close_that_could_send_nothing_leaves_the_person_free_to_close() {
    let live = writing().await;
    live.limit(2_000);
    losing(&live, 140);
    live.upstox.will(GTT_BOOK_PATH, 500, "{}");
    live.upstox.will(ORDERS_PATH, 500, "{}");
    let writer = Arc::clone(&live.writer);
    let close = move || writer.close_for_loss("upstox:main", (-2_600).into(), (-2_000).into());
    let result = tokio::task::spawn_blocking(close).await.expect("closed");
    assert!(!result.complete());
    assert!(live.sent(PLACE_PATH).is_empty());
    // Still to be finished, and the person can close it first.
    assert!(live.writer.loss_close_unfinished("upstox:main"));
    let cancelled = live
        .write(person(), false, |writer, write| {
            writer.cancel(&write.reducing(true), "7")
        })
        .await;
    assert_eq!(cancelled.status, 200, "{:?}", cancelled.body);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_kill_switch_closes_an_account_signed_in_only_here() {
    let live = writing().await;
    losing(&live, 90);
    live.upstox.will(ORDERS_PATH, 200, &data(&json!([])));
    live.upstox
        .will_after(PLACE_PATH, POSITIONS_PATH, &data(&json!([])));
    // A Python engine that is gone: its switch is not on, so the press is
    // not complete, and the account is closed all the same.
    let gone = "127.0.0.1:1".parse().expect("addr");
    let runtime = tokio::runtime::Handle::current();
    let (reads, writer) = (Arc::clone(&live.reads), Arc::clone(&live.writer));
    let runner = EveryAccount::new(
        Some(FlaskEmergency::new(gone, runtime)),
        reads,
        Some(writer),
    );
    let press = move || {
        let principal = Principal {
            actor_id: "owner".to_owned(),
            token_id: "session-1".to_owned(),
        };
        let path = "/api/v1/safety/kill-switch";
        let request = EngineRequest::new(Method::POST, path, HeaderMap::new(), vec![], "peer");
        runner.run(&principal, &request)
    };
    let report = tokio::task::spawn_blocking(press).await.expect("pressed");
    assert!(!report.complete);
    let account = &report.actions["targets"][0];
    assert_eq!(account["selector"], "upstox:main", "{}", report.actions);
    assert_eq!(account["complete"], true, "{}", report.actions);
    let sent = live.sent(PLACE_PATH);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["transaction_type"], "BUY");
    assert_eq!(sent[0]["quantity"], 65);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_python_the_kill_switch_answers_for_every_account_itself() {
    let live = writing().await;
    let press = |reads: &Arc<LiveReads>, writer: Option<&Arc<LiveWriter>>| {
        let runner = EveryAccount::new(None, Arc::clone(reads), writer.cloned());
        let press = move || {
            let principal = Principal {
                actor_id: "owner".to_owned(),
                token_id: "session-1".to_owned(),
            };
            let path = "/api/v1/safety/kill-switch";
            let request = EngineRequest::new(Method::POST, path, HeaderMap::new(), vec![], "peer");
            let report = runner.run(&principal, &request);
            let reset = runner.authorise_reset(&principal, &request);
            assert_eq!(reset.authorisation, Authorisation::Granted);
            report
        };
        async move { tokio::task::spawn_blocking(press).await.expect("pressed") }
    };
    // Live orders are locked: nothing is closed, and it says so.
    let locked = press(&live.reads, None).await;
    assert!(!locked.complete, "{}", locked.actions);
    assert!(live.sent(PLACE_PATH).is_empty());

    losing(&live, 90);
    live.upstox.will(ORDERS_PATH, 200, &data(&json!([])));
    live.upstox
        .will_after(PLACE_PATH, POSITIONS_PATH, &data(&json!([])));
    let closed = press(&live.reads, Some(&live.writer)).await;
    assert!(closed.complete, "{}", closed.actions);
    assert_eq!(live.sent(PLACE_PATH).len(), 1);
    live.desk.stop().await;

    // With no account at all there is nothing left open.
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let (desk, reads) = reading(dir.path(), &upstox, &clock).await;
    let none = press(&reads, None).await;
    assert!(none.complete, "{}", none.actions);
    desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_closes_the_whole_account_and_again_when_more_is_opened() {
    let live = writing().await;
    let all = || {
        live.write(person(), false, |writer, write| {
            writer.exit_all(&write.reducing(true))
        })
    };
    let flat = data(&json!([]));
    live.upstox.will(ORDERS_PATH, 200, &flat);
    for closed in 1..=2 {
        losing(&live, 90);
        live.upstox.will_after(PLACE_PATH, POSITIONS_PATH, &flat);
        let answer = all().await;
        assert_eq!(answer.status, 200, "{:?}", answer.body);
        assert_eq!(answer.body["complete"], true);
        let sent = live.sent(PLACE_PATH);
        assert_eq!(sent.len(), closed, "{sent:?}");
        assert_eq!(sent[closed - 1]["transaction_type"], "BUY");
        assert_eq!(sent[closed - 1]["quantity"], 65);
    }
    // Nothing latched: a new order goes.
    assert_eq!(live.place(call(Side::Buy, 65)).await.status, 200);

    // What cannot be proved closed is never called closed.
    let before = live.sent(PLACE_PATH).len();
    losing(&live, 90);
    live.upstox.will(GTT_BOOK_PATH, 500, "{}");
    live.upstox.will(ORDERS_PATH, 500, "{}");
    let answer = all().await;
    assert_eq!(answer.code(), "exit_all_incomplete", "{:?}", answer.body);
    assert_eq!(answer.body["complete"], false);
    assert_eq!(live.sent(PLACE_PATH).len(), before);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_checked_before_the_account_was_closed_is_not_sent_after_it() {
    let live = writing().await;
    losing(&live, 90);
    live.upstox.will(POSITIONS_PATH, 200, &data(&json!([])));
    live.upstox.will(ORDERS_PATH, 200, &data(&json!([])));
    let closing = live.write(person(), false, |writer, write| {
        writer.exit_all(&write.reducing(true))
    });
    let entry = async {
        // Once the close has begun to read the account.
        while live.upstox.sent(GTT_BOOK_PATH).is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        live.place(call(Side::Buy, 65)).await
    };
    let (closed, entry) = tokio::join!(closing, entry);
    assert_eq!(closed.status, 200, "{:?}", closed.body);
    assert_eq!(entry.code(), "live_account_busy", "{:?}", entry.body);
    assert!(live.sent(PLACE_PATH).is_empty());
    // The next one goes.
    assert_eq!(live.place(call(Side::Buy, 65)).await.status, 200);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_earlier_days_loss_does_not_stop_today() {
    let live = writing().await;
    let journal = EmergencyJournal::new(live.dir.path());
    let source = EmergencySource::Mtm;
    journal
        .activate(source, "upstox:main", "2026-12-28", "daily loss")
        .expect("latched");
    assert_eq!(live.place(call(Side::Buy, 65)).await.status, 200);
    assert_eq!(journal.active(source, "upstox:main").expect("read"), None);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_nobody_allowed_sends_nothing() {
    let live = writing().await;
    let mut by = person();
    by.actor_type = ActorType::Agent;
    let order = call(Side::Buy, 65);
    let asked = order.clone();
    let answer = live
        .write(by.clone(), false, move |writer, write| {
            writer.place(write, &asked, Some(number("90")))
        })
        .await;
    assert_eq!(answer.status, 403);
    assert_eq!(answer.code(), "account_not_authorised");
    assert!(live.sent(PLACE_PATH).is_empty());
    // An AI the engine let through is allowed.
    by.intent_source = Some("ai:codex".to_owned());
    let answer = live
        .write(by, false, move |writer, write| {
            writer.place(write, &order, Some(number("90")))
        })
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_is_told_from_no_answer() {
    let live = writing().await;
    let order = call(Side::Buy, 65);
    let short = json!({"status": "error", "errors": [
        {"errorCode": "UDAPI100049", "message": "insufficient funds in AB1234"}
    ]});
    live.upstox.will(PLACE_PATH, 400, &short.to_string());
    let refused = live.place(order.clone()).await;
    assert_eq!(refused.status, 400, "{:?}", refused.body);
    assert_eq!(refused.code(), "insufficient_funds");
    assert_eq!(refused.body["order_outcome"], "rejected");
    assert_eq!(refused.body["broker_code"], "UDAPI100049");
    assert!(!refused.body.to_string().contains("AB1234"));

    // The next order goes, and nobody knows what became of it.
    live.upstox.will_hang_up(PLACE_PATH);
    let lost = live.place(order.clone()).await;
    assert_eq!(lost.status, 500, "{:?}", lost.body);
    assert_eq!(lost.body["dispatch_outcome"], "unknown_after_dispatch");
    assert_eq!(lost.body["order_outcome"], "unknown");
    assert_eq!(lost.body["retry_safe"], false);
    let sent = live.sent(PLACE_PATH).len();

    // Until that is settled no other order goes.
    let held = live.place(order).await;
    assert_eq!(held.code(), "lifecycle_faulted");
    assert_eq!(held.body["dispatch_outcome"], "refused_before_dispatch");
    assert_eq!(live.sent(PLACE_PATH).len(), sent);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_with_no_answer_is_remembered_after_a_restart() {
    let mut live = writing().await;
    let order = call(Side::Buy, 65);
    assert_eq!(live.place(order.clone()).await.status, 200);
    live.writer = writer(live.dir.path(), &live.upstox, &live.reads);
    // One the broker answered holds nothing back.
    assert_eq!(live.place(order.clone()).await.status, 200);
    live.upstox.will_hang_up(PLACE_PATH);
    assert_eq!(live.place(order.clone()).await.status, 500);

    live.upstox
        .will(PLACE_PATH, 200, &data(&json!({"order_ids": ["52"]})));
    let sent = live.sent(PLACE_PATH).len();
    live.writer = writer(live.dir.path(), &live.upstox, &live.reads);
    let held = live.place(order.clone()).await;
    assert_eq!(held.code(), "lifecycle_faulted", "{:?}", held.body);
    assert_eq!(live.sent(PLACE_PATH).len(), sent);
    // A cancel still goes.
    let cancelled = live
        .write(person(), false, |writer, write| writer.cancel(write, "7"))
        .await;
    assert_eq!(cancelled.status, 200, "{:?}", cancelled.body);

    // A record that cannot be read says so, and only a cancel goes.
    let spoiled = tempfile::tempdir().expect("dir");
    std::fs::write(
        spoiled.path().join(live_attempts::DB_NAME),
        "not a database",
    )
    .expect("spoiled");
    live.writer = writer(spoiled.path(), &live.upstox, &live.reads);
    let held = live.place(order).await;
    assert_eq!(held.code(), "lifecycle_critical", "{:?}", held.body);
    let cancelled = live
        .write(person(), false, |writer, write| writer.cancel(write, "7"))
        .await;
    assert_eq!(cancelled.status, 200, "{:?}", cancelled.body);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_settles_an_order_with_no_answer_and_new_orders_go_again() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let (desk, reads) = reading(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    let mut live = written_to("upstox:main", dir, upstox, desk, reads);
    let order = call(Side::Buy, 65);
    live.upstox.will_hang_up(PLACE_PATH);
    assert_eq!(live.place(order.clone()).await.status, 500);
    live.upstox
        .will(PLACE_PATH, 200, &data(&json!({"order_ids": ["52"]})));
    // As well after a restart.
    live.writer = writer(live.dir.path(), &live.upstox, &live.reads);

    let look = || live.write(person(), true, |writer, write| writer.unclear(write));
    let settle = |id: &Value, seen: &[&str], found: Option<&str>| {
        let said = Settle {
            id: id.as_str().expect("id").to_owned(),
            seen: seen.iter().map(|id| (*id).to_owned()).collect(),
            found: found.map(str::to_owned),
        };
        live.write(person(), true, move |writer, write| {
            writer.settle(write, &said)
        })
    };
    let shown = look().await;
    let unclear = &shown.body["unclear"][0];
    assert_eq!(unclear["operation"], "place_order", "{:?}", shown.body);
    assert_eq!(unclear["orders"][0]["symbol"], CALL);
    assert_eq!(unclear["may_be"][0]["order_id"], "7");
    assert_eq!(unclear["may_be"][0]["symbol"], CALL);
    assert_eq!(unclear["can_settle"], false);
    let id = &unclear["id"];
    let early = settle(id, &["7"], Some("7")).await;
    assert_eq!(early.code(), "settle_too_soon");

    *clock.0.lock().expect("clock") += time::Duration::seconds(31);
    assert_eq!(look().await.body["unclear"][0]["can_settle"], true);
    // One came in since they looked.
    let mut late = working(65);
    late["order_id"] = json!("8");
    live.upstox
        .will(ORDERS_PATH, 200, &data(&json!([working(65), late])));
    let changed = settle(id, &["7"], None).await;
    assert_eq!(changed.code(), "settle_orders_changed");
    // Nor on a book that cannot be read.
    live.upstox.will(ORDERS_PATH, 500, "{}");
    assert_eq!(settle(id, &[], None).await.code(), "orders_unavailable");
    let held = live.place(order.clone()).await;
    assert_eq!(held.code(), "lifecycle_faulted", "{:?}", held.body);

    live.upstox
        .will(ORDERS_PATH, 200, &data(&json!([working(65)])));
    let log = live.dir.path().join("audit");
    let audited = AuditedOrders::new(
        Arc::clone(&live.writer),
        {
            let log = log.clone();
            move || Ok(AuditChain::at(&log))
        },
        &live.dir.path().join("live_attempts.sqlite"),
    );
    let said = Settle {
        id: id.as_str().expect("id").to_owned(),
        seen: vec!["7".to_owned()],
        found: Some("7".to_owned()),
    };
    let settled = live
        .write(person(), true, move |_, write| {
            // Refused, so not in the log.
            let other = Settle {
                found: Some("9".to_owned()),
                ..said.clone()
            };
            assert_eq!(audited.settle(write, &other).status, 400);
            audited.settle(write, &said)
        })
        .await;
    assert_eq!(settled.status, 200, "{:?}", settled.body);
    let report = AuditChain::at(&log).verify().expect("verify");
    assert_eq!((report.checked, report.broken), (1, None));
    assert_eq!(settled.body["still_unclear"], 0);
    assert_eq!(look().await.body["unclear"], json!([]));
    let again = settle(id, &["7"], Some("7")).await;
    assert_eq!(again.status, 404);
    // For good, and new orders go.
    live.writer = writer(live.dir.path(), &live.upstox, &live.reads);
    let placed = live.place(order).await;
    assert_eq!(placed.status, 200, "{:?}", placed.body);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_account_is_read_again_after_a_write_and_forgotten_when_it_ended() {
    let live = writing().await;
    let open = ask(&live.reads, |r| r.open_orders("upstox:main")).await;
    assert_eq!(open.map(|orders| orders.len()), Some(1));
    live.upstox.will(ORDERS_PATH, 200, &data(&json!([])));
    live.place(call(Side::Buy, 65)).await;
    // Well within the second the books are kept for.
    let open = ask(&live.reads, |r| r.open_orders("upstox:main")).await;
    assert_eq!(open.map(|orders| orders.len()), Some(0));

    let ended = json!({"status": "error", "errors": [{"errorCode": "UDAPI100050"}]});
    live.upstox.will(PLACE_PATH, 401, &ended.to_string());
    let answer = live.place(call(Side::Buy, 65)).await;
    assert_eq!(answer.code(), "session_expired");
    let sent = live.sent(PLACE_PATH).len();
    let answer = live.place(call(Side::Buy, 65)).await;
    assert_eq!(answer.status, 503);
    assert_eq!(answer.code(), "broker_not_connected");
    assert_eq!(live.sent(PLACE_PATH).len(), sent);
    live.desk.stop().await;
}

// ------------------------------------------------ a Live order to Zerodha

const KITE_CALL: &str = "NFO:NIFTY26DEC24500CE";

fn kite_working() -> Value {
    json!({
        "order_id": "7", "variety": "regular", "exchange": "NFO",
        "tradingsymbol": "NIFTY26DEC24500CE", "transaction_type": "BUY", "product": "MIS",
        "order_type": "LIMIT", "validity": "DAY", "quantity": 65, "filled_quantity": 0,
        "pending_quantity": 65, "price": 80, "trigger_price": 0, "average_price": 0,
        "status": "OPEN", "tag": null
    })
}

/// The account of [`trading`], at Zerodha: short one lot of the call, sold
/// today, with ten shares.
fn kite_trading(kite: &Upstox) {
    let funds = json!({"equity": {"net": 90000,
        "available": {"live_balance": 90000, "opening_balance": 120000, "collateral": 0},
        "utilised": {"debits": 30000}}});
    kite.will("/user/margins", 200, &data(&funds));
    let positions = json!({"day": [], "net": [{
        "exchange": "NFO", "tradingsymbol": "NIFTY26DEC24500CE", "product": "MIS",
        "quantity": -65, "overnight_quantity": 0, "average_price": 100, "last_price": 90,
        "multiplier": 1}]});
    kite.will("/portfolio/positions", 200, &data(&positions));
    let shares = json!([{"exchange": "NSE", "tradingsymbol": "RELIANCE", "quantity": 10,
        "t1_quantity": 0, "average_price": 2400, "last_price": 2510}]);
    kite.will("/portfolio/holdings", 200, &data(&shares));
    kite.will("/orders", 200, &data(&json!([kite_working()])));
    let fill = json!([{"trade_id": "9", "order_id": "1", "exchange": "NFO",
        "tradingsymbol": "NIFTY26DEC24500CE", "transaction_type": "SELL", "product": "MIS",
        "quantity": 65, "average_price": 100, "fill_timestamp": "2026-12-29 09:31:03"}]);
    kite.will("/trades", 200, &data(&fill));
    let prices = json!({
        KITE_CALL: {"last_price": 90, "ohlc": {"close": 95}},
        "NSE:RELIANCE": {"last_price": 2510, "ohlc": {"close": 2500}},
        "NSE:NIFTY 50": {"last_price": 24500, "ohlc": {"close": 24450}},
    });
    kite.will("/quote/ohlc", 200, &data(&prices));
    kite.will("/margins/orders", 200, &data(&json!([{"total": 150_000}])));
    kite.will(
        "/session/token",
        200,
        &data(&json!({"user_id": "ZR1234", "access_token": "kite-day"})),
    );
    for path in ["/orders/regular", "/orders/regular/7"] {
        kite.will(path, 200, &data(&json!({"order_id": "51"})));
    }
}

async fn kite_writing() -> Writing {
    let (dir, kite, clock) = (workspace(), Upstox::new().await, hands());
    kite_trading(&kite);
    let desk = owned(dir.path(), &kite, &clock).await;
    let mut asked = app("main");
    asked["adapter_id"] = json!("zerodha");
    let state = desk.start(&asked).await;
    let back = format!("action=login&status=success&request_token=one-use&state={state}");
    assert_eq!(desk.land(&back).await.0, 200);
    let reads = reads(&desk, &clock);
    written_to("zerodha:main", dir, kite, desk, reads)
}

#[tokio::test(flavor = "multi_thread")]
async fn zerodhas_names_are_read_only_where_there_is_an_account_there() {
    let live = kite_writing().await;
    let file = "\
exchange,segment,tradingsymbol,name,expiry,strike,lot_size,instrument_type
NFO,NFO-FUT,NIFTY26DECFUT,NIFTY,2026-12-29,0,65,FUT
BFO,BFO-FUT,SENSEX26DECFUT,SENSEX,2026-12-31,0,20,FUT
";
    live.upstox.will("/instruments", 200, file);
    let files = ContractFiles::new("http://127.0.0.1:1").expect("client");
    let load = |names: &Arc<LoadedListings>, broker: Broker| {
        let accounts = Arc::clone(&live.desk.accounts);
        tokio::spawn(keep_whole_loaded(
            files.clone(),
            WholeFile::zerodha(&format!("{}/instruments", live.upstox.base)),
            Arc::clone(names),
            Arc::new(hands()),
            move || {
                let accounts = Arc::clone(&accounts);
                async move { accounts.any_at(broker).await }
            },
        ))
    };
    let at = Clock::now(&hands());
    let none = Arc::new(LoadedListings::new());
    let idle = load(&none, Broker::Groww);
    let names = Arc::new(LoadedListings::new());
    let loading = load(&names, Broker::Zerodha);
    for _ in 0..200 {
        if names.key("BFO", "SENSEX31DEC26FUT", at).is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let key = names.key("BFO", "SENSEX31DEC26FUT", at);
    assert_eq!(key.as_deref(), Some("BFO:SENSEX26DECFUT"));
    let key = names.key("NFO", "NIFTY29DEC26FUT", at);
    assert_eq!(key.as_deref(), Some("NFO:NIFTY26DECFUT"));
    assert_eq!(none.key("NFO", "NIFTY29DEC26FUT", at), None);
    assert_eq!(live.upstox.sent("/instruments").len(), 1);
    idle.abort();
    loading.abort();
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zerodha_orders_checks_read_the_account_in_flinttrades_names() {
    let live = kite_writing().await;
    let entry = call(Side::Sell, 65);
    let asked = entry.clone();
    let inputs = ask(&live.reads, move |r| {
        r.safety_inputs("zerodha:main", &asked)
    })
    .await;
    let inputs = inputs.expect("inputs");
    let mut held: Vec<_> = inputs
        .positions
        .iter()
        .map(|p| (p.symbol.as_str(), p.product.as_str(), p.quantity.as_str()))
        .collect();
    held.sort_unstable();
    assert_eq!(held, [(CALL, "MIS", "-65"), ("RELIANCE", "CNC", "10")]);
    assert_eq!(inputs.ltp, Some(number("90")));
    assert_eq!(inputs.starting_capital, Some(number("120000")));
    assert_eq!(inputs.daily_pnl, Some(number("750")));
    // Kite gives no Greeks. At the money, so half a rupee a unit for 130.
    assert!(
        (inputs.net_delta + 65.0).abs() < 1.0,
        "{}",
        inputs.net_delta
    );
    assert!(inputs.net_vega < 0.0, "{}", inputs.net_vega);
    let resting = ask(&live.reads, |r| r.open_order("zerodha:main", "7")).await;
    assert_eq!(resting.map(|order| order.symbol), Some(CALL.to_owned()));
    let margin = ask(&live.reads, move |r| {
        r.required_margin("zerodha:main", &entry)
    })
    .await;
    assert_eq!(margin, Some(number("150000")));

    // Practice asks the same calculator when no Upstox account is there.
    let sold = |units| Opening {
        instrument: "NFO:35000".to_owned(),
        side: Side::Sell,
        units,
        product: Product::Mis,
        price: None,
    };
    let opening = sold(65);
    let margin = ask(&live.reads, move |r| r.margin_anywhere(&opening)).await;
    assert_eq!(margin, Some(number("150000")));
    let (_, sent) = live.upstox.sent("/margins/orders").pop().expect("asked");
    assert!(
        sent.contains("\"tradingsymbol\":\"NIFTY26DEC24500CE\""),
        "{sent}"
    );
    let unknown = Opening {
        instrument: "NFO:1".to_owned(),
        ..sold(65)
    };
    let margin = ask(&live.reads, move |r| r.margin_anywhere(&unknown)).await;
    assert_eq!(margin, None);

    // Without the index's price nothing says what the options risk.
    let prices = json!({KITE_CALL: {"last_price": 90, "ohlc": {"close": 95}}});
    live.upstox.will("/quote/ohlc", 200, &data(&prices));
    let entry = call(Side::Sell, 65);
    let inputs = ask(&live.reads, move |r| {
        r.safety_inputs("zerodha:main", &entry)
    })
    .await;
    assert_eq!(inputs, Err(Unread::Greeks));
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_order_goes_to_zerodha_in_its_own_words() {
    let live = kite_writing().await;
    let mut order = call(Side::Buy, 65);
    order.price = number("90.05");
    let answer = live.place(order).await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(answer.body["order_id"], "51");
    assert_eq!(answer.body["message"], "Order sent to Zerodha.");
    let sent = live.upstox.sent("/orders/regular");
    assert_eq!(sent.len(), 1);
    let (key, form) = &sent[0];
    assert_eq!(key, "token app-key:kite-day");
    for field in [
        "tradingsymbol=NIFTY26DEC24500CE",
        "price=90.05",
        "quantity=65",
    ] {
        assert!(form.split('&').any(|sent| sent == field), "{form}");
    }

    let mut to = call(Side::Buy, 65);
    to.price = number("88");
    let answer = live
        .write(person(), false, move |writer, write| {
            writer.modify(write, &resting(), &to, Some(number("90")))
        })
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    let answer = live
        .write(person(), false, |writer, write| writer.cancel(write, "7"))
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    let sent = live.upstox.sent("/orders/regular/7");
    assert_eq!(sent.len(), 2);
    assert!(sent[0].1.contains("price=88"), "{sent:?}");
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn zerodhas_refusal_is_said_in_its_name() {
    let live = kite_writing().await;
    let short = json!({"status": "error", "error_type": "MarginException",
        "message": "Insufficient funds in ZR1234", "data": null});
    live.upstox.will("/orders/regular", 400, &short.to_string());
    let refused = live.place(call(Side::Buy, 65)).await;
    assert_eq!(refused.code(), "insufficient_funds");
    assert!(refused.body.to_string().contains("Zerodha refused it"));
    assert!(!refused.body.to_string().contains("ZR1234"));

    // Its documents name the status only, not the kind that comes with it.
    let unapproved = json!({"status": "error", "error_type": "PermissionException",
        "message": "10 quantity needs authorisation at the demat depository", "data": null});
    live.upstox
        .will("/orders/regular", 428, &unapproved.to_string());
    let refused = live.place(call(Side::Buy, 65)).await;
    assert_eq!(refused.code(), "sell_approval_needed");
    let words = refused.body.to_string();
    assert!(words.contains("needs your approval"), "{words}");
    assert_eq!(refused.body["order_outcome"], "rejected");

    let ended = json!({"status": "error", "error_type": "TokenException", "message": "x"});
    live.upstox.will("/orders/regular", 403, &ended.to_string());
    assert_eq!(
        live.place(call(Side::Buy, 65)).await.code(),
        "session_expired"
    );
    let answer = live.place(call(Side::Buy, 65)).await;
    assert_eq!(answer.code(), "broker_not_connected");
    live.desk.stop().await;
}

// --------------------------------------------- a Live order to TradeSmart

/// The account of [`trading`], at TradeSmart.
fn smart_trading(smart: &Upstox) {
    let will = |path, answer: Value| smart.will(path, 200, &answer.to_string());
    let nothing = json!({"stat": "Not_Ok", "emsg": "Error Occurred : 5 \"no data\""});
    will(
        "/GenAcsTok",
        json!({"stat": "Ok", "uid": "TS1234", "access_token": "smart-day"}),
    );
    will(
        "/Limits",
        json!({"stat": "Ok", "cash": "120000", "marginused": "30000"}),
    );
    let call = json!({"stat": "Ok", "exch": "NFO", "token": "43210",
        "tsym": "NIFTY29DEC26C24500", "prd": "I"});
    let with = |more: Value| {
        let mut row = call.clone();
        let more = more.as_object().expect("fields").clone();
        row.as_object_mut().expect("row").extend(more);
        json!([row])
    };
    will(
        "/PositionBook",
        with(
            json!({"netqty": "-65", "daysellqty": "65", "cfbuyqty": "0", "cfsellqty": "0",
            "netavgprc": "100", "lp": "90", "mult": "1", "prcftr": "1"}),
        ),
    );
    will(
        "/Holdings \"C\"",
        json!([{"stat": "Ok", "holdqty": "10", "upldprc": "2400",
            "exch_tsym": [{"exch": "NSE", "token": "2885", "tsym": "RELIANCE-EQ"}]}]),
    );
    will("/Holdings \"F\"", nothing.clone());
    will("/GetPendingGTTOrder", nothing);
    will(
        "/OrderBook",
        with(
            json!({"norenordno": "7", "trantype": "B", "prctyp": "LMT", "ret": "DAY",
            "qty": "65", "prc": "80", "status": "OPEN"}),
        ),
    );
    will(
        "/TradeBook",
        with(
            json!({"norenordno": "1", "flid": "9", "trantype": "S", "flqty": "65",
            "flprc": "100", "fltm": "29-12-2026 09:31:03"}),
        ),
    );
    for (path, last, close) in [
        ("/GetQuotes \"43210\"", "90", "95"),
        ("/GetQuotes \"2885\"", "2510", "2500"),
        ("/GetQuotes \"26000\"", "24500", "24450"),
    ] {
        let mut quote = json!({"stat": "Ok", "tsym": "NIFTY29DEC26C24500"});
        quote["lp"] = json!(last);
        quote["c"] = json!(close);
        will(path, quote);
    }
    will(
        "/GetOrderMargin",
        json!({"stat": "Ok", "ordermargin": "150000"}),
    );
    will("/PlaceOrder", json!({"stat": "Ok", "norenordno": "51"}));
    will("/ModifyOrder", json!({"stat": "Ok", "result": "7"}));
    will("/CancelOrder", json!({"stat": "Ok", "result": "7"}));
}

async fn smart_writing() -> Writing {
    let (dir, smart, clock) = (workspace(), Upstox::new().await, hands());
    smart_trading(&smart);
    let desk = owned(dir.path(), &smart, &clock).await;
    let mut asked = app("main");
    asked["adapter_id"] = json!("tradesmart");
    desk.start(&asked).await;
    assert_eq!(desk.land("code=one-use").await.0, 200);
    let reads = reads(&desk, &clock);
    written_to("tradesmart:main", dir, smart, desk, reads)
}

/// The exchange's files of Monday 28 December: RELIANCE closed at 1,250 and
/// the call settled at 100, and what NSE told companies do on the 29th.
fn yesterday(nse: &Upstox, actions: &str) {
    const SHARES: &str = "/products/content/sec_bhavdata_full_28122026.csv";
    const CONTRACTS: &str = "/content/fo/BhavCopy_NSE_FO_0_0_0_20261228_F_0000.csv.zip";
    const EVENTS: &str = "/archives/equities/bhavcopy/pr/PR281226.zip";
    let shares = "SYMBOL, SERIES, DATE1, PREV_CLOSE, OPEN_PRICE, HIGH_PRICE, LOW_PRICE, \
        LAST_PRICE, CLOSE_PRICE, AVG_PRICE, TTL_TRD_QNTY, TURNOVER_LACS, NO_OF_TRADES, \
        DELIV_QTY, DELIV_PER\n\
        RELIANCE, EQ, 28-Dec-2026, 1, 1, 1, 1, 1249, 1250, 1, 100, 1, 1, 1, 1\n";
    nse.will(SHARES, 200, shares);
    let contracts = "Src,TradDt,FinInstrmTp,TckrSymb,FininstrmActlXpryDt,StrkPric,OptnTp,\
        UndrlygPric,SttlmPric,NewBrdLotQty\n\
        NSE,2026-12-28,IDO,NIFTY,2026-12-29,24500.00,CE,24500,100,65\n";
    nse.will_send(CONTRACTS, 200, packed(&[("fo.csv", contracts)]));
    let actions = format!(
        "SERIES,SYMBOL,SECURITY,RECORD_DT,BC_STRT_DT,BC_END_DT,EX_DT,ND_STRT_DT,ND_END_DT,PURPOSE\n\
         EQ,ITC,Share,2026-12-29,,,2026-12-29,,,FVSPLT FRM RS 10 TO RS 2\n{actions}"
    );
    let events = packed(&[
        ("bc28122026.csv", &actions),
        (
            "bm28122026.txt",
            "COMPANY NAME    SYMBOL     : BM DATE    : BM PURPOSE\n",
        ),
        ("an28122026.txt", ""),
    ]);
    nse.will_send(EVENTS, 200, events);
}

/// The reads of [`reads`], with the closes of the files `nse` serves.
fn reads_with_closes(live: &Writing, clock: &Hands) -> Arc<LiveReads> {
    let clock: Arc<dyn Clock> = Arc::new(clock.clone());
    let base = &live.upstox.base;
    let daily = DailyRoutes::new(base, base, Arc::clone(&clock), live.dir.path()).expect("daily");
    let reads = LiveReads::new(
        Arc::clone(&live.desk.accounts),
        names(),
        market(),
        Arc::clone(&clock),
        tokio::runtime::Handle::current(),
    );
    Arc::new(reads.with_closes(Arc::new(PreviousCloses::new(daily, market(), clock))))
}

/// The day's result at `selector`, asked until the files have come in.
async fn result(reads: &Arc<LiveReads>, selector: &'static str) -> Option<Decimal> {
    for _ in 0..5 {
        let entry = call(Side::Sell, 65);
        let inputs = ask(reads, move |r| r.safety_inputs(selector, &entry)).await;
        if let Some(made) = inputs.expect("inputs").daily_pnl {
            return Some(made);
        }
    }
    None
}

/// Ten shares and a short call, both of an earlier day, at Dhan.
fn dhan_carries(dhan: &Upstox) {
    let will = |path, answer: Value| dhan.will(path, 200, &answer.to_string());
    will("/v2/trades", json!([]));
    will(
        "/v2/holdings",
        json!([{"exchange": "ALL", "tradingSymbol": "RELIANCE", "securityId": "2885",
            "isin": "INE002A01018", "totalQty": 10, "dpQty": 10, "t1Qty": 0,
            "availableQty": 10, "collateralQty": 0, "avgCostPrice": 1200}]),
    );
    will(
        "/v2/positions",
        json!([{"dhanClientId": "1000000001", "tradingSymbol": "NIFTY-Dec2026-24500-CE",
            "securityId": "43210", "exchangeSegment": "NSE_FNO", "productType": "MARGIN",
            "positionType": "SHORT", "costPrice": 120, "netQty": -65, "multiplier": 1,
            "carryForwardBuyQty": 0, "carryForwardSellQty": 65, "crossCurrency": false}]),
    );
    will(
        "/v2/marketfeed/ltp",
        json!({"status": "success", "data": {"NSE_FNO": {"43210": {"last_price": 90}},
            "NSE_EQ": {"2885": {"last_price": 1260}},
            "IDX_I": {"13": {"last_price": 24500}}}}),
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn what_dhan_carried_in_counts_from_the_exchanges_own_close() {
    let live = dhan_writing().await;
    dhan_carries(&live.upstox);
    let without = result(&live.reads, "dhan:main").await;
    assert_eq!(without, None, "Dhan does not say of which day its close is");

    // 65 calls from 100 to 90, and 10 shares from 1,250 to 1,260.
    yesterday(&live.upstox, "");
    let reads = reads_with_closes(&live, &hands());
    assert_eq!(result(&reads, "dhan:main").await, Some(number("750")));
    let files = "/content/fo/BhavCopy_NSE_FO_0_0_0_20261228_F_0000.csv.zip";
    assert_eq!(live.upstox.sent(files).len(), 1, "downloaded once");
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_that_splits_today_has_no_close_from_before_it() {
    let live = dhan_writing().await;
    dhan_carries(&live.upstox);
    yesterday(
        &live.upstox,
        "EQ,RELIANCE,Share,2026-12-29,,,2026-12-29,,,BONUS 1:1\n",
    );
    let reads = reads_with_closes(&live, &hands());
    assert_eq!(result(&reads, "dhan:main").await, None);
    // The contract alone is known.
    live.upstox.will("/v2/holdings", 200, "[]");
    let reads = reads_with_closes(&live, &hands());
    assert_eq!(result(&reads, "dhan:main").await, Some(number("650")));
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_groww_carried_in_counts_from_the_exchanges_own_close() {
    let live = groww_writing().await;
    let will = |path, answer: Value| live.upstox.will(path, 200, &groww_says(&answer));
    will(
        "/v1/holdings/user",
        json!({"holdings": [{"isin": "INE002A01018", "trading_symbol": "RELIANCE",
            "quantity": 10, "average_price": 1200}]}),
    );
    will(
        "/v1/live-data/ltp segment=CASH",
        json!({"NSE_NIFTY": 24500, "NSE_RELIANCE": 1260}),
    );
    assert_eq!(result(&live.reads, "groww:main").await, None);
    yesterday(&live.upstox, "");
    let reads = reads_with_closes(&live, &hands());
    // The call was sold today, 650 up, and the shares are 100 up.
    assert_eq!(result(&reads, "groww:main").await, Some(number("750")));
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn kotaks_shares_of_an_earlier_day_count_from_its_own_previous_close() {
    let live = kotak_writing().await;
    let will = |path, answer: Value| live.upstox.will(path, 200, &answer.to_string());
    will(
        "/portfolio/v1/holdings",
        json!({"data": [{"displaySymbol": "RELIANCE", "exchangeSegment": "nse_cm",
            "exchangeIdentifier": "2885", "quantity": 10, "sellableQuantity": 10,
            "averagePrice": 1200, "closingPrice": 1250}]}),
    );
    will(
        "/script-details/1.0/quotes/neosymbol/nse_cm%7C2885,nse_fo%7C43210/all",
        json!([
            {"exchange_token": "2885", "exchange": "nse_cm", "ltp": "1260", "change": "10"},
            {"exchange_token": "43210", "exchange": "nse_fo", "ltp": "90", "change": "0"},
        ]),
    );
    let made = result(&live.reads, "kotakneo:main").await;
    assert_eq!(made, Some(number("750")));
    live.desk.stop().await;
}

/// `files` in a zip.
fn packed(files: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write as _;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in files {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(*name, options).expect("start");
        zip.write_all(text.as_bytes()).expect("write");
    }
    zip.finish().expect("finish").into_inner()
}

/// `text` as the only file of a zip.
fn zipped(text: &str) -> Vec<u8> {
    let mut sum = flate2::Crc::new();
    sum.update(text.as_bytes());
    let size = u32::try_from(text.len()).expect("size");
    let name = b"symbols.txt";
    let mut about = vec![20, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    about.extend(sum.sum().to_le_bytes());
    about.extend(size.to_le_bytes());
    about.extend(size.to_le_bytes());
    about.extend([11, 0, 0, 0]);
    let mut zip = [&b"PK\x03\x04"[..], &about, name, text.as_bytes()].concat();
    let list = u32::try_from(zip.len()).expect("size");
    zip.extend([&b"PK\x01\x02\x14\x00"[..], &about, &[0; 14], name].concat());
    zip.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0\x39\0\0\0");
    zip.extend(list.to_le_bytes());
    zip.extend([0, 0]);
    zip
}

#[tokio::test(flavor = "multi_thread")]
async fn tradesmarts_names_are_read_only_where_there_is_an_account_there() {
    let live = smart_writing().await;
    let stand_in = &live.upstox;
    stand_in.will_send("/files/NSE_symbols.txt.zip", 200, zipped(SMART_NSE));
    stand_in.will_send("/files/NFO_symbols.txt.zip", 200, zipped(SMART_NFO));
    let files = ContractFiles::new("http://127.0.0.1:1").expect("client");
    let load = |names: &Arc<LoadedListings>, broker: Broker| {
        let accounts = Arc::clone(&live.desk.accounts);
        tokio::spawn(keep_tradesmart_loaded(
            files.clone(),
            format!("{}/files", live.upstox.base),
            Exchange::Nse,
            Arc::clone(names),
            Arc::new(hands()),
            move || {
                let accounts = Arc::clone(&accounts);
                async move { accounts.any_at(broker).await }
            },
        ))
    };
    let at = Clock::now(&hands());
    let none = Arc::new(LoadedListings::new());
    let idle = load(&none, Broker::Groww);
    let names = Arc::new(LoadedListings::new());
    let loading = load(&names, Broker::TradeSmart);
    for _ in 0..200 {
        if names.key("NFO", CALL, at).is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(names.key("NFO", CALL, at).as_deref(), Some("NFO|43210"));
    let traded = names.trading_symbol("NFO", "NFO|43210", at);
    assert_eq!(traded.as_deref(), Some("NIFTY29DEC26C24500"));
    assert_eq!(none.key("NFO", CALL, at), None);
    assert_eq!(live.upstox.sent("/files/NFO_symbols.txt.zip").len(), 1);
    idle.abort();
    loading.abort();
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tradesmart_orders_checks_read_the_account_in_flinttrades_names() {
    let live = smart_writing().await;
    let entry = call(Side::Sell, 65);
    let asked = entry.clone();
    let inputs = ask(&live.reads, move |r| {
        r.safety_inputs("tradesmart:main", &asked)
    })
    .await;
    let inputs = inputs.expect("inputs");
    let mut held: Vec<_> = inputs
        .positions
        .iter()
        .map(|p| (p.symbol.as_str(), p.product.as_str(), p.quantity.as_str()))
        .collect();
    held.sort_unstable();
    assert_eq!(held, [(CALL, "MIS", "-65"), ("RELIANCE", "CNC", "10")]);
    assert_eq!(inputs.ltp, Some(number("90")));
    assert_eq!(inputs.starting_capital, Some(number("120000")));
    assert_eq!(inputs.daily_pnl, Some(number("750")));
    // TradeSmart gives no Greeks either.
    assert!(
        (inputs.net_delta + 65.0).abs() < 1.0,
        "{}",
        inputs.net_delta
    );
    let resting = ask(&live.reads, |r| r.open_order("tradesmart:main", "7")).await;
    assert_eq!(resting.map(|order| order.symbol), Some(CALL.to_owned()));
    let margin = ask(&live.reads, move |r| {
        r.required_margin("tradesmart:main", &entry)
    })
    .await;
    assert_eq!(margin, Some(number("150000")));
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_order_goes_to_tradesmart_in_its_own_words() {
    let live = smart_writing().await;
    let mut order = call(Side::Buy, 65);
    order.price = number("90.05");
    let answer = live.place(order).await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(answer.body["order_id"], "51");
    assert_eq!(answer.body["message"], "Order sent to TradeSmart.");
    let sent = live.upstox.sent("/PlaceOrder");
    assert_eq!(sent.len(), 1);
    let (key, asked) = &sent[0];
    assert_eq!(key, "Bearer smart-day");
    for field in [
        r#""tsym":"NIFTY29DEC26C24500""#,
        r#""prc":"90.05""#,
        r#""qty":"65""#,
    ] {
        assert!(asked.contains(field), "{asked}");
    }

    let mut to = call(Side::Buy, 65);
    to.price = number("88");
    let answer = live
        .write(person(), false, move |writer, write| {
            writer.modify(write, &resting(), &to, Some(number("90")))
        })
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    let changed = live.upstox.sent("/ModifyOrder");
    assert_eq!(changed.len(), 1);
    assert!(changed[0].1.contains(r#""prc":"88""#), "{changed:?}");
    let answer = live
        .write(person(), false, |writer, write| writer.cancel(write, "7"))
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(live.upstox.sent("/CancelOrder").len(), 1);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tradesmarts_refusal_is_said_in_its_name() {
    let live = smart_writing().await;
    let short = json!({"stat": "Not_Ok", "emsg": "RED:Margin Shortfall for TS1234"});
    live.upstox.will("/PlaceOrder", 200, &short.to_string());
    let refused = live.place(call(Side::Buy, 65)).await;
    assert!(refused.body.to_string().contains("TradeSmart refused it"));
    assert!(!refused.body.to_string().contains("TS1234"));
    assert_eq!(refused.body["order_outcome"], "rejected");

    let ended = json!({"stat": "Not_Ok", "emsg": "Session Expired : Invalid Session Key"});
    live.upstox.will("/PlaceOrder", 200, &ended.to_string());
    assert_eq!(
        live.place(call(Side::Buy, 65)).await.code(),
        "session_expired"
    );
    let answer = live.place(call(Side::Buy, 65)).await;
    assert_eq!(answer.code(), "broker_not_connected");
    live.desk.stop().await;
}

// --------------------------------------------------- a Live order to Dhan

const DHAN_ORDERS: &str = "/v2/orders";
const DHAN_ORDER: &str = "/v2/orders/7";

/// The account of [`trading`], at Dhan, with no shares.
fn dhan_trading(dhan: &Upstox) {
    let will = |path, answer: Value| dhan.will(path, 200, &answer.to_string());
    will(
        "/app/generate-consent",
        json!({"status": "success", "consentAppId": "c-1"}),
    );
    will(
        "/app/consumeApp-consent",
        json!({"dhanClientId": "1000000001", "accessToken": "dhan-day"}),
    );
    will(
        "/v2/fundlimit",
        json!({"availabelBalance": 90000, "sodLimit": 120_000, "utilizedAmount": 30000}),
    );
    let call = json!({"dhanClientId": "1000000001", "tradingSymbol": "NIFTY-Dec2026-24500-CE",
        "securityId": "43210", "exchangeSegment": "NSE_FNO", "productType": "INTRADAY"});
    let with = |more: Value| {
        let mut row = call.clone();
        let more = more.as_object().expect("fields").clone();
        row.as_object_mut().expect("row").extend(more);
        row
    };
    will(
        "/v2/positions",
        json!([with(
            json!({"positionType": "SHORT", "buyAvg": 0, "buyQty": 0,
            "costPrice": 100, "sellAvg": 100, "sellQty": 65, "netQty": -65,
            "realizedProfit": 0, "unrealizedProfit": 650, "rbiReferenceRate": 1,
            "multiplier": 1, "carryForwardBuyQty": 0, "carryForwardSellQty": 0,
            "dayBuyQty": 0, "daySellQty": 65, "crossCurrency": false})
        )]),
    );
    will("/v2/holdings", json!([]));
    let order = with(json!({"orderId": "7", "orderStatus": "PENDING",
        "transactionType": "BUY", "orderType": "LIMIT", "validity": "DAY", "quantity": 65,
        "disclosedQuantity": 0, "price": 80, "triggerPrice": 0, "remainingQuantity": 65,
        "averageTradedPrice": 0, "filledQty": 0, "legName": null}));
    will(DHAN_ORDER, order.clone());
    // Placing asks the same address as the list, with a side.
    will(DHAN_ORDERS, json!([order]));
    will(
        "/v2/orders transactionType",
        json!({"orderId": "51", "orderStatus": "PENDING"}),
    );
    for path in [
        "/v2/super/orders",
        "/v2/forever/orders",
        "/v2/alerts/orders",
    ] {
        will(path, json!([]));
    }
    will(
        "/v2/trades",
        json!([with(json!({"orderId": "1", "exchangeTradeId": "9",
            "transactionType": "SELL", "tradedQuantity": 65, "tradedPrice": 100,
            "exchangeTime": "2026-12-29 09:31:03"}))]),
    );
    will(
        "/v2/marketfeed/ltp",
        json!({"status": "success", "data": {"NSE_FNO": {"43210": {"last_price": 90}},
            "IDX_I": {"13": {"last_price": 24500}}}}),
    );
    will("/v2/margincalculator", json!({"totalMargin": 150_000}));
}

async fn dhan_writing() -> Writing {
    let (dir, dhan, clock) = (workspace(), Upstox::new().await, hands());
    dhan_trading(&dhan);
    let desk = owned(dir.path(), &dhan, &clock).await;
    let mut asked = app("main");
    asked["adapter_id"] = json!("dhan");
    asked["client_id"] = json!("1000000001");
    desk.start(&asked).await;
    assert_eq!(desk.land("tokenId=one-use").await.0, 200);
    let reads = reads(&desk, &clock);
    written_to("dhan:main", dir, dhan, desk, reads)
}

#[tokio::test(flavor = "multi_thread")]
async fn dhans_names_are_read_only_where_there_is_an_account_there() {
    let live = dhan_writing().await;
    live.upstox.will("/dhan.csv", 200, DHAN_FILE);
    let files = ContractFiles::new("http://127.0.0.1:1").expect("client");
    // The file must hold both exchanges, or it is not Dhan's whole one.
    let read = files
        .whole(&WholeFile::dhan(&format!("{}/dhan.csv", live.upstox.base)))
        .await;
    assert_eq!(read.expect("file").map(|(_, part)| part.len()), [2, 1]);
    let load = |names: &Arc<LoadedListings>, broker: Broker| {
        let accounts = Arc::clone(&live.desk.accounts);
        tokio::spawn(keep_whole_loaded(
            files.clone(),
            WholeFile::dhan(&format!("{}/dhan.csv", live.upstox.base)),
            Arc::clone(names),
            Arc::new(hands()),
            move || {
                let accounts = Arc::clone(&accounts);
                async move { accounts.any_at(broker).await }
            },
        ))
    };
    let at = Clock::now(&hands());
    let none = Arc::new(LoadedListings::new());
    let idle = load(&none, Broker::Groww);
    let names = Arc::new(LoadedListings::new());
    let loading = load(&names, Broker::Dhan);
    for _ in 0..200 {
        if names.key("BFO", "SENSEX31DEC26FUT", at).is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let key = names.key("BFO", "SENSEX31DEC26FUT", at);
    assert_eq!(key.as_deref(), Some("BSE_FNO|861"));
    let key = names.key("NFO", CALL, at);
    assert_eq!(key.as_deref(), Some("NSE_FNO|43210"));
    assert_eq!(none.key("NFO", CALL, at), None);
    assert_eq!(live.upstox.sent("/dhan.csv").len(), 2);
    idle.abort();
    loading.abort();
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dhan_orders_checks_read_the_account_in_flinttrades_names() {
    let live = dhan_writing().await;
    let entry = call(Side::Sell, 65);
    let asked = entry.clone();
    let inputs = ask(&live.reads, move |r| r.safety_inputs("dhan:main", &asked)).await;
    let inputs = inputs.expect("inputs");
    let held: Vec<_> = inputs
        .positions
        .iter()
        .map(|p| (p.symbol.as_str(), p.product.as_str(), p.quantity.as_str()))
        .collect();
    assert_eq!(held, [(CALL, "MIS", "-65")]);
    assert_eq!(inputs.ltp, Some(number("90")));
    assert_eq!(inputs.starting_capital, Some(number("120000")));
    assert_eq!(inputs.daily_pnl, Some(number("650")));
    // Dhan's Greeks are not used, so they are worked out from its prices.
    assert!(
        (inputs.net_delta + 65.0).abs() < 1.0,
        "{}",
        inputs.net_delta
    );
    let resting = ask(&live.reads, |r| r.open_order("dhan:main", "7")).await;
    assert_eq!(resting.map(|order| order.symbol), Some(CALL.to_owned()));
    let margin = ask(&live.reads, move |r| r.required_margin("dhan:main", &entry)).await;
    assert_eq!(margin, Some(number("150000")));
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_order_goes_to_dhan_in_its_own_words() {
    let live = dhan_writing().await;
    let written = |path: &str| -> Vec<Value> {
        live.upstox
            .sent(path)
            .into_iter()
            .filter_map(|(_, body)| serde_json::from_str(&body).ok())
            .collect()
    };
    let mut order = call(Side::Buy, 65);
    order.price = number("90.05");
    let answer = live.place(order).await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(answer.body["order_id"], "51");
    assert_eq!(answer.body["message"], "Order sent to Dhan.");
    let placed = written(DHAN_ORDERS);
    assert_eq!(placed.len(), 1, "{placed:?}");
    for (field, value) in [
        ("dhanClientId", json!("1000000001")),
        ("transactionType", json!("BUY")),
        ("exchangeSegment", json!("NSE_FNO")),
        ("securityId", json!("43210")),
        ("quantity", json!(65)),
        ("price", json!(90.05)),
        ("productType", json!("INTRADAY")),
    ] {
        assert_eq!(placed[0][field], value, "{field}");
    }

    let mut to = call(Side::Buy, 65);
    to.price = number("88");
    let answer = live
        .write(person(), false, move |writer, write| {
            writer.modify(write, &resting(), &to, Some(number("90")))
        })
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    let changed = written(DHAN_ORDER);
    assert_eq!(changed.len(), 1, "{changed:?}");
    assert_eq!(changed[0]["price"], json!(88));
    let before = live.upstox.sent(DHAN_ORDER).len();
    let answer = live
        .write(person(), false, |writer, write| writer.cancel(write, "7"))
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert!(live.upstox.sent(DHAN_ORDER).len() > before);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dhans_refusal_is_said_in_its_name() {
    let live = dhan_writing().await;
    let placing = "/v2/orders transactionType";
    let short = json!({"errorType": "Order_Error", "errorCode": "DH-906",
        "errorMessage": "Funds short for 1000000001"});
    live.upstox.will(placing, 400, &short.to_string());
    let refused = live.place(call(Side::Buy, 65)).await;
    assert!(
        refused.body.to_string().contains("Dhan refused it"),
        "{:?}",
        refused.body
    );
    assert!(!refused.body.to_string().contains("1000000001"));
    assert_eq!(refused.body["order_outcome"], "rejected");

    let ended = json!({"errorType": "Invalid_Authentication", "errorCode": "DH-901",
        "errorMessage": "expired"});
    live.upstox.will(placing, 401, &ended.to_string());
    assert_eq!(
        live.place(call(Side::Buy, 65)).await.code(),
        "session_expired"
    );
    let answer = live.place(call(Side::Buy, 65)).await;
    assert_eq!(answer.code(), "broker_not_connected");
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_far_expiry_dhan_refused_is_explained() {
    let live = dhan_writing().await;
    let refusal = json!({"errorType": "Order_Error", "errorCode": "DH-906",
        "errorMessage": "RMS rejected"});
    for (symbol, far) in [("NIFTY25JUN3024500CE", true), (CALL, false)] {
        let mut order = call(Side::Buy, 65);
        order.symbol = symbol.to_owned();
        live.upstox
            .will("/v2/orders transactionType", 400, &refusal.to_string());
        let refused = live.place(order).await;
        let body = refused.body.to_string();
        assert_eq!(refused.body["order_outcome"], "rejected", "{body}");
        assert_eq!(body.contains("18 months"), far, "{symbol}: {body}");
    }
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dhans_own_limits_are_said_in_words() {
    let live = dhan_writing().await;
    let placing = "/v2/orders transactionType";
    let order = call(Side::Buy, 65);
    let cases = [
        ("DH-905", "Invalid IP 203.0.113.9", "registered"),
        ("DH-903", "", "or this market is not switched on"),
        (
            "DH-906",
            "Strike price is not within range or OI is below specified value",
            "10 lots",
        ),
    ];
    for (code, message, said) in cases {
        let refusal = json!({"errorType": "Order_Error", "errorCode": code,
            "errorMessage": message});
        live.upstox.will(placing, 400, &refusal.to_string());
        let refused = live.place(order.clone()).await;
        let body = refused.body.to_string();
        assert!(body.contains(said), "{code}: {body}");
        assert!(!body.contains("ended this account's sign-in"), "{body}");
        assert!(!body.contains("203.0.113.9"), "{body}");
        assert_eq!(refused.body["order_outcome"], "rejected");
        assert_eq!(refused.body["broker_code"], code);
    }
    live.desk.stop().await;
}

/// The engine's clock on the test's own.
const DELTA_ORDERS: &str = "/v2/orders";

fn coins_resting() -> Value {
    json!({"id": 7, "product_id": 27, "product_symbol": "BTCUSD", "size": 10, "side": "buy",
        "unfilled_size": 10, "order_type": "limit_order", "stop_order_type": null,
        "limit_price": "89000", "stop_price": null, "trail_amount": null,
        "time_in_force": "gtc", "state": "open", "created_at": "2026-12-28T04:00:00Z"})
}

fn coins(side: Side) -> OrderBody {
    let mut order = call(side, 10);
    order.symbol = "BTCUSD".to_owned();
    order.exchange = "CRYPTO".to_owned();
    order.product = Product::Nrml;
    order.price = number("89000.5");
    order
}

async fn delta_writing() -> Writing {
    let (dir, delta, clock) = (workspace(), Upstox::new().await, hands());
    let desk = owned(dir.path(), &delta, &clock).await;
    let wallet = json!({"asset_symbol": "USD", "user_id": 42, "balance": "1200",
        "available_balance": "1000", "blocked_margin": "200"});
    let said = |result: Value| {
        json!({"success": true, "result": result, "meta": {"after": null}}).to_string()
    };
    delta.will("/v2/wallet/balances", 200, &said(json!([wallet])));
    for empty in ["/v2/positions/margined", "/v2/fills", "/v2/orders/history"] {
        delta.will(empty, 200, &said(json!([])));
    }
    delta.will(DELTA_ORDERS, 200, &said(json!([coins_resting()])));
    delta.will("/v2/orders/7", 200, &said(coins_resting()));
    let asked = json!({
        "adapter_id": "deltaexchange", "account_id": "coins", "label": "Coins",
        "credentials": {"api_key": "key", "api_secret": "delta-secret",
            "environment": "india_prod"},
    });
    assert_eq!(desk.change("POST", ACCOUNTS, &asked).await.0, 200);
    let reads = reads(&desk, &clock);
    written_to("deltaexchange:coins", dir, delta, desk, reads)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_order_goes_to_delta_by_its_own_names() {
    let live = delta_writing().await;
    let resting = ask(&live.reads, |r| r.open_order("deltaexchange:coins", "7")).await;
    let resting = resting.expect("the resting order");
    assert_eq!(
        (resting.symbol.as_str(), resting.exchange.as_str()),
        ("BTCUSD", "CRYPTO")
    );

    let taken = json!({"success": true, "result": {"id": 51}}).to_string();
    live.upstox.will(DELTA_ORDERS, 200, &taken);
    let order = coins(Side::Buy);
    let answer = live
        .write(person(), false, move |writer, write| {
            writer.place(write, &order, Some(number("89500")))
        })
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(answer.body["order_id"], "51");
    assert_eq!(answer.body["message"], "Order sent to Delta Exchange.");

    let taken = json!({"success": true, "result": {"id": 7}}).to_string();
    live.upstox.will(DELTA_ORDERS, 200, &taken);
    let mut to = coins(Side::Buy);
    to.price = number("88000");
    let answer = live
        .write(person(), false, move |writer, write| {
            writer.modify(write, &resting, &to, Some(number("89500")))
        })
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    let answer = live
        .write(person(), false, |writer, write| writer.cancel(write, "7"))
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);

    let sent = live.upstox.sent(DELTA_ORDERS);
    let bodies: Vec<Value> = sent
        .iter()
        .filter_map(|(_, body)| serde_json::from_str(body).ok())
        .collect();
    assert_eq!(bodies.len(), 3, "{sent:?}");
    assert_eq!(bodies[0]["product_symbol"], "BTCUSD");
    assert_eq!(bodies[0]["limit_price"], "89000.5");
    assert_eq!(bodies[1]["limit_price"], "88000");
    assert_eq!(bodies[2], json!({"id": 7, "product_id": 27}));
    live.desk.stop().await;
}

impl flinttrade_engine::Clock for Hands {
    fn now(&self) -> IstDateTime {
        Clock::now(self)
    }

    fn monotonic(&self) -> Decimal {
        Decimal::from(self.0.lock().expect("clock").unix_timestamp())
    }
}

/// Everyone's session is the owner's, in Live and unlocked.
struct OwnerInLive;

impl TokenVerifier for OwnerInLive {
    fn verify(&self, _token: &str) -> Option<serde_json::Map<String, Value>> {
        json!({"mode": "live", "live_mode_unlocked": true, "sub": "owner", "jti": "s1",
               "type": "session"})
        .as_object()
        .cloned()
    }
}

/// One request to `engine`, off the runtime's threads as the host does it.
async fn order(engine: &Arc<Engine>, action: &str, body: &Value) -> EngineResponse {
    let mut headers = HeaderMap::new();
    headers.insert("authorization", "Bearer any".parse().expect("header"));
    let request = flinttrade_engine::Request::new(
        http::Method::POST,
        &format!("/api/v1/orders/{action}"),
        headers,
        body.to_string().into_bytes(),
        "127.0.0.1",
    );
    let engine = Arc::clone(engine);
    tokio::task::spawn_blocking(move || engine.handle(&request))
        .await
        .expect("answered")
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_goes_from_the_route_to_upstox_and_back_only_when_live_is_open() {
    const { assert!(!LIVE_ORDERS_OPEN) };
    let live = writing().await;
    let engine = |open: bool| {
        let mut services = Services::new(Box::new(hands()));
        services.verifier = Box::new(OwnerInLive);
        services.market = Box::new(market());
        services.contracts = Box::new(listings());
        services.live = Box::new(Arc::clone(&live.reads));
        services.journal = Some(EmergencyJournal::new(live.dir.path()));
        if open {
            services.live_orders = Box::new(Arc::clone(&live.writer));
        }
        Arc::new(Engine::new(services, PracticeConfig::default()).expect("engine"))
    };
    // Buys back the lot the account is short of.
    live.upstox.will(ORDERS_PATH, 200, &data(&json!([])));
    let close = json!({
        "broker": "upstox", "account_id": "main", "symbol": CALL, "exchange": "NFO",
        "action": "BUY", "quantity": 65, "product": "MIS", "pricetype": "LIMIT",
        "price": "91", "exit_only": true
    });
    let locked = order(&engine(false), "place", &close).await;
    assert_eq!(locked.code(), "live_path_locked", "{:?}", locked.body);
    assert!(live.sent(PLACE_PATH).is_empty());

    let open = engine(true);
    let placed = order(&open, "place", &close).await;
    assert_eq!(placed.status, 200, "{:?}", placed.body);
    assert_eq!(placed.body["order_id"], "51");
    let sent = live.sent(PLACE_PATH);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["quantity"], 65);
    assert_eq!(sent[0]["transaction_type"], "BUY");

    live.upstox
        .will(ORDERS_PATH, 200, &data(&json!([working(65)])));
    let moved = json!({
        "broker": "upstox", "account_id": "main", "order_id": "7", "price": "120.5",
        "trigger_price": "119.5"
    });
    let changed = order(&open, "modify", &moved).await;
    assert_eq!(changed.status, 200, "{:?}", changed.body);
    let sent = live.sent(MODIFY_PATH);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["order_type"], "SL");
    assert_eq!(sent[0]["quantity"], 65);

    EmergencyJournal::new(live.dir.path())
        .activate(EmergencySource::L5, "*", "manual", "pressed elsewhere")
        .expect("pressed");
    let stopped = order(&open, "place", &close).await;
    assert_eq!(stopped.status, 403, "{:?}", stopped.body);
    assert_eq!(live.sent(PLACE_PATH).len(), 1);
    live.desk.stop().await;
}

type Bracketed = Arc<Brackets<Arc<LiveWriter>>>;

fn bracketed(live: &Writing) -> Bracketed {
    Arc::new(Brackets::new(
        Arc::clone(&live.writer),
        Arc::clone(&live.reads),
        EmergencyJournal::new(live.dir.path()),
        live.dir.path().join(live_attempts::DB_NAME),
    ))
}

/// Two lots bought at 90 with a stop at 80, and their stop.
fn with_stop() -> (OrderBody, OrderBody) {
    let stop = OrderBody {
        order_type: OrderType::StopLimit,
        price: number("78"),
        trigger_price: number("80"),
        ..call(Side::Sell, 130)
    };
    (call(Side::Buy, 130), stop)
}

async fn enter(live: &Writing, brackets: &Bracketed) -> EngineResponse {
    let brackets = Arc::clone(brackets);
    live.write(person(), false, move |_, write| {
        let (entry, exit) = with_stop();
        brackets.bracket(write, &entry, Some(number("90")), &exit)
    })
    .await
}

async fn look(brackets: &Bracketed, seconds: u64) {
    let brackets = Arc::clone(brackets);
    tokio::task::spawn_blocking(move || brackets.round(std::time::Duration::from_secs(seconds)))
        .await
        .expect("looked");
}

/// The brackets not done yet.
async fn waiting(live: &Writing, brackets: &Bracketed) -> Vec<Value> {
    let brackets = Arc::clone(brackets);
    let told = live
        .write(person(), true, move |_, write| brackets.brackets(write))
        .await;
    assert_eq!(told.status, 200, "{:?}", told.body);
    told.body["brackets"].as_array().expect("brackets").clone()
}

/// The entry, order 51, with this many of its 130 units filled.
fn entry_row(filled: i64, status: &str) -> Value {
    let mut row = working(130);
    row["order_id"] = json!("51");
    row["order_type"] = json!("LIMIT");
    row["price"] = json!(90);
    row["trigger_price"] = json!(0);
    row["filled_quantity"] = json!(filled);
    row["pending_quantity"] = json!(130 - filled);
    row["status"] = json!(status);
    row
}

fn exit_row(id: &str, quantity: i64, status: &str) -> Value {
    let mut row = working(quantity);
    row["order_id"] = json!(id);
    row["transaction_type"] = json!("SELL");
    row["price"] = json!(78);
    row["trigger_price"] = json!(80);
    row["status"] = json!(status);
    row
}

/// The account from here on: these orders and this open position. The next
/// order is given the number `next`.
fn account(live: &Writing, orders: &[Value], open: i64, next: &str) {
    live.upstox.will(ORDERS_PATH, 200, &data(&json!(orders)));
    live.upstox
        .will(POSITIONS_PATH, 200, &data(&json!([position(open)])));
    live.upstox
        .will(PLACE_PATH, 200, &data(&json!({"order_ids": [next]})));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_brackets_stop_is_sent_as_its_entry_fills_and_never_for_more() {
    let live = writing().await;
    let brackets = bracketed(&live);
    account(&live, &[], 0, "51");
    let answer = enter(&live, &brackets).await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(answer.body["order_id"], "51");
    assert_eq!(live.sent(PLACE_PATH).len(), 1, "only the entry");

    account(&live, &[entry_row(0, "open")], 0, "61");
    look(&brackets, 3).await;
    assert_eq!(live.sent(PLACE_PATH).len(), 1);
    assert_eq!(waiting(&live, &brackets).await[0]["state"], "waiting");

    // Half of it fills, and FlintTrade restarts.
    account(&live, &[entry_row(65, "open")], 65, "61");
    let brackets = bracketed(&live);
    look(&brackets, 6).await;
    let sent = live.sent(PLACE_PATH);
    assert_eq!(sent.len(), 2, "{sent:?}");
    for (field, value) in [
        ("transaction_type", json!("SELL")),
        ("quantity", json!(65)),
        ("order_type", json!("SL")),
    ] {
        assert_eq!(sent[1][field], value, "{field}");
    }
    assert_eq!(sent[1]["trigger_price"].as_f64(), Some(80.0));
    assert_eq!(sent[1]["price"].as_f64(), Some(78.0));

    let first = exit_row("61", 65, "trigger pending");
    account(&live, &[entry_row(65, "open"), first.clone()], 65, "62");
    look(&brackets, 9).await;
    assert_eq!(live.sent(PLACE_PATH).len(), 2);

    account(
        &live,
        &[entry_row(130, "complete"), first.clone()],
        130,
        "62",
    );
    look(&brackets, 12).await;
    let sent = live.sent(PLACE_PATH);
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[2]["quantity"], 65);

    // Done once the exchange has both.
    assert_eq!(waiting(&live, &brackets).await[0]["state"], "protected");
    let second = exit_row("62", 65, "trigger pending");
    account(
        &live,
        &[entry_row(130, "complete"), first, second],
        130,
        "63",
    );
    look(&brackets, 15).await;
    assert_eq!(waiting(&live, &brackets).await, Vec::<Value>::new());
    assert_eq!(live.sent(PLACE_PATH).len(), 3);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_the_exchange_turned_down_is_sent_again_and_says_it_is_unprotected() {
    let live = writing().await;
    let brackets = bracketed(&live);
    account(&live, &[], 0, "51");
    assert_eq!(enter(&live, &brackets).await.status, 200);

    // The broker refuses it: tried again, but not at once.
    account(&live, &[entry_row(130, "complete")], 130, "61");
    live.upstox.will(PLACE_PATH, 400, r#"{"status":"error"}"#);
    look(&brackets, 3).await;
    look(&brackets, 4).await;
    assert_eq!(live.sent(PLACE_PATH).len(), 2);
    let told = waiting(&live, &brackets).await;
    assert_eq!(told[0]["state"], "unprotected");
    assert_eq!(told[0]["unprotected"], 130);
    account(&live, &[entry_row(130, "complete")], 130, "61");
    look(&brackets, 6).await;
    assert_eq!(live.sent(PLACE_PATH).len(), 3);

    // The exchange turns down the one the broker took, as the price is past
    // the stop by now: it goes as the limit order it would have become.
    let mut turned_down = exit_row("61", 130, "rejected");
    turned_down["pending_quantity"] = json!(0);
    account(&live, &[entry_row(130, "complete"), turned_down], 130, "62");
    let fallen = json!({"NSE_FO:NIFTY": {"instrument_token": "NSE_FO|35000", "last_price": 79,
        "cp": 95}});
    live.upstox.will(PRICE_PATH, 200, &data(&fallen));
    look(&brackets, 9).await;
    assert_eq!(waiting(&live, &brackets).await[0]["state"], "unprotected");
    look(&brackets, 30).await;
    let sent = live.sent(PLACE_PATH);
    assert_eq!(sent.len(), 4, "{sent:?}");
    assert_eq!(sent[3]["order_type"], "LIMIT");
    assert_eq!(sent[3]["price"].as_f64(), Some(78.0));
    assert_eq!(sent[3]["quantity"], 130);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bracket_never_opens_a_position_the_other_way() {
    let live = writing().await;
    let brackets = bracketed(&live);
    account(&live, &[], 0, "51");
    assert_eq!(enter(&live, &brackets).await.status, 200);
    // One lot was sold by hand before the stop went.
    account(&live, &[entry_row(130, "complete")], 65, "61");
    look(&brackets, 3).await;
    assert_eq!(live.sent(PLACE_PATH)[1]["quantity"], 65);
    let stop = exit_row("61", 65, "trigger pending");
    account(&live, &[entry_row(130, "complete"), stop], 65, "62");
    for seconds in [6, 9, 36, 39] {
        look(&brackets, seconds).await;
    }
    assert_eq!(live.sent(PLACE_PATH).len(), 2);
    assert_eq!(waiting(&live, &brackets).await, Vec::<Value>::new());
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bracket_waits_for_the_person_when_its_entry_has_no_clear_answer() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let (desk, reads) = reading(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    let live = written_to("upstox:main", dir, upstox, desk, reads);
    let brackets = bracketed(&live);
    // A refusal leaves nothing to wait for.
    account(&live, &[], 0, "51");
    live.upstox.will(PLACE_PATH, 400, r#"{"status":"error"}"#);
    assert_eq!(enter(&live, &brackets).await.status, 400);
    assert_eq!(waiting(&live, &brackets).await, Vec::<Value>::new());

    live.upstox.will_hang_up(PLACE_PATH);
    assert_eq!(enter(&live, &brackets).await.status, 500);
    account(&live, &[entry_row(130, "complete")], 130, "61");
    let sent = live.sent(PLACE_PATH).len();
    look(&brackets, 3).await;
    assert_eq!(live.sent(PLACE_PATH).len(), sent, "not known yet");
    assert_eq!(waiting(&live, &brackets).await[0]["state"], "unclear");

    let asked = Arc::clone(&brackets);
    let shown = live
        .write(person(), true, move |_, write| asked.unclear(write))
        .await;
    let id = shown.body["unclear"][0]["id"].as_str().expect("id");
    let settle = |seen: &str| {
        let said = Settle {
            id: id.to_owned(),
            seen: vec![seen.to_owned()],
            found: Some(seen.to_owned()),
        };
        let brackets = Arc::clone(&brackets);
        live.write(person(), true, move |_, write| {
            brackets.settle(write, &said)
        })
    };
    // Too soon to say: the bracket still waits.
    assert_eq!(settle("51").await.status, 409);
    assert_eq!(waiting(&live, &brackets).await[0]["state"], "unclear");
    *clock.0.lock().expect("clock") += time::Duration::seconds(31);
    let settled = settle("51").await;
    assert_eq!(settled.status, 200, "{:?}", settled.body);
    look(&brackets, 40).await;
    let all = live.sent(PLACE_PATH);
    assert_eq!(all.len(), sent + 1);
    assert_eq!(all[sent]["transaction_type"], "SELL");
    assert_eq!(all[sent]["quantity"], 130);
    live.desk.stop().await;
}

// ------------------------------------------- exits the broker keeps for days

const KEEP_PATH: &str = "/v3/order/gtt/place";
const KEPT_PATH: &str = "/v3/order/gtt";
const DROP_PATH: &str = "/v3/order/gtt/cancel";

type Keeping = Arc<KeptExits<Arc<LiveWriter>>>;

fn keeping(live: &Writing) -> Keeping {
    Arc::new(KeptExits::new(
        Arc::clone(&live.writer),
        Arc::clone(&live.reads),
        EmergencyJournal::new(live.dir.path()),
        live.dir.path().join(live_attempts::DB_NAME),
        live.loss_exits(),
    ))
}

/// Upstox holding this many shares, keeping these orders, and answering the
/// next with the number `next`.
fn shares(live: &Writing, held: i64, kept: &[(&str, i64)], next: &str) {
    let holding = json!([{"isin": "INE002A01018", "exchange": "NSE", "quantity": held,
        "instrument_token": "NSE_EQ|INE002A01018", "trading_symbol": "RELIANCE",
        "t1_quantity": 0, "average_price": 2400, "product": "D"}]);
    let holding = if held == 0 { json!([]) } else { holding };
    live.upstox.will(HOLDINGS_PATH, 200, &data(&holding));
    let rows: Vec<Value> = kept
        .iter()
        .map(|(id, quantity)| {
            json!({"type": "SINGLE", "exchange": "NSE_EQ", "quantity": quantity, "product": "D",
                "trading_symbol": "RELIANCE", "instrument_token": "NSE_EQ|INE002A01018",
                "gtt_order_id": id, "expires_at": 1_798_569_000_000_u64,
                "rules": [{"strategy": "ENTRY", "status": "SCHEDULED", "trigger_type": "BELOW",
                    "trigger_price": 2400, "transaction_type": "SELL"}]})
        })
        .collect();
    live.upstox.will(KEPT_PATH, 200, &data(&json!(rows)));
    let answer = data(&json!({"gtt_order_ids": [next]}));
    live.upstox.will(KEEP_PATH, 200, &answer);
    live.upstox.will(DROP_PATH, 200, &answer);
}

/// A stop at 2400 under ten shares.
fn under_shares() -> KeptOrder {
    KeptOrder {
        symbol: "RELIANCE".to_owned(),
        exchange: "NSE".to_owned(),
        side: Side::Sell,
        product: Product::Cnc,
        quantity: 10,
        stop: Some(Stop {
            trigger: number("2400"),
            limit: number("2388"),
        }),
        target: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn shares_of_earlier_days_can_be_sold_after_a_stop_but_no_more_than_are_held() {
    let live = writing().await;
    shares(&live, 10, &[], "GTT-1");
    live.upstox.will(POSITIONS_PATH, 200, &data(&json!([])));
    live.upstox.will(ORDERS_PATH, 200, &data(&json!([])));
    let sale = |quantity| OrderBody {
        symbol: "RELIANCE".to_owned(),
        exchange: "NSE".to_owned(),
        product: Product::Cnc,
        price: number("2500"),
        ..call(Side::Sell, quantity)
    };
    // What the engine asks before it lets an order past a stop.
    let held = ask(&live.reads, |reads| reads.positions("upstox:main"));
    let held = held.await.expect("read");
    let waiting = ask(&live.reads, |reads| reads.open_orders("upstox:main"));
    let waiting = waiting.await.expect("read");
    assert!(reduces(&sale(10), &held, &waiting));
    assert!(!reduces(&sale(11), &held, &waiting));

    EmergencyJournal::new(live.dir.path())
        .activate(
            EmergencySource::Mtm,
            "upstox:main",
            "2026-12-29",
            "daily loss",
        )
        .expect("latched");
    let sold = |quantity, proven| {
        let order = sale(quantity);
        live.write(person(), false, move |writer, write| {
            writer.place(&write.reducing(proven), &order, Some(number("2500")))
        })
    };
    assert_eq!(sold(11, false).await.code(), "mtm_breaker_active");
    assert!(live.sent(PLACE_PATH).is_empty());
    let answer = sold(10, true).await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    let sent = live.sent(PLACE_PATH);
    assert_eq!((sent.len(), &sent[0]["quantity"]), (1, &json!(10)));
    live.desk.stop().await;
}

impl Writing {
    /// One write of a person's through `kept`.
    async fn through(
        &self,
        kept: &Keeping,
        write: impl FnOnce(&Keeping, &LiveWrite<'_>) -> EngineResponse + Send + 'static,
    ) -> EngineResponse {
        let kept = Arc::clone(kept);
        self.write(person(), false, move |_, to| {
            write(&kept, &to.reducing(true))
        })
        .await
    }

    async fn leave(&self, kept: &Keeping, exit: KeptOrder) -> EngineResponse {
        self.through(kept, move |kept, write| kept.keep(write, &exit))
            .await
    }

    async fn told(&self, kept: &Keeping) -> Value {
        let told = self.through(kept, |kept, write| kept.kept(write)).await;
        assert_eq!(told.status, 200, "{:?}", told.body);
        told.body
    }
}

async fn hold(kept: &Keeping, seconds: &[u64]) {
    for seconds in seconds {
        let (kept, now) = (Arc::clone(kept), std::time::Duration::from_secs(*seconds));
        tokio::task::spawn_blocking(move || kept.round(now))
            .await
            .expect("looked");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_kept_at_upstox_shrinks_and_goes_with_its_position() {
    let live = writing().await;
    let kept = keeping(&live);
    shares(&live, 10, &[], "GTT-1");
    let answer = live.leave(&kept, under_shares()).await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(
        (&answer.body["order_id"], &answer.body["quantity"]),
        (&json!("GTT-1"), &json!(10))
    );
    // Upstox sells at the trigger, and the answer says so.
    assert_eq!(answer.body["stoploss_limit"], "2400");
    let said = answer.body["approval"].as_str().unwrap_or_default();
    assert!(said.contains("DDPI"), "{:?}", answer.body);
    let sent = live.sent(KEEP_PATH);
    assert_eq!(sent[0]["rules"][0]["trigger_price"].as_f64(), Some(2400.0));
    assert_eq!(sent[0]["quantity"], 10);

    shares(&live, 10, &[("GTT-1", 10), ("GTT-9", 3)], "GTT-2");
    let told = live.told(&kept).await;
    assert_eq!(told["kept"][0]["placed_here"], true, "{told}");
    assert_eq!(told["kept"][0]["stoploss"], "2400");
    assert_eq!(told["kept"][1]["placed_here"], false);
    assert_eq!(told["can"]["pair"], false);
    let of = |told: &Value, symbol: &str| {
        let rows = told["positions"].as_array().expect("positions").clone();
        rows.into_iter()
            .find(|row| row["symbol"] == symbol)
            .expect("position")
    };
    let row = of(&told, "RELIANCE");
    assert_eq!(
        (&row["stop_at_broker"], &row["not_known"]),
        (&json!(10), &json!(3))
    );
    assert_eq!(row["without_stop"], 0);
    // The short call has a day's stop only.
    let row = of(&told, CALL);
    assert_eq!(
        (&row["stop_for_the_day"], &row["stop_at_broker"]),
        (&json!(65), &json!(0))
    );

    // As long as they are held, and over one look that says otherwise.
    hold(&kept, &[0, 15]).await;
    shares(&live, 0, &[("GTT-1", 10), ("GTT-9", 3)], "GTT-2");
    hold(&kept, &[30, 33]).await;
    shares(&live, 10, &[("GTT-1", 10), ("GTT-9", 3)], "GTT-2");
    hold(&kept, &[36, 51]).await;
    assert_eq!(live.sent(DROP_PATH).len(), 0);

    // Six were sold in the broker's app, and FlintTrade restarts.
    let kept = keeping(&live);
    shares(&live, 4, &[("GTT-1", 10), ("GTT-9", 3)], "GTT-2");
    hold(&kept, &[0, 3, 9]).await;
    assert_eq!(live.sent(DROP_PATH), [json!({"gtt_order_id": "GTT-1"})]);
    assert_eq!(live.sent(KEEP_PATH).len(), 1, "not in the same breath");
    shares(&live, 4, &[], "GTT-2");
    hold(&kept, &[12, 15]).await;
    let sent = live.sent(KEEP_PATH);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1]["quantity"], 4);

    // The rest goes: so does the stop, and the one placed elsewhere stays.
    shares(&live, 0, &[("GTT-2", 4), ("GTT-9", 3)], "GTT-3");
    hold(&kept, &[30, 39, 42, 60, 75]).await;
    assert_eq!(live.sent(DROP_PATH)[1], json!({"gtt_order_id": "GTT-2"}));
    assert_eq!(live.sent(DROP_PATH).len(), 2);
    assert_eq!(live.sent(KEEP_PATH).len(), 2);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn zerodha_keeps_a_stop_and_a_target_together() {
    const TRIGGERS: &str = "/gtt/triggers";
    let live = kite_writing().await;
    let kept = keeping(&live);
    live.upstox.will(TRIGGERS, 200, &data(&json!([])));
    let mut both = under_shares();
    both.quantity = 25;
    both.target = Some(number("2900"));
    // The broker's list and its answer to a new one share a path, so the
    // answer changes once the list was read.
    let placed = data(&json!({"trigger_id": 112_127}));
    live.upstox.will_after(TRIGGERS, TRIGGERS, &placed);
    let answer = live.leave(&kept, both).await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    // Ten are held.
    assert_eq!(
        (
            &answer.body["order_id"],
            &answer.body["quantity"],
            &answer.body["stoploss_limit"],
            &answer.body["target"]
        ),
        (&json!("112127"), &json!(10), &json!("2388"), &json!("2900"))
    );

    let leg = |price: i64| {
        json!({"exchange": "NSE", "tradingsymbol": "RELIANCE", "product": "CNC",
        "order_type": "LIMIT", "transaction_type": "SELL", "quantity": 10, "price": price,
        "result": null})
    };
    let rows = json!([{"id": 112_127, "user_id": "ZR1234", "type": "two-leg",
        "status": "active", "created_at": "2026-12-29 10:00:00",
        "expires_at": "2027-12-29 00:00:00",
        "condition": {"exchange": "NSE", "last_price": 2510, "tradingsymbol": "RELIANCE",
            "trigger_values": [2400, 2900], "instrument_token": 738_561},
        "orders": [leg(2388), leg(2900)], "meta": null}]);
    live.upstox.will(TRIGGERS, 200, &data(&rows));
    let told = live.told(&kept).await;
    assert_eq!(told["can"]["pair"], true);
    let row = &told["kept"][0];
    assert_eq!(
        (&row["stoploss"], &row["target"], &row["placed_here"]),
        (&json!("2400"), &json!("2900"), &json!(true))
    );

    // The shares are sold in Zerodha's own app: the pair goes too.
    live.upstox
        .will("/portfolio/holdings", 200, &data(&json!([])));
    live.upstox.will(
        "/gtt/triggers/112127",
        200,
        &data(&json!({"trigger_id": 112_127})),
    );
    hold(&kept, &[0, 6]).await;
    assert!(live.upstox.queries("/gtt/triggers/112127").is_empty());
    hold(&kept, &[9]).await;
    assert_eq!(live.upstox.queries("/gtt/triggers/112127").len(), 1);
    live.desk.stop().await;
}

const DHAN_SUPERS: &str = "/v2/super/orders";
const DHAN_SUPER_61: &str = "/v2/super/orders/61/ENTRY_LEG";

/// Dhan holding `held` calls, with an entry of 130 of which `filled` are in
/// and whose stop has followed the price to 82; `None` once that is over.
fn dhan_entered(live: &Writing, held: i64, filled: Option<i64>) {
    let call = json!({"dhanClientId": "1000000001", "securityId": "43210",
        "tradingSymbol": "NIFTY-Dec2026-24500-CE", "exchangeSegment": "NSE_FNO",
        "productType": "INTRADAY"});
    let with = |more: Value| {
        let mut row = call.clone();
        let more = more.as_object().expect("fields").clone();
        row.as_object_mut().expect("row").extend(more);
        row
    };
    let position = with(json!({"positionType": "LONG", "buyAvg": 90, "buyQty": 130,
        "costPrice": 90, "sellAvg": 0, "sellQty": 130 - held, "netQty": held,
        "realizedProfit": 0, "unrealizedProfit": 0, "rbiReferenceRate": 1, "multiplier": 1,
        "carryForwardBuyQty": 0, "carryForwardSellQty": 0, "dayBuyQty": 130,
        "daySellQty": 130 - held, "crossCurrency": false}));
    let will = |path, answer: Value| live.upstox.will(path, 200, &answer.to_string());
    will("/v2/positions", json!([position]));
    will(DHAN_ORDERS, json!([]));
    let leg = |name: &str, price: i64| {
        json!({"orderId": "61", "legName": name, "orderStatus": "PENDING", "price": price,
            "filledQty": 0})
    };
    let rows = filled.map(|filled| {
        with(
            json!({"orderId": "61", "transactionType": "BUY", "orderType": "LIMIT",
            "orderStatus": if filled == 130 { "TRADED" } else { "PART_TRADED" },
            "quantity": 130, "filledQty": filled, "remainingQuantity": 130 - filled,
            "price": 90, "stopLossPrice": 80, "targetPrice": 120, "trailingJump": 2,
            "legName": "ENTRY_LEG",
            "legDetails": [leg("STOP_LOSS_LEG", 82), leg("TARGET_LEG", 120)]}),
        )
    });
    will(DHAN_SUPERS, json!(rows.into_iter().collect::<Vec<_>>()));
    will(
        DHAN_SUPER_61,
        json!({"orderId": "61", "orderStatus": "CANCELLED"}),
    );
}

/// Buys 130 calls at Dhan with a stop at 80 that follows in steps of 2, and a
/// target at 120.
async fn enter_whole(live: &Writing, kept: &Keeping) -> EngineResponse {
    live.upstox.will(
        "/v2/super/orders transactionType",
        200,
        &json!({"orderId": "61", "orderStatus": "PENDING"}).to_string(),
    );
    live.through(kept, |kept, write| {
        let entry = call(Side::Buy, 130);
        let with = WithEntry {
            exit: KeptOrder {
                symbol: CALL.to_owned(),
                exchange: "NFO".to_owned(),
                side: Side::Sell,
                product: Product::Mis,
                quantity: 130,
                stop: Some(Stop {
                    trigger: number("80"),
                    limit: number("78"),
                }),
                target: Some(number("120")),
            },
            trail: Some(number("2")),
        };
        assert!(kept.takes_whole(write.selector));
        kept.whole_bracket(&write.reducing(false), &entry, Some(number("90")), &with)
    })
    .await
}

/// The bodies of the orders of the day Dhan was sent.
fn dhan_day_orders(live: &Writing) -> Vec<Value> {
    let sent = live.upstox.sent(DHAN_ORDERS);
    let read = |(_, body): (_, String)| serde_json::from_str(&body).ok();
    sent.into_iter().filter_map(read).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn dhan_holds_an_entrys_stop_and_target_and_they_go_with_the_position() {
    let live = dhan_writing().await;
    let kept = keeping(&live);
    let answer = enter_whole(&live, &kept).await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(answer.body["order_id"], "61");
    let sent = live.upstox.sent(DHAN_SUPERS);
    let body: Value = (sent.iter())
        .find_map(|(_, body)| serde_json::from_str(body).ok())
        .expect("sent");
    assert_eq!(
        (
            &body["quantity"],
            &body["stopLossPrice"],
            &body["targetPrice"],
            &body["trailingJump"]
        ),
        (&json!(130), &json!(80), &json!(120), &json!(2))
    );

    dhan_entered(&live, 65, Some(65));
    let told = live.told(&kept).await;
    let row = &told["kept"][0];
    assert_eq!(row["order_id"], "super-61", "{told}");
    assert_eq!(
        (&row["quantity"], &row["entry_left"]),
        (&json!("65"), &json!("65"))
    );
    assert_eq!(
        (&row["stoploss"], &row["target"]),
        (&json!("82"), &json!("120"))
    );
    assert_eq!(row["placed_here"], true);
    let row = &told["positions"][0];
    assert_eq!(
        (&row["stop_at_broker"], &row["without_stop"]),
        (&json!(65), &json!(0))
    );

    // While it is open they stay; once it is closed by hand they go.
    dhan_entered(&live, 130, Some(130));
    hold(&kept, &[0, 15, 30]).await;
    assert!(live.upstox.sent(DHAN_SUPER_61).is_empty());
    dhan_entered(&live, 0, Some(130));
    hold(&kept, &[45, 48]).await;
    assert!(
        live.upstox.sent(DHAN_SUPER_61).is_empty(),
        "one look is not enough"
    );
    hold(&kept, &[54]).await;
    assert_eq!(live.upstox.sent(DHAN_SUPER_61).len(), 1);
    dhan_entered(&live, 0, None);
    hold(&kept, &[57, 72, 90]).await;
    assert_eq!(live.upstox.sent(DHAN_SUPER_61).len(), 1);
    assert!(dhan_day_orders(&live).is_empty());
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_left_of_a_dhan_entry_keeps_a_stop() {
    // Half of the position is closed by hand; or the rest of an entry that
    // came in halfway is cancelled, which takes its stop and target along.
    for cancelled in [false, true] {
        let live = dhan_writing().await;
        let kept = keeping(&live);
        assert_eq!(enter_whole(&live, &kept).await.status, 200);
        if cancelled {
            dhan_entered(&live, 65, Some(65));
            let answer = live.through(&kept, |kept, write| kept.cancel(write, "61"));
            assert_eq!(answer.await.status, 200);
        } else {
            dhan_entered(&live, 130, Some(130));
            hold(&kept, &[0]).await;
            dhan_entered(&live, 65, Some(130));
            hold(&kept, &[15, 24]).await;
        }
        assert_eq!(live.upstox.sent(DHAN_SUPER_61).len(), 1, "{cancelled}");
        dhan_entered(&live, 65, None);
        hold(&kept, &[30, 33, 36]).await;
        let sent = dhan_day_orders(&live);
        assert_eq!(sent.len(), 1, "{cancelled} {sent:?}");
        assert_eq!(
            (
                &sent[0]["orderType"],
                &sent[0]["transactionType"],
                &sent[0]["quantity"]
            ),
            (&json!("STOP_LOSS"), &json!("SELL"), &json!(65))
        );
        // From where it had followed the price to.
        assert_eq!(
            (&sent[0]["triggerPrice"], &sent[0]["price"]),
            (&json!(82), &json!(80))
        );
        hold(&kept, &[60, 90]).await;
        assert_eq!(dhan_day_orders(&live).len(), 1);
        live.desk.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_else_waits_to_close_what_a_kept_exit_closes() {
    let live = writing().await;
    let kept = keeping(&live);
    shares(&live, 10, &[], "GTT-1");
    let mut both = under_shares();
    both.target = Some(number("2900"));
    let refused = live.leave(&kept, both).await;
    assert_eq!(refused.code(), "kept_pair_unsupported");
    let mut reached = under_shares();
    reached.stop = None;
    reached.target = Some(number("2500"));
    let refused = live.leave(&kept, reached).await;
    assert_eq!(refused.code(), "exit_price_reached", "{:?}", refused.body);
    assert!(live.sent(KEEP_PATH).is_empty());
    assert_eq!(live.told(&kept).await["waiting"], json!([]));

    assert_eq!(live.leave(&kept, under_shares()).await.status, 200);
    shares(&live, 10, &[("GTT-1", 10)], "GTT-2");
    let again = live.leave(&kept, under_shares()).await;
    assert_eq!(again.code(), "exit_already_waiting", "{:?}", again.body);
    let day = |price: &str| {
        let order = OrderBody {
            symbol: "RELIANCE".to_owned(),
            exchange: "NSE".to_owned(),
            product: Product::Cnc,
            price: number(price),
            exit_only: true,
            ..call(Side::Sell, 10)
        };
        live.through(&kept, move |kept, write| {
            kept.place(write, &order, Some(number("2510")))
        })
    };
    let refused = day("2515").await;
    assert_eq!(refused.code(), "kept_exit_waiting", "{:?}", refused.body);
    // Closing now is never held back.
    let sold = day("2505").await;
    assert_eq!(sold.status, 200, "{:?}", sold.body);
    let all = live
        .through(&kept, |kept, write| kept.cancel_all(write))
        .await;
    assert_eq!(all.body["kept_exits"], 1);

    // A person's own cancel ends the watch over it.
    let gone = live
        .through(&kept, |kept, write| kept.cancel_kept(write, "GTT-1"))
        .await;
    assert_eq!(gone.status, 200, "{:?}", gone.body);
    assert_eq!(live.sent(DROP_PATH), [json!({"gtt_order_id": "GTT-1"})]);
    // An order of the day is not cancelled by this way.
    let before = live.upstox.sent(CANCEL_PATH).len();
    let other = live
        .through(&kept, |kept, write| kept.cancel_kept(write, "7"))
        .await;
    assert!(!other.status.is_success(), "{:?}", other.body);
    assert_eq!(live.upstox.sent(CANCEL_PATH).len(), before);
    shares(&live, 0, &[], "GTT-2");
    hold(&kept, &[60, 75, 90]).await;
    assert_eq!(live.sent(DROP_PATH).len(), 1);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kept_exit_with_no_answer_is_found_at_the_broker_and_never_sent_again() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let (desk, reads) = reading(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    let live = written_to("upstox:main", dir, upstox, desk, reads);
    let kept = keeping(&live);
    shares(&live, 10, &[], "GTT-1");
    live.upstox.will_hang_up(KEEP_PATH);
    let lost = live.leave(&kept, under_shares()).await;
    assert_eq!(lost.body["order_outcome"], "unknown", "{:?}", lost.body);
    let sent = live.sent(KEEP_PATH).len();
    assert_eq!(live.told(&kept).await["waiting"][0]["state"], "unclear");

    // Too soon to say it never arrived.
    hold(&kept, &[0]).await;
    assert_eq!(live.told(&kept).await["waiting"][0]["state"], "unclear");
    // Once it is seen there it is this one, and not one from elsewhere too.
    shares(&live, 10, &[("GTT-1", 10)], "GTT-2");
    let told = live.told(&kept).await;
    assert_eq!(
        (&told["waiting"], &told["kept"][0]["placed_here"]),
        (&json!([]), &json!(true))
    );
    *clock.0.lock().expect("clock") += Duration::seconds(31);
    let shown = live.through(&kept, |kept, write| kept.unclear(write)).await;
    let unclear = &shown.body["unclear"][0];
    assert_eq!(unclear["operation"], "place_kept_exit", "{:?}", shown.body);
    assert_eq!(unclear["may_be"][0]["order_id"], "GTT-1");
    assert_eq!(unclear["may_be"][0]["symbol"], "RELIANCE");
    let said = Settle {
        id: unclear["id"].as_str().expect("id").to_owned(),
        seen: vec!["GTT-1".to_owned()],
        found: Some("GTT-1".to_owned()),
    };
    let settled = live
        .through(&kept, move |kept, write| kept.settle(write, &said))
        .await;
    assert_eq!(settled.status, 200, "{:?}", settled.body);
    assert_eq!(live.sent(KEEP_PATH).len(), sent);

    // The same when it never arrived: nothing is left to watch.
    live.upstox.will_hang_up(KEEP_PATH);
    shares(&live, 20, &[("GTT-1", 10)], "GTT-2");
    live.upstox.will_hang_up(KEEP_PATH);
    assert_eq!(live.leave(&kept, under_shares()).await.status, 500);
    *clock.0.lock().expect("clock") += Duration::seconds(31);
    hold(&kept, &[20, 23]).await;
    assert_eq!(live.told(&kept).await["waiting"], json!([]));
    assert_eq!(live.sent(DROP_PATH).len(), 0);
    live.desk.stop().await;
}

// -------------------------------------------------- a Live order to Groww

const GROWW_ORDERS: &str = "/v1/order/list";
const GROWW_PLACE: &str = "/v1/order/create";

fn groww_says(payload: &Value) -> String {
    json!({"status": "SUCCESS", "payload": payload}).to_string()
}

/// The account of [`trading`], at Groww, with no shares.
fn groww_trading(groww: &Upstox) {
    let will = |path, answer: Value| groww.will(path, 200, &groww_says(&answer));
    groww.will("/v1/token/api/access", 200, r#"{"token":"groww-day"}"#);
    will("/v1/user/detail", json!({"ucc": "924189"}));
    will(
        "/v1/margins/detail/user",
        json!({"clear_cash": 120_000, "net_margin_used": 30000, "collateral_available": 0}),
    );
    let call = json!({"trading_symbol": "NIFTY26DEC24500CE", "exchange": "NSE",
        "segment": "FNO", "product": "MIS"});
    let with = |more: Value| {
        let mut row = call.clone();
        let more = more.as_object().expect("fields").clone();
        row.as_object_mut().expect("row").extend(more);
        row
    };
    will(
        "/v1/positions/user segment=FNO",
        json!({"positions": [with(json!({"quantity": -65, "credit_quantity": 0,
            "credit_price": 0, "debit_quantity": 65, "debit_price": 100,
            "carry_forward_credit_quantity": 0, "carry_forward_debit_quantity": 0,
            "net_carry_forward_quantity": 0, "net_price": 100, "realised_pnl": 0}))]}),
    );
    will("/v1/positions/user", json!({"positions": []}));
    will("/v1/holdings/user", json!({"holdings": []}));
    let order = |id: &str, more: Value| {
        let mut row = with(
            json!({"groww_order_id": id, "validity": "DAY", "quantity": 65,
            "order_type": "LIMIT", "trigger_price": 0, "average_fill_price": 0,
            "created_at": "2026-12-29T09:31:00"}),
        );
        let more = more.as_object().expect("fields").clone();
        row.as_object_mut().expect("row").extend(more);
        row
    };
    will(
        "/v1/order/list segment=FNO",
        json!({"order_list": [
            order("7", json!({"order_status": "OPEN", "transaction_type": "BUY", "price": 80,
                "filled_quantity": 0})),
            order("1", json!({"order_status": "EXECUTED", "transaction_type": "SELL",
                "price": 100, "filled_quantity": 65})),
        ]}),
    );
    will(GROWW_ORDERS, json!({"order_list": []}));
    will(
        "/v1/order/trades/1",
        json!({"trade_list": [with(json!({"groww_order_id": "1", "groww_trade_id": "G9",
            "exchange_trade_id": "9", "trade_status": "EXECUTED", "transaction_type": "SELL",
            "quantity": 65, "price": 100, "trade_date_time": "2026-12-29T09:31:03"}))]}),
    );
    will(
        "/v1/live-data/ltp segment=FNO",
        json!({"NSE_NIFTY26DEC24500CE": 90}),
    );
    will(
        "/v1/live-data/ltp segment=CASH",
        json!({"NSE_NIFTY": 24500}),
    );
    will(
        "/v1/margins/detail/orders",
        json!({"total_requirement": 150_000}),
    );
    will(
        GROWW_PLACE,
        json!({"groww_order_id": "51", "order_status": "NEW"}),
    );
    for path in ["/v1/order/modify", "/v1/order/cancel"] {
        will(path, json!({"groww_order_id": "7", "order_status": "NEW"}));
    }
}

async fn groww_writing() -> Writing {
    let (dir, groww, clock) = (workspace(), Upstox::new().await, hands());
    groww_trading(&groww);
    let desk = owned(dir.path(), &groww, &clock).await;
    let asked = json!({
        "adapter_id": "groww", "account_id": "main", "label": "Main",
        "credentials": {"api_key": "key", "api_secret": "groww-secret"},
    });
    let (status, said) = desk.change("POST", ACCOUNTS, &asked).await;
    assert_eq!(status, 200, "{said}");
    let reads = reads(&desk, &clock);
    written_to("groww:main", dir, groww, desk, reads)
}

#[tokio::test(flavor = "multi_thread")]
async fn growws_file_must_hold_both_exchanges() {
    let live = groww_writing().await;
    live.upstox.will("/groww.csv", 200, GROWW_FILE);
    let files = ContractFiles::new("http://127.0.0.1:1").expect("client");
    let file = WholeFile::groww(&format!("{}/groww.csv", live.upstox.base));
    let read = files.whole(&file).await;
    assert_eq!(read.expect("file").map(|(_, part)| part.len()), [1, 1]);
    let half: Vec<&str> = GROWW_FILE
        .lines()
        .filter(|row| !row.starts_with("BSE"))
        .collect();
    live.upstox.will("/groww.csv", 200, &half.join("\n"));
    assert!(files.whole(&file).await.is_none());
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_groww_orders_checks_read_the_account_in_flinttrades_names() {
    let live = groww_writing().await;
    let entry = call(Side::Sell, 65);
    let asked = entry.clone();
    let inputs = ask(&live.reads, move |r| r.safety_inputs("groww:main", &asked)).await;
    let inputs = inputs.expect("inputs");
    let held: Vec<_> = inputs
        .positions
        .iter()
        .map(|p| (p.symbol.as_str(), p.product.as_str(), p.quantity.as_str()))
        .collect();
    assert_eq!(held, [(CALL, "MIS", "-65")]);
    assert_eq!(inputs.ltp, Some(number("90")));
    assert_eq!(inputs.starting_capital, Some(number("120000")));
    assert_eq!(inputs.daily_pnl, Some(number("650")));
    assert_eq!(
        inputs.fills[0].at.as_offset(),
        datetime!(2026-12-29 09:31:03 +5:30)
    );
    // Groww's Greeks are not asked for, so they are worked out from prices.
    assert!(
        (inputs.net_delta + 65.0).abs() < 1.0,
        "{}",
        inputs.net_delta
    );
    let resting = ask(&live.reads, |r| r.open_order("groww:main", "7")).await;
    assert_eq!(resting.map(|order| order.symbol), Some(CALL.to_owned()));
    let margin = ask(&live.reads, move |r| {
        r.required_margin("groww:main", &entry)
    })
    .await;
    assert_eq!(margin, Some(number("150000")));
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_order_goes_to_groww_in_its_own_words() {
    let live = groww_writing().await;
    let written = |path: &str| -> Value {
        let sent = live.upstox.sent(path);
        assert_eq!(sent.len(), 1, "{path}: {sent:?}");
        assert_eq!(sent[0].0, "Bearer groww-day");
        serde_json::from_str(&sent[0].1).expect("json")
    };
    let mut order = call(Side::Buy, 65);
    order.price = number("90.05");
    let answer = live.place(order).await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(answer.body["order_id"], "51");
    assert_eq!(answer.body["message"], "Order sent to Groww.");
    let mut placed = written(GROWW_PLACE);
    let reference = placed["order_reference_id"].take();
    assert_eq!(reference.as_str().map(str::len), Some(20), "{reference}");
    assert_eq!(
        placed,
        json!({"trading_symbol": "NIFTY26DEC24500CE", "exchange": "NSE", "segment": "FNO",
            "transaction_type": "BUY", "quantity": 65, "price": 90.05, "product": "MIS",
            "order_type": "LIMIT", "validity": "DAY", "order_reference_id": null})
    );

    let mut to = call(Side::Buy, 65);
    to.price = number("88");
    let answer = live
        .write(person(), false, move |writer, write| {
            writer.modify(write, &resting(), &to, Some(number("90")))
        })
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(
        written("/v1/order/modify"),
        json!({"groww_order_id": "7", "segment": "FNO", "order_type": "LIMIT",
            "quantity": 65, "price": 88})
    );
    let answer = live
        .write(person(), false, |writer, write| writer.cancel(write, "7"))
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(
        written("/v1/order/cancel"),
        json!({"groww_order_id": "7", "segment": "FNO"})
    );
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn growws_refusal_is_said_in_its_name() {
    let live = groww_writing().await;
    let refusal = |code: &str, words: &str| {
        json!({"status": "FAILURE", "error": {"code": code, "message": words}}).to_string()
    };
    let short = refusal("GA001", "Insufficient margin for 924189");
    live.upstox.will(GROWW_PLACE, 400, &short);
    let refused = live.place(call(Side::Buy, 65)).await;
    let body = refused.body.to_string();
    assert!(body.contains("Groww refused it"), "{body}");
    assert!(!body.contains("924189"));
    assert_eq!(refused.body["order_outcome"], "rejected");

    // One that got through before leaves nobody sure of this one.
    let again = refusal("GA007", "Duplicate order reference id");
    live.upstox.will(GROWW_PLACE, 400, &again);
    let unsure = live.place(call(Side::Buy, 65)).await;
    assert_ne!(
        unsure.body["order_outcome"], "rejected",
        "{:?}",
        unsure.body
    );
    live.desk.stop().await;
}

// ----------------------------------------------- a Live order to INDmoney

const IND_PLACE: &str = "/order";

fn ind_says(data: &Value) -> String {
    json!({"status": "success", "data": data}).to_string()
}

/// The account of [`trading`], at INDmoney, with no shares.
fn ind_trading(ind: &Upstox) {
    let will = |path, data: Value| ind.will(path, 200, &ind_says(&data));
    ind.will(
        "/generate/token",
        200,
        r#"{"token":"ind-day","expires_in":0}"#,
    );
    will("/user/profile", json!({"user_id": "1234567"}));
    will(
        "/funds",
        json!({"sod_balance": 120_000, "funds_added": 5000, "funds_withdrawn": 1000,
            "detailed_avl_balance": {"future": 90000}}),
    );
    will("/portfolio/holdings", json!([]));
    will(
        "/portfolio/positions",
        json!([{"security_id": "43210", "symbol": "NIFTY", "exchange": "NSE",
            "segment": "DERIVATIVE", "product": "INTRADAY", "net_qty": -65, "buy_qty": 0,
            "sell_qty": 65, "cf_buy_qty": 0, "cf_sell_qty": 0, "avg_price": 100,
            "drv_instrument": "OPTIDX", "drv_option_type": "CE", "drv_strike_price": 24500,
            "drv_expiry_date": "12/29/2026 14:30", "realized_profit": 0}]),
    );
    let order = |id: &str, more: Value| {
        let mut row = json!({"id": id, "exch_order_id": format!("13{id}"),
            "name": "NIFTY 29 DEC 24500 CE", "security_id": "43210", "exchange": "NSE",
            "segment": "DERIVATIVE", "product": "INTRADAY", "order_type": "LIMIT",
            "validity": "DAY", "requested_qty": 65, "traded_price": "",
            "created_at": "2026-12-29T09:31:00+05:30"});
        let more = more.as_object().expect("fields").clone();
        row.as_object_mut().expect("row").extend(more);
        row
    };
    will(
        "/order-book",
        json!([
            order(
                "DRV-7",
                json!({"status": "PENDING", "txn_type": "BUY",
                "requested_price": "80", "traded_qty": 0})
            ),
            order(
                "DRV-1",
                json!({"status": "SUCCESS", "txn_type": "SELL",
                "requested_price": "100", "traded_qty": 65})
            ),
        ]),
    );
    will(
        "/trade-book",
        json!([{"fill_id": 9, "exch_order_id": "13DRV-1", "quantity": 65, "price": 100,
            "trade_date": "2026-12-29T09:31:03+05:30", "trade_serial_no": "9",
            "scrip_code": "43210"}]),
    );
    will(
        "/market/quotes/full",
        json!({"NFO_43210": {"live_price": 90}, "NIDX_40000001": {"live_price": 24500}}),
    );
    will("/margin", json!({"total_margin": 150_000}));
    will(
        IND_PLACE,
        json!({"order_id": "DRV-51", "order_status": "INITIATED"}),
    );
    for path in ["/order/modify", "/order/cancel"] {
        will(
            path,
            json!({"order_id": "DRV-7", "order_status": "MODIFIED"}),
        );
    }
}

async fn ind_writing() -> Writing {
    let (dir, ind, clock) = (workspace(), Upstox::new().await, hands());
    ind_trading(&ind);
    let desk = owned(dir.path(), &ind, &clock).await;
    let asked = json!({
        "adapter_id": "indmoney", "account_id": "main", "label": "Main",
        "credentials": {"client_id": "client-1", "mpin": "2468", "totp": "123456"},
    });
    let (status, said) = desk.change("POST", ACCOUNTS, &asked).await;
    assert_eq!(status, 200, "{said}");
    let reads = reads(&desk, &clock);
    written_to("indmoney:main", dir, ind, desk, reads)
}

#[tokio::test(flavor = "multi_thread")]
async fn indmoneys_names_are_asked_for_with_a_sign_in_there() {
    let live = ind_writing().await;
    live.upstox
        .will("/market/instruments source=equity", 200, IND_SHARES);
    live.upstox
        .will("/market/instruments source=fno", 200, IND_CONTRACTS);
    live.upstox
        .will("/market/instruments source=index", 200, IND_INDICES);
    let load = |names: &Arc<LoadedListings>, broker: Broker| {
        let accounts = Arc::clone(&live.desk.accounts);
        tokio::spawn(keep_indmoney_loaded(
            ContractFiles::new("http://127.0.0.1:1").expect("client"),
            format!("{}/market/instruments", live.upstox.base),
            Arc::clone(names),
            Arc::new(hands()),
            move || {
                let accounts = Arc::clone(&accounts);
                async move { accounts.session_at(broker).await }
            },
        ))
    };
    let at = Clock::now(&hands());
    let none = Arc::new(LoadedListings::new());
    let idle = load(&none, Broker::Groww);
    let names = Arc::new(LoadedListings::new());
    let loading = load(&names, Broker::IndMoney);
    for _ in 0..200 {
        if names.key("BFO", "SENSEX31DEC26FUT", at).is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let key = names.key("BFO", "SENSEX31DEC26FUT", at);
    assert_eq!(key.as_deref(), Some("BFO_861"));
    assert_eq!(names.key("NFO", CALL, at).as_deref(), Some("NFO_43210"));
    assert_eq!(none.key("NFO", CALL, at), None);
    let sent = live.upstox.sent("/market/instruments");
    assert_eq!(sent.len(), 3);
    assert!(sent.iter().all(|(token, _)| token == "ind-day"));
    idle.abort();
    loading.abort();
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_indmoney_orders_checks_read_the_account_in_flinttrades_names() {
    let live = ind_writing().await;
    let entry = call(Side::Sell, 65);
    let asked = entry.clone();
    let inputs = ask(&live.reads, move |r| {
        r.safety_inputs("indmoney:main", &asked)
    })
    .await;
    let inputs = inputs.expect("inputs");
    let held: Vec<_> = inputs
        .positions
        .iter()
        .map(|p| (p.symbol.as_str(), p.product.as_str(), p.quantity.as_str()))
        .collect();
    assert_eq!(held, [(CALL, "MIS", "-65")]);
    assert_eq!(inputs.ltp, Some(number("90")));
    assert_eq!(inputs.starting_capital, Some(number("120000")));
    assert_eq!(inputs.daily_pnl, Some(number("650")));
    // INDmoney does not say what margin is in use: it is what of the day's
    // money is not free, the profit counted in.
    assert_eq!(inputs.used_margin, number("34650"));
    assert_eq!(inputs.total_balance, number("124650"));
    assert_eq!(
        inputs.fills[0].at.as_offset(),
        datetime!(2026-12-29 09:31:03 +5:30)
    );
    // Its Greeks are not asked for, so they are worked out from prices.
    assert!(
        (inputs.net_delta + 65.0).abs() < 1.0,
        "{}",
        inputs.net_delta
    );
    let resting = ask(&live.reads, |r| r.open_order("indmoney:main", "DRV-7")).await;
    assert_eq!(resting.map(|order| order.symbol), Some(CALL.to_owned()));
    let margin = ask(&live.reads, move |r| {
        r.required_margin("indmoney:main", &entry)
    })
    .await;
    assert_eq!(margin, Some(number("150000")));
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_order_goes_to_indmoney_in_its_own_words() {
    let live = ind_writing().await;
    let written = |path: &str| -> Value {
        let sent = live.upstox.sent(path);
        assert_eq!(sent.len(), 1, "{path}: {sent:?}");
        assert_eq!(sent[0].0, "ind-day");
        serde_json::from_str(&sent[0].1).expect("json")
    };
    let mut order = call(Side::Buy, 65);
    order.price = number("90.05");
    let answer = live.place(order).await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(answer.body["order_id"], "DRV-51");
    assert_eq!(answer.body["message"], "Order sent to INDmoney.");
    assert_eq!(
        written(IND_PLACE),
        json!({"txn_type": "BUY", "exchange": "NSE", "segment": "DERIVATIVE",
            "product": "INTRADAY", "order_type": "LIMIT", "validity": "DAY",
            "security_id": "43210", "qty": 65, "limit_price": 90.05, "is_amo": false})
    );

    let mut to = call(Side::Buy, 65);
    to.price = number("88");
    let mut from = resting();
    from.order_id = "DRV-7".to_owned();
    let answer = live
        .write(person(), false, move |writer, write| {
            writer.modify(write, &from, &to, Some(number("90")))
        })
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(
        written("/order/modify"),
        json!({"order_id": "DRV-7", "segment": "DERIVATIVE", "qty": 65, "limit_price": 88})
    );
    let answer = live
        .write(person(), false, |writer, write| {
            writer.cancel(write, "DRV-7")
        })
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(
        written("/order/cancel"),
        json!({"order_id": "DRV-7", "segment": "DERIVATIVE"})
    );
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn indmoneys_refusal_is_said_in_its_name() {
    let live = ind_writing().await;
    let failure = |kind: &str| {
        json!({"status": "error", "error_type": kind, "message": "RMS: margin of 1234567"})
            .to_string()
    };
    let short = failure("RequestValidationException");
    live.upstox.will(IND_PLACE, 400, &short);
    let refused = live.place(call(Side::Buy, 65)).await;
    let body = refused.body.to_string();
    assert!(body.contains("INDmoney refused it"), "{body}");
    assert!(!body.contains("1234567"));
    assert_eq!(refused.body["order_outcome"], "rejected");

    // Saved there, but how it stands is not known.
    let saved = failure("InternalServerException");
    live.upstox.will(IND_PLACE, 512, &saved);
    let unsure = live.place(call(Side::Buy, 65)).await;
    assert_ne!(
        unsure.body["order_outcome"], "rejected",
        "{:?}",
        unsure.body
    );
    live.desk.stop().await;
}

// ---------------------------------------------- a Live order to Kotak Neo

const KOTAK_PLACE: &str = "/quick/order/rule/ms/place";
const KOTAK_CHANGE: &str = "/quick/order/vr/modify";
const KOTAK_CANCEL: &str = "/quick/order/cancel";

/// The account of [`trading`], at Kotak Neo, with no shares.
fn kotak_trading(kotak: &Upstox) {
    let will = |path, answer: Value| kotak.will(path, 200, &answer.to_string());
    let list = |path, rows: Value| {
        will(path, json!({"stat": "Ok", "stCode": 200, "data": rows}));
    };
    will(
        "/login/1.0/tradeApiLogin",
        json!({"data": {"token": "view", "sid": "view-sid", "status": "success"}}),
    );
    will(
        "/login/1.0/tradeApiValidate",
        json!({"data": {"token": "kotak-day", "sid": "day-sid", "status": "success",
            "baseUrl": kotak.base, "ucc": "AB123"}}),
    );
    will(
        "/quick/user/limits",
        json!({"stat": "Ok", "stCode": 200, "Net": "90000", "MarginUsed": "30000"}),
    );
    will("/portfolio/v1/holdings", json!({"data": []}));
    let call = json!({"exSeg": "nse_fo", "tok": "43210", "trdSym": "NIFTY26DEC24500CE",
        "prod": "MIS"});
    let row = |more: Value| {
        let mut row = call.clone();
        let more = more.as_object().expect("fields").clone();
        row.as_object_mut().expect("row").extend(more);
        row
    };
    list(
        "/quick/user/positions",
        json!([row(
            json!({"cfBuyQty": "0", "cfSellQty": "0", "flBuyQty": "0",
            "flSellQty": "65", "cfBuyAmt": "0", "cfSellAmt": "0", "buyAmt": "0",
            "sellAmt": "6500"})
        )]),
    );
    let order = |id: &str, more: Value| {
        let mut order = row(json!({"nOrdNo": id, "prcTp": "L", "trgPrc": "0", "qty": 65,
            "avgPrc": "0", "vldt": "DAY", "ordGenTp": "NA", "GuiOrdId": "NA"}));
        let more = more.as_object().expect("fields").clone();
        order.as_object_mut().expect("row").extend(more);
        order
    };
    list(
        "/quick/user/orders",
        json!([
            order(
                "7",
                json!({"trnsTp": "B", "ordSt": "open", "prc": "80", "fldQty": 0})
            ),
            order(
                "1",
                json!({"trnsTp": "S", "ordSt": "complete", "prc": "100", "fldQty": 65})
            ),
        ]),
    );
    list(
        "/quick/user/trades",
        json!([row(
            json!({"nOrdNo": "1", "flId": "9", "trnsTp": "S", "fldQty": 65,
            "avgPrc": "100", "exTm": "29-Dec-2026 09:31:03"})
        )]),
    );
    let quote = |token: &str, segment: &str, last: &str| json!({"exchange_token": token, "exchange": segment, "ltp": last, "change": "0"});
    let (option, index) = (
        quote("43210", "nse_fo", "90"),
        quote("Nifty 50", "nse_cm", "24500"),
    );
    will(
        "/script-details/1.0/quotes/neosymbol/nse_fo%7C43210/all",
        json!([option]),
    );
    will(
        "/script-details/1.0/quotes/neosymbol/nse_cm%7CNifty%2050,nse_fo%7C43210/all",
        json!([index, option]),
    );
    will(
        "/quick/user/check-margin",
        json!({"stat": "Ok", "stCode": 200, "ordMrgn": "150000"}),
    );
    let done = |id: &str| json!({"stat": "Ok", "nOrdNo": id, "stCode": 200});
    will(KOTAK_PLACE, done("51"));
    will(KOTAK_CHANGE, done("7"));
    will(KOTAK_CANCEL, done("7"));
}

async fn kotak_writing() -> Writing {
    let (dir, kotak, clock) = (workspace(), Upstox::new().await, hands());
    kotak_trading(&kotak);
    // Where Flask runs, the app leaves this sign-in to it.
    let account = Arc::new(KotakNeoAccount::new(&kotak.base).expect("client"));
    let desk = owned_with(dir.path(), &kotak, &clock, Some(account)).await;
    let asked = json!({
        "adapter_id": "kotakneo", "account_id": "main", "label": "Main",
        "credentials": {"access_token": "app-key", "mobile_number": "9876543210",
            "ucc": "AB123", "totp": "123456", "mpin": "2468"},
    });
    let (status, said) = desk.change("POST", ACCOUNTS, &asked).await;
    assert_eq!(status, 200, "{said}");
    let reads = reads(&desk, &clock);
    written_to("kotakneo:main", dir, kotak, desk, reads)
}

#[tokio::test(flavor = "multi_thread")]
async fn kotaks_form_is_in_words() {
    let live = kotak_writing().await;
    let (_, list) = live.desk.get("/api/v1/native/brokers").await;
    let kotak = row(&list["data"]["brokers"], "kotakneo");
    assert_eq!(kotak["display_name"], "Kotak Neo");
    let fields = kotak["auth_methods"][0]["fields"]
        .as_array()
        .expect("fields");
    assert_eq!(fields.len(), 4);
    for field in fields {
        assert_ne!(field["label"], field["name"], "a name, not words");
    }

    // The client code names the account, and is not asked for again.
    let login = "/login/1.0/tradeApiLogin";
    let before = live.upstox.sent(login).len();
    let asked = json!({
        "adapter_id": "kotakneo", "account_id": "CD456", "label": "Second",
        "credentials": {"access_token": "app-key", "mobile_number": "9876543210",
            "totp": "123456", "mpin": "2468"},
    });
    live.desk.change("POST", ACCOUNTS, &asked).await;
    let sent = live.upstox.sent(login);
    assert_eq!(sent.len(), before + 1);
    assert!(format!("{:?}", sent[before]).contains("CD456"), "{sent:?}");
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn kotaks_names_are_asked_for_with_a_sign_in_there() {
    let live = kotak_writing().await;
    let files = ["nse_cm-v1", "nse_fo", "bse_cm-v1", "bse_fo"]
        .map(|name| format!("{}/day/{name}.csv", live.upstox.base));
    live.upstox.will(
        "/script-details/1.0/masterscrip/file-paths",
        200,
        &json!({"data": {"filesPaths": files}}).to_string(),
    );
    for path in ["/day/nse_cm-v1.csv", "/day/bse_cm-v1.csv"] {
        live.upstox.will(path, 200, KOTAK_SHARES);
    }
    for path in ["/day/nse_fo.csv", "/day/bse_fo.csv"] {
        live.upstox.will(path, 200, KOTAK_CONTRACTS);
    }
    let load = |names: &Arc<LoadedListings>, broker: Broker| {
        let accounts = Arc::clone(&live.desk.accounts);
        tokio::spawn(keep_kotakneo_loaded(
            ContractFiles::new("http://127.0.0.1:1").expect("client"),
            KotakNeoAccount::new(&live.upstox.base).expect("client"),
            Arc::clone(names),
            Arc::new(hands()),
            move || {
                let accounts = Arc::clone(&accounts);
                async move { accounts.session_at(broker).await }
            },
        ))
    };
    let at = Clock::now(&hands());
    let none = Arc::new(LoadedListings::new());
    let idle = load(&none, Broker::Groww);
    let names = Arc::new(LoadedListings::new());
    let loading = load(&names, Broker::KotakNeo);
    for _ in 0..200 {
        if names.key("BFO", "SENSEX31DEC26FUT", at).is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let key = names.key("BFO", "SENSEX31DEC26FUT", at);
    assert_eq!(key.as_deref(), Some("bse_fo|861"));
    assert_eq!(names.key("NFO", CALL, at).as_deref(), Some("nse_fo|43210"));
    assert_eq!(none.key("NFO", CALL, at), None);
    // The files are public, so the key does not go with them.
    let sent = live.upstox.sent("/day/nse_fo.csv");
    assert_eq!(sent, [(String::new(), String::new())]);
    idle.abort();
    loading.abort();
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kotak_orders_checks_read_the_account_in_flinttrades_names() {
    let live = kotak_writing().await;
    let entry = call(Side::Sell, 65);
    let asked = entry.clone();
    let inputs = ask(&live.reads, move |r| {
        r.safety_inputs("kotakneo:main", &asked)
    })
    .await;
    let inputs = inputs.expect("inputs");
    let held: Vec<_> = inputs
        .positions
        .iter()
        .map(|p| (p.symbol.as_str(), p.product.as_str(), p.quantity.as_str()))
        .collect();
    assert_eq!(held, [(CALL, "MIS", "-65")]);
    assert_eq!(inputs.ltp, Some(number("90")));
    assert_eq!(inputs.total_balance, number("120000"));
    assert_eq!(inputs.daily_pnl, Some(number("650")));
    // Kotak does not say what the day began with: it is what is there now
    // without the day's profit.
    assert_eq!(inputs.starting_capital, Some(number("119350")));
    assert_eq!(
        inputs.fills[0].at.as_offset(),
        datetime!(2026-12-29 09:31:03 +5:30)
    );
    // It gives no Greeks, so they are worked out from prices, the index's by
    // its name.
    assert!(
        (inputs.net_delta + 65.0).abs() < 1.0,
        "{}",
        inputs.net_delta
    );
    let resting = ask(&live.reads, |r| r.open_order("kotakneo:main", "7")).await;
    assert_eq!(resting.map(|order| order.symbol), Some(CALL.to_owned()));
    let margin = ask(&live.reads, move |r| {
        r.required_margin("kotakneo:main", &entry)
    })
    .await;
    assert_eq!(margin, Some(number("150000")));
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_order_goes_to_kotak_in_its_own_words() {
    let live = kotak_writing().await;
    let written = |path: &str| -> Value {
        let sent = live.upstox.sent(path);
        assert_eq!(sent.len(), 1, "{path}: {sent:?}");
        assert_eq!(sent[0].0, "app-key");
        let form = reqwest::Url::parse(&format!("http://x/?{}", sent[0].1)).expect("form");
        let (name, asked) = form.query_pairs().next().expect("a field");
        assert_eq!(name, "jData");
        serde_json::from_str(&asked).expect("json")
    };
    let mut order = call(Side::Buy, 65);
    order.price = number("90.05");
    let answer = live.place(order).await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(answer.body["order_id"], "51");
    assert_eq!(answer.body["message"], "Order sent to Kotak Neo.");
    assert_eq!(
        written(KOTAK_PLACE),
        json!({"am": "NO", "dq": "0", "es": "nse_fo", "mp": "0", "pc": "MIS",
            "pr": "90.05", "pt": "L", "qt": "65", "rt": "DAY", "tp": "0",
            "ts": "NIFTY26DEC24500CE", "tt": "B", "os": "NEOTRADEAPI"})
    );

    let mut to = call(Side::Buy, 65);
    to.price = number("88");
    let mut from = resting();
    from.order_id = "7".to_owned();
    let answer = live
        .write(person(), false, move |writer, write| {
            writer.modify(write, &from, &to, Some(number("90")))
        })
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    // A change names the order alone, not its instrument.
    assert_eq!(
        written(KOTAK_CHANGE),
        json!({"am": "NO", "dq": "0", "mp": "0", "no": "7", "os": "NEOTRADEAPI", "pr": "88",
            "pt": "L", "qt": "65", "tp": "0", "vd": "DAY"})
    );
    let answer = live
        .write(person(), false, |writer, write| writer.cancel(write, "7"))
        .await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(written(KOTAK_CANCEL), json!({"on": "7", "am": "NO"}));
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn kotaks_refusal_is_said_in_its_name() {
    let live = kotak_writing().await;
    let short = r#"{"stat":"Not_Ok","stCode":1009,"errMsg":"RMS: margin of AB123"}"#;
    live.upstox.will(KOTAK_PLACE, 200, short);
    let refused = live.place(call(Side::Buy, 65)).await;
    let body = refused.body.to_string();
    assert!(body.contains("Kotak Neo refused it"), "{body}");
    assert!(!body.contains("AB123"));
    assert_eq!(refused.body["order_outcome"], "rejected");

    live.upstox.will(KOTAK_PLACE, 503, "<html>");
    let unsure = live.place(call(Side::Buy, 65)).await;
    assert_ne!(
        unsure.body["order_outcome"], "rejected",
        "{:?}",
        unsure.body
    );
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn kotaks_address_refusals_are_said_in_words() {
    let live = kotak_writing().await;
    let cases = [
        (
            r#"{"stat":"Not_Ok","stCode":100008,"errMsg":"unauthorized"}"#,
            "registered with it",
        ),
        (
            r#"{"stat":"Not_Ok","stCode":1037,"errMsg":"session ip doesnt match with reqest ip"}"#,
            "changed since you signed in",
        ),
    ];
    for (refusal, said) in cases {
        live.upstox.will(KOTAK_PLACE, 200, refusal);
        let refused = live.place(call(Side::Buy, 65)).await;
        let body = refused.body.to_string();
        assert!(body.contains(said), "{body}");
        assert_eq!(refused.body["order_outcome"], "rejected");
    }
    live.desk.stop().await;
}

// -------------------------------- closing a whole account at each of them

/// Closes the account [`trading`] has at a broker whose order list and
/// positions are empty once the closing order is placed.
async fn closes_whole(live: Writing, place: &'static str, after: &[(&'static str, Value)]) {
    for (path, flat) in after {
        live.upstox.will_after(place, path, &flat.to_string());
    }
    let answer = live
        .write(person(), false, |writer, write| {
            writer.exit_all(&write.reducing(true))
        })
        .await;
    assert_eq!(answer.status, 200, "{place}: {:?}", answer.body);
    assert_eq!(answer.body["complete"], true, "{place}");
    // A list asked for at the same address has none of the units.
    let path = place.split(' ').next().expect("path");
    let mut sent = live.upstox.sent(path);
    sent.retain(|(_, body)| body.contains("65"));
    assert_eq!(sent.len(), 1, "{place}: {sent:?}");
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_dhan_account_closes() {
    let live = dhan_writing().await;
    live.upstox.will(DHAN_ORDERS, 200, "[]");
    let place = "/v2/orders transactionType";
    closes_whole(live, place, &[("/v2/positions", json!([]))]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_groww_account_closes() {
    let live = groww_writing().await;
    let none = groww_says(&json!({"order_list": []}));
    live.upstox.will("/v1/order/list segment=FNO", 200, &none);
    // Not closed until the triggers that wait are known.
    let triggers = groww_says(&json!({"orders": []}));
    live.upstox.will("/v1/order-advance/list", 200, &triggers);
    let flat = json!({"status": "SUCCESS", "payload": {"positions": []}});
    closes_whole(
        live,
        GROWW_PLACE,
        &[("/v1/positions/user segment=FNO", flat)],
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_indmoney_account_closes() {
    let live = ind_writing().await;
    let flat = json!({"status": "success", "data": []});
    live.upstox.will("/order-book", 200, &flat.to_string());
    closes_whole(live, IND_PLACE, &[("/portfolio/positions", flat)]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_kotak_account_closes() {
    let live = kotak_writing().await;
    let flat = json!({"stat": "Ok", "stCode": 200, "data": []});
    live.upstox
        .will("/quick/user/orders", 200, &flat.to_string());
    closes_whole(live, KOTAK_PLACE, &[("/quick/user/positions", flat)]).await;
}

/// One start of the check that compares positions, and its rounds.
struct Looking(Arc<Look>);

impl Looking {
    fn start(dir: &Path, desk: &Desk, clock: &Hands) -> Self {
        Self(Arc::new(Look::new(reads(desk, clock), dir)))
    }

    async fn round(&self) {
        let seen = Arc::clone(&self.0);
        tokio::task::spawn_blocking(move || seen.round())
            .await
            .expect("round");
    }
}

/// The one account's row of the comparison.
async fn compared(desk: &Desk) -> Value {
    let (status, mut told) = desk.get(CHANGES).await;
    assert_eq!(status, 200, "{told}");
    let mut rows = std::mem::take(&mut told["data"]["accounts"]);
    assert_eq!(rows.as_array().map(Vec::len), Some(1), "{rows}");
    rows[0].take()
}

fn carried(token: &str, name: &str, product: &str, quantity: i64) -> Value {
    let exchange = if token.starts_with("NSE_EQ") {
        "NSE"
    } else {
        "NFO"
    };
    json!({
        "exchange": exchange, "instrument_token": token, "product": product,
        "trading_symbol": name, "quantity": quantity, "overnight_quantity": quantity,
        "average_price": 100, "last_price": 90, "multiplier": 1.0
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_says_what_changed_at_the_broker_since_the_last_look() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    trading(&upstox);
    let desk1 = owned(dir.path(), &upstox, &clock).await;
    let looking = Looking::start(dir.path(), &desk1, &clock);
    desk1.sign_in().await;
    let row = compared(&desk1).await;
    assert_eq!(row["state"], "waiting", "nothing was read yet");
    looking.round().await;
    let row = compared(&desk1).await;
    assert_eq!(
        (&row["adapter_id"], &row["account_id"], &row["state"]),
        (&json!("upstox"), &json!("main"), &json!("first_look"))
    );
    assert_eq!((&row["since"], &row["changes"]), (&json!(null), &json!([])));

    // Later in the same run a change is only kept: it is on the desk anyway.
    upstox.will(TRADES_PATH, 200, &data(&json!([])));
    upstox.will(
        POSITIONS_PATH,
        200,
        &data(&json!([carried(
            "NSE_FO|35000",
            "NIFTY 24500 CE 29 DEC 26",
            "D",
            -65
        )])),
    );
    *clock.0.lock().expect("clock") += Duration::minutes(2);
    // The books are read again once they are a second old.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    looking.round().await;
    assert_eq!(compared(&desk1).await["changes"], json!([]));
    let session = desk1.session.clone();
    drop(looking);
    desk1.stop().await;

    // While FlintTrade was shut, half the shares went and the call grew.
    let half = json!([{"isin": "INE002A01018", "exchange": "NSE", "quantity": 5,
        "instrument_token": "NSE_EQ|INE002A01018", "trading_symbol": "RELIANCE",
        "t1_quantity": 0, "average_price": 2400, "product": "D"}]);
    upstox.will(HOLDINGS_PATH, 200, &data(&half));
    upstox.will(
        POSITIONS_PATH,
        200,
        &data(&json!([carried(
            "NSE_FO|35000",
            "NIFTY 24500 CE 29 DEC 26",
            "D",
            -130
        )])),
    );
    *clock.0.lock().expect("clock") += Duration::hours(1);
    let mut desk2 = desk(dir.path(), &upstox, &clock).await;
    desk2.session = session;
    let looking = Looking::start(dir.path(), &desk2, &clock);
    // One book missing: nothing is compared, and nothing is forgotten.
    upstox.will(HOLDINGS_PATH, 500, "{}");
    looking.round().await;
    assert_eq!(compared(&desk2).await["state"], "waiting");
    upstox.will(HOLDINGS_PATH, 200, &data(&half));
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    looking.round().await;
    let row = compared(&desk2).await;
    assert_eq!(row["state"], "compared");
    assert_eq!(row["since"], "2026-12-29T10:02:00+05:30");
    assert_eq!(row["checked_at"], "2026-12-29T11:02:00+05:30");
    assert_eq!(
        row["changes"],
        json!([
            {"symbol": "RELIANCE", "exchange": "NSE", "product": "CNC", "was": "10", "now": "5"},
            {"symbol": CALL, "exchange": "NFO", "product": "NRML", "was": "-65", "now": "-130"},
        ])
    );

    // Taking the account away takes what it held with it.
    let (status, gone) = desk2.change("DELETE", MAIN, &json!({})).await;
    assert_eq!(status, 200, "{gone}");
    let kept = LiveAttemptsDb::open(&dir.path().join(live_attempts::DB_NAME)).expect("open");
    assert_eq!(kept.seen("upstox:main").expect("read"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_ended_by_itself_is_not_called_a_change() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    trading(&upstox);
    let desk = owned(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    // An intraday short, and an option carried to its last day.
    upstox.will(TRADES_PATH, 200, &data(&json!([])));
    let both = json!([
        carried("NSE_FO|35000", "NIFTY 24500 CE 29 DEC 26", "D", 65),
        carried("NSE_EQ|INE009A01021", "INFY", "I", -10),
    ]);
    upstox.will(POSITIONS_PATH, 200, &data(&both));
    Looking::start(dir.path(), &desk, &clock).round().await;
    assert_eq!(compared(&desk).await["state"], "first_look");

    upstox.will(POSITIONS_PATH, 200, &data(&json!([])));
    *clock.0.lock().expect("clock") += Duration::days(1);
    upstox.will_sign_in("AB1234", "tok-two");
    desk.sign_in().await;
    Looking::start(dir.path(), &desk, &clock).round().await;
    let row = compared(&desk).await;
    assert_eq!(
        (&row["state"], &row["changes"]),
        (&json!("compared"), &json!([]))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_changes_are_for_a_signed_in_owner_only() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    let mut desk = owned(dir.path(), &upstox, &clock).await;
    let (status, told) = desk.get(CHANGES).await;
    assert_eq!((status, &told["data"]["accounts"]), (200, &json!([])));
    desk.session = "nobody".to_owned();
    let (status, _) = desk.get(CHANGES).await;
    assert_eq!(status, 401);
    assert!(!desk.flask_saw(CHANGES));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_persons_account_or_a_record_that_does_not_read_compares_nothing() {
    let (dir, upstox, clock) = (workspace(), Upstox::new().await, hands());
    trading(&upstox);
    let desk = owned(dir.path(), &upstox, &clock).await;
    desk.sign_in().await;
    let path = dir.path().join(live_attempts::DB_NAME);
    let db = LiveAttemptsDb::open(&path).expect("open");
    let other = json!({"by": "someone else", "at": "2026-12-28T15:00:00+05:30", "held": []});
    for (held, state) in [
        (other.to_string(), "first_look"),
        ("{".to_owned(), "unreadable"),
    ] {
        db.keep_seen("upstox:main", Some(&held)).expect("kept");
        // As at a new sign-in.
        upstox.will_sign_in("AB1234", "tok-two");
        desk.sign_in().await;
        Looking::start(dir.path(), &desk, &clock).round().await;
        let row = compared(&desk).await;
        assert_eq!(
            (&row["state"], &row["changes"]),
            (&json!(state), &json!([]))
        );
        let kept = db.seen("upstox:main").expect("read").expect("kept");
        assert!(kept.contains("RELIANCE"), "the next start has this look");
        assert!(!kept.contains("AB1234"), "no broker user in the clear");
    }
}

/// A share as it is asked for in an approval.
fn to_sell(isin: &str, quantity: i64) -> Value {
    json!({"shares": [{"isin": isin, "quantity": quantity}]})
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_approves_selling_shares_on_the_depositorys_page() {
    const AT: &str = "/api/v1/native/accounts/dhan/main/approval";
    let mut live = dhan_writing().await;
    let one = json!({"isin": "INE001A01036", "totalQty": "10", "aprvdQty": "4"});
    live.upstox
        .will("/v2/edis/inquire/ALL", 200, &one.to_string());
    let (status, told) = live.desk.get(AT).await;
    assert_eq!(status, 200, "{told}");
    let share = json!({"isin": "INE001A01036", "held": "10", "approved": "4"});
    assert_eq!(
        told["data"],
        json!({"needed": null, "way": "page", "pin": true,
            "shares": {"rows": [share], "unread": []}})
    );

    live.upstox.will("/v2/edis/tpin", 202, "");
    let none = json!({});
    let (status, sent) = (live.desk)
        .send("POST", &format!("{AT}/pin"), &[], &none)
        .await;
    assert_eq!((status, &sent["data"]["sent"]), (200, &json!(true)));

    let form = "<form action=\"https://edis.example/\"></form>";
    let answer = json!({"edisFormHtml": form}).to_string();
    live.upstox.will("/v2/edis/bulkform", 200, &answer);
    let page = format!("{AT}/page");
    for wrong in [
        json!({"shares": []}),
        to_sell("INE001A01036", 0),
        to_sell("INE001A01036", -1),
        to_sell("ine001a01036", 1),
        to_sell("INE001", 1),
    ] {
        let (status, _) = live.desk.send("POST", &page, &[], &wrong).await;
        assert_eq!(status, 400, "{wrong}");
    }
    assert!(live.upstox.sent("/v2/edis/bulkform").is_empty());
    let asked = to_sell("INE001A01036", 3);
    let (status, told) = live.desk.send("POST", &page, &[], &asked).await;
    assert_eq!(status, 200, "{told}");

    // The person's browser opens it with no session of FlintTrade's.
    let path = told["data"]["url"].as_str().expect("url").to_owned();
    let address = format!("http://{}{path}", live.desk.addr);
    let browser = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("client");
    let shown = browser.get(&address).send().await.expect("page");
    assert_eq!(shown.status(), 200);
    let header = |name: &str| shown.headers()[name].to_str().expect("text").to_owned();
    let policy = header("content-security-policy");
    assert!(policy.starts_with("sandbox "), "{policy}");
    assert!(!policy.contains("allow-same-origin"), "{policy}");
    assert_eq!(header("cache-control"), "no-store");
    assert_eq!(shown.text().await.expect("text"), form);
    let wrong = format!("http://{}{path}0", live.desk.addr);
    let shown = browser.get(&wrong).send().await.expect("answer");
    assert_eq!(shown.status(), 404);

    let session = std::mem::replace(&mut live.desk.session, "nobody".to_owned());
    for (method, path) in [
        ("GET", AT.to_owned()),
        ("POST", page),
        ("POST", format!("{AT}/pin")),
    ] {
        let (status, _) = live.desk.send(method, &path, &[], &asked).await;
        assert_eq!(status, 401, "{path}");
    }
    live.desk.session = session;
    assert_eq!(live.upstox.sent("/v2/edis/tpin").len(), 1);
    live.upstox.will("/v2/edis/inquire/ALL", 500, "{}");
    let (status, told) = live.desk.get(AT).await;
    assert_eq!(
        (status, &told["error"]),
        (409, &json!("account_approval_unavailable"))
    );
}

/// What the checks of a new order read at Delta: the money and the marks the
/// day began with, the contract and the account's leverage.
async fn delta_checked() -> Writing {
    let live = delta_writing().await;
    let said = |result: Value| {
        json!({"success": true, "result": result, "meta": {"after": null}}).to_string()
    };
    let will = |path, result| live.upstox.will(path, 200, &said(result));
    let wallet = json!({"asset_id": 3, "asset_symbol": "USD", "user_id": 42, "balance": "1200",
        "available_balance": "1000", "blocked_margin": "200"});
    will("/v2/wallet/balances", json!([wallet]));
    let earlier = json!([{"id": 1, "amount": "1200", "balance": "1200",
        "created_at": "2026-12-01T04:00:00Z"}]);
    will("/v2/wallet/transactions end_time", earlier);
    will("/v2/wallet/transactions start_time", json!([]));
    let contract = |id: u64, kind: &str| {
        json!({"id": id, "contract_type": kind, "notional_type": "vanilla",
            "contract_value": "0.001", "initial_margin": "0.5",
            "initial_margin_scaling_factor": "0", "quoting_asset": {"symbol": "USD"},
            "settling_asset": {"symbol": "USD"}})
    };
    let coin = contract(27, "perpetual_futures");
    will("/v2/products/BTCUSD", coin.clone());
    will(
        "/v2/products/C-BTC-90000-310127",
        contract(31, "call_options"),
    );
    for path in [
        "/v2/products/27/orders/leverage",
        "/v2/products/31/orders/leverage",
    ] {
        will(path, json!({"leverage": 10, "order_margin": "0"}));
    }
    will(
        "/v2/tickers/BTCUSD",
        json!({"close": 90000, "mark_price": "90000"}),
    );
    will(
        "/v2/tickers/C-BTC-90000-310127",
        json!({"close": 1000, "mark_price": "1000", "spot_price": "90000",
            "greeks": {"delta": "0.5", "vega": "60"}}),
    );
    will(
        "/v2/history/candles",
        json!([{"time": 1_798_482_600, "open": "89000"}]),
    );
    // Long ten contracts since yesterday: 10 dollars up at 90,000.
    will(
        "/v2/positions/margined",
        json!([{"product_symbol": "BTCUSD", "size": 10, "entry_price": "88000",
            "mark_price": "90000", "product": coin}]),
    );
    live
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_order_at_deltas_checks_are_in_its_own_money() {
    let live = delta_checked().await;
    let order = coins(Side::Buy);
    let asked = order.clone();
    let inputs = ask(&live.reads, move |r| {
        r.safety_inputs("deltaexchange:coins", &asked)
    })
    .await
    .expect("inputs");
    assert!(!inputs.rupees);
    assert_eq!(inputs.ltp, Some(number("90000")));
    assert_eq!(inputs.starting_capital, Some(number("1200")));
    assert_eq!(inputs.daily_pnl, Some(number("10")));
    assert_eq!(inputs.used_margin, number("200"));
    assert_eq!(inputs.total_balance, number("1200"));
    // Ten contracts of a thousandth of a coin, a tenth of it put up.
    let margin = ask(&live.reads, move |r| {
        r.required_margin("deltaexchange:coins", &order)
    })
    .await;
    assert_eq!(margin, Some(number("90")));
    // Another exchange's contract is not one of its.
    let other = call(Side::Buy, 65);
    let margin = ask(&live.reads, move |r| {
        r.required_margin("deltaexchange:coins", &other)
    })
    .await;
    assert_eq!(margin, None);

    // An option counts its Greeks.
    let mut option = coins(Side::Sell);
    option.symbol = "C-BTC-90000-310127".to_owned();
    let inputs = ask(&live.reads, move |r| {
        r.safety_inputs("deltaexchange:coins", &option)
    })
    .await
    .expect("inputs");
    assert!((inputs.net_delta + 5.0).abs() < 1e-9, "{inputs:?}");
    assert!((inputs.net_vega + 600.0).abs() < 1e-9, "{inputs:?}");
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_order_goes_from_the_route_to_delta_within_the_limits() {
    let live = delta_checked().await;
    let mut services = Services::new(Box::new(hands()));
    services.verifier = Box::new(OwnerInLive);
    services.market = Box::new(market());
    services.contracts = Box::new(listings());
    services.live = Box::new(Arc::clone(&live.reads));
    services.journal = Some(EmergencyJournal::new(live.dir.path()));
    services.live_orders = Box::new(Arc::clone(&live.writer));
    let engine = Arc::new(Engine::new(services, PracticeConfig::default()).expect("engine"));
    let buy = |quantity: i64, price: &str| {
        json!({"broker": "deltaexchange", "account_id": "coins", "symbol": "BTCUSD",
            "exchange": "CRYPTO", "action": "BUY", "quantity": quantity, "product": "NRML",
            "pricetype": "LIMIT", "price": price})
    };
    // 100 contracts put up 900 of the 1,200 dollars.
    let large = order(&engine, "place", &buy(100, "90000")).await;
    assert_eq!(large.code(), "margin_at_limit", "{:?}", large.body);
    let far = order(&engine, "place", &buy(10, "95000")).await;
    assert_eq!(far.code(), "price_outside_band", "{:?}", far.body);
    let written = || {
        let sent = live.upstox.sent(DELTA_ORDERS);
        let bodies = sent.iter().filter(|(_, body)| body.starts_with('{'));
        bodies.count()
    };
    assert_eq!(written(), 0);
    let taken = json!({"success": true, "result": {"id": 51}}).to_string();
    live.upstox.will("/v2/orders product_symbol", 200, &taken);
    let placed = order(&engine, "place", &buy(10, "90100")).await;
    assert_eq!(placed.status, 200, "{:?}", placed.body);
    assert_eq!(placed.body["order_id"], "51");
    assert_eq!(written(), 1);
    live.desk.stop().await;
}

const NEWS_PATH: &str = "/v2/feed/portfolio-stream-feed/authorize";

/// Where Upstox says that an order changed.
async fn news_from(upstox: &Upstox) -> TcpListener {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let at = format!("ws://{}", listener.local_addr().expect("addr"));
    let answer = data(&json!({"authorized_redirect_uri": at}));
    upstox.will(NEWS_PATH, 200, &answer);
    listener
}

async fn within<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(std::time::Duration::from_secs(10), work)
        .await
        .expect("in time")
}

async fn listened_to(listener: &TcpListener) -> WebSocketStream<TcpStream> {
    let (stream, _) = within(listener.accept()).await.expect("accept");
    tokio_tungstenite::accept_async(stream)
        .await
        .expect("handshake")
}

#[tokio::test(flavor = "multi_thread")]
async fn word_of_a_fill_has_the_account_looked_at_before_its_turn() {
    let live = writing().await;
    let kept = keeping(&live);
    shares(&live, 10, &[], "GTT-1");
    let answer = live.leave(&kept, under_shares()).await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    shares(&live, 10, &[("GTT-1", 10)], "GTT-2");

    let upstox = news_from(&live.upstox).await;
    let (woken, mut wakes) = tokio::sync::mpsc::unbounded_channel();
    let listening = tokio::spawn(news::run(
        OrderListener::new(Arc::clone(&live.reads)),
        Arc::clone(&kept),
        move || {
            let _ = woken.send(());
        },
    ));
    let mut socket = listened_to(&upstox).await;
    // Something may have changed while nobody listened.
    within(wakes.recv()).await.expect("woken");

    let looks = || live.upstox.sent(HOLDINGS_PATH).len();
    hold(&kept, &[0]).await;
    let before = looks();
    hold(&kept, &[3]).await;
    assert_eq!(looks(), before, "not its turn");
    for _ in 0..3 {
        let said = Message::text(r#"{"update_type":"order","status":"complete"}"#);
        socket.send(said).await.expect("said");
    }
    within(wakes.recv()).await.expect("woken");
    hold(&kept, &[6]).await;
    assert_eq!(looks(), before + 1);
    tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
    assert!(wakes.try_recv().is_err(), "once for the three");
    listening.abort();
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_ended_is_listened_to_no_longer_and_the_next_one_is() {
    let live = writing().await;
    let upstox = news_from(&live.upstox).await;
    let listener = Arc::new(OrderListener::new(Arc::clone(&live.reads)));
    let follow = || {
        let listener = Arc::clone(&listener);
        async { tokio::task::spawn_blocking(move || listener.follow()).await }
    };
    follow().await.expect("followed");
    let mut socket = listened_to(&upstox).await;
    let rang = within(listener.heard()).await;
    assert_eq!(rang, [AccountRef::parse("upstox/main").expect("account")]);
    follow().await.expect("followed");
    assert_eq!(live.upstox.sent(NEWS_PATH).len(), 1, "one is enough");

    let (account, session) = live.desk.accounts.signed_in().remove(0);
    live.desk.accounts.ended(&account, &session);
    follow().await.expect("followed");
    within(async { while let Some(Ok(_)) = socket.next().await {} }).await;

    live.desk.sign_in().await;
    follow().await.expect("followed");
    let _socket = listened_to(&upstox).await;
    assert_eq!(live.upstox.sent(NEWS_PATH).len(), 2);
    live.desk.stop().await;
}

// ------------------------------------------- the broker's own daily loss exit

const LOSS_EXIT: &str = "/v2/pnlExit";

/// What Dhan has set: this loss and profit, or nothing.
fn dhan_has(loss: Option<&str>, profit: &str) -> String {
    match loss {
        Some(loss) => json!({"pnlExitStatus": "ACTIVE", "loss": loss, "profit": profit}),
        None => json!({"pnlExitStatus": "INACTIVE"}),
    }
    .to_string()
}

impl Writing {
    async fn loss_exit(&self, kept: &Keeping, on: Option<bool>) -> EngineResponse {
        self.through(kept, move |kept, write| kept.loss_exit(write, on))
            .await
    }

    /// The losses Dhan was sent.
    fn losses(&self) -> Vec<Value> {
        self.upstox
            .sent(LOSS_EXIT)
            .iter()
            .filter(|(_, body)| !body.is_empty())
            .map(|(_, body)| {
                serde_json::from_str::<Value>(body).expect("json")["lossValue"].clone()
            })
            .collect()
    }
}

/// Dhan with nothing set, taking a loss of 12,500 and showing it from then on.
async fn dhan_with_a_limit() -> (Writing, Keeping, Arc<LiveDesk>, Arc<Mutex<LossWatch>>) {
    let live = dhan_writing().await;
    let kept = keeping(&live);
    let desk = live.watched().await;
    live.limit(10_000);
    live.upstox.will(LOSS_EXIT, 200, &dhan_has(None, "0"));
    live.upstox.will(
        "/v2/pnlExit lossValue",
        200,
        r#"{"pnlExitStatus":"ACTIVE","message":"set"}"#,
    );
    live.upstox.will_after(
        "/v2/pnlExit lossValue",
        LOSS_EXIT,
        &dhan_has(Some("12500.0"), "0.0"),
    );
    (live, kept, desk, Arc::default())
}

#[tokio::test(flavor = "multi_thread")]
async fn dhans_own_loss_exit_is_set_once_a_quarter_beyond_the_limit_and_ended() {
    let (live, kept, desk, watch) = dhan_with_a_limit().await;
    // Nobody asked for it.
    assert!(round(&watch, &desk, 0).await.is_empty());
    assert!(live.upstox.sent(LOSS_EXIT).is_empty());

    let answer = live.loss_exit(&kept, Some(true)).await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(answer.body["asked_for"], true);
    assert_eq!(answer.body["at_broker"], Value::Null);
    round(&watch, &desk, 30).await;
    round(&watch, &desk, 60).await;
    assert_eq!(live.losses(), [json!(12_500)]);
    let told = live.loss_exit(&kept, None).await.body;
    assert_eq!(
        told["at_broker"],
        json!({"loss": "12500.0", "profit": null, "set_here": true}),
        "{told}"
    );
    assert_eq!(told["waiting_for"], Value::Null);

    // It fired, or the person ended it there: not set again today.
    live.upstox.will(LOSS_EXIT, 200, &dhan_has(None, "0"));
    round(&watch, &desk, 90).await;
    assert_eq!(live.losses().len(), 1);

    // A changed limit is sent, and what is ended is seen to be off.
    live.upstox
        .will(LOSS_EXIT, 200, &dhan_has(Some("12500"), "0"));
    live.upstox.will_after(
        "/v2/pnlExit lossValue",
        LOSS_EXIT,
        &dhan_has(Some("25000"), "0"),
    );
    live.limit(20_000);
    round(&watch, &desk, 120).await;
    assert_eq!(live.losses(), [json!(12_500), json!(25_000)]);
    live.upstox.will("/v2/pnlExit DELETE", 500, "{}");
    let answer = live.loss_exit(&kept, Some(false)).await;
    assert_eq!(answer.code(), "loss_exit_not_ended", "{:?}", answer.body);
    assert_eq!(
        live.loss_exit(&kept, None).await.body["at_broker"]["set_here"],
        true
    );
    live.upstox
        .will("/v2/pnlExit DELETE", 200, r#"{"pnlExitStatus":"DISABLED"}"#);
    live.upstox
        .will_after("/v2/pnlExit DELETE", LOSS_EXIT, &dhan_has(None, "0"));
    let answer = live.loss_exit(&kept, Some(false)).await;
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    assert_eq!(answer.body["asked_for"], false);
    round(&watch, &desk, 150).await;
    assert_eq!(live.losses().len(), 2);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_loss_exit_the_person_set_at_dhan_is_never_replaced_or_ended() {
    let (live, kept, desk, watch) = dhan_with_a_limit().await;
    // Theirs, though the loss is what FlintTrade would set.
    for (loss, profit) in [("5000", "0"), ("12500", "3000")] {
        live.upstox
            .will(LOSS_EXIT, 200, &dhan_has(Some(loss), profit));
        assert_eq!(live.loss_exit(&kept, Some(true)).await.status, 200);
        round(&watch, &desk, 30).await;
        let told = live.loss_exit(&kept, None).await.body;
        assert_eq!(told["waiting_for"], "set_elsewhere", "{told}");
        assert_eq!(told["at_broker"]["set_here"], false);
        assert_eq!(live.loss_exit(&kept, Some(false)).await.status, 200);
    }
    // What cannot be read is not guessed.
    live.upstox.will(LOSS_EXIT, 500, "{}");
    live.loss_exit(&kept, Some(true)).await;
    round(&watch, &desk, 60).await;
    let told = live.loss_exit(&kept, None).await.body;
    assert_eq!(
        (&told["read"], &told["waiting_for"]),
        (&json!(false), &json!("not_read"))
    );
    assert!(live.losses().is_empty());
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_answer_does_not_make_it_the_persons_and_a_limit_switched_off_ends_it() {
    let (live, kept, desk, watch) = dhan_with_a_limit().await;
    // It arrives, but its answer does not.
    live.upstox.will("/v2/pnlExit lossValue", 500, "{}");
    live.upstox.will_after(
        "/v2/pnlExit lossValue",
        LOSS_EXIT,
        &dhan_has(Some("12500"), "0"),
    );
    live.loss_exit(&kept, Some(true)).await;
    round(&watch, &desk, 30).await;
    round(&watch, &desk, 60).await;
    assert_eq!(live.losses(), [json!(12_500)]);
    let told = live.loss_exit(&kept, None).await.body;
    assert_eq!(told["at_broker"]["set_here"], true, "{told}");

    live.upstox
        .will("/v2/pnlExit DELETE", 200, r#"{"pnlExitStatus":"DISABLED"}"#);
    live.upstox
        .will_after("/v2/pnlExit DELETE", LOSS_EXIT, &dhan_has(None, "0"));
    live.limit(0);
    round(&watch, &desk, 90).await;
    let told = live.loss_exit(&kept, None).await.body;
    assert_eq!(told["waiting_for"], "limit_off", "{told}");
    assert_eq!(told["at_broker"], Value::Null);
    assert_eq!(told["asked_for"], true);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broker_with_no_loss_exit_says_so() {
    let live = writing().await;
    let kept = keeping(&live);
    let answer = live.loss_exit(&kept, Some(true)).await;
    assert_eq!(answer.code(), "loss_exit_unsupported");
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dhans_loss_exit_is_not_set_at_a_loss_it_counts_already() {
    let (live, kept, desk, watch) = dhan_with_a_limit().await;
    live.loss_exit(&kept, Some(true)).await;
    let row = |id: &str, segment: &str, product: &str, more: Value| {
        let mut row = json!({"dhanClientId": "1000000001", "tradingSymbol": id,
            "securityId": id, "exchangeSegment": segment, "productType": product,
            "costPrice": 0, "realizedProfit": 0, "unrealizedProfit": 0,
            "rbiReferenceRate": 1, "multiplier": 1, "carryForwardBuyQty": 0,
            "carryForwardSellQty": 0, "crossCurrency": false});
        let more = more.as_object().expect("fields").clone();
        row.as_object_mut().expect("row").extend(more);
        row
    };
    // Down 13,000 on the call and up 10,000 on shares bought today: inside
    // FlintTrade's limit, but Dhan does not count the shares.
    let short = json!({"positionType": "SHORT", "buyAvg": 0, "buyQty": 0, "sellAvg": 100,
        "sellQty": 65, "netQty": -65, "dayBuyQty": 0, "daySellQty": 65});
    let shares = json!({"positionType": "LONG", "buyAvg": 2400, "buyQty": 100, "sellAvg": 0,
        "sellQty": 0, "netQty": 100, "dayBuyQty": 100, "daySellQty": 0});
    let rows = json!([
        row("43210", "NSE_FNO", "INTRADAY", short),
        row("2885", "NSE_EQ", "CNC", shares),
    ]);
    live.upstox.will("/v2/positions", 200, &rows.to_string());
    let fill = |id: &str, segment: &str, product: &str, side: &str, units: i64, price: i64| {
        json!({"dhanClientId": "1000000001", "tradingSymbol": id, "securityId": id,
            "exchangeSegment": segment, "productType": product, "orderId": id,
            "exchangeTradeId": id, "transactionType": side, "tradedQuantity": units,
            "tradedPrice": price, "exchangeTime": "2026-12-29 09:31:03"})
    };
    let fills = json!([
        fill("43210", "NSE_FNO", "INTRADAY", "SELL", 65, 100),
        fill("2885", "NSE_EQ", "CNC", "BUY", 100, 2400),
    ]);
    live.upstox.will("/v2/trades", 200, &fills.to_string());
    let prices = |call: i64| {
        json!({"status": "success", "data": {"NSE_FNO": {"43210": {"last_price": call}},
            "NSE_EQ": {"2885": {"last_price": 2500}},
            "IDX_I": {"13": {"last_price": 24500}}}})
        .to_string()
    };
    live.upstox.will("/v2/marketfeed/ltp", 200, &prices(300));
    assert!(round(&watch, &desk, 0).await.is_empty());
    let told = live.loss_exit(&kept, None).await.body;
    assert_eq!(told["waiting_for"], "loss_beyond", "{told}");
    assert!(live.losses().is_empty());

    // Down 3,900 on the call.
    live.upstox.will("/v2/marketfeed/ltp", 200, &prices(160));
    round(&watch, &desk, 30).await;
    assert_eq!(live.losses(), [json!(12_500)]);
    live.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_baskets_margin_is_read_with_its_hedge_counted() {
    const AT: &str = "/api/v1/native/accounts/dhan/main/basket-margin";
    const ASKED: &str = "/v2/margincalculator/multi";
    let mut live = dhan_writing().await;
    let answer = json!({"clientId": "1000000001", "totalMargin": 42000.25});
    live.upstox.will(ASKED, 200, &answer.to_string());
    let order = |exchange: &str, symbol: &str, quantity: i64| {
        json!({"exchange": exchange, "symbol": symbol, "action": "SELL", "product": "NRML",
            "order_type": "LIMIT", "price": "120.05", "quantity": quantity})
    };
    let call = || order("NFO", CALL, 65);
    let mut share = order("NSE", "RELIANCE", 1);
    share["product"] = json!("CNC");
    share["order_type"] = json!("MARKET");
    let basket = json!({"orders": [call(), share]});
    let (status, told) = live.desk.send("POST", AT, &[], &basket).await;
    assert_eq!(status, 200, "{told}");
    assert_eq!(told["data"], json!({"together": "42000.25", "apart": null}));
    let sent: Value = serde_json::from_str(&live.upstox.sent(ASKED)[0].1).expect("json");
    let legs = sent["scripList"].as_array().expect("legs");
    assert_eq!(legs.len(), 2);
    assert_eq!(legs[0]["securityId"], "43210");
    assert_eq!(legs[0]["price"], json!(120.05));
    assert!(legs[1].get("price").is_none(), "at the market");

    let many = vec![call(); 11];
    for (body, status, code, reason) in [
        (json!({}), 400, "basket_invalid", None),
        (json!({"orders": []}), 400, "basket_invalid", None),
        (json!({"orders": [7]}), 400, "basket_invalid", None),
        (
            json!({"orders": [order("NFO", CALL, 0)]}),
            400,
            "basket_invalid",
            None,
        ),
        (
            json!({"orders": many}),
            409,
            "basket_margin_unavailable",
            Some("too_many_orders"),
        ),
        (
            json!({"orders": [order("NFO", "NIFTY29DEC2699999CE", 65)]}),
            409,
            "basket_margin_unavailable",
            Some("contract_unknown"),
        ),
        (
            json!({"orders": [order("MCX", "GOLD05FEB27FUT", 1)]}),
            409,
            "basket_margin_unavailable",
            Some("quantity_unit_unproven"),
        ),
    ] {
        let (answered, told) = live.desk.send("POST", AT, &[], &body).await;
        assert_eq!((answered, &told["error"]), (status, &json!(code)), "{told}");
        assert_eq!(told["reason"].as_str(), reason, "{told}");
    }
    assert_eq!(live.upstox.sent(ASKED).len(), 1, "none of those was asked");

    live.upstox.will(ASKED, 200, "{}");
    let (status, told) = live.desk.send("POST", AT, &[], &basket).await;
    assert_eq!((status, &told["reason"]), (409, &json!("unreadable")));

    live.desk.session = "nobody".to_owned();
    let (status, _) = live.desk.send("POST", AT, &[], &basket).await;
    assert_eq!(status, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_upstox_lent_on_funded_shares_is_worked_out() {
    const AT: &str = "/api/v1/native/accounts/upstox/main/mtf-loans";
    let mut live = writing().await;
    let share = |quantity: i64, price: Value| {
        json!({"exchange": "NSE", "instrument_token": "NSE_EQ|INE002A01018", "product": "MTF",
            "trading_symbol": "RELIANCE", "quantity": quantity, "average_price": price})
    };
    live.upstox.will(POSITIONS_PATH, 200, &data(&json!([])));
    let (status, told) = live.desk.get(AT).await;
    assert_eq!(status, 200, "{told}");
    assert_eq!(told["data"]["loan"], "0");
    assert_eq!(told["data"]["interest_a_day"], "0");
    assert_eq!(told["data"]["positions"], json!([]));

    let held = json!([share(40, json!(2500)), share(0, json!(2500))]);
    live.upstox.will(MTF_PATH, 200, &data(&held));
    let margin = json!({"required_margin": 25000.5, "final_margin": 25000.5});
    live.upstox.will(MARGIN_PATH, 200, &data(&margin));
    let (status, told) = live.desk.get(AT).await;
    assert_eq!(status, 200, "{told}");
    let read = &told["data"];
    assert_eq!(read["estimate"], true);
    assert_eq!(read["positions"].as_array().map(Vec::len), Some(1));
    for figures in [read, &read["positions"][0]] {
        assert_eq!(figures["value"], "100000", "{told}");
        assert_eq!(figures["own"], "25000.5");
        assert_eq!(figures["loan"], "74999.5");
    }
    assert_eq!(read["positions"][0]["symbol"], "RELIANCE");
    assert_eq!(read["positions"][0]["reason"], Value::Null);
    // Two parts of 40,000, the second begun.
    assert_eq!(read["interest_a_day"], "40");
    let page = "https://upstox.com/brokerage-charges/";
    assert_eq!(
        read["rate"],
        json!({"source": page, "read_on": "2026-12-30"})
    );
    let sent = live.upstox.sent(MARGIN_PATH);
    assert!(sent[0].1.contains(r#""product":"MTF""#), "{}", sent[0].1);

    // One the broker gives no price for leaves the whole account unknown.
    let held = json!([share(40, json!(2500)), share(5, Value::Null)]);
    live.upstox.will(MTF_PATH, 200, &data(&held));
    let (_, told) = live.desk.get(AT).await;
    let read = &told["data"];
    assert_eq!(read["positions"][0]["loan"], "74999.5");
    assert_eq!(read["positions"][1]["loan"], Value::Null);
    assert_eq!(read["positions"][1]["reason"], "price_not_given");
    assert_eq!(read["loan"], Value::Null);
    assert_eq!(read["interest_a_day"], Value::Null);

    // A calculator that asks for nothing has not answered.
    live.upstox
        .will(MTF_PATH, 200, &data(&json!([share(40, json!(2500))])));
    let margin = json!({"required_margin": 0, "final_margin": 0});
    live.upstox.will(MARGIN_PATH, 200, &data(&margin));
    let (_, told) = live.desk.get(AT).await;
    assert_eq!(told["data"]["positions"][0]["reason"], "unreadable");
    assert_eq!(told["data"]["loan"], Value::Null);

    live.desk.session = "nobody".to_owned();
    assert_eq!(live.desk.get(AT).await.0, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_shares_upstox_funds_are_listed() {
    const AT: &str = "/api/v1/native/accounts/upstox/main/funded-shares";
    let (dir, stand_in, clock) = (workspace(), Upstox::new().await, hands());
    let mut desk = owned(dir.path(), &stand_in, &clock).await;
    desk.sign_in().await;
    let (status, told) = desk.get(AT).await;
    let refused = json!({"error": "funded_shares_unavailable", "reason": "not_read"});
    assert_eq!((status, told), (409, refused));

    let file = br#"[{"segment":"NSE_EQ","trading_symbol":"RELIANCE","mtf_enabled":true}]"#;
    let shares = FundedShares::from_upstox(file).expect("a list");
    let listed = &desk.accounts.names().upstox;
    listed.load_funded(date!(2026 - 12 - 24), shares);
    let (status, told) = desk.get(AT).await;
    assert_eq!(status, 200, "{told}");
    let share = json!({"exchange": "NSE", "symbol": "RELIANCE"});
    assert_eq!(
        told["data"],
        json!({"as_of": "2026-12-24", "shares": [share]})
    );
    let (_, told) = desk.get(&AT.replace("upstox", "dhan")).await;
    assert_eq!(told["reason"], "unsupported");
    desk.session = "nobody".to_owned();
    assert_eq!(desk.get(AT).await.0, 401);
}
