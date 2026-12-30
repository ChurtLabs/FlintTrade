//! Order flow through the running host: the pretend feed's five levels in,
//! the route's answer out.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::net::SocketAddr;
use std::sync::Arc;

use feed::*;
use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_host::flow::FlowRoutes;
use flinttrade_host::prices::source::SourceEvent;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_view::engine::{Answer, FeedState};
use flinttrade_view::flow::{FlowRead, Hurried};
use serde_json::{Value, json};
use support::send;
use support::session::{session, signed_in_workspace};
use time::macros::{date, time};
use tokio::sync::watch;
use upstox_client::feeder::proto::{
    Feed, FullFeed, Ltpc, MarketFullFeed, MarketLevel, Quote, RequestMode, Type, feed::FeedUnion,
    full_feed::FullFeedUnion,
};

const KEY: &str = "NSE_FO|35000";

/// The five levels (only the best of them) at 100 and 100.1, with the last
/// trade at `price` and `volume` traded today.
fn full(price: f64, volume: i64, at: IstDateTime) -> Feed {
    let market = MarketFullFeed {
        ltpc: Some(Ltpc {
            ltp: price,
            ltt: at.unix_millis(),
            ltq: 50,
            cp: 99.0,
            iep: None,
            cts_vwap: None,
        }),
        market_level: Some(MarketLevel {
            bid_ask_quote: vec![Quote {
                bid_q: 1500,
                bid_p: 100.0,
                ask_q: 900,
                ask_p: 100.1,
            }],
        }),
        vtt: volume,
        ..MarketFullFeed::default()
    };
    Feed {
        feed_union: Some(FeedUnion::FullFeed(FullFeed {
            full_feed_union: Some(FullFeedUnion::MarketFf(market)),
        })),
        request_mode: RequestMode::FullD5 as i32,
    }
}

async fn get(addr: SocketAddr, query: &str) -> (u16, Value) {
    let bearer = format!("Bearer {}", session("practice", false, "desk"));
    let headers = [("Authorization", bearer.as_str())];
    let path = format!("/api/v1/prices/flow?{query}");
    send(addr, "GET", &path, &headers, &json!({})).await
}

#[tokio::test(flavor = "multi_thread")]
async fn counts_what_is_bought_and_sold_while_the_five_levels_stream() {
    let dir = signed_in_workspace();
    let rig = rig();
    let day = date!(2026 - 12 - 18);
    let now = |time| IstDateTime::new(day, time);
    rig.clock.set(now(time!(10:30)));
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (_shutdown, receiver) = watch::channel(false);
    let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9)))
        .with_flow(FlowRoutes::new(Arc::clone(&rig.service), dir.path()));
    tokio::spawn(host.serve(listener, receiver));

    let asked = "instrument=NFO:35000";
    let (status, answer) = get(addr, asked).await;
    assert_eq!((status, &answer["error"]), (404, &json!("no_flow_yet")));

    let mut stream = Stream::new(open(&rig, Some(DESK), &["NFO:35000"], "depth").await);
    rig.connector.connect();
    stream.status(FeedState::Connected, None).await;
    let live = |price, volume, at| -> SourceEvent {
        frame(Type::LiveFeed, vec![(KEY, full(price, volume, now(at)))])
    };
    let first = full(100.0, 1_000, now(time!(10:29:59)));
    rig.connector
        .send(frame(Type::InitialFeed, vec![(KEY, first)]));
    rig.connector.send(live(100.1, 1_150, time!(10:30:01)));
    rig.connector.send(live(100.0, 1_200, time!(10:30:02)));
    stream.until(|seen| quotes(seen).len() >= 3).await;

    let read = async |query: &str| -> FlowRead {
        let (status, answer) = get(addr, query).await;
        assert_eq!(status, 200, "{answer}");
        serde_json::from_value::<Answer<FlowRead>>(answer)
            .expect("answer")
            .data
    };
    let by_price = read(asked).await;
    assert_eq!(by_price.instrument, "NFO:35000");
    assert_eq!(by_price.since, now(time!(10:30)));
    assert_eq!(by_price.missed, 0);
    let price = |text: &str| -> Decimal { text.parse().expect("price") };
    assert_eq!(by_price.prices, [price("100.1"), price("100")]);
    let [stretch] = by_price.stretches.as_slice() else {
        panic!("one stretch: {by_price:?}");
    };
    assert_eq!((stretch.from.as_str(), stretch.running), ("10:30:00", 100));
    assert_eq!((stretch.traded.bought, stretch.traded.sold), (150, 50));
    assert_eq!(stretch.at_prices[0].bought, 150);
    assert_eq!(stretch.at_prices[1].sold, 50);

    let trades = read("instrument=NFO:35000&part=trades&every=5")
        .await
        .trades;
    let told: Vec<_> = trades.iter().map(|t| (t.units, t.hurried)).collect();
    assert_eq!(
        told,
        [(50, Some(Hurried::Seller)), (150, Some(Hurried::Buyer))]
    );

    let levels = read("instrument=NFO:35000&part=levels").await;
    assert_eq!(levels.moments.len(), 1);
    assert_eq!(levels.moments[0].offers, [900, 0]);
    assert_eq!(levels.moments[0].bids, [0, 1500]);

    for wrong in [
        "",
        "instrument=what",
        "instrument=NFO:35000&every=7",
        "instrument=NFO:35000&part=all",
        "instrument=NFO:35000&other=1",
    ] {
        let (status, answer) = get(addr, wrong).await;
        assert_eq!((status, &answer["error"]), (400, &json!("flow_invalid")));
    }
    let path = "/api/v1/prices/flow?instrument=NFO:35000";
    assert_eq!(send(addr, "GET", path, &[], &json!({})).await.0, 401);
}
