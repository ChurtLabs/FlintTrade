//! The arithmetic of Python's `decimal.Decimal` under the default context, for
//! the broker reads.
//!
//! The Python reads take any number text `Decimal()` accepts (Unicode digits,
//! underscores, exponents up to 10^18, a thousand digits) and add with the
//! default context: 28 significant digits, half-even rounding, exponents
//! from -999999 to 999999, an overflow raised. `rust_decimal` holds 28 digits
//! and no positive exponent, so it cannot give the same answers or the same
//! text (`1E+2`, `0E-1000026`) for those inputs. This type keeps the exact
//! coefficient and exponent and follows CPython's `_pydecimal` step by step:
//! parsing, comparison, the four operations, `str()`, `int()` and the `f`
//! format.

use std::cmp::Ordering;

use super::pyvalue::{decimal_digit, py_strip};

/// Significant digits of the default context.
const PREC: i64 = 28;
/// Largest adjusted exponent of the default context.
const EMAX: i64 = 999_999;
/// Smallest adjusted exponent of the default context.
const EMIN: i64 = -999_999;
/// Smallest exponent of a subnormal result.
const ETINY: i64 = EMIN - PREC + 1;
/// `EMAX - PREC + 1`: a rounded result whose lowest exponent passes this overflows.
const ETOP: i64 = EMAX - PREC + 1;
/// Largest adjusted exponent `Decimal()` reads from text.
const MAX_EMAX: i128 = 999_999_999_999_999_999;
/// Smallest exponent `Decimal()` reads from text.
const MIN_ETINY: i128 = -1_999_999_999_999_999_997;

/// A finite Python decimal: `(-1)^neg * coeff * 10^exp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PyDecimal {
    neg: bool,
    /// Decimal digits, most significant first, no leading zero (zero is `[0]`).
    coeff: Vec<u8>,
    exp: i64,
}

/// What `Decimal(text)` gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Parsed {
    /// A finite number.
    Finite(PyDecimal),
    /// An infinity or a NaN.
    NotFinite,
    /// `InvalidOperation`: not a number.
    Invalid,
}

/// The default context's `Overflow` trap. A division by zero, which the
/// reads never reach, is refused the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Overflow;

fn strip_leading_zeros(mut digits: Vec<u8>) -> Vec<u8> {
    let first = digits.iter().position(|&d| d != 0).unwrap_or(digits.len());
    digits.drain(..first);
    if digits.is_empty() {
        digits.push(0);
    }
    digits
}

fn len_i64(digits: &[u8]) -> i64 {
    i64::try_from(digits.len()).unwrap_or(i64::MAX)
}

/// Compares two magnitudes without leading zeros.
fn cmp_magnitude(a: &[u8], b: &[u8]) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

fn add_magnitude(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(a.len().max(b.len()) + 1);
    let (mut i, mut j, mut carry) = (a.len(), b.len(), 0u8);
    while i > 0 || j > 0 || carry > 0 {
        let mut sum = carry;
        if i > 0 {
            i -= 1;
            sum += a[i];
        }
        if j > 0 {
            j -= 1;
            sum += b[j];
        }
        out.push(sum % 10);
        carry = sum / 10;
    }
    out.reverse();
    strip_leading_zeros(out)
}

/// `a - b` for magnitudes with `a >= b`.
fn sub_magnitude(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(a.len());
    let (mut i, mut j, mut borrow) = (a.len(), b.len(), 0u8);
    while i > 0 {
        i -= 1;
        let mut take = borrow;
        if j > 0 {
            j -= 1;
            take += b[j];
        }
        let digit = a[i];
        if digit >= take {
            out.push(digit - take);
            borrow = 0;
        } else {
            out.push(digit + 10 - take);
            borrow = 1;
        }
    }
    out.reverse();
    strip_leading_zeros(out)
}

fn increment(digits: &[u8]) -> Vec<u8> {
    add_magnitude(digits, &[1])
}

fn mul_magnitude(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut sums = vec![0u32; a.len() + b.len()];
    for (i, &x) in a.iter().enumerate().rev() {
        for (j, &y) in b.iter().enumerate().rev() {
            sums[i + j + 1] += u32::from(x) * u32::from(y);
        }
    }
    let mut carry = 0u32;
    let mut out = vec![0u8; sums.len()];
    for k in (0..sums.len()).rev() {
        let total = sums[k] + carry;
        out[k] = u8::try_from(total % 10).unwrap_or(0);
        carry = total / 10;
    }
    strip_leading_zeros(out)
}

/// `divmod(a, b)` for magnitudes with `b` not zero: the quotient and whether
/// a remainder is left.
fn divmod_magnitude(a: &[u8], b: &[u8]) -> (Vec<u8>, bool) {
    let mut rest = vec![0u8];
    let mut quotient = Vec::with_capacity(a.len());
    for &digit in a {
        rest.push(digit);
        rest = strip_leading_zeros(rest);
        let mut count = 0u8;
        while cmp_magnitude(&rest, b) != Ordering::Less {
            rest = sub_magnitude(&rest, b);
            count += 1;
        }
        quotient.push(count);
    }
    (strip_leading_zeros(quotient), !all_zero(&rest))
}

fn zeros(count: i64) -> std::iter::RepeatN<u8> {
    std::iter::repeat_n(0u8, usize::try_from(count).unwrap_or(0))
}

fn all_zero(digits: &[u8]) -> bool {
    digits.iter().all(|&d| d == 0)
}

/// CPython's `_round_half_even(prec)` for a coefficient longer than `prec`:
/// 1 to round up, 0 when the dropped digits are all zero, -1 otherwise.
fn round_half_even(coeff: &[u8], prec: usize) -> i8 {
    let exact_half = coeff[prec] == 5 && all_zero(&coeff[prec + 1..]);
    if exact_half && (prec == 0 || coeff[prec - 1].is_multiple_of(2)) {
        return -1;
    }
    if coeff[prec] >= 5 {
        1
    } else if all_zero(&coeff[prec..]) {
        0
    } else {
        -1
    }
}

/// The exponent digits of a number's text; `None` past 19 significant digits.
fn parse_exponent(sign: i128, digits: &[u8]) -> Option<i128> {
    let significant = &digits[digits
        .iter()
        .position(|&d| d != b'0')
        .unwrap_or(digits.len())..];
    if significant.len() > 19 {
        return None;
    }
    let mut value: i128 = 0;
    for &d in significant {
        value = value * 10 + i128::from(d - b'0');
    }
    Some(sign * value)
}

impl PyDecimal {
    pub(crate) fn zero(neg: bool, exp: i64) -> Self {
        Self {
            neg,
            coeff: vec![0],
            exp,
        }
    }

    /// `Decimal(text)`: Python whitespace stripped at both ends, underscores
    /// dropped, any Unicode decimal digit read as its ASCII digit.
    pub(crate) fn parse(text: &str) -> Parsed {
        let mut ascii = Vec::with_capacity(text.len());
        for c in py_strip(text).chars() {
            if c == '_' {
                continue;
            }
            if c.is_ascii() {
                ascii.push(c as u8);
            } else if let Some(d) = decimal_digit(c) {
                ascii.push(b'0' + d);
            } else {
                return Parsed::Invalid;
            }
        }
        Self::parse_ascii(&ascii)
    }

    fn parse_ascii(text: &[u8]) -> Parsed {
        let (neg, body) = match text.first() {
            Some(b'-') => (true, &text[1..]),
            Some(b'+') => (false, &text[1..]),
            _ => (false, text),
        };
        let lower = body.to_ascii_lowercase();
        if lower == b"inf" || lower == b"infinity" {
            return Parsed::NotFinite;
        }
        if let Some(payload) = lower
            .strip_prefix(b"snan")
            .or_else(|| lower.strip_prefix(b"nan"))
        {
            return if payload.iter().all(u8::is_ascii_digit) {
                Parsed::NotFinite
            } else {
                Parsed::Invalid
            };
        }
        let mut i = 0;
        let int_start = i;
        while i < body.len() && body[i].is_ascii_digit() {
            i += 1;
        }
        let int_digits = &body[int_start..i];
        let mut frac_digits: &[u8] = &[];
        if i < body.len() && body[i] == b'.' {
            i += 1;
            let frac_start = i;
            while i < body.len() && body[i].is_ascii_digit() {
                i += 1;
            }
            frac_digits = &body[frac_start..i];
        }
        if int_digits.is_empty() && frac_digits.is_empty() {
            return Parsed::Invalid;
        }
        let mut exponent: i128 = 0;
        if i < body.len() && (body[i] == b'e' || body[i] == b'E') {
            i += 1;
            let sign = match body.get(i) {
                Some(b'-') => {
                    i += 1;
                    -1
                }
                Some(b'+') => {
                    i += 1;
                    1
                }
                _ => 1,
            };
            let start = i;
            while i < body.len() && body[i].is_ascii_digit() {
                i += 1;
            }
            if start == i {
                return Parsed::Invalid;
            }
            match parse_exponent(sign, &body[start..i]) {
                Some(value) => exponent = value,
                None => return Parsed::Invalid,
            }
        }
        if i != body.len() {
            return Parsed::Invalid;
        }
        let exp = exponent - i128::try_from(frac_digits.len()).unwrap_or(i128::MAX);
        let coeff = strip_leading_zeros(
            int_digits
                .iter()
                .chain(frac_digits)
                .map(|d| d - b'0')
                .collect(),
        );
        let adjusted = exp + i128::try_from(coeff.len()).unwrap_or(i128::MAX) - 1;
        if adjusted > MAX_EMAX || exp < MIN_ETINY {
            return Parsed::Invalid;
        }
        match i64::try_from(exp) {
            Ok(exp) => Parsed::Finite(Self { neg, coeff, exp }),
            Err(_) => Parsed::Invalid,
        }
    }

    /// Whether the value is zero (either sign).
    pub(crate) fn is_zero(&self) -> bool {
        self.coeff == [0]
    }

    /// `self.adjusted()`: the exponent of the most significant digit (zero
    /// counts as one digit).
    pub(crate) fn adjusted(&self) -> i64 {
        self.exp + len_i64(&self.coeff) - 1
    }

    /// Python's comparison: exact, and `-0 == 0`.
    pub(crate) fn compare(&self, other: &Self) -> Ordering {
        match (self.is_zero(), other.is_zero()) {
            (true, true) => return Ordering::Equal,
            (true, false) => {
                return if other.neg {
                    Ordering::Greater
                } else {
                    Ordering::Less
                };
            }
            (false, true) => {
                return if self.neg {
                    Ordering::Less
                } else {
                    Ordering::Greater
                };
            }
            (false, false) => {}
        }
        if self.neg != other.neg {
            return if self.neg {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        let magnitude = self.adjusted().cmp(&other.adjusted()).then_with(|| {
            let len = self.coeff.len().max(other.coeff.len());
            (0..len)
                .map(|k| {
                    let a = self.coeff.get(k).copied().unwrap_or(0);
                    let b = other.coeff.get(k).copied().unwrap_or(0);
                    a.cmp(&b)
                })
                .find(|order| order.is_ne())
                .unwrap_or(Ordering::Equal)
        });
        if self.neg {
            magnitude.reverse()
        } else {
            magnitude
        }
    }

    /// `self < 0`.
    pub(crate) fn is_negative(&self) -> bool {
        self.neg && !self.is_zero()
    }

    /// `self > 0`.
    pub(crate) fn is_positive(&self) -> bool {
        !self.neg && !self.is_zero()
    }

    /// `self == self.to_integral_value()`.
    pub(crate) fn is_integral(&self) -> bool {
        if self.exp >= 0 {
            return true;
        }
        let fraction = usize::try_from(self.exp.unsigned_abs()).unwrap_or(usize::MAX);
        if fraction >= self.coeff.len() {
            return self.is_zero();
        }
        all_zero(&self.coeff[self.coeff.len() - fraction..])
    }

    /// `self + other` in the default context.
    pub(crate) fn add(&self, other: &Self) -> Result<Self, Overflow> {
        let exp = self.exp.min(other.exp);
        if self.is_zero() && other.is_zero() {
            return fix(Self::zero(self.neg && other.neg, exp));
        }
        if self.is_zero() {
            return fix(other.padded_to(exp.max(other.exp - PREC - 1)));
        }
        if other.is_zero() {
            return fix(self.padded_to(exp.max(self.exp - PREC - 1)));
        }
        let (op1, op2) = normalize(self.clone(), other.clone());
        if op1.neg != op2.neg {
            let order = cmp_magnitude(&op1.coeff, &op2.coeff);
            if order == Ordering::Equal {
                return fix(Self::zero(false, exp));
            }
            let (big, small) = if order == Ordering::Less {
                (op2, op1)
            } else {
                (op1, op2)
            };
            return fix(Self {
                neg: big.neg,
                coeff: sub_magnitude(&big.coeff, &small.coeff),
                exp: big.exp,
            });
        }
        fix(Self {
            neg: op1.neg,
            coeff: add_magnitude(&op1.coeff, &op2.coeff),
            exp: op1.exp,
        })
    }

    /// `self - other` in the default context.
    pub(crate) fn sub(&self, other: &Self) -> Result<Self, Overflow> {
        let negated = Self {
            neg: !other.neg,
            ..other.clone()
        };
        self.add(&negated)
    }

    /// `self * other` in the default context.
    pub(crate) fn mul(&self, other: &Self) -> Result<Self, Overflow> {
        let neg = self.neg != other.neg;
        let exp = self.exp.saturating_add(other.exp);
        if self.is_zero() || other.is_zero() {
            return fix(Self::zero(neg, exp));
        }
        fix(Self {
            neg,
            coeff: mul_magnitude(&self.coeff, &other.coeff),
            exp,
        })
    }

    /// `self / other` in the default context, as CPython's `_pydecimal`
    /// divides: 28 digits correctly rounded, an exact quotient as near the
    /// ideal exponent as it goes.
    pub(crate) fn div(&self, other: &Self) -> Result<Self, Overflow> {
        if other.is_zero() {
            return Err(Overflow);
        }
        let neg = self.neg != other.neg;
        let ideal = self.exp.saturating_sub(other.exp);
        if self.is_zero() {
            return fix(Self::zero(neg, ideal));
        }
        let shift = len_i64(&other.coeff) - len_i64(&self.coeff) + PREC + 1;
        let mut exp = ideal.saturating_sub(shift);
        let (mut coeff, rest) = if shift >= 0 {
            let dividend: Vec<u8> = self.coeff.iter().copied().chain(zeros(shift)).collect();
            divmod_magnitude(&dividend, &other.coeff)
        } else {
            let divisor: Vec<u8> = other.coeff.iter().copied().chain(zeros(-shift)).collect();
            divmod_magnitude(&self.coeff, &divisor)
        };
        let last = coeff.last().copied().unwrap_or(0);
        if rest {
            if last == 0 || last == 5 {
                coeff = increment(&coeff);
            }
        } else {
            while exp < ideal && coeff.len() > 1 && coeff.last() == Some(&0) {
                coeff.pop();
                exp += 1;
            }
        }
        fix(Self { neg, coeff, exp })
    }

    /// The number of coefficient digits, as `as_tuple().digits` counts them.
    pub(crate) fn digit_count(&self) -> usize {
        self.coeff.len()
    }

    /// The exponent, as `as_tuple().exponent` gives it.
    pub(crate) const fn exponent(&self) -> i64 {
        self.exp
    }

    /// `self._rescale(exp, ROUND_HALF_EVEN)`: the value on exponent `exp`.
    fn rescale(&self, exp: i64) -> Self {
        if self.is_zero() {
            return Self::zero(self.neg, exp);
        }
        if self.exp >= exp {
            return self.padded_to(exp);
        }
        let mut coeff = self.coeff.clone();
        let mut digits = len_i64(&coeff) + self.exp - exp;
        if digits < 0 {
            coeff = vec![1];
            digits = 0;
        }
        let keep = usize::try_from(digits).unwrap_or(0);
        let changed = round_half_even(&coeff, keep);
        let mut kept = strip_leading_zeros(coeff[..keep].to_vec());
        if changed > 0 {
            kept = increment(&kept);
        }
        Self {
            neg: self.neg,
            coeff: kept,
            exp,
        }
    }

    /// `format(self, f".{places}f")`, or `format(self, "f")` without
    /// `places`: fixed point, rounded half-even as the default context
    /// rounds, a negative zero keeping its sign.
    pub(crate) fn to_fixed(&self, places: Option<u32>) -> String {
        let mut value = match places {
            Some(places) => self.rescale(-i64::from(places)),
            None => self.clone(),
        };
        if value.is_zero() && value.exp > 0 {
            value = value.rescale(0);
        }
        let digits: String = value.coeff.iter().map(|d| char::from(b'0' + d)).collect();
        let len = len_i64(&value.coeff);
        let dot = value.exp + len;
        let (int_part, fraction) = if dot < 0 {
            (
                "0".to_owned(),
                format!("{}{digits}", "0".repeat(usize::try_from(-dot).unwrap_or(0))),
            )
        } else if dot > len {
            (
                format!(
                    "{digits}{}",
                    "0".repeat(usize::try_from(dot - len).unwrap_or(0))
                ),
                String::new(),
            )
        } else {
            let split = usize::try_from(dot).unwrap_or(0);
            let int_part = if split == 0 { "0" } else { &digits[..split] };
            (int_part.to_owned(), digits[split..].to_owned())
        };
        let sign = if value.neg { "-" } else { "" };
        if fraction.is_empty() {
            format!("{sign}{int_part}")
        } else {
            format!("{sign}{int_part}.{fraction}")
        }
    }

    /// `str(int(self))`: the value truncated toward zero.
    pub(crate) fn int_text(&self) -> String {
        let mut digits: Vec<u8> = self.coeff.clone();
        if self.exp >= 0 {
            digits.extend(zeros(self.exp));
        } else {
            let drop = usize::try_from(self.exp.unsigned_abs()).unwrap_or(usize::MAX);
            digits.truncate(digits.len().saturating_sub(drop));
        }
        let digits = strip_leading_zeros(digits);
        let text: String = digits.iter().map(|d| char::from(b'0' + d)).collect();
        if self.neg && digits != [0] {
            format!("-{text}")
        } else {
            text
        }
    }

    /// `self._rescale(exp)` for `exp <= self.exp`: pad the coefficient.
    fn padded_to(&self, exp: i64) -> Self {
        let pad = usize::try_from(self.exp - exp).unwrap_or(0);
        let mut coeff = self.coeff.clone();
        coeff.resize(coeff.len() + pad, 0);
        Self {
            neg: self.neg,
            coeff,
            exp,
        }
    }

    /// Python's `str(Decimal)`.
    pub(crate) fn to_text(&self) -> String {
        let digits: String = self.coeff.iter().map(|d| char::from(b'0' + d)).collect();
        let len = len_i64(&self.coeff);
        let left = self.exp + len;
        let dot = if self.exp <= 0 && left > -6 { left } else { 1 };
        let mut out = String::new();
        if self.neg {
            out.push('-');
        }
        if dot <= 0 {
            out.push_str("0.");
            out.push_str(&"0".repeat(usize::try_from(-dot).unwrap_or(0)));
            out.push_str(&digits);
        } else if dot >= len {
            out.push_str(&digits);
            out.push_str(&"0".repeat(usize::try_from(dot - len).unwrap_or(0)));
        } else {
            let split = usize::try_from(dot).unwrap_or(0);
            out.push_str(&digits[..split]);
            out.push('.');
            out.push_str(&digits[split..]);
        }
        if left != dot {
            out.push_str(&format!("E{:+}", left - dot));
        }
        out
    }

    /// `float(Decimal)`: the nearest double, `inf` past its range.
    pub(crate) fn to_f64(&self) -> f64 {
        let digits: String = self.coeff.iter().map(|d| char::from(b'0' + d)).collect();
        let text = format!("{}{digits}e{}", if self.neg { "-" } else { "" }, self.exp);
        text.parse().unwrap_or(f64::NAN)
    }
}

/// A whole number `int(Decimal)` gives, as its decimal digits (most
/// significant first, no leading zero; zero is `[0]`). The reads build one
/// only for a quantity they have checked is whole and not negative.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PyNat(Vec<u8>);

/// The most digits a [`PyNat`] is built with. Python's `int()` of a longer
/// decimal runs for hours, or raises `MemoryError` past about 10^11 digits.
pub(crate) const NAT_DIGIT_LIMIT: i64 = 10_000_000;

/// The most decimal digits Python's `str()` writes for an int (its default
/// `sys.get_int_max_str_digits()`).
pub(crate) const INT_TEXT_LIMIT: usize = 4300;

impl PyNat {
    pub(crate) fn zero() -> Self {
        Self(vec![0])
    }

    /// `self + other`.
    pub(crate) fn add(&self, other: &Self) -> Self {
        Self(add_magnitude(&self.0, &other.0))
    }

    /// `self - other` for `self >= other`.
    pub(crate) fn sub(&self, other: &Self) -> Self {
        Self(sub_magnitude(&self.0, &other.0))
    }

    /// Exact comparison.
    pub(crate) fn compare(&self, other: &Self) -> Ordering {
        cmp_magnitude(&self.0, &other.0)
    }

    /// The number of decimal digits `str()` writes.
    pub(crate) fn digit_count(&self) -> usize {
        self.0.len()
    }

    /// `str(int)`.
    pub(crate) fn text(&self) -> String {
        self.0.iter().map(|d| char::from(b'0' + d)).collect()
    }
}

impl PyDecimal {
    /// `abs(int(self))`, truncated toward zero; `None` past
    /// [`NAT_DIGIT_LIMIT`] digits.
    pub(crate) fn whole(&self) -> Option<PyNat> {
        let len = len_i64(&self.coeff);
        if self.exp > 0 && len.saturating_add(self.exp) > NAT_DIGIT_LIMIT {
            return None;
        }
        let mut digits = self.coeff.clone();
        if self.exp >= 0 {
            digits.extend(zeros(self.exp));
        } else {
            let drop = usize::try_from(self.exp.unsigned_abs()).unwrap_or(usize::MAX);
            digits.truncate(digits.len().saturating_sub(drop));
        }
        Some(PyNat(strip_leading_zeros(digits)))
    }
}

/// CPython's `_normalize`: line both operands up on one exponent, replacing
/// an operand far below the other's precision by a sticky 1.
fn normalize(op1: PyDecimal, op2: PyDecimal) -> (PyDecimal, PyDecimal) {
    let swap = op1.exp < op2.exp;
    let (mut tmp, mut other) = if swap { (op2, op1) } else { (op1, op2) };
    let tmp_len = len_i64(&tmp.coeff);
    let other_len = len_i64(&other.coeff);
    let exp = tmp.exp + (-1).min(tmp_len - PREC - 2);
    if other_len + other.exp - 1 < exp {
        other.coeff = vec![1];
        other.exp = exp;
    }
    let pad = usize::try_from(tmp.exp - other.exp).unwrap_or(0);
    tmp.coeff.resize(tmp.coeff.len() + pad, 0);
    tmp.exp = other.exp;
    if swap { (other, tmp) } else { (tmp, other) }
}

/// CPython's `Decimal._fix` in the default context (clamp 0).
fn fix(value: PyDecimal) -> Result<PyDecimal, Overflow> {
    if value.is_zero() {
        let exp = value.exp.clamp(ETINY, EMAX);
        return Ok(PyDecimal::zero(value.neg, exp));
    }
    let len = len_i64(&value.coeff);
    let mut exp_min = len + value.exp - PREC;
    if exp_min > ETOP {
        return Err(Overflow);
    }
    if exp_min < ETINY {
        exp_min = ETINY;
    }
    if value.exp >= exp_min {
        return Ok(value);
    }
    let mut coeff = value.coeff;
    let mut digits = len + value.exp - exp_min;
    if digits < 0 {
        coeff = vec![1];
        digits = 0;
    }
    let keep = usize::try_from(digits).unwrap_or(0);
    let changed = round_half_even(&coeff, keep);
    let mut kept = strip_leading_zeros(coeff[..keep].to_vec());
    if changed > 0 {
        kept = increment(&kept);
        if len_i64(&kept) > PREC {
            kept.pop();
            exp_min += 1;
        }
    }
    if exp_min > ETOP {
        return Err(Overflow);
    }
    Ok(PyDecimal {
        neg: value.neg,
        coeff: kept,
        exp: exp_min,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(text: &str) -> PyDecimal {
        match PyDecimal::parse(text) {
            Parsed::Finite(value) => value,
            other => panic!("{text}: {other:?}"),
        }
    }

    #[test]
    fn text_round_trips_like_python() {
        for (text, shown) in [
            ("1E+2", "1E+2"),
            ("00012.3400", "12.3400"),
            ("-0", "-0"),
            ("0.000001", "0.000001"),
            ("0.0000001", "1E-7"),
            ("1_000", "1000"),
            ("\u{0661}\u{0662}", "12"),
            (".5", "0.5"),
            ("1.", "1"),
            ("1e05", "1E+5"),
        ] {
            assert_eq!(dec(text).to_text(), shown, "{text}");
        }
    }

    #[test]
    fn invalid_and_special_text() {
        for text in ["", "_", "..1", "1e", "1 0", "0x10", "1e1000000000000000000"] {
            assert_eq!(PyDecimal::parse(text), Parsed::Invalid, "{text}");
        }
        for text in ["inf", "-Infinity", "nan", "sNaN12"] {
            assert_eq!(PyDecimal::parse(text), Parsed::NotFinite, "{text}");
        }
    }

    #[test]
    fn sums_round_to_28_digits() {
        let sum = |a: &str, b: &str| dec(a).add(&dec(b)).map(|d| d.to_text());
        assert_eq!(sum("1.50", "2.25"), Ok("3.75".to_owned()));
        assert_eq!(
            sum("9999999999999999999999999999", "1"),
            Ok("1.000000000000000000000000000E+28".to_owned())
        );
        assert_eq!(
            sum("1e-50", "1"),
            Ok("1.000000000000000000000000000".to_owned())
        );
        assert_eq!(sum("-0", "-0"), Ok("-0".to_owned()));
        assert_eq!(sum("1e999999", "-1e999999"), Ok("0E+999999".to_owned()));
        assert_eq!(sum("9e999999", "9e999999"), Err(Overflow));
    }

    #[test]
    fn products_and_quotients_round_like_python() {
        let mul = |a: &str, b: &str| dec(a).mul(&dec(b)).map(|d| d.to_text());
        let div = |a: &str, b: &str| dec(a).div(&dec(b)).map(|d| d.to_text());
        assert_eq!(mul("1.5", "2.0"), Ok("3.00".to_owned()));
        assert_eq!(mul("-0", "5"), Ok("-0".to_owned()));
        assert_eq!(mul("1E+2", "3"), Ok("3E+2".to_owned()));
        assert_eq!(
            mul("1234567890123456789", "1234567890123456789"),
            Ok("1.524157875323883675019051999E+36".to_owned())
        );
        assert_eq!(
            div("1", "3"),
            Ok("0.3333333333333333333333333333".to_owned())
        );
        assert_eq!(
            div("2", "3"),
            Ok("0.6666666666666666666666666667".to_owned())
        );
        assert_eq!(div("10", "4"), Ok("2.5".to_owned()));
        assert_eq!(div("100", "4"), Ok("25".to_owned()));
        assert_eq!(div("1.00", "1"), Ok("1.00".to_owned()));
        assert_eq!(div("0", "7"), Ok("0".to_owned()));
        assert_eq!(div("-0.00", "2"), Ok("-0.00".to_owned()));
        assert_eq!(div("1E+5", "1E-3"), Ok("1E+8".to_owned()));
        assert_eq!(div("15307.50", "150"), Ok("102.05".to_owned()));
        assert_eq!(div("1", "0"), Err(Overflow));
    }

    #[test]
    fn fixed_point_and_int_text_like_python() {
        let fixed = |a: &str, places: Option<u32>| dec(a).to_fixed(places);
        assert_eq!(fixed("2.125", Some(2)), "2.12");
        assert_eq!(fixed("2.135", Some(2)), "2.14");
        assert_eq!(fixed("-0.001", Some(2)), "-0.00");
        assert_eq!(fixed("0", Some(2)), "0.00");
        assert_eq!(
            fixed("1E+30", Some(2)),
            "1000000000000000000000000000000.00"
        );
        assert_eq!(fixed("0.5", Some(0)), "0");
        assert_eq!(fixed("1.5", Some(0)), "2");
        assert_eq!(fixed("0.004", Some(2)), "0.00");
        assert_eq!(fixed("0.009", Some(2)), "0.01");
        assert_eq!(fixed("1.50", None), "1.50");
        assert_eq!(fixed("1E+3", None), "1000");
        assert_eq!(fixed("0E+3", None), "0");
        assert_eq!(fixed("-0", None), "-0");
        assert_eq!(fixed("1E-7", None), "0.0000001");
        assert_eq!(dec("1.000E+5").int_text(), "100000");
        assert_eq!(dec("-12.9").int_text(), "-12");
        assert_eq!(dec("-0.5").int_text(), "0");
        assert_eq!(dec("150.000").int_text(), "150");
    }

    #[test]
    fn comparisons_are_exact() {
        assert_eq!(dec("1.0").compare(&dec("1")), Ordering::Equal);
        assert_eq!(dec("-0").compare(&dec("0")), Ordering::Equal);
        assert_eq!(dec("-2").compare(&dec("-1")), Ordering::Less);
        assert!(dec("75.000").is_integral());
        assert!(!dec("7.5").is_integral());
        assert!(dec("7.5E+1").is_integral());
    }
}
