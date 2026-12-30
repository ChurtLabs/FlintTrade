//! The test a forecaster must pass.

use std::collections::BTreeMap;

use flinttrade_backtest::proof::{Dates, FoldPlan, SplitError, TryRecord, folds};
use rayon::prelude::*;
use time::Date;

use super::methods::answer;
use super::{DayWeekMonth, ForecastError, Forecaster, Method, Question, Weighted, miss};
use crate::ProveError;
use crate::forms::Forecast;
use crate::stats::{mean, mean_and_luck};

/// How a forecaster did against one simple average.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rivals {
    /// The average's miss.
    pub loss: f64,
    /// The chance of luck doing as well as the forecaster did against it.
    pub luck: f64,
    /// Whether the forecaster missed by less in both halves of the days.
    pub both_halves: bool,
}

/// One forecast on a day the forecaster had not seen, and what happened.
#[derive(Debug, Clone, PartialEq)]
pub struct Scored {
    /// The forecast.
    pub forecast: Forecast,
    /// The range that came.
    pub range: f64,
}

/// How a forecaster did on days it had not seen.
#[derive(Debug, Clone, PartialEq)]
pub struct Proof {
    /// The version used in each round, with the round's days.
    pub picks: Vec<(Dates, String)>,
    /// Days tested.
    pub days: usize,
    /// Its mean miss.
    pub loss: f64,
    /// Against the exponentially weighted average.
    pub weighted: Rivals,
    /// Against the average of day, week and month.
    pub day_week_month: Rivals,
    /// The largest chance of luck accepted, after counting every version.
    pub luck_mark: f64,
    /// Versions tried so far.
    pub tries: u64,
    /// The share of ranges between its low and its high; 0.8 is honest.
    pub inside: f64,
    /// The mean squared error of its odds of a big move.
    pub odds_error: f64,
    /// The same error for odds that are always the usual share of big moves.
    pub plain_odds_error: f64,
    /// Every forecast, in order. Those are honest inputs for a later model,
    /// because none was made by a rule that had seen its day.
    pub forecasts: Vec<Scored>,
}

impl Proof {
    /// Whether it passed every one of [`checks`](Self::checks).
    #[must_use]
    pub fn passed(&self) -> bool {
        self.checks().iter().all(|(_, passed)| *passed)
    }

    /// Each check, in words, and whether it passed.
    #[must_use]
    pub fn checks(&self) -> [(&'static str, bool); 4] {
        let beaten = |rival: Rivals| self.loss < rival.loss && rival.luck <= self.luck_mark;
        [
            (
                "missed by less than the weighted average, by more than luck",
                beaten(self.weighted),
            ),
            (
                "missed by less than the day, week and month average, by more than luck",
                beaten(self.day_week_month),
            ),
            (
                "did so in both halves of the days",
                self.weighted.both_halves && self.day_week_month.both_halves,
            ),
            (
                "gave better odds than the usual share of big moves",
                self.odds_error < self.plain_odds_error,
            ),
        ]
    }
}

/// The name forecasters are counted under in the record of tries.
#[must_use]
pub fn idea(name: &str) -> String {
    format!("forecaster: {name}")
}

/// Tests `versions` on later days than they learned from, round by round. In
/// each round every version learns from the earlier days, and the one that
/// missed least on the last of those makes the forecasts. Days from `sealed`
/// on are left alone.
///
/// # Errors
///
/// [`ProveError`]. Nothing is learned unless the tries were recorded.
pub fn prove(
    name: &str,
    questions: &[Question],
    versions: &[Box<dyn Method>],
    plan: &FoldPlan,
    sealed: Date,
    record: &mut impl TryRecord,
) -> Result<Proof, ProveError> {
    let open = finished(questions, |day| day < sealed);
    let mut days: Vec<Date> = open.iter().map(|question| question.day).collect();
    days.dedup();
    let rounds = folds(&days, plan)?;
    let names: Vec<&str> = versions.iter().map(|version| version.name()).collect();
    crate::check_names(&names)?;
    let tries = record.record(&idea(name), &names)?;

    let results = rounds
        .par_iter()
        .map(|round| {
            let past = between(&open, round.train);
            let test = between(&open, round.test);
            let learned = versions
                .par_iter()
                .map(|version| Forecaster::learn(version.as_ref(), past))
                .collect::<Result<Vec<_>, _>>()?;
            let best = learned
                .iter()
                .min_by(|a, b| a.loss.total_cmp(&b.loss))
                .ok_or(ForecastError::TooFewDays)?;
            let simple = simple_misses(past, test)?;
            Ok((
                round.test,
                best.version.clone(),
                judged(best, test, simple)?,
            ))
        })
        .collect::<Result<Vec<_>, ForecastError>>()?;
    let mut picks = Vec::new();
    let mut all = Vec::new();
    for (days, version, judged) in results {
        picks.push((days, version));
        all.extend(judged);
    }
    Ok(proof(picks, all, tries))
}

/// What the two simple averages would have forecast for days they had not
/// seen, round by round, the better one so far making each round's. They are
/// honest inputs for a later model while no forecaster has passed. No result
/// is told, so it counts as no try. Days from `sealed` on are left alone.
///
/// # Errors
///
/// When there are too few days.
pub fn averages(
    questions: &[Question],
    plan: &FoldPlan,
    sealed: Date,
) -> Result<Vec<Forecast>, ProveError> {
    let open = finished(questions, |day| day < sealed);
    let mut days: Vec<Date> = open.iter().map(|question| question.day).collect();
    days.dedup();
    let rounds = folds(&days, plan)?
        .par_iter()
        .map(|round| {
            let past = between(&open, round.train);
            let weighted = Forecaster::learn(&Weighted, past)?;
            let har = Forecaster::learn(&DayWeekMonth, past)?;
            let better = if har.loss < weighted.loss {
                har
            } else {
                weighted
            };
            better.forecast(between(&open, round.test))
        })
        .collect::<Result<Vec<_>, ForecastError>>()?;
    Ok(rounds.into_iter().flatten().flatten().collect())
}

/// Tests one version on the sealed days, once. The look is used up before
/// anything runs.
///
/// # Errors
///
/// On a second look, or when the model fails.
pub fn sealed_check(
    name: &str,
    questions: &[Question],
    version: &dyn Method,
    sealed: Date,
    record: &mut impl TryRecord,
) -> Result<Proof, ProveError> {
    record.open_sealed(&idea(name), version.name(), sealed)?;
    let past = finished(questions, |day| day < sealed);
    let test = finished(questions, |day| day >= sealed);
    let (Some(first), Some(last)) = (test.first(), test.last()) else {
        return Err(SplitError::TooFewDays.into());
    };
    let days = Dates {
        from: first.day,
        to: last.day,
    };
    let forecaster = Forecaster::learn(version, &past)?;
    let judged = judged(&forecaster, &test, simple_misses(&past, &test)?)?;
    // One version, one look: nothing to correct for.
    Ok(proof(vec![(days, version.name().to_owned())], judged, 1))
}

/// The questions with answers on the days that fit, sorted by day.
fn finished(questions: &[Question], fits: impl Fn(Date) -> bool) -> Vec<&Question> {
    let mut out: Vec<&Question> = questions
        .iter()
        .filter(|question| question.answer.is_some() && fits(question.day))
        .collect();
    out.sort_by_key(|question| question.day);
    out
}

fn between<'a, 'q>(sorted: &'a [&'q Question], dates: Dates) -> &'a [&'q Question] {
    let start = sorted.partition_point(|question| question.day < dates.from);
    let end = sorted.partition_point(|question| question.day <= dates.to);
    &sorted[start..end]
}

/// How far each simple average missed on each test question.
fn simple_misses(past: &[&Question], test: &[&Question]) -> Result<Vec<[f64; 2]>, ForecastError> {
    let one = Weighted.learn(past)?.variances(test)?;
    let two = DayWeekMonth.learn(past)?.variances(test)?;
    Ok(test
        .iter()
        .zip(one.into_iter().zip(two))
        .map(|(question, (one, two))| {
            let real = answer(question);
            [miss(real, one), miss(real, two)]
        })
        .collect())
}

struct Judged {
    scored: Scored,
    miss: f64,
    simple: [f64; 2],
}

fn judged(
    forecaster: &Forecaster,
    test: &[&Question],
    simple: Vec<[f64; 2]>,
) -> Result<Vec<Judged>, ForecastError> {
    let forecasts = forecaster.forecast(test)?;
    Ok(test
        .iter()
        .zip(forecasts)
        .zip(simple)
        .filter_map(|((question, forecast), simple)| {
            let (forecast, real) = (forecast?, question.answer?);
            Some(Judged {
                miss: miss(real.variance, forecast.variance),
                scored: Scored {
                    forecast,
                    range: real.range,
                },
                simple,
            })
        })
        .collect())
}

fn proof(picks: Vec<(Dates, String)>, all: Vec<Judged>, tries: u64) -> Proof {
    // Prices move together and the hours of a day overlap, so a day counts
    // once, as the mean of its questions.
    let mut by_day: BTreeMap<Date, Vec<&Judged>> = BTreeMap::new();
    for one in &all {
        by_day.entry(one.scored.forecast.day).or_default().push(one);
    }
    let daily = |loss: &dyn Fn(&Judged) -> f64| -> Vec<f64> {
        by_day
            .values()
            .map(|day| mean(day.iter().map(|one| loss(one))))
            .collect()
    };
    let own = daily(&|one| one.miss);
    let rival = |at: usize| {
        let theirs = daily(&|one| one.simple[at]);
        let gains: Vec<f64> = theirs.iter().zip(&own).map(|(a, b)| a - b).collect();
        let (first, second) = gains.split_at(gains.len() / 2);
        Rivals {
            loss: mean(theirs),
            luck: mean_and_luck(&gains).1,
            both_halves: [first, second]
                .iter()
                .all(|half| mean(half.iter().copied()) > 0.0),
        }
    };
    let (weighted, day_week_month) = (rival(0), rival(1));
    let scored = || all.iter().map(|one| &one.scored);
    let big = |one: &Scored| f64::from(u8::from(one.range > one.forecast.big_move));
    let share = |yes: bool| f64::from(u8::from(yes));
    Proof {
        picks,
        days: by_day.len(),
        loss: mean(own.iter().copied()),
        weighted,
        day_week_month,
        luck_mark: 0.05 / tries.max(1) as f64,
        tries,
        inside: mean(scored().map(|one| {
            share(one.range >= one.forecast.range_low && one.range <= one.forecast.range_high)
        })),
        odds_error: mean(scored().map(|one| (one.forecast.big_move_odds - big(one)).powi(2))),
        plain_odds_error: mean(scored().map(|one| (super::BIG - big(one)).powi(2))),
        forecasts: all.iter().map(|one| one.scored.clone()).collect(),
    }
}
