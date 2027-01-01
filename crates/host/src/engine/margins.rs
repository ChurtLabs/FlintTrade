//! What a broker would block for a contract sold first or a future, from its
//! own margin calculator, for Practice: Upstox's where an account there feeds
//! prices, and otherwise that of a broker signed in to ([`AnyMargins`]).
//!
//! It is a read: it places nothing and changes nothing. The host asks with
//! the access token a price feed already holds in memory
//! ([`crate::prices::PriceService::token_at`]), so no token is read from
//! disk for it. With no account signed in, no answer in [`CALL_LIMIT`], or
//! an answer that does not read, the margin is not known and the engine
//! opens no short.

use std::sync::Arc;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::brokers::upstox::to_upstox_product;
use flinttrade_engine::margins::{BrokerMargins, Opening};
use flinttrade_feed::model::InstrumentId;
use flinttrade_feed::subscribe::key_for;
use serde_json::{Value, json};
use tokio::runtime::Handle;

use crate::brokers::live::LiveReads;
use crate::link::AccessToken;
use crate::prices::{PriceService, upstox};

/// Upstox's margin calculator.
pub const UPSTOX_MARGIN: &str = "https://api.upstox.com/v2/charges/margin";
/// How long one question may take.
const CALL_LIMIT: Duration = Duration::from_secs(5);
/// The most bytes read of an answer.
pub(super) const ANSWER_LIMIT: usize = 64 << 10;

/// Upstox's margin calculator, asked with a signed-in account's token.
pub struct UpstoxMargins {
    prices: Arc<PriceService>,
    url: String,
    http: reqwest::Client,
    runtime: Handle,
}

impl std::fmt::Debug for UpstoxMargins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpstoxMargins").finish_non_exhaustive()
    }
}

/// The calculator's question for `opening`; `None` when Upstox has no name for
/// the contract or the product.
fn question(opening: &Opening) -> Option<Value> {
    let instrument: InstrumentId = opening.instrument.parse().ok()?;
    let mut asked = json!({
        "instrument_key": key_for(&instrument).ok()?,
        "quantity": opening.units,
        "product": to_upstox_product(opening.product).ok()?,
        "transaction_type": opening.side.code(),
    });
    if let Some(price) = opening.price {
        let price: serde_json::Number = price.normalize().to_string().parse().ok()?;
        asked["price"] = Value::Number(price);
    }
    Some(json!({ "instruments": [asked] }))
}

/// A number in rupees, exactly as the answer writes it.
pub(super) fn rupees(value: Option<&Value>) -> Option<Decimal> {
    let text = match value? {
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.trim().to_owned(),
        _ => return None,
    };
    text.parse()
        .ok()
        .or_else(|| Decimal::from_scientific(&text).ok())
}

/// The margin in an answer: the larger of what Upstox requires and what it
/// blocks in the end.
fn answered(body: &[u8]) -> Option<Decimal> {
    let body: Value = serde_json::from_slice(body).ok()?;
    if body.get("status").and_then(Value::as_str) != Some("success") {
        return None;
    }
    let data = body.get("data")?;
    let required = rupees(data.get("required_margin"))?;
    let last = rupees(data.get("final_margin"))?;
    Some(required.max(last)).filter(|margin| *margin > Decimal::ZERO)
}

impl UpstoxMargins {
    /// The calculator at `url`, asked on `runtime`. A question blocks, so
    /// the engine's routes run off the runtime's own threads.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(prices: Arc<PriceService>, url: &str, runtime: Handle) -> anyhow::Result<Self> {
        Ok(Self {
            prices,
            url: url.to_owned(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(CALL_LIMIT)
                .build()?,
            runtime,
        })
    }

    async fn ask(&self, token: &AccessToken, question: &Value) -> Option<Decimal> {
        let mut bearer =
            reqwest::header::HeaderValue::from_str(&format!("Bearer {}", token.expose())).ok()?;
        bearer.set_sensitive(true);
        let mut response = self
            .http
            .post(&self.url)
            .header(reqwest::header::AUTHORIZATION, bearer)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(question.to_string())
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
        answered(&body)
    }
}

impl BrokerMargins for UpstoxMargins {
    fn required(&self, opening: &Opening) -> Option<Decimal> {
        let question = question(opening)?;
        let token = self.prices.token_at(upstox::ADAPTER)?;
        self.runtime.block_on(self.ask(&token, &question))
    }
}

/// Upstox's figure, or that of another broker that is signed in to.
#[derive(Debug)]
pub struct AnyMargins {
    upstox: UpstoxMargins,
    others: Option<Arc<LiveReads>>,
}

impl AnyMargins {
    /// `upstox`, and after it the accounts `others` reads.
    #[must_use]
    pub const fn new(upstox: UpstoxMargins, others: Option<Arc<LiveReads>>) -> Self {
        Self { upstox, others }
    }
}

impl BrokerMargins for AnyMargins {
    fn required(&self, opening: &Opening) -> Option<Decimal> {
        (self.upstox.required(opening)).or_else(|| self.others.as_ref()?.margin_anywhere(opening))
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_core::codes::{Product, Side};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;
    use crate::link::{FlaskLink, LinkSecret};
    use crate::prices::ServiceConfig;
    use crate::prices::hub::SystemClock;
    use crate::prices::upstox::{UpstoxConnector, UpstoxFeed};

    fn sale(instrument: &str, product: Product, price: Option<&str>) -> Opening {
        Opening {
            instrument: instrument.to_owned(),
            side: Side::Sell,
            units: 65,
            product,
            price: price.map(|text| text.parse().expect("price")),
        }
    }

    #[test]
    fn the_question_names_the_contract_as_upstox_does() {
        assert_eq!(
            question(&sale("NFO:50110", Product::Nrml, Some("118.50"))),
            Some(json!({"instruments": [{
                "instrument_key": "NSE_FO|50110", "quantity": 65, "product": "D",
                "transaction_type": "SELL", "price": 118.5
            }]}))
        );
        assert_eq!(
            question(&sale("NSE:INE002A01018", Product::Mis, None)),
            Some(json!({"instruments": [{
                "instrument_key": "NSE_EQ|INE002A01018", "quantity": 65, "product": "I",
                "transaction_type": "SELL"
            }]}))
        );
        let bought = Opening {
            side: Side::Buy,
            ..sale("NFO:50110", Product::Nrml, None)
        };
        assert_eq!(
            question(&bought).expect("question")["instruments"][0]["transaction_type"],
            "BUY"
        );
        assert_eq!(question(&sale("not an id", Product::Mis, None)), None);
        assert_eq!(question(&sale("NFO:50110", Product::Mtf, None)), None);
    }

    #[test]
    fn only_a_positive_margin_in_a_good_answer_is_read() {
        let read = |text: &str| answered(text.as_bytes()).map(|margin| margin.to_string());
        assert_eq!(
            read(
                r#"{"status":"success","data":{"required_margin":158000.25,"final_margin":150000}}"#
            ),
            Some("158000.25".to_owned())
        );
        for bad in [
            r#"{"status":"error","data":{"required_margin":1,"final_margin":1}}"#,
            r#"{"status":"success","data":{"required_margin":0,"final_margin":0}}"#,
            r#"{"status":"success","data":{"required_margin":1}}"#,
            r#"{"status":"success","data":{"required_margin":null,"final_margin":1}}"#,
            r#"{"status":"success"}"#,
            "",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }

    fn margins(url: &str) -> UpstoxMargins {
        let prices = PriceService::new(
            Arc::new(FlaskLink::new(
                "127.0.0.1:9".parse().expect("addr"),
                LinkSecret::generate().expect("secret"),
            )),
            UpstoxFeed::only(Arc::new(UpstoxConnector::default())),
            Arc::new(SystemClock),
            ServiceConfig::default(),
        );
        UpstoxMargins::new(prices, url, Handle::current()).expect("client")
    }

    #[tokio::test]
    async fn upstox_is_asked_with_the_token_and_a_refusal_is_no_margin() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = format!(
            "http://{}/v2/charges/margin",
            listener.local_addr().expect("addr")
        );
        let serving = tokio::spawn(async move {
            let mut asked = Vec::new();
            let good =
                r#"{"status":"success","data":{"required_margin":97500,"final_margin":97500}}"#;
            for (status, body) in [("200 OK", good), ("401 Unauthorized", good)] {
                let (mut stream, _) = listener.accept().await.expect("accept");
                let mut request = String::new();
                while !request.contains("\"instruments\"") {
                    let mut part = [0; 4096];
                    let read = stream.read(&mut part).await.expect("read");
                    request.push_str(std::str::from_utf8(&part[..read]).expect("text"));
                }
                asked.push(request);
                let answer = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(answer.as_bytes()).await.expect("write");
            }
            asked
        });
        let margins = margins(&url);
        let question = question(&sale("NFO:50110", Product::Mis, Some("118"))).expect("question");
        let token = AccessToken::new("a-token");
        assert_eq!(
            margins.ask(&token, &question).await,
            Some(Decimal::from(97_500))
        );
        assert_eq!(margins.ask(&token, &question).await, None);
        let asked = serving.await.expect("served");
        assert!(asked[0].starts_with("POST /v2/charges/margin "));
        assert!(asked[0].contains("authorization: Bearer a-token"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn no_margin_is_known_with_no_account_signed_in() {
        let margins = margins("http://127.0.0.1:9/");
        let sale = sale("NFO:50110", Product::Mis, Some("118"));
        let known = tokio::task::spawn_blocking(move || margins.required(&sale))
            .await
            .expect("joined");
        assert_eq!(known, None);
    }
}
