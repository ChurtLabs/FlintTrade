//! Property tests for the history store's pure logic: Python's integer
//! division, the expiry spellings, job progress, the rate limiter and the
//! contract checksum.

use proptest::prelude::*;
use time::{Date, Duration};

use flinttrade_core::history::contracts::checksum;
use flinttrade_core::history::jobs::{Eta, progress_pct, tick};
use flinttrade_core::history::pynum::int_div;
use flinttrade_core::history::tracker::{RateWindow, aliases, normalise, parse};

proptest! {
    /// Exact operands divide as floats do.
    #[test]
    fn small_division_is_float_division(a in -(1_i64 << 53)..(1_i64 << 53), b in 1_i64..(1 << 53)) {
        #[allow(clippy::cast_precision_loss)]
        let want = a as f64 / b as f64;
        prop_assert_eq!(int_div(a, b), Some(want));
        prop_assert_eq!(int_div(a, -b).map(f64::to_bits), Some((-want).to_bits()));
    }

    /// Scaling both sides by a power of two changes nothing, past 53 bits too.
    #[test]
    fn division_ignores_common_powers_of_two(a in -(1_i64 << 60)..(1_i64 << 60), b in 1_i64..(1 << 60), k in 0_u32..3) {
        prop_assert_eq!(int_div(a << k, b << k), int_div(a, b));
    }

    /// The quotient is the double nearest the exact one: it is within half a
    /// unit in the last place.
    #[test]
    fn division_is_correctly_rounded(a in 1_i64.., b in 1_i64..) {
        let q = int_div(a, b).expect("quotient");
        // |q*b - a| <= ulp(q)/2 * b, in exact integers scaled by 2^-e.
        let bits = q.to_bits();
        let exponent = i32::try_from((bits >> 52) & 0x7ff).expect("e") - 1075;
        prop_assume!(exponent >= -60);
        let mantissa = i128::from((bits & ((1 << 52) - 1)) | (1 << 52));
        let (lhs, rhs) = if exponent >= 0 {
            ((mantissa << exponent) * i128::from(b), i128::from(a))
        } else {
            (mantissa * i128::from(b), i128::from(a) << -exponent)
        };
        let twice_error = 2 * (lhs - rhs).abs();
        let ulp_times_b = if exponent >= 0 {
            i128::from(b) << exponent
        } else {
            i128::from(b)
        };
        prop_assert!(twice_error <= ulp_times_b, "{a}/{b} = {q}");
    }

    /// Every spelling of a date reads as that date again.
    #[test]
    fn expiry_spellings_read_back(days in 0_i64..36_500) {
        let date = Date::from_calendar_date(1969, time::Month::January, 1).expect("date")
            + Duration::days(days);
        let iso = format!("{:04}-{:02}-{:02}", date.year(), u8::from(date.month()), date.day());
        prop_assert_eq!(parse(&iso), Some(date));
        prop_assert_eq!(normalise(&iso), iso.clone());
        for spelling in aliases(&iso) {
            prop_assert_eq!(parse(&spelling), Some(date), "{}", spelling);
            prop_assert_eq!(normalise(&spelling), iso.clone());
        }
    }

    /// Progress stays between 0 and 100 for work done.
    #[test]
    fn progress_is_a_percentage(completed in 0_i64..1_000_000, total in 1_i64..1_000_000) {
        let pct = progress_pct(completed, total);
        prop_assert!((0.0..=100.0).contains(&pct));
        if completed >= total {
            prop_assert!((pct - 100.0).abs() < f64::EPSILON);
        }
    }

    /// The estimate never goes negative and is zero once the work is done.
    #[test]
    fn estimate_is_never_negative(completed in 1_i64..10_000, more in 0_i64..10_000, elapsed in 0.001_f64..100_000.0) {
        let total = completed + more;
        let report = tick(Some(1.0), 1.0 + elapsed, completed, total, 0);
        match report.eta {
            Eta::Seconds(seconds) => {
                prop_assert!(seconds >= 0.0);
                if more == 0 {
                    prop_assert!(seconds == 0.0);
                }
            }
            Eta::Keep | Eta::ZeroRate => prop_assert!(false, "{:?}", report.eta),
        }
    }

    /// Obeying the limiter's sleeps, no second ever holds more calls than the
    /// limit.
    #[test]
    fn limiter_keeps_the_rate(per_second in 1_i64..6, gaps in prop::collection::vec(0.0_f64..0.6, 1..40)) {
        let mut window = RateWindow::new(per_second, 0, 0.0);
        let mut now = 0.0;
        let mut calls: Vec<f64> = Vec::new();
        for gap in gaps {
            now += gap;
            if let Some(sleep) = window.admit(now).expect("no daily limit") {
                now += sleep;
            }
            window.record(now);
            calls.push(now);
        }
        for (i, start) in calls.iter().enumerate() {
            let within = calls[i..].iter().filter(|t| **t - start < 1.0 - 1e-9).count();
            prop_assert!(i64::try_from(within).expect("count") <= per_second);
        }
    }

    /// The checksum ignores the symbols' order.
    #[test]
    fn checksum_ignores_order(mut symbols in prop::collection::vec("[A-Z]{1,8}", 0..12)) {
        let first = checksum(&symbols);
        symbols.reverse();
        prop_assert_eq!(checksum(&symbols), first);
    }
}
