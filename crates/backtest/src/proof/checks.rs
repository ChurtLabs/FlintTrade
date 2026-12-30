//! The eight checks, the simple rule and the sealed period.

use flinttrade_core::Decimal;
use time::Date;

use super::chance::{DailyResult, edge, random_entries, trades_needed};
use super::folds::Dates;
use super::walk::{Outcome, Walk, trade};
use super::{Case, ProofError, Seal, TryRecord, Version};
use crate::money;
use crate::replay::{PlayError, Setup};

/// The fewest candles late that must still make money, and the most.
const LATE: [u32; 2] = [1, 2];

/// Where each check draws its line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Marks {
    /// The fewest trades accepted, however large the edge looks.
    pub fewest_trades: u64,
    /// The largest chance of luck accepted for one try. It is divided by the
    /// number of tries, so the mark rises with every idea.
    pub luck: f64,
    /// Random timetables to draw.
    pub random_draws: u32,
    /// The largest share of them that may do as well.
    pub random_share: f64,
    /// Starts the random draws; the same seed gives the same report.
    pub seed: u64,
    /// The day whose lots and charges count as today's. `None` uses the last
    /// tested day.
    pub today: Option<Date>,
}

impl Default for Marks {
    fn default() -> Self {
        Self {
            fewest_trades: 30,
            luck: 0.05,
            random_draws: 999,
            random_share: 0.05,
            seed: 1,
            today: None,
        }
    }
}

/// One of the eight checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CheckKind {
    /// Enough trades to spot an edge of the size measured. One that lost has
    /// no edge to spot, so the fewest accepted are enough to say so.
    EnoughTrades,
    /// The later dates made money after every cost.
    ProfitAfterCosts,
    /// Both halves of the later dates made money.
    BothPeriods,
    /// It made money with every cost doubled.
    DoubleCosts,
    /// It made money entering one and two candles late.
    LateEntries,
    /// It made money with today's lots and charges.
    TodaysRules,
    /// Few random entries did as well.
    RandomEntries,
    /// Luck is unlikely, after counting every try.
    ManyTries,
}

impl CheckKind {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::EnoughTrades => "enough_trades",
            Self::ProfitAfterCosts => "profit_after_costs",
            Self::BothPeriods => "both_periods",
            Self::DoubleCosts => "double_costs",
            Self::LateEntries => "late_entries",
            Self::TodaysRules => "todays_rules",
            Self::RandomEntries => "random_entries",
            Self::ManyTries => "many_tries",
        }
    }
}

/// One check's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Check {
    /// Which.
    pub kind: CheckKind,
    /// Whether it passed.
    pub passed: bool,
}

/// Every check's answer and the numbers behind it.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// The eight checks, in order.
    pub checks: [Check; 8],
    /// Whether it did better than the simple rule on the same days, by more
    /// than luck explains.
    pub beats_simple: bool,
    /// Trades, those still open when their dates ended included.
    pub trades: u64,
    /// Trades needed to spot an edge this size. `None` when it lost.
    pub trades_needed: Option<u64>,
    /// Profit after costs.
    pub net: Decimal,
    /// Profit in the first and second half of the tested days.
    pub net_halves: [Decimal; 2],
    /// Profit with every cost doubled.
    pub net_double_costs: Decimal,
    /// Profit entering one and two candles late.
    pub net_late: [Decimal; 2],
    /// Profit with today's lots and charges.
    pub net_todays_rules: Decimal,
    /// The simple rule's profit after costs.
    pub net_simple: Decimal,
    /// The share of random timetables that did as well.
    pub random_share: f64,
    /// The chance of days this good without any edge.
    pub luck: f64,
    /// The largest chance accepted, after counting every try.
    pub luck_mark: f64,
    /// Versions of this playbook tried so far.
    pub tries: u64,
    /// Positions still open when their dates ended.
    pub unfinished: usize,
    /// Fills whose charges are an estimate.
    pub estimated_charges: usize,
    /// Candles that could have ended a trade in two ways; the worse was taken.
    pub assumed_worst: usize,
    /// Intraday positions closed at an old price because nothing traded.
    pub untraded_closes: usize,
    /// Fills whose brokerage is not known, so their costs are too low.
    pub brokerage_left_out: usize,
    /// Fills older than the broker's price they were charged.
    pub later_brokerage: usize,
    /// Candles without a trade that a strategy file was not shown. Its rules
    /// about the time of day can miss them.
    pub hidden_candles: usize,
}

impl Report {
    /// Whether it passed all eight checks and beat the simple rule.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.beats_simple && self.checks.iter().all(|check| check.passed)
    }

    /// The checks it failed.
    pub fn failed(&self) -> impl Iterator<Item = CheckKind> + '_ {
        self.checks
            .iter()
            .filter(|check| !check.passed)
            .map(|check| check.kind)
    }
}

/// Puts a walk through the eight checks and against `simple`, a plain rule
/// that trades the same dates.
///
/// # Errors
///
/// When a mark is out of range or a run fails.
pub fn examine(
    walk: &Walk,
    cases: &[Case],
    versions: &[Version],
    simple: &Version,
    marks: &Marks,
) -> Result<Report, ProofError> {
    let share = |value: f64| value > 0.0 && value < 1.0;
    if !share(marks.luck) || !share(marks.random_share) {
        return Err(ProofError::Setting(
            "luck and random_share lie between 0 and 1",
        ));
    }
    if f64::from(marks.random_draws + 1) * marks.random_share < 1.0 {
        return Err(ProofError::Setting("too few random draws for random_share"));
    }
    let picked = |change: &(dyn Fn(&mut Setup) + Sync)| {
        walk.outcome_with(cases, |pick| &versions[pick.version], change)
    };
    let by_case = walk.by_case(cases, versions)?;
    let mut real = Outcome::default();
    for outcome in by_case.iter().flatten() {
        real.add(outcome.clone())?;
    }
    let doubled = picked(&|setup| setup.cost_multiple = setup.cost_multiple.saturating_mul(2))?;
    let late = LATE.map(|candles| {
        picked(&move |setup| setup.late_candles = setup.late_candles.saturating_add(candles))
    });
    let [late_one, late_two] = late;
    let net_late = [late_one?.net, late_two?.net];
    let today = marks
        .today
        .or_else(|| real.daily.keys().next_back().copied());
    let todays = picked(&|setup| setup.rules_on = today)?;
    let simple = walk.outcome_with(cases, |_| simple, &|_| ())?;

    let random_share =
        random_entries(cases, &walk.picks, &by_case, marks.random_draws, marks.seed)?;

    let trades = real.trades.len() as u64;
    let needed = trades_needed(edge(&real.trades));
    let net_halves = halves(&real)?;
    let luck = DailyResult::of(real.daily.values()).luck();
    let luck_mark = marks.luck / walk.tries.max(1) as f64;
    let made = |net: Decimal| net > Decimal::ZERO;
    let checks = [
        (
            CheckKind::EnoughTrades,
            trades >= marks.fewest_trades
                && needed.map_or(!made(real.net), |needed| trades >= needed),
        ),
        (CheckKind::ProfitAfterCosts, made(real.net)),
        (CheckKind::BothPeriods, net_halves.into_iter().all(made)),
        (CheckKind::DoubleCosts, made(doubled.net)),
        (CheckKind::LateEntries, net_late.into_iter().all(made)),
        (CheckKind::TodaysRules, made(todays.net)),
        (CheckKind::RandomEntries, random_share <= marks.random_share),
        (CheckKind::ManyTries, luck <= luck_mark),
    ]
    .map(|(kind, passed)| Check { kind, passed });
    Ok(Report {
        checks,
        beats_simple: better(&real, &simple)?.luck() <= marks.luck,
        trades,
        trades_needed: needed,
        net: real.net,
        net_halves,
        net_double_costs: doubled.net,
        net_late,
        net_todays_rules: todays.net,
        net_simple: simple.net,
        random_share,
        luck,
        luck_mark,
        tries: walk.tries,
        unfinished: real.unfinished,
        estimated_charges: real.estimated_charges,
        assumed_worst: real.assumed_worst,
        untraded_closes: real.untraded_closes,
        brokerage_left_out: real.brokerage_left_out,
        later_brokerage: real.later_brokerage,
        hidden_candles: real.hidden_candles,
    })
}

/// Profit in the first and second half of the tested days.
fn halves(outcome: &Outcome) -> Result<[Decimal; 2], PlayError> {
    let first = outcome.daily.len().div_ceil(2);
    let mut halves = [Decimal::ZERO; 2];
    for (at, change) in outcome.daily.values().enumerate() {
        let half = &mut halves[usize::from(at >= first)];
        *half = money::add(*half, *change).ok_or(PlayError::Overflow)?;
    }
    Ok(halves)
}

/// How much better `one` did than `other`, day by day.
fn better(one: &Outcome, other: &Outcome) -> Result<DailyResult, PlayError> {
    let mut gaps = one.daily.clone();
    for (day, change) in &other.daily {
        let gap = gaps.entry(*day).or_default();
        *gap = money::sub(*gap, *change).ok_or(PlayError::Overflow)?;
    }
    Ok(DailyResult::of(gaps.values()))
}

/// What the sealed period showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedResult {
    /// Whether it made money after costs and more than the simple rule.
    pub passed: bool,
    /// Trades, those still open when their dates ended included.
    pub trades: usize,
    /// Profit after costs.
    pub net: Decimal,
    /// The simple rule's profit after costs.
    pub net_simple: Decimal,
}

/// Trades one version on the sealed dates. This is the playbook's only look
/// at them, and it is used up before anything runs, so a run that fails has
/// used it too.
///
/// # Errors
///
/// [`RecordError::AlreadyOpened`](super::RecordError::AlreadyOpened) on a
/// second look, or when a run fails.
pub fn sealed_check(
    playbook: &str,
    seal: &Seal,
    version: &Version,
    simple: &Version,
    record: &mut impl TryRecord,
) -> Result<SealedResult, ProofError> {
    record.open_sealed(playbook, version.name(), seal.from())?;
    let shown = Dates {
        from: Date::MIN,
        to: Date::MAX,
    };
    let traded = Dates {
        from: seal.from(),
        to: Date::MAX,
    };
    let run = |version| trade(seal.cases(), version, shown, traded, &|_| ());
    let (real, simple) = (run(version)?, run(simple)?);
    Ok(SealedResult {
        passed: real.net > Decimal::ZERO && real.net > simple.net,
        trades: real.trades.len(),
        net: real.net,
        net_simple: simple.net,
    })
}
