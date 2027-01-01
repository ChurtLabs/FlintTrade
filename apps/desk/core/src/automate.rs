//! What the Automation window asks the engine to change: a scan alert, a
//! strategy's schedule, a job held or let go on. The forms, apart from any
//! screen, and the request each makes.
//!
//! The engine checks everything again. Nothing here reaches an order: a
//! scan alert only tells, and a schedule starts a saved strategy on the
//! Practice account alone.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::scan::condition::{Indicator, Operator};
use flinttrade_view::en_in;
use flinttrade_view::engine::{ScanAlert, ScanCondition, ScanLevel, StrategySchedule};
use flinttrade_view::words::{self, automation as w, strategy_test as tw};
use serde_json::{Value, json};

use crate::strategy_run::{Asked, Traded};
use crate::strategy_test::money;

/// What is asked of the engine.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// One more scan alert.
    AddAlert(Value),
    /// The scan alert with this number, changed.
    Alert(i64, Value),
    /// It is switched on or off.
    AlertOn(i64, bool),
    /// It is removed.
    RemoveAlert(i64),
    /// One more schedule.
    AddSchedule(Value),
    /// The schedule with this number, changed.
    Schedule(u64, Value),
    /// It is switched on or off.
    ScheduleOn(u64, bool),
    /// It is removed.
    RemoveSchedule(u64),
    /// The job of this name is let go on, or held.
    JobOn(String, bool),
}

// ---- A strategy's schedule ----

/// A schedule being made or changed.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleForm {
    /// The one it changes; a new one when none.
    pub id: Option<u64>,
    /// The saved strategy.
    pub strategy: Option<i64>,
    /// What it trades, how it holds it and the money it works with.
    pub asked: Asked,
    /// When it starts, as written.
    pub start: String,
    /// When it stops, as written.
    pub stop: String,
    /// The days it starts on, by code.
    pub days: BTreeSet<&'static str>,
    /// What it holds is closed as it stops.
    pub close: bool,
    /// The warnings accepted beforehand, by code.
    pub accepted: BTreeSet<&'static str>,
    /// The strategy's own settings it changes: kept as they were.
    settings: BTreeMap<String, Value>,
}

impl Default for ScheduleForm {
    fn default() -> Self {
        Self {
            id: None,
            strategy: None,
            asked: Asked::default(),
            start: "09:20".to_owned(),
            stop: "15:15".to_owned(),
            days: w::DAYS.iter().map(|(code, _)| *code).collect(),
            close: true,
            accepted: BTreeSet::new(),
            settings: BTreeMap::new(),
        }
    }
}

/// Of `known`, those among `codes`.
fn known(known: &[(&'static str, &str)], codes: &[String]) -> BTreeSet<&'static str> {
    known
        .iter()
        .map(|(code, _)| *code)
        .filter(|code| codes.iter().any(|one| one == code))
        .collect()
}

/// Puts `code` of `all` in `chosen`, or takes it out.
fn toggle(chosen: &mut BTreeSet<&'static str>, all: &[(&'static str, &str)], code: &str) {
    if let Some((code, _)) = all.iter().find(|(known, _)| *known == code)
        && !chosen.remove(code)
    {
        chosen.insert(code);
    }
}

/// `9:20` as `09:20`; none when it is no time of day.
fn time_of_day(text: &str) -> Option<String> {
    let (hour, minute) = text.trim().split_once(':')?;
    let figures = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if !figures(hour) || !figures(minute) || minute.len() != 2 {
        return None;
    }
    let (hour, minute): (u8, u8) = (hour.parse().ok()?, minute.parse().ok()?);
    (hour < 24 && minute < 60).then(|| format!("{hour:02}:{minute:02}"))
}

impl ScheduleForm {
    /// One filled with what `schedule` has.
    #[must_use]
    pub fn of(schedule: &StrategySchedule) -> Self {
        let mut asked = Asked::default();
        asked.trade(Traded {
            exchange: schedule.exchange.clone(),
            symbol: schedule.symbol.clone(),
        });
        asked.hold(schedule.product.as_deref().unwrap_or_default());
        asked.money = schedule.money.map_or_else(String::new, |money| {
            en_in::number(money, money.normalize().scale())
        });
        Self {
            id: Some(schedule.id),
            strategy: Some(schedule.strategy),
            asked,
            start: schedule.start.clone(),
            stop: schedule.stop.clone(),
            days: known(&w::DAYS, &schedule.days),
            close: schedule.close,
            accepted: known(&w::ACCEPTED, &schedule.understood),
            settings: schedule.settings.clone(),
        }
    }

    /// Chooses the strategy. Another one's settings do not stand.
    pub fn choose(&mut self, strategy: i64) {
        if self.strategy != Some(strategy) {
            self.strategy = Some(strategy);
            self.settings.clear();
        }
    }

    /// Adds the day `code`, or takes it off.
    pub fn day(&mut self, code: &str) {
        toggle(&mut self.days, &w::DAYS, code);
    }

    /// Accepts the warning `code` beforehand, or no longer.
    pub fn accept(&mut self, code: &str) {
        toggle(&mut self.accepted, &w::ACCEPTED, code);
    }

    /// What is asked of the engine.
    ///
    /// # Errors
    ///
    /// What to say when something is missing or does not read.
    pub fn change(&self) -> Result<Change, String> {
        let strategy = self.strategy.ok_or(w::NEEDS_STRATEGY)?;
        let traded = self.asked.traded.as_ref().ok_or(tw::NEEDS_SHARE)?;
        let times = time_of_day(&self.start).zip(time_of_day(&self.stop));
        let (start, stop) = times.ok_or(w::NEEDS_TIME)?;
        if start >= stop {
            return Err(w::TIMES_TURNED.to_owned());
        }
        if self.days.is_empty() {
            return Err(w::NEEDS_DAY.to_owned());
        }
        let days = w::DAYS.iter().map(|(code, _)| *code);
        let days: Vec<&str> = days.filter(|code| self.days.contains(code)).collect();
        let body = json!({
            "strategy": strategy,
            "exchange": traded.exchange,
            "symbol": traded.symbol,
            "product": self.asked.product,
            "money": money(&self.asked.money)?,
            "settings": self.settings,
            "understood": self.accepted,
            "start": start,
            "stop": stop,
            "close": self.close,
            "days": days,
        });
        Ok(match self.id {
            Some(id) => Change::Schedule(id, body),
            None => Change::AddSchedule(body),
        })
    }
}

// ---- A scan alert ----

/// What a condition compares its figure with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// With something of its own: there is nothing to write.
    Own,
    /// With a level, named so.
    Written(&'static str),
    /// With a price of the share.
    Price,
}

/// How a condition can be made: what it compares with, how, and its own
/// settings with their usual figures.
#[derive(Debug, Clone, Copy)]
pub struct Kind {
    /// What it measures.
    pub indicator: Indicator,
    /// How it can compare. Those that could never hold are left out.
    pub operators: &'static [Operator],
    /// What it compares with.
    pub level: Level,
    /// Its settings: the engine's name, the words, and the usual figure.
    pub settings: &'static [(&'static str, &'static str, &'static str)],
}

const SIDES: &[Operator] = &[Operator::Above, Operator::Below];
const RANGE: &[Operator] = &[Operator::Above, Operator::Below, Operator::Between];
const CROSSES: &[Operator] = &[
    Operator::CrossesAbove,
    Operator::CrossesBelow,
    Operator::Above,
    Operator::Below,
];
const NEAR: &[Operator] = &[Operator::Below];
const WITHIN: &[(&str, &str, &str)] = &[("pct", "Within, in percent", "1")];

/// Every kind, in the scanner's order.
pub const KINDS: [Kind; 11] = [
    Kind {
        indicator: Indicator::Rsi,
        operators: RANGE,
        level: Level::Written("RSI, from 0 to 100"),
        settings: &[("period", "Candles", "14")],
    },
    Kind {
        indicator: Indicator::MacdCrossover,
        operators: CROSSES,
        level: Level::Own,
        settings: &[
            ("fast", "Fast", "12"),
            ("slow", "Slow", "26"),
            ("signal", "Signal", "9"),
        ],
    },
    Kind {
        indicator: Indicator::VolumeSpike,
        operators: RANGE,
        level: Level::Written("Times the average volume"),
        settings: &[("avg_period", "Candles in the average", "20")],
    },
    Kind {
        indicator: Indicator::EmaCross,
        operators: CROSSES,
        level: Level::Own,
        settings: &[("fast", "Fast EMA", "20"), ("slow", "Slow EMA", "50")],
    },
    Kind {
        indicator: Indicator::PriceBreakout,
        operators: SIDES,
        level: Level::Own,
        settings: &[("days", "Candles before it", "52")],
    },
    Kind {
        indicator: Indicator::BbSqueeze,
        operators: NEAR,
        level: Level::Own,
        settings: &[
            ("period", "Candles in the bands", "20"),
            ("squeeze_window", "Candles looked back", "120"),
        ],
    },
    Kind {
        indicator: Indicator::GapUp,
        operators: &[Operator::Above, Operator::Between],
        level: Level::Written("Gap, in percent"),
        settings: &[],
    },
    Kind {
        indicator: Indicator::GapDown,
        operators: &[Operator::Above, Operator::Between],
        level: Level::Written("Gap, in percent"),
        settings: &[],
    },
    Kind {
        indicator: Indicator::AtrExpansion,
        operators: SIDES,
        level: Level::Written("Times the average range"),
        settings: &[
            ("period", "Candles in the range", "14"),
            ("avg_period", "Candles in the average", "20"),
        ],
    },
    Kind {
        indicator: Indicator::NearSupport,
        operators: NEAR,
        level: Level::Price,
        settings: WITHIN,
    },
    Kind {
        indicator: Indicator::NearResistance,
        operators: NEAR,
        level: Level::Price,
        settings: WITHIN,
    },
];

/// Reads a figure as people write it: `1,500`, `2.5`.
fn figure(text: &str, label: &str) -> Result<f64, String> {
    let text = text.trim().replace([',', ' '], "");
    // `inf` and `NaN` read as numbers too, and are none here.
    let written = text.bytes().any(|b| b.is_ascii_digit());
    text.parse::<f64>()
        .ok()
        .filter(|value| written && value.is_finite())
        .ok_or_else(|| w::needs_number(label))
}

/// A condition being made.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    /// What it measures.
    pub indicator: Indicator,
    /// How it compares.
    pub operator: Operator,
    /// The level, or the low one.
    pub level: String,
    /// The high one.
    pub high: String,
    /// The settings that were written, by the engine's name.
    pub settings: BTreeMap<&'static str, String>,
}

impl Draft {
    /// One of `kind`, with nothing written yet.
    #[must_use]
    pub fn new(kind: &Kind) -> Self {
        Self {
            indicator: kind.indicator,
            operator: kind.operators[0],
            level: String::new(),
            high: String::new(),
            settings: BTreeMap::new(),
        }
    }

    /// How its kind is made.
    #[must_use]
    pub fn kind(&self) -> &'static Kind {
        KINDS
            .iter()
            .find(|kind| kind.indicator == self.indicator)
            .unwrap_or(&KINDS[0])
    }

    /// The condition.
    ///
    /// # Errors
    ///
    /// What to say when a figure is missing or does not read.
    pub fn condition(&self) -> Result<ScanCondition, String> {
        let kind = self.kind();
        let value = match kind.level {
            // The engine measures the squeeze against its own low when it is
            // given a pair.
            Level::Own if self.indicator == Indicator::BbSqueeze => ScanLevel::Range([0.0, 0.0]),
            Level::Own => ScanLevel::One(0.0),
            Level::Written(_) if self.operator == Operator::Between => {
                let low = figure(&self.level, w::LOW)?;
                let high = figure(&self.high, w::HIGH)?;
                ScanLevel::Range([low.min(high), low.max(high)])
            }
            Level::Written(label) => ScanLevel::One(figure(&self.level, label)?),
            Level::Price => ScanLevel::One(figure(&self.level, w::LEVEL)?),
        };
        let mut params = BTreeMap::new();
        for (key, label, usual) in kind.settings {
            let written = self.settings.get(key).map(|text| text.trim());
            let text = written.filter(|text| !text.is_empty()).unwrap_or(usual);
            let value = figure(text, label)?;
            // Counts of candles are whole.
            let value = if *key == "pct" {
                json!(value)
            } else if value.fract() == 0.0 && (1.0..=5_000.0).contains(&value) {
                #[allow(clippy::cast_possible_truncation, reason = "whole, and checked")]
                let whole = value as i64;
                json!(whole)
            } else {
                return Err(w::needs_number(label));
            };
            params.insert((*key).to_owned(), value);
        }
        Ok(ScanCondition {
            indicator: self.indicator.code().to_owned(),
            operator: self.operator.code().to_owned(),
            value,
            params,
        })
    }
}

/// The lists of shares an alert can scan: the engine's code and the words.
pub const LISTS: [(&str, &str); 5] = [
    ("nifty50", w::NIFTY_50),
    ("niftybank", w::NIFTY_BANK),
    ("nifty200", w::NIFTY_200),
    ("all_fno", w::ALL_FNO),
    (OWN, w::OWN_LIST),
];
/// The user's own list.
pub const OWN: &str = "custom";
/// The candles an alert can read.
pub const CANDLES: [&str; 8] = ["1D", "1h", "30m", "15m", "10m", "5m", "3m", "1m"];

/// A scan alert being made or changed.
#[derive(Debug, Clone, PartialEq)]
pub struct AlertForm {
    /// The one it changes; a new one when none.
    pub id: Option<i64>,
    /// Its name.
    pub name: String,
    /// The list it scans, by code.
    pub list: String,
    /// The share codes of the user's own list, as written.
    pub symbols: String,
    /// `NSE` or `BSE`.
    pub exchange: String,
    /// The candles it reads, by code.
    pub candles: String,
    /// How often it looks, as written.
    pub every: String,
    /// How long a share stays quiet, as written.
    pub quiet: String,
    /// What a share must meet.
    pub conditions: Vec<ScanCondition>,
    /// The condition being made.
    pub draft: Option<Draft>,
}

impl Default for AlertForm {
    fn default() -> Self {
        Self {
            id: None,
            name: String::new(),
            list: LISTS[0].0.to_owned(),
            symbols: String::new(),
            exchange: "NSE".to_owned(),
            candles: CANDLES[0].to_owned(),
            every: "15".to_owned(),
            quiet: "60".to_owned(),
            conditions: Vec::new(),
            draft: None,
        }
    }
}

impl AlertForm {
    /// One filled with what `alert` has.
    #[must_use]
    pub fn of(alert: &ScanAlert) -> Self {
        Self {
            id: Some(alert.id),
            name: alert.name.clone(),
            list: alert.universe.clone(),
            symbols: alert.symbols.join(", "),
            exchange: alert.exchange.clone(),
            candles: alert.timeframe.clone(),
            every: alert.every_minutes.to_string(),
            quiet: alert.cooldown_minutes.to_string(),
            conditions: alert.conditions.clone(),
            draft: None,
        }
    }

    /// Starts a condition of the kind with the engine's `code`; stops when
    /// it is that one already.
    pub fn draft(&mut self, code: &str) {
        let kind = KINDS.iter().find(|kind| kind.indicator.code() == code);
        let same = self
            .draft
            .as_ref()
            .is_some_and(|d| d.indicator.code() == code);
        self.draft = kind.filter(|_| !same).map(Draft::new);
    }

    /// Adds the condition being made.
    ///
    /// # Errors
    ///
    /// What to say when a figure is missing or does not read.
    pub fn add(&mut self) -> Result<(), String> {
        if let Some(draft) = &self.draft {
            self.conditions.push(draft.condition()?);
            self.draft = None;
        }
        Ok(())
    }

    /// What is asked of the engine. The condition being made is taken too,
    /// so that none is lost.
    ///
    /// # Errors
    ///
    /// What to say when something is missing or does not read.
    pub fn change(&mut self) -> Result<Change, String> {
        if self.name.trim().is_empty() {
            return Err(w::NEEDS_NAME.to_owned());
        }
        let own = self.list == OWN;
        let symbols: Vec<String> = self
            .symbols
            .split([',', ' ', '\n'])
            .map(|code| code.trim().to_ascii_uppercase())
            .filter(|code| !code.is_empty() && own)
            .collect();
        if own && symbols.is_empty() {
            return Err(w::NEEDS_SYMBOLS.to_owned());
        }
        let minutes = |text: &str, label: &str| {
            let text = text.trim();
            text.parse::<u32>().map_err(|_| w::needs_number(label))
        };
        let every = minutes(&self.every, w::EVERY)?;
        let quiet = minutes(&self.quiet, w::QUIET)?;
        self.add()?;
        if self.conditions.is_empty() {
            return Err(w::NEEDS_CONDITION.to_owned());
        }
        let mut body = json!({
            "name": self.name.trim(),
            "conditions": self.conditions,
            "universe": self.list,
            "symbols": symbols,
            "exchange": self.exchange,
            "timeframe": self.candles,
            "every_minutes": every,
            "cooldown_minutes": quiet,
        });
        Ok(match self.id {
            Some(id) => Change::Alert(id, body),
            None => {
                body["enabled"] = json!(true);
                Change::AddAlert(body)
            }
        })
    }
}

/// How a condition of `kind` with `operator` is offered.
#[must_use]
pub fn offered(kind: &Kind, operator: Operator) -> &'static str {
    match kind.level {
        Level::Price => "Near it",
        Level::Own if kind.indicator == Indicator::BbSqueeze => "Near their narrowest",
        _ => words::scan_operator(operator),
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_automation::{scan_alert, strategy_schedule};
    use flinttrade_core::scan::condition::{Condition, Threshold};
    use flinttrade_core::scan::evaluate::{Bars, Params, Stop, evaluate};

    use super::*;

    fn traded() -> Traded {
        Traded {
            exchange: "NSE".into(),
            symbol: "ITC".into(),
        }
    }

    fn body(change: Result<Change, String>) -> Value {
        match change.expect("a change") {
            Change::AddAlert(body)
            | Change::Alert(_, body)
            | Change::AddSchedule(body)
            | Change::Schedule(_, body) => body,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_schedule_is_one_the_engine_takes() {
        let mut form = ScheduleForm::default();
        assert_eq!(form.change(), Err(w::NEEDS_STRATEGY.to_owned()));
        form.choose(3);
        assert_eq!(form.change(), Err(tw::NEEDS_SHARE.to_owned()));
        form.asked.trade(traded());
        form.asked.hold("CNC");
        form.asked.money = "1,00,000".to_owned();
        form.start = "9:30".to_owned();
        form.day("sat");
        form.day("sun");
        form.accept("position_held");
        let spec = strategy_schedule::read(&body(form.change())).expect("the engine reads it");
        assert_eq!((spec.strategy, spec.symbol.as_str()), (3, "ITC"));
        assert_eq!(spec.product.as_deref(), Some("CNC"));
        assert_eq!(spec.start, time::macros::time!(9:30));
        assert_eq!(spec.days.len(), 5);
        assert_eq!(spec.understood, ["position_held"]);
        assert!(spec.close);

        // What the engine gives back fills the same form.
        let mut shown = json!(spec);
        shown["id"] = json!(8);
        shown["enabled"] = json!(true);
        let schedule: StrategySchedule = serde_json::from_value(shown).expect("reads");
        let again = ScheduleForm::of(&schedule);
        assert!(matches!(again.change(), Ok(Change::Schedule(8, _))));
        assert_eq!(body(again.change()), body(form.change()));
    }

    #[test]
    fn a_schedule_says_what_is_wrong_before_it_is_sent() {
        let mut form = ScheduleForm::default();
        form.choose(3);
        form.asked.trade(traded());
        for wrong in ["", "9", "24:00", "09:60", "9:5", "+9:20", "nine"] {
            form.start = wrong.to_owned();
            assert_eq!(form.change(), Err(w::NEEDS_TIME.to_owned()), "{wrong}");
        }
        form.start = "15:15".to_owned();
        assert_eq!(form.change(), Err(w::TIMES_TURNED.to_owned()));
        form.start = "09:20".to_owned();
        for (code, _) in w::DAYS {
            form.day(code);
        }
        assert_eq!(form.change(), Err(w::NEEDS_DAY.to_owned()));
    }

    #[test]
    fn another_strategy_does_not_take_the_settings_of_the_first() {
        let mut form = ScheduleForm::default();
        form.choose(3);
        form.settings.insert("length".to_owned(), json!(9));
        form.choose(3);
        assert_eq!(form.settings.len(), 1);
        form.choose(4);
        assert!(form.settings.is_empty());
    }

    #[test]
    fn an_alert_is_one_the_engine_takes_with_the_condition_still_being_made() {
        let mut form = AlertForm::default();
        assert_eq!(form.change(), Err(w::NEEDS_NAME.to_owned()));
        form.name = " Strong ".to_owned();
        assert_eq!(form.change(), Err(w::NEEDS_CONDITION.to_owned()));
        form.draft("rsi");
        form.draft.as_mut().expect("a draft").level = "seventy".to_owned();
        assert!(form.change().is_err());
        assert!(form.conditions.is_empty());
        form.draft.as_mut().expect("a draft").level = "70".to_owned();
        form.list = OWN.to_owned();
        assert_eq!(form.change(), Err(w::NEEDS_SYMBOLS.to_owned()));
        form.symbols = "itc, sbin".to_owned();
        let draft = scan_alert::validate(&body(form.change()), &["nifty50"]).expect("taken");
        assert_eq!(draft.enabled, Some(true));
        assert_eq!(draft.spec.name, "Strong");
        assert_eq!(draft.spec.symbols, ["ITC", "SBIN"]);
        assert_eq!(draft.spec.conditions.len(), 1);
        // Saved twice, it is there once.
        assert_eq!(
            body(form.change())["conditions"].as_array().map(Vec::len),
            Some(1)
        );
    }

    #[test]
    fn a_changed_alert_keeps_whether_it_is_on() {
        let alert: ScanAlert = serde_json::from_value(json!({
            "id": 4, "name": "Gap", "enabled": false, "universe": "nifty50", "symbols": [],
            "exchange": "NSE", "timeframe": "1D", "every_minutes": 15, "cooldown_minutes": 60,
            "conditions": [{"indicator": "gap_up", "operator": "above", "value": 2.0}],
        }))
        .expect("an alert");
        let change = AlertForm::of(&alert).change();
        assert!(matches!(change, Ok(Change::Alert(4, _))));
        assert_eq!(body(change).get("enabled"), None);
    }

    /// The settings a condition names, as the engine asks for them.
    struct Given<'a>(&'a BTreeMap<String, Value>, Vec<&'static str>);

    impl Params for Given<'_> {
        type Error = ();
        fn int(&mut self, key: &'static str, _: i64) -> Result<i64, ()> {
            self.1.push(key);
            self.0.get(key).and_then(Value::as_i64).ok_or(())
        }
        fn float(&mut self, key: &'static str, _: f64) -> Result<f64, ()> {
            self.1.push(key);
            self.0.get(key).and_then(Value::as_f64).ok_or(())
        }
    }

    #[test]
    fn every_kind_can_be_written_and_names_the_settings_the_engine_reads() {
        let up: Vec<f64> = (0..300).map(|i| 100.0 + f64::from(i % 17)).collect();
        let bars = Bars {
            open: &up,
            high: &up,
            low: &up,
            close: &up,
            volume: &up,
        };
        assert_eq!(KINDS.len(), Indicator::ALL.len());
        for (kind, indicator) in KINDS.iter().zip(Indicator::ALL) {
            assert_eq!(kind.indicator, *indicator);
            for &operator in kind.operators {
                let mut draft = Draft::new(kind);
                draft.operator = operator;
                draft.level = "1".to_owned();
                draft.high = "3".to_owned();
                let made = draft.condition().expect("a condition");
                let threshold = match made.value {
                    ScanLevel::One(value) => Threshold::One(value),
                    ScanLevel::Range([low, high]) => Threshold::Pair(low, high),
                };
                let condition = Condition {
                    indicator: *indicator,
                    operator,
                    threshold,
                };
                let mut given = Given(&made.params, Vec::new());
                let read = evaluate(&condition, &bars, &mut given);
                assert!(
                    !matches!(read, Err(Stop::Param(()) | Stop::Raise(_))),
                    "{indicator:?} {operator:?}"
                );
                let mut asked = given.1;
                asked.sort_unstable();
                let named: Vec<&str> = made.params.keys().map(String::as_str).collect();
                assert_eq!(asked, named, "{indicator:?}");
            }
        }
    }

    #[test]
    fn a_range_is_turned_the_right_way_and_candles_are_whole() {
        let mut draft = Draft::new(&KINDS[0]);
        draft.operator = Operator::Between;
        draft.level = "60".to_owned();
        draft.high = "40".to_owned();
        assert_eq!(
            draft.condition().expect("a condition").value,
            ScanLevel::Range([40.0, 60.0])
        );
        for wrong in ["0", "2.5", "-3", "many", "inf"] {
            draft.settings.insert("period", wrong.to_owned());
            assert!(draft.condition().is_err(), "{wrong}");
        }
        draft.settings.insert("period", String::new());
        assert!(draft.condition().is_ok());
    }
}
