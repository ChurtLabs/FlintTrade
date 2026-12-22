//! Each exchange's holidays for the engine's market calendar, from Flask.
//!
//! Flask's `GET /api/v1/holidays?exchange=<NSE|BSE>&year=<year>` reads the
//! broker's exchange calendar. Its answer is taken only when it is the
//! broker's own list for exactly that exchange and year: a `source` field
//! (Flask's empty fallback when the broker could not be read), an empty
//! list, a count that disagrees or a date that does not read refuses it,
//! and the exchange then reads as closed until a later fetch succeeds
//! ([`flinttrade_engine::market::LoadedMarket`]).

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use flinttrade_engine::market::{Exchange, LoadedMarket};
use http_body_util::{BodyExt as _, Empty, Limited};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde_json::Value;
use time::Date;
use time::format_description::well_known::Iso8601;

use crate::prices::hub::Clock;

/// How often the lists are read again once both are held.
pub const REFRESH: Duration = Duration::from_secs(6 * 60 * 60);
/// How soon a list that could not be read is tried again.
pub const RETRY: Duration = Duration::from_secs(5 * 60);
/// How long one fetch may take.
const CALL_LIMIT: Duration = Duration::from_secs(30);
/// The most bytes read of an answer.
const ANSWER_LIMIT: usize = 1 << 20;

/// The holidays an answer gives for `exchange` and `year`, or `None` when
/// it is not the broker's own list for exactly those.
#[must_use]
pub fn holidays_of(answer: &Value, exchange: Exchange, year: i32) -> Option<BTreeSet<Date>> {
    let ok = answer.get("status")?.as_str()? == "success"
        && answer.get("source").is_none()
        && answer.get("exchange")?.as_str()? == exchange.code()
        && answer.get("year")?.as_i64()? == i64::from(year);
    if !ok {
        return None;
    }
    let listed = answer.get("holidays")?.as_array()?;
    let days = listed
        .iter()
        .map(|day| Date::parse(day.as_str()?, &Iso8601::DATE).ok())
        .collect::<Option<BTreeSet<Date>>>()?;
    let count = answer.get("count")?.as_u64()?;
    let all_in_year = days.iter().all(|day| day.year() == year);
    (!days.is_empty()
        && all_in_year
        && usize::try_from(count).ok() == Some(listed.len())
        && days.len() == listed.len())
    .then_some(days)
}

/// Reads Flask's holiday lists.
#[derive(Clone)]
pub struct HolidayLink {
    addr: SocketAddr,
    client: Client<HttpConnector, Empty<Bytes>>,
}

impl std::fmt::Debug for HolidayLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HolidayLink")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

impl HolidayLink {
    /// A link to Flask on `addr`.
    #[must_use]
    pub fn new(addr: SocketAddr) -> Self {
        Self {
            addr,
            client: Client::builder(TokioExecutor::new()).build_http(),
        }
    }

    /// `exchange`'s holidays for `year`, or `None`.
    pub async fn fetch(&self, exchange: Exchange, year: i32) -> Option<BTreeSet<Date>> {
        let uri: http::Uri = format!(
            "http://{}/api/v1/holidays?exchange={}&year={year}",
            self.addr,
            exchange.code()
        )
        .parse()
        .ok()?;
        let request = http::Request::get(uri)
            .header(http::header::HOST, self.addr.to_string())
            .body(Empty::new())
            .ok()?;
        let call = async {
            let response = self.client.request(request).await.ok()?;
            if response.status() != http::StatusCode::OK {
                return None;
            }
            let body = Limited::new(response.into_body(), ANSWER_LIMIT)
                .collect()
                .await
                .ok()?
                .to_bytes();
            serde_json::from_slice::<Value>(&body).ok()
        };
        let answer = tokio::time::timeout(CALL_LIMIT, call)
            .await
            .ok()
            .flatten()?;
        holidays_of(&answer, exchange, year)
    }
}

/// Loads each exchange's list for the current year into `market`, and
/// keeps doing so, forever. A list that cannot be read drops the old one.
pub async fn keep_loaded(link: HolidayLink, market: Arc<LoadedMarket>, clock: Arc<dyn Clock>) {
    loop {
        let year = clock.now().date().year();
        let mut all = true;
        for exchange in Exchange::ALL {
            match link.fetch(exchange, year).await {
                Some(days) if market.load(exchange, year, &days).is_ok() => {}
                _ => {
                    market.forget(exchange);
                    all = false;
                }
            }
        }
        tokio::time::sleep(if all { REFRESH } else { RETRY }).await;
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use time::macros::date;

    use super::*;

    fn answer() -> Value {
        json!({
            "status": "success", "exchange": "NSE", "year": 2026,
            "holidays": ["2026-01-26", "2026-12-25"], "count": 2
        })
    }

    #[test]
    fn the_brokers_own_list_is_taken() {
        assert_eq!(
            holidays_of(&answer(), Exchange::Nse, 2026),
            Some(BTreeSet::from([
                date!(2026 - 01 - 26),
                date!(2026 - 12 - 25)
            ]))
        );
    }

    #[test]
    fn a_fallback_or_a_list_for_something_else_is_refused() {
        let cases = [
            ("source", json!("fallback")),
            ("status", json!("error")),
            ("exchange", json!("BSE")),
            ("year", json!(2027)),
            ("holidays", json!([])),
            ("holidays", json!(["2026-01-26", "26/12/2026"])),
            ("holidays", json!(["2026-01-26", "2027-01-26"])),
            ("holidays", json!(["2026-01-26", "2026-01-26"])),
            ("count", json!(3)),
            ("count", json!("2")),
        ];
        for (key, value) in cases {
            let mut answer = answer();
            answer[key] = value.clone();
            if key == "holidays" && value.as_array().is_some_and(Vec::is_empty) {
                answer["count"] = json!(0);
            }
            assert_eq!(
                holidays_of(&answer, Exchange::Nse, 2026),
                None,
                "{key} {value}"
            );
        }
        assert_eq!(holidays_of(&answer(), Exchange::Bse, 2026), None);
        assert_eq!(holidays_of(&json!([]), Exchange::Nse, 2026), None);
    }
}
