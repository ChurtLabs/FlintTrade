//! A pocket calculator's sums, worked out exactly in [`Decimal`].
//!
//! A sum is what a calculator's keys build: a first number, then pairs of a
//! sign and a number. [`evaluate`] works it out the way a pocket calculator
//! with precedence does: times and divide before plus and minus, each from
//! left to right. Every step is checked, so a division by zero or a result
//! too large for a [`Decimal`] is an error, never a wrong number. [`tidy`]
//! cuts a result to [`PLACES`] decimal places for showing, which also turns
//! `1 ÷ 3 × 3` back into `1`.
//!
//! The keys themselves (typing digits, taking one back, the note of the sum
//! so far) belong to the app; this module only does the arithmetic.

use rust_decimal::Decimal;

/// The most decimal places a result keeps, once tidied.
pub const PLACES: u32 = 10;

/// One of the four signs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// Plus.
    Add,
    /// Minus.
    Subtract,
    /// Times.
    Multiply,
    /// Divided by.
    Divide,
}

impl Op {
    /// Whether the sign is worked out before plus and minus.
    #[must_use]
    pub const fn binds_tighter(self) -> bool {
        matches!(self, Self::Multiply | Self::Divide)
    }
}

/// Why a sum has no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcError {
    /// A number was divided by zero.
    DivisionByZero,
    /// The answer, or a step on the way, is too large to hold exactly.
    TooLarge,
}

/// `left op right`, checked.
///
/// # Errors
///
/// [`CalcError::DivisionByZero`] for a division by zero;
/// [`CalcError::TooLarge`] when the answer does not fit a [`Decimal`].
pub fn apply(left: Decimal, op: Op, right: Decimal) -> Result<Decimal, CalcError> {
    match op {
        Op::Add => left.checked_add(right).ok_or(CalcError::TooLarge),
        Op::Subtract => left.checked_sub(right).ok_or(CalcError::TooLarge),
        Op::Multiply => left.checked_mul(right).ok_or(CalcError::TooLarge),
        Op::Divide => {
            if right.is_zero() {
                Err(CalcError::DivisionByZero)
            } else {
                left.checked_div(right).ok_or(CalcError::TooLarge)
            }
        }
    }
}

/// The sum `first rest[0] rest[1] ...`: times and divide first, then plus
/// and minus, each from left to right.
///
/// # Errors
///
/// The first [`CalcError`] met on the way.
pub fn evaluate(first: Decimal, rest: &[(Op, Decimal)]) -> Result<Decimal, CalcError> {
    // Each run of times and divide is folded into one term as it is read;
    // a plus or minus starts the next term.
    let mut total = Decimal::ZERO;
    let mut joining = Op::Add;
    let mut term = first;
    for &(op, number) in rest {
        if op.binds_tighter() {
            term = apply(term, op, number)?;
        } else {
            total = apply(total, joining, term)?;
            joining = op;
            term = number;
        }
    }
    apply(total, joining, term)
}

/// What a calculator shows when the sign `next` is pressed after the sum so
/// far: before plus or minus, the whole sum; before times or divide, only
/// its last run of times and divide, since plus and minus wait for it.
///
/// # Errors
///
/// The first [`CalcError`] met on the way.
pub fn running(first: Decimal, rest: &[(Op, Decimal)], next: Op) -> Result<Decimal, CalcError> {
    if !next.binds_tighter() {
        return evaluate(first, rest);
    }
    let from = rest
        .iter()
        .rposition(|(op, _)| !op.binds_tighter())
        .map_or(0, |i| i + 1);
    let start = if from == 0 { first } else { rest[from - 1].1 };
    evaluate(start, &rest[from..])
}

/// The percent key on `value`. After plus or minus it is that share of the
/// sum before the sign (`200 + 10 %` is 20, so the sum is 220); anywhere
/// else it is a hundredth (`50 × 10 %` is 50 × 0.1). `base` is the sum
/// before a pending plus or minus, or `None`.
///
/// # Errors
///
/// [`CalcError::TooLarge`] when the share does not fit a [`Decimal`].
pub fn percent(value: Decimal, base: Option<Decimal>) -> Result<Decimal, CalcError> {
    let hundredth = apply(value, Op::Divide, Decimal::ONE_HUNDRED)?;
    match base {
        Some(base) => apply(base, Op::Multiply, hundredth),
        None => Ok(hundredth),
    }
}

/// `value` cut to [`PLACES`] decimal places (half away from zero), with no
/// trailing zeros and never a negative zero, for showing and for carrying
/// on from.
#[must_use]
pub fn tidy(value: Decimal) -> Decimal {
    let cut = value.round_dp(PLACES).normalize();
    if cut.is_zero() { Decimal::ZERO } else { cut }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    fn sum(first: &str, rest: &[(Op, &str)]) -> Result<Decimal, CalcError> {
        let rest: Vec<(Op, Decimal)> = rest.iter().map(|(op, n)| (*op, d(n))).collect();
        evaluate(d(first), &rest).map(tidy)
    }

    use Op::{Add, Divide, Multiply, Subtract};

    #[test]
    fn times_and_divide_come_before_plus_and_minus() {
        assert_eq!(sum("2", &[(Add, "3"), (Multiply, "4")]), Ok(d("14")));
        assert_eq!(sum("2", &[(Multiply, "3"), (Add, "4")]), Ok(d("10")));
        assert_eq!(sum("10", &[(Subtract, "4"), (Divide, "2")]), Ok(d("8")));
        assert_eq!(
            sum(
                "1",
                &[
                    (Add, "2"),
                    (Multiply, "3"),
                    (Multiply, "4"),
                    (Subtract, "5")
                ]
            ),
            Ok(d("20"))
        );
        // Left to right within each kind.
        assert_eq!(sum("8", &[(Divide, "2"), (Divide, "2")]), Ok(d("2")));
        assert_eq!(sum("2", &[(Subtract, "3"), (Subtract, "4")]), Ok(d("-5")));
        assert_eq!(sum("12", &[(Divide, "4"), (Multiply, "3")]), Ok(d("9")));
        // A lone number is itself.
        assert_eq!(sum("42.5", &[]), Ok(d("42.5")));
    }

    #[test]
    fn decimals_are_exact() {
        assert_eq!(sum("0.1", &[(Add, "0.2")]), Ok(d("0.3")));
        assert_eq!(sum("1.10", &[(Multiply, "3")]), Ok(d("3.3")));
        assert_eq!(sum("1", &[(Divide, "3")]), Ok(d("0.3333333333")));
        assert_eq!(sum("2", &[(Divide, "3")]), Ok(d("0.6666666667")));
        // Worked out in full before tidying, so a third times three is one.
        assert_eq!(sum("1", &[(Divide, "3"), (Multiply, "3")]), Ok(d("1")));
        assert_eq!(sum("-0.5", &[(Add, "0.5")]), Ok(Decimal::ZERO));
        assert_eq!(tidy(d("-0.00000000001")), Decimal::ZERO);
        assert!(!tidy(d("-0.00000000001")).is_sign_negative());
        assert_eq!(tidy(d("2.50000")).to_string(), "2.5");
    }

    #[test]
    fn division_by_zero_has_no_answer() {
        assert_eq!(sum("5", &[(Divide, "0")]), Err(CalcError::DivisionByZero));
        assert_eq!(
            sum("1", &[(Add, "5"), (Divide, "0.0")]),
            Err(CalcError::DivisionByZero)
        );
        assert_eq!(
            apply(Decimal::ZERO, Divide, Decimal::ZERO),
            Err(CalcError::DivisionByZero)
        );
        // Zero divided by something is fine.
        assert_eq!(sum("0", &[(Divide, "7")]), Ok(Decimal::ZERO));
    }

    #[test]
    fn long_inputs_are_exact_or_refused() {
        // Fifteen digits a side, the most a calculator's entry takes.
        let big = "999999999999999";
        assert_eq!(sum(big, &[(Add, big)]), Ok(d("1999999999999998")));
        assert_eq!(sum(big, &[(Multiply, "1000")]), Ok(d("999999999999999000")));
        assert_eq!(
            sum("123456789012345", &[(Multiply, "1000000000")]),
            Ok(d("123456789012345000000000"))
        );
        // Past what a Decimal holds: refused, not rounded.
        assert_eq!(sum(big, &[(Multiply, big)]), Err(CalcError::TooLarge));
        let mut rest = vec![(Multiply, d(big)); 3];
        rest.insert(0, (Add, d("1")));
        assert_eq!(evaluate(d(big), &rest), Err(CalcError::TooLarge));
        // A long fraction is cut to the places shown.
        assert_eq!(
            sum("0.123456789012345", &[(Add, "0")]),
            Ok(d("0.123456789"))
        );
        assert_eq!(sum("0.00000000004", &[(Add, "0")]), Ok(Decimal::ZERO));
    }

    #[test]
    fn the_running_value_waits_for_tighter_signs() {
        let rest = [(Add, d("3")), (Multiply, d("4"))];
        // 2 + 3 × 4, then +: the whole sum.
        assert_eq!(running(d("2"), &rest, Add), Ok(d("14")));
        // 2 + 3 × 4, then ×: only 3 × 4, since the plus waits.
        assert_eq!(running(d("2"), &rest, Multiply), Ok(d("12")));
        assert_eq!(running(d("2"), &[], Divide), Ok(d("2")));
        assert_eq!(
            running(d("6"), &[(Divide, d("2")), (Multiply, d("5"))], Divide),
            Ok(d("15"))
        );
        assert_eq!(
            running(d("1"), &[(Add, d("6")), (Divide, d("0"))], Multiply),
            Err(CalcError::DivisionByZero)
        );
    }

    #[test]
    fn percent_is_a_share_after_plus_or_minus_and_a_hundredth_elsewhere() {
        assert_eq!(percent(d("10"), Some(d("200"))), Ok(d("20")));
        assert_eq!(percent(d("12.5"), Some(d("80"))).map(tidy), Ok(d("10")));
        assert_eq!(percent(d("10"), None), Ok(d("0.1")));
        assert_eq!(percent(d("7"), None), Ok(d("0.07")));
        // So 200 + 10 % = 220, 200 − 10 % = 180 and 50 × 10 % = 5.
        let share = percent(d("10"), Some(d("200"))).expect("share");
        assert_eq!(evaluate(d("200"), &[(Add, share)]), Ok(d("220")));
        assert_eq!(evaluate(d("200"), &[(Subtract, share)]), Ok(d("180")));
        let tenth = percent(d("10"), None).expect("tenth");
        assert_eq!(
            evaluate(d("50"), &[(Multiply, tenth)]).map(tidy),
            Ok(d("5"))
        );
        let max = Decimal::MAX;
        assert_eq!(percent(d("1000"), Some(max)), Err(CalcError::TooLarge));
    }
}
