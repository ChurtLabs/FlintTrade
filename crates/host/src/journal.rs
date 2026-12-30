//! What the journal and the safety log read, where no Flask runs: the
//! Practice account's fills, those made at the brokers, the note of each day
//! and the audit log. The
//! answers have the shape of Flask's.
//!
//! What can't be read is refused, never answered as an empty list.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::journal::notes;
use flinttrade_engine::session::Session;
use flinttrade_engine::signin::scopes;
use flinttrade_store::Workspace;
use flinttrade_store::audit_chain::AuditChain;
use flinttrade_store::broker_trades::{self, BrokerTradesDb};
use flinttrade_store::journal::JournalDb;
use flinttrade_store::practice::{journal_fills, practice_path};
use flinttrade_store::pyjson;
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde::Serialize;
use serde_json::{Value, json};
use time::macros::format_description;
use time::{Date, OffsetDateTime};

use crate::engine;
use crate::link::decode;
use crate::local::{SignedIn, refuse};
use crate::prices::query;
use crate::proxy::Body;

const FILLS: &str = "/api/v1/trades/journal";
const NOTES: &str = "/api/v1/journal/notes/";
const EVENTS: &str = "/v1/audit/events";
/// What a session needs to read the audit log.
const AUDIT_SCOPE: &str = "admin.audit.read";

type Refused = (StatusCode, String);

/// The trade journal and audit log routes.
pub struct JournalRoutes {
    root: PathBuf,
    signed_in: SignedIn,
}

impl std::fmt::Debug for JournalRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JournalRoutes").finish_non_exhaustive()
    }
}

impl JournalRoutes {
    /// The journal and audit log of `workspace`.
    #[must_use]
    pub fn new(workspace: &Workspace) -> Self {
        Self {
            root: workspace.root().to_path_buf(),
            signed_in: SignedIn::new(workspace.root()),
        }
    }

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        matches!(path, FILLS | EVENTS)
            || path
                .strip_prefix(NOTES)
                .is_some_and(|day| !day.is_empty() && !day.contains('/'))
    }

    /// Answers a journal or audit log route.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let asked = Asked::parse(request.uri().query());
        let read = self.signed_in.read_change(request, peer, &Method::PUT);
        let (request, session) = match read.await {
            Ok(read) => read,
            Err(refused) => return *refused,
        };
        let root = self.root.clone();
        let answered = tokio::task::spawn_blocking(move || {
            let today = IstDateTime::from_offset(OffsetDateTime::now_utc()).date();
            answer(&root, &request, &session, &asked?, today)
        })
        .await;
        let answered = answered.unwrap_or_else(|_| {
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Internal server error".to_owned(),
            ))
        });
        engine::answer(match answered {
            Ok(data) => flinttrade_engine::Response::new(
                StatusCode::OK,
                json!({"status": "success", "data": data}),
            ),
            Err((status, message)) => refuse(status, &message),
        })
    }
}

fn answer(
    root: &Path,
    request: &flinttrade_engine::Request,
    session: &Session,
    asked: &Asked,
    today: Date,
) -> Result<Value, Refused> {
    let changing = request.method == Method::PUT;
    if let Some(day) = request.path.strip_prefix(NOTES) {
        return if changing {
            save_note(root, day, &request.body)
        } else {
            note(root, day)
        };
    }
    if changing {
        return Err((
            StatusCode::METHOD_NOT_ALLOWED,
            "Method not allowed".to_owned(),
        ));
    }
    if request.path == EVENTS {
        if !scopes(&session.claims).iter().any(|has| has == AUDIT_SCOPE) {
            return Err((
                StatusCode::FORBIDDEN,
                format!("missing required scope: {AUDIT_SCOPE}"),
            ));
        }
        events(root, asked, today)
    } else {
        fills(root, session, asked, today)
    }
}

/// The query's values by name. One sent empty counts as left out.
#[derive(Debug, Default)]
struct Asked(BTreeMap<String, String>);

impl Asked {
    fn parse(text: Option<&str>) -> Result<Self, Refused> {
        let unread = || bad("The query can't be read");
        query(text)
            .ok_or_else(unread)?
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(name, value)| Ok((name, decode(&value, true).ok_or_else(unread)?)))
            .collect::<Result<_, _>>()
            .map(Self)
    }

    fn text(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    fn day(&self, name: &str) -> Result<Option<Date>, Refused> {
        self.text(name).map(day).transpose()
    }

    /// A count from `least` to `most`, or `otherwise` when left out.
    fn count(
        &self,
        name: &str,
        otherwise: usize,
        least: usize,
        most: usize,
    ) -> Result<usize, Refused> {
        let Some(text) = self.text(name) else {
            return Ok(otherwise);
        };
        let asked: i64 = text
            .trim()
            .parse()
            .map_err(|_| bad(&format!("{name} must be an integer")))?;
        // Below zero is the least there is.
        Ok(usize::try_from(asked).unwrap_or(0).clamp(least, most))
    }
}

fn bad(message: &str) -> Refused {
    (StatusCode::BAD_REQUEST, message.to_owned())
}

/// What was asked for is there but can't be read or kept now. The reason goes to
/// the log and not to the caller, as it can name files.
fn unavailable(message: &str, error: &dyn std::fmt::Display) -> Refused {
    eprintln!("flinttrade-host: {message}: {error}");
    (StatusCode::SERVICE_UNAVAILABLE, message.to_owned())
}

fn day(text: &str) -> Result<Date, Refused> {
    Some(text)
        .filter(|text| notes::valid_date(text))
        .and_then(|text| Date::parse(text, format_description!("[year]-[month]-[day]")).ok())
        .ok_or_else(|| bad("Date must be in YYYY-MM-DD format"))
}

/// The Practice account's fills, or with `mode=live` those made at the
/// brokers, which a session with Live unlocked is given unasked. Without a
/// first day, today's; without a last one, the first day's.
fn fills(root: &Path, session: &Session, asked: &Asked, today: Date) -> Result<Value, Refused> {
    // Practice results are never shown among real ones.
    let live = match asked.text("mode") {
        None => session.live_unlocked(),
        Some("live") => true,
        Some("practice") => false,
        Some(_) => return Err(bad("mode must be live or practice")),
    };
    let (first, last) = match (asked.day("start_date")?, asked.day("end_date")?) {
        (None, _) => (today, today),
        (Some(first), last) => (first, last.unwrap_or(first)),
    };
    let limit = asked.count("limit", 100, 0, 1000)?;
    let strategy = asked.text("strategy");
    if live {
        let fills = BrokerTradesDb::open(&root.join(broker_trades::DB_NAME))
            .and_then(|mut db| db.journal(first, last))
            .map_err(|error| unavailable("Your brokers' trades can't be read", &error))?;
        // No broker says which strategy a trade came from.
        return Ok(page(fills, limit, |_| strategy.is_none()));
    }
    let fills = journal_fills(&practice_path(root), first, last, strategy)
        .map_err(|error| unavailable("The Practice trades can't be read", &error))?;
    Ok(page(fills, limit, |_| true))
}

/// The first `limit` of the `fills` to show, and how many there are.
fn page<T: Serialize>(mut fills: Vec<T>, limit: usize, shown: impl Fn(&T) -> bool) -> Value {
    fills.retain(shown);
    let total = fills.len();
    fills.truncate(limit);
    json!({"trades": fills, "total": total})
}

fn journal(root: &Path) -> Result<JournalDb, Refused> {
    JournalDb::open(&root.join("journal.sqlite"))
        .and_then(|journal| journal.initialise().map(|()| journal))
        .map_err(|error| unavailable("The journal can't be opened", &error))
}

/// One day's note, empty when there is none.
fn note(root: &Path, text: &str) -> Result<Value, Refused> {
    day(text)?;
    let note = journal(root)?
        .daily_note(text)
        .map_err(|error| unavailable("The note can't be read", &error))?;
    Ok(match note {
        Some(note) => {
            json!({"date": note.date, "content": note.content, "updated_at": note.updated_at})
        }
        None => json!({"date": text, "content": "", "updated_at": null}),
    })
}

/// Saves one day's note. An empty one is deleted.
fn save_note(root: &Path, text: &str, body: &[u8]) -> Result<Value, Refused> {
    day(text)?;
    let body: Value = serde_json::from_slice(body).unwrap_or_default();
    let body = body
        .as_object()
        .ok_or_else(|| bad("Request body must be a JSON object"))?;
    let content = body
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("content must be a string"))?;
    if !notes::content_fits(content) {
        return Err(bad("content exceeds the 100,000-character limit"));
    }
    let updated_at = journal(root)?
        .upsert_daily_note(text, content)
        .map_err(|error| unavailable("The note can't be saved", &error))?;
    Ok(json!({"date": text, "content": content, "updated_at": updated_at}))
}

/// One day of the audit log, newest first.
fn events(root: &Path, asked: &Asked, today: Date) -> Result<Value, Refused> {
    let day = asked.day("date")?.unwrap_or(today);
    let limit = asked.count("limit", 50, 1, 500)?;
    let offset = asked.count("offset", 0, 0, usize::MAX)?;
    let records = AuditChain::for_workspace(root)
        .and_then(|chain| chain.day(day))
        .map_err(|error| unavailable("The audit log can't be read", &error))?;
    let page = records.iter().rev().skip(offset).take(limit);
    Ok(json!({"logs": page.map(event).collect::<Vec<_>>(), "total": records.len()}))
}

/// One record as the log shows it. What a record does not say is empty, or 0.
fn event(record: &pyjson::Value) -> Value {
    let text = |name| match record.get(name) {
        Some(pyjson::Value::Str(text) | pyjson::Value::Int(text)) => text.as_str(),
        _ => "",
    };
    // An order's record holds its amounts as text.
    let number = |name| match record.get(name) {
        Some(pyjson::Value::Float(value)) => *value,
        _ => text(name).trim().parse().unwrap_or_default(),
    };
    let finite = |value: f64| if value.is_finite() { value } else { 0.0 };
    json!({
        "timestamp": text("ts"),
        "event_type": text("event_type"),
        "strategy": text("strategy"),
        "symbol": text("symbol"),
        "exchange": text("exchange"),
        "action": text("action"),
        "quantity": finite(number("quantity")),
        "price": finite(number("price")),
        "layer": text("layer"),
        "verdict": text("verdict"),
        "reason": text("reason"),
    })
}

#[cfg(test)]
mod tests {
    use flinttrade_core::codes::Side;
    use flinttrade_store::broker_trades::{AccountDay, BrokerFill, Opening};
    use flinttrade_store::pyjson::Value as Kept;
    use flinttrade_view::engine::{AuditDay, DailyNote, JournalPage};
    use time::macros::{date, datetime};

    use super::*;

    const TODAY: Date = date!(2026 - 12 - 30);

    fn session(claims: Value) -> Session {
        let Value::Object(claims) = claims else {
            panic!("claims are an object")
        };
        Session { claims }
    }

    fn ask(root: &Path, method: Method, target: &str, body: &str) -> Result<Value, Refused> {
        ask_as(root, &session(json!({})), method, target, body)
    }

    fn ask_as(
        root: &Path,
        session: &Session,
        method: Method,
        target: &str,
        body: &str,
    ) -> Result<Value, Refused> {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        assert!(JournalRoutes::serves(path), "{path}");
        let request =
            flinttrade_engine::Request::new(method, path, http::HeaderMap::new(), body.into(), "");
        answer(root, &request, session, &Asked::parse(Some(query))?, TODAY)
    }

    fn get<T: serde::de::DeserializeOwned>(root: &Path, target: &str) -> T {
        let told = ask(root, Method::GET, target, "").expect("answered");
        serde_json::from_value(told).expect("the desk reads it")
    }

    fn refusal(told: Result<Value, Refused>) -> (u16, String) {
        let (status, message) = told.expect_err("refused");
        (status.as_u16(), message)
    }

    /// The Practice account Python left in the store's tests.
    fn with_practice(root: &Path) {
        let kept = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../store/tests/fixtures/practice/state.sqlite");
        std::fs::create_dir_all(root.join("sandbox")).expect("folder");
        std::fs::copy(kept, root.join("sandbox/state.sqlite")).expect("copy");
    }

    #[test]
    fn a_note_is_kept_until_it_is_emptied() {
        let folder = tempfile::tempdir().expect("tempdir");
        let (root, path) = (folder.path(), "/api/v1/journal/notes/2026-12-30");
        let none = DailyNote {
            date: "2026-12-30".to_owned(),
            content: String::new(),
            updated_at: None,
        };
        assert_eq!(get::<DailyNote>(root, path), none);

        ask(root, Method::PUT, path, r#"{"content":"Held too long."}"#).expect("saved");
        let kept: DailyNote = get(root, path);
        assert_eq!(kept.content, "Held too long.");
        assert!(kept.updated_at.is_some());

        ask(root, Method::PUT, path, r#"{"content":""}"#).expect("deleted");
        assert_eq!(get::<DailyNote>(root, path), none);
    }

    #[test]
    fn a_note_that_cannot_be_kept_is_refused() {
        let folder = tempfile::tempdir().expect("tempdir");
        let put = |day: &str, body: &str| {
            refusal(ask(
                folder.path(),
                Method::PUT,
                &format!("{NOTES}{day}"),
                body,
            ))
        };
        for day in ["2026-02-30", "today", "20261230"] {
            assert_eq!(put(day, r#"{"content":"a"}"#).0, 400, "{day}");
        }
        for body in ["", "[]", "{}", r#"{"content":1}"#] {
            assert_eq!(put("2026-12-30", body).0, 400, "{body}");
        }
        let long = json!({"content": "a".repeat(100_001)}).to_string();
        assert!(put("2026-12-30", &long).1.contains("100,000"));
    }

    #[test]
    fn it_lists_the_practice_fills() {
        let folder = tempfile::tempdir().expect("tempdir");
        let root = folder.path();
        // Nothing traded yet is an answer.
        assert_eq!(get::<JournalPage>(root, FILLS).total, 0);

        with_practice(root);
        let range = format!("{FILLS}?start_date=2020-01-01&end_date=2030-01-01");
        let all: JournalPage = get(root, &range);
        assert!(all.total > 1, "{all:?}");
        assert_eq!(all.trades.len() as u64, all.total);
        let one: JournalPage = get(root, &format!("{range}&limit=1"));
        assert_eq!((one.trades.len(), one.total), (1, all.total));
        assert_eq!(one.trades[0], all.trades[0]);
        let other: JournalPage = get(root, &format!("{range}&strategy=not+there"));
        assert_eq!(other.total, 0);

        let wrong = refusal(ask(root, Method::GET, &format!("{FILLS}?limit=all"), ""));
        assert_eq!(wrong, (400, "limit must be an integer".to_owned()));
        let put = refusal(ask(root, Method::PUT, FILLS, "{}"));
        assert_eq!(put.0, 405);
    }

    #[test]
    fn practice_never_stands_in_for_live() {
        let folder = tempfile::tempdir().expect("tempdir");
        with_practice(folder.path());
        let live = session(json!({"mode": "live", "live_mode_unlocked": true}));
        let range = format!("{FILLS}?start_date=2020-01-01&end_date=2030-01-01");
        let told = ask_as(folder.path(), &live, Method::GET, &range, "").expect("answered");
        assert_eq!(told, json!({"trades": [], "total": 0}));
        let practice = format!("{range}&mode=practice");
        let told = ask_as(folder.path(), &live, Method::GET, &practice, "").expect("answered");
        assert_ne!(told["total"], 0);
        let wrong = refusal(ask(
            folder.path(),
            Method::GET,
            &format!("{FILLS}?mode=paper"),
            "",
        ));
        assert_eq!(wrong.0, 400);
    }

    #[test]
    fn it_lists_what_was_traded_at_the_brokers() {
        let folder = tempfile::tempdir().expect("tempdir");
        let root = folder.path();
        with_practice(root);
        let contract = ["NSE", "SBIN", "MIS"].map(ToOwned::to_owned);
        let fill = |id: &str, side, price: i64, at| BrokerFill {
            trade_id: id.to_owned(),
            order_id: id.to_owned(),
            contract: contract.clone(),
            side,
            quantity: 10,
            price: price.into(),
            at: IstDateTime::from_offset(at),
            lot: None,
        };
        let look = AccountDay {
            day: TODAY,
            fills: vec![
                fill("1", Side::Buy, 800, datetime!(2026-12-30 10:00 +5:30)),
                fill("2", Side::Sell, 810, datetime!(2026-12-30 11:00 +5:30)),
            ],
            openings: vec![Opening {
                contract: contract.clone(),
                quantity: 0,
                average: None,
            }],
            unnamed: Vec::new(),
            ended: false,
        };
        BrokerTradesDb::open(&root.join(broker_trades::DB_NAME))
            .and_then(|mut db| db.keep("upstox:main", &look))
            .expect("kept");

        let told: JournalPage = get(root, &format!("{FILLS}?mode=live"));
        assert_eq!(told.total, 2);
        assert_eq!(told.trades[1].symbol, "SBIN");
        assert_eq!(told.trades[1].pnl, Some(100.into()));
        assert!(told.trades[1].fees.is_some());
        let first: JournalPage = get(root, &format!("{FILLS}?mode=live&limit=1"));
        assert_eq!((first.trades.len(), first.total), (1, 2));
        let named: JournalPage = get(root, &format!("{FILLS}?mode=live&strategy=Breakout"));
        assert_eq!(named.total, 0);
    }

    #[test]
    fn it_reads_the_audit_log_newest_first() {
        let folder = tempfile::tempdir().expect("tempdir");
        let root = folder.path();
        assert_eq!(get::<AuditDay>(root, EVENTS).total, 0);

        let log = root.join("archive/audit");
        let chain = AuditChain::at(&log);
        let field = |name: &str, value: &str| (name.to_owned(), Kept::Str(value.to_owned()));
        let at = datetime!(2026-12-30 04:00 UTC);
        let stop = vec![field("reason", "Enough"), ("action".to_owned(), Kept::Null)];
        chain
            .append_with("KILL_SWITCH_ACTIVATED", stop, || at)
            .expect("kept");
        let order = vec![
            field("symbol", "INFY"),
            field("quantity", "10"),
            field("price", "1500.5"),
        ];
        chain
            .append_with("ORDER_PLACED", order, || at)
            .expect("kept");

        let day: AuditDay = get(root, EVENTS);
        assert_eq!(day.total, 2);
        assert_eq!(day.logs[0].event_type, "ORDER_PLACED");
        assert_eq!(day.logs[0].quantity, 10.0);
        assert_eq!(day.logs[0].price.to_string(), "1500.5");
        assert_eq!(day.logs[1].reason, "Enough");
        assert_eq!(day.logs[1].action, "");
        let older: AuditDay = get(root, &format!("{EVENTS}?limit=1&offset=1"));
        assert_eq!((older.logs.len(), older.total), (1, 2));
        assert_eq!(older.logs[0], day.logs[1]);
        let before: AuditDay = get(root, &format!("{EVENTS}?date=2026-12-29"));
        assert_eq!(before.total, 0);

        // A file that can't be read is not a day with nothing in it.
        std::fs::write(log.join("audit_2026-12-29.jsonl"), "{\n").expect("write");
        let told = ask(root, Method::GET, &format!("{EVENTS}?date=2026-12-29"), "");
        assert_eq!(refusal(told).0, 503);

        let few = session(json!({"scopes": ["orders.read"]}));
        let told = ask_as(root, &few, Method::GET, EVENTS, "");
        assert_eq!(refusal(told).0, 403);
    }
}
