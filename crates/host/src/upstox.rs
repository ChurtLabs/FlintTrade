//! Reads of Upstox's REST API with the token of an account that is signed
//! in ([`PriceService`] holds it). They change nothing at the broker.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use http::StatusCode;
use serde_json::Value;
use time::Date;

use crate::link::AccessToken;
use crate::prices::{PriceService, upstox};

/// How long one ask may take.
const CALL_LIMIT: Duration = Duration::from_secs(15);
/// The most contracts Upstox takes in one ask for quotes.
const QUOTES_MOST: usize = 500;
/// The most bytes read of one answer of quotes.
const QUOTES_LIMIT: usize = 8 << 20;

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
        self.prices.token_at(upstox::ADAPTER).ok_or(Fault::SignIn)
    }

    /// The answer to `path`, of at most `limit` bytes.
    pub(crate) async fn get(
        &self,
        path: &str,
        token: &AccessToken,
        limit: usize,
    ) -> Result<Vec<u8>, Fault> {
        let answer = self.ask(path, token, limit).await;
        answer.map_err(|status| match status {
            Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => Fault::SignIn,
            Some(StatusCode::TOO_MANY_REQUESTS) => Fault::TooMany,
            Some(StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND) => Fault::None,
            _ => Fault::Unavailable,
        })
    }

    /// As [`Self::get`], with the status Upstox refused with, or `None` when
    /// it gave no whole answer.
    pub(crate) async fn ask(
        &self,
        path: &str,
        token: &AccessToken,
        limit: usize,
    ) -> Result<Vec<u8>, Option<StatusCode>> {
        let mut bearer = http::HeaderValue::from_str(&format!("Bearer {}", token.expose()))
            .map_err(|_| Some(StatusCode::UNAUTHORIZED))?;
        bearer.set_sensitive(true);
        let request = self
            .http
            .get(format!("{}{path}", self.base))
            .header(http::header::AUTHORIZATION, bearer)
            .header(http::header::ACCEPT, "application/json");
        let mut response = request.send().await.map_err(|_| None)?;
        if response.status() != StatusCode::OK {
            return Err(Some(response.status()));
        }
        let mut answer = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| None)? {
            if answer.len() + chunk.len() > limit {
                return Err(None);
            }
            answer.extend_from_slice(&chunk);
        }
        Ok(answer)
    }

    /// The full quote of each of `keys`, as `read` reads it; one it can't
    /// read is left out.
    pub(crate) async fn quotes<T>(
        &self,
        keys: &[String],
        token: &AccessToken,
        read: fn(&Value) -> Option<T>,
    ) -> Result<HashMap<String, T>, Fault> {
        let mut found = HashMap::new();
        for keys in keys.chunks(QUOTES_MOST) {
            let keys = keys.join(",").replace('|', "%7C");
            let path = format!("/v3/market-quote/quotes?instrument_key={keys}");
            let answer = self.get(&path, token, QUOTES_LIMIT).await?;
            found.extend(quotes(&answer, read).ok_or(Fault::Unavailable)?);
        }
        Ok(found)
    }
}

/// A price above zero, on the paisa: Upstox sends `76.58999633789062`.
pub(crate) fn price(value: Option<&Value>) -> Option<Decimal> {
    number(value?)
        .map(|price| price.round_dp(2))
        .filter(|price| *price > Decimal::ZERO)
}

/// The day a quote's contract last traded on.
pub(crate) fn traded(quote: &Value) -> Option<Date> {
    let at = match quote.get("last_trade_time")? {
        Value::String(text) => text.parse().ok()?,
        other => other.as_i64()?,
    };
    Some(IstDateTime::from_unix_millis(at)?.date())
}

/// The quotes in one answer that `read` can read, by Upstox's key.
fn quotes<T>(answer: &[u8], read: fn(&Value) -> Option<T>) -> Option<HashMap<String, T>> {
    let answer: Value = serde_json::from_slice(answer).ok()?;
    if !["success", "partial_success"].contains(&answer.get("status")?.as_str()?) {
        return None;
    }
    let quotes = answer.get("data")?.as_object()?.values();
    let named = |quote: &Value| {
        let key = quote.get("instrument_token")?.as_str()?;
        Some((key.to_owned(), read(quote)?))
    };
    Some(quotes.filter_map(named).collect())
}

/// A JSON number as it was written; a float Upstox gives is never read
/// through a binary one.
pub(crate) fn number(value: &Value) -> Option<Decimal> {
    let Value::Number(number) = value else {
        return None;
    };
    let text = number.to_string();
    text.parse()
        .ok()
        .or_else(|| Decimal::from_scientific(&text).ok())
}
