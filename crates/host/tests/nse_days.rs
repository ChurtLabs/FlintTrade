//! Delivery figures, settlement prices and companies' events through the
//! running host: a local server stands in for NSE's archive.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use feed::*;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::settlement::FinalLevel;
use flinttrade_host::nse_days::DailyRoutes;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::{Host, bind_loopback};
use serde_json::{Value, json};
use support::send;
use support::session::{session, signed_in_workspace};
use time::macros::{date, time};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

const HEAD: &str = "SYMBOL, SERIES, DATE1, PREV_CLOSE, OPEN_PRICE, HIGH_PRICE, LOW_PRICE, \
    LAST_PRICE, CLOSE_PRICE, AVG_PRICE, TTL_TRD_QNTY, TURNOVER_LACS, NO_OF_TRADES, DELIV_QTY, \
    DELIV_PER";

fn file(day: &str, delivered: &str) -> String {
    format!("{HEAD}\nITC, EQ, {day}, 1, 1, 1, 1, 1, 1, 1, 100, 1, 1, {delivered}, 1\n")
}

/// NSE's archive: its files by the day in their names (404 for the rest),
/// and the days asked for.
#[derive(Default)]
struct Archive {
    files: Mutex<BTreeMap<String, (u16, Vec<u8>)>>,
    asked: Mutex<Vec<String>>,
}

impl Archive {
    fn put(&self, day: &str, status: u16, body: impl Into<Vec<u8>>) {
        let mut files = self.files.lock().expect("files");
        files.insert(day.to_owned(), (status, body.into()));
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().expect("asked"))
    }
}

async fn serve(archive: Arc<Archive>) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut ask = [0; 4096];
            let count = stream.read(&mut ask).await.unwrap_or(0);
            let ask = String::from_utf8_lossy(&ask[..count]).into_owned();
            let day = ask
                .split(' ')
                .nth(1)
                .and_then(|path| {
                    let (_, name) = path.rsplit_once('/')?;
                    match path.strip_prefix("/products/content/sec_bhavdata_full_") {
                        Some(day) => day.strip_suffix(".csv"),
                        None => (path.starts_with("/content/fo/")
                            || path.starts_with("/download/Bhavcopy/Derivative/")
                            || path.starts_with("/archives/equities/bhavcopy/pr/"))
                        .then_some(name),
                    }
                })
                .expect("the file's address")
                .to_owned();
            let found = archive.files.lock().expect("files").get(&day).cloned();
            archive.asked.lock().expect("asked").push(day);
            let (status, body) = found.unwrap_or((404, Vec::new()));
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes()).await;
            let _ = stream.write_all(&body).await;
        }
    });
    addr
}

struct Running {
    addr: SocketAddr,
    routes: DailyRoutes,
    archive: Arc<Archive>,
    rig: Rig,
    _dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

impl Running {
    async fn get(&self, query: &str) -> (u16, Value) {
        self.ask(&format!("delivery?{query}")).await
    }

    async fn ask(&self, route: &str) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        send(
            self.addr,
            "GET",
            &format!("/api/v1/prices/{route}"),
            &[("Authorization", &bearer)],
            &json!({}),
        )
        .await
    }
}

/// The host at 9:20 on Tuesday 29 December 2026.
async fn host() -> Running {
    let dir = signed_in_workspace();
    let rig = rig();
    rig.clock
        .set(IstDateTime::new(date!(2026 - 12 - 29), time!(9:20)));
    let archive = Arc::new(Archive::default());
    let base = format!("http://{}", serve(Arc::clone(&archive)).await);
    let clock = Arc::clone(&rig.clock) as Arc<dyn Clock>;
    let routes = DailyRoutes::new(&base, &base, clock, dir.path()).expect("routes");
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9))).with_daily(routes.clone());
    tokio::spawn(host.serve(listener, receiver));
    Running {
        addr,
        routes,
        archive,
        rig,
        _dir: dir,
        _shutdown: shutdown,
    }
}

const WEEK: &str = "symbol=itc&from=2026-12-24&to=2026-12-29";

fn figure(day: &str, delivered: Option<u64>) -> Value {
    json!({"day": day, "series": "EQ", "traded": 100, "delivered": delivered})
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_is_downloaded_once_and_a_day_without_one_is_missing() {
    let host = host().await;
    host.archive.put("24122026", 200, file("24-Dec-2026", "62"));
    // Christmas: the session before's file under the holiday's name.
    host.archive.put("25122026", 200, file("24-Dec-2026", "62"));
    let (status, answer) = host.get(WEEK).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer["data"],
        json!({
            "symbol": "ITC", "days": [figure("2026-12-24", Some(62))],
            "missing": ["2026-12-28", "2026-12-29"],
        })
    );
    let asked = host.archive.asked();
    let all = ["24122026", "25122026", "26122026", "27122026", "28122026"];
    assert_eq!(asked, all, "not today's in the morning");

    // Monday's file is late, and has no figure for ITC.
    host.archive.put("28122026", 200, file("28-Dec-2026", "-"));
    let (_, answer) = host.get(WEEK).await;
    assert_eq!(
        answer["data"]["days"],
        json!([figure("2026-12-24", Some(62)), figure("2026-12-28", None)])
    );
    assert_eq!(answer["data"]["missing"], json!(["2026-12-29"]));
    assert_eq!(host.archive.asked(), ["28122026"]);

    host.rig
        .clock
        .set(IstDateTime::new(date!(2026 - 12 - 29), time!(20:00)));
    host.archive.put("29122026", 200, file("29-Dec-2026", "7"));
    let (_, answer) = host.get(WEEK).await;
    assert_eq!(answer["data"]["days"][2], figure("2026-12-29", Some(7)));
    assert_eq!(answer["data"]["missing"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_fails_leaves_its_day_missing() {
    let host = host().await;
    for (status, body) in [(500, String::new()), (200, "<html>".to_owned())] {
        host.archive.put("24122026", status, body);
        let (status, answer) = host.get(WEEK).await;
        assert_eq!((status, &answer["data"]["days"]), (200, &json!([])));
        assert_eq!(answer["data"]["missing"][0], "2026-12-24");
        // The rest waits: the next would likely fail too.
        assert_eq!(host.archive.asked(), ["24122026"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ask_that_does_not_read_is_refused() {
    let host = host().await;
    for bad in [
        "",
        "symbol=&from=2026-12-24&to=2026-12-24",
        "symbol=ITC&from=2026-12-24",
        "symbol=ITC&from=2026-12-24&to=2026-12-23",
        "symbol=ITC&from=2026-12-24&to=2026-12-30",
        "symbol=ITC&from=2026-11-28&to=2026-12-29",
    ] {
        let (status, answer) = host.get(bad).await;
        assert_eq!(
            (status, &answer["error"]),
            (400, &json!("delivery_invalid")),
            "{bad}"
        );
    }
    let path = format!("/api/v1/prices/delivery?{WEEK}");
    let (status, _) = send(host.addr, "GET", &path, &[], &json!({})).await;
    assert_eq!(status, 401);
    assert_eq!(host.archive.asked(), Vec::<String>::new());
}

/// NSE's futures and options file of 28 December, `count` times in a zip.
fn settlements(count: usize) -> Vec<u8> {
    use std::io::Write as _;
    let text = "Src,TradDt,FinInstrmTp,TckrSymb,FininstrmActlXpryDt,StrkPric,OptnTp,UndrlygPric,SttlmPric,NewBrdLotQty\n\
        NSE,2026-12-28,IDO,NIFTY,2026-12-29,26000.00,CE,25390.65,0.05,65\n";
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for n in 0..count {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(format!("{n}.csv"), options).expect("start");
        zip.write_all(text.as_bytes()).expect("write");
    }
    zip.finish().expect("finish").into_inner()
}

const SETTLEMENT: &str = "BhavCopy_NSE_FO_0_0_0_20261228_F_0000.csv.zip";

#[tokio::test(flavor = "multi_thread")]
async fn an_option_has_its_settlement_price_under_its_lasting_name() {
    let host = host().await;
    let ask = "settlement?contract=NFO:NIFTY:2026-12-29:26000:CE&from=2026-12-28&to=2026-12-28";
    // Neither a file that is not a zip nor one with two files is taken.
    for bad in [b"<html>".to_vec(), settlements(2)] {
        host.archive.put(SETTLEMENT, 200, bad);
        let (_, answer) = host.ask(ask).await;
        assert_eq!(answer["data"]["missing"], json!(["2026-12-28"]));
    }
    host.archive.put(SETTLEMENT, 200, settlements(1));
    let (status, answer) = host.ask(ask).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer["data"],
        json!({
            "contract": "NFO:NIFTY:2026-12-29:26000:CE",
            "days": [{"day": "2026-12-28", "price": "0.05", "lot": 65, "final_level": null, "underlying": "25390.65"}],
            "missing": [],
        })
    );
    let commodity = ask.replace("NFO:NIFTY", "MCX:GOLD");
    let (status, answer) = host.ask(&commodity).await;
    assert_eq!((status, &answer["error"]), (404, &json!("no_settlement")));
    let (status, answer) = host.ask("settlement?symbol=ITC").await;
    assert_eq!(
        (status, &answer["error"]),
        (400, &json!("settlement_invalid"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sensex_option_is_settled_from_bses_own_file() {
    const FILE: &str = "BhavCopy_BSE_FO_0_0_0_20261224_F_0000.CSV";
    let host = host().await;
    host.archive.put(
        FILE,
        200,
        "Src,TradDt,FinInstrmTp,TckrSymb,FininstrmActlXpryDt,StrkPric,OptnTp,UndrlygPric,SttlmPric,NewBrdLotQty\n\
         BSE,2026-12-24,IDO,SENSEX,2026-12-24,85000.00,CE,85100.10,85229.35,20\n",
    );
    let ask = "settlement?contract=BFO:SENSEX:2026-12-24:85000:CE&from=2026-12-24&to=2026-12-24";
    for _ in 0..2 {
        let (status, answer) = host.ask(ask).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            answer["data"]["days"],
            json!([{"day": "2026-12-24", "price": "229.35", "lot": 20, "final_level": "85229.35", "underlying": "85100.1"}])
        );
    }
    // Asked of BSE alone, and once.
    assert_eq!(host.archive.asked(), [FILE]);
    // NSE's file of that day is still to come.
    host.ask(&ask.replace("BFO:SENSEX", "NFO:NIFTY")).await;
    assert_eq!(
        host.archive.asked(),
        ["BhavCopy_NSE_FO_0_0_0_20261224_F_0000.csv.zip"]
    );
}

/// BSE answers a day with no file with a web page, not a 404.
#[tokio::test(flavor = "multi_thread")]
async fn a_web_page_from_bse_leaves_a_weekday_missing_and_the_later_days_read() {
    let host = host().await;
    let named = |day: &str| format!("BhavCopy_BSE_FO_0_0_0_{day}_F_0000.CSV");
    for day in ["20261225", "20261226", "20261227"] {
        let page = "<!DOCTYPE html>\r\n<html></html>";
        host.archive.put(&named(day), 200, page);
    }
    host.archive.put(
        &named("20261228"),
        200,
        "Src,TradDt,FinInstrmTp,TckrSymb,FininstrmActlXpryDt,StrkPric,OptnTp,UndrlygPric,SttlmPric,NewBrdLotQty\r\n\
         BSE,2026-12-28,IDF,SENSEX,2026-12-31,,,85100.10,85300.00,20\r\n",
    );
    let ask = "settlement?contract=BFO:SENSEX:2026-12-31:FUT&from=2026-12-25&to=2026-12-28";
    let (_, answer) = host.ask(ask).await;
    assert_eq!(answer["data"]["days"][0]["price"], "85300");
    // The weekend is settled; whether Friday was a holiday is not known.
    assert_eq!(answer["data"]["missing"], json!(["2026-12-25"]));
    host.archive.asked();
    host.ask(ask).await;
    assert_eq!(host.archive.asked(), [named("20261225")]);
}

fn zipped(files: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write as _;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in files {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(*name, options).expect("start");
        zip.write_all(text.as_bytes()).expect("write");
    }
    zip.finish().expect("finish").into_inner()
}

const ACTIONS: &str = "SERIES,SYMBOL,SECURITY,RECORD_DT,BC_STRT_DT,BC_END_DT,EX_DT,ND_STRT_DT,ND_END_DT,PURPOSE\n\
    BE,BOSCHLTD,Bosch Limited,2026-12-30,,,2026-12-30,,,FVSPLT FRM RS 10 TO RS 2\n\
    EQ,BOSCHLTD,Bosch Limited,2026-12-30,,,2026-12-30,,,FVSPLT FRM RS 10 TO RS 2\n\
    EQ,BOSCHLTD,Bosch Limited,2026-12-30,,,2026-12-30,,,INT DIV - RS 8.50 PER SH\n";
/// Listed on Thursday alone.
const CORRECTED: &str =
    "EQ,BOSCHLTD,Bosch Limited,2026-12-30,,,2026-12-30,,,INT DIV - RS 85 PER SH\n";
const MEETINGS: &str = "COMPANY NAME    SYMBOL     : BM DATE    : BM PURPOSE\n\
    Bosch Limited BOSCHLTD : 05-FEB-2027 : Financial Results To consider\n";
const SENT_IN: &str = "Bosch Limited BOSCHLTD : Outcome of Board Meeting BOSCHLTD : Bosch Limited has \
    submitted to the Exchange, the financial results for the period ended September 30, 2026.\n";

#[tokio::test(flavor = "multi_thread")]
async fn a_companys_events_say_what_they_do_and_when_nse_told() {
    let host = host().await;
    let ask = "events?symbol=boschltd&from=2026-12-24&to=2026-12-28";
    let monday = [
        ("bc28122026.csv", ACTIONS),
        ("bm28122026.txt", MEETINGS),
        ("an28122026.txt", SENT_IN),
        ("pd28122026.csv", "not read"),
    ];
    // Named as NSE did until 2025.
    let listed = format!("{ACTIONS}{CORRECTED}");
    let thursday = [
        ("Bc241226.csv", listed.as_str()),
        ("Bm241226.txt", MEETINGS),
        ("An241226.txt", ""),
    ];
    host.archive.put("PR241226.zip", 200, zipped(&thursday));
    // A part is not there, or is of another day.
    let mut mixed = monday;
    mixed[1].0 = "bm24122026.txt";
    for bad in [zipped(&monday[..2]), zipped(&mixed)] {
        host.archive.put("PR281226.zip", 200, bad);
        let (_, answer) = host.ask(ask).await;
        assert_eq!(answer["data"]["missing"], json!(["2026-12-28"]));
    }
    host.archive.put("PR281226.zip", 200, zipped(&monday));
    let (status, answer) = host.ask(ask).await;
    assert_eq!(status, 200, "{answer}");
    let sent_in = SENT_IN.split_once(" : ").expect("text").1.trim();
    assert_eq!(
        answer["data"],
        json!({
            "symbol": "BOSCHLTD",
            "events": [
                {
                    "kind": "results", "day": "2026-12-28", "purpose": sent_in,
                    "told_first": "2026-12-28", "told_last": "2026-12-28",
                },
                {
                    "kind": "action", "day": "2026-12-30", "record_day": "2026-12-30",
                    "purpose": "FVSPLT FRM RS 10 TO RS 2", "does": ["split"],
                    "pays": null, "shares": {"before": "2", "after": "10"},
                    "told_first": "2026-12-24", "told_last": "2026-12-28",
                },
                {
                    "kind": "action", "day": "2026-12-30", "record_day": "2026-12-30",
                    "purpose": "INT DIV - RS 8.50 PER SH", "does": ["dividend"],
                    "pays": "8.50", "shares": null,
                    "told_first": "2026-12-24", "told_last": "2026-12-28",
                },
                {
                    "kind": "meeting", "day": "2027-02-05", "moved_from": null,
                    "purpose": "Financial Results To consider", "for_results": true,
                    "told_first": "2026-12-24", "told_last": "2026-12-28",
                },
            ],
            "replaced": [{
                "kind": "action", "day": "2026-12-30", "record_day": "2026-12-30",
                "purpose": "INT DIV - RS 85 PER SH", "does": ["dividend"],
                "pays": "85", "shares": null,
                "told_first": "2026-12-24", "told_last": "2026-12-24",
            }],
            "missing": [],
        })
    );
    let (status, answer) = host.ask("events?symbol=ITC").await;
    assert_eq!((status, &answer["error"]), (400, &json!("events_invalid")));
}

fn ended(src: &str, day: &str, underlying: &str, expiry: &str, level: &str) -> String {
    let head = "Src,TradDt,FinInstrmTp,TckrSymb,FininstrmActlXpryDt,StrkPric,OptnTp,UndrlygPric,SttlmPric,NewBrdLotQty";
    let row = format!("{src},{day},IDO,{underlying},{expiry},26000.00,CE,25390.65,{level},65");
    format!("{head}\n{row}\n")
}

fn name(day: &str) -> String {
    format!("BhavCopy_NSE_FO_0_0_0_{day}_F_0000.csv.zip")
}

#[tokio::test(flavor = "multi_thread")]
async fn expired_contracts_settle_at_nses_final_level_on_the_last_day_it_traded() {
    let host = host().await;
    let friday = date!(2026 - 12 - 25);
    let clock = |on, at| host.rig.clock.set(IstDateTime::new(on, at));
    clock(friday, time!(21:00));
    // Christmas. Its file is not there, but may only be late.
    host.archive.put(
        &name("20261224"),
        200,
        zipped(&[(
            "day.csv",
            &ended("NSE", "2026-12-24", "NIFTY", "2026-12-24", "25919.50"),
        )]),
    );
    let level = || host.routes.final_level("NFO", "NIFTY", friday);
    assert_eq!(level().await, FinalLevel::Later);
    clock(date!(2026 - 12 - 27), time!(9:00));
    let known = FinalLevel::Known("25919.5".parse().expect("level"));
    assert_eq!(level().await, known);
    host.archive.asked();
    assert_eq!(level().await, known);
    assert!(host.archive.asked().is_empty(), "both days are kept");
    // Nothing on it ended that day.
    let other = host.routes.final_level("NFO", "BANKNIFTY", friday).await;
    assert_eq!(other, FinalLevel::Unavailable);

    // A file that cannot be read is waited for, but not for ever.
    let monday = date!(2026 - 12 - 28);
    host.archive.put(&name("20261228"), 503, "");
    clock(monday, time!(21:00));
    let level = || host.routes.final_level("NFO", "NIFTY", monday);
    assert_eq!(level().await, FinalLevel::Later);
    clock(date!(2026 - 12 - 31), time!(9:00));
    assert_eq!(level().await, FinalLevel::Unavailable);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sensex_contract_settles_at_bses_final_level() {
    let host = host().await;
    let expiry = date!(2026 - 12 - 24);
    let file = "BhavCopy_BSE_FO_0_0_0_20261224_F_0000.CSV";
    let level = || host.routes.final_level("BFO", "SENSEX", expiry);
    let clock = |on, at| host.rig.clock.set(IstDateTime::new(on, at));
    clock(expiry, time!(21:00));
    // BSE answers with a page while the file is not there.
    host.archive.put(file, 200, "<!DOCTYPE html>");
    assert_eq!(level().await, FinalLevel::Later);
    // Such a page never tells a holiday, so in the end the close stands in.
    clock(date!(2026 - 12 - 27), time!(9:00));
    assert_eq!(level().await, FinalLevel::Unavailable);
    let day = ended("BSE", "2026-12-24", "SENSEX", "2026-12-24", "85229.35");
    host.archive.put(file, 200, day);
    let known = FinalLevel::Known("85229.35".parse().expect("level"));
    assert_eq!(level().await, known);
    // NSE's file is not asked for it, nor any for a commodity.
    assert_eq!(host.archive.asked(), [file; 3]);
    let gold = host.routes.final_level("MCX", "GOLD", expiry).await;
    assert_eq!(gold, FinalLevel::Unavailable);
    assert!(host.archive.asked().is_empty());
}
