//! The chooser: take or skip each trade a playbook raises. It never raises
//! one, sizes one or moves a limit.
//!
//! [`cases`] turns a playbook's past trades into [`Case`]s, each holding only
//! what was known when the trade was raised. A [`Chooser`] learns from the
//! finished ones and gives the odds that a new trade makes money after costs,
//! and what it expects to gain. [`prove`] tests choosers on days they never
//! saw. One is worth using only when the trades it takes make money, do
//! better than taking every trade, and do better than taking as many at
//! random.

mod prove;

use flinttrade_backtest::money::to_f64;
use flinttrade_backtest::replay::{Candle, PlayError, Setup, StrategyReplay, Trade};
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_models::ModelError;
use flinttrade_models::perpetual::{PerpetualModel, TrainConfig, train};
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::orders::OrderState;
use time::Date;

pub use prove::{Proof, idea, prove, sealed_check};

use crate::ask::{Ask, AskError};
use crate::forms::{Candidate, Forecast, id};
use crate::gate::Choice;
use crate::stats::{mean, quantile};

/// The names of [`Case::facts`], in order.
pub const FACTS: [&str; 7] = [
    "forecast_range",
    "big_move_odds",
    "range_so_far",
    "move_so_far",
    "gap",
    "hour",
    "cost",
];

/// One trade a playbook raised.
#[derive(Debug, Clone, PartialEq)]
pub struct Case {
    /// What was traded.
    pub symbol: String,
    /// The day it was raised.
    pub day: Date,
    /// When the last price used in `facts` was known.
    pub known_at: IstDateTime,
    /// What was known then, named by [`FACTS`].
    pub facts: [f64; FACTS.len()],
    /// How it ended, once it has.
    pub ended: Option<Ended>,
}

/// How a trade ended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ended {
    /// The day it ended. Nothing learns from it before the next day.
    pub on: Date,
    /// The result after costs as a share of the money it used.
    pub gain: f64,
}

impl Case {
    fn gain(&self) -> Option<f64> {
        self.ended.map(|ended| ended.gain)
    }
}

/// Works out the facts a chooser is shown about a trade in `side`, from the
/// day's candles known by then, the last close before the day and the newest
/// forecast. `cost` is the expected cost as a share of the price.
#[must_use]
pub fn facts(
    side: Side,
    today: &[Candle],
    last_close: f64,
    forecast: &Forecast,
    cost: f64,
) -> Option<[f64; FACTS.len()]> {
    // The day's opening trade can be far from the market, so its range starts
    // after the first candle.
    let first = to_f64(today.first()?.bar.close);
    let last = today.last()?;
    let now = to_f64(last.bar.close);
    let rest = &today[1..];
    let high = rest
        .iter()
        .map(|c| to_f64(c.bar.high))
        .fold(first, f64::max);
    let low = rest.iter().map(|c| to_f64(c.bar.low)).fold(first, f64::min);
    let toward = match side {
        Side::Buy => 1.0,
        Side::Sell => -1.0,
    };
    let of_range = |share: f64| share / forecast.range;
    let clock = last.end_at.time();
    let facts = [
        forecast.range.ln(),
        forecast.big_move_odds,
        of_range((high - low) / first),
        toward * of_range((now / first).ln()),
        toward * of_range((first / last_close).ln()),
        f64::from(clock.hour()) + f64::from(clock.minute()) / 60.0,
        of_range(cost),
    ];
    facts.iter().all(|fact| fact.is_finite()).then_some(facts)
}

/// Where in a candle a playbook's trades begin. A finished trade doesn't say,
/// and a wrong answer here would show a chooser a candle it could not have
/// seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entries {
    /// At a candle's open: orders at the market, sent when the candle before
    /// it finished.
    AtOpen,
    /// Anywhere in a candle: limit and stop orders. The candle it traded in
    /// is not shown.
    InsideCandle,
}

/// The cases behind a playbook's past `trades` in one symbol. Each is given
/// the newest of `forecasts` for its day that was known when it was raised;
/// a trade with none is left out, as it would be on the day. The forecasts
/// must come from rules that had not seen those days, as
/// [`forecast::Proof::forecasts`](crate::forecast::Proof::forecasts) do.
#[must_use]
pub fn cases(
    symbol: &str,
    trades: &[Trade],
    candles: &[Candle],
    forecasts: &[Forecast],
    entries: Entries,
    cost: f64,
) -> Vec<Case> {
    trades
        .iter()
        .filter_map(|trade| {
            let day = trade.opened_at.date();
            let start = candles.partition_point(|candle| candle.open_at.date() < day);
            let traded = match entries {
                Entries::AtOpen => {
                    candles.partition_point(|candle| candle.open_at < trade.opened_at)
                }
                Entries::InsideCandle => {
                    candles.partition_point(|candle| candle.end_at < trade.opened_at)
                }
            };
            let traded_at = candles.get(traded)?.open_at;
            let shown = candles[start..traded]
                .iter()
                .take_while(|candle| candle.known_at <= traded_at)
                .count();
            let today = &candles[start..start + shown];
            let known_at = today.last()?.known_at;
            let last_close = to_f64(candles[..start].last()?.bar.close);
            let forecast = forecasts
                .iter()
                .filter(|f| f.symbol == symbol && f.day == day && f.known_at <= known_at)
                .max_by_key(|f| (f.known_at, f.moment))?;
            let used = to_f64(trade.entry) * trade.units as f64;
            Some(Case {
                symbol: symbol.to_owned(),
                day,
                known_at,
                facts: facts(trade.side, today, last_close, forecast, cost)?,
                ended: Some(Ended {
                    on: trade.closed_at.date(),
                    gain: to_f64(trade.net) / used,
                }),
            })
        })
        .collect()
}

/// The cases behind the trades a saved strategy would have made over
/// `candles`, of its own size and shorter than a day. `forecasts` are those
/// [`cases`] asks for, and are for the symbol of the setup's instrument.
/// `None` when the strategy never traded.
///
/// # Errors
///
/// As [`StrategyReplay::run`].
pub fn raised(
    setup: &Setup,
    candles: &[Candle],
    file: &StrategyFile,
    forecasts: &[Forecast],
) -> Result<Option<Vec<Case>>, PlayError> {
    let ran = StrategyReplay::run(setup, candles, file)?;
    let trades = &ran.replay.trades;
    let Some(first) = trades.first() else {
        return Ok(ran.replay.unfinished.map(|_| Vec::new()));
    };
    // Only a limit or stop order ever waits. A strategy that sent one may
    // have entered inside a candle.
    let waited = |state: &OrderState| matches!(state, OrderState::Waiting);
    let entries = if ran.orders.iter().any(|order| waited(&order.state)) {
        Entries::InsideCandle
    } else {
        Entries::AtOpen
    };
    // Known beforehand, since it depends on the price alone.
    let cost = to_f64(first.charges) / (to_f64(first.entry) * first.units as f64);
    let symbol = &setup.instrument.symbol;
    let cases = cases(symbol, trades, candles, forecasts, entries, cost);
    Ok(Some(cases))
}

/// What a chooser says about one trade.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Odds {
    /// The odds that it makes money after costs, from 0 to 1.
    pub win: f64,
    /// What it expects to gain after costs, as a share of the money used.
    pub gain: f64,
}

impl Odds {
    /// Whether to take the trade.
    #[must_use]
    pub fn take(self) -> bool {
        self.gain > 0.0
    }

    /// The answer about `candidate`, for the gate.
    #[must_use]
    pub fn choice(self, candidate: &Candidate, at: IstDateTime) -> Choice {
        Choice {
            candidate: id(candidate),
            odds: self.win,
            take: self.take(),
            at,
        }
    }
}

/// Why a chooser could not learn or answer.
#[derive(Debug, thiserror::Error)]
pub enum ChooseError {
    /// There are too few finished trades to learn from.
    #[error("there are too few finished trades to learn from")]
    TooFewTrades,
    /// The learned model failed.
    #[error(transparent)]
    Model(#[from] ModelError),
}

/// A way to choose, before it has seen any trade. A model that runs outside
/// this crate joins as one more of these and faces the same tests.
pub trait Method: Send + Sync {
    /// Its name, unique among the versions tested. Any change is a new name.
    fn name(&self) -> &str;

    /// Learns from finished trades, oldest first. Every case has ended.
    ///
    /// # Errors
    ///
    /// When there is too little to learn from, or the model fails.
    fn learn(&self, past: &[&Case]) -> Result<Box<dyn Chooser>, ChooseError>;
}

/// A method that has learned.
pub trait Chooser: Send + Sync {
    /// Its odds for each case. It must not read how they ended.
    ///
    /// # Errors
    ///
    /// When the model fails.
    fn odds(&self, cases: &[&Case]) -> Result<Vec<Odds>, ChooseError>;
}

/// The fewest finished trades a method learns from.
const FEWEST: usize = 60;

/// Takes the trades of the half of days, wide or calm by the forecast, that
/// made money before. One plain question instead of a model.
#[derive(Debug, Clone, Copy)]
pub struct WideOrCalm;

#[derive(Debug, Clone, Copy)]
struct Halves {
    middle: f64,
    calm: Odds,
    wide: Odds,
}

impl Method for WideOrCalm {
    fn name(&self) -> &str {
        "wide or calm days"
    }

    fn learn(&self, past: &[&Case]) -> Result<Box<dyn Chooser>, ChooseError> {
        if past.len() < FEWEST {
            return Err(ChooseError::TooFewTrades);
        }
        let mut ranges: Vec<f64> = past.iter().map(|case| case.facts[0]).collect();
        ranges.sort_by(f64::total_cmp);
        let middle = quantile(&ranges, 0.5).ok_or(ChooseError::TooFewTrades)?;
        let of = |wide: bool| {
            let gains = past
                .iter()
                .filter(|case| (case.facts[0] > middle) == wide)
                .filter_map(|case| case.gain());
            Odds {
                win: mean(gains.clone().map(won)),
                gain: mean(gains),
            }
        };
        Ok(Box::new(Halves {
            middle,
            calm: of(false),
            wide: of(true),
        }))
    }
}

impl Chooser for Halves {
    fn odds(&self, cases: &[&Case]) -> Result<Vec<Odds>, ChooseError> {
        Ok(cases
            .iter()
            .map(|case| {
                if case.facts[0] > self.middle {
                    self.wide
                } else {
                    self.calm
                }
            })
            .collect())
    }
}

/// Perpetual, trained on whether past trades made money.
#[derive(Debug, Clone)]
pub struct Learned {
    name: String,
    config: TrainConfig,
}

impl Learned {
    /// A model with this fitting budget.
    #[must_use]
    pub fn new(budget: f32) -> Self {
        Self {
            name: format!("Perpetual, budget {budget}"),
            config: TrainConfig {
                budget,
                ..TrainConfig::default()
            },
        }
    }
}

struct Trees {
    model: PerpetualModel,
    usual_gain: f64,
    usual_loss: f64,
}

impl Method for Learned {
    fn name(&self) -> &str {
        &self.name
    }

    fn learn(&self, past: &[&Case]) -> Result<Box<dyn Chooser>, ChooseError> {
        if past.len() < FEWEST {
            return Err(ChooseError::TooFewTrades);
        }
        let gains: Vec<f64> = past.iter().filter_map(|case| case.gain()).collect();
        let rows: Vec<&[f64]> = past.iter().map(|case| &case.facts[..]).collect();
        let classes: Vec<usize> = gains.iter().map(|gain| usize::from(*gain > 0.0)).collect();
        let names = FACTS.map(str::to_owned);
        let labels = ["loss".to_owned(), "gain".to_owned()];
        let trained = train("chooser", &names, &labels, &rows, &classes, &self.config)?;
        let of = |won: bool| {
            let side = gains.iter().copied().filter(|gain| (*gain > 0.0) == won);
            mean(side)
        };
        Ok(Box::new(Trees {
            model: trained.model().clone(),
            usual_gain: of(true),
            usual_loss: of(false),
        }))
    }
}

impl Chooser for Trees {
    fn odds(&self, cases: &[&Case]) -> Result<Vec<Odds>, ChooseError> {
        let rows: Vec<&[f64]> = cases.iter().map(|case| &case.facts[..]).collect();
        Ok(self
            .model
            .score(&rows)?
            .iter()
            .map(|scored| {
                let win = scored.probabilities[1];
                Odds {
                    win,
                    gain: win * self.usual_gain + (1.0 - win) * self.usual_loss,
                }
            })
            .collect())
    }
}

pub(crate) fn won(gain: f64) -> f64 {
    f64::from(u8::from(gain > 0.0))
}

/// The chooser's question for an LLM or a decision model, holding only this
/// trade's facts. It must be tested like any other chooser, and only on days
/// after its training ended, because an LLM remembers what prices did.
#[must_use]
pub fn ask(candidate: &Candidate, facts: &[f64; FACTS.len()]) -> Ask {
    let facts: serde_json::Map<String, serde_json::Value> = FACTS
        .iter()
        .zip(facts)
        .map(|(name, value)| ((*name).to_owned(), serde_json::json!(value)))
        .collect();
    Ask {
        name: "trade_choice",
        system: "You judge one possible trade for a trading program. A tested set of rules \
                 raised it; you only say how likely it is to make money after costs. \
                 forecast_range is the natural logarithm of the range expected until the close, \
                 as a share of the price. range_so_far, move_so_far, gap and cost are shares of \
                 that range; move_so_far and gap are above zero when they went the trade's way. \
                 hour is the time of day in India. Answer with the odds from 0 to 1. When you \
                 can't tell, answer with your honest odds and not with 0.5."
            .into(),
        user: serde_json::json!({
            "side": candidate.side.code(),
            "facts": facts,
        })
        .to_string(),
        schema: serde_json::json!({
            "type": "object",
            "properties": {"odds": {"type": "number", "minimum": 0, "maximum": 1}},
            "required": ["odds"],
            "additionalProperties": false,
        }),
    }
}

/// Reads the answer to [`ask`]: the odds of a gain.
///
/// # Errors
///
/// [`AskError`] when it is not the JSON asked for, or the odds are not odds.
pub fn read_answer(text: &str) -> Result<f64, AskError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Answer {
        odds: f64,
    }
    let answer: Answer = crate::ask::read(text)?;
    if (0.0..=1.0).contains(&answer.odds) {
        Ok(answer.odds)
    } else {
        Err(AskError::Nonsense("the odds are not between 0 and 1"))
    }
}
