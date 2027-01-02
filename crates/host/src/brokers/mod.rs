//! The broker account routes: signing in, reading and removing accounts
//! ([`Accounts`]).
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
//!   while FlintTrade was not looking ([`seen`]);
//! - `GET /api/v1/native/accounts` and `/api/v1/accounts/status` list the
//!   accounts, and `GET /api/v1/native/brokers` the brokers ([`catalogue`]).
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
use http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use self::names::Names;
use crate::engine;
use crate::link::{AccountRef, DeskSession, decode};
use crate::prices::hub::Clock;
use crate::reply::{self, Body};

pub use accounts::{Accounts, Ask, Held, Refused};
pub(crate) use catalogue::names;
pub use link::BrokerLink;

const START: &str = "/api/v1/native/oauth/start";
const CALLBACK: &str = "/api/v1/native/oauth/callback";
const ACCOUNTS: &str = "/api/v1/native/accounts";
const CHANGES: &str = "/api/v1/native/accounts/changes";
const STATUS: &str = "/api/v1/accounts/status";
const CATALOGUE: &str = "/api/v1/native/brokers";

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
    Status,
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
    let mut response = Response::new(reply::full(Bytes::from(html)));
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

    /// Whether `method` on `path` is for this module.
    #[must_use]
    pub fn serves(&self, method: &Method, path: &str) -> bool {
        self.route(method, path).is_some()
    }

    fn route(&self, method: &Method, path: &str) -> Option<Route> {
        match (method, path) {
            (&Method::POST, START) => return Some(Route::Start),
            (&Method::GET, CALLBACK) => return Some(Route::Callback),
            (&Method::POST, ACCOUNTS) => return Some(Route::Connect),
            (&Method::GET, ACCOUNTS) => return Some(Route::List),
            (&Method::GET, STATUS) => return Some(Route::Status),
            (&Method::GET, CHANGES) => return Some(Route::Changes),
            (&Method::GET, CATALOGUE) => return Some(Route::Catalogue),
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

    /// Answers a request this module [`serves`](Self::serves).
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let Some(route) = self.route(request.method(), request.uri().path()) else {
            return reply::not_served(&request);
        };
        match route {
            Route::Callback => return self.callback(request.uri().query()).await,
            Route::ApprovalForm(key) => return self.forms.show(&key),
            _ => {}
        }
        let read = match engine::read(request, &peer.ip().to_string()).await {
            Ok(read) => read,
            Err(refused) => return *refused,
        };
        let body: Value = serde_json::from_slice(&read.body).unwrap_or(Value::Null);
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
            Route::List => self.list(&read, false).await,
            Route::Status => self.list(&read, true).await,
            Route::Catalogue => self.catalogue(&read),
            // Answered above.
            Route::ApprovalForm(_) | Route::Callback => return refused(Refused::Invalid),
        };
        done.unwrap_or_else(|refused| *refused)
    }

    /// The brokers there are, and what signing in to each asks for.
    fn catalogue(&self, request: &flinttrade_engine::Request) -> Result<Response<Body>, Refusal> {
        self.allowed(request, READ_SCOPE)?;
        let brokers = catalogue::rows(self.accounts.brokers(), self.accounts.redirect());
        let list = json!({"status": "success", "data": {"brokers": brokers}});
        Ok(answer(StatusCode::OK, list))
    }

    /// The accounts in the vault, each with whether it is signed in. The
    /// `status` list says more of each, and counts them.
    async fn list(
        &self,
        request: &flinttrade_engine::Request,
        status: bool,
    ) -> Result<Response<Body>, Refusal> {
        self.allowed(request, READ_SCOPE)?;
        // A vault not made yet is not an empty one.
        let held = self.accounts.read_held().await;
        let held = held.map_err(|why| Box::new(refused(why)))?;
        let rows: Vec<Value> = held.iter().map(|held| self.row(held, status)).collect();
        let mut data = json!({"accounts": rows});
        if status {
            let count = |name: &str| rows.iter().filter(|row| row[name] == true).count();
            data["summary"] = json!({
                "total": rows.len(),
                "connected": count("connected"),
                "authenticated": count("authenticated"),
                "needs_reauth": count("needs_reauth"),
            });
        }
        Ok(answer(
            StatusCode::OK,
            json!({"status": "success", "data": data}),
        ))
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

    /// One account's row in the list, or in the `status` list.
    fn row(&self, held: &Held, status: bool) -> Value {
        let AccountRef { adapter, account } = &held.place;
        let session = self.accounts.session(&held.place);
        let there = session.is_some();
        let ends = session
            .as_ref()
            .map(|held| held.expires_at.unix_timestamp());
        let mut row = if status {
            json!({"source": "native", "broker": adapter,
                "broker_display": catalogue::name(adapter), "account_id": account,
                "name": held.label, "enabled": true, "connected": there,
                "authenticated": there, "needs_reauth": !there, "login_retryable": false,
                "latency_ms": 0, "error": if there { "" } else { "Needs a fresh sign-in." },
                "checked_at": self.clock.now(), "expires_at": ends})
        } else {
            json!({"adapter_id": adapter, "account_id": account, "label": held.label,
                "is_primary": held.is_primary, "has_session": there, "expires_at": ends})
        };
        if let Some(session) = session {
            row["read_only"] = json!(session.read_only);
            if status {
                let whole = Broker::from_code(adapter)
                    .is_some_and(|broker| flinttrade_brokers::kept::keeps(broker).with_entry);
                row["exits_with_entry"] = json!(whole);
                row["tried_with_real_money"] = json!(catalogue::tried_with_real_money(adapter));
            } else {
                row["read_smoke_ok"] = json!(true);
            }
        }
        row
    }
}

fn told<T: Serialize>(data: &T) -> Value {
    serde_json::to_value(data).unwrap_or(Value::Null)
}
