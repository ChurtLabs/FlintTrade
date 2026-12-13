//! The forward an option is priced on, and where it came from.
//!
//! A forward comes from one of three places, recorded as a [`ForwardSource`]
//! code so the UI can show which was used:
//!
//! - **The future's price** ([`ForwardSource::Future`]). An MCX option is
//!   always priced against its own month's future, so its caller passes that
//!   future's price here.
//! - **Put-call parity on the chain** ([`ForwardSource::PutCallParity`]): the
//!   synthetic future `F = K + (C - P) / D` at the strike where the call and
//!   put prices are closest, as a reference implementation does for its IV and
//!   GEX views.
//! - **Spot and carry** ([`ForwardSource::Carry`]): `F = S exp((r - q) T)`,
//!   with `q` the dividend or carry yield.
//!
//! [`choose`] takes them in that order: a future first, then parity, then
//! carry. With a future or a chain the rate only discounts; only carry grows
//! spot at the rate.

use super::{InputError, RiskFreeRate, check_finite, check_strike, check_underlying};
use crate::codes::codes;

codes! {
    /// Where a forward price came from.
    ForwardSource, "forward source" {
        /// The price of the future expiring with the option.
        Future => "FUTURE",
        /// The synthetic future from put-call parity on the chain.
        PutCallParity => "PUT_CALL_PARITY",
        /// Spot carried forward at the rate less the dividend or carry yield.
        Carry => "CARRY",
    }
}

/// A forward price with its source.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Forward {
    /// The forward price.
    pub price: f64,
    /// Where it came from.
    pub source: ForwardSource,
}

/// One strike's call and put prices from the same chain snapshot.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ParityQuote {
    /// The strike.
    pub strike: f64,
    /// The call's price (as traded, so discounted).
    pub call: f64,
    /// The put's price.
    pub put: f64,
}

/// The forward from a future's price.
///
/// # Errors
///
/// [`InputError::NonPositiveUnderlying`] when the price is not positive.
pub fn from_future(price: f64) -> Result<Forward, InputError> {
    Ok(Forward {
        price: check_underlying(price)?,
        source: ForwardSource::Future,
    })
}

/// The forward `S exp((r - q) T)` from spot, the rate, the dividend or carry
/// yield `q` and years to expiry. Settled options (zero or negative time)
/// get spot.
///
/// # Errors
///
/// [`InputError`] when spot is not positive or another input is not finite.
pub fn from_carry(
    spot: f64,
    rate: RiskFreeRate,
    carry_yield: f64,
    years: f64,
) -> Result<Forward, InputError> {
    let spot = check_underlying(spot)?;
    let rate = rate.rate();
    let (carry_yield, years) = (check_finite(carry_yield)?, check_finite(years)?);
    let price = if years > 0.0 {
        spot * ((rate - carry_yield) * years).exp()
    } else {
        spot
    };
    Ok(Forward {
        price: check_underlying(price)?,
        source: ForwardSource::Carry,
    })
}

/// The synthetic future from put-call parity, `F = K + (C - P) exp(r T)`, at
/// the strike whose call and put prices are closest. The rate only undoes the
/// discount on `C - P`. Quotes with a missing
/// (zero or negative) or non-finite price are skipped. `None` when no strike
/// has both prices, or the result is not a positive number.
#[must_use]
pub fn from_put_call_parity(
    quotes: &[ParityQuote],
    rate: RiskFreeRate,
    years: f64,
) -> Option<Forward> {
    let growth = if years > 0.0 {
        (rate.rate() * years).exp()
    } else {
        1.0
    };
    if !growth.is_finite() {
        return None;
    }
    let usable = |q: &&ParityQuote| {
        check_strike(q.strike).is_ok()
            && q.call.is_finite()
            && q.put.is_finite()
            && q.call > 0.0
            && q.put > 0.0
    };
    let best = quotes
        .iter()
        .filter(usable)
        .min_by(|a, b| (a.call - a.put).abs().total_cmp(&(b.call - b.put).abs()))?;
    let price = best.strike + (best.call - best.put) * growth;
    check_underlying(price).ok().map(|price| Forward {
        price,
        source: ForwardSource::PutCallParity,
    })
}

/// The forward from the best source available: the future's price when
/// given, else put-call parity on `quotes`, else spot carried forward.
/// `None` when no source gives a positive price.
#[must_use]
pub fn choose(
    future: Option<f64>,
    quotes: &[ParityQuote],
    spot: Option<f64>,
    rate: RiskFreeRate,
    carry_yield: f64,
    years: f64,
) -> Option<Forward> {
    future
        .and_then(|price| from_future(price).ok())
        .or_else(|| from_put_call_parity(quotes, rate, years))
        .or_else(|| spot.and_then(|spot| from_carry(spot, rate, carry_yield, years).ok()))
}

#[cfg(test)]
mod tests {
    use super::super::OptionKind;
    use super::super::black76::Black76;
    use super::*;
    use crate::options::rate::at;

    #[test]
    fn parity_recovers_the_forward_used_to_price_the_chain() {
        let (forward, rate, years) = (24_123.5, 0.065, 9.0 / 365.0);
        let quotes: Vec<ParityQuote> = (0..9)
            .map(|i| {
                let strike = 23_800.0 + 100.0 * f64::from(i);
                let price = |kind| {
                    Black76::new(kind, forward, strike, years, at(rate))
                        .unwrap()
                        .price(0.13)
                        .unwrap()
                };
                ParityQuote {
                    strike,
                    call: price(OptionKind::Call),
                    put: price(OptionKind::Put),
                }
            })
            .collect();
        let got = from_put_call_parity(&quotes, at(rate), years).unwrap();
        assert_eq!(got.source, ForwardSource::PutCallParity);
        assert!((got.price - forward).abs() < 1e-8);
    }

    #[test]
    fn skips_strikes_without_both_prices() {
        let quotes = [
            ParityQuote {
                strike: 100.0,
                call: 0.0,
                put: 0.0,
            },
            ParityQuote {
                strike: 110.0,
                call: 3.0,
                put: 5.0,
            },
        ];
        let got = from_put_call_parity(&quotes, at(0.0), 0.1).unwrap();
        assert!((got.price - 108.0).abs() < 1e-12);
        assert_eq!(from_put_call_parity(&quotes[..1], at(0.0), 0.1), None);
    }

    #[test]
    fn carry() {
        let f = from_carry(100.0, at(0.07), 0.02, 0.5).unwrap();
        assert!((f.price - 100.0 * 0.025_f64.exp()).abs() < 1e-12);
        assert_eq!(f.source, ForwardSource::Carry);
        assert_eq!(from_carry(100.0, at(0.07), 0.0, 0.0).unwrap().price, 100.0);
        assert_eq!(
            from_carry(-1.0, at(0.07), 0.0, 1.0),
            Err(InputError::NonPositiveUnderlying)
        );
    }

    #[test]
    fn choose_prefers_the_future_then_parity_then_carry() {
        let quotes = [ParityQuote {
            strike: 100.0,
            call: 4.0,
            put: 3.0,
        }];
        let pick = |future| choose(future, &quotes, Some(99.0), at(0.0), 0.0, 0.1).unwrap();
        assert_eq!(pick(Some(101.5)).source, ForwardSource::Future);
        assert_eq!(pick(None).source, ForwardSource::PutCallParity);
        let carry = choose(Some(f64::NAN), &[], Some(99.0), at(0.0), 0.0, 0.1).unwrap();
        assert_eq!(carry.source, ForwardSource::Carry);
        assert_eq!(choose(None, &[], None, at(0.0), 0.0, 0.1), None);
    }
}
