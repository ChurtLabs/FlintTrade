//! Which session's files a previous close comes from: a local server stands
//! in for the exchanges.

#[path = "support/feed.rs"]
mod feed;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use feed::*;
use flinttrade_core::codes::Exchange;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::market::{self, LoadedMarket};
use flinttrade_host::nse_days::DailyRoutes;
use flinttrade_host::previous_close::PreviousCloses;
use flinttrade_host::prices::hub::Clock;
use time::macros::{date, format_description, time};
use time::{Date, Duration, Time};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

const HEAD: &str = "SYMBOL, SERIES, DATE1, PREV_CLOSE, OPEN_PRICE, HIGH_PRICE, LOW_PRICE, \
    LAST_PRICE, CLOSE_PRICE, AVG_PRICE, TTL_TRD_QNTY, TURNOVER_LACS, NO_OF_TRADES, DELIV_QTY, \
    DELIV_PER";

/// The files by name, and the names asked for.
#[derive(Default)]
struct Exchanges {
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    asked: Mutex<Vec<String>>,
}

async fn serve(exchanges: Arc<Exchanges>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut ask = [0; 4096];
            let count = stream.read(&mut ask).await.unwrap_or(0);
            let ask = String::from_utf8_lossy(&ask[..count]).into_owned();
            let path = ask.split(' ').nth(1).expect("path");
            let name = path.rsplit('/').next().expect("name").to_owned();
            let found = (exchanges.files.lock().expect("files")).get(&name).cloned();
            exchanges.asked.lock().expect("asked").push(name);
            let status = if found.is_some() { 200 } else { 404 };
            let body = found.unwrap_or_default();
            let head = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&body).await;
        }
    });
    base
}

fn packed(files: &[(String, String)]) -> Vec<u8> {
    use std::io::Write as _;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in files {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(name.as_str(), options).expect("start");
        zip.write_all(text.as_bytes()).expect("write");
    }
    zip.finish().expect("finish").into_inner()
}

struct Running {
    exchanges: Arc<Exchanges>,
    closes: Arc<PreviousCloses>,
    rig: Rig,
    _dir: tempfile::TempDir,
}

impl Running {
    /// On `today` at 9:20, NSE's holidays those of 2026 when `calendar`.
    async fn on(today: Date, calendar: bool) -> Self {
        let dir = tempfile::tempdir().expect("dir");
        let rig = rig();
        rig.clock.set(IstDateTime::new(today, time!(9:20)));
        let exchanges = Arc::new(Exchanges::default());
        let base = serve(Arc::clone(&exchanges)).await;
        let clock = Arc::clone(&rig.clock) as Arc<dyn Clock>;
        let daily = DailyRoutes::new(&base, &base, Arc::clone(&clock), dir.path());
        let loaded = LoadedMarket::new();
        if calendar {
            let holidays = BTreeSet::from([date!(2026 - 12 - 25)]);
            loaded
                .load(market::Exchange::Nse, 2026, &holidays)
                .expect("nse");
        }
        let closes = PreviousCloses::new(daily.expect("daily"), Arc::new(loaded), clock);
        Self {
            exchanges,
            closes: Arc::new(closes),
            rig,
            _dir: dir,
        }
    }

    fn at(&self, today: Date, time: Time) {
        self.rig.clock.set(IstDateTime::new(today, time));
    }

    fn put(&self, name: String, body: Vec<u8>) {
        self.exchanges
            .files
            .lock()
            .expect("files")
            .insert(name, body);
    }

    /// The files of `day`, when ITC closed at `close`, its future settled a
    /// rupee over it and the SENSEX's at 85,000.
    fn traded(&self, day: Date, close: u32) {
        let as_of = |format: &str| {
            let (year, month, date) = day.to_calendar_date();
            format
                .replace("YYYY", &year.to_string())
                .replace("MM", &format!("{:02}", u8::from(month)))
                .replace("DD", &format!("{date:02}"))
                .replace("YY", &(year % 100).to_string())
        };
        let written = day
            .format(format_description!("[day]-[month repr:short]-[year]"))
            .expect("day");
        let shares =
            format!("{HEAD}\nITC, EQ, {written}, 1, 1, 1, 1, 1, {close}, 1, 100, 1, 1, 1, 1\n");
        self.put(as_of("sec_bhavdata_full_DDMMYYYY.csv"), shares.into_bytes());
        let contracts = |source: &str, kind: &str, name: &str, price: u32| {
            format!(
                "Src,TradDt,FinInstrmTp,TckrSymb,FininstrmActlXpryDt,StrkPric,OptnTp,UndrlygPric,SttlmPric,NewBrdLotQty\n\
                 {source},{day},{kind},{name},2027-01-28,,,,{price},20\n"
            )
        };
        let nse = contracts("NSE", "STF", "ITC", close + 1);
        self.put(
            as_of("BhavCopy_NSE_FO_0_0_0_YYYYMMDD_F_0000.csv.zip"),
            packed(&[("fo.csv".to_owned(), nse)]),
        );
        self.put(
            as_of("BhavCopy_BSE_FO_0_0_0_YYYYMMDD_F_0000.CSV"),
            contracts("BSE", "IDF", "SENSEX", 85_000).into_bytes(),
        );
        let events = [
            (
                as_of("bcDDMMYYYY.csv"),
                "SERIES,SYMBOL,SECURITY,RECORD_DT,BC_STRT_DT,BC_END_DT,EX_DT,ND_STRT_DT,ND_END_DT,PURPOSE\n\
                 EQ,TCS,Share,2026-12-29,,,2026-12-29,,,BONUS 1:1\n"
                    .to_owned(),
            ),
            (
                as_of("bmDDMMYYYY.txt"),
                "COMPANY NAME    SYMBOL     : BM DATE    : BM PURPOSE\n".to_owned(),
            ),
            (as_of("anDDMMYYYY.txt"), String::new()),
        ];
        self.put(as_of("PRDDMMYY.zip"), packed(&events));
    }

    async fn of(&self, exchange: Exchange, symbol: &str) -> Option<String> {
        let named = (exchange, symbol.to_owned());
        let found = Arc::clone(&self.closes).of(vec![named.clone()]).await;
        found.get(&named).map(ToString::to_string)
    }
}

const THURSDAY: Date = date!(2026 - 12 - 24);
const MONDAY: Date = date!(2026 - 12 - 28);

#[tokio::test(flavor = "multi_thread")]
async fn a_long_weekend_and_a_holiday_are_stepped_over() {
    let host = Running::on(MONDAY, true).await;
    host.traded(THURSDAY, 400);
    let share = host.of(Exchange::Nse, "ITC").await;
    assert_eq!(share.as_deref(), Some("400"));
    let future = host.of(Exchange::Nfo, "ITC28JAN27FUT").await;
    assert_eq!(future.as_deref(), Some("401"));
    let sensex = host.of(Exchange::Bfo, "SENSEX28JAN27FUT").await;
    assert_eq!(sensex.as_deref(), Some("85000"));
    // Nothing is known of what a company listed on BSE alone does.
    assert_eq!(host.of(Exchange::Bse, "ITC").await, None);
    assert_eq!(host.of(Exchange::Nse, "NONE").await, None);

    // The next day counts from its own session before.
    host.traded(MONDAY, 410);
    host.at(MONDAY + Duration::DAY, time!(9:20));
    let share = host.of(Exchange::Nse, "ITC").await;
    assert_eq!(share.as_deref(), Some("410"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_with_no_file_gives_nothing_and_never_an_older_close() {
    let tuesday = MONDAY + Duration::DAY;
    for calendar in [true, false] {
        let host = Running::on(tuesday, calendar).await;
        host.traded(THURSDAY, 400);
        assert_eq!(host.of(Exchange::Nse, "ITC").await, None);
        let asked = || host.exchanges.asked.lock().expect("asked").len();
        let once = asked();
        assert_eq!(host.of(Exchange::Nse, "ITC").await, None);
        assert_eq!(asked(), once, "not asked again at once");
        // It comes late, and is found on the next look.
        host.traded(MONDAY, 410);
        host.at(tuesday, time!(9:21));
        let share = host.of(Exchange::Nse, "ITC").await;
        assert_eq!(share.as_deref(), Some("410"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_given_until_nse_says_which_shares_change_today() {
    let host = Running::on(MONDAY + Duration::DAY, true).await;
    host.traded(MONDAY, 410);
    let events = host
        .exchanges
        .files
        .lock()
        .expect("files")
        .remove("PR281226.zip");
    // An earlier day's word is not enough.
    host.traded(THURSDAY, 400);
    assert_eq!(host.of(Exchange::Nse, "ITC").await, None);
    host.put("PR281226.zip".to_owned(), events.expect("events"));
    host.at(MONDAY + Duration::DAY, time!(9:22));
    let share = host.of(Exchange::Nse, "ITC").await;
    assert_eq!(share.as_deref(), Some("410"));
}
