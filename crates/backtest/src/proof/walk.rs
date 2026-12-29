//! Picking on earlier dates and trading on later ones.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::Decimal;
use rayon::prelude::*;
use time::Date;

use super::chance::DailyResult;
use super::folds::{Dates, Fold, FoldPlan, folds};
use super::{Case, ProofError, TryRecord, Version, within};
use crate::money;
use crate::replay::{PlayError, Replay, Setup, Trade};

/// The version picked for one round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pick {
    /// The dates.
    pub fold: Fold,
    /// Its place among the versions.
    pub version: usize,
}

/// What was picked for each round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Walk {
    /// The rounds, in order.
    pub picks: Vec<Pick>,
    /// How many different versions this playbook has tried so far, over all
    /// time.
    pub tries: u64,
}

/// What trading on the tested dates came to, over every case.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Outcome {
    /// Every trade. One still open when its dates ended counts as closed at
    /// the last price, or a slow strategy would be judged by its losers.
    pub trades: Vec<Trade>,
    /// The change in money on each tested day, days without a trade included.
    pub daily: BTreeMap<Date, Decimal>,
    /// Profit after charges.
    pub net: Decimal,
    /// How many of the trades were still open when their dates ended. They
    /// have no cost of closing.
    pub unfinished: usize,
    /// Fills charged at a later day's rates, because none are known for
    /// theirs.
    pub estimated_charges: usize,
    /// Stops taken in a candle that also held the target.
    pub assumed_worst: usize,
    /// Intraday positions closed at an old price because nothing traded.
    pub untraded_closes: usize,
    /// Fills whose brokerage is not known, so their costs are too low.
    pub brokerage_left_out: usize,
    /// Fills older than the broker's price they were charged.
    pub later_brokerage: usize,
    /// Candles without a trade that a strategy file was not shown.
    pub hidden_candles: usize,
}

/// Picks a version for each round and records every one of them as tried.
/// The best version is the one whose days on the earlier dates gained most
/// for how much they varied; the first one wins a tie.
///
/// # Errors
///
/// [`ProofError`] when the dates cannot be split, a run fails, or the tries
/// cannot be recorded. Nothing is run unless they were.
pub fn walk_forward(
    playbook: &str,
    cases: &[Case],
    versions: &[Version],
    plan: &FoldPlan,
    record: &mut impl TryRecord,
) -> Result<Walk, ProofError> {
    if versions.is_empty() {
        return Err(ProofError::NoVersions);
    }
    let mut names = BTreeSet::new();
    for version in versions {
        if !names.insert(version.name()) {
            return Err(ProofError::RepeatedVersion(version.name().to_owned()));
        }
    }
    let days: BTreeSet<Date> = cases
        .iter()
        .flat_map(|case| case.candles.iter().map(|candle| candle.open_at.date()))
        .collect();
    let days: Vec<Date> = days.into_iter().collect();
    let folds = folds(&days, plan)?;

    let names: Vec<&str> = versions.iter().map(Version::name).collect();
    let tries = record.record(playbook, &names)?;

    let picks = folds
        .into_iter()
        .map(|fold| {
            let scores = versions
                .par_iter()
                .map(|version| {
                    trade(cases, version, fold.train, fold.train, &|_| ())
                        .map(|outcome| DailyResult::of(outcome.daily.values()).score())
                })
                .collect::<Result<Vec<f64>, PlayError>>()?;
            let mut best = 0;
            for (at, score) in scores.iter().enumerate() {
                if *score > scores[best] {
                    best = at;
                }
            }
            Ok(Pick {
                fold,
                version: best,
            })
        })
        .collect::<Result<Vec<_>, PlayError>>()?;
    Ok(Walk { picks, tries })
}

impl Walk {
    /// Trades each round's version on its later dates.
    ///
    /// # Errors
    ///
    /// When a run fails.
    pub fn outcome(&self, cases: &[Case], versions: &[Version]) -> Result<Outcome, PlayError> {
        self.outcome_with(cases, |pick| &versions[pick.version], &|_| ())
    }

    /// As [`Walk::outcome`], for any choice of version and any change to the
    /// setups.
    pub(super) fn outcome_with<'a>(
        &self,
        cases: &[Case],
        version: impl Fn(&Pick) -> &'a Version + Sync,
        change: &(dyn Fn(&mut Setup) + Sync),
    ) -> Result<Outcome, PlayError> {
        let rounds = self
            .picks
            .par_iter()
            .map(|pick| {
                trade(
                    cases,
                    version(pick),
                    Dates {
                        from: pick.fold.train.from,
                        to: pick.fold.test.to,
                    },
                    pick.fold.test,
                    change,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut all = Outcome::default();
        for round in rounds {
            all.add(round)?;
        }
        Ok(all)
    }
}

impl Walk {
    /// The picked versions' outcome for each round and, within it, each
    /// case.
    pub(super) fn by_case(
        &self,
        cases: &[Case],
        versions: &[Version],
    ) -> Result<Vec<Vec<Outcome>>, PlayError> {
        self.picks
            .par_iter()
            .map(|pick| {
                let shown = Dates {
                    from: pick.fold.train.from,
                    to: pick.fold.test.to,
                };
                cases
                    .iter()
                    .map(|case| {
                        trade(
                            std::slice::from_ref(case),
                            &versions[pick.version],
                            shown,
                            pick.fold.test,
                            &|_| (),
                        )
                    })
                    .collect()
            })
            .collect()
    }
}

impl Outcome {
    pub(super) fn add(&mut self, other: Self) -> Result<(), PlayError> {
        self.trades.extend(other.trades);
        for (day, change) in other.daily {
            add_to(self.daily.entry(day).or_default(), change)?;
        }
        add_to(&mut self.net, other.net)?;
        self.unfinished += other.unfinished;
        self.estimated_charges += other.estimated_charges;
        self.assumed_worst += other.assumed_worst;
        self.untraded_closes += other.untraded_closes;
        self.brokerage_left_out += other.brokerage_left_out;
        self.later_brokerage += other.later_brokerage;
        self.hidden_candles += other.hidden_candles;
        Ok(())
    }

    /// The outcome of one run that traded from `from` on.
    fn of(replay: Replay, capital: Decimal, from: Date) -> Result<Self, PlayError> {
        let mut daily: BTreeMap<Date, Decimal> = BTreeMap::new();
        let mut before = capital;
        for (at, equity) in replay.equity {
            if at.date() >= from {
                let change = money::sub(equity, before).ok_or(PlayError::Overflow)?;
                add_to(daily.entry(at.date()).or_default(), change)?;
            }
            before = equity;
        }
        let mut trades = replay.trades;
        let unfinished = usize::from(replay.unfinished.is_some());
        trades.extend(replay.unfinished);
        Ok(Self {
            trades,
            daily,
            net: replay.net,
            unfinished,
            estimated_charges: replay.estimated_charges,
            assumed_worst: replay.assumed_worst,
            untraded_closes: replay.untraded_closes,
            brokerage_left_out: replay.brokerage_left_out,
            later_brokerage: replay.later_brokerage,
            hidden_candles: replay.hidden_candles,
        })
    }
}

fn add_to(total: &mut Decimal, more: Decimal) -> Result<(), PlayError> {
    *total = money::add(*total, more).ok_or(PlayError::Overflow)?;
    Ok(())
}

/// Runs a version over every case: it is shown `shown` and may trade on
/// `traded`, which ends on the same day.
pub(super) fn trade(
    cases: &[Case],
    version: &Version,
    shown: Dates,
    traded: Dates,
    change: &(dyn Fn(&mut Setup) + Sync),
) -> Result<Outcome, PlayError> {
    let mut all = Outcome::default();
    for case in cases {
        let candles = within(&case.candles, shown);
        if within(candles, traded).is_empty() {
            continue;
        }
        let mut setup = case.setup.clone();
        setup.trade_from = Some(traded.from);
        change(&mut setup);
        let replay = version.run(&setup, candles)?;
        all.add(Outcome::of(replay, setup.capital, traded.from)?)?;
    }
    Ok(all)
}
