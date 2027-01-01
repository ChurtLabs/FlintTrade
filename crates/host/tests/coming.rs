//! What is coming for shares through the running host: ex-days with the last
//! day to buy, results days and IPOs. A local server stands in for Upstox.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use feed::*;
use flinttrade_core::data::nse_events::{Event, EventKind};
use flinttrade_core::ist::IstDateTime;
use flinttrade_host::coming::ComingRoutes;
use flinttrade_host::holidays::Holidays;
use flinttrade_host::link::{AccessToken, AccountRef, FeedCredential};
use flinttrade_host::nse_days::DailyRoutes;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_store::events::Events;
use serde_json::{Value, json};
use support::send;
use support::session::{session, signed_in_workspace};
use time::Date;
use time::macros::{date, time};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

/// The day of the test, a Tuesday.
const TODAY: Date = date!(2026 - 12 - 29);

/// The answers by the start of the address asked for, and what was asked.
#[derive(Default)]
struct Upstox {
    asked: Mutex<Vec<String>>,
    answers: Mutex<Vec<(String, u16, Value)>>,
}

impl Upstox {
    fn set(&self, path: &str, status: u16, body: Value) {
        let mut answers = self.answers.lock().expect("answers");
        answers.insert(0, (path.to_owned(), status, body));
    }
}

async fn upstox() -> (String, Arc<Upstox>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let upstox = Arc::new(Upstox::default());
    let serving = Arc::clone(&upstox);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut ask = [0; 4096];
            let count = stream.read(&mut ask).await.unwrap_or(0);
            let ask = String::from_utf8_lossy(&ask[..count]).into_owned();
            let path = ask.split(' ').nth(1).unwrap_or_default().to_owned();
            let answers = serving.answers.lock().expect("answers").clone();
            let found = answers.iter().find(|(start, ..)| path.starts_with(start));
            let (status, body) = found.map_or((404, String::new()), |(_, status, body)| {
                (*status, body.to_string())
            });
            serving.asked.lock().expect("asked").push(path);
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    (base, upstox)
}

struct Running {
    addr: SocketAddr,
    upstox: Arc<Upstox>,
    rig: Rig,
    _dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

impl Running {
    async fn get(&self, path: &str) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let path = format!("/api/v1/prices/{path}");
        let headers = [("Authorization", bearer.as_str())];
        send(self.addr, "GET", &path, &headers, &json!({})).await
    }

    async fn sign_in(&self) {
        let account = AccountRef::parse("upstox/main").expect("account");
        let credential = FeedCredential {
            token: AccessToken::new(TOKEN),
            user: String::new(),
            expires_at: 4_102_444_800,
        };
        *self.rig.link.kept.lock().expect("kept") = Some(vec![(account, credential)]);
        self.rig.service.open_kept().await;
    }
}

fn event(symbol: &str, kind: EventKind, day: Date, purpose: &str) -> Event {
    Event {
        symbol: symbol.to_owned(),
        kind,
        day: Some(day),
        record_day: None,
        moved_from: None,
        purpose: purpose.to_owned(),
    }
}

/// The host, with NSE's files of the last month kept: `rows` in Monday's.
async fn host(rows: &[Event]) -> Running {
    let dir = signed_in_workspace();
    let rig = rig();
    rig.clock.set(IstDateTime::new(TODAY, time!(9:20)));
    let mut store = Events::open(dir.path()).expect("store");
    let mut day = date!(2026 - 11 - 29);
    while day < TODAY {
        let rows = if day == date!(2026 - 12 - 28) {
            rows
        } else {
            &[]
        };
        let at = IstDateTime::new(day, time!(18:30));
        store.save(day, at, rows).expect("save");
        day = day.next_day().expect("day");
    }
    drop(store);
    let (base, upstox) = upstox().await;
    let holiday = json!({"date": "2026-12-25", "description": "Christmas",
        "holiday_type": "TRADING_HOLIDAY", "closed_exchanges": ["NSE"], "open_exchanges": []});
    upstox.set(
        "/v2/market/holidays",
        200,
        json!({"status": "success", "data": [holiday]}),
    );
    let clock = || Arc::clone(&rig.clock) as Arc<dyn Clock>;
    let holidays = Arc::new(Holidays::new(&base, clock(), dir.path()).expect("holidays"));
    assert!(holidays.refresh().await);
    let daily = DailyRoutes::new(&base, &base, clock(), dir.path()).expect("daily");
    let routes = ComingRoutes::new(
        &base,
        (daily, holidays),
        Arc::clone(&rig.service),
        clock(),
        dir.path(),
    )
    .expect("routes");
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9))).with_coming(routes);
    tokio::spawn(host.serve(listener, receiver));
    Running {
        addr,
        upstox,
        rig,
        _dir: dir,
        _shutdown: shutdown,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_calendar_has_every_companys_days_and_the_last_one_to_buy_on() {
    let host = host(&[
        event(
            "IOC",
            EventKind::Action,
            date!(2026 - 12 - 31),
            "INT DIV - RS 3 PER SH",
        ),
        event("BEL", EventKind::Action, date!(2027 - 1 - 4), "BONUS 1:1"),
        event(
            "BEL",
            EventKind::Meeting,
            date!(2027 - 1 - 20),
            "Financial Results To consider",
        ),
        event(
            "BEL",
            EventKind::Meeting,
            date!(2027 - 1 - 20),
            "Fund Raising",
        ),
        event(
            "TCS",
            EventKind::Action,
            date!(2027 - 3 - 1),
            "INT DIV - RS 9 PER SH",
        ),
    ])
    .await;
    let (status, answer) = host.get("calendar?from=2026-12-29&to=2027-01-29").await;
    assert_eq!(status, 200, "{answer}");
    let rows: Vec<_> = answer["data"]["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|row| {
            (
                row["symbol"].clone(),
                row["day"].clone(),
                row["buy_by"].clone(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (json!("IOC"), json!("2026-12-31"), json!("2026-12-30")),
            // Next year's holidays are not known, so 1 January is not named.
            (json!("BEL"), json!("2027-01-04"), Value::Null),
            (json!("BEL"), json!("2027-01-20"), Value::Null),
        ]
    );
    // Today's file is not out yet.
    assert_eq!(answer["data"]["missing"], json!(["2026-12-29"]));
    for query in [
        "",
        "from=2027-01-29&to=2026-12-29",
        "from=2026-12-29&to=2027-12-29",
    ] {
        let (status, answer) = host.get(&format!("calendar?{query}")).await;
        assert_eq!(
            (status, &answer["error"]),
            (400, &json!("calendar_invalid")),
            "{query}"
        );
    }
}

fn row(id: &str) -> Value {
    json!({"id": id, "symbol": "AB", "name": "A B Limited", "status": "open",
        "issue_type": "regular", "issue_size": 1200.5, "industry": "Banks",
        "minimum_price": 95, "maximum_price": 100, "bidding_start_date": "2026-12-28",
        "bidding_end_date": "2026-12-30", "total_subscription": "1.27"})
}

fn page(rows: &[Value], at: u64, of: u64) -> Value {
    json!({"status": "success", "data": rows,
        "meta_data": {"page": {"page_number": at, "total_pages": of}}})
}

#[tokio::test(flavor = "multi_thread")]
async fn gives_upstoxs_ipos_and_the_dates_of_one() {
    let host = host(&[]).await;
    let (status, answer) = host.get("ipos?status=open").await;
    assert_eq!(
        (status, &answer["error"]),
        (409, &json!("ipos_sign_in_needed"))
    );
    host.sign_in().await;
    let first = "/v2/ipos?status=open&page_number=1&records=30";
    let second = "/v2/ipos?status=open&page_number=2&records=30";
    host.upstox.set(first, 200, page(&[row("a-ipo")], 1, 2));
    host.upstox.set(second, 200, page(&[row("b-ipo")], 2, 2));
    let (status, answer) = host.get("ipos?status=open").await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["data"]["more"], json!(false));
    assert_eq!(
        answer["data"]["ipos"][0],
        json!({"id": "a-ipo", "name": "A B Limited", "symbol": "AB", "status": "open",
            "board": "main", "industry": "Banks", "crore": "1200.5", "lowest": "95",
            "highest": "100", "opens": "2026-12-28", "closes": "2026-12-30",
            "times_asked": "1.27"})
    );
    assert_eq!(answer["data"]["ipos"][1]["id"], "b-ipo");

    let mut one = row("a-ipo");
    for (name, value) in [
        ("lot_size", json!(150)),
        ("minimum_quantity", json!(150)),
        ("face_value", json!(10)),
        ("listing_price", Value::Null),
        ("listing_exchange", json!("NSE,BSE")),
        ("registrar_info", json!({"name": "R Limited"})),
        (
            "timeline",
            json!({"allotment_date": "2026-12-31", "refund_initiation_date": "2027-01-01",
                "listing_date": "2027-01-04"}),
        ),
    ] {
        one[name] = value;
    }
    let answered = json!({"status": "success", "data": one});
    host.upstox.set("/v2/ipos/a-ipo", 200, answered);
    let (status, answer) = host.get("ipo?id=a-ipo").await;
    assert_eq!(status, 200, "{answer}");
    let data = &answer["data"];
    assert_eq!((&data["lot"], &data["least"]), (&json!(150), &json!(150)));
    assert_eq!(data["listing_price"], Value::Null);
    assert_eq!(data["allotted"], "2026-12-31");
    assert_eq!(data["lists"], "2027-01-04");

    host.upstox.asked.lock().expect("asked").clear();
    for (path, status, code) in [
        ("ipos", 400, "ipos_invalid"),
        ("ipos?status=all", 400, "ipos_invalid"),
        ("ipo?id=..%2Forders", 400, "ipos_invalid"),
    ] {
        let (got, answer) = host.get(path).await;
        assert_eq!((got, &answer["error"]), (status, &json!(code)), "{path}");
    }
    assert!(host.upstox.asked.lock().expect("asked").is_empty());
    for (upstox, status, code) in [
        (401, 409, "ipos_sign_in_needed"),
        (404, 404, "no_ipo"),
        (429, 429, "ipos_busy"),
        (500, 502, "ipos_unavailable"),
        (200, 502, "ipos_unavailable"),
    ] {
        host.upstox
            .set("/v2/ipos/a-ipo", upstox, json!({"status": "error"}));
        let (got, answer) = host.get("ipo?id=a-ipo").await;
        assert_eq!((got, &answer["error"]), (status, &json!(code)), "{upstox}");
    }
}
