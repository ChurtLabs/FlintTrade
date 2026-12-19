//! Property tests: the decoder never panics, and every price it gives is
//! an exact decimal on the tick grid.

use std::collections::HashMap;

use flinttrade_core::Decimal;
use flinttrade_core::orders::tick::is_on_tick;
use flinttrade_feed::decode::decode_frame;
use flinttrade_feed::price::{NSE_FNO_TICK, Ticks, on_tick};
use proptest::prelude::*;
use prost::Message;
use upstox_client::feeder::proto::{
    Feed, FeedResponse, FirstLevelWithGreeks, FullFeed, Ltpc, MarketFullFeed, MarketLevel,
    OptionGreeks, Quote, feed::FeedUnion, full_feed::FullFeedUnion,
};

fn tick() -> impl Strategy<Value = Decimal> {
    prop_oneof![
        Just(Decimal::new(5, 2)),
        Just(Decimal::new(1, 2)),
        Just(Decimal::new(10, 2)),
        Just(Decimal::new(25, 2)),
        Just(Decimal::new(1, 0)),
        (1_i64..=1000).prop_map(|cents| Decimal::new(cents, 2)),
    ]
}

/// A price in rupees as Upstox might send it: paise with float noise.
fn price() -> BoxedStrategy<f64> {
    prop_oneof![
        (0_i64..=1_000_000_000).prop_map(|paise| paise as f64 / 100.0),
        0.0_f64..1.0e7,
        Just(0.1 + 0.2),
    ]
    .boxed()
}

fn any_float() -> BoxedStrategy<f64> {
    prop_oneof![
        price(),
        any::<f64>(),
        Just(f64::NAN),
        Just(f64::INFINITY),
        Just(f64::NEG_INFINITY),
        Just(-0.0),
    ]
    .boxed()
}

fn ltpc() -> BoxedStrategy<Ltpc> {
    (any_float(), any::<i64>(), any::<i64>(), any_float())
        .prop_map(|(ltp, ltt, ltq, cp)| Ltpc {
            ltp,
            ltt,
            ltq,
            cp,
            iep: None,
            cts_vwap: None,
        })
        .boxed()
}

fn level() -> BoxedStrategy<Quote> {
    (any::<i64>(), any_float(), any::<i64>(), any_float())
        .prop_map(|(bid_q, bid_p, ask_q, ask_p)| Quote {
            bid_q,
            bid_p,
            ask_q,
            ask_p,
        })
        .boxed()
}

fn greeks() -> BoxedStrategy<OptionGreeks> {
    (any_float(), any_float(), any_float(), any_float())
        .prop_map(|(delta, theta, gamma, vega)| OptionGreeks {
            delta,
            theta,
            gamma,
            vega,
            rho: 0.0,
        })
        .boxed()
}

fn feed() -> BoxedStrategy<Feed> {
    let union = prop_oneof![
        ltpc().prop_map(FeedUnion::Ltpc),
        (
            ltpc(),
            prop::collection::vec(level(), 0..6),
            proptest::option::of(greeks()),
            any::<i64>(),
            any_float(),
            any_float()
        )
            .prop_map(|(ltpc, levels, greeks, vtt, oi, iv)| {
                FeedUnion::FullFeed(FullFeed {
                    full_feed_union: Some(FullFeedUnion::MarketFf(MarketFullFeed {
                        ltpc: Some(ltpc),
                        market_level: Some(MarketLevel {
                            bid_ask_quote: levels,
                        }),
                        option_greeks: greeks,
                        vtt,
                        oi,
                        iv,
                        ..MarketFullFeed::default()
                    })),
                })
            }),
        (
            ltpc(),
            level(),
            greeks(),
            any::<i64>(),
            any_float(),
            any_float()
        )
            .prop_map(|(ltpc, depth, greeks, vtt, oi, iv)| {
                FeedUnion::FirstLevelWithGreeks(FirstLevelWithGreeks {
                    ltpc: Some(ltpc),
                    first_depth: Some(depth),
                    option_greeks: Some(greeks),
                    vtt,
                    oi,
                    iv,
                })
            }),
    ];
    (proptest::option::of(union), any::<i32>())
        .prop_map(|(feed_union, request_mode)| Feed {
            feed_union,
            request_mode,
        })
        .boxed()
}

fn instrument_key() -> BoxedStrategy<String> {
    prop_oneof![
        (1_u32..100_000).prop_map(|token| format!("NSE_FO|{token}")),
        (1_u32..100_000).prop_map(|token| format!("BSE_FO|{token}")),
        Just("NSE_INDEX|Nifty Bank".to_owned()),
        ".{0,20}",
    ]
    .boxed()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn decoding_random_bytes_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
        let _ = decode_frame(&bytes, &Ticks::nse_fno());
    }

    #[test]
    fn decoding_a_mangled_frame_never_panics(
        feeds in prop::collection::vec((instrument_key(), feed()), 0..6),
        kind in any::<i32>(),
        current_ts in any::<i64>(),
        cut in any::<prop::sample::Index>(),
        flip in any::<prop::sample::Index>(),
    ) {
        let message = FeedResponse {
            r#type: kind,
            feeds: feeds.into_iter().collect::<HashMap<_, _>>(),
            current_ts,
            market_info: None,
        };
        let bytes = message.encode_to_vec();
        let _ = decode_frame(&bytes, &Ticks::nse_fno());
        if !bytes.is_empty() {
            let _ = decode_frame(&bytes[..cut.index(bytes.len())], &Ticks::nse_fno());
            let mut flipped = bytes.clone();
            let at = flip.index(flipped.len());
            flipped[at] ^= 0x5a;
            let _ = decode_frame(&flipped, &Ticks::nse_fno());
        }
    }

    #[test]
    fn every_decoded_price_is_on_its_tick(
        feeds in prop::collection::vec(("NSE_FO\\|[1-9][0-9]{0,5}", feed()), 1..6),
        tick in tick(),
    ) {
        let message = FeedResponse {
            r#type: 1,
            feeds: feeds.into_iter().collect::<HashMap<_, _>>(),
            current_ts: 0,
            market_info: None,
        };
        let ticks = Ticks::with_default(tick).expect("tick");
        if let Ok(Some(frame)) = decode_frame(&message.encode_to_vec(), &ticks) {
            for quote in &frame.quotes {
                let prices = [quote.last_price, quote.previous_close]
                    .into_iter()
                    .chain(quote.depth.iter().flat_map(|l| [l.bid_price, l.ask_price]))
                    .flatten();
                for price in prices {
                    prop_assert_eq!(is_on_tick(price, tick), Ok(true), "{} on {}", price, tick);
                    prop_assert!(price.scale() >= tick.scale());
                }
            }
        }
    }

    #[test]
    fn rounding_lands_on_the_nearest_tick(value in price(), tick in tick()) {
        let rounded = on_tick(value, tick).expect("a finite price rounds");
        prop_assert_eq!(is_on_tick(rounded, tick), Ok(true));
        // Within half a tick of the price's exact shortest text.
        let exact: Decimal = format!("{value}").parse().expect("decimal");
        let half = tick / Decimal::TWO;
        prop_assert!((rounded - exact).abs() <= half, "{} -> {} on {}", exact, rounded, tick);
        // Rounding again changes nothing.
        prop_assert_eq!(on_tick(rounded.to_string().parse::<f64>().expect("float"), tick), Some(rounded));
    }

    #[test]
    fn whole_paise_on_the_grid_read_back_exactly(ticks_count in 0_i64..=200_000_000) {
        let exact = Decimal::new(ticks_count * 5, 2);
        let float: f64 = exact.to_string().parse().expect("float");
        prop_assert_eq!(on_tick(float, NSE_FNO_TICK), Some(exact));
    }
}
