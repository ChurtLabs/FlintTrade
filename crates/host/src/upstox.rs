//! Reads of Upstox's REST API with the token of an account that is signed
//! in ([`PriceService`] holds it). They change nothing at the broker.

use std::sync::Arc;
use std::time::Duration;

use http::StatusCode;

use crate::link::AccessToken;
use crate::prices::PriceService;

/// How long one ask may take.
const CALL_LIMIT: Duration = Duration::from_secs(15);

/// Why there is nothing to give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fault {
    /// Upstox did not answer, or not in its shape.
    Unavailable,
    /// No Upstox account is signed in, or Upstox refused it.
    SignIn,
    /// Upstox's limit on asks is reached.
    TooMany,
    /// It has none of what was asked.
    None,
}

/// Upstox at one address.
#[derive(Clone)]
pub(crate) struct Upstox {
    base: String,
    http: reqwest::Client,
    prices: Arc<PriceService>,
}

impl Upstox {
    pub(crate) fn new(base: &str, prices: Arc<PriceService>) -> anyhow::Result<Self> {
        Ok(Self {
            base: base.trim_end_matches('/').to_owned(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(CALL_LIMIT)
                .build()?,
            prices,
        })
    }

    /// The token of an account that is signed in.
    pub(crate) fn token(&self) -> Result<AccessToken, Fault> {
        self.prices
            .hubs()
            .into_iter()
            .find_map(|(_, hub)| hub.usable_token())
            .ok_or(Fault::SignIn)
    }

    /// The answer to `path`, of at most `limit` bytes.
    pub(crate) async fn get(
        &self,
        path: &str,
        token: &AccessToken,
        limit: usize,
    ) -> Result<Vec<u8>, Fault> {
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
            if answer.len() + chunk.len() > limit {
                return Err(Fault::Unavailable);
            }
            answer.extend_from_slice(&chunk);
        }
        Ok(answer)
    }
}

/// A JSON number as it was written; a float Upstox gives is never read
/// through a binary one.
pub(crate) fn number(value: &serde_json::Value) -> Option<flinttrade_core::Decimal> {
    let serde_json::Value::Number(number) = value else {
        return None;
    };
    let text = number.to_string();
    text.parse()
        .ok()
        .or_else(|| flinttrade_core::Decimal::from_scientific(&text).ok())
}
