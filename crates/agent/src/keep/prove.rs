//! The test a model must pass before it may change open trades.

use std::collections::BTreeMap;

use flinttrade_backtest::monte_carlo::Xoshiro256;
use flinttrade_backtest::proof::{Dates, FoldPlan, SplitError, TryRecord, folds};
use rayon::prelude::*;
use time::Date;

use super::{KeepError, Method, Moment, Past};
use crate::ProveError;
use crate::forms::Act;
use crate::stats::{mean, mean_and_luck};

/// The fewest trades it must change before it can pass.
const FEWEST_CHANGED: usize = 30;
/// Random changes to compare with.
const DRAWS: u32 = 999;

/// How a model did on trades it had not seen.
#[derive(Debug, Clone, PartialEq)]
pub struct Proof {
    /// The version used in each round, with the round's days.
    pub picks: Vec<(Dates, String)>,
    /// Trades it was asked about.
    pub asked: usize,
    /// Trades it closed early.
    pub left: usize,
    /// Trades whose stop it brought nearer.
    pub tightened: usize,
    /// The mean result of every trade after its changes, as a share of the
    /// money used.
    pub gain: f64,
    /// The mean result had it changed nothing.
    pub gain_alone: f64,
    /// The chance of luck making the changes help this much.
    pub luck_against_alone: f64,
    /// The share of random changes, as many of each kind, that did as well.
    pub random_share: f64,
    /// The largest chance of luck accepted, after counting every version.
    pub luck_mark: f64,
    /// Versions tried so far.
    pub tries: u64,
}

impl Proof {
    /// Whether it passed every one of [`checks`](Self::checks). It says
    /// nothing about whether the playbook itself makes money.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.checks().iter().all(|(_, passed)| *passed)
    }

    /// Each check, in words, and whether it passed.
    #[must_use]
    pub fn checks(&self) -> [(&'static str, bool); 3] {
        [
            (
                "changed enough trades",
                self.left + self.tightened >= FEWEST_CHANGED,
            ),
            (
                "did better than leaving every trade alone, by more than luck",
                self.luck_against_alone <= self.luck_mark,
            ),
            (
                "did better than changing as many at random",
                self.random_share <= 0.05,
            ),
        ]
    }
}

/// One trade, and what its first change did for it.
struct Kept<'p> {
    trade: &'p Past,
    act: Act,
    better: f64,
}

/// What `act` at `moment` adds to the trade's own result. Tightening where
/// there is no room for it changes nothing.
fn better(trade: &Past, moment: &Moment, act: Act) -> Option<f64> {
    match act {
        Act::Hold => None,
        Act::Leave => Some(moment.leave - trade.gain),
        Act::Tighten => Some(moment.tighten? - trade.gain),
    }
}

fn idea(name: &str) -> String {
    format!("open trades: {name}")
}

/// Tests `versions` on later days than they learned from, round by round. In
/// each round every version learns from the earlier trades, and the one whose
/// changes helped most on the last fifth of those is used. Trades opened from
/// `sealed` on, or still open then, are left alone.
///
/// # Errors
///
/// [`ProveError`]. Nothing is learned unless the tries were recorded.
pub fn prove(
    name: &str,
    past: &[Past],
    versions: &[Box<dyn Method>],
    plan: &FoldPlan,
    sealed: Date,
    record: &mut impl TryRecord,
) -> Result<Proof, ProveError> {
    let open = asked_about(past, |trade| trade.ended_on < sealed);
    let mut days: Vec<Date> = open.iter().map(|trade| trade.day).collect();
    days.dedup();
    let rounds = folds(&days, plan)?;
    let names: Vec<&str> = versions.iter().map(|version| version.name()).collect();
    crate::check_names(&names)?;
    let tries = record.record(&idea(name), &names)?;

    let results = rounds
        .par_iter()
        .map(|round| {
            let before = ended_before(between(&open, round.train), round.test.from);
            let best = best(versions, &before)?;
            let kept = keep(best, &before, between(&open, round.test))?;
            Ok((round.test, best.name().to_owned(), kept))
        })
        .collect::<Result<Vec<_>, KeepError>>()?;
    let mut picks = Vec::new();
    let mut all = Vec::new();
    for (days, version, kept) in results {
        picks.push((days, version));
        all.extend(kept);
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
    past: &[Past],
    version: &dyn Method,
    sealed: Date,
    record: &mut impl TryRecord,
) -> Result<Proof, ProveError> {
    record.open_sealed(&idea(name), version.name(), sealed)?;
    let before = asked_about(past, |trade| trade.ended_on < sealed);
    let test = asked_about(past, |trade| trade.day >= sealed);
    let (Some(first), Some(last)) = (test.first(), test.last()) else {
        return Err(SplitError::TooFewDays.into());
    };
    let days = Dates {
        from: first.day,
        to: last.day,
    };
    let kept = keep(version, &before, &test)?;
    Ok(proof(vec![(days, version.name().to_owned())], &kept, 1))
}

fn asked_about(past: &[Past], fits: impl Fn(&Past) -> bool) -> Vec<&Past> {
    let mut out: Vec<&Past> = past
        .iter()
        .filter(|trade| !trade.moments.is_empty() && fits(trade))
        .collect();
    out.sort_by_key(|trade| trade.day);
    out
}

fn ended_before<'p>(trades: &[&'p Past], day: Date) -> Vec<&'p Past> {
    let over = |trade: &&&Past| trade.ended_on < day;
    trades.iter().filter(over).copied().collect()
}

fn between<'a, 'p>(sorted: &'a [&'p Past], dates: Dates) -> &'a [&'p Past] {
    let start = sorted.partition_point(|trade| trade.day < dates.from);
    let end = sorted.partition_point(|trade| trade.day <= dates.to);
    &sorted[start..end]
}

/// The version whose changes helped most on trades held back from it.
fn best<'v>(versions: &'v [Box<dyn Method>], past: &[&Past]) -> Result<&'v dyn Method, KeepError> {
    let day = past
        .get(past.len() * 4 / 5)
        .ok_or(KeepError::TooFewTrades)?
        .day;
    let (early, late) = past.split_at(past.partition_point(|trade| trade.day < day));
    let early = ended_before(early, day);
    let mut best: Option<(f64, &dyn Method)> = None;
    for version in versions {
        let kept = keep(version.as_ref(), &early, late)?;
        let helped: f64 = kept.iter().map(|one| one.better).sum();
        if best.is_none_or(|(most, _)| helped > most) {
            best = Some((helped, version.as_ref()));
        }
    }
    best.map(|(_, version)| version)
        .ok_or(KeepError::TooFewTrades)
}

fn keep<'p>(
    version: &dyn Method,
    before: &[&Past],
    test: &[&'p Past],
) -> Result<Vec<Kept<'p>>, KeepError> {
    let facts: Vec<_> = test
        .iter()
        .flat_map(|trade| trade.moments.iter().map(|moment| moment.facts))
        .collect();
    let acts = version.learn(before)?.acts(&facts)?;
    if acts.len() != facts.len() {
        return Err(KeepError::MissingAnswers);
    }
    let mut acts = acts.into_iter();
    Ok(test
        .iter()
        .map(|&trade| {
            let answers: Vec<Act> = acts.by_ref().take(trade.moments.len()).collect();
            let first = trade
                .moments
                .iter()
                .zip(answers)
                .find_map(|(moment, act)| Some((act, better(trade, moment, act)?)));
            let (act, better) = first.unwrap_or((Act::Hold, 0.0));
            Kept { trade, act, better }
        })
        .collect())
}

fn proof(picks: Vec<(Dates, String)>, all: &[Kept<'_>], tries: u64) -> Proof {
    // Trades of one day rise and fall together, so a day counts once.
    let mut by_day: BTreeMap<Date, f64> = BTreeMap::new();
    for one in all {
        *by_day.entry(one.trade.day).or_default() += one.better;
    }
    let helped: Vec<f64> = by_day.into_values().collect();
    let count = |act: Act| all.iter().filter(|one| one.act == act).count();
    let gain_alone = mean(all.iter().map(|one| one.trade.gain));
    Proof {
        picks,
        asked: all.len(),
        left: count(Act::Leave),
        tightened: count(Act::Tighten),
        gain: gain_alone + mean(all.iter().map(|one| one.better)),
        gain_alone,
        luck_against_alone: mean_and_luck(&helped).1,
        random_share: random_share(all),
        luck_mark: 0.05 / tries.max(1) as f64,
        tries,
    }
}

/// How often as many changes of each kind, to random trades at random
/// moments, help at least as much.
fn random_share(all: &[Kept<'_>]) -> f64 {
    let acts: Vec<Act> = all
        .iter()
        .map(|one| one.act)
        .filter(|act| *act != Act::Hold)
        .collect();
    if acts.is_empty() {
        return 1.0;
    }
    let helped: f64 = all.iter().map(|one| one.better).sum();
    let mut order: Vec<&Past> = all.iter().map(|one| one.trade).collect();
    let mut random = Xoshiro256::new(1);
    let mut as_good = 1_u32;
    for _ in 0..DRAWS {
        let mut sum = 0.0;
        for (at, act) in acts.iter().enumerate() {
            let other = at + random.below(order.len() - at);
            order.swap(at, other);
            let trade = order[at];
            let moment = &trade.moments[random.below(trade.moments.len())];
            sum += better(trade, moment, *act).unwrap_or(0.0);
        }
        as_good += u32::from(sum >= helped);
    }
    f64::from(as_good) / f64::from(DRAWS + 1)
}
