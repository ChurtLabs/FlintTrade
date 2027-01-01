//! The broker account routes in Rust: signing in, reading and removing the
//! accounts of the brokers FlintTrade reaches here ([`Accounts`]).
//!
//! Upstox is the first. Flask has no way in to these brokers since the
//! account ledger came, so nothing is taken away from it; every request for
//! another broker goes on to Flask as before:
//!
//! - `POST /api/v1/native/oauth/start` opens the broker's own page;
//! - `GET /api/v1/native/oauth/callback` is where the broker sends the
//!   person back;
//! - `POST /api/v1/native/accounts` and `POST …/<broker>/<account>/login`
//!   sign in at once with a pasted token;
//! - `DELETE …/<broker>/<account>` removes the account;
//! - `GET …/<broker>/<account>/{funds,holdings,positions,orders,trades}`
//!   reads it;
//! - `POST …/<broker>/<account>/basket-margin` says what several orders would
//!   block together ([`basket`]);
//! - `GET …/<broker>/<account>/funded-shares` lists the shares the broker lends
//!   money to buy ([`funded`]);
//! - `GET …/<broker>/<account>/approval` says which shares held may be sold,
//!   `POST …/approval/pin` has the depository send the person their TPIN and
//!   `POST …/approval/page` gives the page to approve sales on ([`approval`]);
//! - `GET /api/v1/native/accounts/changes` says what changed at the brokers
//!   while FlintTrade was not looking ([`seen`]).
//!
//! Flask still lists the accounts, from the same vault, but leaves out those
//! at brokers it does not know; they are added here. Its two lists pass
//! through here so that they say which accounts have a session here, and its
//! lists of brokers so that they offer the brokers signed in to here
//! ([`catalogue`]). Where no Flask runs, the lists are made here whole.
//!
//! No route here can place, change or cancel an order; [`orders`] could, for
//! the engine, and is not used while Live is locked. A token, key or
//! broker message never leaves in an answer.

pub mod accounts;
mod approval;
mod basket;
pub mod brackets;
mod catalogue;
mod funded;
pub mod kept;
pub mod link;
pub mod live;
mod loans;
pub mod loss_exit;
pub mod loss_watch;
pub mod names;
pub mod news;
pub mod orders;
pub mod seen;
pub mod trades;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;

use bytes::Bytes;
use flinttrade_brokers::signin::{Given, Secret};
use flinttrade_brokers::{BrokerAccount, BrokerSession, ReadError};
use flinttrade_core::accounts::book::{Book, Position};
use flinttrade_core::brokers::Broker;
use flinttrade_engine::session::{self, Session, TokenVerifier};
use flinttrade_engine::signin::scopes;
use flinttrade_store::WorkspaceLease;
use flinttrade_store::broker_accounts::{Actor, Kind, Receipt, Stage};
use http::header::{ACCEPT_ENCODING, CONTENT_LENGTH};
use http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt as _, Limited};
use hyper::body::Incoming;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use self::names::Names;
use crate::engine;
use crate::link::{AccountRef, DeskSession, EngineLink, decode};
use crate::prices::hub::Clock;
use crate::proxy::{self, Body, Upstream};

pub use accounts::{Accounts, Ask, Held, Refused};
pub(crate) use catalogue::names;
pub use link::BrokerLink;

/// The prefix the terminal may put before an API path; Flask drops it.
const PREFIX: &str = "/ft-api";
const START: &str = "/api/v1/native/oauth/start";
const CALLBACK: &str = "/api/v1/native/oauth/callback";
const ACCOUNTS: &str = "/api/v1/native/accounts";
const CHANGES: &str = "/api/v1/native/accounts/changes";
const STATUS: &str = "/api/v1/accounts/status";
const CATALOGUE: &str = "/api/v1/native/brokers";
const TOOLS: &str = "/api/v1/broker/mcp";
/// The most bytes read of one of Flask's lists.
const LIST_LIMIT: usize = 4 << 20;

const READ_SCOPE: &str = "admin.accounts.read";
const WRITE_SCOPE: &str = "admin.accounts.write";

/// What is read of an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reading {
    Funds,
    Holdings,
    Positions,
    Orders,
    Trades,
}

impl Reading {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "funds" => Self::Funds,
            "holdings" => Self::Holdings,
            "positions" => Self::Positions,
            "orders" => Self::Orders,
            "trades" => Self::Trades,
            _ => return None,
        })
    }
}

/// What a request asks of this module.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Route {
    Start,
    Callback,
    Connect,
    SignIn(AccountRef),
    Remove(AccountRef),
    Read(AccountRef, Reading),
    List,
    Catalogue,
    Changes,
    /// Which shares may be sold.
    Approvals(AccountRef),
    ApprovalPin(AccountRef),
    ApprovalPage(AccountRef),
    /// What several orders would block together.
    BasketMargin(AccountRef),
    /// The shares the broker lends money to buy.
    FundedShares(AccountRef),
    /// What the broker has lent on margin-funded shares.
    MtfLoans(AccountRef),
    /// The depository's form, by its key.
    ApprovalForm(String),
}

fn plain(path: &str) -> &str {
    path.strip_prefix(PREFIX).unwrap_or(path)
}

/// What the routes and the link are made from.
pub struct Wiring {
    /// The workspace, held by this process.
    pub lease: Arc<WorkspaceLease>,
    /// The brokers signed in to here.
    pub brokers: Vec<Arc<dyn BrokerAccount>>,
    /// Where they send people back to ([`redirect`]).
    pub redirect: String,
    /// The clock.
    pub clock: Arc<dyn Clock>,
    /// The way to every other broker's accounts.
    pub flask: Arc<dyn EngineLink>,
    /// What each broker calls a contract, which the engine keeps loaded.
    pub names: Names,
}

impl std::fmt::Debug for Wiring {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wiring").finish_non_exhaustive()
    }
}

/// The broker account routes.
pub struct BrokerRoutes {
    accounts: Arc<Accounts>,
    verifier: Arc<dyn TokenVerifier>,
    clock: Arc<dyn Clock>,
    forms: approval::Forms,
}

impl std::fmt::Debug for BrokerRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrokerRoutes").finish_non_exhaustive()
    }
}

type Refusal = Box<Response<Body>>;

fn answer(status: StatusCode, body: Value) -> Response<Body> {
    engine::answer(flinttrade_engine::Response::new(status, body))
}

fn refuse(status: StatusCode, code: &str) -> Response<Body> {
    answer(status, json!({ "error": code }))
}

fn refused(why: Refused) -> Response<Body> {
    let status = match why {
        Refused::Invalid => StatusCode::BAD_REQUEST,
        Refused::NotFound => StatusCode::NOT_FOUND,
        Refused::VaultClosed | Refused::NotSaved => StatusCode::SERVICE_UNAVAILABLE,
        Refused::BrokerRefused | Refused::OutcomeUnknown => StatusCode::BAD_GATEWAY,
        _ => StatusCode::CONFLICT,
    };
    refuse(status, why.code())
}

fn hex_sha256(domain: &str, text: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(domain.as_bytes());
    hash.update([0]);
    hash.update(text.as_bytes());
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Who a change is for, by names that give away neither person nor session.
fn actor(session: &Session, token: &str) -> Actor {
    Actor {
        actor: format!(
            "operator:{}",
            hex_sha256("flinttrade.actor", &session.subject())
        ),
        session_binding: format!("session:{}", hex_sha256("flinttrade.session", token)),
    }
}

/// A full session that carries `scope`, or the refusal.
fn allowed(
    verifier: &dyn TokenVerifier,
    request: &flinttrade_engine::Request,
    scope: &str,
) -> Result<Session, (StatusCode, &'static str)> {
    let session = session::session(verifier, request)
        .filter(|session| session.is_full_session() && !session.subject().is_empty())
        .ok_or((StatusCode::UNAUTHORIZED, "account_session_required"))?;
    if scopes(&session.claims).iter().any(|held| held == scope) {
        Ok(session)
    } else {
        Err((StatusCode::FORBIDDEN, "account_scope_required"))
    }
}

/// The desk's session as the price service carries it, checked for reading
/// accounts.
fn desk_allowed(
    verifier: &dyn TokenVerifier,
    desk: &DeskSession,
) -> Result<(), (StatusCode, &'static str)> {
    let mut headers = HeaderMap::new();
    for name in ["authorization", "x-flinttrade-token"] {
        if let Some(value) = desk.get(name) {
            headers.insert(name, value.clone());
        }
    }
    let request = flinttrade_engine::Request::new(Method::GET, "", headers, Vec::new(), "");
    allowed(verifier, &request, READ_SCOPE).map(|_| ())
}

fn receipt(receipt: &Receipt) -> Response<Body> {
    answer(
        StatusCode::OK,
        json!({
            "receipt": {
                "operationId": receipt.operation_id,
                "kind": receipt.kind.code(),
                "state": receipt.state.code(),
                "reason": receipt.reason,
                "credentialGeneration": receipt
                    .committed
                    .as_ref()
                    .map(|committed| committed.credential.generation),
            },
            "runtimeStatus": match (receipt.state, receipt.kind) {
                (Stage::Committed, Kind::Connect | Kind::Reconnect) => "session_present",
                (Stage::Committed | Stage::Rejected, _) => "session_unavailable",
                _ => "blocked",
            },
        }),
    )
}

/// The page a person sees when the broker sends them back.
fn page(outcome: Result<(), Refused>) -> Response<Body> {
    let (status, text) = match outcome {
        Ok(()) => (
            StatusCode::OK,
            "Signed in. You can close this tab and go back to FlintTrade.",
        ),
        Err(why) => (
            StatusCode::BAD_REQUEST,
            match why {
                Refused::PageExpired => {
                    "This sign-in link has expired or was used already. Start again from FlintTrade."
                }
                Refused::Cancelled => {
                    "The sign-in was not finished. Start again from FlintTrade when you are ready."
                }
                Refused::BrokerRefused => {
                    "Your broker refused the sign-in. Check the API key and secret in FlintTrade, then start again."
                }
                Refused::OutcomeUnknown => {
                    "Your broker gave no clear answer, so FlintTrade does not know whether you are signed in. Start again from FlintTrade."
                }
                Refused::WrongUser => {
                    "You signed in as a different user from the one this account belongs to. Nothing was changed. Start again with the right user."
                }
                Refused::AlreadyConnected => {
                    "This broker user is connected in FlintTrade under another account. Nothing was changed."
                }
                Refused::NameTaken => {
                    "An account at another broker has this name already. Give this one another name in FlintTrade, then start again."
                }
                _ => "FlintTrade could not save the sign-in. Start again from FlintTrade.",
            },
        ),
    };
    let html = format!(
        "<!doctype html><html lang=\"en-IN\"><meta charset=\"utf-8\"><title>FlintTrade</title>\
         <body style=\"font-family:system-ui,sans-serif;margin:20vh auto;max-width:32rem;\
         padding:0 1rem;text-align:center;line-height:1.5\"><p>{text}</p></body></html>\n"
    );
    let mut response = Response::new(proxy::full(Bytes::from(html)));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    for (name, value) in [
        ("content-type", "text/html; charset=utf-8"),
        ("cache-control", "no-store"),
        // The address holds the broker's code: it goes to nobody else.
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        (
            "content-security-policy",
            "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'",
        ),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

/// Text fields of a JSON object; `None` when one is there and not text.
fn text_field(body: &Value, name: &str) -> Option<String> {
    match body.get(name) {
        None | Some(Value::Null) => Some(String::new()),
        Some(Value::String(text)) => Some(text.trim().to_owned()),
        Some(_) => None,
    }
}

fn given(fields: &Value) -> Option<Given> {
    let Some(fields) = fields.as_object() else {
        return fields.is_null().then(BTreeMap::new);
    };
    fields
        .iter()
        .map(|(name, value)| {
            let value = value.as_str()?;
            Some((name.clone(), Secret::new(value.to_owned())))
        })
        .collect()
}

/// The routes and the price service's link over one set of accounts.
#[must_use]
pub fn start(wiring: Wiring) -> (BrokerRoutes, Arc<BrokerLink>) {
    let verifier: Arc<dyn TokenVerifier> =
        Arc::new(engine::verifier(wiring.lease.workspace().root()));
    let clock = wiring.clock;
    let accounts = Arc::new(Accounts::new(
        wiring.lease,
        wiring.brokers,
        wiring.redirect,
        Arc::clone(&clock),
        wiring.names,
    ));
    let link = BrokerLink::new(
        Arc::clone(&accounts),
        Arc::clone(&verifier),
        Arc::clone(&clock),
        wiring.flask,
    );
    (BrokerRoutes::new(accounts, verifier, clock), Arc::new(link))
}

/// Where a broker sends people back to on this computer: the address set in
/// `FLINTTRADE_OAUTH_REDIRECT_URI`, or the callback route on `port`. It must
/// be the address registered with the broker.
#[must_use]
pub fn redirect(set: Option<String>, port: u16) -> String {
    set.map(|set| set.trim().to_owned())
        .filter(|set| !set.is_empty())
        .unwrap_or_else(|| format!("http://127.0.0.1:{port}{CALLBACK}"))
}

impl BrokerRoutes {
    /// The routes over `accounts`, for sessions `verifier` vouches for.
    #[must_use]
    pub fn new(
        accounts: Arc<Accounts>,
        verifier: Arc<dyn TokenVerifier>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            accounts,
            verifier,
            clock,
            forms: approval::Forms::default(),
        }
    }

    /// The accounts behind the routes.
    #[must_use]
    pub const fn accounts(&self) -> &Arc<Accounts> {
        &self.accounts
    }

    /// Whether `method` on `path` is for this module, though a request for
    /// another broker is then still handed on to Flask.
    #[must_use]
    pub fn serves(&self, method: &Method, path: &str) -> bool {
        self.route(method, path).is_some()
    }

    fn route(&self, method: &Method, path: &str) -> Option<Route> {
        let path = plain(path);
        match (method, path) {
            (&Method::POST, START) => return Some(Route::Start),
            (&Method::GET, CALLBACK) => return Some(Route::Callback),
            (&Method::POST, ACCOUNTS) => return Some(Route::Connect),
            (&Method::GET, ACCOUNTS | STATUS) => return Some(Route::List),
            (&Method::GET, CHANGES) => return Some(Route::Changes),
            (&Method::GET, CATALOGUE | TOOLS) => return Some(Route::Catalogue),
            _ => {}
        }
        if method == Method::GET
            && let Some(key) = path.strip_prefix(approval::FORMS)
        {
            return Some(Route::ApprovalForm(key.to_owned()));
        }
        let rest = path.strip_prefix(ACCOUNTS)?.strip_prefix('/')?;
        let mut parts = rest.split('/');
        let account = AccountRef::parse(&format!(
            "{}/{}",
            decode(parts.next()?, false)?,
            decode(parts.next()?, false)?
        ))?;
        let (last, more) = (parts.next(), parts.next());
        if parts.next().is_some() || self.accounts.broker(&account.adapter).is_none() {
            return None;
        }
        if last == Some("approval") {
            return match (method, more) {
                (&Method::GET, None) => Some(Route::Approvals(account)),
                (&Method::POST, Some("pin")) => Some(Route::ApprovalPin(account)),
                (&Method::POST, Some("page")) => Some(Route::ApprovalPage(account)),
                _ => None,
            };
        }
        if more.is_some() {
            return None;
        }
        match (method, last) {
            (&Method::DELETE, None) => Some(Route::Remove(account)),
            (&Method::POST, Some("login")) => Some(Route::SignIn(account)),
            (&Method::POST, Some("basket-margin")) => Some(Route::BasketMargin(account)),
            (&Method::GET, Some("funded-shares")) => Some(Route::FundedShares(account)),
            (&Method::GET, Some("mtf-loans")) => Some(Route::MtfLoans(account)),
            (&Method::GET, Some(name)) => {
                Reading::named(name).map(|reading| Route::Read(account, reading))
            }
            _ => None,
        }
    }

    /// Answers a request this module [`serves`](Self::serves), handing one
    /// for another broker on to `flask`.
    pub async fn handle(
        &self,
        request: Request<Incoming>,
        peer: SocketAddr,
        flask: &Upstream,
    ) -> Response<Body> {
        let Some(route) = self.route(request.method(), request.uri().path()) else {
            return flask.forward(request).await;
        };
        if flask.addr().is_none() && matches!(route, Route::List | Route::Catalogue) {
            let path = plain(request.uri().path()).to_owned();
            if path != TOOLS {
                return self.list(request, peer, &path).await;
            }
        }
        match route {
            Route::List => {
                // Reading the vault also brings its sessions back.
                let held = self.accounts.held().await;
                return retold(request, flask, |list| self.tell(list, &held)).await;
            }
            Route::Catalogue => {
                let (brokers, redirect) = (self.accounts.brokers(), self.accounts.redirect());
                return retold(request, flask, |list| {
                    catalogue::tell(list, brokers, redirect)
                })
                .await;
            }
            Route::Callback => return self.callback(request.uri().query()).await,
            Route::ApprovalForm(key) => return self.forms.show(&key),
            _ => {}
        }
        let (parts, body) = request.into_parts();
        let copy = parts.clone();
        let read =
            match engine::read(Request::from_parts(parts, body), &peer.ip().to_string()).await {
                Ok(read) => read,
                Err(refused) => return *refused,
            };
        let body: Value = serde_json::from_slice(&read.body).unwrap_or(Value::Null);
        if matches!(route, Route::Start | Route::Connect) {
            let broker = body.get("adapter_id").and_then(Value::as_str);
            if broker.is_none_or(|broker| self.accounts.broker(broker).is_none()) {
                let whole = Request::from_parts(copy, proxy::full(Bytes::from(read.body)));
                return flask.send(whole).await;
            }
        }
        let done = match route {
            Route::Start => self.start(&read, &body).await,
            Route::Connect => self.connect(&read, &body, None).await,
            Route::SignIn(account) => self.connect(&read, &body, Some(account)).await,
            Route::Remove(account) => self.remove(&read, account).await,
            Route::Read(account, reading) => self.read(&read, &account, reading).await,
            Route::Changes => self.changes(&read).await,
            Route::Approvals(account) => self.approvals(&read, &account).await,
            Route::ApprovalPin(account) => self.approval_pin(&read, &account).await,
            Route::ApprovalPage(account) => self.approval_page(&read, &account, &body).await,
            Route::FundedShares(account) => self.funded_shares(&read, &account),
            Route::MtfLoans(account) => self.mtf_loans(&read, &account).await,
            Route::BasketMargin(account) => self.basket_margin(&read, &account, &body).await,
            Route::ApprovalForm(_) | Route::Callback | Route::List | Route::Catalogue => {
                return flask_only();
            }
        };
        done.unwrap_or_else(|refused| *refused)
    }

    /// The list at `path`, when there is no Flask to ask for one.
    async fn list(
        &self,
        request: Request<Incoming>,
        peer: SocketAddr,
        path: &str,
    ) -> Response<Body> {
        let read = match engine::read(request, &peer.ip().to_string()).await {
            Ok(read) => read,
            Err(refused) => return *refused,
        };
        if let Err(refused) = self.allowed(&read, READ_SCOPE) {
            return *refused;
        }
        let data = match path {
            CATALOGUE => json!({"brokers": []}),
            STATUS => json!({"accounts": [], "summary": {
                "total": 0, "connected": 0, "authenticated": 0, "needs_reauth": 0,
            }}),
            _ => json!({"accounts": []}),
        };
        let mut list = json!({"status": "success", "data": data});
        if path == CATALOGUE {
            catalogue::tell(&mut list, self.accounts.brokers(), self.accounts.redirect());
        } else {
            // A vault not made yet is not an empty one.
            match self.accounts.read_held().await {
                Ok(held) => self.tell(&mut list, &held),
                Err(why) => return refused(why),
            };
        }
        answer(StatusCode::OK, list)
    }

    fn allowed(
        &self,
        request: &flinttrade_engine::Request,
        scope: &str,
    ) -> Result<Session, Refusal> {
        allowed(self.verifier.as_ref(), request, scope)
            .map_err(|(status, code)| Box::new(refuse(status, code)))
    }

    /// The sign-in a request asks for.
    fn ask(
        &self,
        request: &flinttrade_engine::Request,
        body: &Value,
        account: Option<AccountRef>,
        way: &str,
        given: Given,
        operation_id: String,
    ) -> Result<Ask, Refusal> {
        let session = self.allowed(request, WRITE_SCOPE)?;
        let invalid = || Box::new(refused(Refused::Invalid));
        let field = |name| text_field(body, name).ok_or_else(invalid);
        let account = match account {
            Some(account) => account,
            None => AccountRef::parse(&format!(
                "{}/{}",
                field("adapter_id")?,
                field("account_id")?
            ))
            .ok_or_else(invalid)?,
        };
        let label = field("label")?;
        Ok(Ask {
            operation_id,
            label: if label.is_empty() {
                account.adapter.clone()
            } else {
                label
            },
            actor: actor(&session, &request.token().unwrap_or_default()),
            account,
            way: way.to_owned(),
            given,
            read_only: false,
        })
    }

    async fn start(
        &self,
        request: &flinttrade_engine::Request,
        body: &Value,
    ) -> Result<Response<Body>, Refusal> {
        let mut given = Given::new();
        for name in ["api_key", "api_secret"] {
            let value =
                text_field(body, name).ok_or_else(|| Box::new(refused(Refused::Invalid)))?;
            given.insert(name.to_owned(), Secret::new(value));
        }
        // Dhan asks whose account it is before it opens its page; its
        // accounts are named by that id. A broker that does not ask is not
        // told.
        if given.values().any(|value| !value.expose().is_empty()) {
            let said = |name| text_field(body, name).filter(|id| !id.is_empty());
            if let Some(id) = said("client_id").or_else(|| said("account_id")) {
                given.insert("client_id".to_owned(), Secret::new(id));
            }
        }
        let id = accounts::new_operation_id().map_err(|why| Box::new(refused(why)))?;
        let ask = self.ask(request, body, None, accounts::PAGE, given, id)?;
        let page = Arc::clone(&self.accounts)
            .open_page(ask)
            .await
            .map_err(|why| Box::new(refused(why)))?;
        Ok(answer(
            StatusCode::OK,
            json!({"status": "success", "data": {
                "auth_url": page.url,
                "state": page.state,
                "redirect_uri": self.accounts.redirect(),
            }}),
        ))
    }

    async fn callback(&self, query: Option<&str>) -> Response<Body> {
        let returned: Option<Vec<(String, String)>> = query
            .unwrap_or_default()
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
                Some((decode(name, true)?, decode(value, true)?))
            })
            .collect();
        let Some(returned) = returned else {
            return page(Err(Refused::PageExpired));
        };
        let done = Arc::clone(&self.accounts).come_back(returned).await;
        page(done.map(|_| ()))
    }

    async fn connect(
        &self,
        request: &flinttrade_engine::Request,
        body: &Value,
        account: Option<AccountRef>,
    ) -> Result<Response<Body>, Refusal> {
        let invalid = || Box::new(refused(Refused::Invalid));
        let mut given =
            given(body.get("credentials").unwrap_or(&Value::Null)).ok_or_else(invalid)?;
        if account.is_none() {
            if given.is_empty() {
                return Err(invalid());
            }
            // Kotak Neo's client code names the account, so the form does not
            // ask for it twice. The vault keeps it for the next sign-in.
            let field = |name| text_field(body, name).unwrap_or_default();
            let asks = self
                .accounts
                .broker(&field("adapter_id"))
                .is_some_and(|at| {
                    let mut fields = at.ways().iter().flat_map(|way| way.fields.iter());
                    fields.any(|field| field.name == "ucc")
                });
            if asks && !given.contains_key("ucc") {
                given.insert("ucc".to_owned(), Secret::new(field("account_id")));
            }
        }
        let id = request.header("Idempotency-Key");
        let read_only = given
            .get("read_only")
            .is_some_and(|said| said.expose().trim() == "true");
        let mut ask = self.ask(request, body, account, accounts::AT_ONCE, given, id)?;
        ask.read_only = read_only;
        let done = Arc::clone(&self.accounts).sign_in(ask).await;
        done.map(|done| receipt(&done))
            .map_err(|why| Box::new(refused(why)))
    }

    async fn remove(
        &self,
        request: &flinttrade_engine::Request,
        account: AccountRef,
    ) -> Result<Response<Body>, Refusal> {
        let id = request.header("Idempotency-Key");
        let ask = self.ask(request, &Value::Null, Some(account), "", Given::new(), id)?;
        let done = Arc::clone(&self.accounts).remove(ask).await;
        done.map(|done| receipt(&done))
            .map_err(|why| Box::new(refused(why)))
    }

    /// What changed in each account signed in since FlintTrade last looked.
    async fn changes(
        &self,
        request: &flinttrade_engine::Request,
    ) -> Result<Response<Body>, Refusal> {
        self.allowed(request, READ_SCOPE)?;
        self.accounts.wake().await;
        let told = self.accounts.comparisons.told(&self.accounts.signed_in());
        Ok(answer(
            StatusCode::OK,
            json!({"status": "success", "data": told}),
        ))
    }

    async fn read(
        &self,
        request: &flinttrade_engine::Request,
        account: &AccountRef,
        reading: Reading,
    ) -> Result<Response<Body>, Refusal> {
        self.allowed(request, READ_SCOPE)?;
        let unavailable = |reason: &str| {
            Box::new(answer(
                StatusCode::CONFLICT,
                json!({"error": "account_read_unavailable", "reason": reason}),
            ))
        };
        self.accounts.wake().await;
        let (Some(broker), Some(session)) = (
            self.accounts.broker(&account.adapter),
            self.accounts.session(account),
        ) else {
            return Err(unavailable(ReadError::SignInNeeded.code()));
        };
        let held: &BrokerSession = &session;
        let data = match reading {
            Reading::Funds => broker.funds(held).await.map(|data| told(&data)),
            Reading::Holdings => broker.holdings(held).await.map(|data| told(&data)),
            Reading::Positions => broker
                .positions(held)
                .await
                .map(|data| self.told_positions(&account.adapter, &data)),
            Reading::Orders => broker.orders(held).await.map(|data| told(&data)),
            Reading::Trades => broker.trades(held).await.map(|data| told(&data)),
        };
        // Signed out here while the broker was being asked: say nothing.
        self.allowed(request, READ_SCOPE)?;
        match data {
            Ok(data) => Ok(answer(
                StatusCode::OK,
                json!({"status": "success", "data": data, "read_at": self.clock.now()}),
            )),
            Err(why) => {
                if why == ReadError::SignInNeeded {
                    self.accounts.ended(account, &session);
                }
                Err(unavailable(why.code()))
            }
        }
    }

    /// The positions as read, each with FlintTrade's own symbol for it as
    /// `contract`, where the broker's daily file names one: an order that
    /// closes it goes by that symbol, not by the broker's.
    fn told_positions(&self, adapter: &str, read: &Book<Position>) -> Value {
        let mut data = told(read);
        let Some(called) = Broker::from_code(adapter).map(|at| self.accounts.names().of(at)) else {
            return data;
        };
        let now = self.clock.now();
        let rows = data.get_mut("rows").and_then(Value::as_array_mut);
        for (row, held) in rows.into_iter().flatten().zip(&read.rows) {
            let contract = called.symbol(held.exchange.code(), &held.instrument, now);
            if let (Some(row), Some(contract)) = (row.as_object_mut(), contract) {
                row.insert("contract".into(), json!(contract));
            }
        }
        data
    }

    /// Writes the sessions held here into a list of Flask's, and the accounts
    /// `held` at brokers Flask does not know; `false` when it is not a list it
    /// knows.
    fn tell(&self, list: &mut Value, held: &[Held]) -> bool {
        // Only the status list counts its rows.
        let status = list.pointer("/data/summary").is_some();
        let broker_name = if status { "broker" } else { "adapter_id" };
        let Some(rows) = list
            .pointer_mut("/data/accounts")
            .and_then(Value::as_array_mut)
        else {
            return false;
        };
        let missing = held.iter().filter(|held| {
            !rows.iter().any(|row| {
                row[broker_name] == held.place.adapter && row["account_id"] == held.place.account
            })
        });
        let missing: Vec<_> = missing.map(|held| self.row(held, status)).collect();
        rows.extend(missing);
        let mut told = false;
        for row in rows.iter_mut().filter_map(Value::as_object_mut) {
            let text = |name: &str| row.get(name).and_then(Value::as_str).unwrap_or_default();
            let adapter = text(broker_name);
            if self.accounts.broker(adapter).is_none() {
                continue;
            }
            let place = AccountRef {
                adapter: adapter.to_owned(),
                account: text("account_id").to_owned(),
            };
            told = true;
            let whole = Broker::from_code(adapter)
                .is_some_and(|broker| flinttrade_brokers::kept::keeps(broker).with_entry);
            let session = self.accounts.session(&place);
            let there = session.is_some();
            let ends = session
                .as_ref()
                .map(|session| session.expires_at.unix_timestamp());
            row.insert("expires_at".into(), json!(ends));
            if status {
                row.insert("enabled".into(), json!(true));
                row.insert("connected".into(), json!(there));
                row.insert("authenticated".into(), json!(there));
                row.insert("needs_reauth".into(), json!(!there));
                row.insert("login_retryable".into(), json!(false));
                if let Some(session) = session {
                    row.insert("error".into(), json!(""));
                    row.insert("read_only".into(), json!(session.read_only));
                    row.insert("exits_with_entry".into(), json!(whole));
                    row.insert(
                        "tried_with_real_money".into(),
                        json!(catalogue::tried_with_real_money(&place.adapter)),
                    );
                }
            } else {
                row.insert("has_session".into(), json!(there));
                if let Some(session) = session {
                    row.insert("read_only".into(), json!(session.read_only));
                    row.insert("read_smoke_ok".into(), json!(true));
                    for name in ["login_error", "needs_relogin", "login_retryable"] {
                        row.remove(name);
                    }
                }
            }
        }
        if told {
            count_again(list);
        }
        told
    }

    /// The row Flask would write for an account it does not list, before its
    /// session is written in.
    fn row(&self, held: &Held, status: bool) -> Value {
        let AccountRef { adapter, account } = &held.place;
        if !status {
            return json!({"adapter_id": adapter, "account_id": account,
                "label": held.label, "is_primary": held.is_primary});
        }
        json!({"source": "native", "broker": adapter,
            "broker_display": catalogue::name(adapter), "account_id": account,
            "name": held.label, "latency_ms": 0, "error": "Needs a fresh sign-in.",
            "checked_at": self.clock.now()})
    }
}

/// One of Flask's lists, with what is known here written in by `tell`, which
/// says whether it changed it.
async fn retold(
    mut request: Request<Incoming>,
    flask: &Upstream,
    tell: impl FnOnce(&mut Value) -> bool,
) -> Response<Body> {
    request.headers_mut().remove(ACCEPT_ENCODING);
    let (mut parts, body) = flask.forward(request).await.into_parts();
    if parts.status != StatusCode::OK {
        return Response::from_parts(parts, body);
    }
    let Ok(body) = Limited::new(body, LIST_LIMIT).collect().await else {
        return proxy::json_error(StatusCode::BAD_GATEWAY, "List unreadable");
    };
    let body = body.to_bytes();
    let told = serde_json::from_slice(&body)
        .ok()
        .and_then(|mut list: Value| tell(&mut list).then(|| list.to_string()));
    let body = told.map_or(body, Bytes::from);
    parts.headers.insert(CONTENT_LENGTH, body.len().into());
    Response::from_parts(parts, proxy::full(body))
}

fn told<T: Serialize>(data: &T) -> Value {
    serde_json::to_value(data).unwrap_or(Value::Null)
}

fn flask_only() -> Response<Body> {
    proxy::json_error(StatusCode::NOT_FOUND, "Not found")
}

/// The status list's own counts, over the rows as they now are.
fn count_again(list: &mut Value) {
    let count = |name: &str| {
        list.pointer("/data/accounts")
            .and_then(Value::as_array)
            .map_or(0, |rows| {
                rows.iter()
                    .filter(|row| row.get(name) == Some(&Value::Bool(true)))
                    .count()
            })
    };
    let counts = ["connected", "authenticated", "needs_reauth"].map(|name| (name, count(name)));
    let total = list
        .pointer("/data/accounts")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if let Some(summary) = list
        .pointer_mut("/data/summary")
        .and_then(Value::as_object_mut)
    {
        summary.insert("total".into(), json!(total));
        for (name, count) in counts {
            summary.insert(name.to_owned(), json!(count));
        }
    }
}
