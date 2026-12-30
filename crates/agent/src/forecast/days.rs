//! Candles turned into the questions a forecaster answers.

use flinttrade_backtest::money::to_f64;
use flinttrade_backtest::replay::Candle;
use flinttrade_core::ist::IstDateTime;
use time::macros::time;
use time::{Date, Time};

/// Days an average looks back over: about a month of trading.
pub const MONTH: usize = 22;
const WEEK: usize = 5;
/// How much of the old average a new day leaves, as RiskMetrics set it.
const KEEP: f64 = 0.94;

/// The hours forecasts are made for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hours {
    /// The day's first candle opens here.
    pub open: Time,
    /// The day's last candle ends here. Later ones, such as the closing
    /// auction's, are left out.
    pub close: Time,
    /// Candles a full day has. A day with fewer than nine in ten, or without
    /// its first or last, is left out.
    pub candles: usize,
    /// The moments in the day at which the rest of the day is forecast. The
    /// whole day is always forecast from the evening before.
    pub moments: Vec<Time>,
}

impl Hours {
    /// The NSE cash market on five-minute candles, forecast once an hour.
    #[must_use]
    pub fn nse_cash() -> Self {
        Self {
            open: time!(09:15),
            close: time!(15:30),
            candles: 75,
            moments: vec![
                time!(10:15),
                time!(11:15),
                time!(12:15),
                time!(13:15),
                time!(14:15),
            ],
        }
    }

    /// The last moment at or before `at`, by its place in [`Question::moment`].
    #[must_use]
    pub fn moment_at(&self, at: Time) -> usize {
        self.moments.iter().filter(|moment| **moment <= at).count()
    }
}

/// What the rest of the day turned out to be.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Answer {
    /// The sum of the squared returns from candle to candle.
    pub variance: f64,
    /// The highest price less the lowest, as a share of the price at the
    /// moment of the question.
    pub range: f64,
}

/// One question: how much will this price move from a moment to the close?
/// Everything in it was known at `known_at`, except the answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    /// What is forecast.
    pub symbol: String,
    /// The day forecast.
    pub day: Date,
    /// 0 for the whole day, asked the evening before; else the place, from
    /// 1, among [`Hours::moments`].
    pub moment: usize,
    /// When the last price it uses became known.
    pub known_at: IstDateTime,
    /// The same hours' variance on the last day.
    pub last_day: f64,
    /// Its mean over the last week.
    pub week: f64,
    /// Its mean over the last month.
    pub month: f64,
    /// Its exponentially weighted mean.
    pub weighted: f64,
    /// Today's variance up to the moment for its usual size by then; 1 for
    /// the whole day, which has not begun.
    pub so_far: f64,
    /// The return from the last close to the day's first candle, for the
    /// usual size of a day; 0 for the whole day.
    pub gap: f64,
    /// The last day's return, for the usual size of a day.
    pub last_return: f64,
    /// What happened, once the day is over.
    pub answer: Option<Answer>,
}

/// A full day's candles, measured.
struct Day {
    date: Date,
    first_close: f64,
    last_close: f64,
    known_at: IstDateTime,
    parts: Vec<Part>,
}

/// A day cut at one moment.
struct Part {
    before: f64,
    known_at: IstDateTime,
    after: Answer,
}

/// Every question `candles` can ask about `symbol`, oldest first. The first
/// month only fills the averages. The newest evening's question, about
/// `next_day`, has no answer yet.
#[must_use]
pub fn questions(
    symbol: &str,
    candles: &[Candle],
    hours: &Hours,
    next_day: Option<Date>,
) -> Vec<Question> {
    let days: Vec<Day> = candles
        .chunk_by(|a, b| a.open_at.date() == b.open_at.date())
        .filter_map(|day| measure(day, hours))
        .collect();
    let mut out = Vec::new();
    for at in MONTH..=days.len() {
        let Some(date) = days.get(at).map(|day| day.date).or(next_day) else {
            break;
        };
        let (past, today) = (&days[..at], days.get(at));
        let moments = if today.is_some() {
            hours.moments.len()
        } else {
            0
        };
        for moment in 0..=moments {
            let part = today.map(|day| &day.parts[moment]);
            out.extend(ask(symbol, date, moment, past, today, part));
        }
    }
    out
}

/// The question about the rest of a day that is still trading, from the
/// day's candles so far. `None` before the first of [`Hours::moments`], or
/// when a candle is missing.
#[must_use]
pub fn question_now(symbol: &str, candles: &[Candle], hours: &Hours) -> Option<Question> {
    let date = candles.last()?.open_at.date();
    let start = candles.partition_point(|candle| candle.open_at.date() < date);
    let past: Vec<Day> = candles[..start]
        .chunk_by(|a, b| a.open_at.date() == b.open_at.date())
        .filter_map(|day| measure(day, hours))
        .collect();
    let today = regular(&candles[start..], hours);
    let moment = hours.moment_at(today.last()?.end_at.time());
    let cut = *hours.moments.get(moment.checked_sub(1)?)?;
    let shown = &today[..today.partition_point(|candle| candle.end_at.time() <= cut)];
    if past.len() < MONTH || shown.first()?.open_at.time() != hours.open {
        return None;
    }
    let part = Part {
        before: variance(shown)?,
        known_at: shown.last()?.known_at,
        after: Answer {
            variance: 0.0,
            range: 0.0,
        },
    };
    let day = Day {
        date,
        first_close: to_f64(shown.first()?.bar.close),
        last_close: 0.0,
        known_at: part.known_at,
        parts: Vec::new(),
    };
    let mut question = ask(symbol, date, moment, &past, Some(&day), Some(&part))?;
    question.answer = None;
    Some(question)
}

fn regular<'a>(day: &'a [Candle], hours: &Hours) -> &'a [Candle] {
    let start = day.partition_point(|candle| candle.open_at.time() < hours.open);
    let end = day.partition_point(|candle| candle.end_at.time() <= hours.close);
    &day[start..end.max(start)]
}

/// The sum of squared returns from one candle's close to the next. The
/// day's opening price is left out: a first trade can be far from the market.
fn variance(candles: &[Candle]) -> Option<f64> {
    let mut sum = 0.0;
    for pair in candles.windows(2) {
        let (one, two) = (to_f64(pair[0].bar.close), to_f64(pair[1].bar.close));
        if one <= 0.0 || two <= 0.0 {
            return None;
        }
        sum += (two / one).ln().powi(2);
    }
    Some(sum)
}

fn measure(day: &[Candle], hours: &Hours) -> Option<Day> {
    let day = regular(day, hours);
    let (first, last) = (day.first()?, day.last()?);
    let full = first.open_at.time() == hours.open
        && last.end_at.time() == hours.close
        && day.len() * 10 >= hours.candles * 9;
    if !full {
        return None;
    }
    // The whole day is measured from the first candle's close.
    let cuts = std::iter::once(1).chain(
        hours
            .moments
            .iter()
            .map(|moment| day.partition_point(|candle| candle.end_at.time() <= *moment)),
    );
    let parts = cuts
        .map(|cut| {
            let after = &day[cut..];
            let from = to_f64(day.get(cut.checked_sub(1)?)?.bar.close);
            let high = after
                .iter()
                .map(|c| to_f64(c.bar.high))
                .fold(from, f64::max);
            let low = after.iter().map(|c| to_f64(c.bar.low)).fold(from, f64::min);
            let answer = Answer {
                variance: variance(&day[cut - 1..])?,
                range: (high - low) / from,
            };
            // A price that never moved is missing data, not a calm day.
            (answer.variance > 0.0 && answer.range > 0.0).then_some(Part {
                before: variance(&day[..cut])?,
                known_at: day[cut - 1].known_at,
                after: answer,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Day {
        date: first.open_at.date(),
        first_close: to_f64(first.bar.close),
        last_close: to_f64(last.bar.close),
        known_at: last.known_at,
        parts,
    })
}

fn ask(
    symbol: &str,
    date: Date,
    moment: usize,
    past: &[Day],
    today: Option<&Day>,
    part: Option<&Part>,
) -> Option<Question> {
    let after: Vec<f64> = past
        .iter()
        .map(|day| day.parts[moment].after.variance)
        .collect();
    let recent = |days: usize| {
        let days = &after[after.len() - days..];
        days.iter().sum::<f64>() / days.len() as f64
    };
    let seed = after[..MONTH].iter().sum::<f64>() / MONTH as f64;
    let weighted = after[MONTH..]
        .iter()
        .fold(seed, |old, new| KEEP * old + (1.0 - KEEP) * new);
    let month = &past[past.len() - MONTH..];
    let whole: f64 = month.iter().map(|day| day.parts[0].after.variance).sum();
    let usual_day = (whole / MONTH as f64).sqrt();
    let last = past.last()?;
    let before = past.len().checked_sub(2).map(|at| past[at].last_close)?;
    let mut question = Question {
        symbol: symbol.to_owned(),
        day: date,
        moment,
        known_at: last.known_at,
        last_day: *after.last()?,
        week: recent(WEEK),
        month: recent(MONTH),
        weighted,
        so_far: 1.0,
        gap: 0.0,
        last_return: (last.last_close / before).ln() / usual_day,
        answer: part.filter(|_| today.is_some()).map(|part| part.after),
    };
    if moment > 0 {
        let (today, part) = (today?, part?);
        let usual: f64 = month.iter().map(|day| day.parts[moment].before).sum();
        question.known_at = part.known_at;
        question.so_far = part.before / (usual / MONTH as f64).max(f64::MIN_POSITIVE);
        question.gap = (today.first_close / last.last_close).ln() / usual_day;
    }
    Some(question)
}
