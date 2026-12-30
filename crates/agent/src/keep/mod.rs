//! The questions about an open trade: hold it, leave it, or bring its stop
//! nearer. Nothing here can add to a trade, turn it round or move a stop
//! away from the price.
//!
//! A model only names an [`Act`]. FlintTrade works out the nearer stop with
//! [`nearer`], and [`gate::mind`](crate::gate::mind) keeps the trade as it is
//! whenever the answer is late, missing or odd. A trade is changed at most
//! once, which is also how [`prove`] tests it: on finished trades of days the
//! model never saw, against leaving every trade alone and against changing as
//! many at random.

mod prove;

use flinttrade_backtest::money::to_f64;
use flinttrade_backtest::replay::{Candle, Trade};
use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_models::ModelError;
use flinttrade_models::perpetual::TrainConfig;
use flinttrade_models::regress::NumberModel;
use time::Date;

pub use prove::{Proof, prove, sealed_check};

use crate::ask::{Ask, AskError};
use crate::forms::{Act, Forecast};

/// The names of [`Moment::facts`], in order.
pub const FACTS: [&str; 7] = [
    "forecast_range",
    "big_move_odds",
    "gain_so_far",
    "best_so_far",
    "room_to_stop",
    "hours_held",
    "hour",
];

/// The stop halfway between `price` and `stop`, on a tick and never nearer
/// than halfway. `None` when no tick lies between them, or the price is
/// already past the stop.
#[must_use]
pub fn nearer(side: Side, price: Decimal, stop: Decimal, tick: Decimal) -> Option<Decimal> {
    if tick <= Decimal::ZERO || stop <= Decimal::ZERO || !beyond(side, price, stop) {
        return None;
    }
    let half = price.checked_add(stop)?.checked_div(Decimal::TWO)?;
    let ticks = half.checked_div(tick)?;
    let ticks = match side {
        Side::Buy => ticks.floor(),
        Side::Sell => ticks.ceil(),
    };
    let moved = ticks.checked_mul(tick)?;
    (beyond(side, moved, stop) && beyond(side, price, moved)).then_some(moved)
}

/// Whether `price` is on the good side of `stop`.
pub(crate) fn beyond(side: Side, price: Decimal, stop: Decimal) -> bool {
    match side {
        Side::Buy => price > stop,
        Side::Sell => price < stop,
    }
}

fn toward(side: Side) -> f64 {
    match side {
        Side::Buy => 1.0,
        Side::Sell => -1.0,
    }
}

/// Works out the facts about an open trade, from the candles since it began
/// that are known by now, its stop and the newest forecast.
#[must_use]
pub fn facts(
    side: Side,
    entry: Decimal,
    stop: Decimal,
    opened_at: IstDateTime,
    since: &[Candle],
    forecast: &Forecast,
) -> Option<[f64; FACTS.len()]> {
    let last = since.last()?;
    let (entry, stop, now) = (to_f64(entry), to_f64(stop), to_f64(last.bar.close));
    let of_range = |from: f64, to: f64| toward(side) * (to / from).ln() / forecast.range;
    let best = since
        .iter()
        .map(|candle| match side {
            Side::Buy => to_f64(candle.bar.high),
            Side::Sell => to_f64(candle.bar.low),
        })
        .map(|price| of_range(entry, price))
        .fold(0.0, f64::max);
    let clock = last.end_at.time();
    let facts = [
        forecast.range.ln(),
        forecast.big_move_odds,
        of_range(entry, now),
        best,
        of_range(stop, now),
        (last.end_at.unix_millis() - opened_at.unix_millis()) as f64 / 3_600_000.0,
        f64::from(clock.hour()) + f64::from(clock.minute()) / 60.0,
    ];
    facts.iter().all(|fact| fact.is_finite()).then_some(facts)
}

/// One finished trade and the moments it could have been changed.
#[derive(Debug, Clone, PartialEq)]
pub struct Past {
    /// The day it was opened.
    pub day: Date,
    /// The day it ended. Nothing learns from it before the next day.
    pub ended_on: Date,
    /// Its own result after costs, as a share of the money it used.
    pub gain: f64,
    /// The moments, in order.
    pub moments: Vec<Moment>,
}

/// One moment in a finished trade, and what each change would have done.
#[derive(Debug, Clone, PartialEq)]
pub struct Moment {
    /// When its facts were known.
    pub known_at: IstDateTime,
    /// What was known then, named by [`FACTS`].
    pub facts: [f64; FACTS.len()],
    /// The trade's result had it been closed then.
    pub leave: f64,
    /// Its result with the nearer stop. `None` when there was no room for one.
    pub tighten: Option<f64>,
}

/// What a test needs to know about how orders fill.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fills {
    /// The price step.
    pub tick: Decimal,
    /// How far each fill is moved against the trader, as a share of the price.
    pub slippage: f64,
}

/// The past of a playbook's `trades` in one symbol, each with the stop it
/// kept until it ended. A trade is looked at once for each of `forecasts`
/// made in the day while it was open; the forecasts must come from rules that
/// had not seen those days. A trailing stop can't be tested this way, since a
/// finished trade doesn't say where it had moved to.
#[must_use]
pub fn past(
    trades: &[(Trade, Decimal)],
    symbol: &str,
    candles: &[Candle],
    forecasts: &[Forecast],
    fills: Fills,
) -> Vec<Past> {
    let mut during: Vec<&Forecast> = forecasts
        .iter()
        .filter(|forecast| forecast.symbol == symbol && forecast.moment > 0)
        .collect();
    during.sort_by_key(|forecast| forecast.known_at);
    trades
        .iter()
        .filter(|(trade, _)| trade.units > 0 && trade.entry > Decimal::ZERO)
        .map(|(trade, stop)| {
            let used = to_f64(trade.entry) * trade.units as f64;
            Past {
                day: trade.opened_at.date(),
                ended_on: trade.closed_at.date(),
                gain: to_f64(trade.net) / used,
                moments: during
                    .iter()
                    .filter(|forecast| {
                        trade.opened_at < forecast.known_at && forecast.known_at < trade.closed_at
                    })
                    .filter_map(|forecast| moment(trade, *stop, candles, forecast, fills))
                    .collect(),
            }
        })
        .collect()
}

fn moment(
    trade: &Trade,
    stop: Decimal,
    candles: &[Candle],
    forecast: &Forecast,
    fills: Fills,
) -> Option<Moment> {
    let side = trade.side;
    let begun = candles.partition_point(|candle| candle.open_at < trade.opened_at);
    let known = candles[begun..]
        .iter()
        .take_while(|candle| candle.known_at <= forecast.known_at)
        .count();
    let (since, after) = candles[begun..].split_at(known);
    let last = since.last()?;
    // Nothing fills in a candle nobody traded in.
    let traded = |candle: &&Candle| candle.bar.volume.is_none_or(|volume| !volume.is_zero());
    let next = after.iter().find(traded)?;
    if next.open_at >= trade.closed_at || !beyond(side, last.bar.close, stop) {
        return None;
    }
    let used = to_f64(trade.entry) * trade.units as f64;
    let gain = |price: f64| {
        let filled = price * (1.0 - toward(side) * fills.slippage);
        toward(side) * (filled / to_f64(trade.entry) - 1.0) - to_f64(trade.charges) / used
    };
    // A candle the trade ended somewhere inside counts as touching the nearer
    // stop first, since it doesn't say which came first.
    let tightened = nearer(side, last.bar.close, stop, fills.tick).map(|moved| {
        after
            .iter()
            .filter(traded)
            .take_while(|candle| candle.open_at < trade.closed_at)
            .find_map(|candle| {
                let worst = match side {
                    Side::Buy => candle.bar.low,
                    Side::Sell => candle.bar.high,
                };
                if !beyond(side, candle.bar.open, moved) {
                    Some(gain(to_f64(candle.bar.open)))
                } else if !beyond(side, worst, moved) {
                    Some(gain(to_f64(moved)))
                } else {
                    None
                }
            })
            .unwrap_or(to_f64(trade.net) / used)
    });
    Some(Moment {
        known_at: forecast.known_at,
        facts: facts(side, trade.entry, stop, trade.opened_at, since, forecast)?,
        leave: gain(to_f64(next.bar.open)),
        tighten: tightened,
    })
}

/// Why a model could not learn or answer.
#[derive(Debug, thiserror::Error)]
pub enum KeepError {
    /// There are too few finished trades to learn from.
    #[error("there are too few finished trades to learn from")]
    TooFewTrades,
    /// It did not answer once for each question.
    #[error("the model did not answer every question")]
    MissingAnswers,
    /// The learned model failed.
    #[error(transparent)]
    Model(#[from] ModelError),
}

/// A way to look after open trades, before it has seen any. A model that runs
/// outside this crate joins as one more of these and faces the same test.
pub trait Method: Send + Sync {
    /// Its name, unique among the versions tested. Any change is a new name.
    fn name(&self) -> &str;

    /// Learns from finished trades, oldest first.
    ///
    /// # Errors
    ///
    /// When there is too little to learn from, or the model fails.
    fn learn(&self, past: &[&Past]) -> Result<Box<dyn Keeper>, KeepError>;
}

/// A method that has learned.
pub trait Keeper: Send + Sync {
    /// Its answer for each row of [`FACTS`].
    ///
    /// # Errors
    ///
    /// When the model fails.
    fn acts(&self, facts: &[[f64; FACTS.len()]]) -> Result<Vec<Act>, KeepError>;
}

/// The fewest moments a method learns from.
const FEWEST: usize = 60;

/// Perpetual, trained on how much better or worse each change did than
/// leaving the trade alone.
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
    leave: NumberModel,
    tighten: NumberModel,
}

impl Method for Learned {
    fn name(&self) -> &str {
        &self.name
    }

    fn learn(&self, past: &[&Past]) -> Result<Box<dyn Keeper>, KeepError> {
        let names = FACTS.map(str::to_owned);
        let fit = |name: &str, change: fn(&Moment) -> Option<f64>| {
            let (rows, better): (Vec<&[f64]>, Vec<f64>) = past
                .iter()
                .flat_map(|trade| trade.moments.iter().map(move |moment| (trade, moment)))
                .filter_map(|(trade, moment)| {
                    Some((&moment.facts[..], change(moment)? - trade.gain))
                })
                .unzip();
            if rows.len() < FEWEST {
                return Err(KeepError::TooFewTrades);
            }
            Ok(NumberModel::train(
                name,
                &names,
                &rows,
                &better,
                &self.config,
            )?)
        };
        Ok(Box::new(Trees {
            leave: fit("leave", |moment| Some(moment.leave))?,
            tighten: fit("tighten", |moment| moment.tighten)?,
        }))
    }
}

impl Keeper for Trees {
    fn acts(&self, facts: &[[f64; FACTS.len()]]) -> Result<Vec<Act>, KeepError> {
        let leave = self.leave.score(facts)?;
        let tighten = self.tighten.score(facts)?;
        Ok(leave
            .into_iter()
            .zip(tighten)
            .map(|(leave, tighten)| {
                if leave <= 0.0 && tighten <= 0.0 {
                    Act::Hold
                } else if leave >= tighten {
                    Act::Leave
                } else {
                    Act::Tighten
                }
            })
            .collect())
    }
}

/// The question for an LLM or a decision model, holding only this trade's
/// facts. It must be tested like any other version, and only on days after
/// its training ended, because an LLM remembers what prices did.
#[must_use]
pub fn ask(side: Side, facts: &[f64; FACTS.len()]) -> Ask {
    let facts: serde_json::Map<String, serde_json::Value> = FACTS
        .iter()
        .zip(facts)
        .map(|(name, value)| ((*name).to_owned(), serde_json::json!(value)))
        .collect();
    Ask {
        name: "open_trade",
        system: "You look after one open trade for a trading program. It has a stop, and rules \
                 of its own for when to end, which work without you. Answer hold to leave it \
                 alone, leave to close it now, or tighten to move its stop halfway to the \
                 price. A trade can be changed only once, and each change must earn more after \
                 costs than holding would. forecast_range is the natural logarithm of the range \
                 expected until the close, as a share of the price. gain_so_far, best_so_far \
                 and room_to_stop are shares of that range; gain_so_far is below zero when the \
                 trade is losing. hours_held counts nights too. hour is the time of day in \
                 India. When you can't tell, answer hold."
            .into(),
        user: serde_json::json!({"side": side.code(), "facts": facts}).to_string(),
        schema: serde_json::json!({
            "type": "object",
            "properties": {"act": {"type": "string", "enum": ["hold", "leave", "tighten"]}},
            "required": ["act"],
            "additionalProperties": false,
        }),
    }
}

/// Reads the answer to [`ask`].
///
/// # Errors
///
/// [`AskError`] when it is not the JSON asked for.
pub fn read_answer(text: &str) -> Result<Act, AskError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Answer {
        act: Act,
    }
    Ok(crate::ask::read::<Answer>(text)?.act)
}
