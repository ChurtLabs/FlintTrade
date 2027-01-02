//! Property tests for the option-chain analytics.

use flinttrade_core::options::chain::ChainRow;
use flinttrade_core::options::chain::analytics::{self, Direction};
use flinttrade_core::options::chain::positioning::{self, PcrSentiment};
use proptest::prelude::*;

fn row() -> impl Strategy<Value = ChainRow> {
    (
        (100..400_i32).prop_map(|k| f64::from(k) * 50.0),
        0..2_000_000_i64,
        0..2_000_000_i64,
        0..500_000_i64,
        0..500_000_i64,
    )
        .prop_map(|(strike, ce_oi, pe_oi, ce_volume, pe_volume)| ChainRow {
            strike,
            ce_oi,
            pe_oi,
            ce_volume,
            pe_volume,
            ..ChainRow::default()
        })
}

fn swap(rows: &[ChainRow]) -> Vec<ChainRow> {
    rows.iter()
        .map(|r| ChainRow {
            ce_oi: r.pe_oi,
            pe_oi: r.ce_oi,
            ce_volume: r.pe_volume,
            pe_volume: r.ce_volume,
            ..*r
        })
        .collect()
}

proptest! {
    #[test]
    fn pcr_is_put_over_call_and_inverts_when_sides_swap(rows in prop::collection::vec(row(), 0..40)) {
        let pcr = positioning::pcr(&rows).unwrap();
        let swapped = positioning::pcr(&swap(&rows)).unwrap();
        prop_assert_eq!(pcr.total_ce_oi, swapped.total_pe_oi);
        prop_assert_eq!(pcr.total_ce_oi, rows.iter().map(|r| r.ce_oi).sum::<i64>());
        match (pcr.pcr_oi, swapped.pcr_oi) {
            (Some(a), Some(b)) => {
                prop_assert!(a > 0.0 && b > 0.0);
                prop_assert!((a * b - 1.0).abs() < 1e-12);
            }
            (None, _) => prop_assert_eq!(pcr.sentiment, PcrSentiment::Unavailable),
            (Some(a), None) => prop_assert_eq!(a, 0.0),
        }
        if let Some(p) = pcr.pcr_oi {
            let want = if p > 1.0 { PcrSentiment::Bullish } else if p < 0.7 { PcrSentiment::Bearish } else { PcrSentiment::Neutral };
            prop_assert_eq!(pcr.sentiment, want);
        }
    }

    #[test]
    fn oi_profile_is_by_strike_and_change_is_current_less_previous(
        rows in prop::collection::vec(row(), 0..30),
        later in prop::collection::vec(row(), 0..30),
    ) {
        let profile = positioning::oi_profile(&later, Some(&rows)).unwrap();
        prop_assert!(profile.rows.windows(2).all(|w| w[0].strike <= w[1].strike));
        for p in &profile.rows {
            prop_assert_eq!(p.oi_butterfly, p.ce_oi - p.pe_oi);
            if let (Some(c), Some(q), Some(net)) = (p.ce_oi_change, p.pe_oi_change, p.oi_change) {
                prop_assert_eq!(net, c + q);
            }
        }
    }

    #[test]
    fn a_trend_has_its_steps_sign(level in -1e9..1e9_f64, step in prop_oneof![Just(0.0), 1e-3..1e3_f64, -1e3..-1e-3_f64], len in 2..12_usize) {
        let flat: Vec<(usize, f64)> = (0..len).map(|i| (i, level)).collect();
        prop_assert_eq!(analytics::slope_sign(&flat), Direction::Flat);
        let line: Vec<(usize, f64)> = (0..len).map(|i| (i, level + step * i as f64)).collect();
        let want = if step > 0.0 { Direction::Up } else if step < 0.0 { Direction::Down } else { Direction::Flat };
        prop_assert_eq!(analytics::slope_sign(&line), want);
    }
}
