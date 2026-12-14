//! Exact payoff analysis for a multi-leg position.
//!
//! At expiry a position's profit and loss is piecewise linear in the
//! underlying's price, with kinks only at the option strikes, so everything
//! here is worked out exactly from the legs rather than read off a sampled
//! curve:
//!
//! - [`pnl_at_expiry`]: profit or loss at any price.
//! - [`summary`]: maximum profit and maximum loss, either of which may be
//!   [`Extreme::Unbounded`], and the breakevens.
//! - [`probability_of_profit`]: the chance the position ends with a profit
//!   when the price at expiry is lognormal around the forward with the given
//!   implied volatility: `ln S_T ~ N(ln F - s^2 / 2, s^2)`, `s = sigma sqrt(T)`.
//!
//! Before expiry, [`value_before_expiry`] and [`position_greeks`] price each
//! leg with Black-76 on a forward, or with Black–Scholes on spot for parity
//! with today's spot-based callers.
//!
//! Money is in the underlying's price units times quantity (rupees for an
//! index option), as `f64`. A leg's quantity is in units (lots times lot
//! size), so Greeks summed here are per position, not per unit.

use super::black_scholes::BlackScholes;
use super::black76::Black76;
use super::normal::cdf;
use super::{
    Greeks, InputError, OptionKind, RiskFreeRate, Valuation, check_finite, check_strike,
    check_underlying, check_volatility,
};
use crate::codes::{Side, codes};

codes! {
    /// What a leg is.
    LegKind, "leg kind" {
        /// A call option.
        Call => "CE",
        /// A put option.
        Put => "PE",
        /// A future (linear in the underlying).
        Future => "FUT",
    }
}

impl LegKind {
    /// The option kind, or `None` for a future.
    #[must_use]
    pub const fn option_kind(self) -> Option<OptionKind> {
        match self {
            Self::Call => Some(OptionKind::Call),
            Self::Put => Some(OptionKind::Put),
            Self::Future => None,
        }
    }
}

/// One leg of a position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Leg {
    kind: LegKind,
    side: Side,
    quantity: u64,
    strike: f64,
    entry_price: f64,
}

impl Leg {
    /// A leg of `quantity` units (lots times lot size) bought or sold at
    /// `entry_price` per unit: the premium for an option, the traded price
    /// for a future. `strike` is ignored for a future.
    ///
    /// # Errors
    ///
    /// [`InputError`] for a zero quantity, an option strike that is not
    /// positive, or an entry price that is negative or not a number.
    pub fn new(
        kind: LegKind,
        side: Side,
        quantity: u64,
        strike: f64,
        entry_price: f64,
    ) -> Result<Self, InputError> {
        if quantity == 0 {
            return Err(InputError::ZeroQuantity);
        }
        let strike = match kind {
            LegKind::Future => 0.0,
            LegKind::Call | LegKind::Put => check_strike(strike)?,
        };
        if !(entry_price.is_finite() && entry_price >= 0.0) {
            return Err(InputError::InvalidPrice);
        }
        Ok(Self {
            kind,
            side,
            quantity,
            strike,
            entry_price,
        })
    }

    /// Call, put or future.
    #[must_use]
    pub const fn kind(&self) -> LegKind {
        self.kind
    }

    /// Bought or sold.
    #[must_use]
    pub const fn side(&self) -> Side {
        self.side
    }

    /// Units.
    #[must_use]
    pub const fn quantity(&self) -> u64 {
        self.quantity
    }

    /// The strike (0 for a future).
    #[must_use]
    pub const fn strike(&self) -> f64 {
        self.strike
    }

    /// The entry price per unit.
    #[must_use]
    pub const fn entry_price(&self) -> f64 {
        self.entry_price
    }

    /// Quantity with the side's sign, exactly.
    fn signed_quantity(&self) -> i128 {
        i128::from(self.side.sign()) * i128::from(self.quantity)
    }

    #[allow(clippy::cast_precision_loss)]
    fn signed_quantity_f64(&self) -> f64 {
        self.signed_quantity() as f64
    }

    /// Value of one unit at expiry with the underlying at `price`.
    fn value_at_expiry(&self, price: f64) -> f64 {
        match self.kind {
            LegKind::Call => (price - self.strike).max(0.0),
            LegKind::Put => (self.strike - price).max(0.0),
            LegKind::Future => price,
        }
    }

    /// The leg's slope in the underlying just above `price` (in units).
    fn slope_above(&self, price: f64) -> i128 {
        let unit = match self.kind {
            LegKind::Call => i128::from(price >= self.strike),
            LegKind::Put => -i128::from(price < self.strike),
            LegKind::Future => 1,
        };
        unit * self.signed_quantity()
    }
}

/// Profit or loss of the position at expiry with the underlying at `price`.
#[must_use]
pub fn pnl_at_expiry(legs: &[Leg], price: f64) -> f64 {
    legs.iter()
        .map(|leg| leg.signed_quantity_f64() * (leg.value_at_expiry(price) - leg.entry_price))
        .sum()
}

/// The most a position can make or lose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Extreme {
    /// A finite amount of profit or loss (signed: a loss is negative).
    Finite(f64),
    /// No limit as the underlying rises.
    Unbounded,
}

impl Extreme {
    /// `FINITE` or `UNBOUNDED`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Finite(_) => "FINITE",
            Self::Unbounded => "UNBOUNDED",
        }
    }

    /// The amount, or `None` when unbounded.
    #[must_use]
    pub const fn amount(self) -> Option<f64> {
        match self {
            Self::Finite(value) => Some(value),
            Self::Unbounded => None,
        }
    }
}

/// Maximum profit and loss, breakevens and net premium of a position.
#[derive(Debug, Clone, PartialEq)]
pub struct PayoffSummary {
    /// The highest profit or loss at expiry over every price from 0 up.
    pub max_profit: Extreme,
    /// The lowest profit or loss at expiry (negative for a loss).
    pub max_loss: Extreme,
    /// Prices where profit or loss at expiry is zero next to a price where it
    /// is not, in ascending order.
    pub breakevens: Vec<f64>,
    /// Premium received less premium paid over the option legs (positive for
    /// a credit).
    pub net_premium: f64,
}

/// The kinks of the payoff: 0 and every option strike, ascending, unique.
fn kinks(legs: &[Leg]) -> Vec<f64> {
    let mut points: Vec<f64> = std::iter::once(0.0)
        .chain(
            legs.iter()
                .filter(|leg| leg.kind != LegKind::Future)
                .map(|leg| leg.strike),
        )
        .collect();
    points.sort_by(f64::total_cmp);
    points.dedup();
    points
}

fn slope_above(legs: &[Leg], price: f64) -> i128 {
    legs.iter().map(|leg| leg.slope_above(price)).sum()
}

/// Profit or loss below this size is rounding, not money: a billionth of the
/// position's notional.
#[allow(clippy::cast_precision_loss)]
fn zero_tolerance(legs: &[Leg]) -> f64 {
    let notional: f64 = legs
        .iter()
        .map(|leg| leg.quantity as f64 * (leg.strike + leg.entry_price))
        .sum();
    1e-9 * notional.max(1.0)
}

/// One linear piece of the payoff, from `start` to `end` (`None` for no end).
struct Segment {
    start: f64,
    end: Option<f64>,
    value: f64,
    slope: i128,
}

fn segments(legs: &[Leg]) -> Vec<Segment> {
    let points = kinks(legs);
    points
        .iter()
        .enumerate()
        .map(|(i, &start)| Segment {
            start,
            end: points.get(i + 1).copied(),
            value: pnl_at_expiry(legs, start),
            slope: slope_above(legs, start),
        })
        .collect()
}

/// Maximum profit and loss, breakevens and net premium, exactly.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn summary(legs: &[Leg]) -> PayoffSummary {
    let pieces = segments(legs);
    let values: Vec<f64> = pieces.iter().map(|piece| piece.value).collect();
    let last_slope = pieces.last().map_or(0, |piece| piece.slope);
    let highest = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let lowest = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max_profit = if last_slope > 0 {
        Extreme::Unbounded
    } else {
        Extreme::Finite(highest)
    };
    let max_loss = if last_slope < 0 {
        Extreme::Unbounded
    } else {
        Extreme::Finite(lowest)
    };

    let mut breakevens: Vec<f64> = Vec::new();
    for piece in &pieces {
        if piece.slope == 0 {
            // A flat piece crosses zero nowhere; if it is zero throughout, its
            // ends are found by the sloped pieces next to it.
            continue;
        }
        let root = piece.start - piece.value / piece.slope as f64;
        let room = 1e-12 * piece.end.unwrap_or(piece.start).max(1.0);
        let inside = root >= piece.start - room && piece.end.is_none_or(|end| root <= end + room);
        if inside {
            let root = piece.end.map_or(root, |end| root.min(end)).max(piece.start);
            breakevens.push(root);
        }
    }
    breakevens.sort_by(f64::total_cmp);
    breakevens.dedup_by(|a, b| (*a - *b).abs() <= 1e-9 * b.abs().max(1.0));

    let net_premium = legs
        .iter()
        .filter(|leg| leg.kind != LegKind::Future)
        .map(|leg| -leg.signed_quantity_f64() * leg.entry_price)
        .sum();

    PayoffSummary {
        max_profit,
        max_loss,
        breakevens,
        net_premium,
    }
}

/// The probability that the position makes a profit (strictly more than 0)
/// at expiry, when the underlying's price at expiry is lognormal around
/// `forward` with volatility `volatility` over `years`.
///
/// With no time or no volatility the price at expiry is the forward, so the
/// answer is 1 or 0. A position with no legs has probability 0.
///
/// # Errors
///
/// [`InputError`] for a forward that is not positive, a negative or
/// non-finite volatility, or a non-finite time.
pub fn probability_of_profit(
    legs: &[Leg],
    forward: f64,
    volatility: f64,
    years: f64,
) -> Result<f64, InputError> {
    let forward = check_underlying(forward)?;
    let volatility = check_volatility(volatility)?;
    let years = check_finite(years)?;
    let tolerance = zero_tolerance(legs);
    let total = if years > 0.0 {
        volatility * years.sqrt()
    } else {
        0.0
    };
    if total <= 0.0 {
        let pnl = pnl_at_expiry(legs, forward);
        return Ok(if pnl > tolerance { 1.0 } else { 0.0 });
    }

    // P(S_T <= x) for the lognormal around the forward.
    let below = |price: Option<f64>| match price {
        None => 1.0,
        Some(price) if price <= 0.0 => 0.0,
        Some(price) => cdf(((price / forward).ln() + total * total / 2.0) / total),
    };

    let mut probability = 0.0;
    for piece in segments(legs) {
        let (start, end) = (piece.start, piece.end);
        let profitable = if piece.slope == 0 {
            (piece.value > tolerance).then_some((start, end))
        } else {
            #[allow(clippy::cast_precision_loss)]
            let slope = piece.slope as f64;
            let root = start - piece.value / slope;
            if piece.slope > 0 {
                // Profit above the root.
                let from = root.max(start);
                end.is_none_or(|end| from < end).then_some((from, end))
            } else {
                // Profit below the root.
                let to = end.map_or(root, |end| root.min(end));
                (to > start).then_some((start, Some(to)))
            }
        };
        if let Some((from, to)) = profitable {
            probability += below(to) - below(Some(from));
        }
    }
    Ok(probability.clamp(0.0, 1.0))
}

/// What the legs are priced on before expiry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Underlying {
    /// The forward: options priced with Black-76.
    Forward(f64),
    /// Spot: options priced with Black–Scholes at the rate, for parity with
    /// today's spot-based callers; futures at `S exp(r T)`.
    Spot(f64),
}

fn leg_price_and_greeks(
    leg: &Leg,
    underlying: Underlying,
    volatility: f64,
    years: f64,
    rate: RiskFreeRate,
) -> Result<(f64, Greeks), InputError> {
    let settled = super::expiry::is_settled(years);
    if let Some(kind) = leg.kind.option_kind() {
        return match underlying {
            Underlying::Forward(forward) => {
                let option = Black76::new(kind, forward, leg.strike, years, rate)?;
                Ok((option.price(volatility)?, option.greeks(volatility)?))
            }
            Underlying::Spot(spot) => {
                let option = BlackScholes::new(kind, spot, leg.strike, years, rate)?;
                Ok((option.price(volatility)?, option.greeks(volatility)?))
            }
        };
    }
    check_volatility(volatility)?;
    let valuation = if settled {
        Valuation::Settled
    } else {
        Valuation::Live
    };
    let flat = Greeks {
        delta: 1.0,
        gamma: 0.0,
        vega: 0.0,
        theta: 0.0,
        rho: 0.0,
        valuation,
    };
    match underlying {
        Underlying::Forward(forward) => Ok((check_underlying(forward)?, flat)),
        Underlying::Spot(spot) => {
            let spot = check_underlying(spot)?;
            if settled {
                return Ok((spot, flat));
            }
            let growth = (rate.rate() * years).exp();
            let forward = check_underlying(spot * growth)?;
            Ok((
                forward,
                Greeks {
                    delta: growth,
                    theta: -rate.rate() * forward / 365.0,
                    rho: years * forward / 100.0,
                    ..flat
                },
            ))
        }
    }
}

/// Profit or loss of the position now, each leg at its model price less
/// its entry price, times its signed quantity.
///
/// # Errors
///
/// [`InputError`] for an invalid underlying, volatility, time.
pub fn value_before_expiry(
    legs: &[Leg],
    underlying: Underlying,
    volatility: f64,
    years: f64,
    rate: RiskFreeRate,
) -> Result<f64, InputError> {
    legs.iter().try_fold(0.0, |total, leg| {
        let (price, _) = leg_price_and_greeks(leg, underlying, volatility, years, rate)?;
        Ok(total + leg.signed_quantity_f64() * (price - leg.entry_price))
    })
}

/// The position's Greeks: each leg's per-unit Greeks times its signed
/// quantity, summed. A future has delta 1 on the forward.
///
/// # Errors
///
/// [`InputError`] for an invalid underlying, volatility, time.
pub fn position_greeks(
    legs: &[Leg],
    underlying: Underlying,
    volatility: f64,
    years: f64,
    rate: RiskFreeRate,
) -> Result<Greeks, InputError> {
    let valuation = if super::expiry::is_settled(check_finite(years)?) {
        Valuation::Settled
    } else {
        Valuation::Live
    };
    let zero = Greeks {
        delta: 0.0,
        gamma: 0.0,
        vega: 0.0,
        theta: 0.0,
        rho: 0.0,
        valuation,
    };
    legs.iter().try_fold(zero, |sum, leg| {
        let (_, greeks) = leg_price_and_greeks(leg, underlying, volatility, years, rate)?;
        let leg = greeks.scaled(leg.signed_quantity_f64());
        Ok(Greeks {
            delta: sum.delta + leg.delta,
            gamma: sum.gamma + leg.gamma,
            vega: sum.vega + leg.vega,
            theta: sum.theta + leg.theta,
            rho: sum.rho + leg.rho,
            valuation,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::rate::at;

    fn leg(kind: LegKind, side: Side, quantity: u64, strike: f64, entry: f64) -> Leg {
        Leg::new(kind, side, quantity, strike, entry).unwrap()
    }

    #[test]
    fn long_put_profit_and_short_put_loss_are_bounded() {
        let long_put = [leg(LegKind::Put, Side::Buy, 65, 24_000.0, 150.0)];
        let s = summary(&long_put);
        assert_eq!(s.max_profit, Extreme::Finite(65.0 * (24_000.0 - 150.0)));
        assert_eq!(s.max_loss, Extreme::Finite(-65.0 * 150.0));
        assert_eq!(s.breakevens, vec![23_850.0]);
        let short_put = [leg(LegKind::Put, Side::Sell, 65, 24_000.0, 150.0)];
        let s = summary(&short_put);
        assert_eq!(s.max_profit, Extreme::Finite(65.0 * 150.0));
        assert_eq!(s.max_loss, Extreme::Finite(-65.0 * (24_000.0 - 150.0)));
        assert_eq!(s.net_premium, 65.0 * 150.0);
    }

    #[test]
    fn calls_are_unbounded_on_the_side_that_rises() {
        let long_call = [leg(LegKind::Call, Side::Buy, 1, 100.0, 5.0)];
        let s = summary(&long_call);
        assert_eq!(s.max_profit, Extreme::Unbounded);
        assert_eq!(s.max_loss, Extreme::Finite(-5.0));
        let short_call = [leg(LegKind::Call, Side::Sell, 1, 100.0, 5.0)];
        let s = summary(&short_call);
        assert_eq!(s.max_profit, Extreme::Finite(5.0));
        assert_eq!(s.max_loss, Extreme::Unbounded);
        assert_eq!(s.breakevens, vec![105.0]);
    }

    #[test]
    fn short_straddle() {
        let legs = [
            leg(LegKind::Call, Side::Sell, 75, 24_000.0, 200.0),
            leg(LegKind::Put, Side::Sell, 75, 24_000.0, 210.0),
        ];
        let s = summary(&legs);
        assert_eq!(s.max_profit, Extreme::Finite(75.0 * 410.0));
        assert_eq!(s.max_loss, Extreme::Unbounded);
        assert_eq!(s.breakevens, vec![23_590.0, 24_410.0]);
        assert_eq!(s.net_premium, 75.0 * 410.0);
    }

    #[test]
    fn iron_condor_and_a_flat_zero_stretch() {
        let legs = [
            leg(LegKind::Put, Side::Buy, 1, 90.0, 1.0),
            leg(LegKind::Put, Side::Sell, 1, 95.0, 2.0),
            leg(LegKind::Call, Side::Sell, 1, 105.0, 2.0),
            leg(LegKind::Call, Side::Buy, 1, 110.0, 1.0),
        ];
        let s = summary(&legs);
        assert_eq!(s.max_profit, Extreme::Finite(2.0));
        assert_eq!(s.max_loss, Extreme::Finite(-3.0));
        assert_eq!(s.breakevens, vec![93.0, 107.0]);

        let legs = [
            leg(LegKind::Call, Side::Buy, 1, 100.0, 0.0),
            leg(LegKind::Future, Side::Sell, 1, 0.0, 100.0),
        ];
        // Short future plus long call: a synthetic long put, struck at 100.
        let s = summary(&legs);
        assert_eq!(s.max_profit, Extreme::Finite(100.0));
        assert_eq!(s.max_loss, Extreme::Finite(0.0));
        assert_eq!(s.breakevens, vec![100.0]);
    }

    #[test]
    fn probability_of_profit_is_exact() {
        // A long call is profitable above strike plus premium.
        let legs = [leg(LegKind::Call, Side::Buy, 1, 100.0, 5.0)];
        let (f, vol, t): (f64, f64, f64) = (102.0, 0.25, 0.5);
        let s = vol * t.sqrt();
        let expected = 1.0 - cdf(((105.0_f64 / f).ln() + s * s / 2.0) / s);
        let got = probability_of_profit(&legs, f, vol, t).unwrap();
        assert!((got - expected).abs() < 1e-15);
        // No time left: the forward decides.
        assert_eq!(probability_of_profit(&legs, 106.0, vol, 0.0).unwrap(), 1.0);
        assert_eq!(probability_of_profit(&legs, 104.0, vol, 0.0).unwrap(), 0.0);
        assert_eq!(probability_of_profit(&[], 104.0, vol, t).unwrap(), 0.0);
    }

    #[test]
    fn position_greeks_sum_signed_legs() {
        let legs = [
            leg(LegKind::Call, Side::Buy, 50, 100.0, 5.0),
            leg(LegKind::Call, Side::Sell, 50, 100.0, 5.0),
        ];
        let g = position_greeks(&legs, Underlying::Forward(100.0), 0.2, 0.25, at(0.05)).unwrap();
        assert!(g.delta.abs() < 1e-12 && g.vega.abs() < 1e-12);
        let fut = [leg(LegKind::Future, Side::Sell, 25, 0.0, 100.0)];
        let g = position_greeks(&fut, Underlying::Forward(103.0), 0.2, 0.25, at(0.05)).unwrap();
        assert_eq!(g.delta, -25.0);
        let v = value_before_expiry(&fut, Underlying::Forward(103.0), 0.2, 0.25, at(0.05)).unwrap();
        assert_eq!(v, -75.0);
    }

    #[test]
    fn refuses_bad_legs() {
        assert_eq!(
            Leg::new(LegKind::Call, Side::Buy, 0, 100.0, 1.0),
            Err(InputError::ZeroQuantity)
        );
        assert_eq!(
            Leg::new(LegKind::Put, Side::Buy, 1, 0.0, 1.0),
            Err(InputError::NonPositiveStrike)
        );
        assert_eq!(
            Leg::new(LegKind::Put, Side::Buy, 1, 100.0, -1.0),
            Err(InputError::InvalidPrice)
        );
        assert!(Leg::new(LegKind::Future, Side::Buy, 1, 0.0, 100.0).is_ok());
    }
}
