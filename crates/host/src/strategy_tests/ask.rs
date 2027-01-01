//! What one test is asked for.

use std::collections::BTreeMap;
use std::path::Path;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::InstrumentId as RulesInstrument;
use flinttrade_engine::Response as Answer;
use flinttrade_feed::history::Length;
use flinttrade_feed::model::InstrumentId;
use flinttrade_store::strategies::{DB_NAME, StrategiesDb, StrategiesError};
use flinttrade_strategy::file::{CandleSize, Clock, SettingKind, SettingValue};
use flinttrade_strategy::{Problem, Runner, StrategyFile};
use flinttrade_strategy_import::compare::{IST_MINUTES, TradeList, read_trade_list};
use http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
use time::Date;
use time::format_description::well_known::Iso8601;

use super::first_day;
use crate::listed::refuse;

/// The most days of a test on candles shorter than a day.
const MINUTE_DAYS: i64 = 1_100;
/// The longest script.
const SCRIPT_BYTES: usize = 1 << 20;
/// The price step two platforms may be apart by when nothing says it.
const PRICE_STEP: Decimal = Decimal::from_parts(5, 0, 0, false, 2);

/// A script as the platform it is from would run it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Script {
    pub text: String,
    /// The one symbol it can ask about, by the name it uses.
    pub symbol: String,
    pub exchange: String,
    /// The candles it is walked through, such as `5m`.
    candle: String,
}

/// What is tested.
#[derive(Debug)]
pub enum What {
    Strategy(Box<StrategyFile>),
    Script(Script),
}

/// One test, checked.
#[derive(Debug)]
pub struct Ask {
    pub what: What,
    pub instrument: InstrumentId,
    pub candle: CandleSize,
    pub from: Date,
    pub to: Date,
    pub lot_size: Decimal,
    pub money: Option<Decimal>,
    /// Another platform's trades to compare with.
    pub list: Option<TradeList>,
    pub price_step: Decimal,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    instrument: String,
    from: String,
    to: String,
    /// A saved strategy, and its version; the latest when not given.
    id: Option<i64>,
    version: Option<i64>,
    /// Or one that is not saved.
    strategy: Option<Value>,
    /// Other values for some of its settings.
    #[serde(default)]
    settings: BTreeMap<String, Value>,
    /// Or a script.
    script: Option<Script>,
    lot_size: Option<Decimal>,
    money: Option<Decimal>,
    list: Option<List>,
    price_step: Option<Decimal>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    text: String,
    /// Its clock's distance from UTC.
    zone_minutes: Option<i32>,
}

pub type Refused = Box<Answer>;

pub fn wrong(code: &str, message: impl Into<String>) -> Refused {
    let mut answer = refuse(StatusCode::BAD_REQUEST, code);
    answer.body["message"] = Value::String(message.into());
    Box::new(answer)
}

pub fn mistakes(problems: &[Problem]) -> Refused {
    let mut answer = wrong("strategy_mistakes", "The strategy has mistakes.");
    answer.body["problems"] = problems
        .iter()
        .map(|problem| json!({"place": problem.place, "message": problem.message}))
        .collect();
    answer
}

impl Ask {
    /// Reads `body`, with a saved strategy from `workspace`.
    pub fn read(body: &[u8], today: Date, workspace: &Path) -> Result<Self, Refused> {
        let invalid = |message: &str| wrong("test_invalid", message);
        let asked: Asked =
            serde_json::from_slice(body).map_err(|error| invalid(&error.to_string()))?;
        let instrument: InstrumentId = asked
            .instrument
            .parse()
            .map_err(|_| invalid("The instrument is not known."))?;
        let day = |text: &str| {
            Date::parse(text, &Iso8601::DATE).map_err(|_| invalid("A day is not a date."))
        };
        let (from, to) = (day(&asked.from)?, day(&asked.to)?);
        let above = |value: Option<Decimal>| value.is_none_or(|value| value > Decimal::ZERO);
        if !(above(asked.lot_size) && above(asked.money) && above(asked.price_step)) {
            return Err(invalid(
                "The lot size, the money and the price step must be above zero.",
            ));
        }
        let what = match (asked.id, asked.strategy, asked.script) {
            (Some(id), None, None) => What::Strategy(saved(workspace, id, asked.version)?),
            (None, Some(file), None) => What::Strategy(Box::new(
                StrategyFile::from_json(&file.to_string())
                    .map_err(|problems| mistakes(&problems))?,
            )),
            (None, None, Some(script)) => What::Script(script),
            _ => return Err(invalid("Give a saved strategy, a strategy or a script.")),
        };
        let (what, candle, step) = match what {
            What::Strategy(file) => {
                let file = with_settings(*file, &asked.settings)?;
                Runner::new(&file, name_for_rules(&instrument)?)
                    .map_err(|problems| mistakes(&problems))?;
                let candle = file.prices.candle;
                let step = file.test.tick;
                (What::Strategy(Box::new(file)), candle, step)
            }
            What::Script(script) => {
                if !asked.settings.is_empty() {
                    return Err(invalid("A script's settings are changed in its text."));
                }
                if script.text.trim().is_empty() || script.text.len() > SCRIPT_BYTES {
                    return Err(invalid("The script is empty or longer than 1 MB."));
                }
                let candle = CandleSize::from_code(&script.candle)
                    .filter(|candle| !matches!(candle, CandleSize::Week | CandleSize::Months(_)))
                    .ok_or_else(|| invalid("The candle size is not known."))?;
                (What::Script(script), candle, None)
            }
        };
        let list = asked.list.map(|list| {
            let zone = list.zone_minutes.unwrap_or(IST_MINUTES);
            read_trade_list(&list.text, zone).map_err(|error| wrong("bad_list", error.to_string()))
        });
        let ask = Self {
            instrument,
            candle,
            from,
            to,
            lot_size: asked.lot_size.unwrap_or(Decimal::ONE),
            money: asked.money,
            list: list.transpose()?,
            price_step: asked.price_step.or(step).unwrap_or(PRICE_STEP),
            what,
        };
        let length = ask.length();
        let fits = from >= first_day(length)
            && from <= to
            && to <= today
            && (length == Length::Day || (to - from).whole_days() < MINUTE_DAYS);
        if !fits {
            return Err(wrong(
                "bad_days",
                format!(
                    "Choose days from {} to today, and at most {MINUTE_DAYS} of them for candles shorter than a day.",
                    first_day(length)
                ),
            ));
        }
        // An option has the lot its own list says.
        let needs_lot = matches!(&ask.what, What::Strategy(file) if !file.picks_options());
        if needs_lot && asked.lot_size.is_none() && !ask.is_share() {
            return Err(wrong(
                "lot_size_needed",
                "Give the units in one lot of this contract.",
            ));
        }
        Ok(ask)
    }

    /// A runner of `file` on this test's instrument.
    pub fn runner(&self, file: &StrategyFile) -> Result<Runner, Vec<Problem>> {
        let unknown = |_| {
            vec![Problem {
                place: "/prices/instrument".to_owned(),
                message: "the instrument is not known".to_owned(),
            }]
        };
        Runner::new(file, name_for_rules(&self.instrument).map_err(unknown)?)
    }

    /// The candles it is made from.
    pub fn length(&self) -> Length {
        match self.candle {
            CandleSize::Minutes(_) => Length::Minute,
            CandleSize::Day | CandleSize::Week | CandleSize::Months(_) => Length::Day,
        }
    }

    /// Whether one is traded at a time. An index is not traded at all; a
    /// test on one counts its points.
    fn is_share(&self) -> bool {
        matches!(
            self.instrument.exchange(),
            Exchange::Nse | Exchange::Bse | Exchange::NseIndex | Exchange::BseIndex
        )
    }
}

/// The instrument as the rules' orders name it. Nothing looks that name up
/// here, and an index's has spaces, which an order's can't have.
pub fn name_for_rules(instrument: &InstrumentId) -> Result<RulesInstrument, Refused> {
    let token = instrument.token().split_whitespace().collect::<Vec<_>>();
    RulesInstrument::new(instrument.exchange(), &token.join("_"))
        .map_err(|_| wrong("test_invalid", "The instrument is not known."))
}

pub fn saved(
    workspace: &Path,
    id: i64,
    version: Option<i64>,
) -> Result<Box<StrategyFile>, Refused> {
    StrategiesDb::open(&workspace.join(DB_NAME))
        .and_then(|db| db.load(id, version))
        .map(Box::new)
        .map_err(unread)
}

/// The number of a saved strategy's latest version.
pub fn latest(workspace: &Path, id: i64) -> Result<i64, Refused> {
    StrategiesDb::open(&workspace.join(DB_NAME))
        .and_then(|db| db.versions(id))
        .and_then(|versions| {
            let numbers = versions.iter().map(|version| version.number);
            numbers.max().ok_or(StrategiesError::NotFound)
        })
        .map_err(unread)
}

fn unread(error: StrategiesError) -> Refused {
    match error {
        StrategiesError::NotFound => Box::new(refuse(StatusCode::NOT_FOUND, "strategy_not_found")),
        StrategiesError::Problems(problems) => mistakes(&problems),
        error => {
            eprintln!("flinttrade-host: saved strategy not read: {error}");
            Box::new(refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                "strategies_unavailable",
            ))
        }
    }
}

pub fn with_settings(
    mut file: StrategyFile,
    values: &BTreeMap<String, Value>,
) -> Result<StrategyFile, Refused> {
    for (name, value) in values {
        let setting = file.settings.iter().find(|setting| setting.name == *name);
        let read = setting.and_then(|setting| {
            Some(match setting.kind {
                SettingKind::Whole { .. } => SettingValue::Whole(value.as_i64()?),
                SettingKind::Number { .. } => SettingValue::Number(value.as_f64()?),
                SettingKind::YesNo { .. } => SettingValue::YesNo(value.as_bool()?),
                SettingKind::Choice { .. } => SettingValue::Choice(value.as_str()?.to_owned()),
                SettingKind::Clock { .. } => {
                    SettingValue::Clock(Clock::from_code(value.as_str()?)?)
                }
            })
        });
        let read =
            read.ok_or_else(|| wrong("bad_setting", format!("{name} can't have this value.")))?;
        file = file
            .with_setting(name, &read)
            .map_err(|problem| wrong("bad_setting", problem.message))?;
    }
    Ok(file)
}
