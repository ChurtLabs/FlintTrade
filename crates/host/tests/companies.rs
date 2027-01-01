//! The companies' sizes and sectors through the running host: a local server
//! stands in for NSE's archive.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::collections::BTreeMap;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};

use feed::*;
use flinttrade_core::ist::IstDateTime;
use flinttrade_host::companies::CompanyRoutes;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::{Host, bind_loopback};
use serde_json::{Value, json};
use support::send;
use support::session::{session, signed_in_workspace};
use time::macros::{date, time};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

const HEAD: &str = "Trade Date,Symbol,Series,Security Name,Category,Last Trade Date,\
    Face Value(Rs.),Issue Size,Close Price/Paid up value(Rs.),Market Cap(Rs.)";
const TOTAL_MARKET: &str = "/content/indices/ind_niftytotalmarket_list.csv";
const NIFTY_500: &str = "/content/indices/ind_nifty500list.csv";

/// NSE's packed file of `day` with the sizes of these companies.
fn packed(day: &str, sizes: &[(&str, &str)]) -> Vec<u8> {
    let rows = sizes.iter().map(|(symbol, size)| {
        format!("{day},{symbol},EQ,A LTD   ,Listed ,{day}, 1.00, 1, 1.00,   {size} \n")
    });
    let text = format!("{HEAD}\n{}", rows.collect::<String>());
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in [("mcap28122026.csv", text.as_str()), ("bc28122026.csv", "x")] {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(name, options).expect("start");
        zip.write_all(text.as_bytes()).expect("write");
    }
    zip.finish().expect("finish").into_inner()
}

/// NSE's archive by path (404 for the rest), and what was asked for.
#[derive(Default)]
struct Archive {
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    asked: Mutex<Vec<String>>,
}

impl Archive {
    fn put(&self, path: &str, body: impl Into<Vec<u8>>) {
        let mut files = self.files.lock().expect("files");
        files.insert(path.to_owned(), body.into());
    }

    fn asked(&self) -> usize {
        std::mem::take(&mut *self.asked.lock().expect("asked")).len()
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
            let path = ask.split(' ').nth(1).unwrap_or_default().to_owned();
            let found = archive.files.lock().expect("files").get(&path).cloned();
            archive.asked.lock().expect("asked").push(path);
            let status = if found.is_some() { 200 } else { 404 };
            let body = found.unwrap_or_default();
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

/// A host over the workspace at `root` and the archive at `base`.
async fn host(root: &Path, base: &str, clock: Arc<dyn Clock>) -> (SocketAddr, watch::Sender<bool>) {
    let routes = CompanyRoutes::new(base, clock, root).expect("routes");
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9))).with_companies(routes);
    tokio::spawn(host.serve(listener, receiver));
    (addr, shutdown)
}

async fn ask(addr: SocketAddr) -> (u16, Value) {
    let bearer = format!("Bearer {}", session("practice", false, "desk"));
    let headers = [("Authorization", bearer.as_str())];
    send(
        addr,
        "GET",
        "/api/v1/prices/companies",
        &headers,
        &json!({}),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn sizes_and_sectors_come_together_and_outlast_nse() {
    let dir = signed_in_workspace();
    let rig = rig();
    // Tuesday morning: Monday's file is the newest there is.
    rig.clock
        .set(IstDateTime::new(date!(2026 - 12 - 29), time!(9:20)));
    let archive = Arc::new(Archive::default());
    let base = format!("http://{}", serve(Arc::clone(&archive)).await);
    let clock = || Arc::clone(&rig.clock) as Arc<dyn Clock>;
    let (addr, _stop) = host(dir.path(), &base, clock()).await;
    let (status, _) = send(addr, "GET", "/api/v1/prices/companies", &[], &json!({})).await;
    assert_eq!(status, 401);

    let (status, answer) = ask(addr).await;
    assert_eq!(status, 502, "{answer}");
    assert!(archive.asked() > 0);
    // It is not asked again at once.
    let _ = ask(addr).await;
    assert_eq!(archive.asked(), 0);

    archive.put(
        "/archives/equities/bhavcopy/pr/PR281226.zip",
        packed(
            "28 DEC 2026",
            &[("ITC", "5000000000000.50"), ("TINY", "90")],
        ),
    );
    // A page in place of the longer list: the shorter one is taken.
    archive.put(TOTAL_MARKET, "<html>");
    archive.put(
        NIFTY_500,
        "Company Name,Industry,Symbol,Series,ISIN Code\nITC Ltd.,Fast Moving Consumer Goods,ITC,EQ,X\n\
         New Ltd.,Power,NEW,EQ,Y\n",
    );
    rig.clock
        .set(IstDateTime::new(date!(2026 - 12 - 29), time!(9:30)));
    let whole = json!({"as_of": "2026-12-28", "companies": [
        {"symbol": "ITC", "sector": "Fast Moving Consumer Goods", "size": "5000000000000.50"},
        {"symbol": "NEW", "sector": "Power", "size": null},
        {"symbol": "TINY", "sector": null, "size": "90"},
    ]});
    let (status, answer) = ask(addr).await;
    assert_eq!((status, &answer["data"]), (200, &whole), "{answer}");

    // Started again with NSE gone, the last ones stand.
    let (addr, _stop) = host(dir.path(), "http://127.0.0.1:9", clock()).await;
    let (status, answer) = ask(addr).await;
    assert_eq!((status, &answer["data"]), (200, &whole), "{answer}");

    // The evening's file takes the place of Monday's.
    archive.put(
        "/archives/equities/bhavcopy/pr/PR291226.zip",
        packed("29 DEC 2026", &[("ITC", "5")]),
    );
    rig.clock
        .set(IstDateTime::new(date!(2026 - 12 - 29), time!(19:00)));
    let (addr, _stop) = host(dir.path(), &base, clock()).await;
    let (_, answer) = ask(addr).await;
    assert_eq!(answer["data"]["as_of"], "2026-12-29");
    assert_eq!(answer["data"]["companies"][0]["size"], "5");
}
