//! Open interest with its unit, and the measures built on it.
//!
//! Feeds report open interest either in contracts (lots) or in units of the
//! underlying (shares, or an MCX contract's quantity), and some do not say
//! which. Today's GEX and max-pain code multiplies open interest by the lot
//! size, which double-counts when the feed already sent units. Here the unit
//! travels with the number, and an unknown unit converts to nothing rather
//! than to a guess: [`gamma_exposure`] and [`max_pain`] answer `None` when any
//! strike's unit is unknown. Each broker feed's unit is
//! [`crate::brokers::oi_unit`].

use rust_decimal::Decimal;

use crate::codes::codes;

codes! {
    /// The unit an open-interest figure is in.
    OiUnit, "open interest unit" {
        /// Contracts, also called lots.
        Contracts => "CONTRACTS",
        /// Units of the underlying: shares, or the commodity quantity.
        Units => "UNITS",
        /// The feed did not say.
        Unknown => "UNKNOWN",
    }
}

/// An open-interest figure and its unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OpenInterest {
    /// The figure as the feed sent it.
    pub value: u64,
    /// Its unit.
    pub unit: OiUnit,
}

impl OpenInterest {
    /// Open interest in contracts for a lot size of `lot_size` units.
    ///
    /// `None` when the unit is unknown or the lot size is zero. A unit figure
    /// that is not a whole number of lots (a lot size changed while the
    /// contract was open) gives the exact fraction.
    #[must_use]
    pub fn in_contracts(self, lot_size: u64) -> Option<Decimal> {
        if lot_size == 0 {
            return None;
        }
        match self.unit {
            OiUnit::Contracts => Some(Decimal::from(self.value)),
            OiUnit::Units => Decimal::from(self.value).checked_div(Decimal::from(lot_size)),
            OiUnit::Unknown => None,
        }
    }

    /// Open interest in units of the underlying for a lot size of `lot_size`.
    ///
    /// `None` when the unit is unknown, the lot size is zero, or the product
    /// overflows.
    #[must_use]
    pub fn in_units(self, lot_size: u64) -> Option<u64> {
        if lot_size == 0 {
            return None;
        }
        match self.unit {
            OiUnit::Contracts => self.value.checked_mul(lot_size),
            OiUnit::Units => Some(self.value),
            OiUnit::Unknown => None,
        }
    }
}

/// One strike of a chain for gamma exposure: each side's gamma per unit of
/// the underlying and its open interest.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GexStrike {
    /// The strike.
    pub strike: f64,
    /// The call's gamma per unit.
    pub call_gamma: f64,
    /// The put's gamma per unit.
    pub put_gamma: f64,
    /// The call's open interest.
    pub call_oi: OpenInterest,
    /// The put's open interest.
    pub put_oi: OpenInterest,
}

/// One strike's gamma exposure: calls positive, puts negative.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GexLine {
    /// The strike.
    pub strike: f64,
    /// `gamma x open interest in units x spot^2 / 100` for the calls.
    pub call: f64,
    /// The same for the puts, negated.
    pub put: f64,
    /// `call + put`.
    pub net: f64,
}

/// Gamma exposure over a chain.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GammaExposure {
    /// Each strike, in the chain's order.
    pub strikes: Vec<GexLine>,
    /// The calls' sum.
    pub total_call: f64,
    /// The puts' sum (zero or negative).
    pub total_put: f64,
    /// The net sum: positive when dealers are taken to be long gamma.
    pub total_net: f64,
}

/// Gamma exposure per strike, `gamma x OI in units x spot^2 / 100`, with
/// calls positive and puts negative, as today's screener defines it.
///
/// `None` when any strike's open interest has an unknown unit (or does not
/// fit in units), the lot size is zero, or spot or a gamma is not a usable
/// number: the answer would be a guess.
#[must_use]
pub fn gamma_exposure(chain: &[GexStrike], spot: f64, lot_size: u64) -> Option<GammaExposure> {
    if !(spot.is_finite() && spot > 0.0) {
        return None;
    }
    let scale = spot * spot / 100.0;
    let mut exposure = GammaExposure {
        strikes: Vec::with_capacity(chain.len()),
        total_call: 0.0,
        total_put: 0.0,
        total_net: 0.0,
    };
    for row in chain {
        if !(row.call_gamma.is_finite() && row.put_gamma.is_finite()) {
            return None;
        }
        let call_units = units_f64(row.call_oi, lot_size)?;
        let put_units = units_f64(row.put_oi, lot_size)?;
        let call = row.call_gamma * call_units * scale;
        let put = -(row.put_gamma * put_units * scale);
        exposure.total_call += call;
        exposure.total_put += put;
        exposure.strikes.push(GexLine {
            strike: row.strike,
            call,
            put,
            net: call + put,
        });
    }
    exposure.total_net = exposure.total_call + exposure.total_put;
    Some(exposure)
}

/// One strike of a chain for max pain.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PainStrike {
    /// The strike.
    pub strike: f64,
    /// The call's open interest.
    pub call_oi: OpenInterest,
    /// The put's open interest.
    pub put_oi: OpenInterest,
}

/// The max-pain strike and what option writers would pay out at each strike.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MaxPain {
    /// The strike at which writers pay out least.
    pub strike: f64,
    /// The payout there, in price units times units of the underlying.
    pub payout: f64,
    /// `(strike, payout)` at each strike, in the chain's order.
    pub payouts: Vec<(f64, f64)>,
}

/// The strike where the intrinsic value owed to all option holders at expiry
/// is least, trying each listed strike as the settlement price. On a tie the
/// first such strike in the chain wins, as today's screener does.
///
/// `None` when any strike's open interest has an unknown unit (or does not
/// fit in units), the lot size is zero, a strike is not a positive number, or
/// the chain holds no open interest.
#[must_use]
pub fn max_pain(chain: &[PainStrike], lot_size: u64) -> Option<MaxPain> {
    let rows = chain
        .iter()
        .map(|row| {
            if !(row.strike.is_finite() && row.strike > 0.0) {
                return None;
            }
            Some((
                row.strike,
                units_f64(row.call_oi, lot_size)?,
                units_f64(row.put_oi, lot_size)?,
            ))
        })
        .collect::<Option<Vec<_>>>()?;
    if rows.iter().all(|&(_, call, put)| call + put <= 0.0) {
        return None;
    }
    let payouts: Vec<(f64, f64)> = rows
        .iter()
        .map(|&(settle, _, _)| {
            let owed = rows
                .iter()
                .map(|&(strike, call, put)| {
                    (settle - strike).max(0.0) * call + (strike - settle).max(0.0) * put
                })
                .sum::<f64>();
            (settle, owed)
        })
        .collect();
    let (strike, payout) = payouts
        .iter()
        .copied()
        .reduce(|best, next| if next.1 < best.1 { next } else { best })?;
    Some(MaxPain {
        strike,
        payout,
        payouts,
    })
}

#[allow(clippy::cast_precision_loss)]
fn units_f64(oi: OpenInterest, lot_size: u64) -> Option<f64> {
    oi.in_units(lot_size).map(|units| units as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_only_when_the_unit_is_known() {
        let lots = OpenInterest {
            value: 1_200,
            unit: OiUnit::Contracts,
        };
        assert_eq!(lots.in_units(65), Some(78_000));
        assert_eq!(lots.in_contracts(65), Some(Decimal::from(1_200)));
        let units = OpenInterest {
            value: 78_000,
            unit: OiUnit::Units,
        };
        assert_eq!(units.in_contracts(65), Some(Decimal::from(1_200)));
        assert_eq!(units.in_units(65), Some(78_000));
        let unknown = OpenInterest {
            value: 78_000,
            unit: OiUnit::Unknown,
        };
        assert_eq!(unknown.in_contracts(65), None);
        assert_eq!(unknown.in_units(65), None);
        assert_eq!(lots.in_units(0), None);
    }

    #[test]
    fn odd_units_after_a_lot_size_change_stay_exact() {
        let units = OpenInterest {
            value: 100,
            unit: OiUnit::Units,
        };
        let lots = units.in_contracts(75).unwrap();
        assert_eq!(lots, Decimal::from(100) / Decimal::from(75));
        assert!(lots > Decimal::new(1_333, 3) && lots < Decimal::new(1_334, 3));
    }

    fn oi(value: u64, unit: OiUnit) -> OpenInterest {
        OpenInterest { value, unit }
    }

    #[test]
    fn gamma_exposure_counts_units_once() {
        let contracts = [GexStrike {
            strike: 24_000.0,
            call_gamma: 0.0002,
            put_gamma: 0.0003,
            call_oi: oi(1_000, OiUnit::Contracts),
            put_oi: oi(2_000, OiUnit::Contracts),
        }];
        let units = [GexStrike {
            call_oi: oi(65_000, OiUnit::Units),
            put_oi: oi(130_000, OiUnit::Units),
            ..contracts[0]
        }];
        let a = gamma_exposure(&contracts, 24_000.0, 65).unwrap();
        let b = gamma_exposure(&units, 24_000.0, 65).unwrap();
        assert_eq!(a, b);
        let scale = 24_000.0_f64 * 24_000.0 / 100.0;
        assert!((a.total_call - 0.0002 * 65_000.0 * scale).abs() < 1e-6);
        assert!((a.total_put + 0.0003 * 130_000.0 * scale).abs() < 1e-6);
        assert_eq!(a.total_net, a.total_call + a.total_put);
        assert_eq!(a.strikes[0].net, a.total_net);
    }

    #[test]
    fn gamma_exposure_refuses_an_unknown_unit() {
        let row = GexStrike {
            strike: 24_000.0,
            call_gamma: 0.0002,
            put_gamma: 0.0003,
            call_oi: oi(1_000, OiUnit::Contracts),
            put_oi: oi(2_000, OiUnit::Unknown),
        };
        assert_eq!(gamma_exposure(&[row], 24_000.0, 65), None);
        let known = GexStrike {
            put_oi: oi(2_000, OiUnit::Contracts),
            ..row
        };
        assert_eq!(gamma_exposure(&[known], 24_000.0, 0), None);
        assert_eq!(gamma_exposure(&[known], 0.0, 65), None);
        assert_eq!(gamma_exposure(&[], 24_000.0, 65).unwrap().total_net, 0.0);
    }

    #[test]
    fn max_pain_is_where_writers_pay_least() {
        let row = |strike, call, put| PainStrike {
            strike,
            call_oi: oi(call, OiUnit::Contracts),
            put_oi: oi(put, OiUnit::Contracts),
        };
        let chain = [
            row(23_900.0, 100, 900),
            row(24_000.0, 500, 500),
            row(24_100.0, 900, 100),
        ];
        let pain = max_pain(&chain, 65).unwrap();
        assert_eq!(pain.strike, 24_000.0);
        // At 24,000: calls at 23,900 owe 100 x 100 lots, puts at 24,100 owe
        // 100 x 100 lots, each of 65 units.
        assert_eq!(pain.payout, 2.0 * 100.0 * 100.0 * 65.0);
        assert_eq!(pain.payouts.len(), 3);
        let unknown = [PainStrike {
            put_oi: oi(500, OiUnit::Unknown),
            ..chain[1]
        }];
        assert_eq!(max_pain(&unknown, 65), None);
        assert_eq!(max_pain(&[row(24_000.0, 0, 0)], 65), None);
        assert_eq!(max_pain(&chain, 0), None);
    }
}
