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

use super::black76::Black76;
use super::{OptionKind, RiskFreeRate};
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

/// One strike of a chain for the gamma flip: each side's implied volatility
/// and open interest. The gammas are worked out at every level tried.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FlipStrike {
    /// The strike.
    pub strike: f64,
    /// The call's implied volatility, a decimal per year.
    pub call_iv: f64,
    /// The put's implied volatility, a decimal per year.
    pub put_iv: f64,
    /// The call's open interest.
    pub call_oi: OpenInterest,
    /// The put's open interest.
    pub put_oi: OpenInterest,
}

/// The range of underlying levels [`gamma_flip`] tries.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FlipRange {
    /// The lowest level.
    pub low: f64,
    /// The highest level.
    pub high: f64,
    /// How many levels, evenly spaced, from `low` to `high` (at least 2).
    pub steps: usize,
}

/// Where net gamma exposure changes sign, and the profile it was read from.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GammaFlip {
    /// The underlying level where net gamma exposure is zero, nearest the
    /// level given as now; `None` when it keeps one sign over the range.
    pub level: Option<f64>,
    /// `(level, net gamma exposure)` at each level tried, lowest first.
    pub profile: Vec<(f64, f64)>,
}

/// The gamma flip: the level of the underlying at which the chain's net
/// gamma exposure ([`gamma_exposure`], calls positive and puts negative)
/// would be zero, with every strike's gamma taken from Black-76 at that
/// level, its own IV, `years` to the cut-off and `rate`. Above it dealers
/// are taken to be long gamma, below it short.
///
/// The net exposure is worked out at each level of `range`; where it
/// changes sign between two levels the crossing is found by bisection. With
/// more than one crossing, the one nearest `now` is given. The profile is
/// kept for drawing.
///
/// `None` when any strike's open interest has an unknown unit (or does not
/// fit in units), the lot size is zero, a strike, IV or `years` is not a
/// usable number, or the range is not positive, ordered and at least two
/// levels: the answer would be a guess.
#[must_use]
pub fn gamma_flip(
    chain: &[FlipStrike],
    now: f64,
    years: f64,
    rate: RiskFreeRate,
    lot_size: u64,
    range: FlipRange,
) -> Option<GammaFlip> {
    let FlipRange { low, high, steps } = range;
    let usable = low.is_finite() && high.is_finite() && low > 0.0 && high > low && steps >= 2;
    if !usable || !now.is_finite() || !years.is_finite() {
        return None;
    }
    let net = |level: f64| -> Option<f64> {
        let rows = chain
            .iter()
            .map(|row| {
                let gamma = |kind, iv| {
                    Black76::new(kind, level, row.strike, years, rate)
                        .and_then(|option| option.greeks(iv))
                        .map(|greeks| greeks.gamma)
                        .ok()
                };
                Some(GexStrike {
                    strike: row.strike,
                    call_gamma: gamma(OptionKind::Call, row.call_iv)?,
                    put_gamma: gamma(OptionKind::Put, row.put_iv)?,
                    call_oi: row.call_oi,
                    put_oi: row.put_oi,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        gamma_exposure(&rows, level, lot_size).map(|exposure| exposure.total_net)
    };
    #[allow(clippy::cast_precision_loss)]
    let gap = (high - low) / (steps - 1) as f64;
    #[allow(clippy::cast_precision_loss)]
    let profile = (0..steps)
        .map(|i| {
            let level = if i + 1 == steps {
                high
            } else {
                low + gap * i as f64
            };
            net(level).map(|value| (level, value))
        })
        .collect::<Option<Vec<_>>>()?;
    let mut best: Option<f64> = None;
    for pair in profile.windows(2) {
        let ((mut a, mut fa), (mut b, fb)) = (pair[0], pair[1]);
        if fa == 0.0 {
            best = nearer(best, a, now);
            continue;
        }
        if fa.signum() == fb.signum() || fb == 0.0 {
            continue;
        }
        for _ in 0..80 {
            let mid = 0.5 * (a + b);
            let fm = net(mid)?;
            if fm == 0.0 {
                (a, b) = (mid, mid);
                break;
            }
            if fm.signum() == fa.signum() {
                (a, fa) = (mid, fm);
            } else {
                b = mid;
            }
        }
        best = nearer(best, 0.5 * (a + b), now);
    }
    if let Some(&(level, value)) = profile.last()
        && value == 0.0
    {
        best = nearer(best, level, now);
    }
    // A profile that is zero everywhere (a settled chain) has no flip.
    if profile.iter().all(|&(_, value)| value == 0.0) {
        best = None;
    }
    Some(GammaFlip {
        level: best,
        profile,
    })
}

fn nearer(best: Option<f64>, level: f64, now: f64) -> Option<f64> {
    match best {
        Some(b) if (b - now).abs() <= (level - now).abs() => Some(b),
        _ => Some(level),
    }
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

    /// One strike with one volatility, given in percentage points.
    fn flip_row(strike: f64, call: u64, put: u64, vol_points: f64) -> FlipStrike {
        let vol = vol_points / 100.0;
        FlipStrike {
            strike,
            call_iv: vol,
            put_iv: vol,
            call_oi: oi(call, OiUnit::Contracts),
            put_oi: oi(put, OiUnit::Contracts),
        }
    }

    fn rate(r: f64) -> RiskFreeRate {
        RiskFreeRate::new(r, time::macros::date!(2026 - 12 - 9)).unwrap()
    }

    /// Calls at `k1` with OI `a` and puts at `k2` with OI `b`, one IV `s`
    /// over `t` years: net exposure is zero where `a phi(d1(k1)) = b
    /// phi(d1(k2))`, the same discount and `F s sqrt(t)` cancelling. Writing
    /// `x = ln F`, `v = s sqrt(t)` and `d1(k) = (x - ln k + v^2/2) / v`, that
    /// is `d1(k2)^2 - d1(k1)^2 = 2 ln(b / a)`, which is linear in `x`:
    /// `x = (2 ln(b/a) v^2 / (ln k1 - ln k2) + ln k1 + ln k2 - v^2) / 2`.
    /// Worked out by hand, not from the code under test.
    fn two_strike_flip(k1: f64, a: f64, k2: f64, b: f64, s: f64, t: f64) -> f64 {
        let v2 = s * s * t;
        let x = (2.0 * (b / a).ln() * v2 / (k1.ln() - k2.ln()) + k1.ln() + k2.ln() - v2) / 2.0;
        x.exp()
    }

    #[test]
    fn the_gamma_flip_matches_the_closed_form() {
        let range = FlipRange {
            low: 22_000.0,
            high: 26_000.0,
            steps: 81,
        };
        for (k1, a, k2, b, points, t, r) in [
            (24_200.0, 1_000, 23_800.0, 1_000, 14.0, 7.0 / 365.0, 0.0),
            (24_500.0, 1_500, 23_500.0, 2_500, 12.0, 3.0 / 365.0, 0.0614),
            (24_000.0, 800, 23_700.0, 1_200, 20.0, 20.0 / 365.0, 0.07),
        ] {
            let s = points / 100.0;
            let chain = [
                FlipStrike {
                    put_oi: oi(0, OiUnit::Contracts),
                    ..flip_row(k1, a, 0, points)
                },
                FlipStrike {
                    call_oi: oi(0, OiUnit::Contracts),
                    ..flip_row(k2, 0, b, points)
                },
            ];
            let flip = gamma_flip(&chain, 24_000.0, t, rate(r), 65, range).unwrap();
            #[allow(clippy::cast_precision_loss)]
            let expected = two_strike_flip(k1, a as f64, k2, b as f64, s, t);
            let level = flip.level.unwrap();
            assert!(
                (level - expected).abs() < 1e-6 * expected,
                "{level} against {expected}"
            );
            // Calls above, puts below: short gamma under the flip, long above.
            let below = flip.profile.iter().find(|p| p.0 < level - 50.0).unwrap();
            let above = flip
                .profile
                .iter()
                .rev()
                .find(|p| p.0 > level + 50.0)
                .unwrap();
            assert!(below.1 < 0.0 && above.1 > 0.0, "{below:?} {above:?}");
        }
    }

    #[test]
    fn the_gamma_flip_profile_is_gamma_exposure_at_each_level() {
        let chain = [
            flip_row(23_900.0, 900, 2_100, 15.0),
            flip_row(24_000.0, 1_800, 1_700, 14.0),
            flip_row(24_100.0, 2_400, 600, 14.5),
        ];
        let range = FlipRange {
            low: 23_500.0,
            high: 24_500.0,
            steps: 11,
        };
        let (t, r) = (5.0 / 365.0, rate(0.065));
        let flip = gamma_flip(&chain, 24_020.0, t, r, 75, range).unwrap();
        assert_eq!(flip.profile.len(), 11);
        assert_eq!(flip.profile[0].0, 23_500.0);
        assert_eq!(flip.profile[10].0, 24_500.0);
        let (level, net) = flip.profile[4];
        let rows: Vec<GexStrike> = chain
            .iter()
            .map(|row| {
                let g = |kind| {
                    Black76::new(kind, level, row.strike, t, r)
                        .unwrap()
                        .greeks(row.call_iv)
                        .unwrap()
                        .gamma
                };
                GexStrike {
                    strike: row.strike,
                    call_gamma: g(OptionKind::Call),
                    put_gamma: g(OptionKind::Put),
                    call_oi: row.call_oi,
                    put_oi: row.put_oi,
                }
            })
            .collect();
        assert_eq!(gamma_exposure(&rows, level, 75).unwrap().total_net, net);
    }

    #[test]
    fn the_gamma_flip_is_nothing_when_it_would_be_a_guess() {
        let range = FlipRange {
            low: 23_000.0,
            high: 25_000.0,
            steps: 21,
        };
        let t = 5.0 / 365.0;
        let calls = [flip_row(24_000.0, 1_000, 0, 14.0)];
        // One sign all along: a profile, no level.
        let only_calls = gamma_flip(&calls, 24_000.0, t, rate(0.0), 75, range).unwrap();
        assert_eq!(only_calls.level, None);
        assert!(only_calls.profile.iter().all(|p| p.1 >= 0.0));
        // Settled: no gamma anywhere, no level.
        let settled = gamma_flip(&calls, 24_000.0, 0.0, rate(0.0), 75, range).unwrap();
        assert_eq!(settled.level, None);
        // An unknown unit, no lot size, a bad range or IV: nothing at all.
        let unknown = [FlipStrike {
            put_oi: oi(10, OiUnit::Unknown),
            ..calls[0]
        }];
        assert_eq!(
            gamma_flip(&unknown, 24_000.0, t, rate(0.0), 75, range),
            None
        );
        assert_eq!(gamma_flip(&calls, 24_000.0, t, rate(0.0), 0, range), None);
        for bad in [
            FlipRange { steps: 1, ..range },
            FlipRange { low: 0.0, ..range },
            FlipRange {
                low: 25_000.0,
                high: 23_000.0,
                steps: 5,
            },
        ] {
            assert_eq!(gamma_flip(&calls, 24_000.0, t, rate(0.0), 75, bad), None);
        }
        let negative_iv = [FlipStrike {
            call_iv: -0.1,
            ..calls[0]
        }];
        assert_eq!(
            gamma_flip(&negative_iv, 24_000.0, t, rate(0.0), 75, range),
            None
        );
    }

    #[test]
    fn with_two_flips_the_nearer_one_is_given() {
        // Puts low, calls in the middle, puts high again: two crossings.
        let chain = [
            flip_row(23_000.0, 0, 3_000, 12.0),
            flip_row(24_000.0, 3_000, 0, 12.0),
            flip_row(25_000.0, 0, 3_000, 12.0),
        ];
        let range = FlipRange {
            low: 22_500.0,
            high: 25_500.0,
            steps: 61,
        };
        let t = 10.0 / 365.0;
        let low = gamma_flip(&chain, 23_400.0, t, rate(0.0), 75, range)
            .unwrap()
            .level
            .unwrap();
        let high = gamma_flip(&chain, 24_600.0, t, rate(0.0), 75, range)
            .unwrap()
            .level
            .unwrap();
        assert!(low > 23_000.0 && low < 24_000.0, "{low}");
        assert!(high > 24_000.0 && high < 25_000.0, "{high}");
    }
}
