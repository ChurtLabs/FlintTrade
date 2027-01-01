//! The price recorder on the host's own feed: a fake broker connection, a
//! clock set by hand and real files.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use feed::*;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::model::InstrumentId;
use flinttrade_feed::subscribe::Mode;
use flinttrade_host::link::{AccessToken, AccountRef, FeedCredential};
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::prices::source::SourceEvent;
use flinttrade_host::recorder::{Recorder, RecorderConfig, RecorderRoutes};
use flinttrade_host::{Host, bind_loopback};
use flinttrade_recordings::{Event, Recorded, Recordings};
use flinttrade_view::engine::{Answer, FeedState, StopReason, TickStatus};
use serde_json::{Value, json};
use support::send;
use support::session::{mint, secret, session, signed_in_workspace};
use time::macros::{date, time};
use tokio::sync::watch;
use upstox_client::feeder::proto::Type;

const GIB: u64 = 1 << 30;
const NIFTY: &str = "NSE_INDEX|Nifty 50";

/// The disk's free space, set by hand.
struct Disk(Arc<AtomicU64>);

fn config(disk: &Arc<AtomicU64>) -> RecorderConfig {
    let free = Arc::clone(disk);
    RecorderConfig {
        flush_every: Duration::from_millis(10),
        check_every: Duration::from_millis(20),
        free_space: Arc::new(move |_| Ok(free.load(Ordering::SeqCst))),
        ..RecorderConfig::default()
    }
}

struct Recording {
    rig: Rig,
    recorder: Arc<Recorder>,
    disk: Disk,
    dir: tempfile::TempDir,
}

fn recording_with(change: impl FnOnce(&mut RecorderConfig)) -> Recording {
    recording_in(signed_in_workspace(), change)
}

fn recording_in(dir: tempfile::TempDir, change: impl FnOnce(&mut RecorderConfig)) -> Recording {
    let rig = rig();
    let disk = Arc::new(AtomicU64::new(100 * GIB));
    let mut config = config(&disk);
    change(&mut config);
    let clock = Arc::clone(&rig.clock) as Arc<dyn Clock>;
    let recorder = Recorder::start(dir.path(), clock, config).expect("recorder");
    rig.service.record_with(Arc::clone(&recorder));
    Recording {
        rig,
        recorder,
        disk: Disk(disk),
        dir,
    }
}

fn recording() -> Recording {
    recording_with(|_| {})
}

impl Drop for Recording {
    /// Ends the threads, as FlintTrade does when it closes: a test that ended
    /// while DuckDB still packed a part took DuckDB down under it.
    fn drop(&mut self) {
        self.recorder.stop();
    }
}

impl Recording {
    /// Opens a desk stream and the broker's connection behind it.
    async fn desk(&self, instruments: &[&str]) -> Stream {
        let mut desk = Stream::new(open(&self.rig, Some(DESK), instruments, "last").await);
        self.rig.connector.connect();
        desk.status(FeedState::Connected, None).await;
        desk
    }

    fn quote(&self, key: &str, price: f64) {
        self.rig
            .connector
            .send(frame(Type::LiveFeed, vec![(key, ltpc(price))]));
    }

    async fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        for _ in 0..300 {
            if done(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{what}: {:?}", self.recorder.report());
    }

    async fn written(&self, count: u64) {
        self.until("not written", |r| r.recorder.report().written >= count)
            .await;
    }

    /// Stops the recorder, as the host's own stop does.
    async fn stop(&self) {
        let recorder = Arc::clone(&self.recorder);
        tokio::task::spawn_blocking(move || recorder.stop())
            .await
            .expect("stop");
    }

    /// Stops it, and reads the day as the next start packs it.
    async fn read(&self, day: time::Date) -> Vec<Recorded> {
        self.stop().await;
        read(self.dir.path(), day)
    }
}

fn read(workspace: &Path, day: time::Date) -> Vec<Recorded> {
    let store = Recordings::of_workspace(workspace);
    for part in store.unpacked().expect("parts") {
        store.pack(&part).expect("pack");
    }
    let mut rows = Vec::new();
    store.replay(day, None, |row| rows.push(row)).expect("read");
    rows
}

/// Each line in short: `7.43 NSE:X`, `connected`.
fn short(rows: &[Recorded]) -> Vec<String> {
    rows.iter()
        .map(|row| match &row.event {
            Event::Connected => "connected".to_owned(),
            Event::Lost => "lost".to_owned(),
            Event::Missed => "missed".to_owned(),
            Event::Unsubscribed(instrument) => format!("left {instrument}"),
            Event::Quote { quote, .. } => format!(
                "{} {}",
                quote.last_price.map(|p| p.to_string()).unwrap_or_default(),
                quote.instrument
            ),
        })
        .collect()
}

const DAY: time::Date = date!(2026 - 12 - 18);

#[tokio::test]
async fn records_what_the_desk_watches_exactly_and_marks_the_ends() {
    let r = recording();
    let _desk = r.desk(&["NSE:INE669E01016"]).await;
    r.quote("NSE_EQ|INE669E01016", 7.43);
    r.quote("NSE_EQ|INE669E01016", 7.44);
    r.written(2).await;
    let rows = r.read(DAY).await;
    assert_eq!(
        short(&rows),
        [
            "missed",
            "connected",
            "7.43 NSE:INE669E01016",
            "7.44 NSE:INE669E01016",
            "missed",
        ]
    );
    assert_eq!((rows[2].broker.as_str(), rows[2].feed), ("upstox", 1));
    assert_eq!(rows[2].at, trading());
    // Nothing of the account or its token is in the files.
    for day in std::fs::read_dir(r.dir.path().join("recordings")).expect("days") {
        for part in std::fs::read_dir(day.expect("day").path()).expect("parts") {
            let bytes = std::fs::read(part.expect("part").path()).expect("part");
            for private in [TOKEN, "main"] {
                assert!(
                    !bytes
                        .windows(private.len())
                        .any(|w| w == private.as_bytes()),
                    "{private}"
                );
            }
        }
    }
}

#[tokio::test]
async fn keeps_recording_the_indices_after_the_last_desk_closes() {
    let r = recording();
    let desk = r.desk(&["NFO:35000"]).await;
    let held = r.rig.connector.held();
    assert_eq!(held["NSE_FO|35000"], Mode::Ltpc);
    for index in [NIFTY, "NSE_INDEX|Nifty Bank", "NSE_INDEX|India VIX"] {
        assert_eq!(held[index], Mode::Ltpc, "{index}");
    }
    assert!(held.contains_key("BSE_INDEX|SENSEX"));
    r.quote("NSE_FO|35000", 101.05);
    r.written(1).await;

    drop(desk);
    r.until("the desk's own is dropped", |r| {
        !r.rig.connector.held().contains_key("NSE_FO|35000")
    })
    .await;
    assert!(r.rig.connector.held().contains_key(NIFTY));
    r.quote(NIFTY, 24_123.47);
    r.written(2).await;
    let rows = short(&r.read(DAY).await);
    assert!(rows.contains(&"left NFO:35000".to_owned()), "{rows:?}");
    assert!(
        rows.contains(&"24123.47 NSE_INDEX:Nifty 50".to_owned()),
        "{rows:?}"
    );
}

#[tokio::test]
async fn a_lost_feed_is_recorded_as_a_gap() {
    let r = recording();
    let _desk = r.desk(&["NFO:35000"]).await;
    r.quote("NSE_FO|35000", 101.05);
    r.rig
        .connector
        .send(SourceEvent::Reconnecting { attempt: 1 });
    r.rig
        .connector
        .send(SourceEvent::Reconnecting { attempt: 2 });
    r.rig.connector.send(SourceEvent::Open);
    r.quote("NSE_FO|35000", 101.10);
    r.written(2).await;
    assert_eq!(
        short(&r.read(DAY).await),
        [
            "missed",
            "connected",
            "101.05 NFO:35000",
            "lost",
            "connected",
            "101.10 NFO:35000",
            "missed",
        ]
    );
}

#[tokio::test]
async fn a_closed_market_ends_the_recording_and_the_next_day_starts_its_own() {
    let r = recording();
    let mut desk = r.desk(&["NFO:35000"]).await;
    r.quote("NSE_FO|35000", 101.05);
    r.written(1).await;
    let account = AccountRef::parse("upstox/main").expect("account");
    let hub = r.rig.service.hub(&account).expect("hub");
    r.rig.clock.set(IstDateTime::new(DAY, time!(18:00)));
    hub.reconcile();
    desk.status(FeedState::Stopped, Some(StopReason::MarketClosed))
        .await;
    // Monday.
    let monday = date!(2026 - 12 - 21);
    r.rig.clock.set(IstDateTime::new(monday, time!(10:00)));
    hub.reconcile();
    r.rig.connector.connect();
    settle().await;
    r.quote("NSE_FO|35000", 102.05);
    r.written(2).await;
    r.stop().await;
    let friday = short(&read(r.dir.path(), DAY));
    assert_eq!(friday.last().map(String::as_str), Some("lost"));
    let rows = short(&read(r.dir.path(), monday));
    assert_eq!(rows[0], "connected");
    assert_eq!(rows[1], "102.05 NFO:35000");
}

#[tokio::test]
async fn a_full_disk_stops_the_recording_and_not_the_prices() {
    let r = recording();
    let mut desk = r.desk(&["NFO:35000"]).await;
    r.quote("NSE_FO|35000", 101.05);
    r.written(1).await;

    r.disk.0.store(GIB / 2, Ordering::SeqCst);
    r.until("pauses", |r| r.recorder.report().faults == ["disk_low"])
        .await;
    r.quote("NSE_FO|35000", 101.10);
    desk.until(|seen| {
        quotes(seen)
            .iter()
            .any(|(_, price, _)| price.as_deref() == Some("101.10"))
    })
    .await;
    r.until("counts it", |r| r.recorder.report().dropped == 1)
        .await;
    assert_eq!(r.recorder.report().written, 1);

    r.disk.0.store(100 * GIB, Ordering::SeqCst);
    r.until("resumes", |r| r.recorder.report().faults.is_empty())
        .await;
    r.quote("NSE_FO|35000", 101.15);
    r.written(2).await;
    assert_eq!(
        short(&r.read(DAY).await),
        [
            "missed",
            "connected",
            "101.05 NFO:35000",
            "missed",
            "missed",
            "101.15 NFO:35000",
            "missed",
        ]
    );
}

#[tokio::test]
async fn a_folder_that_refuses_writes_is_a_fault_and_recovers() {
    let dir = signed_in_workspace();
    // A file where the folder belongs.
    std::fs::write(dir.path().join("recordings"), b"").expect("file");
    let r = recording_in(dir, |_| {});
    let _desk = r.desk(&["NFO:35000"]).await;
    r.quote("NSE_FO|35000", 101.05);
    r.until("a fault", |r| r.recorder.report().dropped > 0)
        .await;
    std::fs::remove_file(r.dir.path().join("recordings")).expect("remove");
    r.until("recovers", |r| r.recorder.report().faults.is_empty())
        .await;
    r.quote("NSE_FO|35000", 101.10);
    r.written(1).await;
    let rows = short(&r.read(DAY).await);
    assert_eq!(rows[..2], ["missed", "101.10 NFO:35000"]);
}

#[tokio::test]
async fn parts_are_packed_while_it_runs_and_a_crash_is_picked_up() {
    let dir = signed_in_workspace();
    // What a crash left the day before.
    let store = Recordings::of_workspace(dir.path());
    let yesterday = date!(2026 - 12 - 17);
    let mut part = store.begin(yesterday).expect("part");
    part.write(&Recorded {
        at: IstDateTime::new(yesterday, time!(10:00)),
        broker: "upstox".into(),
        feed: 1,
        event: Event::Connected,
    })
    .expect("line");
    part.finish().expect("finish");

    let r = recording_in(dir, |config| config.roll_bytes = 1);
    let _desk = r.desk(&["NFO:35000"]).await;
    r.quote("NSE_FO|35000", 101.05);
    r.written(1).await;
    r.until("packs", |_| {
        store.unpacked().expect("parts").is_empty()
            && store.days().expect("days") == [yesterday, DAY]
    })
    .await;
    let mut seen = 0;
    store.replay(DAY, None, |_| seen += 1).expect("read");
    assert_eq!(seen, 3);
}

#[tokio::test]
async fn two_accounts_do_not_record_a_price_twice() {
    let r = recording();
    let clock = Arc::clone(&r.rig.clock) as Arc<dyn Clock>;
    let nifty: InstrumentId = "NFO:35000".parse().expect("id");
    let quote = |price: &str| flinttrade_feed::model::Quote {
        instrument: nifty.clone(),
        detail: None,
        last_price: price.parse().ok(),
        last_quantity: None,
        last_traded_at: None,
        previous_close: None,
        volume: None,
        open_interest: None,
        greeks: None,
        depth: Vec::new(),
    };
    let (first, second) = (r.recorder.feed("upstox"), r.recorder.feed("upstox"));
    let now = clock.now();
    first.connected(now);
    second.connected(now);
    first.quote(now, &quote("1.05"), false);
    second.quote(now, &quote("1.05"), false);
    first.quote(now, &quote("1.10"), false);
    second.quote(now, &quote("1.10"), false);
    // The first goes: the second takes over.
    first.closed(now);
    second.quote(now, &quote("1.15"), false);
    let rows = r.read(DAY).await;
    let prices: Vec<_> = rows
        .iter()
        .filter(|row| matches!(row.event, Event::Quote { .. }))
        .map(|row| row.feed)
        .collect();
    assert_eq!(prices, [1, 1, 2]);
}

#[tokio::test]
async fn a_queue_that_overflows_marks_the_gap_and_never_waits() {
    let r = recording_with(|config| config.queue = 4);
    let feed = r.recorder.feed("upstox");
    let now = trading();
    feed.connected(now);
    let quote = flinttrade_feed::model::Quote {
        instrument: "NFO:35000".parse().expect("id"),
        detail: None,
        last_price: "1.05".parse().ok(),
        last_quantity: None,
        last_traded_at: None,
        previous_close: None,
        volume: None,
        open_interest: None,
        greeks: None,
        depth: Vec::new(),
    };
    for _ in 0..20_000 {
        feed.quote(now, &quote, false);
    }
    let report = r.recorder.report();
    assert_eq!(report.received, 20_000);
    assert!(report.dropped > 0);
    r.until("settles", |r| r.recorder.report().waiting == 0)
        .await;
    feed.quote(now, &quote, false);
    let report = r.recorder.report();
    let rows = short(&r.read(DAY).await);
    let priced = rows.iter().filter(|row| row.starts_with("1.05")).count() as u64;
    assert_eq!(priced, 20_001 - report.dropped);
    // One at the start, one at the end, and one at each gap.
    assert!(rows.iter().filter(|row| *row == "missed").count() > 2);
}

// ---- The routes ----

struct Served {
    recording: Recording,
    addr: std::net::SocketAddr,
    seen: support::Seen,
    _stop: watch::Sender<bool>,
}

async fn served() -> Served {
    let recording = recording();
    let seen: support::Seen = Arc::default();
    let flask = support::flask(Arc::clone(&seen)).await;
    let listener = bind_loopback("127.0.0.1:0".parse().expect("addr"))
        .await
        .expect("listen");
    let addr = listener.local_addr().expect("addr");
    let routes = RecorderRoutes::new(
        Arc::clone(&recording.recorder),
        Arc::clone(&recording.rig.service),
        recording.dir.path(),
    );
    let host = Host::new(None, flask)
        .with_prices(Arc::clone(&recording.rig.service))
        .with_recorder(routes);
    let (stop, receiver) = watch::channel(false);
    tokio::spawn(host.serve(listener, receiver));
    Served {
        recording,
        addr,
        seen,
        _stop: stop,
    }
}

const RECORDER: &str = "/api/v1/data/recorder";

impl Served {
    async fn send(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let token = format!("Bearer {}", session("practice", false, "j1"));
        send(self.addr, method, path, &[("Authorization", &token)], body).await
    }
}

#[tokio::test]
async fn the_desk_reads_the_recorders_state_from_the_host() {
    let s = served().await;
    let _desk = s.recording.desk(&["NFO:35000"]).await;
    s.recording.quote("NSE_FO|35000", 101.05);
    s.recording.written(1).await;
    let (status, body) = s
        .send("GET", "/api/v1/data/ticks/status", &json!(null))
        .await;
    assert_eq!(status, 200);
    let answer: Answer<TickStatus> = serde_json::from_value(body).expect("tick status");
    assert_eq!(answer.status, "success");
    let ticks = answer.data;
    assert!(ticks.enabled && ticks.running && ticks.connected);
    assert_eq!((ticks.tick_count, ticks.persisted_tick_count), (1, Some(1)));
    assert_eq!(ticks.last_error, None);
    assert_eq!(ticks.watchlist["ltp"].len(), 4);

    let (status, body) = s.send("GET", RECORDER, &json!(null)).await;
    assert_eq!(status, 200);
    let data = &body["data"];
    assert_eq!(data["state"], "recording");
    assert_eq!(data["enabled"], true);
    assert_eq!(data["limit_bytes"], 20_000_000_000_u64);
    assert_eq!(data["instruments"]["NSE_INDEX:Nifty 50"], "last");
    assert_eq!(data["days"], json!(["2026-12-18"]));
    assert!(data["used_bytes"].as_u64().expect("bytes") > 0);
}

#[tokio::test]
async fn the_user_turns_it_off_sets_its_limit_and_picks_what_it_adds() {
    let s = served().await;
    let _desk = s.recording.desk(&["NFO:35000"]).await;
    let (status, body) = s
        .send(
            "PUT",
            RECORDER,
            &json!({"limit_bytes": 5_000_000_000_u64, "instruments": {"NSE:INE669E01016": "depth"}}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let held = s.recording.rig.connector.held();
    assert_eq!(held["NSE_EQ|INE669E01016"], Mode::Full);
    assert!(!held.contains_key(NIFTY));

    let (status, body) = s.send("PUT", RECORDER, &json!({"enabled": false})).await;
    assert_eq!(status, 200);
    assert_eq!(body["data"]["state"], "off");
    // What was not sent stays.
    assert_eq!(body["data"]["limit_bytes"], 5_000_000_000_u64);
    let held = s.recording.rig.connector.held();
    assert_eq!(held.keys().collect::<Vec<_>>(), ["NSE_FO|35000"]);
    s.recording.quote("NSE_FO|35000", 101.05);
    settle().await;
    assert_eq!(s.recording.recorder.report().received, 0);

    // The next run keeps the choice.
    let next = recording_in(
        {
            let dir = tempfile::tempdir().expect("dir");
            std::fs::copy(
                s.recording.dir.path().join("recorder.json"),
                dir.path().join("recorder.json"),
            )
            .expect("copy");
            dir
        },
        |_| {},
    );
    assert!(!next.recorder.settings().enabled);
    assert_eq!(next.recorder.settings().limit_bytes, 5_000_000_000);
}

#[tokio::test]
async fn a_setting_that_does_not_read_changes_nothing() {
    let s = served().await;
    let before = s.recording.recorder.settings();
    for bad in [
        json!({}),
        json!([]),
        json!({"enabled": "no"}),
        json!({"limit_bytes": 10}),
        json!({"limit": 5}),
        json!({"instruments": {"NIFTY": "last"}}),
        json!({"instruments": {"NFO:35000": "full"}}),
        json!({"instruments": {"NCDEX:1": "last"}}),
    ] {
        let (status, body) = s.send("PUT", RECORDER, &bad).await;
        assert_eq!(status, 400, "{bad} {body}");
        assert_eq!(body["status"], "error");
    }
    assert_eq!(s.recording.recorder.settings(), before);
}

#[tokio::test]
async fn only_a_signed_in_screen_reaches_the_routes() {
    let s = served().await;
    let unlock = mint(
        &json!({"sub": "owner", "exp": 4_102_444_800_i64, "type": "partial", "jti": "p"}),
        secret(),
    );
    for token in ["", "Bearer nonsense", &format!("Bearer {unlock}")] {
        for (method, path) in [
            ("GET", "/api/v1/data/ticks/status"),
            ("GET", RECORDER),
            ("PUT", RECORDER),
        ] {
            let (status, _) = send(
                s.addr,
                method,
                path,
                &[("Authorization", token)],
                &json!({"enabled": false}),
            )
            .await;
            assert_eq!(status, 401, "{method} {path} {token}");
        }
    }
    let token = format!("Bearer {}", session("practice", false, "j1"));
    let (status, _) = send(
        s.addr,
        "PUT",
        RECORDER,
        &[("Authorization", &token), ("X-API-Key", "k")],
        &json!({"enabled": false}),
    )
    .await;
    assert_eq!(status, 403);
    assert!(s.recording.recorder.settings().enabled);
    // Flask never saw one.
    assert!(s.seen.lock().expect("seen").is_empty());
}

#[tokio::test]
async fn a_removed_account_is_not_recorded_any_more() {
    let s = served().await;
    let _desk = s.recording.desk(&["NFO:35000"]).await;
    let (status, _) = s
        .send(
            "DELETE",
            "/api/v1/native/accounts/upstox/main",
            &json!(null),
        )
        .await;
    assert_eq!(status, 200);
    let account = AccountRef::parse("upstox/main").expect("account");
    assert!(s.recording.rig.service.hub(&account).is_none());
    assert!(
        s.recording
            .rig
            .connector
            .last()
            .2
            .lock()
            .expect("wire")
            .closed
    );
}

#[tokio::test]
async fn a_limit_reached_by_today_alone_stops_the_recording() {
    // The smallest limit is a gigabyte, so the files are only said to be big.
    let big = Arc::new(AtomicBool::new(false));
    let told = Arc::clone(&big);
    let r = recording_with(move |config| {
        config.used_space = Arc::new(move |store| {
            if told.load(Ordering::SeqCst) {
                Ok(50 * GIB)
            } else {
                store.bytes()
            }
        });
    });
    let _desk = r.desk(&["NFO:35000"]).await;
    r.quote("NSE_FO|35000", 101.05);
    r.written(1).await;
    big.store(true, Ordering::SeqCst);
    r.until("pauses", |r| {
        r.recorder.report().faults == ["limit_reached"]
    })
    .await;
    big.store(false, Ordering::SeqCst);
    r.until("resumes", |r| r.recorder.report().faults.is_empty())
        .await;
}

fn signed_in(account: &str, token: &str) -> (AccountRef, FeedCredential) {
    let account = AccountRef {
        adapter: "upstox".to_owned(),
        account: account.to_owned(),
    };
    let credential = FeedCredential {
        token: AccessToken::new(token),
        user: String::new(),
        expires_at: 4_102_444_800,
    };
    (account, credential)
}

#[tokio::test]
async fn it_records_with_no_desk_open_once_an_account_is_signed_in() {
    let r = recording();
    let keep = |kept| *r.rig.link.kept.lock().expect("kept") = Some(kept);
    keep(Vec::new());
    r.rig.service.open_kept().await;
    assert_eq!(r.rig.connector.opens(), 0, "nobody signed in");

    keep(vec![signed_in("main", "one"), signed_in("second", "two")]);
    let looking = tokio::spawn(Arc::clone(&r.rig.service).keep_recording());
    r.until("not opened", |r| r.rig.connector.opens() == 2)
        .await;
    looking.abort();
    let opened: Vec<_> = {
        let opened = r.rig.connector.opened.lock().expect("opened");
        opened
            .iter()
            .map(|(_, sink, wire)| (sink.clone(), Arc::clone(wire)))
            .collect()
    };
    for (sink, wire) in &opened {
        wire.lock().expect("wire").open = true;
        sink.send(SourceEvent::Open);
    }
    r.until("not subscribed", |_| {
        opened
            .iter()
            .all(|(_, wire)| wire.lock().expect("wire").held.contains_key(NIFTY))
    })
    .await;
    // The second's first: whichever comes first is the one written.
    for (sink, _) in opened.iter().rev() {
        sink.send(frame(Type::LiveFeed, vec![(NIFTY, ltpc(25_350.15))]));
    }
    r.written(1).await;
    r.stop().await;
    let rows = short(&r.read(DAY).await);
    let quotes = rows
        .iter()
        .filter(|row| row.starts_with("25350.15"))
        .count();
    assert_eq!(quotes, 1, "both accounts carry it, one is written");
}

#[tokio::test]
async fn it_opens_nothing_while_recording_is_off() {
    let r = recording();
    let mut settings = r.recorder.settings();
    settings.enabled = false;
    r.recorder.set(settings).expect("off");
    *r.rig.link.kept.lock().expect("kept") = Some(vec![signed_in("main", "one")]);
    r.rig.service.open_kept().await;
    assert_eq!(r.rig.connector.opens(), 0);
}
