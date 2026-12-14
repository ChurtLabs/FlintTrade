//! Replays the option-maths golden vectors in `tests/vectors/options/`.
//!
//! The vectors hold what each of today's six copies of the option maths
//! answers (recorded by `scripts/record_core_vectors/options.py`) and what an
//! independent reference library answers. Each test names its copy. Where a
//! copy rounds, the comparison allows half a unit in its last place; where a
//! copy's maths differs on purpose (degenerate inputs, a sampled payoff, a
//! Monte Carlo probability, a capped bisection), the test checks the
//! difference stated in the known-failures register in docs/RUST.md instead.

use std::path::Path;

use flinttrade_core::codes::{OptionKind, Side};
use flinttrade_core::options::black_scholes::BlackScholes;
use flinttrade_core::options::black76::Black76;
use flinttrade_core::options::implied::NoIv;
use flinttrade_core::options::normal;
use flinttrade_core::options::payoff::{self, Extreme, Leg, LegKind, Underlying};
use flinttrade_core::options::{Greeks, RiskFreeRate, Valuation};
use serde_json::Value;

/// A dated rate for the vectors; the date plays no part in the maths.
fn rf(rate: f64) -> RiskFreeRate {
    RiskFreeRate::new(rate, time::macros::date!(2026 - 01 - 01)).expect("finite rate")
}

fn vectors(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/options")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(&path).expect("read vectors")).expect("parse")
}

fn list<'a>(value: &'a Value, key: &str) -> &'a Vec<Value> {
    value[key].as_array().expect(key)
}

fn num(value: &Value, key: &str) -> f64 {
    value[key]
        .as_f64()
        .unwrap_or_else(|| panic!("{key} in {value}"))
}

fn kind(value: &Value) -> OptionKind {
    OptionKind::from_code(value["kind"].as_str().expect("kind")).expect("kind code")
}

fn spot_option(case: &Value) -> BlackScholes {
    BlackScholes::new(
        kind(case),
        num(case, "spot"),
        num(case, "strike"),
        num(case, "years"),
        rf(num(case, "rate")),
    )
    .expect("terms")
}

fn degenerate(case: &Value) -> bool {
    case["degenerate"].as_bool().unwrap_or(false)
}

/// `actual` matches a value the copy rounded to `digits` decimal places. The
/// extra 1e-8 covers a copy's own float noise landing a value on the other
/// side of a rounding half.
#[track_caller]
fn rounded(actual: f64, recorded: f64, digits: i32, what: &str, case: &Value) {
    let half = 0.5 * 10_f64.powi(-digits);
    assert!(
        (actual - recorded).abs() <= half + 1e-8 + 1e-9 * recorded.abs(),
        "{what}: rust {actual} against {recorded} (rounded to {digits}) for {case}"
    );
}

#[track_caller]
fn close(actual: f64, expected: f64, relative: f64, absolute: f64, what: &str, case: &Value) {
    assert!(
        (actual - expected).abs() <= absolute + relative * expected.abs(),
        "{what}: rust {actual} against {expected} for {case}"
    );
}

#[test]
fn normal_distribution_matches_erfc() {
    let file = vectors("normal.json");
    for case in list(&file, "cases") {
        let x = num(case, "x");
        let expected = num(case, "cdf");
        // Absolute accuracy everywhere, relative accuracy in the lower tail.
        assert!(
            (normal::cdf(x) - expected).abs() <= 2e-15 + 5e-14 * expected,
            "cdf({x}) = {} against {expected}",
            normal::cdf(x)
        );
        close(normal::pdf(x), num(case, "pdf"), 1e-14, 0.0, "pdf", case);
    }
}

#[test]
fn every_copy_has_a_recorded_default_rate() {
    // The rates differ (0, 6.5% and 7%), which is why the Rust maths takes the
    // rate as an argument with no default. This pins what was recorded.
    let file = vectors("rates.json");
    let rates: Vec<f64> = list(&file, "rates")
        .iter()
        .map(|r| num(r, "rate"))
        .collect();
    assert!(rates.contains(&0.0) && rates.contains(&0.065) && rates.contains(&0.07));
}

/// Compares a spot-based copy's price. With time left and no volatility the
/// copies answer the undiscounted intrinsic value `max(S - K, 0)`; Rust gives
/// the zero-volatility limit `max(S - K exp(-r T), 0)`. Register: "Zero
/// volatility".
#[track_caller]
fn check_value(option: &BlackScholes, vol: f64, recorded: f64, slack: f64, case: &Value) {
    let ours = option.price(vol).unwrap();
    if vol == 0.0 && !option.is_settled() {
        let undiscounted =
            flinttrade_core::options::intrinsic(kind(case), num(case, "spot"), num(case, "strike"));
        assert_eq!(recorded, undiscounted, "{case}");
        let limit = option.as_black76().unwrap().price(0.0).unwrap();
        assert_eq!(ours, limit);
        return;
    }
    close(ours, recorded, 1e-12, slack, "value", case);
}

// ---------------------------------------------------------------------------
// flinttrade_screener.greeks: _option_value and _bs_greeks
// ---------------------------------------------------------------------------

#[test]
fn screener_greeks_copy() {
    let file = vectors("screener_greeks.json");
    for case in list(&file, "cases") {
        let option = spot_option(case);
        let vol = num(case, "vol");
        check_value(
            &option,
            vol,
            num(case, "value"),
            1e-9 * num(case, "spot"),
            case,
        );
        let greeks = option.greeks(vol).unwrap();
        if degenerate(case) {
            // The copy returns all zeros (delta too); Rust settles delta to 1
            // or 0. Register: "Settled delta".
            assert_eq!(num(case, "delta"), 0.0, "{case}");
            if option.is_settled() {
                assert_eq!(greeks.valuation, Valuation::Settled);
            }
            continue;
        }
        rounded(greeks.delta, num(case, "delta"), 4, "delta", case);
        rounded(greeks.gamma, num(case, "gamma"), 6, "gamma", case);
        rounded(greeks.theta, num(case, "theta"), 2, "theta", case);
        rounded(greeks.vega, num(case, "vega"), 2, "vega", case);
        rounded(vol * 100.0, num(case, "iv"), 2, "iv", case);
    }
}

#[test]
fn portfolio_rho_copy() {
    let file = vectors("portfolio_rho.json");
    for case in list(&file, "cases") {
        let greeks = spot_option(case).greeks(num(case, "vol")).unwrap();
        if degenerate(case) {
            // The copy answers 0; Rust gives the zero-volatility limit, or 0
            // once settled.
            assert_eq!(num(case, "rho"), 0.0);
            continue;
        }
        // A central difference with a 1e-5 step: allow its rounding noise on
        // top of the copy's four decimal places.
        let noise = 1e-9 * num(case, "spot").max(num(case, "strike"));
        rounded(greeks.rho, num(case, "rho"), 4, "rho", case);
        assert!((greeks.rho - num(case, "rho")).abs() <= 0.5e-4 + noise + 1e-9);
    }
}

// ---------------------------------------------------------------------------
// flinttrade_screener.options_payoff
// ---------------------------------------------------------------------------

#[test]
fn payoff_engine_prices_and_greeks() {
    let file = vectors("payoff_engine.json");
    for case in list(&file, "prices") {
        // The copy adds 1e-9 inside ln(S / K + 1e-9), which moves a price by
        // at most about 1e-9 K. Register: "ln epsilon".
        let slack = 2e-9 * num(case, "strike") + 1e-9;
        check_value(
            &spot_option(case),
            num(case, "vol"),
            num(case, "price"),
            slack,
            case,
        );
    }
    for case in list(&file, "greeks") {
        let greeks = spot_option(case).greeks(num(case, "vol")).unwrap();
        if degenerate(case) {
            // Here the copy settles delta to 1/-1 or 0 on S against K, as
            // Rust does after the cut-off. With time left and no volatility
            // Rust compares S with the discounted strike instead. Register:
            // "Zero volatility".
            let settled = Greeks::settled(kind(case), num(case, "spot"), num(case, "strike"));
            assert_eq!(settled.delta, num(case, "delta"), "{case}");
            if greeks.valuation == Valuation::Settled {
                assert_eq!(greeks.delta, settled.delta, "{case}");
            }
            assert_eq!(num(case, "gamma"), 0.0);
            continue;
        }
        let nudge = 2e-9 * num(case, "strike");
        rounded(greeks.delta, num(case, "delta"), 6, "delta", case);
        close(
            greeks.gamma,
            num(case, "gamma"),
            1e-6,
            0.5e-8 + 1e-12,
            "gamma",
            case,
        );
        assert!((greeks.theta - num(case, "theta")).abs() <= 0.5e-4 + nudge);
        assert!((greeks.vega - num(case, "vega")).abs() <= 0.5e-4 + nudge);
    }
}

fn strategy_legs(strategy: &Value) -> Vec<Leg> {
    list(strategy, "legs")
        .iter()
        .map(|leg| {
            let leg = leg.as_array().expect("leg");
            let side = Side::from_code(leg[0].as_str().unwrap()).unwrap();
            let kind = LegKind::from_code(leg[1].as_str().unwrap()).unwrap();
            let strike = leg[2].as_f64().unwrap();
            let lots = leg[3].as_u64().unwrap();
            let premium = leg[4].as_f64().unwrap();
            let lot_size = leg[5].as_u64().unwrap();
            Leg::new(kind, side, lots * lot_size, strike, premium).unwrap()
        })
        .collect()
}

#[test]
fn payoff_engine_strategies() {
    let file = vectors("payoff_engine.json");
    let grid = num(&file, "grid_points");
    let samples = num(&file, "monte_carlo_samples");
    for strategy in list(&file, "strategies") {
        let legs = strategy_legs(strategy);
        let (spot, iv, days, rate) = (
            num(strategy, "spot"),
            num(strategy, "iv"),
            num(strategy, "days"),
            num(strategy, "rate"),
        );
        let years = days / 365.0;

        // The curve at expiry is exact in both.
        for point in list(strategy, "at_expiry") {
            let point = point.as_array().unwrap();
            let (price, pnl) = (point[0].as_f64().unwrap(), point[1].as_f64().unwrap());
            rounded(
                payoff::pnl_at_expiry(&legs, price),
                pnl,
                2,
                "pnl at expiry",
                strategy,
            );
        }
        // Before expiry: Black–Scholes on spot equals Black-76 on S exp(rT).
        let forward = spot * (rate * years).exp();
        for point in list(strategy, "before_expiry") {
            let point = point.as_array().unwrap();
            let (price, pnl) = (point[0].as_f64().unwrap(), point[1].as_f64().unwrap());
            let on_spot =
                payoff::value_before_expiry(&legs, Underlying::Spot(price), iv, years, rf(rate))
                    .unwrap();
            let on_forward = payoff::value_before_expiry(
                &legs,
                Underlying::Forward(price * (rate * years).exp()),
                iv,
                years,
                rf(rate),
            )
            .unwrap();
            let units: u64 = legs.iter().map(Leg::quantity).sum();
            #[allow(clippy::cast_precision_loss)]
            let slack = 0.005 + 3e-9 * 25_000.0 * units as f64;
            assert!((on_spot - pnl).abs() <= slack, "{on_spot} vs {pnl}");
            assert!((on_forward - on_spot).abs() <= 1e-6 * on_spot.abs().max(1.0));
        }

        let summary = payoff::summary(&legs);
        rounded(
            summary.net_premium,
            num(strategy, "net_premium"),
            2,
            "net premium",
            strategy,
        );
        // The copy reads extremes off a sampled curve over spot +-30%:
        // it never exceeds the exact value and reports unbounded sides as
        // finite. Register: "Sampled maximum profit and loss".
        let step = 0.6 * spot / (grid - 1.0);
        match summary.max_profit {
            Extreme::Finite(exact) => assert!(num(strategy, "max_profit") <= exact + 0.005),
            Extreme::Unbounded => assert!(strategy["max_profit"].is_f64()),
        }
        match summary.max_loss {
            Extreme::Finite(exact) => assert!(num(strategy, "max_loss") >= exact - 0.005),
            Extreme::Unbounded => assert!(strategy["max_loss"].is_f64()),
        }
        // Every exact breakeven inside the sampled range is within a grid
        // step of one the copy found.
        let recorded: Vec<f64> = list(strategy, "breakevens")
            .iter()
            .map(|b| b.as_f64().unwrap())
            .collect();
        for exact in &summary.breakevens {
            if *exact > 0.7 * spot + step && *exact < 1.3 * spot - step {
                assert!(
                    recorded.iter().any(|b| (b - exact).abs() <= step),
                    "breakeven {exact} not in {recorded:?} for {strategy}"
                );
            }
        }
        // Probability of profit: Monte Carlo (10,000 draws) against the exact
        // lognormal integral at the forward S exp(rT). Register: "Monte Carlo
        // probability of profit".
        let exact = payoff::probability_of_profit(&legs, forward, iv, years).unwrap();
        let error = (exact * (1.0 - exact) / samples).sqrt();
        assert!(
            (exact - num(strategy, "pop")).abs() <= 4.0 * error + 2e-3,
            "pop {exact} against {} for {}",
            num(strategy, "pop"),
            strategy["name"]
        );
        // Net Greeks: the copy rounds each leg before summing.
        let greeks =
            payoff::position_greeks(&legs, Underlying::Spot(spot), iv, years, rf(rate)).unwrap();
        #[allow(clippy::cast_precision_loss)]
        let units = legs.iter().map(Leg::quantity).sum::<u64>() as f64;
        assert!((greeks.delta - num(strategy, "net_delta")).abs() <= units * 0.5e-6 + 0.5e-4);
        assert!((greeks.gamma - num(strategy, "net_gamma")).abs() <= units * 0.5e-8 + 0.5e-8);
        assert!((greeks.theta - num(strategy, "net_theta")).abs() <= units * 0.5e-4 + 0.5e-4);
        assert!((greeks.vega - num(strategy, "net_vega")).abs() <= units * 0.5e-4 + 0.5e-4);
    }
}

// ---------------------------------------------------------------------------
// flinttrade_screener.vol_surface
// ---------------------------------------------------------------------------

#[test]
fn vol_surface_black76_prices() {
    let file = vectors("vol_surface.json");
    let rate = num(&file, "discount_rate");
    for case in list(&file, "prices") {
        let option = Black76::new(
            OptionKind::Call,
            num(case, "forward"),
            num(case, "strike"),
            num(case, "years"),
            rf(rate),
        )
        .unwrap();
        if num(case, "vol") == 0.0 {
            // Register: "Zero volatility" (undiscounted intrinsic here too).
            assert_eq!(num(case, "price"), option.intrinsic());
            continue;
        }
        close(
            option.price(num(case, "vol")).unwrap(),
            num(case, "price"),
            1e-12,
            1e-10 * num(case, "forward"),
            "price",
            case,
        );
    }
}

#[test]
fn vol_surface_bisection_iv() {
    let file = vectors("vol_surface.json");
    let rate = num(&file, "discount_rate");
    for case in list(&file, "ivs") {
        let option = Black76::new(
            OptionKind::Call,
            num(case, "forward"),
            num(case, "strike"),
            num(case, "years"),
            rf(rate),
        )
        .unwrap();
        let price = num(case, "price");
        let recorded = num(case, "iv");
        // Did the copy's bisection actually reach the price?
        let converged = recorded > 0.001 + 1e-9
            && recorded < 5.0 - 1e-9
            && (option.price(recorded).unwrap() - price).abs() < 1e-6;
        match option.implied_volatility(price) {
            Ok(iv) => {
                assert!((option.price(iv).unwrap() - price).abs() <= 1e-9 * price.max(1.0));
                if converged {
                    let vega = option.greeks(iv).unwrap().vega * 100.0;
                    assert!(
                        (iv - recorded).abs() <= 2e-6 / vega + 1e-7,
                        "iv {iv} against {recorded} for {case}"
                    );
                } else {
                    // The copy gave 0 (it compares the discounted price with
                    // the undiscounted intrinsic value, so it refuses prices
                    // with a little time value) or the end of its 0.1%..500%
                    // bracket. Register: "IV with no answer".
                    let at_bracket_end = iv < 0.001 + 1e-6 || iv > 5.0 - 1e-6;
                    assert!(recorded == 0.0 || at_bracket_end, "{iv} for {case}");
                }
            }
            Err(reason) => {
                // Register: "IV with no answer". The copy answers 0 below
                // intrinsic and about 5.0 (500%) above the upper bound.
                assert!(!converged, "{reason:?} for {case}");
                match reason {
                    NoIv::BelowIntrinsic | NoIv::NoTimeValue | NoIv::InvalidPrice => {
                        assert_eq!(recorded, 0.0, "{case}");
                    }
                    NoIv::AboveUpperBound => assert!(recorded > 4.99, "{case}"),
                    NoIv::NoConvergence | NoIv::Expired => panic!("{reason:?} for {case}"),
                }
            }
        }
    }
}

#[test]
fn vol_surface_chain_puts_use_undiscounted_parity() {
    // One chain priced at a single volatility. Rust recovers it from calls and
    // puts alike; the copy's put path converts with undiscounted parity
    // (P + S - K) and drifts away from it. Register: "Put IV in the vol surface".
    let file = vectors("vol_surface.json");
    let chain = &file["chain"];
    let rate = num(&file, "discount_rate");
    let (forward, years, vol) = (
        num(chain, "forward"),
        num(chain, "years"),
        num(chain, "vol"),
    );
    let puts = list(chain, "put_ivs_percent");
    let mut copy_drift: f64 = 0.0;
    for (i, row) in list(chain, "strikes").iter().enumerate() {
        let strike = num(row, "strike");
        for (kind, key) in [(OptionKind::Call, "ce_ltp"), (OptionKind::Put, "pe_ltp")] {
            let option = Black76::new(kind, forward, strike, years, rf(rate)).unwrap();
            let iv = option.implied_volatility(num(row, key)).unwrap();
            // Prices are rounded to the paisa, so allow that much volatility.
            let vega = option.greeks(vol).unwrap().vega * 100.0;
            assert!((iv - vol).abs() <= 0.006 / vega, "{kind:?} {strike}: {iv}");
        }
        copy_drift = copy_drift.max((puts[i].as_f64().unwrap() / 100.0 - vol).abs());
    }
    assert!(
        copy_drift > 5e-4,
        "the copy's put IVs now match; close the register row"
    );
}

// ---------------------------------------------------------------------------
// The tick engine and the terminal (Abramowitz–Stegun normal, error 7.5e-8)
// ---------------------------------------------------------------------------

fn check_approximate_copy(case: &Value, greeks: &Greeks, gamma_scale: f64) {
    let scale = num(case, "spot").max(num(case, "strike"));
    close(greeks.delta, num(case, "delta"), 0.0, 2e-7, "delta", case);
    close(
        greeks.gamma * gamma_scale,
        num(case, "gamma"),
        1e-12,
        1e-15,
        "gamma",
        case,
    );
    close(
        greeks.theta,
        num(case, "theta"),
        1e-9,
        2e-7 * scale * 0.07 / 365.0 + 1e-12,
        "theta",
        case,
    );
    close(greeks.vega, num(case, "vega"), 1e-12, 1e-12, "vega", case);
    close(
        greeks.rho,
        num(case, "rho"),
        0.0,
        2e-7 * scale + 1e-12,
        "rho",
        case,
    );
}

#[test]
fn tick_engine_copy() {
    let file = vectors("tick_engine.json");
    for case in list(&file, "cases") {
        let greeks = spot_option(case).greeks(num(case, "vol")).unwrap();
        if degenerate(case) {
            // Register: "Settled delta" (the copy returns all zeros).
            assert_eq!(num(case, "delta"), 0.0);
            continue;
        }
        check_approximate_copy(case, &greeks, 1.0);
    }
}

#[test]
fn terminal_copy() {
    let file = vectors("terminal.json");
    for case in list(&file, "cases") {
        // A missing rate is the module's default of 0.
        let rate = case["rate"].as_f64().unwrap_or(0.0);
        let greeks = BlackScholes::new(
            kind(case),
            num(case, "spot"),
            num(case, "strike"),
            num(case, "years"),
            rf(rate),
        )
        .unwrap()
        .greeks(num(case, "vol"))
        .unwrap();
        if degenerate(case) {
            assert_eq!(num(case, "delta"), 0.0);
            continue;
        }
        // Register: "Terminal gamma per 1,000 units".
        check_approximate_copy(case, &greeks, 1000.0);
    }
}

// ---------------------------------------------------------------------------
// The independent reference
// ---------------------------------------------------------------------------

#[test]
fn reference_black76_prices_and_greeks() {
    let file = vectors("reference_black.json");
    for case in list(&file, "prices") {
        let option = Black76::new(
            kind(case),
            num(case, "forward"),
            num(case, "strike"),
            num(case, "years"),
            rf(num(case, "rate")),
        )
        .unwrap();
        let vol = num(case, "vol");
        let scale = 1e-12 * num(case, "forward").max(num(case, "strike"));
        close(
            option.price(vol).unwrap(),
            num(case, "price"),
            1e-10,
            100.0 * scale,
            "price",
            case,
        );
        let g = option.greeks(vol).unwrap();
        close(g.delta, num(case, "delta"), 1e-10, 1e-13, "delta", case);
        close(g.gamma, num(case, "gamma"), 1e-9, 1e-18, "gamma", case);
        close(g.vega, num(case, "vega"), 1e-9, scale, "vega", case);
        close(g.theta, num(case, "theta"), 1e-9, scale, "theta", case);
        close(g.rho, num(case, "rho"), 1e-9, scale, "rho", case);
    }
}

#[test]
fn reference_implied_volatility() {
    let file = vectors("reference_black.json");
    let mut solved = 0;
    for case in list(&file, "ivs") {
        let option = Black76::new(
            kind(case),
            num(case, "forward"),
            num(case, "strike"),
            num(case, "years"),
            rf(num(case, "rate")),
        )
        .unwrap();
        let price = num(case, "price");
        let ours = option.implied_volatility(price);
        match case["error"].as_str() {
            None => {
                let reference = num(case, "iv");
                match ours {
                    Ok(iv) => {
                        let vega = option.greeks(iv).unwrap().vega * 100.0;
                        // Where vega is tiny the price pins volatility loosely;
                        // compare in price there.
                        if vega > 1e-6 * num(case, "forward") {
                            close(iv, reference, 1e-8, 1e-10, "iv", case);
                        }
                        let back = option.price(reference).unwrap();
                        close(
                            option.price(iv).unwrap(),
                            back,
                            1e-9,
                            1e-9 * num(case, "forward"),
                            "repriced",
                            case,
                        );
                        solved += 1;
                    }
                    // The reference answers a price within rounding of
                    // intrinsic value; Rust says there is no time value.
                    Err(reason) => assert_eq!(reason, NoIv::NoTimeValue, "{case}"),
                }
            }
            Some("BelowIntrinsicException") => assert!(
                matches!(ours, Err(NoIv::BelowIntrinsic | NoIv::NoTimeValue)),
                "{ours:?} for {case}"
            ),
            Some("AboveMaximumException") => {
                assert_eq!(ours, Err(NoIv::AboveUpperBound), "{case}");
            }
            Some(other) => panic!("unexpected reference error {other}"),
        }
    }
    assert!(solved > 120, "{solved}");
}

#[test]
fn reference_black_scholes() {
    let file = vectors("reference_black_scholes.json");
    for case in list(&file, "cases") {
        let option = spot_option(case);
        let vol = num(case, "vol");
        let scale = 1e-12 * num(case, "spot").max(num(case, "strike"));
        close(
            option.price(vol).unwrap(),
            num(case, "price"),
            1e-10,
            100.0 * scale,
            "price",
            case,
        );
        let g = option.greeks(vol).unwrap();
        close(g.delta, num(case, "delta"), 1e-10, 1e-13, "delta", case);
        close(g.gamma, num(case, "gamma"), 1e-9, 1e-18, "gamma", case);
        close(g.vega, num(case, "vega"), 1e-9, scale, "vega", case);
        close(g.theta, num(case, "theta"), 1e-9, scale, "theta", case);
        close(g.rho, num(case, "rho"), 1e-9, scale, "rho", case);
    }
}

/// A second, compiled reference: the `implied-vol` crate's Black prices and
/// implied volatility (Jäckel's "Let's be rational").
#[test]
fn implied_vol_crate_reference() {
    use implied_vol::{DefaultSpecialFn, ImpliedBlackVolatility, PriceBlackScholes};

    let mut checked = 0;
    for &forward in &[100.0, 6_500.0, 24_000.0, 52_000.0] {
        for i in 0..=16 {
            let strike = forward * (0.6 + 0.05 * f64::from(i));
            for &days in &[0.25, 1.0, 7.0, 30.0, 365.0] {
                let years = days / 365.0;
                for &vol in &[0.03, 0.1, 0.2, 0.45, 1.2] {
                    for &kind in OptionKind::ALL {
                        let is_call = kind == OptionKind::Call;
                        let option = Black76::new(kind, forward, strike, years, rf(0.0)).unwrap();
                        let ours = option.price(vol).unwrap();
                        let theirs = PriceBlackScholes::builder()
                            .forward(forward)
                            .strike(strike)
                            .volatility(vol)
                            .expiry(years)
                            .is_call(is_call)
                            .build()
                            .unwrap()
                            .calculate::<DefaultSpecialFn>();
                        assert!(
                            (ours - theirs).abs() <= 1e-11 * forward.max(strike),
                            "price {ours} against {theirs} for {kind:?} {forward} {strike} {years} {vol}"
                        );
                        let time_value = ours - option.intrinsic();
                        if time_value < 1e-7 * forward {
                            continue;
                        }
                        let reference = ImpliedBlackVolatility::builder()
                            .option_price(ours)
                            .forward(forward)
                            .strike(strike)
                            .expiry(years)
                            .is_call(is_call)
                            .build()
                            .unwrap()
                            .calculate::<DefaultSpecialFn>()
                            .unwrap();
                        let solved = option.implied_volatility(ours).unwrap();
                        assert!(
                            (solved - reference).abs() <= 1e-7 * reference,
                            "iv {solved} against {reference} for {kind:?} {forward} {strike} {years} {vol}"
                        );
                        checked += 1;
                    }
                }
            }
        }
    }
    assert!(checked > 1_000);
}
