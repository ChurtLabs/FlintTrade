//! The option maths against independent references: `erfc`, a reference
//! library's Black-76 and Black-Scholes answers in `tests/vectors/options/`,
//! and the `implied-vol` crate.

use std::path::Path;

use flinttrade_core::codes::OptionKind;
use flinttrade_core::options::RiskFreeRate;
use flinttrade_core::options::black_scholes::BlackScholes;
use flinttrade_core::options::black76::Black76;
use flinttrade_core::options::implied::NoIv;
use flinttrade_core::options::normal;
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

#[track_caller]
fn close(actual: f64, expected: f64, relative: f64, absolute: f64, what: &str, case: &Value) {
    assert!(
        (actual - expected).abs() <= absolute + relative * expected.abs(),
        "{what}: {actual} against {expected} for {case}"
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
                    // intrinsic value; here it has no time value.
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
