//! Property tests for `flinttrade_core::scan`.

use flinttrade_core::scan::condition::{Condition, Indicator, Operator, Threshold};
use flinttrade_core::scan::evaluate::{self, Bars, Params};
use flinttrade_core::scan::{figures, rank};
use proptest::prelude::*;

/// Parameters drawn up front, read in whatever order the evaluation asks.
struct Drawn {
    ints: Vec<i64>,
    float: f64,
    next: usize,
}

impl Params for Drawn {
    type Error = ();

    fn int(&mut self, _: &'static str, _: i64) -> Result<i64, ()> {
        let v = self.ints[self.next % self.ints.len()];
        self.next += 1;
        Ok(v)
    }

    fn float(&mut self, _: &'static str, _: f64) -> Result<f64, ()> {
        Ok(self.float)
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

fn period() -> impl Strategy<Value = i64> {
    prop_oneof![
        6 => -5_i64..60,
        1 => Just(i64::MIN),
        1 => Just(i64::MAX),
        1 => Just(-1_000_000_000_000_i64),
        1 => Just(1_000_000_000_000_i64),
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

    /// Any condition on any bars with any parameters answers, quickly,
    /// without a panic: periods far outside the series never loop over them.
    #[test]
    fn evaluation_is_total(
        indicator in indicator(),
        operator in operator(),
        threshold in threshold(),
        rows in prop::collection::vec((price(), price(), price(), price(), price()), 0..90),
        ints in prop::collection::vec(period(), 1..4),
        float in price(),
    ) {
        let col = |k: usize| -> Vec<f64> {
            rows.iter().map(|r| [r.0, r.1, r.2, r.3, r.4][k]).collect()
        };
        let (open, high, low, close, volume) = (col(0), col(1), col(2), col(3), col(4));
        let bars = Bars { open: &open, high: &high, low: &low, close: &close, volume: &volume };
        let cond = Condition { indicator, operator, threshold };
        let _ = evaluate::evaluate(&cond, &bars, &mut Drawn { ints, float, next: 0 });
    }

    /// The RSI is 50 for a short series and within 0 to 100 otherwise, for
    /// finite closes.
    #[test]
    fn rsi_is_bounded(closes in prop::collection::vec(1.0..1000.0_f64, 0..60), period in 1_i64..30) {
        let r = figures::rsi(&closes, period).expect("rsi");
        if (closes.len() as i64) < period + 1 {
            prop_assert_eq!(r, 50.0);
        } else {
            prop_assert!((0.0..=100.0).contains(&r), "{}", r);
        }
    }

    /// The EMA is NaN before its seed, the seed is the mean of the first
    /// `period` values, and a flat series stays flat.
    #[test]
    fn ema_seeds_with_the_mean(level in 1.0..1000.0_f64, len in 1_usize..80, period in 1_i64..40) {
        let values = vec![level; len];
        let line = figures::ema(&values, period).expect("ema");
        prop_assert_eq!(line.len(), len);
        let p = usize::try_from(period).expect("period");
        for (i, v) in line.iter().enumerate() {
            if len < p || i + 1 < p {
                prop_assert!(v.is_nan());
            } else {
                prop_assert!((v - level).abs() <= level * 1e-12, "{} {}", v, level);
            }
        }
    }

    /// The Bollinger width of positive prices is never negative.
    #[test]
    fn bollinger_width_is_not_negative(closes in prop::collection::vec(1.0..1000.0_f64, 0..60), period in 2_i64..30) {
        let w = figures::bollinger_width(&closes, period, 2.0);
        prop_assert!(w >= 0.0, "{}", w);
    }

    /// The combined score is the share held, and a match means every
    /// condition held.
    #[test]
    fn combine_is_a_share(held in prop::collection::vec(any::<bool>(), 0..12)) {
        let c = evaluate::combine(&held);
        prop_assert!((0.0..=1.0).contains(&c.score));
        prop_assert_eq!(c.held.len(), held.iter().filter(|h| **h).count());
        prop_assert_eq!(c.matched, !held.is_empty() && held.iter().all(|h| *h));
    }

    /// The order is a permutation sorted by score, high first, then symbol,
    /// with ties kept in the order given.
    #[test]
    fn order_sorts_and_keeps_ties(
        keys in prop::collection::vec((0_u8..5, prop::collection::vec(65_u32..70, 0..3)), 0..20),
    ) {
        let keys: Vec<(f64, Vec<u32>)> = keys.into_iter().map(|(s, y)| (f64::from(s) / 4.0, y)).collect();
        let order = rank::order(&keys);
        let mut sorted = order.clone();
        sorted.sort_unstable();
        prop_assert_eq!(sorted, (0..keys.len()).collect::<Vec<_>>());
        for pair in order.windows(2) {
            let (a, b) = (&keys[pair[0]], &keys[pair[1]]);
            prop_assert!(a.0 > b.0 || (a.0 == b.0 && (a.1 < b.1 || (a.1 == b.1 && pair[0] < pair[1]))));
        }
    }

    /// A row's figures are rounded to two and four places.
    #[test]
    fn rows_are_rounded(last in 1.0..10_000.0_f64, before in 1.0..10_000.0_f64, held in 1_u8..8, of in 8_u8..9) {
        let r = rank::row(rank::Hit { last_close: last, close_before: Some(before), score: f64::from(held) / f64::from(of) });
        prop_assert!(((r.ltp * 100.0).round() - r.ltp * 100.0).abs() < 1e-6);
        prop_assert!((r.ltp - last).abs() <= 0.005 + 1e-9);
        prop_assert!((r.score * 10_000.0 - (r.score * 10_000.0).round()).abs() < 1e-6);
    }
}
