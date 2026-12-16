//! Payoff of a position whose legs may expire on different days, looked at
//! on a chosen day: the first expiry among the legs, or any day before it.
//!
//! [`payoff`](super::payoff) works out a position whose legs all expire
//! together, exactly, because at that expiry the profit or loss is
//! piecewise linear in the underlying. A calendar spread or a diagonal has
//! legs still trading when the first one expires; those are worth their
//! Black-76 price then, so the curve is no longer piecewise linear. This
//! module covers both:
//!
//! - [`pnl_at`] and [`greeks_at`]: the position's profit or loss and Greeks
//!   at any price of the reference future, any time from now. Each leg has
//!   its own expiry, volatility and carry.
//! - [`summary_at_first_expiry`] and [`probability_of_profit_at_first_expiry`]:
//!   the maximum profit and loss, the breakevens and the chance of a profit
//!   at the first expiry. When every leg settles then, they are
//!   [`payoff::summary`](super::payoff::summary) and
//!   [`payoff::probability_of_profit`](super::payoff::probability_of_profit),
//!   exact. Otherwise the curve is searched on a fine grid that holds every
//!   strike, extremes are refined by golden-section search and breakevens
//!   by bisection; the probability is then exact for those breakevens.
//!
//! # The price axis and carry
//!
//! Prices are those of a reference future (for an index, the near month).
//! A leg on another expiry is priced on its own forward,
//! `price * exp(r * carry_years)`, where `carry_years` is the time from the
//! reference future's cut-off to the leg's: cost of carry with no dividend
//! yield. Carry is 0 for a leg on the reference expiry, and nothing grows
//! at a rate of 0.
//!
//! # Bounds
//!
//! As the price rises a call or a future gains one unit of value per unit
//! of its own forward, and a put tends to nothing; as it falls every value
//! stays finite. So the profit is unbounded exactly when the calls and
//! futures, weighted by their carry growth, are net long, and the loss
//! exactly when they are net short; a put never makes either unbounded.
//! A long put's profit is bounded at its strike less its premium.

use super::black76::Black76;
use super::normal::cdf;
use super::payoff::{self, Extreme, Leg, LegKind, PayoffSummary};
use super::{
    Greeks, InputError, RiskFreeRate, Valuation, check_finite, check_underlying, check_volatility,
};

/// One leg with what it is priced on before its expiry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimedLeg {
    /// The leg: kind, side, quantity in units, strike and entry price.
    pub leg: Leg,
    /// Years from now to this leg's own cut-off.
    pub years: f64,
    /// Years from the reference future's cut-off to this leg's (0 for a
    /// leg on the reference expiry).
    pub carry_years: f64,
    /// The volatility the leg is priced at, a decimal per year.
    pub volatility: f64,
}

/// Grid steps over the searched range of prices.
const GRID_STEPS: usize = 4_000;
/// The searched range runs up to this many times the largest strike.
const RANGE_MULTIPLE: f64 = 4.0;
/// Bisection and golden-section steps.
const REFINE_STEPS: usize = 120;

fn signed_quantity(leg: &Leg) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let quantity = leg.quantity() as f64;
    if leg.side().sign() < 0 {
        -quantity
    } else {
        quantity
    }
}

/// The first cut-off among the legs, in years from now; 0 with no legs.
#[must_use]
pub fn first_expiry(legs: &[TimedLeg]) -> f64 {
    legs.iter()
        .map(|leg| leg.years.max(0.0))
        .reduce(f64::min)
        .unwrap_or(0.0)
}

fn check(legs: &[TimedLeg], rate: RiskFreeRate) -> Result<(), InputError> {
    check_finite(rate.rate())?;
    for leg in legs {
        check_finite(leg.years)?;
        check_finite(leg.carry_years)?;
        check_volatility(leg.volatility)?;
    }
    Ok(())
}

/// One leg's value per unit and Greeks with the reference future at
/// `price`, `elapsed` years from now. A leg whose cut-off has passed is
/// worth its intrinsic value on its forward.
fn leg_value(
    leg: &TimedLeg,
    price: f64,
    elapsed: f64,
    rate: RiskFreeRate,
) -> Result<(f64, Greeks), InputError> {
    let growth = (rate.rate() * leg.carry_years).exp();
    let forward = check_underlying(price * growth)?;
    let left = leg.years - elapsed;
    let live = !super::expiry::is_settled(left);
    let Some(kind) = leg.leg.kind().option_kind() else {
        let greeks = Greeks {
            delta: growth,
            gamma: 0.0,
            vega: 0.0,
            theta: 0.0,
            rho: 0.0,
            valuation: if live {
                Valuation::Live
            } else {
                Valuation::Settled
            },
        };
        return Ok((forward, greeks));
    };
    let option = Black76::new(kind, forward, leg.leg.strike(), left, rate)?;
    let value = option.price(leg.volatility)?;
    let greeks = option.greeks(leg.volatility)?;
    // Delta and gamma on the reference future's price, not the leg's own
    // forward.
    let greeks = Greeks {
        delta: greeks.delta * growth,
        gamma: greeks.gamma * growth * growth,
        ..greeks
    };
    Ok((value, greeks))
}

/// Profit or loss of the position with the reference future at `price`,
/// `elapsed` years from now: each leg at its Black-76 value then (its
/// intrinsic value once its cut-off has passed) less its entry price, times
/// its signed quantity.
///
/// # Errors
///
/// [`InputError`] for a price that is not positive or an input that is not
/// a finite number.
pub fn pnl_at(
    legs: &[TimedLeg],
    price: f64,
    elapsed: f64,
    rate: RiskFreeRate,
) -> Result<f64, InputError> {
    check(legs, rate)?;
    let elapsed = check_finite(elapsed)?;
    legs.iter().try_fold(0.0, |total, leg| {
        let (value, _) = leg_value(leg, price, elapsed, rate)?;
        Ok(total + signed_quantity(&leg.leg) * (value - leg.leg.entry_price()))
    })
}

/// The position's Greeks with the reference future at `price`, `elapsed`
/// years from now: each leg's per-unit Greeks times its signed quantity,
/// summed, so they are per position. Delta and gamma are on the reference
/// future's price. Live while any leg is.
///
/// # Errors
///
/// As [`pnl_at`].
pub fn greeks_at(
    legs: &[TimedLeg],
    price: f64,
    elapsed: f64,
    rate: RiskFreeRate,
) -> Result<Greeks, InputError> {
    check(legs, rate)?;
    let elapsed = check_finite(elapsed)?;
    let mut sum = Greeks {
        delta: 0.0,
        gamma: 0.0,
        vega: 0.0,
        theta: 0.0,
        rho: 0.0,
        valuation: Valuation::Settled,
    };
    for leg in legs {
        let (_, greeks) = leg_value(leg, price, elapsed, rate)?;
        let g = greeks.scaled(signed_quantity(&leg.leg));
        sum.delta += g.delta;
        sum.gamma += g.gamma;
        sum.vega += g.vega;
        sum.theta += g.theta;
        sum.rho += g.rho;
        if g.valuation == Valuation::Live {
            sum.valuation = Valuation::Live;
        }
    }
    Ok(sum)
}

/// Whether every leg settles at the first expiry with no carry, so the
/// payoff there is piecewise linear and [`payoff`]'s exact answers apply.
fn settles_together(legs: &[TimedLeg]) -> bool {
    let horizon = first_expiry(legs);
    legs.iter().all(|leg| {
        // A future is linear whenever it is valued.
        let linear = leg.leg.kind() == LegKind::Future || leg.years <= horizon;
        #[allow(clippy::float_cmp)]
        let no_carry = leg.carry_years == 0.0;
        linear && no_carry
    })
}

/// The slope at the first expiry as the price rises without limit: calls
/// and futures, each weighted by its carry growth. A call still live then
/// is worth its forward less the strike, discounted over the time it has
/// left, so its weight is discounted too; a future and a settled call are
/// not discounted.
fn tail_slope(legs: &[TimedLeg], rate: RiskFreeRate) -> f64 {
    let horizon = first_expiry(legs);
    legs.iter()
        .filter(|leg| leg.leg.kind() != LegKind::Put)
        .map(|leg| {
            let left = match leg.leg.kind() {
                LegKind::Call => (leg.years - horizon).max(0.0),
                LegKind::Put | LegKind::Future => 0.0,
            };
            signed_quantity(&leg.leg) * (rate.rate() * (leg.carry_years - left)).exp()
        })
        .sum()
}

/// Money below this is rounding: a billionth of the position's notional.
fn zero_tolerance(legs: &[TimedLeg]) -> f64 {
    let notional: f64 = legs
        .iter()
        .map(|leg| signed_quantity(&leg.leg).abs() * (leg.leg.strike() + leg.leg.entry_price()))
        .sum();
    1e-9 * notional.max(1.0)
}

/// The prices searched: from just above zero to [`RANGE_MULTIPLE`] times
/// the largest strike or entry price, in even steps, with every strike.
fn grid(legs: &[TimedLeg]) -> Vec<f64> {
    let scale = legs
        .iter()
        .map(|leg| leg.leg.strike().max(leg.leg.entry_price()))
        .fold(1.0, f64::max);
    let top = scale * RANGE_MULTIPLE;
    let low = scale * 1e-9;
    #[allow(clippy::cast_precision_loss)]
    let mut points: Vec<f64> = (0..=GRID_STEPS)
        .map(|i| low + (top - low) * i as f64 / GRID_STEPS as f64)
        .chain(
            legs.iter()
                .filter(|leg| leg.leg.kind() != LegKind::Future)
                .map(|leg| leg.leg.strike()),
        )
        .collect();
    points.sort_by(f64::total_cmp);
    points.dedup();
    points
}

/// Golden-section search for the highest (`sign` 1) or lowest (`sign` -1)
/// value of `f` between `a` and `b`.
fn golden(f: &dyn Fn(f64) -> f64, mut a: f64, mut b: f64, sign: f64) -> (f64, f64) {
    let ratio = (5.0_f64.sqrt() - 1.0) / 2.0;
    let mut c = b - ratio * (b - a);
    let mut d = a + ratio * (b - a);
    let (mut fc, mut fd) = (sign * f(c), sign * f(d));
    for _ in 0..REFINE_STEPS {
        if fc > fd {
            b = d;
            d = c;
            fd = fc;
            c = b - ratio * (b - a);
            fc = sign * f(c);
        } else {
            a = c;
            c = d;
            fc = fd;
            d = a + ratio * (b - a);
            fd = sign * f(d);
        }
    }
    let x = (a + b) / 2.0;
    (x, f(x))
}

/// The root of `f` between `a` and `b`, where it changes sign.
fn bisect(f: &dyn Fn(f64) -> f64, mut a: f64, mut b: f64) -> f64 {
    let mut fa = f(a);
    for _ in 0..REFINE_STEPS {
        let m = (a + b) / 2.0;
        let fm = f(m);
        if fm == 0.0 {
            return m;
        }
        if (fm < 0.0) == (fa < 0.0) {
            a = m;
            fa = fm;
        } else {
            b = m;
        }
    }
    (a + b) / 2.0
}

/// The summary searched on the grid, for legs that do not all settle at
/// the first expiry.
fn searched_summary(legs: &[TimedLeg], rate: RiskFreeRate) -> Result<PayoffSummary, InputError> {
    let horizon = first_expiry(legs);
    let points = grid(legs);
    let values = points
        .iter()
        .map(|&x| pnl_at(legs, x, horizon, rate))
        .collect::<Result<Vec<f64>, InputError>>()?;
    // Every input was checked above, so the curve below cannot fail.
    let curve = |x: f64| pnl_at(legs, x, horizon, rate).unwrap_or(f64::NAN);
    let tolerance = zero_tolerance(legs);

    let mut highest = f64::NEG_INFINITY;
    let mut lowest = f64::INFINITY;
    for (i, &value) in values.iter().enumerate() {
        highest = highest.max(value);
        lowest = lowest.min(value);
        if i == 0 || i + 1 == values.len() {
            continue;
        }
        let (before, after) = (values[i - 1], values[i + 1]);
        if value >= before && value >= after {
            highest = highest.max(golden(&curve, points[i - 1], points[i + 1], 1.0).1);
        }
        if value <= before && value <= after {
            lowest = lowest.min(golden(&curve, points[i - 1], points[i + 1], -1.0).1);
        }
    }
    let slope = tail_slope(legs, rate);
    #[allow(clippy::cast_precision_loss)]
    let flat_tail = slope.abs() <= 1e-9 * legs.len().max(1) as f64;
    if flat_tail {
        // The curve settles to a level far above the range; take it in.
        let far = points.last().copied().unwrap_or(1.0) * 1e3;
        let level = curve(far);
        highest = highest.max(level);
        lowest = lowest.min(level);
    }
    let max_profit = if !flat_tail && slope > 0.0 {
        Extreme::Unbounded
    } else {
        Extreme::Finite(highest)
    };
    let max_loss = if !flat_tail && slope < 0.0 {
        Extreme::Unbounded
    } else {
        Extreme::Finite(lowest)
    };

    let sign = |v: f64| {
        if v > tolerance {
            1
        } else if v < -tolerance {
            -1
        } else {
            0
        }
    };
    let mut breakevens = Vec::new();
    for i in 1..points.len() {
        let (a, b) = (sign(values[i - 1]), sign(values[i]));
        if a * b < 0 {
            breakevens.push(bisect(&curve, points[i - 1], points[i]));
        } else if b == 0 && a != 0 {
            breakevens.push(points[i]);
        } else if a == 0 && b != 0 && i >= 2 && sign(values[i - 2]) == 0 {
            // The end of a stretch at zero.
            breakevens.push(points[i - 1]);
        }
    }
    breakevens.dedup_by(|a, b| (*a - *b).abs() <= 1e-9 * b.abs().max(1.0));

    let net_premium = legs
        .iter()
        .filter(|leg| leg.leg.kind() != LegKind::Future)
        .map(|leg| -signed_quantity(&leg.leg) * leg.leg.entry_price())
        .sum();
    Ok(PayoffSummary {
        max_profit,
        max_loss,
        breakevens,
        net_premium,
    })
}

/// Maximum profit and loss, breakevens and net premium at the first expiry
/// among the legs, with later legs at their Black-76 value then. Exact when
/// every leg settles at that expiry; searched otherwise (see the module
/// docs). The bounds follow the calls and futures only, so a long put is
/// never unbounded.
///
/// # Errors
///
/// [`InputError`] for an input that is not a finite number or a negative
/// volatility.
pub fn summary_at_first_expiry(
    legs: &[TimedLeg],
    rate: RiskFreeRate,
) -> Result<PayoffSummary, InputError> {
    check(legs, rate)?;
    if settles_together(legs) {
        let plain: Vec<Leg> = legs.iter().map(|leg| leg.leg).collect();
        return Ok(payoff::summary(&plain));
    }
    searched_summary(legs, rate)
}

/// The chance that the position makes a profit at the first expiry among
/// the legs, when the reference future's price then is lognormal around
/// `forward` (today's price of the reference future, which already carries
/// the rate) with volatility `volatility`. Exact when every leg settles at
/// that expiry; otherwise exact for the breakevens found.
///
/// # Errors
///
/// [`InputError`] for a forward that is not positive, a negative or
/// non-finite volatility or another input that is not finite.
pub fn probability_of_profit_at_first_expiry(
    legs: &[TimedLeg],
    forward: f64,
    volatility: f64,
    rate: RiskFreeRate,
) -> Result<f64, InputError> {
    check(legs, rate)?;
    let forward = check_underlying(forward)?;
    let volatility = check_volatility(volatility)?;
    let horizon = first_expiry(legs);
    if settles_together(legs) {
        let plain: Vec<Leg> = legs.iter().map(|leg| leg.leg).collect();
        return payoff::probability_of_profit(&plain, forward, volatility, horizon);
    }
    let tolerance = zero_tolerance(legs);
    let total = volatility * horizon.sqrt();
    if total <= 0.0 {
        let pnl = pnl_at(legs, forward, horizon, rate)?;
        return Ok(if pnl > tolerance { 1.0 } else { 0.0 });
    }
    let summary = searched_summary(legs, rate)?;
    let below = |price: Option<f64>| match price {
        None => 1.0,
        Some(price) if price <= 0.0 => 0.0,
        Some(price) => cdf(((price / forward).ln() + total * total / 2.0) / total),
    };
    // Between breakevens the sign does not change: test each stretch at a
    // point inside it.
    let mut edges: Vec<Option<f64>> = vec![Some(0.0)];
    edges.extend(summary.breakevens.iter().map(|&b| Some(b)));
    edges.push(None);
    let mut probability = 0.0;
    for pair in edges.windows(2) {
        let (from, to) = (pair[0].unwrap_or(0.0), pair[1]);
        let inside = match to {
            Some(to) => (from + to) / 2.0,
            None => from.max(forward) * 2.0 + 1.0,
        };
        if inside <= 0.0 {
            continue;
        }
        if pnl_at(legs, inside, horizon, rate)? > tolerance {
            probability += below(to) - below(Some(from));
        }
    }
    Ok(probability.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codes::Side;
    use crate::options::black76::Black76;
    use crate::options::rate::at;
    use crate::options::{OptionKind, normal::pdf};

    /// A volatility given in percentage points.
    fn points(value: f64) -> f64 {
        value / 100.0
    }

    fn leg(kind: LegKind, side: Side, quantity: u64, strike: f64, entry: f64) -> Leg {
        Leg::new(kind, side, quantity, strike, entry).expect("leg")
    }

    fn timed(leg: Leg, days: f64, carry_days: f64, sigma_points: f64) -> TimedLeg {
        TimedLeg {
            leg,
            years: days / 365.0,
            carry_years: carry_days / 365.0,
            volatility: points(sigma_points),
        }
    }

    fn close(a: f64, b: f64, within: f64) -> bool {
        (a - b).abs() <= within
    }

    #[test]
    fn legs_that_expire_together_give_the_exact_answers() {
        let condor = [
            leg(LegKind::Put, Side::Buy, 75, 23_600.0, 20.0),
            leg(LegKind::Put, Side::Sell, 75, 23_800.0, 45.0),
            leg(LegKind::Call, Side::Sell, 75, 24_200.0, 40.0),
            leg(LegKind::Call, Side::Buy, 75, 24_400.0, 18.0),
        ];
        let legs: Vec<TimedLeg> = condor.iter().map(|&l| timed(l, 7.0, 0.0, 13.0)).collect();
        let rate = at(0.065);
        assert_eq!(
            summary_at_first_expiry(&legs, rate).expect("summary"),
            payoff::summary(&condor)
        );
        // The grid search, forced, agrees with the exact answer.
        let searched = searched_summary(&legs, rate).expect("searched");
        let exact = payoff::summary(&condor);
        // Credit 47 a unit, widest wing 200: profit 47 and loss 153 a unit.
        assert_eq!(exact.max_profit, Extreme::Finite(75.0 * 47.0));
        assert_eq!(exact.max_loss, Extreme::Finite(-75.0 * 153.0));
        assert_eq!(exact.breakevens, vec![23_753.0, 24_247.0]);
        let (Extreme::Finite(p), Extreme::Finite(l)) = (searched.max_profit, searched.max_loss)
        else {
            panic!("bounded");
        };
        assert!(close(p, 75.0 * 47.0, 1e-6) && close(l, -75.0 * 153.0, 1e-6));
        assert_eq!(searched.breakevens.len(), 2);
        for (s, e) in searched.breakevens.iter().zip(&exact.breakevens) {
            assert!(close(*s, *e, 1e-6), "{s} {e}");
        }
        // The probability goes through the exact path too.
        let forward = 24_000.0;
        let pop =
            probability_of_profit_at_first_expiry(&legs, forward, points(13.0), rate).expect("pop");
        let direct =
            payoff::probability_of_profit(&condor, forward, points(13.0), 7.0 / 365.0).expect("p");
        assert_eq!(pop, direct);
    }

    #[test]
    fn a_long_put_is_bounded_and_a_long_call_is_not() {
        let rate = at(0.065);
        let put = [timed(
            leg(LegKind::Put, Side::Buy, 75, 24_000.0, 150.0),
            5.0,
            0.0,
            14.0,
        )];
        let s = summary_at_first_expiry(&put, rate).expect("summary");
        // The most a long put makes: strike less premium, a unit.
        assert_eq!(s.max_profit, Extreme::Finite(75.0 * 23_850.0));
        assert_eq!(s.max_loss, Extreme::Finite(-75.0 * 150.0));
        // Forced through the search, it stays bounded.
        let searched = searched_summary(&put, rate).expect("searched");
        let Extreme::Finite(p) = searched.max_profit else {
            panic!("a long put's profit is bounded");
        };
        assert!(close(p, 75.0 * 23_850.0, 1e-2), "{p}");
        let call = [timed(
            leg(LegKind::Call, Side::Buy, 75, 24_000.0, 150.0),
            5.0,
            0.0,
            14.0,
        )];
        assert_eq!(
            searched_summary(&call, rate).expect("searched").max_profit,
            Extreme::Unbounded
        );
    }

    /// Black-76 at the money with no rate, by its own closed form:
    /// `F (2 N(s / 2) - 1)`, `s = sigma sqrt(T)`.
    fn atm(forward: f64, sigma: f64, days: f64) -> f64 {
        let s = sigma * (days / 365.0).sqrt();
        forward * (2.0 * cdf(s / 2.0) - 1.0)
    }

    #[test]
    fn a_calendar_spread_is_worked_out_at_the_first_expiry() {
        // Sell the 30-day call, buy the 60-day call, both at 100, no rate.
        let rate = at(0.0);
        let sigma = points(20.0);
        let near = atm(100.0, sigma, 30.0);
        let far = atm(100.0, sigma, 60.0);
        // Hand-worked: s = 0.2 sqrt(30 / 365) = 0.0573382, N(s / 2) =
        // 0.5114358, so the 30-day call is 2.28715; the 60-day one 3.23408.
        assert!(close(near, 2.287_15, 1e-5), "{near}");
        assert!(close(far, 3.234_08, 1e-5), "{far}");
        let legs = [
            timed(
                leg(LegKind::Call, Side::Sell, 1, 100.0, near),
                30.0,
                0.0,
                20.0,
            ),
            timed(
                leg(LegKind::Call, Side::Buy, 1, 100.0, far),
                60.0,
                30.0,
                20.0,
            ),
        ];
        let debit = far - near;
        let s = summary_at_first_expiry(&legs, rate).expect("summary");
        assert!(close(s.net_premium, -debit, 1e-12));
        // At either end both calls are worth the same: the loss is the debit.
        let Extreme::Finite(loss) = s.max_loss else {
            panic!("bounded loss");
        };
        assert!(close(loss, -debit, 1e-6), "{loss} {debit}");
        // The most it makes is at the strike: the far call with 30 days left
        // (2.28718 again) less the debit.
        let Extreme::Finite(profit) = s.max_profit else {
            panic!("bounded profit");
        };
        assert!(close(profit, near - debit, 1e-9), "{profit}");
        // Two breakevens either side of the strike, each at zero.
        assert_eq!(s.breakevens.len(), 2);
        assert!(s.breakevens[0] < 100.0 && s.breakevens[1] > 100.0);
        for b in &s.breakevens {
            let at_b = pnl_at(&legs, *b, 30.0 / 365.0, rate).expect("pnl");
            assert!(at_b.abs() < 1e-9, "{b} {at_b}");
        }
        // Two far calls against one near call rise without limit.
        let ratio = [
            legs[0],
            timed(
                leg(LegKind::Call, Side::Buy, 2, 100.0, far),
                60.0,
                30.0,
                20.0,
            ),
        ];
        assert_eq!(
            summary_at_first_expiry(&ratio, rate)
                .expect("summary")
                .max_profit,
            Extreme::Unbounded
        );
    }

    #[test]
    fn a_calendar_at_a_positive_rate_is_bounded_both_ways() {
        // Sell the 30-day call, buy the 60-day one at 100, at 6.5%. Deep in
        // the money at the first expiry the far call is worth its forward
        // less the strike discounted over 30 days: F e^(rc) e^(-r 30d) - K
        // e^(-r 30d) = F - K e^(-r 30d), so it rises one for one with the
        // near call and the profit is bounded.
        let r = 0.065;
        let rate = at(r);
        let tau = 30.0 / 365.0;
        let near = Black76::new(OptionKind::Call, 100.0, 100.0, tau, rate)
            .and_then(|o| o.price(points(20.0)))
            .expect("near");
        let far_forward = 100.0 * (r * tau).exp();
        let far = Black76::new(OptionKind::Call, far_forward, 100.0, 2.0 * tau, rate)
            .and_then(|o| o.price(points(20.0)))
            .expect("far");
        let legs = [
            timed(
                leg(LegKind::Call, Side::Sell, 1, 100.0, near),
                30.0,
                0.0,
                20.0,
            ),
            timed(
                leg(LegKind::Call, Side::Buy, 1, 100.0, far),
                60.0,
                30.0,
                20.0,
            ),
        ];
        let s = summary_at_first_expiry(&legs, rate).expect("summary");
        let debit = far - near;
        // Far below, both are worthless: the loss is the debit. Far above,
        // the spread is worth K (1 - e^(-r 30d)), less the debit.
        let Extreme::Finite(loss) = s.max_loss else {
            panic!("bounded loss");
        };
        assert!(close(loss, -debit, 1e-6), "{loss} {debit}");
        let Extreme::Finite(profit) = s.max_profit else {
            panic!("bounded profit");
        };
        let top = pnl_at(&legs, 1e6, tau, rate).expect("pnl");
        let level = 100.0 * (1.0 - (-r * tau).exp()) - debit;
        assert!(close(top, level, 1e-6), "{top} {level}");
        assert!(profit > top && profit > 0.0);
        // Two far calls against one near call still rise without limit.
        let ratio = [
            legs[0],
            timed(
                leg(LegKind::Call, Side::Buy, 2, 100.0, far),
                60.0,
                30.0,
                20.0,
            ),
        ];
        assert_eq!(
            summary_at_first_expiry(&ratio, rate)
                .expect("summary")
                .max_profit,
            Extreme::Unbounded
        );
    }

    #[test]
    fn the_calendars_chance_of_profit_matches_a_direct_integral() {
        let rate = at(0.0);
        let sigma = points(20.0);
        let (near, far) = (atm(100.0, sigma, 30.0), atm(100.0, sigma, 60.0));
        let legs = [
            timed(
                leg(LegKind::Call, Side::Sell, 1, 100.0, near),
                30.0,
                0.0,
                20.0,
            ),
            timed(
                leg(LegKind::Call, Side::Buy, 1, 100.0, far),
                60.0,
                30.0,
                20.0,
            ),
        ];
        let got = probability_of_profit_at_first_expiry(&legs, 100.0, sigma, rate).expect("pop");
        // Midpoint rule over z for the lognormal price at 30 days.
        let s = sigma * (30.0_f64 / 365.0).sqrt();
        let steps = 200_000;
        let width = 16.0 / f64::from(steps);
        let mut direct = 0.0;
        for i in 0..steps {
            let z = -8.0 + (f64::from(i) + 0.5) * width;
            let price = 100.0 * (-s * s / 2.0 + s * z).exp();
            if pnl_at(&legs, price, 30.0 / 365.0, rate).expect("pnl") > 0.0 {
                direct += pdf(z) * width;
            }
        }
        assert!(close(got, direct, 1e-4), "{got} {direct}");
        assert!(got > 0.0 && got < 1.0);
    }

    #[test]
    fn greeks_follow_the_legs_and_their_carry() {
        let rate = at(0.065);
        // One expiry, one volatility: the same as the payoff module's.
        let plain = [
            leg(LegKind::Call, Side::Buy, 75, 24_000.0, 120.0),
            leg(LegKind::Put, Side::Sell, 150, 23_800.0, 60.0),
        ];
        let legs: Vec<TimedLeg> = plain.iter().map(|&l| timed(l, 10.0, 0.0, 13.0)).collect();
        let ours = greeks_at(&legs, 24_050.0, 0.0, rate).expect("greeks");
        let theirs = payoff::position_greeks(
            &plain,
            payoff::Underlying::Forward(24_050.0),
            points(13.0),
            10.0 / 365.0,
            rate,
        )
        .expect("greeks");
        for (a, b) in [
            (ours.delta, theirs.delta),
            (ours.gamma, theirs.gamma),
            (ours.vega, theirs.vega),
            (ours.theta, theirs.theta),
            (ours.rho, theirs.rho),
        ] {
            assert!(close(a, b, 1e-9 * b.abs().max(1.0)), "{a} {b}");
        }
        // Theta keeps its rate term: a deep in-the-money call earns the
        // rate on its value, so its theta is above the term without it.
        let deep = Black76::new(OptionKind::Call, 24_000.0, 20_000.0, 0.05, rate).expect("b76");
        let g = deep.greeks(points(13.0)).expect("greeks");
        let value = deep.price(points(13.0)).expect("price");
        assert!(g.theta > 0.0 && close(g.theta * 365.0, 0.065 * value, 1.0));
        // A future on a later expiry moves with the carry: delta e^(rc).
        let future = [timed(
            leg(LegKind::Future, Side::Buy, 75, 0.0, 24_100.0),
            40.0,
            30.0,
            13.0,
        )];
        let g = greeks_at(&future, 24_000.0, 0.0, rate).expect("greeks");
        assert!(close(
            g.delta,
            75.0 * (0.065_f64 * 30.0 / 365.0).exp(),
            1e-12
        ));
        let pnl = pnl_at(&future, 24_000.0, 0.0, rate).expect("pnl");
        let grown = 24_000.0 * (0.065_f64 * 30.0 / 365.0).exp();
        assert!(close(pnl, 75.0 * (grown - 24_100.0), 1e-6));
    }

    #[test]
    fn after_every_cut_off_the_value_is_the_payoff_at_expiry() {
        let rate = at(0.065);
        let plain = [
            leg(LegKind::Call, Side::Sell, 75, 24_000.0, 200.0),
            leg(LegKind::Put, Side::Sell, 75, 24_000.0, 210.0),
            leg(LegKind::Future, Side::Buy, 75, 0.0, 24_010.0),
        ];
        let legs: Vec<TimedLeg> = plain.iter().map(|&l| timed(l, 3.0, 0.0, 12.0)).collect();
        for price in [23_000.0, 23_590.0, 24_000.0, 24_410.0, 25_500.0] {
            let at_expiry = payoff::pnl_at_expiry(&plain, price);
            for elapsed in [3.0 / 365.0, 10.0 / 365.0] {
                let got = pnl_at(&legs, price, elapsed, rate).expect("pnl");
                assert!(close(got, at_expiry, 1e-6), "{price} {got} {at_expiry}");
            }
        }
        // Before the cut-off, today's value of a fresh position is near
        // zero and differs from the payoff at expiry.
        assert_eq!(first_expiry(&legs), 3.0 / 365.0);
        assert_eq!(first_expiry(&[]), 0.0);
    }

    #[test]
    fn refuses_bad_inputs() {
        let rate = at(0.0);
        let one = leg(LegKind::Call, Side::Buy, 1, 100.0, 1.0);
        let mut bad = timed(one, 10.0, 0.0, 20.0);
        bad.volatility = points(-10.0);
        assert_eq!(
            pnl_at(&[bad], 100.0, 0.0, rate),
            Err(InputError::InvalidVolatility)
        );
        let good = timed(one, 10.0, 0.0, 20.0);
        assert_eq!(
            pnl_at(&[good], 0.0, 0.0, rate),
            Err(InputError::NonPositiveUnderlying)
        );
        assert_eq!(
            summary_at_first_expiry(
                &[TimedLeg {
                    years: f64::NAN,
                    ..good
                }],
                rate
            ),
            Err(InputError::NonFiniteInput)
        );
        assert_eq!(
            probability_of_profit_at_first_expiry(&[good], -1.0, points(20.0), rate),
            Err(InputError::NonPositiveUnderlying)
        );
    }
}
