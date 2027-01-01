//! How long a price takes through the engine: from the broker's message to
//! the bytes the desk reads, for an option chain, a chart and a watchlist
//! at once. Run by hand or by the nightly speed run
//! (`scripts/measure-desk.py`), in a release build:
//!
//! ```text
//! cargo test --release -p flinttrade-host --test price_speed -- --ignored --nocapture
//! ```
//!
//! The broker's own network is not in it, and neither is the desk's window.

#[path = "support/feed.rs"]
mod feed;

use std::time::Instant;

use feed::*;
use flinttrade_view::engine::{FeedState, PriceEvent};
use upstox_client::feeder::proto::Type;

/// About what those widgets ask for: 50 strikes of calls and puts, and ten
/// more.
const INSTRUMENTS: usize = 110;
const MESSAGES: usize = 200;

#[tokio::test]
#[ignore = "a measurement, for a release build"]
async fn how_long_a_price_takes_through_the_engine() {
    let ids: Vec<String> = (0..INSTRUMENTS)
        .map(|n| format!("NFO:{}", 35_000 + n))
        .collect();
    let keys: Vec<String> = (0..INSTRUMENTS)
        .map(|n| format!("NSE_FO|{}", 35_000 + n))
        .collect();
    let asked: Vec<&str> = ids.iter().map(String::as_str).collect();
    let rig = rig();
    let mut stream = Stream::new(open(&rig, Some(DESK), &asked, "last").await);
    rig.connector.connect();
    stream.status(FeedState::Connected, None).await;

    let mut times = Vec::new();
    for message in 0..MESSAGES {
        #[allow(clippy::cast_precision_loss)]
        let price = 100.0 + message as f64 / 20.0;
        stream.seen.clear();
        let feeds = keys.iter().map(|key| (key.as_str(), ltpc(price))).collect();
        let sent = frame(Type::LiveFeed, feeds);
        let begun = Instant::now();
        rig.connector.send(sent);
        stream
            .until(|seen| {
                let read = seen.iter().filter(|e| matches!(e, PriceEvent::Quote(_)));
                read.count() >= INSTRUMENTS
            })
            .await;
        times.push(begun.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    let figures = serde_json::json!({ "price_engine_ms": times[MESSAGES * 95 / 100 - 1] });
    eprintln!("{figures}");
    if let Some(file) = std::env::var_os("FLINTTRADE_SPEED_OUT") {
        std::fs::write(file, figures.to_string()).expect("written");
    }
}
