//! The overnight run: tests new versions while the markets are closed.
//!
//! Each [`Challenger`] is one idea with a few versions. [`run`] tests them one
//! at a time, saves the [`Report`] after each, and starts nothing after the
//! deadline. It is held to a few new versions a week for each idea, because
//! the best of many tries looks good by luck.
//!
//! It never puts a version to use. Nothing here can: the run only returns a
//! report, a version that passed waits there for the user, and the sealed
//! dates stay shut, since the record it hands to a challenger refuses to open
//! them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use flinttrade_backtest::proof::{
    self, CheckKind, FoldPlan, Marks, RecordError, TryRecord, examine, walk_forward,
};
use flinttrade_backtest::replay::{Candle, Setup};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::tries::TryHistory;
use flinttrade_strategy::file::{SettingKind, SettingValue, StrategyFile};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use time::{Date, Time};

use crate::{ProveError, choose, forecast, forms};

/// New versions an idea may try in seven days.
pub const NEW_A_WEEK: usize = 5;
/// When the report is due, in India.
pub const REPORT_DUE: Time = time::macros::time!(07:00);

/// How long an idea with no new version rests before it is tested again on the
/// days that came since.
const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// When the run may start tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    from: IstDateTime,
    until: IstDateTime,
}

impl Window {
    /// From the moment the last market closes until the next one opens, or
    /// until [`REPORT_DUE`] on that day when that is earlier. `None` when
    /// that leaves no time.
    ///
    /// A test already running when the time is up runs to its end, so give the
    /// opening time of the earliest market the user trades.
    #[must_use]
    pub fn between(closed: IstDateTime, opens: IstDateTime) -> Option<Self> {
        let due = time::PrimitiveDateTime::new(opens.date(), REPORT_DUE)
            .assume_offset(time::macros::offset!(+5:30));
        let until = opens.min(IstDateTime::from_offset(due));
        (closed < until).then_some(Self {
            from: closed,
            until,
        })
    }

    /// Whether a test may start now.
    #[must_use]
    pub fn holds(self, now: IstDateTime) -> bool {
        self.from <= now && now < self.until
    }
}

/// One idea with its new versions.
pub trait Challenger {
    /// The name its tries are counted under.
    fn idea(&self) -> String;

    /// The name of every version it will try.
    fn versions(&self) -> Vec<String>;

    /// Tests them on days they had not seen. It may write only its own
    /// versions to `record`.
    ///
    /// # Errors
    ///
    /// When the test could not be done.
    fn test(&self, record: &mut dyn TryRecord) -> Result<Finding, ProveError>;
}

/// What one test found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// The version picked for the latest days.
    pub version: String,
    /// Each check, in words, and whether it passed.
    pub checks: Vec<(String, bool)>,
}

/// The one check of a strategy that never traded: with no trade, the others
/// have nothing to judge.
const TRADED: &str = "made a trade";

impl Finding {
    /// Whether it passed every check. A test without checks passes nothing.
    #[must_use]
    pub fn passed(&self) -> bool {
        !self.checks.is_empty() && self.checks.iter().all(|(_, passed)| *passed)
    }

    fn of(version: Option<&str>, checks: &[(&str, bool)]) -> Self {
        Self {
            version: version.unwrap_or_default().to_owned(),
            checks: checks
                .iter()
                .map(|(name, passed)| ((*name).to_owned(), *passed))
                .collect(),
        }
    }
}

/// How one test ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ending {
    /// It passed every check and waits for the user to look at it.
    Ready(Finding),
    /// It failed at least one check.
    Failed(Finding),
    /// It could not be done, for this reason.
    Broken(String),
}

/// One idea that was tested.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tested {
    /// The idea.
    pub idea: String,
    /// The versions it tried.
    pub versions: Vec<String>,
    /// How it ended.
    pub ending: Ending,
}

/// Why an idea was not tested tonight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Left {
    /// The markets were open, or the report was due.
    NoTime,
    /// The user stopped the run.
    Stopped,
    /// It would have tried too many new versions this week.
    WeekFull,
    /// It has no new version and was tested less than seven days ago.
    NothingNew,
}

/// What the night did, for the user to read in the morning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// When the run began.
    pub began: IstDateTime,
    /// When this report was last changed.
    pub updated: IstDateTime,
    /// Whether the run is over.
    pub finished: bool,
    /// The ideas tested, in order.
    pub tested: Vec<Tested>,
    /// The ideas left for another night, and why.
    pub left: Vec<(String, Left)>,
}

/// What the run needs from outside.
pub struct Night<'a> {
    /// When it may start tests.
    pub window: Window,
    /// The most new versions an idea may try in seven days, such as
    /// [`NEW_A_WEEK`].
    pub new_a_week: usize,
    /// When an idea was last tested to the end, if ever.
    pub last_tested: &'a dyn Fn(&str) -> Option<IstDateTime>,
    /// The time now.
    pub now: &'a dyn Fn() -> IstDateTime,
    /// Whether the user pressed stop.
    pub stopped: &'a dyn Fn() -> bool,
    /// Keeps the report, after every test, so a night cut short still has
    /// one.
    pub save: &'a mut dyn FnMut(&Report),
}

/// Runs the challengers one at a time and answers with the finished report.
///
/// # Errors
///
/// [`RecordError`] when the record of tries can't be read. Then nothing more
/// is tested, because the tries could not be counted.
pub fn run(
    challengers: &[Box<dyn Challenger>],
    record: &mut dyn TryHistory,
    night: Night<'_>,
) -> Result<Report, RecordError> {
    let began = (night.now)();
    let mut report = Report {
        began,
        updated: began,
        finished: false,
        tested: Vec::new(),
        left: Vec::new(),
    };
    for challenger in challengers {
        let now = (night.now)();
        let idea = challenger.idea();
        let versions = challenger.versions();
        let left = if (night.stopped)() {
            Some(Left::Stopped)
        } else if !night.window.holds(now) {
            Some(Left::NoTime)
        } else {
            let week = Week::of(&*record, &idea, now, night.new_a_week)?;
            let new: BTreeSet<&String> = versions.iter().filter(|v| !week.knows(v)).collect();
            let rested = (night.last_tested)(&idea)
                .is_none_or(|at| now.unix_millis() - at.unix_millis() >= WEEK_MS);
            if new.len() > week.room {
                Some(Left::WeekFull)
            } else if new.is_empty() && !versions.is_empty() && !rested {
                Some(Left::NothingNew)
            } else {
                None
            }
        };
        if let Some(left) = left {
            report.left.push((idea, left));
        } else {
            let mut own = OwnTries {
                record: &mut *record,
                idea: &idea,
                versions: &versions,
            };
            let ending = match challenger.test(&mut own) {
                Ok(finding) if finding.passed() => Ending::Ready(finding),
                Ok(finding) => Ending::Failed(finding),
                Err(error) => Ending::Broken(error.to_string()),
            };
            report.tested.push(Tested {
                idea,
                versions,
                ending,
            });
        }
        report.updated = (night.now)();
        (night.save)(&report);
    }
    report.finished = true;
    report.updated = (night.now)();
    (night.save)(&report);
    Ok(report)
}

/// What an idea has tried, and how much it may still try this week.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Week {
    known: BTreeSet<String>,
    /// How many new versions it may still try. Trying an old one again costs
    /// nothing, since it is counted already.
    pub room: usize,
}

impl Week {
    /// Looks `idea` up in the record, at `most` new versions in seven days.
    ///
    /// # Errors
    ///
    /// [`RecordError`] when the record can't be read.
    pub fn of(
        record: &dyn TryHistory,
        idea: &str,
        now: IstDateTime,
        most: usize,
    ) -> Result<Self, RecordError> {
        let tried = record.first_tries(idea)?;
        let since = now.unix_millis() - WEEK_MS;
        let recent = tried.iter().filter(|(_, at)| *at > since).count();
        Ok(Self {
            known: tried.into_iter().map(|(version, _)| version).collect(),
            room: most.saturating_sub(recent),
        })
    }

    /// Whether the idea has tried `version` before.
    #[must_use]
    pub fn knows(&self, version: &str) -> bool {
        self.known.contains(version)
    }

    /// `versions` without the new ones there is no room for. They wait for
    /// another week, in the same order.
    #[must_use]
    pub fn fit<T>(&self, versions: Vec<(String, T)>) -> Vec<(String, T)> {
        let mut room = self.room;
        versions
            .into_iter()
            .filter(|(name, _)| {
                self.knows(name) || room.checked_sub(1).map(|left| room = left).is_some()
            })
            .collect()
    }
}

/// The record a challenger sees. It takes only the versions the challenger
/// said it would try, and never opens the sealed dates.
struct OwnTries<'a> {
    record: &'a mut dyn TryHistory,
    idea: &'a str,
    versions: &'a [String],
}

impl TryRecord for OwnTries<'_> {
    fn record(&mut self, playbook: &str, versions: &[&str]) -> Result<u64, RecordError> {
        let known = |version: &&str| self.versions.iter().any(|own| own == version);
        if playbook != self.idea || !versions.iter().all(known) {
            return Err(RecordError::Failed(
                "the test tried something it had not named".into(),
            ));
        }
        self.record.record(playbook, versions)
    }

    fn open_sealed(&mut self, _: &str, _: &str, _: Date) -> Result<(), RecordError> {
        Err(RecordError::Failed(
            "only the user can open the sealed dates".into(),
        ))
    }
}

/// New forecasters.
pub struct Forecasters {
    /// The name they are counted under.
    pub name: String,
    /// The questions to learn from and to answer.
    pub questions: Vec<forecast::Question>,
    /// The versions.
    pub versions: Vec<Box<dyn forecast::Method>>,
    /// How to split the days.
    pub plan: FoldPlan,
    /// The first sealed day.
    pub sealed: Date,
}

impl Challenger for Forecasters {
    fn idea(&self) -> String {
        forecast::idea(&self.name)
    }

    fn versions(&self) -> Vec<String> {
        self.versions.iter().map(|v| v.name().to_owned()).collect()
    }

    fn test(&self, mut record: &mut dyn TryRecord) -> Result<Finding, ProveError> {
        let proof = forecast::prove(
            &self.name,
            &self.questions,
            &self.versions,
            &self.plan,
            self.sealed,
            &mut record,
        )?;
        let version = proof.picks.last().map(|(_, version)| version.as_str());
        Ok(Finding::of(version, &proof.checks()))
    }
}

/// New choosers for one playbook.
pub struct Choosers {
    /// The name they are counted under.
    pub name: String,
    /// The playbook's past trades.
    pub cases: Vec<choose::Case>,
    /// The versions.
    pub versions: Vec<Box<dyn choose::Method>>,
    /// How to split the days.
    pub plan: FoldPlan,
    /// The first sealed day.
    pub sealed: Date,
}

impl Challenger for Choosers {
    fn idea(&self) -> String {
        choose::idea(&self.name)
    }

    fn versions(&self) -> Vec<String> {
        self.versions.iter().map(|v| v.name().to_owned()).collect()
    }

    fn test(&self, mut record: &mut dyn TryRecord) -> Result<Finding, ProveError> {
        let proof = choose::prove(
            &self.name,
            &self.cases,
            &self.versions,
            &self.plan,
            self.sealed,
            &mut record,
        )?;
        let version = proof.picks.last().map(|(_, version)| version.as_str());
        Ok(Finding::of(version, &proof.checks()))
    }
}

/// New choosers for the trades of a saved strategy whose candles are shorter
/// than a day. Its trades and the forecasts are made only when it is tested.
/// The forecasts are the [simple averages'](forecast::averages), which are
/// the forecaster until a learned one passes.
pub struct StrategyChoosers {
    /// The strategy's idea.
    pub name: String,
    /// The strategy.
    pub file: StrategyFile,
    /// What it trades, with candles of its own size.
    pub markets: Vec<(Setup, Arc<[Candle]>)>,
    /// The forecaster's questions about each instrument's symbol.
    pub questions: Arc<[forecast::Question]>,
    /// How to split the days.
    pub plan: FoldPlan,
    /// The first sealed day.
    pub sealed: Date,
}

/// The averages need few days to learn from, and every day they take is one
/// less for the chooser.
const AVERAGES: FoldPlan = FoldPlan {
    train_days: 60,
    gap_days: 5,
    test_days: 60,
    anchored: true,
};

impl StrategyChoosers {
    /// The choosers, named after the strategy's rules as well: other rules
    /// make other trades to choose from.
    fn methods(&self) -> Vec<Box<dyn choose::Method>> {
        let id = forms::id(&self.file);
        let of = |method: Box<dyn choose::Method>| -> Box<dyn choose::Method> {
            Box::new(OfRules {
                name: format!("{}, for rules {}", method.name(), &id[..8]),
                method,
            })
        };
        vec![
            of(Box::new(choose::WideOrCalm)),
            of(Box::new(choose::Learned::new(0.5))),
        ]
    }

    /// The trades to choose from. `None` when the strategy never traded.
    fn cases(&self) -> Result<Option<Vec<choose::Case>>, ProveError> {
        let mut forecasts: BTreeMap<String, Vec<forms::Forecast>> = BTreeMap::new();
        for made in forecast::averages(&self.questions, &AVERAGES, self.sealed)? {
            forecasts.entry(made.symbol.clone()).or_default().push(made);
        }
        let raised = self
            .markets
            .par_iter()
            .map(|(setup, candles)| {
                let known = forecasts.get(&setup.instrument.symbol);
                let known = known.map_or(&[][..], Vec::as_slice);
                choose::raised(setup, candles, &self.file, known).map_err(proof::ProofError::from)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let traded: Vec<_> = raised.into_iter().flatten().collect();
        Ok((!traded.is_empty()).then(|| traded.into_iter().flatten().collect()))
    }
}

impl Challenger for StrategyChoosers {
    fn idea(&self) -> String {
        choose::idea(&self.name)
    }

    fn versions(&self) -> Vec<String> {
        let methods = self.methods();
        methods.iter().map(|v| v.name().to_owned()).collect()
    }

    fn test(&self, record: &mut dyn TryRecord) -> Result<Finding, ProveError> {
        let Some(cases) = self.cases()? else {
            return Ok(Finding::of(None, &[(TRADED, false)]));
        };
        Choosers {
            name: self.name.clone(),
            cases,
            versions: self.methods(),
            plan: self.plan,
            sealed: self.sealed,
        }
        .test(record)
    }
}

/// A chooser for the trades of certain rules.
struct OfRules {
    name: String,
    method: Box<dyn choose::Method>,
}

impl choose::Method for OfRules {
    fn name(&self) -> &str {
        &self.name
    }

    fn learn(
        &self,
        past: &[&choose::Case],
    ) -> Result<Box<dyn choose::Chooser>, choose::ChooseError> {
        self.method.learn(past)
    }
}

/// New versions of a playbook.
pub struct Playbooks {
    /// The playbook.
    pub name: String,
    /// What to test on, with the sealed dates already taken away by
    /// [`Seal::close`](proof::Seal::close).
    pub cases: Vec<proof::Case>,
    /// The versions.
    pub versions: Vec<proof::Version>,
    /// The simple rule to beat.
    pub simple: proof::Version,
    /// How to split the days.
    pub plan: FoldPlan,
    /// What counts as passing.
    pub marks: Marks,
}

impl Challenger for Playbooks {
    fn idea(&self) -> String {
        self.name.clone()
    }

    fn versions(&self) -> Vec<String> {
        self.versions.iter().map(|v| v.name().to_owned()).collect()
    }

    fn test(&self, mut record: &mut dyn TryRecord) -> Result<Finding, ProveError> {
        let walk = walk_forward(
            &self.name,
            &self.cases,
            &self.versions,
            &self.plan,
            &mut record,
        )?;
        let report = examine(
            &walk,
            &self.cases,
            &self.versions,
            &self.simple,
            &self.marks,
        )?;
        let version = walk.picks.last().map(|pick| &self.versions[pick.version]);
        let version = version.map(proof::Version::name);
        if report.trades == 0 {
            return Ok(Finding::of(version, &[(TRADED, false)]));
        }
        let mut checks: Vec<(&str, bool)> = report
            .checks
            .iter()
            .map(|check| (words(check.kind), check.passed))
            .collect();
        checks.push(("did better than the simple rule", report.beats_simple));
        Ok(Finding::of(version, &checks))
    }
}

const fn words(check: CheckKind) -> &'static str {
    match check {
        CheckKind::EnoughTrades => "had enough trades",
        CheckKind::ProfitAfterCosts => "made money after costs",
        CheckKind::BothPeriods => "made money in both halves of the days",
        CheckKind::DoubleCosts => "made money with every cost doubled",
        CheckKind::LateEntries => "made money entering late",
        CheckKind::TodaysRules => "made money with today's lots and charges",
        CheckKind::RandomEntries => "did better than random entries",
        CheckKind::ManyTries => "is unlikely to be luck, after counting every try",
    }
}

/// The versions one step away from a strategy: each number setting that has a
/// step, moved one step down and one up inside its range. A name holds the
/// changed setting and the start of the version's id, so the same rules
/// always have the same name and other rules never do.
#[must_use]
pub fn neighbours(file: &StrategyFile) -> Vec<(String, StrategyFile)> {
    let mut out = Vec::new();
    for setting in &file.settings {
        let moved = match &setting.kind {
            SettingKind::Whole {
                value,
                step: Some(step),
                ..
            } => [value.checked_sub(*step), value.checked_add(*step)]
                .into_iter()
                .flatten()
                .map(|value| (value.to_string(), SettingValue::Whole(value)))
                .collect(),
            SettingKind::Number {
                value,
                step: Some(step),
                ..
            } => [value - step, value + step]
                .into_iter()
                .map(|value| (value.to_string(), SettingValue::Number(value)))
                .collect(),
            _ => Vec::new(),
        };
        for (text, value) in moved {
            // One outside the setting's range, or that breaks the rules, is
            // no version at all.
            if let Ok(changed) = file.with_setting(&setting.name, &value)
                && changed.check().is_ok()
            {
                let id = forms::id(&changed);
                out.push((format!("{} {text} ({})", setting.name, &id[..8]), changed));
            }
        }
    }
    out
}
