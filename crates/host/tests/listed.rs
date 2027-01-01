//! Shares and contracts from the exchanges' daily files, through the running
//! host: a local server stands in for Upstox's files.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use feed::*;
use flinttrade_core::ist::IstDateTime;
use flinttrade_host::engine::contracts::ContractFiles;
use flinttrade_host::listed::{ListedBook, ListedRoutes};
use flinttrade_host::nse_lists::NseLists;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::recorder::{Recorder, RecorderConfig};
use flinttrade_host::{Host, bind_loopback};
use flinttrade_recordings::{NseList, Recordings};
use serde_json::{Value, json};
use support::send;
use support::session::{session, signed_in_workspace};
use time::macros::{date, datetime, time};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

const FILE_DAY: time::Date = date!(2026 - 12 - 18);

fn packed(rows: &Value) -> Vec<u8> {
    use std::io::Write as _;
    let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    packed
        .write_all(rows.to_string().as_bytes())
        .expect("write");
    packed.finish().expect("finish")
}

fn equity(exchange: &str, symbol: &str, name: &str, isin: &str) -> Value {
    json!({
        "segment": format!("{exchange}_EQ"), "isin": isin, "name": name, "trading_symbol": symbol,
        "instrument_key": format!("{exchange}_EQ|{isin}"), "instrument_type": "EQ",
        "tick_size": if exchange == "NSE" { json!(10.0) } else { json!(null) },
    })
}

fn contract(segment: &str, kind: &str, token: u32, on: (&str, &str), strike: f64) -> Value {
    json!({
        "segment": segment, "instrument_type": kind, "instrument_key": format!("{segment}|{token}"),
        "underlying_symbol": on.0, "underlying_key": on.1, "strike_price": strike, "lot_size": 20,
        "tick_size": 5.0,
        "expiry": datetime!(2026-12-24 23:59:59 +5:30).unix_timestamp() * 1000,
    })
}

fn nse_file() -> Vec<u8> {
    let itc = ("ITC", "NSE_EQ|INE154A01025");
    let nifty = ("NIFTY", "NSE_INDEX|Nifty 50");
    packed(&json!([
        equity("NSE", "ITC", "ITC LTD", "INE154A01025"),
        equity("NSE", "M&M", "MAHINDRA & MAHINDRA LTD", "INE101A01026"),
        contract("NSE_FO", "FUT", 1, itc, 0.0),
        contract("NSE_FO", "CE", 2, itc, 262.5),
        contract("NSE_FO", "FUT", 3, nifty, 0.0),
        contract("NSE_FO", "PE", 4, nifty, 26000.0),
        contract("NCD_FO", "FUT", 5, ("USDINR", "NSE_COM|1"), 0.0),
    ]))
}

fn bse_file() -> Vec<u8> {
    let sensex = ("SENSEX", "BSE_INDEX|SENSEX");
    packed(&json!([
        equity("BSE", "ITC", "ITC LTD.", "INE154A01025"),
        contract("BSE_FO", "FUT", 71, sensex, 0.0),
        contract("BSE_FO", "CE", 72, sensex, 85000.0),
    ]))
}

/// Gold with options on its second future, and zinc with futures only.
fn mcx_file() -> Vec<u8> {
    let row = |kind: &str, token: u32, name: &str, expiry: time::Date, strike: f64| {
        let mut row = contract("MCX_FO", kind, token, (name, "MCX_COM|9"), strike);
        row["expiry"] = json!(
            expiry
                .with_time(time!(18:29:59))
                .assume_utc()
                .unix_timestamp()
                * 1000
        );
        row
    };
    packed(&json!([
        row("FUT", 81, "GOLD", date!(2026 - 12 - 24), 0.0),
        row("FUT", 82, "GOLD", date!(2027 - 02 - 05), 0.0),
        row("FUT", 85, "GOLD", date!(2027 - 04 - 05), 0.0),
        row("CE", 83, "GOLD", date!(2027 - 01 - 28), 140_000.0),
        row("FUT", 84, "ZINC", date!(2026 - 12 - 31), 0.0),
    ]))
}

/// The surveillance file with one share on it, in the layout's 63 columns.
fn surveillance(symbol: &str, series: &str, long_term_asm: &str) -> Vec<u8> {
    let mut head = vec!["Filler"; 63];
    head[..7].copy_from_slice(&[
        "ScripCode",
        "Symbol",
        "Nse Exclusive",
        "Status",
        "Series",
        "GSM",
        "Long_Term_Additional_Surveillance_Measure (Long Term ASM)",
    ]);
    let mut row = vec!["100"; 63];
    row[..5].copy_from_slice(&["NA", symbol, "N", "A", series]);
    row[6] = long_term_asm;
    format!("{}\n{}\n", head.join(","), row.join(",")).into_bytes()
}

/// NSE's lists. Those of Friday the 18th are for Monday the 21st, and
/// Monday evening's for Tuesday; Tuesday evening's is not a list.
fn nse_list(path: &str) -> Option<Vec<u8>> {
    const HEAD: &str = "Symbol,Series,Security Name,Band,Remarks";
    let itc = |band: &str| Some(format!("{HEAD}\nITC,EQ,ITC LTD,{band},\"-\"\n").into_bytes());
    match path {
        "/nse/content/equities/sec_list_18122026.csv" => itc("20"),
        "/nse/content/equities/sec_list_21122026.csv" => itc("No Band"),
        "/nse/content/equities/sec_list_22122026.csv" => Some(b"<html>sorry</html>".to_vec()),
        "/nse/content/cm/REG1_IND181226.csv" => Some(surveillance("ITC", "BE", "2")),
        "/nse/content/cm/REG1_IND211226.csv" => Some(surveillance("ITC", "EQ", "100")),
        _ => None,
    }
}

/// Serves the files, dated [`FILE_DAY`], while `up`; else answers 500.
async fn file_server(up: Arc<AtomicBool>) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut ask = [0; 4096];
            let count = stream.read(&mut ask).await.unwrap_or(0);
            let ask = String::from_utf8_lossy(&ask[..count]).into_owned();
            let file = match ask.split(' ').nth(1) {
                Some("/files/NSE.json.gz") => Some(nse_file()),
                Some("/files/BSE.json.gz") => Some(bse_file()),
                Some("/files/MCX.json.gz") => Some(mcx_file()),
                _ => None,
            }
            .or_else(|| nse_list(ask.split(' ').nth(1)?))
            .filter(|_| up.load(Ordering::SeqCst));
            let head = match &file {
                Some(file) => format!(
                    "HTTP/1.1 200 OK\r\nLast-Modified: Fri, 18 Dec 2026 00:32:10 GMT\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    file.len()
                ),
                None if up.load(Ordering::SeqCst) => {
                    "HTTP/1.1 404 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                }
                None => "HTTP/1.1 500 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            };
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&file.unwrap_or_default()).await;
        }
    });
    addr
}

struct Running {
    addr: SocketAddr,
    token: String,
    _shutdown: watch::Sender<bool>,
}

impl Running {
    async fn get(&self, path: &str) -> (u16, Value) {
        let bearer = format!("Bearer {}", self.token);
        send(
            self.addr,
            "GET",
            path,
            &[("Authorization", &bearer)],
            &json!({}),
        )
        .await
    }

    /// The answer once the files are in.
    async fn loaded(&self, path: &str) -> Value {
        for _ in 0..300 {
            let (status, answer) = self.get(path).await;
            if status == 200 {
                return answer["data"].clone();
            }
            assert_eq!(status, 503, "{answer}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("not loaded");
    }
}

/// The host on the workspace, with its files from a server that is `up`.
async fn host(workspace: &Path, up: bool, now: IstDateTime) -> Running {
    let rig = rig();
    rig.clock.set(now);
    let clock = Arc::clone(&rig.clock) as Arc<dyn Clock>;
    let recorder = Recorder::start(workspace, Arc::clone(&clock), RecorderConfig::default())
        .expect("recorder");
    let server = file_server(Arc::new(AtomicBool::new(up))).await;
    let files = ContractFiles::new(&format!("http://{server}/files")).expect("files");
    let lists = NseLists::new(&format!("http://{server}/nse"), Arc::clone(&clock)).expect("lists");
    let lists = Arc::new(lists);
    lists.keep_loaded(Some(&recorder));
    let book = Arc::new(ListedBook::default());
    book.keep_loaded(&files, Some(&recorder), &clock);
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9)))
        .with_prices(Arc::clone(&rig.service))
        .with_listed(ListedRoutes::new(book, lists, clock, workspace));
    tokio::spawn(host.serve(listener, receiver));
    Running {
        addr,
        token: session("practice", false, "desk"),
        _shutdown: shutdown,
    }
}

impl Running {
    /// ITC on NSE, once both of NSE's lists are in.
    async fn itc(&self) -> Value {
        for _ in 0..300 {
            let answer = self.loaded(&format!("{SHARES}?symbols=NSE:ITC")).await;
            let itc = answer["shares"][0].clone();
            if !itc["band"].is_null() && !itc["surveillance"].is_null() {
                return itc;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no lists");
    }
}

const SHARES: &str = "/api/v1/prices/shares";
const INSTRUMENTS: &str = "/api/v1/prices/instruments";

#[tokio::test(flavor = "multi_thread")]
async fn names_and_finds_shares_without_a_broker() {
    let dir = signed_in_workspace();
    let host = host(dir.path(), true, trading()).await;
    let both = format!("{SHARES}?symbols=BSE%3AITC,NSE%3AM%26M,NSE:GONE");
    let answer = host.loaded(&both).await;
    assert_eq!(
        answer,
        json!({"shares": [
            {"exchange": "BSE", "symbol": "ITC", "company": "ITC LTD.", "instrument": "BSE:INE154A01025", "band": null, "surveillance": null},
            {"exchange": "NSE", "symbol": "M&M", "company": "MAHINDRA & MAHINDRA LTD", "instrument": "NSE:INE101A01026", "price_step": "0.1", "band": null, "surveillance": null},
        ]})
    );
    host.loaded(&format!("{SHARES}?symbols=NSE:ITC")).await;
    let found = host.loaded(&format!("{SHARES}?find=itc")).await;
    assert_eq!(found["shares"][0]["instrument"], "NSE:INE154A01025");
    assert_eq!(found["shares"][1]["instrument"], "BSE:INE154A01025");

    let many = vec!["NSE:ITC"; 101].join(",");
    for bad in [
        String::new(),
        "?symbols=".to_owned(),
        "?symbols=ITC".to_owned(),
        "?symbols=NFO:1".to_owned(),
        "?symbols=NSE:ITC&find=itc".to_owned(),
        format!("?symbols={many}"),
        format!("?find={}", "a".repeat(65)),
    ] {
        let (status, answer) = host.get(&format!("{SHARES}{bad}")).await;
        assert_eq!(
            (status, &answer["error"]),
            (400, &json!("price_shares_invalid")),
            "{bad}"
        );
    }
    let (status, _) = send(host.addr, "GET", &both, &[], &json!({})).await;
    assert_eq!(status, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn gives_the_contracts_of_any_index_or_share() {
    let dir = signed_in_workspace();
    let host = host(dir.path(), true, trading()).await;
    let itc = host.loaded(&format!("{INSTRUMENTS}?underlying=ITC")).await;
    assert_eq!(
        itc,
        json!({
            "underlying": "ITC",
            "index": {"instrument": "NSE:INE154A01025"},
            "future": {"instrument": "NFO:1", "expiry": "2026-12-24", "lot_size": 20, "price_step": "0.05"},
            "options": {"expiry": "2026-12-24", "lot_size": 20, "expiries": ["2026-12-24"], "contracts": [
                {"strike": "262.5", "kind": "CE", "instrument": "NFO:2", "price_step": "0.05"},
            ]},
        })
    );
    let sensex = host
        .loaded(&format!("{INSTRUMENTS}?underlying=sensex"))
        .await;
    assert_eq!(sensex["index"]["instrument"], "BSE_INDEX:SENSEX");
    assert_eq!(sensex["options"]["contracts"][0]["strike"], "85000");
    assert_eq!(sensex["options"]["contracts"][0]["instrument"], "BFO:72");
    // The desk's own ask today, with its account, which is not needed.
    let nifty = host
        .loaded(&format!(
            "{INSTRUMENTS}?account=upstox%2Fmain&underlying=NIFTY"
        ))
        .await;
    assert_eq!(nifty["index"]["instrument"], "NSE_INDEX:Nifty 50");
    let (status, answer) = host.get(&format!("{INSTRUMENTS}?underlying=M%26M")).await;
    assert_eq!((status, &answer["error"]), (404, &json!("no_contracts")));
    // Its one future is the nearest, so none is later.
    assert_eq!(nifty.get("later_futures"), None);
    // One expiry by its day.
    let ask = |day: &str| format!("{INSTRUMENTS}?underlying=ITC&expiry={day}");
    let same = host.loaded(&ask("2026-12-24")).await;
    assert_eq!(same, itc);
    for (day, status, code) in [
        ("2026-12-25", 404, "no_contracts"),
        ("25-12-2026", 400, "price_instruments_invalid"),
        ("", 400, "price_instruments_invalid"),
    ] {
        let answer = host.get(&ask(day)).await;
        assert_eq!(
            (answer.0, &answer.1["error"]),
            (status, &json!(code)),
            "{day}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_days_files_are_kept_and_serve_the_next_start() {
    let dir = signed_in_workspace();
    let store = Recordings::of_workspace(dir.path());
    {
        let host = host(dir.path(), true, trading()).await;
        host.loaded(&format!("{SHARES}?symbols=NSE:ITC,BSE:ITC"))
            .await;
        for _ in 0..300 {
            if store.newest_contracts("BSE").expect("read").is_some()
                && store.newest_contracts("NSE").expect("read").is_some()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    let kept = store.newest_contracts("NSE").expect("read");
    assert_eq!(kept, Some((FILE_DAY, nse_file())));

    // The next day, with no internet.
    let next = IstDateTime::new(date!(2026 - 12 - 19), time!(9:00));
    let host = host(dir.path(), false, next).await;
    host.loaded(&format!("{SHARES}?symbols=NSE:ITC,BSE:ITC"))
        .await;
    host.loaded(&format!("{INSTRUMENTS}?underlying=ITC")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_file_still_names_shares_but_not_contracts() {
    let dir = signed_in_workspace();
    Recordings::of_workspace(dir.path())
        .save_contracts(date!(2026 - 12 - 10), "NSE", &nse_file())
        .expect("save");
    let host = host(dir.path(), false, trading()).await;
    host.loaded(&format!("{SHARES}?symbols=NSE:ITC")).await;
    let (status, answer) = host.get(&format!("{INSTRUMENTS}?underlying=ITC")).await;
    assert_eq!(
        (status, &answer["error"]),
        (503, &json!("price_instruments_unavailable"))
    );
    // NIFTY's still come from the broker then.
    let (_, answer) = host.get(&format!("{INSTRUMENTS}?underlying=NIFTY")).await;
    assert_eq!(answer["error"], "account_read_invalid");
}

fn morning(day: time::Date) -> IstDateTime {
    IstDateTime::new(day, time!(9:20))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_carries_its_band_and_measures_from_the_session_before() {
    let dir = signed_in_workspace();
    // Monday: nothing was made at the weekend, and the evening's list, there
    // already, is for Tuesday.
    let monday = host(dir.path(), true, morning(date!(2026 - 12 - 21))).await;
    let itc = monday.itc().await;
    assert_eq!(itc["band"], json!({"day": "2026-12-18", "percent": 20}));
    assert_eq!(
        itc["surveillance"],
        json!({
            "day": "2026-12-18", "gsm": null, "long_term_asm": 2, "short_term_asm": null,
            "esm": null, "insolvency": null, "delivery_only": true,
        })
    );
    let bse = monday.loaded(&format!("{SHARES}?symbols=BSE:ITC")).await;
    assert_eq!(bse["shares"][0]["band"], Value::Null, "NSE's list only");

    let dir = signed_in_workspace();
    let tuesday = host(dir.path(), true, morning(date!(2026 - 12 - 22))).await;
    let itc = tuesday.itc().await;
    assert_eq!(itc["band"], json!({"day": "2026-12-21", "percent": null}));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_that_does_not_read_is_not_replaced_by_an_older_one() {
    let dir = signed_in_workspace();
    let host = host(dir.path(), true, morning(date!(2026 - 12 - 23))).await;
    // Surveillance has no list of the 22nd, so the 21st's holds; the bands'
    // is there and broken.
    for _ in 0..300 {
        let answer = host.loaded(&format!("{SHARES}?symbols=NSE:ITC")).await;
        let itc = &answer["shares"][0];
        assert_eq!(itc["band"], Value::Null);
        if itc["surveillance"]["day"] == "2026-12-21" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no surveillance list");
}

#[tokio::test(flavor = "multi_thread")]
async fn kept_lists_serve_a_start_without_internet_for_a_week() {
    let dir = signed_in_workspace();
    host(dir.path(), true, morning(date!(2026 - 12 - 21)))
        .await
        .itc()
        .await;
    let store = Recordings::of_workspace(dir.path());
    for list in [NseList::Bands, NseList::Surveillance] {
        for _ in 0..300 {
            if store
                .newest_nse_list(list, time::Date::MAX)
                .expect("read")
                .is_some()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    let offline = host(dir.path(), false, morning(date!(2026 - 12 - 24))).await;
    assert_eq!(offline.itc().await["band"]["day"], "2026-12-18");

    let late = host(dir.path(), false, morning(date!(2026 - 12 - 26))).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let answer = late.loaded(&format!("{SHARES}?symbols=NSE:ITC")).await;
    assert_eq!(answer["shares"][0]["band"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_commodities_with_what_a_lot_holds_and_the_last_day_in_them() {
    let dir = signed_in_workspace();
    let host = host(dir.path(), true, trading()).await;
    let answer = host.loaded("/api/v1/prices/commodities").await;
    // No holiday list is held here.
    assert_eq!(answer["session"], Value::Null);
    let rows = answer["commodities"].as_array().expect("rows");
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0],
        json!({
            "code": "GOLD", "name": "Gold", "lot": "1 kg", "per": "10 grams", "price_units": 100, "margin_pct": 12,
            "delivers": true, "options": "2027-01-28",
            "futures": [
                {"instrument": "MCX:81", "expiry": "2026-12-24", "last_day": "2026-12-17"},
                {"instrument": "MCX:82", "expiry": "2027-02-05", "last_day": "2027-01-29"},
                {"instrument": "MCX:85", "expiry": "2027-04-05", "last_day": "2027-03-29"},
            ],
        })
    );
    assert_eq!(rows[1]["options"], Value::Null);

    // The nearest future is in its delivery days, so the next one stands
    // for it.
    let gold = host.loaded(&format!("{INSTRUMENTS}?underlying=GOLD")).await;
    assert_eq!(gold["index"]["instrument"], "MCX:82");
    assert_eq!(gold["future"]["instrument"], "MCX:82");
    assert_eq!(gold["future"]["lot_size"], 100);
    assert_eq!(
        gold["later_futures"],
        json!([{"instrument": "MCX:85", "expiry": "2027-04-05", "lot_size": 100, "price_step": "1"}])
    );
    assert_eq!(gold["options"]["contracts"][0]["instrument"], "MCX:83");
    let zinc = host.loaded(&format!("{INSTRUMENTS}?underlying=ZINC")).await;
    assert_eq!(zinc["index"]["instrument"], "MCX:84");
    assert_eq!(zinc["future"]["price_step"], "0.05");
    assert_eq!(zinc["options"]["contracts"], json!([]));
    let (status, _) = host
        .get(&format!("{INSTRUMENTS}?underlying=ZINC&expiry=2027-01-28"))
        .await;
    assert_eq!(status, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_currencies_from_nses_file() {
    let dir = signed_in_workspace();
    let host = host(dir.path(), true, trading()).await;
    let answer = host.loaded("/api/v1/prices/currencies").await;
    assert_eq!(
        answer["commodities"],
        json!([{
            "code": "USDINR", "name": "US Dollar", "lot": "1,000 dollars", "per": "dollar",
            "price_units": 1000, "margin_pct": 3, "delivers": false, "options": null,
            "futures": [{"instrument": "CDS:5", "expiry": "2026-12-24", "last_day": "2026-12-24"}],
        }])
    );
    let dollar = host
        .loaded(&format!("{INSTRUMENTS}?underlying=USDINR"))
        .await;
    assert_eq!(dollar["index"]["instrument"], "CDS:5");
    assert_eq!(dollar["future"]["lot_size"], 1_000);
    assert_eq!(dollar["future"]["price_step"], "0.0025");
}
