//! How likely luck alone is.

use flinttrade_core::Decimal;
use rayon::prelude::*;

use super::Case;
use super::folds::Dates;
use super::walk::{Outcome, Pick};
use crate::money;
use crate::monte_carlo::Xoshiro256;
use crate::replay::{
    Candle, Order, PlayError, Quantity, Replay, Request, Setup, Strategy, Trade, View,
};
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use std::collections::BTreeMap;
use time::Date;

/// The money made on each day that had any result.
pub(super) struct DailyResult {
    days: usize,
    mean: f64,
    deviation: f64,
}

impl DailyResult {
    /// Days that changed nothing are left out: they say nothing about the
    /// trades, and counting them would overstate how much was seen.
    pub fn of<'a>(changes: impl IntoIterator<Item = &'a Decimal>) -> Self {
        let values: Vec<f64> = changes
            .into_iter()
            .filter(|change| !change.is_zero())
            .map(|change| money::to_f64(*change))
            .collect();
        let (mean, deviation) = spread(&values);
        Self {
            days: values.len(),
            mean,
            deviation,
        }
    }

    /// The gain for how much it varied: Student's t. Fewer than two days
    /// score nothing.
    pub fn score(&self) -> f64 {
        if self.days < 2 || self.mean == 0.0 {
            0.0
        } else if self.deviation == 0.0 {
            self.mean.signum() * f64::INFINITY
        } else {
            self.mean / self.deviation * (self.days as f64).sqrt()
        }
    }

    /// How often days without any edge would do this well, from 0 to 1.
    pub fn luck(&self) -> f64 {
        if self.days < 2 {
            1.0
        } else {
            luck_of(self.score(), (self.days - 1) as f64)
        }
    }
}

/// How often results without any edge would do this well, from 0 to 1.
pub(crate) fn luck_of_results<'a>(nets: impl IntoIterator<Item = &'a Decimal>) -> f64 {
    DailyResult::of(nets).luck()
}

/// The mean and the sample standard deviation.
fn spread(values: &[f64]) -> (f64, f64) {
    if values.is_empty() {
        return (0.0, 0.0);
    }
    let count = values.len() as f64;
    let mean = values.iter().sum::<f64>() / count;
    let squares: f64 = values.iter().map(|v| (v - mean) * (v - mean)).sum();
    (mean, (squares / (count - 1.0).max(1.0)).sqrt())
}

/// The average gain of a trade for how much trades vary.
pub(super) fn edge(trades: &[Trade]) -> f64 {
    let nets: Vec<f64> = trades
        .iter()
        .map(|trade| money::to_f64(trade.net))
        .collect();
    let (mean, deviation) = spread(&nets);
    if deviation == 0.0 {
        mean.signum() * if mean == 0.0 { 0.0 } else { f64::INFINITY }
    } else {
        mean / deviation
    }
}

/// How many trades it takes to spot an edge (the average gain of a trade
/// divided by the standard deviation of trades) four times out of five, with
/// a 5% test. `None` when there is no edge to spot.
#[must_use]
pub fn trades_needed(edge: f64) -> Option<u64> {
    // The normal distribution's 95% and 80% points.
    const REACH: f64 = 1.644_853_626_951_472_7 + 0.841_621_233_572_914_3;
    (edge > 0.0).then(|| (REACH / edge).powi(2).ceil() as u64)
}

/// The chance that Student's t with `freedom` degrees is at least `t`: how
/// often luck alone does this well.
#[must_use]
pub fn luck_of(t: f64, freedom: f64) -> f64 {
    if t.is_nan() {
        return 1.0;
    }
    if t.is_infinite() {
        return if t > 0.0 { 0.0 } else { 1.0 };
    }
    let half = 0.5 * incomplete_beta(freedom / 2.0, 0.5, freedom / (freedom + t * t));
    if t >= 0.0 { half } else { 1.0 - half }
}

/// The regularised incomplete beta function, by Lentz's continued fraction.
fn incomplete_beta(a: f64, b: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let front =
        (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln()).exp();
    if x < (a + 1.0) / (a + b + 2.0) {
        front * beta_fraction(a, b, x) / a
    } else {
        1.0 - front * beta_fraction(b, a, 1.0 - x) / b
    }
}

fn beta_fraction(a: f64, b: f64, x: f64) -> f64 {
    const TINY: f64 = 1e-300;
    let away = |v: f64| if v.abs() < TINY { TINY } else { v };
    let mut c = 1.0;
    let mut d = 1.0 / away(1.0 - (a + b) * x / (a + 1.0));
    let mut result = d;
    for step in 1..=500 {
        let m = f64::from(step);
        let even = m * (b - m) * x / ((a + 2.0 * m - 1.0) * (a + 2.0 * m));
        let odd = -(a + m) * (a + b + m) * x / ((a + 2.0 * m) * (a + 2.0 * m + 1.0));
        let mut change = 1.0;
        for part in [even, odd] {
            d = 1.0 / away(1.0 + part * d);
            c = away(1.0 + part / c);
            change = c * d;
            result *= change;
        }
        if (change - 1.0).abs() < 1e-15 {
            break;
        }
    }
    result
}

/// The logarithm of the gamma function for `x` above zero (Lanczos, g = 7).
fn ln_gamma(x: f64) -> f64 {
    const G: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    let x = x - 1.0;
    let t = x + 7.5;
    let sum: f64 = G[0]
        + G[1..]
            .iter()
            .zip(1..)
            .map(|(g, at)| g / (x + f64::from(at)))
            .sum::<f64>();
    0.5 * (2.0 * std::f64::consts::PI).ln() + (x + 0.5) * t.ln() - t + sum.ln()
}

/// Trades of one case in one round, with what is needed to trade them again
/// at random times.
struct Ground<'a> {
    setup: Setup,
    candles: &'a [Candle],
    /// Where trades may be put: from this candle to before that one. Each
    /// tested day for trades that end the day they began, or else one for
    /// all of the dates.
    slots: Vec<(usize, usize)>,
    /// The trades that go in one slot together.
    groups: Vec<Vec<Held>>,
}

/// Side, units and candles held.
type Held = (Side, u64, usize);

/// How often random entries did at least as well as the real ones: the same
/// number of trades, in the same direction and size, held as long, entered at
/// random times on random days of their round. They are not kept on their own
/// days: what the day had done by then is often why a trade was made, so an
/// earlier entry in the same direction would know what was coming.
pub(super) fn random_entries(
    cases: &[Case],
    picks: &[Pick],
    outcomes: &[Vec<Outcome>],
    draws: u32,
    seed: u64,
) -> Result<f64, PlayError> {
    let mut grounds = Vec::new();
    let mut real = Decimal::ZERO;
    for (pick, round) in picks.iter().zip(outcomes) {
        for (case, outcome) in cases.iter().zip(round) {
            for trade in &outcome.trades {
                real = money::add(real, trade.net).ok_or(PlayError::Overflow)?;
            }
            if !outcome.trades.is_empty() {
                grounds.push(Ground::new(case, pick.fold.test, &outcome.trades));
            }
        }
    }
    if grounds.is_empty() {
        return Ok(1.0);
    }
    let as_good = (0..draws)
        .into_par_iter()
        .map(|draw| {
            let mut rng = Xoshiro256::new(seed.wrapping_add(u64::from(draw)));
            let mut total = Decimal::ZERO;
            for ground in &grounds {
                let replay =
                    Replay::run(&ground.setup, ground.candles, &mut ground.shuffle(&mut rng))?;
                total = money::add(total, replay.net).ok_or(PlayError::Overflow)?;
            }
            Ok(u32::from(total >= real))
        })
        .sum::<Result<u32, PlayError>>()?;
    // The real entries are one of the ways it could have gone.
    Ok(f64::from(as_good + 1) / f64::from(draws + 1))
}

impl<'a> Ground<'a> {
    fn new(case: &'a Case, dates: Dates, trades: &[Trade]) -> Self {
        // One candle before the dates, so that the first open can be traded.
        let start = case
            .candles
            .partition_point(|candle| candle.open_at.date() < dates.from)
            .saturating_sub(1);
        let end = case
            .candles
            .partition_point(|candle| candle.open_at.date() <= dates.to);
        let candles = &case.candles[start..end];
        // The candle an order made one candle earlier would trade in.
        let place = |at: IstDateTime| {
            let after = candles.partition_point(|candle| candle.open_at <= at);
            let ended = after > 0 && candles[after - 1].end_at <= at;
            if ended { after } else { after.max(1) - 1 }
        };
        let held = |trade: &Trade| {
            let candles = place(trade.closed_at).saturating_sub(place(trade.opened_at));
            (trade.side, trade.units, candles.max(1))
        };
        let same_day = trades
            .iter()
            .all(|trade| trade.opened_at.date() == trade.closed_at.date());
        let (slots, groups) = if same_day {
            let mut groups: BTreeMap<Date, Vec<_>> = BTreeMap::new();
            for trade in trades {
                let group = groups.entry(trade.opened_at.date()).or_default();
                group.push(held(trade));
            }
            let trades_in = |candle: &Candle| {
                let square_off = case.setup.square_off;
                candle.open_at.date() >= dates.from
                    && square_off.is_none_or(|square_off| candle.open_at.time() < square_off)
            };
            let slots = candles
                .chunk_by(|one, next| one.open_at.date() == next.open_at.date())
                .filter_map(|day| {
                    let open = day.iter().take_while(|candle| trades_in(candle)).count();
                    let start = place(day[0].open_at);
                    (open > 0).then_some((start.max(1), start + open))
                })
                .collect();
            (slots, groups.into_values().collect())
        } else {
            let all = trades.iter().map(held).collect();
            (vec![(1, candles.len())], vec![all])
        };
        Self {
            setup: Setup {
                trade_from: None,
                ..case.setup.clone()
            },
            candles,
            slots,
            groups,
        }
    }

    /// The same trades at random places, in random order, none overlapping.
    fn shuffle(&self, rng: &mut Xoshiro256) -> Timetable {
        let mut slots = self.slots.clone();
        let mut steps = Vec::new();
        for (at, group) in self.groups.iter().enumerate() {
            // A slot no other group has.
            let other = at + rng.below(slots.len() - at);
            slots.swap(at, other);
            let (start, end) = slots[at];
            let mut trades = group.clone();
            for at in (1..trades.len()).rev() {
                trades.swap(at, rng.below(at + 1));
            }
            let held: usize = trades.iter().map(|trade| trade.2).sum();
            let free = end.saturating_sub(start).saturating_sub(held);
            let mut gaps: Vec<usize> = trades.iter().map(|_| rng.below(free + 1)).collect();
            gaps.sort_unstable();
            let mut used = start;
            for ((side, units, candles), gap) in trades.into_iter().zip(gaps) {
                let enter = used + gap;
                used += candles;
                // A day shorter than the trade's own ends it early.
                if enter < end {
                    steps.push(Step {
                        enter,
                        leave: (enter + candles).min(end),
                        side,
                        units,
                    });
                }
            }
        }
        steps.sort_unstable_by_key(|step| step.enter);
        Timetable {
            steps,
            next: 0,
            leave: None,
        }
    }
}

/// One trade to make: at the open of candle `enter`, until that of `leave`.
struct Step {
    enter: usize,
    leave: usize,
    side: Side,
    units: u64,
}

/// Enters and leaves at fixed candles.
struct Timetable {
    steps: Vec<Step>,
    next: usize,
    /// The candle to leave the open trade at.
    leave: Option<usize>,
}

impl Strategy for Timetable {
    fn decide(&mut self, view: &View<'_>) -> Vec<Request> {
        let coming = view.candles().len();
        let mut requests = Vec::new();
        if self.leave.is_some_and(|leave| leave <= coming) {
            self.leave = None;
            if view.position().is_some() {
                requests.push(Request::Close(format!("out{}", self.next)));
            }
        }
        if let Some(step) = self.steps.get(self.next)
            && step.enter <= coming
        {
            self.next += 1;
            self.leave = Some(step.leave);
            requests.push(Request::Place(Order::market(
                &format!("in{}", self.next),
                step.side,
                Quantity::Units(step.units),
            )));
        }
        requests
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against SciPy's `scipy.stats.t.sf`.
    #[test]
    fn the_t_tail_matches_scipy() {
        for (t, freedom, tail) in TAILS {
            let got = luck_of(t, freedom);
            assert!(
                (got - tail).abs() <= 1e-10 * tail,
                "t {t}, {freedom}: {got} against {tail}"
            );
        }
        assert_eq!(luck_of(f64::INFINITY, 5.0), 0.0);
        assert_eq!(luck_of(f64::NEG_INFINITY, 5.0), 1.0);
    }

    const TAILS: [(f64, f64, f64); 10] = [
        (0.0, 5.0, 0.5),
        (1.0, 1.0, 0.250_000_000_000_000_06),
        (1.812_461, 10.0, 0.050_000_010_018_875_03),
        (2.5, 3.0, 0.043_853_323_504_032_78),
        (-1.2, 20.0, 0.877_919_196_157_953_8),
        (4.0, 57.0, 9.230_141_478_121_663e-5),
        (6.0, 200.0, 4.557_560_174_405_173e-9),
        (8.0, 30.0, 3.132_911_237_850_379_5e-9),
        (0.3, 1000.0, 0.382_119_752_083_622_03),
        (3.0, 2499.0, 0.001_363_233_753_900_274_8),
    ];

    #[test]
    fn one_day_shows_nothing() {
        let day = [Decimal::ONE_HUNDRED];
        assert_eq!(DailyResult::of(&day).luck(), 1.0);
        assert_eq!(DailyResult::of(&day).score(), 0.0);
    }

    #[test]
    fn empty_days_do_not_make_a_result_surer() {
        let days = [1, -1, 3, 2].map(Decimal::from);
        let mut padded = days.to_vec();
        padded.extend([Decimal::ZERO; 50]);
        assert_eq!(
            DailyResult::of(&days).luck(),
            DailyResult::of(&padded).luck()
        );
    }
}
