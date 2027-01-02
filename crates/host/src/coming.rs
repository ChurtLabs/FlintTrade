//! What is coming for shares: ex-days with the last day to buy, results
//! days, and companies going public.
//!
//! - `GET /api/v1/prices/calendar?from=2026-12-30&to=2027-01-29`: from NSE's
//!   daily files ([`DailyRoutes`]), for every company
//! - `GET /api/v1/prices/ipos?status=open`: Upstox's list, asked with the
//!   token of an account that is signed in ([`PriceService`] holds it)
//! - `GET /api/v1/prices/ipo?id=<id>`: one of them, with its dates
//!
//! All are reads. Nothing here applies for an IPO, and no unofficial price
//! of one before it lists is given.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use flinttrade_core::Decimal;
use flinttrade_core::data::nse_events::EventKind;
use flinttrade_engine::Response as Answer;
use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::session::{Session, session};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};
use time::format_description::well_known::Iso8601;
use time::{Date, Duration, Weekday};

use crate::engine;
use crate::holidays::Holidays;
use crate::link::decode;
use crate::listed::{refuse, success};
use crate::nse_days::{DailyRoutes, told};
use crate::prices::PriceService;
use crate::prices::hub::Clock;
use crate::prices::query;
use crate::reply::Body;
use crate::upstox::{Fault, Upstox, number};

/// The calendar's path.
pub const CALENDAR_PATH: &str = "/api/v1/prices/calendar";
/// The IPO list's path.
pub const IPOS_PATH: &str = "/api/v1/prices/ipos";
/// One IPO's path.
pub const IPO_PATH: &str = "/api/v1/prices/ipo";
/// The most days in one calendar.
const DAYS: i64 = 92;
/// How far back NSE's lists are read. It lists an action daily until its
/// ex-day, but a board meeting once.
const TOLD: Duration = Duration::days(30);
/// The most days looked back over for one with trading.
const LOOK_BACK: usize = 10;
/// The most IPOs Upstox gives at once.
const PAGE: usize = 30;
/// The most pages read of one list.
const PAGES: u64 = 4;
/// The most bytes read of an answer.
const ANSWER_LIMIT: usize = 1 << 20;
/// The longest id of an IPO.
const ID: usize = 120;

fn refused(fault: Fault) -> Answer {
    let (status, code) = match fault {
        Fault::Unavailable => (StatusCode::BAD_GATEWAY, "ipos_unavailable"),
        Fault::SignIn => (StatusCode::CONFLICT, "ipos_sign_in_needed"),
        Fault::TooMany => (StatusCode::TOO_MANY_REQUESTS, "ipos_busy"),
        Fault::None => (StatusCode::NOT_FOUND, "no_ipo"),
    };
    refuse(status, code)
}

/// The last day with trading before `day`, by the days `closed` says NSE is
/// shut in a year; `None` when a year it needs is not known.
fn session_before(day: Date, closed: impl Fn(i32, Date) -> Option<bool>) -> Option<Date> {
    let mut at = day;
    for _ in 0..LOOK_BACK {
        at = at.previous_day()?;
        if matches!(at.weekday(), Weekday::Saturday | Weekday::Sunday) {
            continue;
        }
        if !closed(at.year(), at)? {
            return Some(at);
        }
    }
    None
}

/// A text of `row`; `None` when it has none.
fn text<'a>(row: &'a Value, name: &str) -> Option<&'a str> {
    let text = row.get(name)?.as_str()?.trim();
    (!text.is_empty()).then_some(text)
}

/// A day of `row` as it was written; `None` when it is not one.
fn day<'a>(row: &'a Value, name: &str) -> Option<&'a str> {
    text(row, name).filter(|text| Date::parse(text, &Iso8601::DATE).is_ok())
}

/// An amount of `row` over zero. Upstox gives 0 for one not told yet.
fn amount(row: &Value, name: &str) -> Option<String> {
    let amount = number(row.get(name)?)?;
    (amount > Decimal::ZERO).then(|| amount.normalize().to_string())
}

/// How many times over the shares were asked for.
fn asked_for(row: &Value) -> Option<String> {
    // Its examples write it as text, and other amounts as numbers.
    let times: Decimal = match row.get("total_subscription")? {
        Value::String(text) => text.parse().ok()?,
        other => number(other)?,
    };
    (times >= Decimal::ZERO).then(|| times.normalize().to_string())
}

/// What a list gives of one IPO; `None` for a row without an id or a name.
fn ipo(row: &Value) -> Option<Value> {
    let kind = match text(row, "issue_type") {
        Some("regular") => Some("main"),
        Some("sme") => Some("sme"),
        _ => None,
    };
    Some(json!({
        "id": text(row, "id").filter(|id| is_id(id))?,
        "name": text(row, "name")?,
        "symbol": text(row, "symbol"),
        "status": text(row, "status"),
        "board": kind,
        "industry": text(row, "industry"),
        "crore": amount(row, "issue_size"),
        "lowest": amount(row, "minimum_price"),
        "highest": amount(row, "maximum_price"),
        "opens": day(row, "bidding_start_date"),
        "closes": day(row, "bidding_end_date"),
        "times_asked": asked_for(row),
    }))
}

/// What is told of one IPO by itself.
fn details(row: &Value) -> Option<Value> {
    let mut found = ipo(row)?;
    let dates = row.get("timeline").unwrap_or(&Value::Null);
    let more = json!({
        "lot": row.get("lot_size").and_then(Value::as_u64).filter(|lot| *lot > 0),
        "least": row.get("minimum_quantity").and_then(Value::as_u64).filter(|least| *least > 0),
        "face_value": amount(row, "face_value"),
        "listing_price": amount(row, "listing_price"),
        "exchanges": text(row, "listing_exchange"),
        "allotted": day(dates, "allotment_date"),
        "refunds": day(dates, "refund_initiation_date"),
        "lists": day(dates, "listing_date"),
        "registrar": row.get("registrar_info").and_then(|registrar| text(registrar, "name")),
    });
    if let (Value::Object(found), Value::Object(more)) = (&mut found, more) {
        found.extend(more);
    }
    Some(found)
}

/// Whether `id` can go into an address as it is.
fn is_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= ID
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// The routes.
#[derive(Clone)]
pub struct ComingRoutes {
    daily: DailyRoutes,
    holidays: Arc<Holidays>,
    upstox: Upstox,
    clock: Arc<dyn Clock>,
    verifier: Arc<JwtVerifier>,
}

impl std::fmt::Debug for ComingRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ComingRoutes").finish_non_exhaustive()
    }
}

impl ComingRoutes {
    /// The routes over NSE's files in `daily` and Upstox at `base`, for the
    /// operator of the workspace at `root`. `holidays` says when NSE is shut
    /// and `prices` holds the token.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(
        base: &str,
        (daily, holidays): (DailyRoutes, Arc<Holidays>),
        prices: Arc<PriceService>,
        clock: Arc<dyn Clock>,
        root: &Path,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            daily,
            holidays,
            upstox: Upstox::new(base, prices)?,
            clock,
            verifier: Arc::new(engine::verifier(root)),
        })
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        method == Method::GET && [CALENDAR_PATH, IPOS_PATH, IPO_PATH].contains(&path)
    }

    /// Answers one of the routes for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let text = request.uri().query().map(str::to_owned);
        let request = match engine::read(request, &peer.ip().to_string()).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let path = request.path.clone();
        let verifier = Arc::clone(&self.verifier);
        // The session check reads files, so off the runtime.
        let signed_in = tokio::task::spawn_blocking(move || {
            session(verifier.as_ref(), &request)
                .is_some_and(|session| Session::is_full_session(&session))
        })
        .await
        .unwrap_or(false);
        let values = query(text.as_deref());
        engine::answer(if !signed_in {
            refuse(StatusCode::UNAUTHORIZED, "Unauthorized")
        } else if path == CALENDAR_PATH {
            self.calendar(values.as_ref()).await
        } else if path == IPOS_PATH {
            self.ipos(values.as_ref()).await
        } else {
            self.ipo(values.as_ref()).await
        })
    }

    async fn calendar(&self, values: Option<&BTreeMap<String, String>>) -> Answer {
        let asked = |name| {
            let text = decode(values?.get(name)?, true)?;
            Date::parse(&text, &Iso8601::DATE).ok()
        };
        let (Some(from), Some(to)) = (asked("from"), asked("to")) else {
            return refuse(StatusCode::BAD_REQUEST, "calendar_invalid");
        };
        if from > to || (to - from).whole_days() >= DAYS {
            return refuse(StatusCode::BAD_REQUEST, "calendar_invalid");
        }
        let today = self.clock.now().date();
        let Some((found, missing)) = self.daily.coming((from, to), (today - TOLD, today)).await
        else {
            return refuse(StatusCode::INTERNAL_SERVER_ERROR, "events_not_kept");
        };
        let shut = |year, day| {
            let days = self.holidays.days("NSE", year)?;
            Some(days.contains(&day))
        };
        let events = found
            .iter()
            .filter(|told| !told.replaced)
            .filter(|told| match told.event.kind {
                EventKind::Action => true,
                EventKind::Meeting => told.event.is_for_results(),
                EventKind::Results => false,
            })
            .map(|found| {
                let mut row = told(found);
                row["symbol"] = json!(found.event.symbol);
                if found.event.kind == EventKind::Action {
                    let last = found.event.day.and_then(|day| session_before(day, shut));
                    row["buy_by"] = json!(last.map(|day| day.to_string()));
                }
                row
            })
            .collect::<Vec<_>>();
        success(&json!({
            "events": events,
            "missing": missing.iter().map(ToString::to_string).collect::<Vec<_>>(),
        }))
    }

    async fn ipos(&self, values: Option<&BTreeMap<String, String>>) -> Answer {
        let status = values
            .and_then(|values| values.get("status"))
            .map(String::as_str);
        let Some(status @ ("upcoming" | "open" | "closed" | "listed")) = status else {
            return refuse(StatusCode::BAD_REQUEST, "ipos_invalid");
        };
        match self.list(status).await {
            Ok((ipos, more)) => success(&json!({"status": status, "ipos": ipos, "more": more})),
            Err(fault) => refused(fault),
        }
    }

    /// The IPOs at `status`, and whether Upstox has more than were read.
    async fn list(&self, status: &str) -> Result<(Vec<Value>, bool), Fault> {
        let token = self.upstox.token()?;
        let mut found = Vec::new();
        for page in 1..=PAGES {
            let path = format!("/v2/ipos?status={status}&page_number={page}&records={PAGE}");
            let answer = self.upstox.get(&path, &token, ANSWER_LIMIT).await?;
            let answer = read(&answer).ok_or(Fault::Unavailable)?;
            let rows = answer["data"].as_array().ok_or(Fault::Unavailable)?;
            found.extend(rows.iter().filter_map(ipo));
            let pages = answer["meta_data"]["page"]["total_pages"].as_u64();
            if pages.is_none_or(|pages| page >= pages) {
                return Ok((found, false));
            }
        }
        Ok((found, true))
    }

    async fn ipo(&self, values: Option<&BTreeMap<String, String>>) -> Answer {
        let id = values
            .and_then(|values| values.get("id"))
            .filter(|id| is_id(id));
        let Some(id) = id else {
            return refuse(StatusCode::BAD_REQUEST, "ipos_invalid");
        };
        let found = async {
            let token = self.upstox.token()?;
            let path = format!("/v2/ipos/{id}");
            let answer = self.upstox.get(&path, &token, ANSWER_LIMIT).await?;
            let answer = read(&answer).ok_or(Fault::Unavailable)?;
            details(&answer["data"]).ok_or(Fault::Unavailable)
        };
        match found.await {
            Ok(ipo) => success(&ipo),
            Err(fault) => refused(fault),
        }
    }
}

fn read(answer: &[u8]) -> Option<Value> {
    let answer: Value = serde_json::from_slice(answer).ok()?;
    (answer.get("status")? == "success").then_some(answer)
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    #[test]
    fn the_last_day_to_buy_skips_weekends_and_holidays() {
        let shut = |year, day| (year == 2026).then(|| day == date!(2026 - 12 - 25));
        // Monday the 28th: Friday is Christmas.
        let last = session_before(date!(2026 - 12 - 28), shut);
        assert_eq!(last, Some(date!(2026 - 12 - 24)));
        let last = session_before(date!(2026 - 12 - 31), shut);
        assert_eq!(last, Some(date!(2026 - 12 - 30)));
        // 1 January 2027 may be a holiday; nobody has told.
        assert_eq!(session_before(date!(2027 - 1 - 4), shut), None);
    }

    #[test]
    fn an_ipo_shows_no_price_until_one_is_told() {
        let row = json!({
            "id": "a-b-ipo", "name": "A B", "issue_type": "sme", "issue_size": 40.5,
            "minimum_price": 0, "maximum_price": 0, "bidding_start_date": "2027-01-05",
            "bidding_end_date": "soon", "total_subscription": "1.270",
        });
        let found = ipo(&row).expect("reads");
        assert_eq!(found["lowest"], Value::Null);
        assert_eq!(found["crore"], "40.5");
        assert_eq!(found["board"], "sme");
        assert_eq!(found["opens"], "2027-01-05");
        assert_eq!(found["closes"], Value::Null);
        assert_eq!(found["times_asked"], "1.27");
        let mut bad = row;
        bad["total_subscription"] = json!(1.27);
        assert_eq!(ipo(&bad).expect("reads")["times_asked"], "1.27");
        bad["id"] = json!("../orders");
        assert_eq!(ipo(&bad), None);
    }
}
