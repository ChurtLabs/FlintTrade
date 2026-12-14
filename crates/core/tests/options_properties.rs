//! Property tests for the option maths.

use flinttrade_core::codes::{OptionKind, Side};
use flinttrade_core::options::black76::Black76;
use flinttrade_core::options::implied::NoIv;
use flinttrade_core::options::payoff::{self, Extreme, Leg, LegKind};
use flinttrade_core::options::{RiskFreeRate, Valuation};
use proptest::prelude::*;

/// A dated rate for the vectors; the date plays no part in the maths.
fn rf(rate: f64) -> RiskFreeRate {
    RiskFreeRate::new(rate, time::macros::date!(2026 - 01 - 01)).expect("finite rate")
}

fn kind() -> impl Strategy<Value = OptionKind> {
    prop_oneof![Just(OptionKind::Call), Just(OptionKind::Put)]
}

/// Forward, strike as a fraction of it, years, rate.
fn terms() -> impl Strategy<Value = (f64, f64, f64, f64)> {
    (
        50.0..60_000.0_f64,
        0.7..1.3_f64,
        (0.5 / 365.0)..2.0_f64,
        -0.01..0.12_f64,
    )
        .prop_map(|(forward, moneyness, years, rate)| (forward, forward * moneyness, years, rate))
}

proptest! {
    #[test]
    fn put_call_parity_holds((forward, strike, years, rate) in terms(), vol in 0.01..2.0_f64) {
        let call = Black76::new(OptionKind::Call, forward, strike, years, rf(rate)).unwrap();
        let put = Black76::new(OptionKind::Put, forward, strike, years, rf(rate)).unwrap();
        let gap = call.price(vol).unwrap() - put.price(vol).unwrap();
        let expected = call.discount() * (forward - strike);
        prop_assert!((gap - expected).abs() <= 1e-10 * forward.max(strike));
    }

    #[test]
    fn price_rises_with_volatility(
        kind in kind(),
        (forward, strike, years, rate) in terms(),
        vol in 0.01..1.5_f64,
        bump in 0.001..0.5_f64,
    ) {
        let option = Black76::new(kind, forward, strike, years, rf(rate)).unwrap();
        let low = option.price(vol).unwrap();
        let high = option.price(vol + bump).unwrap();
        prop_assert!(high >= low - 1e-12 * forward, "{low} then {high}");
    }

    #[test]
    fn call_price_rises_with_the_forward(
        (forward, strike, years, rate) in terms(),
        vol in 0.01..1.5_f64,
        bump in 0.0001..0.2_f64,
    ) {
        let price = |f: f64| {
            Black76::new(OptionKind::Call, f, strike, years, rf(rate)).unwrap().price(vol).unwrap()
        };
        let (low, high) = (price(forward), price(forward * (1.0 + bump)));
        prop_assert!(high >= low - 1e-12 * forward, "{low} then {high}");
    }

    #[test]
    fn implied_volatility_inverts_the_price(
        kind in kind(),
        (forward, strike, years, rate) in terms(),
        vol in 0.02..2.0_f64,
    ) {
        let option = Black76::new(kind, forward, strike, years, rf(rate)).unwrap();
        let price = option.price(vol).unwrap();
        // Only where the price says something about volatility.
        let vega = option.greeks(vol).unwrap().vega * 100.0;
        if vega <= 1e-4 * forward * years.sqrt() {
            return Ok(());
        }
        let solved = option.implied_volatility(price);
        prop_assert!(solved.is_ok(), "{solved:?}");
        let solved = solved.unwrap();
        prop_assert!((solved - vol).abs() <= 1e-8 * vol.max(1.0), "{vol} came back {solved}");
    }

    #[test]
    fn impossible_prices_have_no_iv(
        kind in kind(),
        (forward, strike, years, rate) in terms(),
        over in 1.0001..3.0_f64,
    ) {
        let option = Black76::new(kind, forward, strike, years, rf(rate)).unwrap();
        let bound = option.discount() * match kind {
            OptionKind::Call => forward,
            OptionKind::Put => strike,
        };
        prop_assert_eq!(option.implied_volatility(bound * over), Err(NoIv::AboveUpperBound));
        let intrinsic = option.discount() * option.intrinsic();
        if intrinsic > 1e-6 * forward {
            prop_assert_eq!(option.implied_volatility(intrinsic / over), Err(NoIv::BelowIntrinsic));
        }
    }

    #[test]
    fn delta_and_vega_are_the_price_slopes(
        kind in kind(),
        (forward, strike, years, rate) in terms(),
        vol in 0.05..1.0_f64,
    ) {
        let option = Black76::new(kind, forward, strike, years, rf(rate)).unwrap();
        let greeks = option.greeks(vol).unwrap();
        let h = forward * 1e-5;
        let at = |f: f64| Black76::new(kind, f, strike, years, rf(rate)).unwrap().price(vol).unwrap();
        let slope = (at(forward + h) - at(forward - h)) / (2.0 * h);
        prop_assert!((slope - greeks.delta).abs() <= 1e-5, "{slope} against {}", greeks.delta);
        let dv = 1e-5;
        let vega = (option.price(vol + dv).unwrap() - option.price(vol - dv).unwrap()) / (2.0 * dv) / 100.0;
        prop_assert!((vega - greeks.vega).abs() <= 1e-6 * forward.max(1.0));
    }

    #[test]
    fn gamma_theta_and_rho_follow_the_stated_units(
        kind in kind(),
        (forward, strike, years, rate) in terms(),
        vol in 0.05..1.0_f64,
    ) {
        let price = |f: f64, t: f64, r: f64| {
            Black76::new(kind, f, strike, t, rf(r)).unwrap().price(vol).unwrap()
        };
        let greeks = Black76::new(kind, forward, strike, years, rf(rate)).unwrap().greeks(vol).unwrap();
        prop_assert_eq!(greeks.valuation, Valuation::Live);
        // Gamma per 1 of the forward, squared.
        let h = forward * 1e-4;
        let curve = (price(forward + h, years, rate) - 2.0 * price(forward, years, rate)
            + price(forward - h, years, rate)) / (h * h);
        prop_assert!((curve - greeks.gamma).abs() <= 1e-4 * greeks.gamma.abs() + 1e-12 * forward / (h * h),
            "{curve} against {}", greeks.gamma);
        // Theta per calendar day: the change as time to expiry shrinks by a day,
        // taken as a slope so a short expiry stays inside the live region.
        let dt = years.min(1.0 / 365.0) * 1e-3;
        let per_day = (price(forward, years - dt, rate) - price(forward, years + dt, rate))
            / (2.0 * dt) / 365.0;
        prop_assert!((per_day - greeks.theta).abs() <= 1e-5 * greeks.theta.abs() + 1e-9 * forward,
            "{per_day} against {}", greeks.theta);
        // Rho per 1 rate point (0.01).
        let dr = 1e-5;
        let per_point = (price(forward, years, rate + dr) - price(forward, years, rate - dr))
            / (2.0 * dr) / 100.0;
        prop_assert!((per_point - greeks.rho).abs() <= 1e-6 * greeks.rho.abs() + 1e-9 * forward,
            "{per_point} against {}", greeks.rho);
    }

    #[test]
    fn settled_after_the_cut_off(
        kind in kind(),
        forward in 50.0..60_000.0_f64,
        strike in 50.0..60_000.0_f64,
        past in 0.0..1.0_f64,
        vol in 0.0..2.0_f64,
    ) {
        let option = Black76::new(kind, forward, strike, -past, rf(0.07)).unwrap();
        let greeks = option.greeks(vol).unwrap();
        prop_assert_eq!(greeks.valuation, Valuation::Settled);
        prop_assert!(greeks.delta == 0.0 || greeks.delta.abs() == 1.0);
        prop_assert_eq!((greeks.gamma, greeks.vega, greeks.theta, greeks.rho), (0.0, 0.0, 0.0, 0.0));
        prop_assert_eq!(option.price(vol).unwrap(), option.intrinsic());
    }
}

fn leg() -> impl Strategy<Value = Leg> {
    (
        prop_oneof![
            4 => Just(LegKind::Call),
            4 => Just(LegKind::Put),
            1 => Just(LegKind::Future),
        ],
        prop_oneof![Just(Side::Buy), Just(Side::Sell)],
        1_u64..5,
        prop::sample::select(vec![15_u64, 30, 65, 75, 100]),
        (230_u32..260).prop_map(|k| f64::from(k) * 100.0),
        (0_u32..60_000).prop_map(|p| f64::from(p) / 100.0),
    )
        .prop_map(|(kind, side, lots, lot_size, strike, entry)| {
            let entry = if kind == LegKind::Future {
                23_000.0 + entry * 5.0
            } else {
                entry
            };
            Leg::new(kind, side, lots * lot_size, strike, entry).unwrap()
        })
}

#[allow(clippy::cast_precision_loss)]
fn notional(legs: &[Leg]) -> f64 {
    legs.iter()
        .map(|leg| leg.quantity() as f64 * (leg.strike() + leg.entry_price()))
        .sum::<f64>()
        .max(1.0)
}

proptest! {
    #[test]
    fn breakevens_are_where_the_payoff_crosses_zero(legs in prop::collection::vec(leg(), 1..5)) {
        let summary = payoff::summary(&legs);
        let tolerance = 1e-9 * notional(&legs);
        for &be in &summary.breakevens {
            prop_assert!(be >= 0.0);
            let at = payoff::pnl_at_expiry(&legs, be);
            prop_assert!(at.abs() <= tolerance, "pnl {at} at breakeven {be}");
            // Not zero just beside it on at least one side.
            let h = 0.5;
            let left = if be > h { payoff::pnl_at_expiry(&legs, be - h).abs() } else { 0.0 };
            let right = payoff::pnl_at_expiry(&legs, be + h).abs();
            prop_assert!(left.max(right) > tolerance, "flat at {be}");
        }
        // Between and beyond the breakevens the sign does not change.
        let mut edges = vec![0.0];
        edges.extend(summary.breakevens.iter().copied());
        edges.push(200_000.0);
        for pair in edges.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if b - a < 1e-3 {
                continue;
            }
            let probes: Vec<f64> = (1..20)
                .map(|i| a + (b - a) * f64::from(i) / 20.0)
                .map(|x| payoff::pnl_at_expiry(&legs, x))
                .filter(|v| v.abs() > tolerance)
                .collect();
            prop_assert!(
                probes.iter().all(|v| *v > 0.0) || probes.iter().all(|v| *v < 0.0),
                "sign changes between {a} and {b}"
            );
        }
    }

    #[test]
    fn maximum_profit_and_loss_bound_the_payoff(
        legs in prop::collection::vec(leg(), 1..5),
        probes in prop::collection::vec(0.0..100_000.0_f64, 20),
    ) {
        let summary = payoff::summary(&legs);
        let tolerance = 1e-9 * notional(&legs);
        for x in probes {
            let pnl = payoff::pnl_at_expiry(&legs, x);
            if let Extreme::Finite(top) = summary.max_profit {
                prop_assert!(pnl <= top + tolerance);
            }
            if let Extreme::Finite(bottom) = summary.max_loss {
                prop_assert!(pnl >= bottom - tolerance);
            }
        }
        // Unbounded means the payoff keeps going far out.
        let far = payoff::pnl_at_expiry(&legs, 1e9);
        match summary.max_profit {
            Extreme::Unbounded => prop_assert!(far > 0.0),
            Extreme::Finite(top) => prop_assert!(far <= top + tolerance),
        }
        match summary.max_loss {
            Extreme::Unbounded => prop_assert!(far < 0.0),
            Extreme::Finite(bottom) => prop_assert!(far >= bottom - tolerance),
        }
    }

    #[test]
    fn probability_of_profit_is_a_probability(
        legs in prop::collection::vec(leg(), 1..5),
        forward in 20_000.0..28_000.0_f64,
        vol in 0.0..0.8_f64,
        years in 0.0..0.5_f64,
    ) {
        let p = payoff::probability_of_profit(&legs, forward, vol, years).unwrap();
        prop_assert!((0.0..=1.0).contains(&p));
        // The opposite position profits where this one loses, so the two
        // chances add up to at most one.
        let opposite: Vec<Leg> = legs
            .iter()
            .map(|leg| {
                Leg::new(leg.kind(), leg.side().opposite(), leg.quantity(), leg.strike(), leg.entry_price())
                    .unwrap()
            })
            .collect();
        let q = payoff::probability_of_profit(&opposite, forward, vol, years).unwrap();
        prop_assert!(p + q <= 1.0 + 1e-9, "{p} + {q}");
    }
}
