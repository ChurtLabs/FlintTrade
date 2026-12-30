//! What the overnight run tests: the user's settings, and the ideas made
//! from them.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

use flinttrade_agent::ProveError;
use flinttrade_agent::forecast::{self, Hours, Inputs, Learned, questions};
use flinttrade_agent::forms;
use flinttrade_agent::night::{
    Challenger, Finding, Forecasters, NEW_A_WEEK, Playbooks, Week, neighbours,
};
use flinttrade_backtest::playbooks::simple_rule;
use flinttrade_backtest::proof::{Case, FoldPlan, Marks, Version};
use flinttrade_backtest::replay::{Brokerage, Candle, Margin, Setup, Slippage};
use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, Product};
use flinttrade_core::data::time::BarInterval;
use flinttrade_core::instrument::{
    Instrument, InstrumentId as RulesInstrument, InstrumentKind, LotSchedule, LotTerms,
    SettlementKind,
};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::brokerage;
use flinttrade_core::tries::{RecordError, TryHistory, TryRecord};
use flinttrade_feed::history::{FIRST_DAILY, FIRST_INTRADAY, Length};
use flinttrade_feed::model::InstrumentId;
use flinttrade_store::strategies::{DB_NAME, StrategiesDb};
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::{CandleSize, Holding};
use serde::{Deserialize, Serialize};
use time::macros::{date, time};
use time::{Date, Duration, Month, Time};

/// The most strategies and shares of one night.
const STRATEGIES_MOST: usize = 10;
const SHARES_MOST: usize = 20;
/// The run may not start before the shares' markets have closed.
const EARLIEST_START: Time = time!(16:00);
/// The shortest time the newest days stay sealed.
const SEALED: Duration = Duration::days(183);
/// How far back the tests go from the sealed dates.
const MINUTE_DAYS: Duration = Duration::days(1_095);
const DAILY_DAYS: Duration = Duration::days(3_650);
/// The name the forecasters' tries are counted under.
const FORECASTERS: &str = "your shares, range to the close";
/// The name a strategy goes by while its versions are compared, so that a
/// new name or note is not a new version.
const UNNAMED: &str = "strategy";

/// What the user chose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Whether it runs at all.
    pub on: bool,
    /// When it starts each day, in India.
    #[serde(with = "clock")]
    pub start: Time,
    /// The shares and funds to test on, such as `NSE:INE002A01018`.
    pub shares: Vec<InstrumentId>,
    /// The saved strategies, by id.
    pub strategies: Vec<i64>,
    /// Whether to test the forecaster as well.
    pub forecaster: bool,
    /// The broker whose published price the trades pay.
    pub broker: Option<String>,
    /// Rupees for each share.
    pub money: Decimal,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            on: false,
            start: time!(18:00),
            shares: Vec::new(),
            strategies: Vec::new(),
            forecaster: false,
            broker: None,
            money: Decimal::from(100_000),
        }
    }
}

time::serde::format_description!(clock, Time, "[hour]:[minute]");

impl Settings {
    /// Reads and checks what the user sent.
    pub fn read(body: &[u8], workspace: &Path) -> Result<Self, String> {
        let settings: Self = serde_json::from_slice(body).map_err(|error| error.to_string())?;
        settings.check()?;
        if !settings.strategies.is_empty() {
            let db =
                StrategiesDb::open(&workspace.join(DB_NAME)).map_err(|error| error.to_string())?;
            for id in &settings.strategies {
                let file = db
                    .load(*id, None)
                    .map_err(|error| format!("Strategy {id}: {error}"))?;
                interval_of(file.prices.candle).map_err(|why| format!("Strategy {id}: {why}"))?;
            }
        }
        Ok(settings)
    }

    fn check(&self) -> Result<(), String> {
        let refused = |why: &str| Err(why.to_owned());
        if self.start < EARLIEST_START {
            return refused("The run can start at 16:00 or later.");
        }
        if self.shares.len() > SHARES_MOST || self.strategies.len() > STRATEGIES_MOST {
            return Err(format!(
                "Choose at most {SHARES_MOST} shares and {STRATEGIES_MOST} strategies."
            ));
        }
        let shares: BTreeSet<String> = self.shares.iter().map(ToString::to_string).collect();
        let strategies: BTreeSet<_> = self.strategies.iter().collect();
        if shares.len() < self.shares.len() || strategies.len() < self.strategies.len() {
            return refused("Something is chosen twice.");
        }
        if !self.shares.iter().all(is_share) {
            return refused("Only shares and funds on NSE and BSE can be tested overnight.");
        }
        if self.money <= Decimal::ZERO {
            return refused("The money must be above zero.");
        }
        if let Some(broker) = &self.broker
            && !brokerage::plans(broker).is_ok_and(|plans| !plans.is_empty())
        {
            return refused("This broker's price is not known.");
        }
        if self.on && self.shares.is_empty() {
            return refused("Choose the shares to test on.");
        }
        if self.on && self.strategies.is_empty() && !self.forecaster {
            return refused("Choose a strategy or the forecaster.");
        }
        if self.on && !self.strategies.is_empty() && self.broker.is_none() {
            return refused("Choose the broker whose price the trades pay.");
        }
        Ok(())
    }
}

const fn is_share(instrument: &InstrumentId) -> bool {
    matches!(instrument.exchange(), Exchange::Nse | Exchange::Bse)
}

fn interval_of(candle: CandleSize) -> Result<BarInterval, &'static str> {
    match candle {
        CandleSize::Minutes(minutes) => BarInterval::from_seconds(u32::from(minutes) * 60)
            .ok_or("this candle size can't be tested overnight"),
        CandleSize::Day => Ok(BarInterval::DAY),
        CandleSize::Week => Err("weekly candles can't be tested overnight"),
    }
}

/// The downloaded candles that ones of `interval` are made from.
pub const fn length(interval: BarInterval) -> Length {
    if interval.is_daily() {
        Length::Day
    } else {
        Length::Minute
    }
}

/// The first sealed day: the start of a quarter at least six months back, so
/// it stays the same for three months.
fn sealed_from(today: Date) -> Date {
    let last = today - SEALED;
    let month = match last.month() {
        Month::January | Month::February | Month::March => Month::January,
        Month::April | Month::May | Month::June => Month::April,
        Month::July | Month::August | Month::September => Month::July,
        Month::October | Month::November | Month::December => Month::October,
    };
    Date::from_calendar_date(last.year(), month, 1).unwrap_or(last)
}

/// The candles read, or the code of why they were not.
pub type Prices = HashMap<(InstrumentId, BarInterval), Result<Arc<[Candle]>, &'static str>>;

/// One night's work.
#[derive(Debug)]
pub struct Plan {
    settings: Settings,
    sealed: Date,
    /// Each strategy with its idea's name, or why it could not be read.
    strategies: Vec<(String, Result<StrategyFile, String>)>,
}

impl Plan {
    /// The work `settings` ask for, with the strategies as they are now.
    pub fn of(settings: Settings, workspace: &Path, now: IstDateTime) -> Self {
        let db = StrategiesDb::open(&workspace.join(DB_NAME));
        let strategies = settings
            .strategies
            .iter()
            .map(|id| {
                let file = match &db {
                    Ok(db) => db.load(*id, None).map_err(|error| error.to_string()),
                    Err(error) => Err(error.to_string()),
                };
                (format!("saved strategy {id}"), file)
            })
            .collect();
        Self {
            settings,
            sealed: sealed_from(now.date()),
            strategies,
        }
    }

    pub const fn sealed_from(&self) -> Date {
        self.sealed
    }

    /// The user's names of the strategies.
    pub fn names(&self) -> BTreeMap<String, String> {
        let named = |(idea, file): &(String, Result<StrategyFile, String>)| {
            Some((idea.clone(), file.as_ref().ok()?.name.clone()))
        };
        self.strategies.iter().filter_map(named).collect()
    }

    /// Names everything but the versions that a result depends on.
    pub fn basis(&self) -> String {
        let Settings {
            shares,
            broker,
            money,
            ..
        } = &self.settings;
        let shares: BTreeSet<String> = shares.iter().map(ToString::to_string).collect();
        forms::id(&(self.sealed, shares, broker, money))
    }

    /// The candles it needs.
    pub fn prices(&self) -> Vec<(InstrumentId, BarInterval)> {
        let mut intervals: Vec<BarInterval> = self
            .strategies
            .iter()
            .filter_map(|(_, file)| interval_of(file.as_ref().ok()?.prices.candle).ok())
            .collect();
        if self.settings.forecaster {
            intervals.push(FIVE_MINUTES);
        }
        intervals.sort_unstable();
        intervals.dedup();
        intervals
            .iter()
            .flat_map(|interval| self.settings.shares.iter().map(|s| (s.clone(), *interval)))
            .collect()
    }

    /// The days of candles of `interval`: none of them sealed.
    pub fn days(&self, interval: BarInterval) -> (Date, Date) {
        let last = self.sealed - Duration::DAY;
        match length(interval) {
            Length::Minute => (FIRST_INTRADAY.max(last - MINUTE_DAYS), last),
            Length::Day => (FIRST_DAILY.max(last - DAILY_DAYS), last),
        }
    }

    /// The ideas, each with the versions there is room for this week.
    pub fn challengers(
        &self,
        prices: &Prices,
        record: &dyn TryHistory,
        now: IstDateTime,
    ) -> Result<Vec<Box<dyn Challenger>>, RecordError> {
        let mut all: Vec<Box<dyn Challenger>> = Vec::new();
        for (idea, file) in &self.strategies {
            let week = Week::of(record, idea, now, NEW_A_WEEK)?;
            all.push(match self.playbook(idea, file, prices, &week) {
                Ok(playbook) => Box::new(playbook),
                Err(why) => NotReady::boxed(idea, why),
            });
        }
        if self.settings.forecaster {
            all.push(match self.forecasters(prices) {
                Ok(forecasters) => Box::new(forecasters),
                Err(why) => NotReady::boxed(&forecast::idea(FORECASTERS), why),
            });
        }
        Ok(all)
    }

    fn playbook(
        &self,
        idea: &str,
        file: &Result<StrategyFile, String>,
        prices: &Prices,
        week: &Week,
    ) -> Result<Playbooks, String> {
        let mut file = file.clone()?;
        file.name = UNNAMED.to_owned();
        file.comment = None;
        file.rules_comment = None;
        let holding = file.prices.holding;
        let candle = file.prices.candle;
        let candles = self.candles(prices, interval_of(candle)?)?;
        let cases = candles
            .into_iter()
            .map(|(share, candles)| {
                Ok(Case {
                    setup: self.setup(share, holding)?,
                    candles: candles.to_vec(),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let id = forms::id(&file);
        let mut versions = vec![(format!("as saved ({})", &id[..8]), file.clone())];
        versions.extend(neighbours(&file));
        // With no room for any, the run itself says that the week is full.
        let fitting = week.fit(versions.clone());
        if !fitting.is_empty() {
            versions = fitting;
        }
        Ok(Playbooks {
            name: idea.to_owned(),
            cases,
            versions: versions
                .into_iter()
                .map(|(name, file)| Version::of_file(name, file))
                .collect(),
            simple: Version::of_file("simple", simple_rule(holding, candle)),
            plan: FoldPlan {
                // A slow strategy trades too rarely to judge in rounds of
                // three months.
                test_days: match holding {
                    Holding::Intraday => 60,
                    Holding::Overnight => 120,
                },
                ..ROUNDS
            },
            marks: Marks::default(),
        })
    }

    fn forecasters(&self, prices: &Prices) -> Result<Forecasters, String> {
        let hours = Hours::nse_cash();
        let questions = self
            .candles(prices, FIVE_MINUTES)?
            .into_iter()
            .flat_map(|(share, candles)| questions(share.token(), candles, &hours, None))
            .collect();
        Ok(Forecasters {
            name: FORECASTERS.to_owned(),
            questions,
            versions: vec![
                Box::new(Learned::new(Inputs::Averages, 0.5)),
                Box::new(Learned::new(Inputs::Today, 0.5)),
            ],
            plan: ROUNDS,
            sealed: self.sealed,
        })
    }

    /// The candles of every share, or why one has none: a test without it
    /// would answer another question.
    fn candles<'a>(
        &'a self,
        prices: &'a Prices,
        interval: BarInterval,
    ) -> Result<Vec<(&'a InstrumentId, &'a [Candle])>, String> {
        self.settings
            .shares
            .iter()
            .map(|share| match prices.get(&(share.clone(), interval)) {
                Some(Ok(candles)) if !candles.is_empty() => Ok((share, &**candles)),
                Some(Err(code)) => Err(format!("the prices of {share} were not read: {code}")),
                _ => Err(format!("there are no prices of {share} for these days")),
            })
            .collect()
    }

    fn setup(&self, share: &InstrumentId, holding: Holding) -> Result<Setup, String> {
        let id = RulesInstrument::new(share.exchange(), share.token())
            .map_err(|error| error.to_string())?;
        Ok(Setup {
            instrument: Instrument {
                id,
                symbol: share.token().to_owned(),
                underlying: share.token().to_owned(),
                kind: InstrumentKind::Equity,
                expiry: None,
                strike: None,
                tick_size: Decimal::new(5, 2),
                settlement: Some(SettlementKind::Delivery),
                lots: LotSchedule::fixed(date!(2000 - 01 - 01), LotTerms::per_unit(1)),
                broker_quantities: Vec::new(),
            },
            product: match holding {
                Holding::Intraday => Product::Mis,
                Holding::Overnight => Product::Cnc,
            },
            // Not known here, so a fund pays a share's higher tax.
            fund: None,
            capital: self.settings.money,
            margin: Margin::Full,
            brokerage: match &self.settings.broker {
                Some(broker) => Brokerage::Published {
                    broker: broker.clone(),
                    plan: None,
                },
                None => Brokerage::LeftOut,
            },
            slippage: Slippage {
                fraction: Decimal::new(2, 4),
                ticks: 0,
            },
            square_off: Some(time!(15:15)),
            settlement_price: None,
            cost_multiple: 1,
            late_candles: 0,
            trade_from: None,
            rules_on: None,
            facts: BTreeMap::default(),
        })
    }
}

const FIVE_MINUTES: BarInterval = match BarInterval::from_seconds(300) {
    Some(interval) => interval,
    None => panic!("five minutes is an interval"),
};

/// A year to learn from, then rounds of three months.
const ROUNDS: FoldPlan = FoldPlan {
    train_days: 250,
    gap_days: 5,
    test_days: 60,
    anchored: true,
};

/// An idea that can't be tested tonight, so that the report says why.
struct NotReady {
    idea: String,
    why: String,
}

impl NotReady {
    fn boxed(idea: &str, why: String) -> Box<dyn Challenger> {
        Box::new(Self {
            idea: idea.to_owned(),
            why,
        })
    }
}

impl Challenger for NotReady {
    fn idea(&self) -> String {
        self.idea.clone()
    }

    fn versions(&self) -> Vec<String> {
        Vec::new()
    }

    fn test(&self, _: &mut dyn TryRecord) -> Result<Finding, ProveError> {
        Err(ProveError::NotReady(self.why.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sealed_dates_stay_for_a_quarter_and_six_months_at_least() {
        assert_eq!(sealed_from(date!(2026 - 12 - 30)), date!(2026 - 04 - 01));
        assert_eq!(sealed_from(date!(2026 - 12 - 31)), date!(2026 - 07 - 01));
        assert_eq!(sealed_from(date!(2027 - 01 - 15)), date!(2026 - 07 - 01));
    }

    #[test]
    fn no_test_is_given_a_sealed_day() {
        let plan = Plan {
            settings: Settings::default(),
            sealed: date!(2026 - 04 - 01),
            strategies: Vec::new(),
        };
        let last = date!(2026 - 03 - 31);
        let minutes = (date!(2023 - 04 - 01), last);
        assert_eq!(plan.days(FIVE_MINUTES), minutes);
        assert_eq!(plan.days(BarInterval::DAY), (date!(2016 - 04 - 02), last));
    }
}
