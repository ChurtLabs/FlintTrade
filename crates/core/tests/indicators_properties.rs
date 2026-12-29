//! Property tests for the indicators: the one-bar-at-a-time state types give
//! exactly the batch results, and a few facts that hold for any input.

use flinttrade_core::indicators::catalogue::{self, Bars, Params, STREAM_CODES, Series};
use flinttrade_core::indicators::trend::{Supertrend, SupertrendStart};
use flinttrade_core::indicators::{average, momentum, volatility};
use proptest::prelude::*;

/// Bars with positive prices, high >= open, close >= low, some flat bars,
/// some equal closes and some zero volume.
type Generated = (Vec<f64>, Vec<f64>, Vec<f64>, Vec<f64>, Vec<bool>);

fn bars() -> impl Strategy<Value = Generated> {
    prop::collection::vec(
        (
            -300i32..300,
            0u32..200,
            0u32..200,
            prop_oneof![Just(0u32), 1u32..10_000],
            prop::bool::weighted(0.05),
            prop::bool::weighted(0.1),
        ),
        1..160,
    )
    .prop_map(|steps| {
        let (mut h, mut l, mut c, mut v, mut a) = (vec![], vec![], vec![], vec![], vec![]);
        let mut price = 1000.0_f64;
        for (step, up, down, vol, anchor, flat) in steps {
            if !flat {
                price = (price + f64::from(step) * 0.05).max(1.0);
            }
            let (up, down) = if flat {
                (0.0, 0.0)
            } else {
                (f64::from(up) * 0.05, f64::from(down) * 0.05)
            };
            c.push(price);
            h.push(price + up);
            l.push((price - down).max(0.5));
            v.push(f64::from(vol));
            a.push(anchor);
        }
        (h, l, c, v, a)
    })
}

fn same(a: &catalogue::Outputs, b: &catalogue::Outputs) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|((na, sa), (nb, sb))| {
            na == nb
                && match (sa, sb) {
                    (Series::Values(x), Series::Values(y)) => {
                        x.len() == y.len()
                            && x.iter().zip(y).all(|(p, q)| {
                                p.to_bits() == q.to_bits() || (p.is_nan() && q.is_nan())
                            })
                    }
                    (Series::Flags(x), Series::Flags(y)) => x == y,
                    _ => false,
                }
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn incremental_equals_batch((h, l, c, v, a) in bars(), period in 1usize..30) {
        let bars = Bars { open: &c, high: &h, low: &l, close: &c, volume: &v, anchors: Some(&a) };
        let p = period as f64;
        for code in STREAM_CODES {
            // The strategy helper answers 0.5 for a single close without
            // filtering it; a state cannot know no second close is coming.
            if *code == "laguerre_rsi" && c.len() < 2 {
                continue;
            }
            let params: Vec<(&str, f64)> = match *code {
                "macd" => vec![("fast", p), ("slow", p + 3.0), ("signal", 1.0 + p / 3.0)],
                "stochastic" => vec![("k_period", p), ("d_period", 3.0)],
                "laguerre_rsi" => vec![("gamma", 0.1 + p / 40.0)],
                "parabolic_sar" | "obv" | "vwap" | "vwap_bands" => vec![],
                "supertrend" => vec![("period", p), ("multiplier", 2.5)],
                "bollinger_bands" => vec![("period", p), ("std_dev", 2.0)],
                _ => vec![("period", p)],
            };
            let batch = catalogue::compute(code, &bars, Params(&params));
            let stream = catalogue::stream(code, &bars, Params(&params));
            match (batch, stream) {
                (Ok(b), Ok(s)) => prop_assert!(same(&b, &s), "{} with {:?}", code, params),
                (Err(_), _) => {}
                (Ok(_), Err(e)) => prop_assert!(false, "{} stream refused: {}", code, e.code()),
            }
        }
    }

    #[test]
    fn sma_of_a_constant_is_the_constant(value in -1e6f64..1e6, n in 1usize..200, period in 1usize..50) {
        let out = average::sma(&vec![value; n], period).expect("sma");
        for (i, x) in out.iter().enumerate() {
            if i + 1 < period {
                prop_assert!(x.is_nan());
            } else {
                prop_assert!((x - value).abs() <= 1e-9 * value.abs().max(1.0), "{} vs {}", x, value);
            }
        }
    }

    #[test]
    fn rsi_stays_between_0_and_100((_, _, c, _, _) in bars(), period in 1usize..30) {
        if let Ok(out) = momentum::rsi(&c, period) {
            for x in out.iter().filter(|x| !x.is_nan()) {
                prop_assert!((0.0..=100.0).contains(x), "{}", x);
            }
        }
    }

    #[test]
    fn bollinger_middle_is_the_sma((_, _, c, _, _) in bars(), period in 1usize..30, width in 0.5f64..3.0) {
        if let Ok((upper, middle, lower)) = volatility::bollinger_bands(&c, period, width) {
            let sma = average::sma(&c, period).expect("sma");
            for i in 0..c.len() {
                prop_assert!(middle[i].to_bits() == sma[i].to_bits() || (middle[i].is_nan() && sma[i].is_nan()));
                if !middle[i].is_nan() {
                    prop_assert!(lower[i] <= middle[i] && middle[i] <= upper[i]);
                }
            }
        }
    }

    #[test]
    fn standard_deviation_is_the_bollinger_half_width((_, _, c, _, _) in bars(), period in 1usize..30) {
        prop_assume!(c.len() >= period);
        let deviations = volatility::std_dev(&c, period).unwrap();
        let mut state = volatility::StdDev::new(period).unwrap();
        let (upper, middle, _) = volatility::bollinger_bands(&c, period, 1.0).unwrap();
        for i in 0..c.len() {
            let streamed = state.update(c[i]);
            prop_assert_eq!(streamed.is_none(), i + 1 < period);
            if let Some(value) = streamed {
                prop_assert_eq!(value.to_bits(), deviations[i].to_bits());
                prop_assert!((upper[i] - middle[i] - value).abs() < 1e-9);
            } else {
                prop_assert!(deviations[i].is_nan());
            }
        }
    }

    /// Two Supertrends that start in opposite directions run on the same
    /// bands, so once both point the same way they are the same for good.
    #[test]
    fn supertrend_starts_agree_for_good_once_they_meet((h, l, c, _, _) in bars(), period in 1usize..15) {
        let mut by_close = Supertrend::new(period, 2.0).unwrap();
        let mut down = Supertrend::with_start(period, 2.0, SupertrendStart::Down).unwrap();
        let (mut met, mut first) = (false, true);
        for i in 0..c.len() {
            let (a, b) = (by_close.update(h[i], l[i], c[i]), down.update(h[i], l[i], c[i]));
            prop_assert_eq!(a.is_some(), b.is_some());
            let (Some(a), Some(b)) = (a, b) else { continue };
            if first {
                prop_assert!(!b.uptrend);
                first = false;
            }
            if met {
                prop_assert_eq!(a, b);
            }
            met |= a == b;
        }
    }
}

/// The indicators an imported strategy asks for one candle at a time.
#[test]
fn imported_strategies_can_stream_what_they_use() {
    for code in ["hull", "vwma", "cci", "roc", "linreg", "mfi"] {
        assert!(STREAM_CODES.contains(&code), "{code}");
    }
}
