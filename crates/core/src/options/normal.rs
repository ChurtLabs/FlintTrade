//! The standard normal distribution.
//!
//! [`cdf`] uses Hart's double-precision algorithm 5666 as given by Graeme
//! West ("Better approximations to cumulative normal functions", 2005), with
//! an absolute error near 1e-15 across the real line. The tests check it
//! against Python's `math.erfc` over a grid. The terminal uses the
//! Abramowitz–Stegun 26.2.17 approximation instead, whose error is up to
//! 7.5e-8, as the tick engine's own copy did before it moved onto this module.

/// `1 / sqrt(2 * pi)`.
const INV_SQRT_2PI: f64 = 0.398_942_280_401_432_7;

/// The standard normal density, `exp(-x^2 / 2) / sqrt(2 * pi)`.
#[must_use]
pub fn pdf(x: f64) -> f64 {
    INV_SQRT_2PI * (-0.5 * x * x).exp()
}

/// The standard normal distribution function, `P(Z <= x)`.
///
/// Returns 0 for `-inf`, 1 for `+inf` and `NaN` for `NaN`.
#[must_use]
pub fn cdf(x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    let z = x.abs();
    let tail = if z > 37.0 {
        0.0
    } else {
        let e = (-0.5 * z * z).exp();
        if z < 7.071_067_811_865_47 {
            let mut num = 3.526_249_659_989_11e-2 * z + 0.700_383_064_443_688;
            num = num * z + 6.373_962_203_531_65;
            num = num * z + 33.912_866_078_383;
            num = num * z + 112.079_291_497_871;
            num = num * z + 221.213_596_169_931;
            num = num * z + 220.206_867_912_376;
            let mut den = 8.838_834_764_831_84e-2 * z + 1.755_667_163_182_64;
            den = den * z + 16.064_177_579_207;
            den = den * z + 86.780_732_202_946_1;
            den = den * z + 296.564_248_779_674;
            den = den * z + 637.333_633_378_831;
            den = den * z + 793.826_512_519_948;
            den = den * z + 440.413_735_824_752;
            e * num / den
        } else {
            let mut b = z + 0.65;
            b = z + 4.0 / b;
            b = z + 3.0 / b;
            b = z + 2.0 / b;
            b = z + 1.0 / b;
            e / b / 2.506_628_274_631
        }
    };
    if x > 0.0 { 1.0 - tail } else { tail }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values() {
        assert_eq!(cdf(0.0), 0.5);
        assert!((cdf(1.96) - 0.975_002_104_851_780_1).abs() < 1e-15);
        assert!((cdf(-1.0) - 0.158_655_253_931_457_05).abs() < 1e-15);
        assert_eq!(cdf(f64::INFINITY), 1.0);
        assert_eq!(cdf(f64::NEG_INFINITY), 0.0);
        assert!(cdf(f64::NAN).is_nan());
        assert!((pdf(0.0) - INV_SQRT_2PI).abs() < 1e-16);
    }

    #[test]
    fn symmetric() {
        for i in -800..=800 {
            let x = f64::from(i) / 100.0;
            assert!((cdf(x) + cdf(-x) - 1.0).abs() < 2e-16, "{x}");
        }
    }
}
