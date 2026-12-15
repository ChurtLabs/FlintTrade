//! Property tests for the option-chain analytics.

use flinttrade_core::options::chain::ChainRow;
use flinttrade_core::options::chain::analytics::{self, Direction};
use flinttrade_core::options::chain::basis::{self, BasisSignal};
use flinttrade_core::options::chain::num::{fsum, py_round, sorted_by_key_desc};
use flinttrade_core::options::chain::positioning::{self, PcrSentiment};
use flinttrade_core::options::chain::straddle::{self, CurveLeg};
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
    fn levels_sit_at_the_most_oi(rows in prop::collection::vec(row(), 1..40)) {
        let levels = positioning::support_resistance(&rows);
        if let Some(oi) = levels.resistance_oi {
            prop_assert!(rows.iter().all(|r| r.ce_oi <= oi));
        }
        let top = positioning::top_oi_strikes(&rows, 5);
        prop_assert!(top.top_ce.windows(2).all(|w| rows[w[0]].ce_oi >= rows[w[1]].ce_oi));
        prop_assert!(top.top_ce.len() == rows.len().min(5));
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
    fn basis_sign_follows_the_future(spot in 50.0..60_000.0_f64, gap in -0.05..0.05_f64, days in 0..120_i64, rate in 0.0..0.12_f64) {
        let future = spot * (1.0 + gap);
        let cf = basis::cash_future(spot, future, days, rate, 1.0).unwrap();
        prop_assert_eq!(cf.basis, py_round(future - spot, 2));
        if future > spot + 0.01 { prop_assert!(cf.basis >= 0.0 && cf.annualised_return_pct >= 0.0); }
        if future < spot - 0.01 { prop_assert!(cf.basis <= 0.0); }
        if future <= spot { prop_assert!(cf.signal != BasisSignal::CashAndCarry); }
        prop_assert!(cf.fair_basis >= 0.0);
    }

    #[test]
    fn synthetic_future_grows_with_the_call(call in 0.0..500.0_f64, put in 0.0..500.0_f64, strike in 100.0..60_000.0_f64, days in 0.0..90.0_f64, rate in 0.0..0.12_f64) {
        let low = basis::synthetic_future_price(call, put, strike, days, rate).unwrap();
        let high = basis::synthetic_future_price(call + 10.0, put, strike, days, rate).unwrap();
        prop_assert!(high > low);
        // With no time left the synthetic future is C - P + K.
        let now = basis::synthetic_future_price(call, put, strike, 0.0, rate).unwrap();
        prop_assert_eq!(now, py_round(call - put + strike, 2));
    }

    #[test]
    fn short_straddle_is_symmetric(strike in 1_000.0..60_000.0_f64, ce in 1.0..500.0_f64, pe in 1.0..500.0_f64, lot in 1..200_i64, n in 0.0..2_000.0_f64) {
        let s = straddle::short_straddle(strike, strike, ce, pe, lot, n);
        prop_assert_eq!(s.loss_at_plus_n, s.loss_at_minus_n);
        prop_assert!(s.is_atm);
        let legs = [
            CurveLeg { is_call: true, is_sell: true, strike, premium: ce, quantity: 1.0 },
            CurveLeg { is_call: false, is_sell: true, strike, premium: pe, quantity: 1.0 },
        ];
        let curve = straddle::pnl_curve(&[strike - n, strike, strike + n], &legs);
        prop_assert!((curve[0] - curve[2]).abs() <= 0.01 + 1e-9);
        prop_assert!(curve[1] >= curve[0] && curve[1] >= curve[2]);
    }

    #[test]
    fn a_flat_straddle_series_holds_its_premium(strike in 1_000.0..60_000.0_f64, ce in 1.0..500.0_f64, pe in 1.0..500.0_f64, len in 1..30_usize) {
        let candles: Vec<_> = (0..len)
            .map(|i| straddle::StraddleCandle { time: i as i64, close: Some(strike), high: Some(strike), low: Some(strike) })
            .collect();
        let out = straddle::straddle_pnl(&candles, Some(strike), strike, ce, pe, 50.0).unwrap();
        // At the strike the estimate is half the premium, so P&L holds there.
        let edge = (ce + pe) - (ce + pe) / 2.0;
        prop_assert!(out.pnl_series.iter().all(|p| *p == py_round(edge, 2)));
        prop_assert!(out.adjustments.is_empty());
    }

    #[test]
    fn trend_sign_is_exact(level in -1e9..1e9_f64, step in -1e3..1e3_f64, len in 2..12_usize) {
        let flat: Vec<(usize, f64)> = (0..len).map(|i| (i, level)).collect();
        prop_assert_eq!(analytics::slope_sign(&flat), Direction::Flat);
        let line: Vec<(usize, f64)> = (0..len).map(|i| (i, level + step * i as f64)).collect();
        let want = if step > 0.0 { Direction::Up } else if step < 0.0 { Direction::Down } else { Direction::Flat };
        prop_assert_eq!(analytics::slope_sign(&line), want);
    }

    #[test]
    fn fsum_is_exact_on_cancelling_terms(values in prop::collection::vec(-1e12..1e12_f64, 0..30)) {
        let mut both = values.clone();
        both.extend(values.iter().map(|v| -v));
        prop_assert_eq!(fsum(both).unwrap(), 0.0);
    }

    #[test]
    fn descending_sort_is_stable(keys in prop::collection::vec(0..5_i32, 0..40)) {
        let order = sorted_by_key_desc(&keys);
        prop_assert!(order.windows(2).all(|w| keys[w[0]] > keys[w[1]] || (keys[w[0]] == keys[w[1]] && w[0] < w[1])));
    }
}
