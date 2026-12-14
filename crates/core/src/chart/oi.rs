//! The open-interest overlay: the OI profile the chart reads and the bar it
//! draws from it.
//!
//! The OI profile route answers more than the overlay reads (butterfly,
//! per-strike change arrays, futures candles); [`OiProfile`] is the part the
//! chart's overlay contract names, and other keys are ignored. The overlay
//! draws one histogram bar at the latest candle from the chain-wide call and
//! put totals ([`overlay_bar`]) and a dashed line at the max-pain strike.

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde::{Deserialize, Serialize};

use crate::contract::{ContractError, Fault, price, price_nullable, price_opt};

/// One strike of the OI profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OiStrike {
    /// Strike price.
    #[serde(with = "price")]
    pub strike: Decimal,
    /// Call open interest.
    #[serde(with = "price")]
    pub ce_oi: Decimal,
    /// Put open interest.
    #[serde(with = "price")]
    pub pe_oi: Decimal,
    /// Change in call OI since the previous snapshot: absent when the route
    /// has no previous snapshot, `null` when it has none for this strike.
    #[serde(
        default,
        with = "price_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub ce_oi_change: Option<Option<Decimal>>,
    /// Change in put OI, as for [`Self::ce_oi_change`].
    #[serde(
        default,
        with = "price_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub pe_oi_change: Option<Option<Decimal>>,
}

/// The OI profile, as the chart's overlay reads it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OiProfile {
    /// Underlying symbol.
    pub underlying: String,
    /// Expiry, as the route was asked for it.
    pub expiry: String,
    /// Spot price.
    #[serde(with = "price")]
    pub spot_price: Decimal,
    /// At-the-money strike.
    #[serde(with = "price")]
    pub atm_strike: Decimal,
    /// Max-pain strike; `null` when max pain cannot be worked out (no OI, no
    /// lot size, or OI in units the route cannot tell).
    #[serde(with = "price_opt")]
    pub max_pain_strike: Option<Decimal>,
    /// Strikes, nearest the money when the request windowed them.
    pub strikes: Vec<OiStrike>,
    /// Call OI over the whole chain.
    #[serde(with = "price")]
    pub total_ce_oi: Decimal,
    /// Put OI over the whole chain.
    #[serde(with = "price")]
    pub total_pe_oi: Decimal,
    /// Put-call ratio over the whole chain; `null` when there is no call OI.
    pub pcr: Option<f64>,
}

/// Which side the chain leans to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OiLean {
    /// Call OI at least as large as put OI (resistance above).
    #[serde(rename = "call_heavy")]
    CallHeavy,
    /// Put OI larger (support below).
    #[serde(rename = "put_heavy")]
    PutHeavy,
}

impl OiLean {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::CallHeavy => "call_heavy",
            Self::PutHeavy => "put_heavy",
        }
    }
}

/// The overlay's one histogram bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayBar {
    /// The latest candle's time, in Unix seconds.
    pub time: i64,
    /// `|call - put| / max(call, put)`, as a percentage.
    pub value: f64,
    /// Which side leans.
    pub lean: OiLean,
}

/// The overlay bar for the chain-wide totals, or `None` when both are zero
/// or less.
#[must_use]
pub fn overlay_bar(time: i64, total_ce_oi: Decimal, total_pe_oi: Decimal) -> Option<OverlayBar> {
    let largest = total_ce_oi.max(total_pe_oi);
    if largest <= Decimal::ZERO {
        return None;
    }
    let net = total_ce_oi - total_pe_oi;
    let value = (net / largest).abs().to_f64()? * 100.0;
    Some(OverlayBar {
        time,
        value,
        lean: if net >= Decimal::ZERO {
            OiLean::CallHeavy
        } else {
            OiLean::PutHeavy
        },
    })
}

impl OiProfile {
    /// Checks totals and strikes are not negative and the put-call ratio is
    /// finite.
    ///
    /// # Errors
    ///
    /// [`Fault::NumberOutOfRange`] with the field.
    pub fn validate(&self) -> Result<(), ContractError> {
        let negative = |value: Decimal| value < Decimal::ZERO;
        if negative(self.total_ce_oi) || negative(self.total_pe_oi) {
            return Err(ContractError::new(Fault::NumberOutOfRange, "total_oi"));
        }
        if self.pcr.is_some_and(|pcr| !pcr.is_finite() || pcr < 0.0) {
            return Err(ContractError::new(Fault::NumberOutOfRange, "pcr"));
        }
        for (index, strike) in self.strikes.iter().enumerate() {
            if strike.strike <= Decimal::ZERO || negative(strike.ce_oi) || negative(strike.pe_oi) {
                return Err(ContractError::new(
                    Fault::NumberOutOfRange,
                    format!("strikes[{index}]"),
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{parse, to_json};

    #[test]
    fn change_fields_keep_absent_null_and_number_apart() {
        for text in [
            r#"{"strike":24000,"ce_oi":50000,"pe_oi":48000}"#,
            r#"{"strike":24000,"ce_oi":50000,"pe_oi":48000,"ce_oi_change":null,"pe_oi_change":null}"#,
            r#"{"strike":24000,"ce_oi":50000,"pe_oi":48000,"ce_oi_change":-1200,"pe_oi_change":300}"#,
        ] {
            let strike: OiStrike = parse(text).unwrap();
            assert_eq!(to_json(&strike), text);
        }
    }

    #[test]
    fn max_pain_may_be_null_but_must_be_present() {
        let text = r#"{"underlying":"NIFTY","expiry":"26DEC2026","spot_price":24000,"atm_strike":24000,"max_pain_strike":null,"strikes":[],"total_ce_oi":0,"total_pe_oi":0,"pcr":null}"#;
        let profile: OiProfile = parse(text).unwrap();
        assert_eq!(profile.max_pain_strike, None);
        assert_eq!(to_json(&profile), text);
        let missing = text.replace(r#""max_pain_strike":null,"#, "");
        assert!(parse::<OiProfile>(&missing).is_err());
    }

    #[test]
    fn the_overlay_bar_leans_to_the_larger_side() {
        let bar = overlay_bar(5, Decimal::from(10), Decimal::from(4)).unwrap();
        assert!((bar.value - 60.0).abs() < 1e-12);
        assert_eq!(bar.lean, OiLean::CallHeavy);
        let bar = overlay_bar(5, Decimal::from(4), Decimal::from(10)).unwrap();
        assert_eq!(bar.lean, OiLean::PutHeavy);
        assert!(overlay_bar(5, Decimal::ZERO, Decimal::ZERO).is_none());
    }
}
