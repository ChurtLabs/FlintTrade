//! The forecaster: how much a price will move, never which way.
//!
//! [`questions`] turns candles into questions, each holding only what was
//! known when it was asked. A [`Method`] learns from the finished ones and
//! answers with a variance; a [`Forecaster`] turns that into a [`Forecast`]:
//! the expected range, how sure it is, and the odds of a big move.
//!
//! [`prove`] tests methods on days they never saw. A method is worth using
//! only when it beats both simple averages, [`Weighted`] and
//! [`DayWeekMonth`], by more than luck explains. When none does, the better
//! average is the forecaster.

mod days;
mod methods;
mod prove;

use std::collections::BTreeMap;
use std::fmt;

pub use days::{Answer, Hours, MONTH, Question, question_now, questions};
pub use methods::{DayWeekMonth, ForecastError, Inputs, Learned, Method, Rule, Trees, Weighted};
pub use prove::idea;
pub use prove::{Proof, Rivals, Scored, averages, prove, sealed_check};

use crate::forms::Forecast;
use crate::stats::{mean, quantile};
use methods::{answer, hold_out};

/// The share of past days whose range counts as a big move.
const BIG: f64 = 0.2;

/// A method that has learned, with an honest view of its own errors.
pub struct Forecaster {
    version: String,
    rule: Box<dyn Rule>,
    /// Past ranges for the size forecast, on days the rule had not learned
    /// from, sorted.
    surprises: Vec<f64>,
    /// The range that counts as big, for each symbol and moment.
    big: BTreeMap<(String, usize), f64>,
    /// How far off it was on those days.
    loss: f64,
}

impl fmt::Debug for Forecaster {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Forecaster")
            .field("version", &self.version)
            .field("loss", &self.loss)
            .finish_non_exhaustive()
    }
}

impl Forecaster {
    /// Lets `method` learn from finished days, sorted by day. The last fifth
    /// of them first shows how wrong it tends to be; then it learns from all.
    ///
    /// # Errors
    ///
    /// When there is too little to learn from, or the model fails.
    pub fn learn(method: &dyn Method, past: &[&Question]) -> Result<Self, ForecastError> {
        let (early, late) = hold_out(past)?;
        let guesses = checked(method.learn(early)?.variances(late)?)?;
        let mut surprises: Vec<f64> = late
            .iter()
            .zip(&guesses)
            .filter_map(|(question, variance)| Some(question.answer?.range / variance.sqrt()))
            .collect();
        surprises.sort_by(f64::total_cmp);
        let loss = mean(
            late.iter()
                .zip(&guesses)
                .map(|(question, variance)| miss(answer(question), *variance)),
        );
        let mut ranges: BTreeMap<(String, usize), Vec<f64>> = BTreeMap::new();
        for question in past {
            if let Some(answer) = question.answer {
                let key = (question.symbol.clone(), question.moment);
                ranges.entry(key).or_default().push(answer.range);
            }
        }
        let big = ranges
            .into_iter()
            .filter_map(|(key, mut ranges)| {
                ranges.sort_by(f64::total_cmp);
                Some((key, quantile(&ranges, 1.0 - BIG)?))
            })
            .collect();
        Ok(Self {
            version: method.name().to_owned(),
            rule: method.learn(past)?,
            surprises,
            big,
            loss,
        })
    }

    /// Its forecast for each question. A symbol it has not learned about has
    /// no odds of a big move to give, so it gets no forecast.
    ///
    /// # Errors
    ///
    /// When the model fails or answers with nonsense.
    pub fn forecast(
        &self,
        questions: &[&Question],
    ) -> Result<Vec<Option<Forecast>>, ForecastError> {
        let variances = checked(self.rule.variances(questions)?)?;
        let at = |share| quantile(&self.surprises, share).unwrap_or(f64::NAN);
        let (low, middle, high) = (at(0.1), at(0.5), at(0.9));
        Ok(questions
            .iter()
            .zip(variances)
            .map(|(question, variance)| {
                let big = *self.big.get(&(question.symbol.clone(), question.moment))?;
                let size = variance.sqrt();
                let under = self.surprises.partition_point(|s| s * size <= big);
                Some(Forecast {
                    version: self.version.clone(),
                    symbol: question.symbol.clone(),
                    day: question.day,
                    moment: question.moment,
                    known_at: question.known_at,
                    variance,
                    range: middle * size,
                    range_low: low * size,
                    range_high: high * size,
                    big_move: big,
                    big_move_odds: 1.0 - under as f64 / self.surprises.len() as f64,
                })
            })
            .collect())
    }

    /// The method's name.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }
}

/// How far a forecast missed: 0 when it is right, and more for a forecast
/// too low than for one as much too high. It ranks forecasts fairly even
/// though a day's true variance is only measured with noise (QLIKE).
#[must_use]
pub fn miss(real: f64, forecast: f64) -> f64 {
    let ratio = real / forecast;
    ratio - ratio.ln() - 1.0
}

fn checked(variances: Vec<f64>) -> Result<Vec<f64>, ForecastError> {
    if variances.iter().all(|v| v.is_finite() && *v > 0.0) {
        Ok(variances)
    } else {
        Err(ForecastError::Senseless)
    }
}
