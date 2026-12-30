//! What expired Practice contracts settle at: the exchange's own final level from
//! its daily file ([`DailyRoutes::final_level`]), else the closing price from
//! Upstox's daily candles.
//!
//! The file is out in the evening of the expiry day. Until it is, the contract
//! waits, for three days at most; then the close stands in.
//!
//! The close is a read, asked with the access token a price feed holds in memory
//! ([`crate::prices::hub::Hub::usable_token`]), or with the saved Upstox
//! sign-in when no price screen is open. With no account signed in, or an answer that does not read, the price is not known and the
//! contract waits for the next check.
//!
//! A holiday on the last expiry weekday of a month moves that month's expiry
//! earlier, and the symbol does not say so. So a day with no candle is only
//! taken for a day without trading once a later day has one; until then its
//! candle may just not be out yet.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use flinttrade_core::Decimal;
use flinttrade_core::practice::Expired;
use flinttrade_engine::settlement::{ClosingPrices, FinalLevel};
use serde_json::Value;
use time::Date;
use time::macros::format_description;
use tokio::runtime::Handle;

use crate::link::{AccessToken, encode};
use crate::nse_days::DailyRoutes;
use crate::prices::PriceService;

/// Upstox's candles of past days.
pub const UPSTOX_CANDLES: &str = "https://api.upstox.com/v3/historical-candle";
/// How long one question may take.
const CALL_LIMIT: Duration = Duration::from_secs(10);
/// How long the exchange is left alone after a level that was not out yet.
const ASK_AGAIN: Duration = Duration::from_secs(15 * 60);
/// The most bytes read of an answer.
const ANSWER_LIMIT: usize = 256 << 10;
/// How far before an expiry its last trading day is looked for.
const LOOK_BACK: time::Duration = time::Duration::days(10);
/// How far after it, for the day that shows the candles are out.
const LOOK_AHEAD: time::Duration = time::Duration::days(10);

/// Upstox's daily candles, asked with a signed-in account's token.
pub struct UpstoxCloses {
    /// The exchanges' daily files, and when each level not out yet was last asked for.
    daily: Option<DailyRoutes>,
    waiting: Mutex<BTreeMap<Expired, Instant>>,
    prices: Arc<PriceService>,
    base: String,
    http: reqwest::Client,
    runtime: Handle,
}

impl std::fmt::Debug for UpstoxCloses {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpstoxCloses").finish_non_exhaustive()
    }
}

/// Each day's close in an answer; `None` when any of it does not read.
fn closes(body: &[u8]) -> Option<Vec<(Date, Decimal)>> {
    let body: Value = serde_json::from_slice(body).ok()?;
    if body.get("status").and_then(Value::as_str) != Some("success") {
        return None;
    }
    let candles = body.get("data")?.get("candles")?.as_array()?;
    candles
        .iter()
        .map(|candle| {
            // Time, open, high, low, close, volume and open interest.
            let day = candle.get(0)?.as_str()?.get(..10)?;
            let day = Date::parse(day, format_description!("[year]-[month]-[day]")).ok()?;
            let close = candle.get(4)?.as_number()?.to_string();
            let close = close
                .parse()
                .or_else(|_| Decimal::from_scientific(&close))
                .ok()?;
            Some((day, close))
        })
        .collect()
}

/// The close of the last trading day up to `expiry`, once it is certain which
/// day that was.
fn close_of(days: &[(Date, Decimal)], expiry: Date) -> Option<Decimal> {
    let (day, close) = days
        .iter()
        .filter(|(day, _)| *day <= expiry)
        .max_by_key(|(day, _)| *day)?;
    let certain = *day == expiry || days.iter().any(|(later, _)| *later > expiry);
    (certain && *close > Decimal::ZERO).then_some(*close)
}

impl UpstoxCloses {
    /// The candles under `base`, asked on `runtime`. A question blocks, so
    /// the settlement runs off the runtime's own threads.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(
        daily: Option<DailyRoutes>,
        prices: Arc<PriceService>,
        base: &str,
        runtime: Handle,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            daily,
            waiting: Mutex::default(),
            prices,
            base: base.trim_end_matches('/').to_owned(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(CALL_LIMIT)
                .build()?,
            runtime,
        })
    }

    async fn ask(
        &self,
        token: &AccessToken,
        key: &str,
        expiry: Date,
        today: Date,
    ) -> Option<Decimal> {
        let from = expiry.checked_sub(LOOK_BACK)?;
        let to = today.min(expiry.checked_add(LOOK_AHEAD)?);
        let mut bearer =
            reqwest::header::HeaderValue::from_str(&format!("Bearer {}", token.expose())).ok()?;
        bearer.set_sensitive(true);
        let mut response = self
            .http
            .get(format!("{}/{}/days/1/{to}/{from}", self.base, encode(key)))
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
        close_of(&closes(&body)?, expiry)
    }
}

impl ClosingPrices for UpstoxCloses {
    fn final_level(&self, expired: &Expired, _today: Date) -> FinalLevel {
        let Some(daily) = self.daily.as_ref() else {
            return FinalLevel::Unavailable;
        };
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        let asked = waiting.get(expired).copied();
        if asked.is_some_and(|asked| asked.elapsed() < ASK_AGAIN) {
            return FinalLevel::Later;
        }
        let ask = daily.final_level(&expired.exchange, &expired.underlying, expired.expiry);
        let level = self.runtime.block_on(ask);
        if level == FinalLevel::Later {
            waiting.insert(expired.clone(), Instant::now());
        } else {
            waiting.remove(expired);
        }
        level
    }

    fn close_on(&self, key: &str, expiry: Date, today: Date) -> Option<Decimal> {
        let token = self
            .prices
            .hubs()
            .into_iter()
            .find_map(|(_, hub)| hub.usable_token())?;
        self.runtime.block_on(self.ask(&token, key, expiry, today))
    }
}

#[cfg(test)]
mod tests {
    use time::macros::date;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;
    use crate::link::{FlaskLink, LinkSecret};
    use crate::prices::ServiceConfig;
    use crate::prices::hub::SystemClock;
    use crate::prices::source::UpstoxConnector;

    fn answer(days: &[(&str, &str)]) -> String {
        let candles: Vec<String> = days
            .iter()
            .map(|(day, close)| format!(r#"["{day}T00:00:00+05:30",1,2,1,{close},0,0]"#))
            .collect();
        format!(
            r#"{{"status":"success","data":{{"candles":[{}]}}}}"#,
            candles.join(",")
        )
    }

    fn close(days: &[(&str, &str)], expiry: Date) -> Option<String> {
        close_of(&closes(answer(days).as_bytes())?, expiry).map(|close| close.to_string())
    }

    #[test]
    fn the_expiry_days_own_close_is_taken_in_any_order() {
        let days = [
            ("2026-12-29", "26012.35"),
            ("2026-12-28", "25950.1"),
            ("2026-12-30", "26100"),
        ];
        assert_eq!(
            close(&days, date!(2026 - 12 - 29)).as_deref(),
            Some("26012.35")
        );
    }

    #[test]
    fn a_missing_day_is_a_holiday_only_once_a_later_day_is_out() {
        let expiry = date!(2026 - 12 - 29);
        let before = [("2026-12-28", "25950.1")];
        assert_eq!(close(&before, expiry), None);
        let after = [("2026-12-28", "25950.1"), ("2026-12-30", "26100")];
        assert_eq!(close(&after, expiry).as_deref(), Some("25950.1"));
        assert_eq!(close(&[("2026-12-30", "26100")], expiry), None);
    }

    #[test]
    fn an_answer_that_does_not_read_gives_no_price() {
        let expiry = date!(2026 - 12 - 29);
        assert_eq!(close(&[("2026-12-29", "0")], expiry), None);
        for bad in [
            r#"{"status":"error","data":{"candles":[]}}"#,
            r#"{"status":"success"}"#,
            r#"{"status":"success","data":{"candles":[["2026-12-29",1,2,1,null]]}}"#,
            r#"{"status":"success","data":{"candles":[["x",1,2,1,3]]}}"#,
            "",
        ] {
            assert_eq!(closes(bad.as_bytes()), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn upstox_is_asked_for_the_days_around_the_expiry_with_the_token() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}/v3", listener.local_addr().expect("addr"));
        let serving = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let mut request = String::new();
            while !request.contains("\r\n\r\n") {
                let mut part = [0; 4096];
                let read = stream.read(&mut part).await.expect("read");
                request.push_str(std::str::from_utf8(&part[..read]).expect("text"));
            }
            let body = answer(&[("2026-12-29", "26012.35")]);
            let text = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(text.as_bytes()).await.expect("write");
            request
        });
        let prices = PriceService::new(
            Arc::new(FlaskLink::new(
                "127.0.0.1:9".parse().expect("addr"),
                LinkSecret::generate().expect("secret"),
            )),
            Arc::new(UpstoxConnector::default()),
            Arc::new(SystemClock),
            ServiceConfig::default(),
        );
        let closes = UpstoxCloses::new(None, prices, &base, Handle::current()).expect("client");
        let price = closes
            .ask(
                &AccessToken::new("a-token"),
                "NSE_INDEX|Nifty 50",
                date!(2026 - 12 - 29),
                date!(2026 - 12 - 30),
            )
            .await;
        assert_eq!(price, Some("26012.35".parse().expect("price")));
        let asked = serving.await.expect("served");
        assert!(
            asked.starts_with("GET /v3/NSE_INDEX%7CNifty%2050/days/1/2026-12-30/2026-12-19 "),
            "{asked}"
        );
        assert!(asked.contains("authorization: Bearer a-token"));
    }
}
