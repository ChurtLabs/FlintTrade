//! The test a chooser must pass.

use std::collections::BTreeMap;

use flinttrade_backtest::monte_carlo::Xoshiro256;
use flinttrade_backtest::proof::{Dates, FoldPlan, SplitError, TryRecord, folds};
use rayon::prelude::*;
use time::Date;

use super::{Case, ChooseError, Method, Odds, won};
use crate::ProveError;
use crate::stats::{mean, mean_and_luck};

/// The fewest trades a chooser must take before it can pass.
const FEWEST_TAKEN: usize = 30;
/// Random choices to compare with.
const DRAWS: u32 = 999;

/// How a chooser did on trades it had not seen.
#[derive(Debug, Clone, PartialEq)]
pub struct Proof {
    /// The version used in each round, with the round's days.
    pub picks: Vec<(Dates, String)>,
    /// Trades it was asked about.
    pub asked: usize,
    /// Trades it took.
    pub taken: usize,
    /// The mean gain after costs of the trades it took, as a share of the
    /// money used; 0 when it took none.
    pub gain_taken: f64,
    /// The mean gain of every trade.
    pub gain_all: f64,
    /// The chance of luck making the taken trades pay this well.
    pub luck_of_gain: f64,
    /// The chance of luck beating every trade by this much.
    pub luck_against_all: f64,
    /// The share of random choices, of as many trades, that did as well.
    pub random_share: f64,
    /// The largest chance of luck accepted, after counting every version.
    pub luck_mark: f64,
    /// Versions tried so far.
    pub tries: u64,
    /// The mean squared error of its odds.
    pub odds_error: f64,
    /// The same error for always giving the share of past trades that won.
    pub plain_odds_error: f64,
}

impl Proof {
    /// Whether it passed every one of [`checks`](Self::checks).
    #[must_use]
    pub fn passed(&self) -> bool {
        self.checks().iter().all(|(_, passed)| *passed)
    }

    /// Each check, in words, and whether it passed.
    #[must_use]
    pub fn checks(&self) -> [(&'static str, bool); 5] {
        [
            ("took enough trades", self.taken >= FEWEST_TAKEN),
            (
                "made money after costs, by more than luck",
                self.gain_taken > 0.0 && self.luck_of_gain <= self.luck_mark,
            ),
            (
                "did better than taking every trade, by more than luck",
                self.luck_against_all <= self.luck_mark,
            ),
            (
                "did better than taking as many at random",
                self.random_share <= 0.05,
            ),
            (
                "gave better odds than the usual share of winners",
                self.odds_error < self.plain_odds_error,
            ),
        ]
    }
}

/// One trade it was asked about, and what came of it.
struct Asked {
    day: Date,
    odds: Odds,
    plain: f64,
    gain: f64,
}

/// The name choosers are counted under in the record of tries.
#[must_use]
pub fn idea(name: &str) -> String {
    format!("chooser: {name}")
}

/// Tests `versions` on later days than they learned from, round by round. In
/// each round every version learns from the earlier trades, and the one whose
/// choices gained most on the last fifth of those makes the choices. Days
/// from `sealed` on are left alone.
///
/// # Errors
///
/// [`ProveError`]. Nothing is learned unless the tries were recorded.
pub fn prove(
    name: &str,
    cases: &[Case],
    versions: &[Box<dyn Method>],
    plan: &FoldPlan,
    sealed: Date,
    record: &mut impl TryRecord,
) -> Result<Proof, ProveError> {
    let open = finished(cases, |day| day < sealed);
    let mut days: Vec<Date> = open.iter().map(|case| case.day).collect();
    days.dedup();
    let rounds = folds(&days, plan)?;
    let names: Vec<&str> = versions.iter().map(|version| version.name()).collect();
    crate::check_names(&names)?;
    let tries = record.record(&idea(name), &names)?;

    let results = rounds
        .par_iter()
        .map(|round| {
            let past = ended_before(between(&open, round.train), round.test.from);
            let test = between(&open, round.test);
            let best = best(versions, &past)?;
            let asked = answers(best, &past, test)?;
            Ok((round.test, best.name().to_owned(), asked))
        })
        .collect::<Result<Vec<_>, ChooseError>>()?;
    let mut picks = Vec::new();
    let mut all = Vec::new();
    for (days, version, asked) in results {
        picks.push((days, version));
        all.extend(asked);
    }
    Ok(proof(picks, &all, tries))
}

/// Tests one version on the sealed days, once. The look is used up before
/// anything runs.
///
/// # Errors
///
/// On a second look, or when the model fails.
pub fn sealed_check(
    name: &str,
    cases: &[Case],
    version: &dyn Method,
    sealed: Date,
    record: &mut impl TryRecord,
) -> Result<Proof, ProveError> {
    record.open_sealed(&idea(name), version.name(), sealed)?;
    let past = ended_before(&finished(cases, |day| day < sealed), sealed);
    let test = finished(cases, |day| day >= sealed);
    let (Some(first), Some(last)) = (test.first(), test.last()) else {
        return Err(SplitError::TooFewDays.into());
    };
    let days = Dates {
        from: first.day,
        to: last.day,
    };
    let asked = answers(version, &past, &test)?;
    Ok(proof(vec![(days, version.name().to_owned())], &asked, 1))
}

fn finished(cases: &[Case], fits: impl Fn(Date) -> bool) -> Vec<&Case> {
    let mut out: Vec<&Case> = cases
        .iter()
        .filter(|case| case.ended.is_some() && fits(case.day))
        .collect();
    out.sort_by_key(|case| (case.day, case.known_at));
    out
}

/// The trades already over when `day` began. One held for weeks can end inside
/// the days it would then be tested on.
fn ended_before<'c>(cases: &[&'c Case], day: Date) -> Vec<&'c Case> {
    let over = |case: &&&Case| case.ended.is_some_and(|ended| ended.on < day);
    cases.iter().filter(over).copied().collect()
}

fn between<'a, 'c>(sorted: &'a [&'c Case], dates: Dates) -> &'a [&'c Case] {
    let start = sorted.partition_point(|case| case.day < dates.from);
    let end = sorted.partition_point(|case| case.day <= dates.to);
    &sorted[start..end]
}

/// The version whose choices gained most on trades held back from it.
fn best<'v>(
    versions: &'v [Box<dyn Method>],
    past: &[&Case],
) -> Result<&'v dyn Method, ChooseError> {
    let day = past
        .get(past.len() * 4 / 5)
        .ok_or(ChooseError::TooFewTrades)?
        .day;
    let (early, late) = past.split_at(past.partition_point(|case| case.day < day));
    let early = ended_before(early, day);
    let mut best: Option<(f64, &dyn Method)> = None;
    for version in versions {
        let gained: f64 = version
            .learn(&early)?
            .odds(late)?
            .iter()
            .zip(late)
            .filter(|(odds, _)| odds.take())
            .filter_map(|(_, case)| case.gain())
            .sum();
        if best.is_none_or(|(most, _)| gained > most) {
            best = Some((gained, version.as_ref()));
        }
    }
    best.map(|(_, version)| version)
        .ok_or(ChooseError::TooFewTrades)
}

fn answers(
    version: &dyn Method,
    past: &[&Case],
    test: &[&Case],
) -> Result<Vec<Asked>, ChooseError> {
    let odds = version.learn(past)?.odds(test)?;
    let plain = mean(past.iter().filter_map(|case| case.gain()).map(won));
    Ok(test
        .iter()
        .zip(odds)
        .filter_map(|(case, odds)| {
            Some(Asked {
                day: case.day,
                odds,
                plain,
                gain: case.gain()?,
            })
        })
        .collect())
}

fn proof(picks: Vec<(Dates, String)>, all: &[Asked], tries: u64) -> Proof {
    let gains: Vec<f64> = all.iter().map(|one| one.gain).collect();
    let took: Vec<bool> = all.iter().map(|one| one.odds.take()).collect();
    let taken = took.iter().filter(|took| **took).count();
    let gained: f64 = gains
        .iter()
        .zip(&took)
        .filter(|(_, t)| **t)
        .map(|(g, _)| g)
        .sum();

    // Trades of one day rise and fall together, so a day counts once.
    let mut by_day: BTreeMap<Date, [f64; 2]> = BTreeMap::new();
    for one in all {
        let day = by_day.entry(one.day).or_default();
        if one.odds.take() {
            day[0] += one.gain;
        }
        day[1] += one.gain;
    }
    let own: Vec<f64> = by_day.values().map(|day| day[0]).collect();
    let better: Vec<f64> = by_day.values().map(|day| day[0] - day[1]).collect();
    let error = |odds: &dyn Fn(&Asked) -> f64| {
        mean(all.iter().map(|one| (odds(one) - won(one.gain)).powi(2)))
    };
    Proof {
        picks,
        asked: all.len(),
        taken,
        gain_taken: if taken == 0 {
            0.0
        } else {
            gained / taken as f64
        },
        gain_all: mean(gains.iter().copied()),
        luck_of_gain: if taken == 0 {
            1.0
        } else {
            mean_and_luck(&own).1
        },
        luck_against_all: mean_and_luck(&better).1,
        random_share: random_share(gains, taken, gained),
        luck_mark: 0.05 / tries.max(1) as f64,
        tries,
        odds_error: error(&|one| one.odds.win),
        plain_odds_error: error(&|one| one.plain),
    }
}

/// How often `taken` trades picked at random gain at least `gained`.
fn random_share(mut gains: Vec<f64>, taken: usize, gained: f64) -> f64 {
    if taken == 0 || taken == gains.len() {
        return 1.0;
    }
    let mut random = Xoshiro256::new(1);
    let mut as_good = 1_u32;
    for _ in 0..DRAWS {
        for at in 0..taken {
            let other = at + random.below(gains.len() - at);
            gains.swap(at, other);
        }
        as_good += u32::from(gains[..taken].iter().sum::<f64>() >= gained);
    }
    f64::from(as_good) / f64::from(DRAWS + 1)
}
