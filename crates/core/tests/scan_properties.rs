//! Property tests for `flinttrade_core::scan`.

use flinttrade_core::scan::condition::{Condition, Indicator, Operator, Threshold};
use flinttrade_core::scan::evaluate::{Bars, Params, Row, evaluate};
use flinttrade_core::scan::figures;
use proptest::prelude::*;

/// The same value for every setting.
struct Drawn(Option<f64>);

impl Params for Drawn {
    fn given(&self, _: &str) -> Option<Option<f64>> {
        Some(self.0)
    }
}

fn price() -> impl Strategy<Value = f64> {
    prop_oneof![
        8 => 1.0..5000.0_f64,
        1 => Just(0.0),
        1 => Just(f64::NAN),
        1 => Just(f64::INFINITY),
        1 => -100.0..100.0_f64,
    ]
}

fn setting() -> impl Strategy<Value = Option<f64>> {
    prop_oneof![
        6 => (1_u8..60).prop_map(|bars| Some(f64::from(bars))),
        1 => Just(None),
        1 => Just(Some(1_000_000.0)),
        1 => price().prop_map(Some),
    ]
}

fn indicator() -> impl Strategy<Value = Indicator> {
    proptest::sample::select(Indicator::ALL.to_vec())
}

fn operator() -> impl Strategy<Value = Operator> {
    proptest::sample::select(Operator::ALL.to_vec())
}

fn threshold() -> impl Strategy<Value = Threshold> {
    prop_oneof![
        price().prop_map(Threshold::One),
        (price(), price()).prop_map(|(a, b)| Threshold::Pair(a, b)),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// Any condition on any bars with any settings answers without a panic.
    #[test]
    fn evaluation_is_total(
        indicator in indicator(),
        operator in operator(),
        threshold in threshold(),
        rows in prop::collection::vec((price(), price(), price(), price(), price()), 0..90),
        setting in setting(),
    ) {
        let col = |k: usize| -> Vec<f64> {
            rows.iter().map(|r| [r.0, r.1, r.2, r.3, r.4][k]).collect()
        };
        let (open, high, low, close, volume) = (col(0), col(1), col(2), col(3), col(4));
        let bars = Bars { open: &open, high: &high, low: &low, close: &close, volume: &volume };
        let cond = Condition { indicator, operator, threshold };
        let _ = evaluate(&cond, &bars, &Drawn(setting));
    }

    /// The RSI is 50 for a short series and within 0 to 100 otherwise, for
    /// finite closes.
    #[test]
    fn rsi_is_bounded(closes in prop::collection::vec(1.0..1000.0_f64, 0..60), period in 1_usize..30) {
        let r = figures::rsi(&closes, period);
        if closes.len() < period + 1 {
            prop_assert_eq!(r, 50.0);
        } else {
            prop_assert!((0.0..=100.0).contains(&r), "{}", r);
        }
    }

    /// The EMA is NaN before its seed, the seed is the mean of the first
    /// `period` values, and a flat series stays flat.
    #[test]
    fn ema_seeds_with_the_mean(level in 1.0..1000.0_f64, len in 1_usize..80, period in 1_usize..40) {
        let values = vec![level; len];
        let line = figures::ema(&values, period);
        prop_assert_eq!(line.len(), len);
        for (i, v) in line.iter().enumerate() {
            if len < period || i + 1 < period {
                prop_assert!(v.is_nan());
            } else {
                prop_assert!((v - level).abs() <= level * 1e-12, "{} {}", v, level);
            }
        }
    }

    /// The Bollinger width of positive prices is never negative.
    #[test]
    fn bollinger_width_is_not_negative(closes in prop::collection::vec(1.0..1000.0_f64, 0..60), period in 2_usize..30) {
        let w = figures::bollinger_width(&closes, period);
        prop_assert!(w >= 0.0, "{}", w);
    }

    /// A row's figures are rounded to two places.
    #[test]
    fn rows_are_rounded(last in 1.0..10_000.0_f64, before in 1.0..10_000.0_f64) {
        let row = Row::of(&[before, last]).expect("closes");
        prop_assert!(((row.ltp * 100.0).round() - row.ltp * 100.0).abs() < 1e-6);
        prop_assert!((row.ltp - last).abs() <= 0.005 + 1e-9);
    }
}
