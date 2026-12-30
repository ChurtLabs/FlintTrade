//! What the exchange limits today, for the engine's warnings: the price range
//! of an instrument from Upstox's full quote, and NSE's surveillance list
//! ([`crate::nse_lists`]).
//!
//! The quote is a read, asked with the access token a price feed already
//! holds in memory, as the margin calculator is. With no account signed in,
//! no answer in [`CALL_LIMIT`] or one that does not read, no range is known
//! and nothing is warned about. The exchange can widen a range in the day, so
//! one is kept for [`KEEP`] only.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use flinttrade_core::Decimal;
use flinttrade_core::orders::nse_daily::Measures;
use flinttrade_engine::day_limits::DayLimits;
use serde_json::Value;
use tokio::runtime::Handle;

use super::margins::{ANSWER_LIMIT, rupees};
use crate::link::AccessToken;
use crate::nse_lists::NseLists;
use crate::prices::PriceService;

/// Upstox's full quote.
pub const UPSTOX_QUOTES: &str = "https://api.upstox.com/v2/market-quote/quotes";
/// How long one question may take: the order's answer waits for it.
const CALL_LIMIT: Duration = Duration::from_secs(1);
/// How long a range is used before it is asked for again.
const KEEP: Duration = Duration::from_secs(60);

type Range = (Decimal, Decimal);

/// Upstox's ranges and NSE's lists.
pub struct HostDayLimits {
    prices: Arc<PriceService>,
    nse: Arc<NseLists>,
    url: String,
    http: reqwest::Client,
    runtime: Handle,
    kept: Mutex<HashMap<String, (Instant, Range)>>,
}

impl std::fmt::Debug for HostDayLimits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostDayLimits").finish_non_exhaustive()
    }
}

/// The range of the instrument `key` in an answer. Upstox names each quote by
/// its symbol and gives the key inside.
fn answered(body: &[u8], key: &str) -> Option<Range> {
    let body: Value = serde_json::from_slice(body).ok()?;
    if body.get("status").and_then(Value::as_str) != Some("success") {
        return None;
    }
    let quote = body
        .get("data")?
        .as_object()?
        .values()
        .find(|quote| quote.get("instrument_token").and_then(Value::as_str) == Some(key))?;
    let low = rupees(quote.get("lower_circuit_limit"))?;
    let high = rupees(quote.get("upper_circuit_limit"))?;
    (Decimal::ZERO < low && low <= high).then_some((low, high))
}

impl HostDayLimits {
    /// The quotes at `url`, asked on `runtime`, and NSE's lists. A question
    /// blocks, so the engine's routes run off the runtime's own threads.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(
        prices: Arc<PriceService>,
        nse: Arc<NseLists>,
        url: &str,
        runtime: Handle,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            prices,
            nse,
            url: url.to_owned(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(CALL_LIMIT)
                .build()?,
            runtime,
            kept: Mutex::default(),
        })
    }

    async fn ask(&self, token: &AccessToken, key: &str) -> Option<Range> {
        let mut bearer =
            reqwest::header::HeaderValue::from_str(&format!("Bearer {}", token.expose())).ok()?;
        bearer.set_sensitive(true);
        let mut response = self
            .http
            .get(&self.url)
            .query(&[("instrument_key", key)])
            .header(reqwest::header::AUTHORIZATION, bearer)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .ok()?;
        if response.status() != reqwest::StatusCode::OK {
            return None;
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if body.len() + chunk.len() > ANSWER_LIMIT {
                return None;
            }
            body.extend_from_slice(&chunk);
        }
        answered(&body, key)
    }

    fn kept(&self, key: &str, now: Instant) -> Option<Range> {
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let (at, range) = kept.get(key)?;
        (now.saturating_duration_since(*at) < KEEP).then_some(*range)
    }

    fn keep(&self, key: &str, range: Range, now: Instant) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.retain(|_, (at, _)| now.saturating_duration_since(*at) < KEEP);
        kept.insert(key.to_owned(), (now, range));
    }
}

impl DayLimits for HostDayLimits {
    fn range(&self, key: &str) -> Option<Range> {
        if let Some(range) = self.kept(key, Instant::now()) {
            return Some(range);
        }
        let token = self
            .prices
            .hubs()
            .into_iter()
            .find_map(|(_, hub)| hub.usable_token())?;
        let range = self.runtime.block_on(self.ask(&token, key))?;
        self.keep(key, range, Instant::now());
        Some(range)
    }

    fn measures(&self, symbol: &str) -> Option<Measures> {
        self.nse.measures(symbol)
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;
    use crate::link::{FlaskLink, LinkSecret};
    use crate::prices::ServiceConfig;
    use crate::prices::hub::SystemClock;
    use crate::prices::source::UpstoxConnector;

    const KEY: &str = "NSE_EQ|INE848E01016";
    const GOOD: &str = r#"{"status":"success","data":{"NSE_EQ:NHPC":{
        "instrument_token":"NSE_EQ|INE848E01016","last_price":52.04999923706055,
        "lower_circuit_limit":42.5,"upper_circuit_limit":63.7}}}"#;

    fn d(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    #[test]
    fn the_range_is_read_from_the_instruments_own_quote() {
        let read = |text: &str| answered(text.as_bytes(), KEY);
        assert_eq!(read(GOOD), Some((d("42.5"), d("63.7"))));
        for bad in [
            GOOD.replace("INE848E01016", "INE002A01018"),
            GOOD.replace("\"success\"", "\"error\""),
            GOOD.replace("42.5", "0"),
            GOOD.replace("63.7", "42"),
            GOOD.replace("63.7", "null"),
            r#"{"status":"success"}"#.to_owned(),
            String::new(),
        ] {
            assert_eq!(read(&bad), None, "{bad}");
        }
    }

    fn limits(url: &str) -> HostDayLimits {
        let prices = PriceService::new(
            Arc::new(FlaskLink::new(
                "127.0.0.1:9".parse().expect("addr"),
                LinkSecret::generate().expect("secret"),
            )),
            Arc::new(UpstoxConnector::default()),
            Arc::new(SystemClock),
            ServiceConfig::default(),
        );
        let nse = NseLists::new("http://127.0.0.1:9", Arc::new(SystemClock)).expect("lists");
        HostDayLimits::new(prices, Arc::new(nse), url, Handle::current()).expect("client")
    }

    #[tokio::test]
    async fn upstox_is_asked_with_the_token_and_a_refusal_is_no_range() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = format!("http://{}/quotes", listener.local_addr().expect("addr"));
        let serving = tokio::spawn(async move {
            let mut asked = Vec::new();
            for status in ["200 OK", "401 Unauthorized"] {
                let (mut stream, _) = listener.accept().await.expect("accept");
                let mut request = String::new();
                while !request.contains("\r\n\r\n") {
                    let mut part = [0; 4096];
                    let read = stream.read(&mut part).await.expect("read");
                    request.push_str(std::str::from_utf8(&part[..read]).expect("text"));
                }
                asked.push(request);
                let answer = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{GOOD}",
                    GOOD.len()
                );
                stream.write_all(answer.as_bytes()).await.expect("write");
            }
            asked
        });
        let limits = limits(&url);
        let token = AccessToken::new("a-token");
        assert_eq!(limits.ask(&token, KEY).await, Some((d("42.5"), d("63.7"))));
        assert_eq!(limits.ask(&token, KEY).await, None);
        let asked = serving.await.expect("served");
        assert!(asked[0].starts_with("GET /quotes?instrument_key=NSE_EQ%7CINE848E01016 "));
        assert!(asked[0].contains("authorization: Bearer a-token"));
    }

    #[tokio::test]
    async fn a_range_is_kept_for_a_minute() {
        let limits = limits("http://127.0.0.1:9/");
        let now = Instant::now();
        let range = (d("1"), d("2"));
        assert_eq!(limits.kept(KEY, now), None);
        limits.keep(KEY, range, now);
        assert_eq!(limits.kept(KEY, now + KEEP / 2), Some(range));
        assert_eq!(limits.kept(KEY, now + KEEP), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn nothing_is_known_with_no_account_signed_in_and_no_list() {
        let limits = limits("http://127.0.0.1:9/");
        assert_eq!(limits.measures("NHPC"), None);
        let known = tokio::task::spawn_blocking(move || limits.range(KEY))
            .await
            .expect("joined");
        assert_eq!(known, None);
    }
}
