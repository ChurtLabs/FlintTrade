//! Decoding feed frames built by hand, with no network.
//!
//! Most frames are the Upstox SDK's own prost messages, built here and
//! encoded to bytes. One is written byte by byte from the protobuf wire
//! format, without prost, so the SDK's types are tested against the
//! `.proto`'s tags and wire types and not only against themselves.

use std::collections::HashMap;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::FeedError;
use flinttrade_feed::decode::decode_frame;
use flinttrade_feed::model::{DepthLevel, Detail, FrameKind, MarketPhase, Refused};
use prost::Message;
use time::macros::{date, time};
use upstox_client::feeder::proto::{
    Feed, FeedResponse, FirstLevelWithGreeks, FullFeed, IndexFullFeed, Ltpc, MarketFullFeed,
    MarketInfo, MarketLevel, MarketStatus, OptionGreeks, Quote, RequestMode, Type, feed::FeedUnion,
    full_feed::FullFeedUnion,
};

/// 18 Dec 2026, 10:30:12.345 IST.
const TRADED_AT: i64 = 1_797_570_012_345;
/// 18 Dec 2026, 10:30:40 IST.
const SENT_AT: i64 = 1_797_570_040_000;

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

fn ltpc(ltp: f64, ltq: i64, cp: f64) -> Ltpc {
    Ltpc {
        ltp,
        ltt: TRADED_AT,
        ltq,
        cp,
        iep: None,
        cts_vwap: None,
    }
}

fn response(kind: Type, feeds: Vec<(&str, Feed)>) -> Vec<u8> {
    FeedResponse {
        r#type: kind as i32,
        feeds: feeds
            .into_iter()
            .map(|(key, feed)| (key.to_owned(), feed))
            .collect(),
        current_ts: SENT_AT,
        market_info: None,
    }
    .encode_to_vec()
}

fn level(bid_p: f64, bid_q: i64, ask_p: f64, ask_q: i64) -> Quote {
    Quote {
        bid_q,
        bid_p,
        ask_q,
        ask_p,
    }
}

#[test]
fn reads_ltpc_mode_into_exact_decimals_in_ist() {
    let bytes = response(
        Type::LiveFeed,
        vec![(
            "NSE_FO|35000",
            Feed {
                feed_union: Some(FeedUnion::Ltpc(ltpc(101.07, 75, 99.5))),
                request_mode: RequestMode::Ltpc as i32,
            },
        )],
    );
    let frame = decode_frame(&bytes).expect("decodes").expect("has a quote");
    assert_eq!(frame.kind, FrameKind::Live);
    assert_eq!(
        frame.sent_at,
        Some(IstDateTime::new(date!(2026 - 12 - 18), time!(10:30:40)))
    );
    assert!(frame.segments.is_empty() && frame.refused.is_empty());
    let [quote] = frame.quotes.as_slice() else {
        panic!("one quote")
    };
    assert_eq!(quote.instrument.to_string(), "NFO:35000");
    assert_eq!(
        (quote.exchange(), quote.instrument.token()),
        (Exchange::Nfo, "35000")
    );
    assert_eq!(quote.detail, Some(Detail::Last));
    // As sent, though 101.07 is off this contract's ₹0.05 tick.
    assert_eq!(
        quote.last_price.map(|p| p.to_string()),
        Some("101.07".to_owned())
    );
    assert_eq!(
        quote.previous_close.map(|p| p.to_string()),
        Some("99.50".to_owned())
    );
    assert_eq!(quote.last_quantity, Some(75));
    let at = quote.last_traded_at.expect("trade time");
    assert_eq!(at.date(), date!(2026 - 12 - 18));
    assert_eq!(at.time(), time!(10:30:12.345));
    assert_eq!(at.as_offset().offset().whole_minutes(), 330);
    assert_eq!(
        (quote.volume, quote.open_interest, quote.greeks),
        (None, None, None)
    );
    assert!(quote.depth.is_empty());
}

#[test]
fn reads_full_mode_with_five_levels_volume_and_open_interest() {
    let market = MarketFullFeed {
        ltpc: Some(ltpc(245.35, 50, 230.0)),
        market_level: Some(MarketLevel {
            bid_ask_quote: vec![
                level(245.3, 1500, 245.4, 900),
                level(245.25, 750, 245.45, 1200),
                level(245.2, 300, 245.5, 75),
                level(245.15, 0, 0.0, 0),
                level(0.0, 0, 245.6, 150),
            ],
        }),
        option_greeks: Some(OptionGreeks {
            delta: 0.52,
            theta: -11.4,
            gamma: 0.0012,
            vega: 18.7,
            rho: 0.9,
        }),
        market_ohlc: None,
        atp: 241.12,
        vtt: 1_234_500,
        oi: 3_456_750.0,
        iv: 14.25,
        ..MarketFullFeed::default()
    };
    let bytes = response(
        Type::InitialFeed,
        vec![(
            "NSE_FO|45450",
            Feed {
                feed_union: Some(FeedUnion::FullFeed(FullFeed {
                    full_feed_union: Some(FullFeedUnion::MarketFf(market)),
                })),
                request_mode: RequestMode::FullD5 as i32,
            },
        )],
    );
    let frame = decode_frame(&bytes).expect("decodes").expect("has a quote");
    assert_eq!(frame.kind, FrameKind::Snapshot);
    let quote = &frame.quotes[0];
    assert_eq!(quote.detail, Some(Detail::Depth));
    assert_eq!(quote.last_price, Some(d("245.35")));
    assert_eq!(quote.volume, Some(1_234_500));
    assert_eq!(quote.open_interest, Some(3_456_750));
    let greeks = quote.greeks.expect("greeks");
    assert_eq!(
        (
            greeks.iv,
            greeks.delta,
            greeks.gamma,
            greeks.theta,
            greeks.vega
        ),
        (14.25, 0.52, 0.0012, -11.4, 18.7)
    );
    assert_eq!(quote.depth.len(), 5);
    assert_eq!(
        quote.depth[0],
        DepthLevel {
            bid_price: Some(d("245.30")),
            bid_quantity: 1500,
            ask_price: Some(d("245.40")),
            ask_quantity: 900,
        }
    );
    // A side with no price reads as none, never ₹0.
    assert_eq!(quote.depth[3].ask_price, None);
    assert_eq!(quote.depth[4].bid_price, None);
    assert_eq!(quote.depth[4].ask_price, Some(d("245.60")));
}

#[test]
fn reads_option_greeks_mode_with_the_best_level() {
    let bytes = response(
        Type::LiveFeed,
        vec![(
            "NSE_FO|45451",
            Feed {
                feed_union: Some(FeedUnion::FirstLevelWithGreeks(FirstLevelWithGreeks {
                    ltpc: Some(ltpc(12.15, 25, 15.0)),
                    first_depth: Some(level(12.1, 400, 12.2, 325)),
                    option_greeks: Some(OptionGreeks {
                        delta: -0.21,
                        theta: -3.05,
                        gamma: 0.0009,
                        vega: 6.4,
                        rho: -0.2,
                    }),
                    vtt: 88_000,
                    oi: 120_000.0,
                    iv: 17.8,
                })),
                request_mode: RequestMode::OptionGreeks as i32,
            },
        )],
    );
    let frame = decode_frame(&bytes).expect("decodes").expect("has a quote");
    let quote = &frame.quotes[0];
    assert_eq!(quote.detail, Some(Detail::Greeks));
    assert_eq!(quote.last_price, Some(d("12.15")));
    assert_eq!(
        (quote.volume, quote.open_interest),
        (Some(88_000), Some(120_000))
    );
    assert_eq!(quote.greeks.map(|g| (g.iv, g.delta)), Some((17.8, -0.21)));
    assert_eq!(quote.depth.len(), 1);
    assert_eq!(quote.depth[0].bid_price, Some(d("12.10")));
    assert_eq!(quote.depth[0].ask_quantity, 325);
}

#[test]
fn reads_an_index_to_two_places() {
    let bytes = response(
        Type::LiveFeed,
        vec![(
            "NSE_INDEX|Nifty 50",
            Feed {
                feed_union: Some(FeedUnion::FullFeed(FullFeed {
                    full_feed_union: Some(FullFeedUnion::IndexFf(IndexFullFeed {
                        ltpc: Some(ltpc(24_123.47, 0, 24_010.2)),
                        market_ohlc: None,
                    })),
                })),
                request_mode: RequestMode::FullD5 as i32,
            },
        )],
    );
    let frame = decode_frame(&bytes).expect("decodes").expect("has a quote");
    let quote = &frame.quotes[0];
    assert_eq!(quote.exchange(), Exchange::NseIndex);
    assert_eq!(quote.instrument.token(), "Nifty 50");
    assert_eq!(quote.last_price, Some(d("24123.47")));
    assert_eq!(quote.previous_close, Some(d("24010.20")));
    assert_eq!(quote.last_quantity, None);
    assert_eq!((quote.volume, quote.open_interest), (None, None));
}

/// The last price, previous close and best bid and ask read for `key`, as text.
fn prices_read(key: &str, last: f64, close: f64, bid: f64, ask: f64) -> [String; 4] {
    let bytes = response(
        Type::LiveFeed,
        vec![(
            key,
            Feed {
                feed_union: Some(FeedUnion::FirstLevelWithGreeks(FirstLevelWithGreeks {
                    ltpc: Some(ltpc(last, 10, close)),
                    first_depth: Some(level(bid, 1, ask, 1)),
                    ..FirstLevelWithGreeks::default()
                })),
                request_mode: RequestMode::OptionGreeks as i32,
            },
        )],
    );
    let frame = decode_frame(&bytes).expect("decodes").expect("quote");
    let quote = &frame.quotes[0];
    [
        quote.last_price,
        quote.previous_close,
        quote.depth[0].bid_price,
        quote.depth[0].ask_price,
    ]
    .map(|price| price.expect("price").to_string())
}

#[test]
fn a_cheap_share_keeps_its_paise() {
    // Shares under ₹250 trade in steps of ₹0.01.
    assert_eq!(
        prices_read("NSE_EQ|INE669E01016", 7.43, 7.41, 7.42, 7.44),
        ["7.43", "7.41", "7.42", "7.44"]
    );
}

#[test]
fn a_currency_contract_keeps_its_quarter_paise() {
    assert_eq!(
        prices_read("NCD_FO|1234", 90.1225, 90.0975, 90.12, 90.1275),
        ["90.1225", "90.0975", "90.12", "90.1275"]
    );
}

#[test]
fn reads_market_status_per_segment() {
    let mut segment_status = HashMap::new();
    segment_status.insert("NSE_FO".to_owned(), MarketStatus::NormalOpen as i32);
    segment_status.insert("NSE_EQ".to_owned(), MarketStatus::ClosingStart as i32);
    segment_status.insert("NSE_COM".to_owned(), MarketStatus::NormalClose as i32);
    segment_status.insert("BSE_FO".to_owned(), 42);
    let bytes = FeedResponse {
        r#type: Type::MarketInfo as i32,
        feeds: HashMap::new(),
        current_ts: SENT_AT,
        market_info: Some(MarketInfo {
            segment_status,
            ..MarketInfo::default()
        }),
    }
    .encode_to_vec();
    let frame = decode_frame(&bytes).expect("decodes").expect("has status");
    assert_eq!(frame.kind, FrameKind::MarketInfo);
    assert!(frame.quotes.is_empty());
    let read: Vec<_> = frame
        .segments
        .iter()
        .map(|s| (s.segment.as_str(), s.exchange, s.phase))
        .collect();
    assert_eq!(
        read,
        [
            ("BSE_FO", Some(Exchange::Bfo), None),
            ("NSE_COM", None, Some(MarketPhase::Closed)),
            (
                "NSE_EQ",
                Some(Exchange::Nse),
                Some(MarketPhase::ClosingStart)
            ),
            ("NSE_FO", Some(Exchange::Nfo), Some(MarketPhase::Open)),
        ]
    );
}

#[test]
fn an_empty_or_unknown_frame_gives_nothing() {
    assert_eq!(decode_frame(&[]), Ok(None));
    assert_eq!(decode_frame(&response(Type::LiveFeed, vec![])), Ok(None));
    let unknown = FeedResponse {
        r#type: 9,
        feeds: HashMap::from([(
            "NSE_FO|1".to_owned(),
            Feed {
                feed_union: Some(FeedUnion::Ltpc(ltpc(1.0, 1, 1.0))),
                request_mode: 0,
            },
        )]),
        current_ts: SENT_AT,
        market_info: None,
    }
    .encode_to_vec();
    assert_eq!(decode_frame(&unknown), Ok(None));
    // A key with no update in it is not a quote.
    let blank = response(Type::LiveFeed, vec![("NSE_FO|1", Feed::default())]);
    assert_eq!(decode_frame(&blank), Ok(None));
}

#[test]
fn malformed_bytes_are_an_error() {
    // Field 2 (feeds), length-delimited, claiming 100 bytes with 1 present.
    let truncated = [0x12, 0x64, 0x0a];
    assert!(matches!(
        decode_frame(&truncated),
        Err(FeedError::Malformed(_))
    ));
    // Wire type 7 does not exist.
    assert!(matches!(
        decode_frame(&[0x0f]),
        Err(FeedError::Malformed(_))
    ));
    let mut cut = response(
        Type::LiveFeed,
        vec![(
            "NSE_FO|35000",
            Feed {
                feed_union: Some(FeedUnion::Ltpc(ltpc(101.05, 75, 99.5))),
                request_mode: 0,
            },
        )],
    );
    cut.truncate(cut.len() - 3);
    assert!(matches!(decode_frame(&cut), Err(FeedError::Malformed(_))));
}

#[test]
fn leaves_out_an_instrument_it_cannot_read_and_keeps_the_rest() {
    let good = Feed {
        feed_union: Some(FeedUnion::Ltpc(ltpc(101.05, 75, 99.5))),
        request_mode: 0,
    };
    let full = |oi: f64, vtt: i64, ltp: f64| Feed {
        feed_union: Some(FeedUnion::FullFeed(FullFeed {
            full_feed_union: Some(FullFeedUnion::MarketFf(MarketFullFeed {
                ltpc: Some(ltpc(ltp, 1, 1.0)),
                vtt,
                oi,
                ..MarketFullFeed::default()
            })),
        })),
        request_mode: 1,
    };
    let bytes = response(
        Type::LiveFeed,
        vec![
            ("NSE_FO|1", good.clone()),
            ("XX_FO|2", good.clone()),
            ("NSE_FO|3", full(1.5, 10, 1.0)),
            ("NSE_FO|4", full(10.0, -1, 1.0)),
            ("NSE_FO|5", full(10.0, 10, f64::NAN)),
            ("NSE_FO|6", full(-75.0, 10, 1.0)),
            ("NSE_FO|7", full(f64::INFINITY, 10, 1.0)),
        ],
    );
    let frame = decode_frame(&bytes).expect("decodes").expect("has a quote");
    assert_eq!(frame.quotes.len(), 1);
    assert_eq!(frame.quotes[0].instrument.to_string(), "NFO:1");
    let refused = |key: &str, field: &'static str| Refused {
        key: key.to_owned(),
        field,
    };
    assert_eq!(
        frame.refused,
        [
            refused("NSE_FO|3", "oi"),
            refused("NSE_FO|4", "vtt"),
            refused("NSE_FO|5", "ltp"),
            refused("NSE_FO|6", "oi"),
            refused("NSE_FO|7", "oi"),
            refused("XX_FO|2", "instrument_key"),
        ]
    );
}

#[test]
fn quotes_come_in_instrument_order() {
    let feed = |ltp| Feed {
        feed_union: Some(FeedUnion::Ltpc(ltpc(ltp, 1, 1.0))),
        request_mode: 0,
    };
    let bytes = response(
        Type::LiveFeed,
        vec![
            ("NSE_FO|9", feed(9.0)),
            ("BSE_FO|1", feed(1.0)),
            ("NSE_FO|10", feed(10.0)),
        ],
    );
    let frame = decode_frame(&bytes).expect("ok").expect("quotes");
    let ids: Vec<_> = frame
        .quotes
        .iter()
        .map(|q| q.instrument.to_string())
        .collect();
    // By exchange in FlintTrade's order (NFO before BFO), then token.
    assert_eq!(ids, ["NFO:10", "NFO:9", "BFO:1"]);
}

// ---- The wire format by hand, without prost ----

fn varint(mut value: u64, out: &mut Vec<u8>) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn key(field: u64, wire: u64, out: &mut Vec<u8>) {
    varint((field << 3) | wire, out);
}

fn double(field: u64, value: f64, out: &mut Vec<u8>) {
    key(field, 1, out);
    out.extend_from_slice(&value.to_le_bytes());
}

fn int(field: u64, value: u64, out: &mut Vec<u8>) {
    key(field, 0, out);
    varint(value, out);
}

fn bytes(field: u64, value: &[u8], out: &mut Vec<u8>) {
    key(field, 2, out);
    varint(value.len() as u64, out);
    out.extend_from_slice(value);
}

#[test]
fn reads_a_frame_written_from_the_proto_by_hand() {
    // LTPC { ltp = 1; ltt = 2; ltq = 3; cp = 4; }
    let mut ltpc = Vec::new();
    double(1, 101.05, &mut ltpc);
    int(2, 1_797_570_012_345, &mut ltpc);
    int(3, 75, &mut ltpc);
    double(4, 99.5, &mut ltpc);
    // Quote { bidQ = 1; bidP = 2; askQ = 3; askP = 4; }
    let mut quote = Vec::new();
    int(1, 400, &mut quote);
    double(2, 101.0, &mut quote);
    int(3, 325, &mut quote);
    double(4, 101.1, &mut quote);
    // OptionGreeks { delta = 1; theta = 2; gamma = 3; vega = 4; rho = 5; }
    let mut greeks = Vec::new();
    double(1, 0.5, &mut greeks);
    double(2, -4.0, &mut greeks);
    double(3, 0.001, &mut greeks);
    double(4, 9.0, &mut greeks);
    // FirstLevelWithGreeks { ltpc = 1; firstDepth = 2; optionGreeks = 3;
    // vtt = 4; oi = 5; iv = 6; }
    let mut first = Vec::new();
    bytes(1, &ltpc, &mut first);
    bytes(2, &quote, &mut first);
    bytes(3, &greeks, &mut first);
    int(4, 5_000, &mut first);
    double(5, 7_500.0, &mut first);
    double(6, 13.5, &mut first);
    // Feed { firstLevelWithGreeks = 3; requestMode = 4; }
    let mut feed = Vec::new();
    bytes(3, &first, &mut feed);
    int(4, 2, &mut feed);
    // map<string, Feed> entry { key = 1; value = 2; }
    let mut entry = Vec::new();
    bytes(1, b"NSE_FO|35000", &mut entry);
    bytes(2, &feed, &mut entry);
    // FeedResponse { type = 1; feeds = 2; currentTs = 3; }
    let mut frame = Vec::new();
    int(1, 1, &mut frame);
    bytes(2, &entry, &mut frame);
    int(3, 1_797_570_040_000, &mut frame);

    let read = decode_frame(&frame).expect("decodes").expect("has a quote");
    assert_eq!(read.kind, FrameKind::Live);
    let quote = &read.quotes[0];
    assert_eq!(quote.instrument.to_string(), "NFO:35000");
    assert_eq!(quote.detail, Some(Detail::Greeks));
    assert_eq!(quote.last_price, Some(d("101.05")));
    assert_eq!(quote.previous_close, Some(d("99.50")));
    assert_eq!(quote.last_quantity, Some(75));
    assert_eq!(
        quote.last_traded_at.map(IstDateTime::time),
        Some(time!(10:30:12.345))
    );
    assert_eq!(
        (quote.volume, quote.open_interest),
        (Some(5_000), Some(7_500))
    );
    let greeks = quote.greeks.expect("greeks");
    assert_eq!(
        (
            greeks.iv,
            greeks.delta,
            greeks.theta,
            greeks.gamma,
            greeks.vega
        ),
        (13.5, 0.5, -4.0, 0.001, 9.0)
    );
    assert_eq!(
        quote.depth,
        [DepthLevel {
            bid_price: Some(d("101.00")),
            bid_quantity: 400,
            ask_price: Some(d("101.10")),
            ask_quantity: 325,
        }]
    );

    // And prost writes the same message to the same bytes.
    let decoded = FeedResponse::decode(frame.as_slice()).expect("prost reads it");
    assert_eq!(decoded.encode_to_vec(), frame);
}
