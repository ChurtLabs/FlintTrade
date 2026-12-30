//! Ways to forecast: two simple averages and a learned model.

use flinttrade_models::ModelError;
use flinttrade_models::perpetual::TrainConfig;
use flinttrade_models::regress::NumberModel;

use super::days::Question;
use crate::stats::mean;

/// Why a forecast could not be made.
#[derive(Debug, thiserror::Error)]
pub enum ForecastError {
    /// There are too few answered questions to learn from.
    #[error("there are too few finished days to learn from")]
    TooFewDays,
    /// The learned model failed.
    #[error(transparent)]
    Model(#[from] ModelError),
    /// The forecast is not a size a price can move.
    #[error("the forecast is not a finite number above zero")]
    Senseless,
}

/// A way to forecast, before it has seen any data. A model that runs outside
/// this crate, such as a time-series model or an LLM, joins as one more of
/// these and faces the same tests.
pub trait Method: Send + Sync {
    /// Its name, unique among the versions tested. Any change is a new name.
    fn name(&self) -> &str;

    /// Learns from finished days, oldest first. Every question has an answer.
    ///
    /// # Errors
    ///
    /// When there is too little to learn from, or the model fails.
    fn learn(&self, past: &[&Question]) -> Result<Box<dyn Rule>, ForecastError>;
}

/// A method that has learned.
pub trait Rule: Send + Sync {
    /// The variance it expects for each question. It must not read an answer.
    ///
    /// # Errors
    ///
    /// When the model fails.
    fn variances(&self, questions: &[&Question]) -> Result<Vec<f64>, ForecastError>;
}

/// The exponentially weighted average, which forgets a little every day.
/// The first simple rule to beat.
#[derive(Debug, Clone, Copy)]
pub struct Weighted;

impl Method for Weighted {
    fn name(&self) -> &str {
        "EWMA"
    }

    fn learn(&self, _: &[&Question]) -> Result<Box<dyn Rule>, ForecastError> {
        Ok(Box::new(Self))
    }
}

impl Rule for Weighted {
    fn variances(&self, questions: &[&Question]) -> Result<Vec<f64>, ForecastError> {
        Ok(questions.iter().map(|question| question.weighted).collect())
    }
}

/// HAR: the last day, week and month, weighed by a straight line in
/// logarithms. The second simple rule to beat, and the harder one.
#[derive(Debug, Clone, Copy)]
pub struct DayWeekMonth;

struct Line {
    weights: [f64; 4],
    scale: f64,
}

fn har_row(question: &Question) -> [f64; 4] {
    [
        1.0,
        (question.last_day / question.month).ln(),
        (question.week / question.month).ln(),
        question.month.ln(),
    ]
}

impl Method for DayWeekMonth {
    fn name(&self) -> &str {
        "HAR"
    }

    fn learn(&self, past: &[&Question]) -> Result<Box<dyn Rule>, ForecastError> {
        // Least squares: the sums of products, then elimination.
        let mut system = [[0.0_f64; 5]; 4];
        for question in past {
            let row = har_row(question);
            let target = answer(question).ln();
            for (line, a) in system.iter_mut().zip(row) {
                for (cell, b) in line.iter_mut().zip(row) {
                    *cell += a * b;
                }
                line[4] += a * target;
            }
        }
        let mut line = Line {
            weights: solve(system).ok_or(ForecastError::TooFewDays)?,
            scale: 1.0,
        };
        line.scale = scale(past, &line.variances(past)?);
        Ok(Box::new(line))
    }
}

impl Rule for Line {
    fn variances(&self, questions: &[&Question]) -> Result<Vec<f64>, ForecastError> {
        Ok(questions
            .iter()
            .map(|question| {
                let sum: f64 = har_row(question)
                    .iter()
                    .zip(self.weights)
                    .map(|(value, weight)| value * weight)
                    .sum();
                sum.exp() * self.scale
            })
            .collect())
    }
}

/// Solves four equations, or `None` when they do not fix an answer.
fn solve(mut system: [[f64; 5]; 4]) -> Option<[f64; 4]> {
    for column in 0..4 {
        let pivot = (column..4).max_by(|a, b| {
            let size = |row: usize| system[row][column].abs();
            size(*a).total_cmp(&size(*b))
        })?;
        system.swap(column, pivot);
        let top = system[column];
        if top[column].abs() < 1e-9 {
            return None;
        }
        for (at, row) in system.iter_mut().enumerate() {
            if at != column {
                let times = row[column] / top[column];
                for (cell, above) in row.iter_mut().zip(top) {
                    *cell -= times * above;
                }
            }
        }
    }
    Some(std::array::from_fn(|at| system[at][4] / system[at][at]))
}

/// The mean of a logarithm is below the logarithm of the mean, so a forecast
/// fitted in logarithms is too low on average. This sets it right.
fn scale(past: &[&Question], variances: &[f64]) -> f64 {
    mean(
        past.iter()
            .zip(variances)
            .map(|(question, variance)| answer(question) / variance),
    )
}

pub(super) fn answer(question: &Question) -> f64 {
    question.answer.map_or(f64::NAN, |answer| answer.variance)
}

/// What the learned model is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inputs {
    /// What the averages see: the last day, week and month, and the hour.
    Averages,
    /// Those, how today has gone so far, the gap and the last day's return.
    Today,
}

impl Inputs {
    fn names(self) -> Vec<String> {
        let averages = ["last_day", "week", "weighted", "month", "moment"];
        let today = ["so_far", "gap", "last_return"];
        let more: &[&str] = match self {
            Self::Averages => &[],
            Self::Today => &today,
        };
        averages
            .iter()
            .chain(more)
            .map(ToString::to_string)
            .collect()
    }

    fn row(self, question: &Question) -> Vec<f64> {
        let share = |value: f64| (value / question.month).ln();
        let mut row = vec![
            share(question.last_day),
            share(question.week),
            share(question.weighted),
            question.month.ln(),
            question.moment as f64,
        ];
        if self == Self::Today {
            row.extend([
                question.so_far.max(1e-6).ln(),
                question.gap.clamp(-5.0, 5.0),
                question.last_return.clamp(-5.0, 5.0),
            ]);
        }
        row
    }
}

/// Perpetual, the gradient boosting machine FlintTrade trains in Rust. It
/// learns how the rest of the day compares with the last month.
#[derive(Debug, Clone)]
pub struct Learned {
    name: String,
    inputs: Inputs,
    config: TrainConfig,
}

impl Learned {
    /// A model with these inputs and fitting budget.
    #[must_use]
    pub fn new(inputs: Inputs, budget: f32) -> Self {
        let shown = match inputs {
            Inputs::Averages => "averages",
            Inputs::Today => "averages and today",
        };
        Self {
            name: format!("Perpetual, {shown}, budget {budget}"),
            inputs,
            config: TrainConfig {
                budget,
                ..TrainConfig::default()
            },
        }
    }

    fn fit(&self, past: &[&Question]) -> Result<Trees, ForecastError> {
        let rows: Vec<Vec<f64>> = past
            .iter()
            .map(|question| self.inputs.row(question))
            .collect();
        let targets: Vec<f64> = past
            .iter()
            .map(|question| (answer(question) / question.month).ln())
            .collect();
        let names = self.inputs.names();
        Ok(Trees {
            inputs: self.inputs,
            model: NumberModel::train("forecaster", &names, &rows, &targets, &self.config)?,
            scale: 1.0,
        })
    }
}

/// A trained [`Learned`].
#[derive(Debug, Clone)]
pub struct Trees {
    inputs: Inputs,
    model: NumberModel,
    scale: f64,
}

impl Method for Learned {
    fn name(&self) -> &str {
        &self.name
    }

    fn learn(&self, past: &[&Question]) -> Result<Box<dyn Rule>, ForecastError> {
        // The trees fit their own training days too well to show how far off
        // they are, so the scale comes from the last fifth, held out once.
        let (early, late) = hold_out(past)?;
        let scale = scale(late, &self.fit(early)?.variances(late)?);
        let mut trees = self.fit(past)?;
        trees.scale = scale;
        Ok(Box::new(trees))
    }
}

impl Rule for Trees {
    fn variances(&self, questions: &[&Question]) -> Result<Vec<f64>, ForecastError> {
        let rows: Vec<Vec<f64>> = questions
            .iter()
            .map(|question| self.inputs.row(question))
            .collect();
        let ratios = self.model.score(&rows)?;
        Ok(questions
            .iter()
            .zip(ratios)
            .map(|(question, ratio)| question.month * ratio.exp() * self.scale)
            .collect())
    }
}

/// Splits questions, sorted by day, into the first four fifths of the days
/// and the last. The days next to the cut stay out of the first part.
pub(super) fn hold_out<'a, 'q>(
    past: &'a [&'q Question],
) -> Result<(&'a [&'q Question], &'a [&'q Question]), ForecastError> {
    let mut days: Vec<_> = past.iter().map(|question| question.day).collect();
    days.dedup();
    let cut = days.len() * 4 / 5;
    if cut < 20 {
        return Err(ForecastError::TooFewDays);
    }
    let early = past.partition_point(|question| question.day < days[cut - 1]);
    let late = past.partition_point(|question| question.day < days[cut]);
    Ok((&past[..early], &past[late..]))
}
