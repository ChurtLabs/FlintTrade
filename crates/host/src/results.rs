//! A company's result figures: revenue, operating profit and net profit of
//! each quarter or year.
//!
//! `GET /api/v1/prices/results?share=NSE:RELIANCE` asks Upstox with the
//! token of an account that is signed in ([`PriceService`] holds it), and
//! gives the figures as they came, in crore. It is a read: it changes
//! nothing at the broker.
//!
//! Upstox gives a period's figures as they stand today and not the day they
//! were told, so they are never for a test of a past day. The day a company
//! sent its results in is in `prices/events`.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_engine::Response as Answer;
use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::session::{Session, session};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};

use crate::engine;
use crate::link::{AccessToken, decode};
use crate::listed::{ListedBook, named, refuse, success};
use crate::prices::{PriceService, query};
use crate::proxy::Body;

/// The figures' path.
pub const RESULTS_PATH: &str = "/api/v1/prices/results";
/// How long one ask may take.
const CALL_LIMIT: Duration = Duration::from_secs(15);
/// The most bytes read of an answer.
const ANSWER_LIMIT: usize = 1 << 20;
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Why there are no figures to give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// Upstox did not answer, or not in its shape.
    Unavailable,
    /// No Upstox account is signed in, or Upstox refused it.
    SignIn,
    /// Upstox's limit on asks is reached.
    TooMany,
    /// There are none for this share.
    None,
}

impl Fault {
    fn answer(self) -> Answer {
        let (status, code) = match self {
            Self::Unavailable => (StatusCode::BAD_GATEWAY, "results_unavailable"),
            Self::SignIn => (StatusCode::CONFLICT, "results_sign_in_needed"),
            Self::TooMany => (StatusCode::TOO_MANY_REQUESTS, "results_busy"),
            Self::None => (StatusCode::NOT_FOUND, "no_results"),
        };
        refuse(status, code)
    }
}

/// One period's figures, by [`FIGURES`]' order.
type Figures = [Option<Decimal>; 3];
const FIGURES: [&str; 3] = ["revenue", "operating_profit", "net_profit"];

fn number(value: &Value) -> Option<Decimal> {
    let Value::Number(number) = value else {
        return None;
    };
    let text = number.to_string();
    text.parse()
        .ok()
        .or_else(|| Decimal::from_scientific(&text).ok())
}

/// The month a period ended in, `(2026, 9)` for `Sep 2026`.
fn ended(period: &str) -> Option<(u16, usize)> {
    let (month, year) = period.split_once(' ')?;
    let month = MONTHS.iter().position(|name| *name == month)? + 1;
    (year.len() == 4).then_some((year.parse().ok()?, month))
}

/// The figures by period in Upstox's answer; `None` when any part of it does
/// not read, as a figure in another unit would be wrong by a hundred times.
fn read(answer: &[u8]) -> Option<BTreeMap<(u16, usize), Figures>> {
    let answer: Value = serde_json::from_slice(answer).ok()?;
    let data = answer.get("data")?;
    if answer.get("status")? != "success" || data.get("units_in")? != "crore" {
        return None;
    }
    let mut periods: BTreeMap<_, Figures> = BTreeMap::new();
    for part in data.get("income_statement")?.as_array()? {
        let category = part.get("category")?.as_str()?;
        let Some(at) = FIGURES.iter().position(|figure| *figure == category) else {
            continue;
        };
        for item in part.get("history")?.as_array()? {
            let ended = ended(item.get("period")?.as_str()?)?;
            let value = item.get("value")?;
            if !value.is_null() {
                periods.entry(ended).or_default()[at] = Some(number(value)?);
            }
        }
    }
    Some(periods)
}

/// The figures' route.
#[derive(Clone)]
pub struct ResultsRoutes {
    base: String,
    http: reqwest::Client,
    book: Arc<ListedBook>,
    prices: Arc<PriceService>,
    verifier: Arc<JwtVerifier>,
}

impl std::fmt::Debug for ResultsRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResultsRoutes").finish_non_exhaustive()
    }
}

impl ResultsRoutes {
    /// The route over Upstox at `base`, for the operator of the workspace at
    /// `root`. `book` names the shares and `prices` holds the token.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(
        base: &str,
        book: Arc<ListedBook>,
        prices: Arc<PriceService>,
        root: &Path,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            base: base.trim_end_matches('/').to_owned(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(CALL_LIMIT)
                .build()?,
            book,
            prices,
            verifier: Arc::new(engine::verifier(root)),
        })
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        method == Method::GET && path == RESULTS_PATH
    }

    /// Answers the route for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let query = request.uri().query().map(str::to_owned);
        let request = match engine::read(request, &peer.ip().to_string()).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let verifier = Arc::clone(&self.verifier);
        // The session check reads files, so off the runtime.
        let signed_in = tokio::task::spawn_blocking(move || {
            session(verifier.as_ref(), &request)
                .is_some_and(|session| Session::is_full_session(&session))
        })
        .await
        .unwrap_or(false);
        engine::answer(if signed_in {
            self.answer(query.as_deref()).await
        } else {
            refuse(StatusCode::UNAUTHORIZED, "Unauthorized")
        })
    }

    async fn answer(&self, text: Option<&str>) -> Answer {
        let invalid = || refuse(StatusCode::BAD_REQUEST, "results_invalid");
        let Some(values) = query(text) else {
            return invalid();
        };
        let value = |name, usual: &str| {
            values
                .get(name)
                .map_or_else(|| Some(usual.to_owned()), |raw| decode(raw, true))
        };
        let every = value("every", "quarter");
        let period = match every.as_deref() {
            Some("quarter") => "quarterly",
            Some("year") => "yearly",
            _ => return invalid(),
        };
        let statement = match value("statement", "consolidated") {
            Some(kind) if kind == "consolidated" || kind == "standalone" => kind,
            _ => return invalid(),
        };
        let asked = values.get("share").and_then(|share| named(share));
        let Some([(exchange, symbol)]) = asked.as_deref() else {
            return invalid();
        };
        let Some(listed) = self.book.list(*exchange) else {
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "price_shares_unavailable");
        };
        let Some(share) = listed.share(symbol) else {
            return Fault::None.answer();
        };
        let path = format!(
            "/v2/fundamentals/{}/income-statement?type={statement}&time_period={period}",
            share.instrument.token()
        );
        match self.figures(&path).await {
            Ok(periods) => success(&json!({
                "exchange": exchange.code(),
                "symbol": share.symbol,
                "company": share.company,
                "statement": statement,
                "every": every,
                "unit": "crore",
                "results": periods.iter().map(row).collect::<Vec<_>>(),
            })),
            Err(fault) => fault.answer(),
        }
    }

    async fn figures(&self, path: &str) -> Result<BTreeMap<(u16, usize), Figures>, Fault> {
        let token = self
            .prices
            .hubs()
            .into_iter()
            .find_map(|(_, hub)| hub.usable_token())
            .ok_or(Fault::SignIn)?;
        let periods = read(&self.get(path, &token).await?).ok_or(Fault::Unavailable)?;
        if periods.is_empty() {
            return Err(Fault::None);
        }
        Ok(periods)
    }

    async fn get(&self, path: &str, token: &AccessToken) -> Result<Vec<u8>, Fault> {
        let mut bearer = http::HeaderValue::from_str(&format!("Bearer {}", token.expose()))
            .map_err(|_| Fault::SignIn)?;
        bearer.set_sensitive(true);
        let request = self
            .http
            .get(format!("{}{path}", self.base))
            .header(http::header::AUTHORIZATION, bearer)
            .header(http::header::ACCEPT, "application/json");
        let mut response = request.send().await.map_err(|_| Fault::Unavailable)?;
        match response.status() {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Fault::SignIn),
            StatusCode::TOO_MANY_REQUESTS => return Err(Fault::TooMany),
            StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND => return Err(Fault::None),
            _ => return Err(Fault::Unavailable),
        }
        let mut answer = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Fault::Unavailable)? {
            if answer.len() + chunk.len() > ANSWER_LIMIT {
                return Err(Fault::Unavailable);
            }
            answer.extend_from_slice(&chunk);
        }
        Ok(answer)
    }
}

fn row(((year, month), figures): (&(u16, usize), &Figures)) -> Value {
    let mut row = json!({ "ended": format!("{year}-{month:02}") });
    for (name, figure) in FIGURES.iter().zip(figures) {
        row[*name] = json!(figure.map(|figure| figure.to_string()));
    }
    row
}
