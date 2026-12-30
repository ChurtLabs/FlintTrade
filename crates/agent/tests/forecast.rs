//! The forecaster: it never sees a later price, and its test tells a real
//! edge from none.

mod support;

use flinttrade_agent::ProveError;
use flinttrade_agent::forecast::{
    DayWeekMonth, ForecastError, Hours, Inputs, Learned, Method, Question, Rule, Weighted,
    averages, miss, prove, question_now, questions, sealed_check,
};
use flinttrade_agent::forms::Forecast;
use flinttrade_backtest::proof::{FoldPlan, RecordError};
use flinttrade_backtest::replay::Candle;
use flinttrade_core::Decimal;
use support::{FIRST_DAY, Tries, market};
use time::macros::time;
use time::{Date, Duration};

const FAR: Date = time::macros::date!(2030 - 01 - 01);

fn plan() -> FoldPlan {
    FoldPlan {
        train_days: 150,
        gap_days: 5,
        test_days: 40,
        anchored: true,
    }
}

/// Calm and wild days come in turns of a few weeks.
fn turns(day: usize, _: usize) -> f64 {
    if day / 15 % 2 == 0 { 0.0005 } else { 0.002 }
}

#[test]
fn later_prices_never_change_a_question() {
    let hours = Hours::nse_cash();
    let candles = market(40, 1, turns);
    let day = FIRST_DAY + Duration::days(35);
    let moment = time!(12:15);
    let mut changed = candles.clone();
    for candle in &mut changed {
        let later = candle.open_at.date() == day && candle.open_at.time() >= moment;
        if later || candle.open_at.date() > day {
            let bar = &mut candle.bar;
            for price in [&mut bar.open, &mut bar.high, &mut bar.low, &mut bar.close] {
                *price = *price * Decimal::from(3) + Decimal::from(candle.open_at.time().minute());
            }
        }
    }
    let asked = |candles: &[_]| -> Vec<Question> {
        questions("A", candles, &hours, None)
            .into_iter()
            .filter(|q| q.day < day || (q.day == day && q.moment <= 3))
            .collect()
    };
    let (before, after) = (asked(&candles), asked(&changed));
    assert_eq!(before.len(), (35 - 22) * 6 + 4);
    for (one, two) in before.iter().zip(&after) {
        let known = |q: &Question| Question {
            answer: None,
            ..q.clone()
        };
        assert_eq!(known(one), known(two));
        assert!(one.day != day || one.answer != two.answer);
        let begins = if one.moment == 0 {
            time!(09:15)
        } else {
            hours.moments[one.moment - 1]
        };
        assert!(one.known_at <= support::at(one.day, begins));
    }
}

#[test]
fn the_question_asked_live_is_the_one_tested() {
    let hours = Hours::nse_cash();
    let candles = market(30, 2, turns);
    let all = questions("A", &candles, &hours, None);
    // 11:35 on the last day: the 11:15 question still stands.
    let now = question_now("A", &candles[..29 * 75 + 28], &hours).expect("a question");
    let tested = all
        .iter()
        .find(|q| q.day == now.day && q.moment == 2)
        .expect("the same one");
    assert_eq!(now.answer, None);
    assert_eq!(
        now,
        Question {
            answer: None,
            ..tested.clone()
        }
    );
    // Before 10:15 there is none, and the evening asks about the next day.
    assert_eq!(question_now("A", &candles[..29 * 75 + 3], &hours), None);
    let next = FIRST_DAY + Duration::days(30);
    let evening = questions("A", &candles, &hours, Some(next));
    let last = evening.last().expect("one");
    assert_eq!((last.day, last.moment, last.answer), (next, 0, None));
}

#[test]
fn days_with_missing_candles_are_left_out() {
    let hours = Hours::nse_cash();
    let mut candles = market(30, 3, turns);
    let gone = FIRST_DAY + Duration::days(25);
    candles.retain(|c| c.open_at.date() != gone || c.open_at.time() < time!(13:00));
    let all = questions("A", &candles, &hours, None);
    assert!(all.iter().all(|q| q.day != gone));
    assert_eq!(all.len(), 7 * 6);
}

#[test]
fn a_miss_is_nothing_when_right_and_worse_when_too_low() {
    assert!(miss(2.0, 2.0).abs() < 1e-12);
    assert!(miss(2.0, 1.0) > miss(2.0, 4.0));
    assert!(miss(2.0, 4.0) > 0.0);
}

/// Knows what the day will bring, for a market where that depends on the
/// date alone.
struct Knows;

impl Method for Knows {
    fn name(&self) -> &str {
        "knows"
    }
    fn learn(&self, _: &[&Question]) -> Result<Box<dyn Rule>, ForecastError> {
        Ok(Box::new(Self))
    }
}

impl Rule for Knows {
    fn variances(&self, questions: &[&Question]) -> Result<Vec<f64>, ForecastError> {
        Ok(questions
            .iter()
            .map(|q| {
                let day = (q.day - FIRST_DAY).whole_days() as usize;
                let left = [74.0, 63.0, 51.0, 39.0, 27.0, 15.0][q.moment];
                odd_days(day, 0).powi(2) * left
            })
            .collect())
    }
}

fn odd_days(day: usize, _: usize) -> f64 {
    if day * 7919 % 13 < 4 { 0.002 } else { 0.0005 }
}

#[test]
fn a_real_edge_passes_and_the_averages_do_not() {
    let asked = questions("A", &market(400, 4, odd_days), &Hours::nse_cash(), None);
    let mut record = Tries::default();
    let good = prove(
        "test",
        &asked,
        &[Box::new(Knows)],
        &plan(),
        FAR,
        &mut record,
    )
    .expect("a proof");
    assert!(good.passed(), "{:?}", good.checks());
    assert!((good.inside - 0.8).abs() < 0.1, "{}", good.inside);
    assert_eq!(record.tried["forecaster: test"].len(), 1);
    for average in [
        Box::new(Weighted) as Box<dyn Method>,
        Box::new(DayWeekMonth),
    ] {
        let same = prove("test", &asked, &[average], &plan(), FAR, &mut record).expect("a proof");
        assert!(!same.passed());
    }
}

#[test]
fn a_learned_method_answers_and_sealed_days_stay_out() {
    let asked = questions("A", &market(260, 5, turns), &Hours::nse_cash(), None);
    let sealed = FIRST_DAY + Duration::days(240);
    let mut record = Tries::default();
    let versions: Vec<Box<dyn Method>> = vec![
        Box::new(Learned::new(Inputs::Averages, 0.3)),
        Box::new(Weighted),
    ];
    let proof = prove("test", &asked, &versions, &plan(), sealed, &mut record).expect("a proof");
    assert_eq!(proof.tries, 2);
    assert!(proof.forecasts.iter().all(|s| s.forecast.day < sealed));
    assert!(proof.forecasts.iter().all(|s| s.forecast.variance > 0.0));

    let once = sealed_check("test", &asked, &Weighted, sealed, &mut record).expect("a look");
    assert!(once.forecasts.iter().all(|s| s.forecast.day >= sealed));
    let twice = sealed_check("test", &asked, &DayWeekMonth, sealed, &mut record);
    assert!(matches!(
        twice,
        Err(ProveError::Record(RecordError::AlreadyOpened))
    ));
}

#[test]
fn two_versions_cannot_share_a_name() {
    let asked = questions("A", &market(260, 6, turns), &Hours::nse_cash(), None);
    let mut record = Tries::default();
    let twins: Vec<Box<dyn Method>> = vec![Box::new(Weighted), Box::new(Weighted)];
    let proof = prove("test", &asked, &twins, &plan(), FAR, &mut record);
    assert!(matches!(proof, Err(ProveError::RepeatedVersion(_))));
    assert!(record.tried.is_empty());
}

#[test]
fn the_averages_forecast_only_days_they_had_not_seen() {
    let plan = FoldPlan {
        train_days: 60,
        gap_days: 5,
        test_days: 40,
        anchored: true,
    };
    let candles = market(260, 3, |day, _| if day % 30 < 15 { 0.0005 } else { 0.002 });
    let sealed = FIRST_DAY + Duration::days(250);
    let made = |candles: &[Candle]| {
        let asked = questions("A", candles, &Hours::nse_cash(), None);
        averages(&asked, &plan, sealed).expect("forecasts")
    };
    let all = made(&candles);
    let first = all.first().expect("some").day;
    assert!(first >= FIRST_DAY + Duration::days(65), "{first}");
    assert!(all.last().expect("some").day < sealed);
    assert!(
        all.iter()
            .all(|f| ["EWMA", "HAR"].contains(&f.version.as_str()))
    );

    // Whatever prices do from a later day on, the forecasts before stay.
    let turn = FIRST_DAY + Duration::days(150);
    let mut changed = candles;
    for candle in changed.iter_mut().filter(|c| c.open_at.date() >= turn) {
        candle.bar.high *= Decimal::from(2);
        candle.bar.close = candle.bar.high;
    }
    let before = |all: Vec<Forecast>| -> Vec<Forecast> {
        all.into_iter().filter(|f| f.day < turn).collect()
    };
    let (old, new) = (before(all), before(made(&changed)));
    assert!(!old.is_empty());
    assert_eq!(old, new);
}

#[test]
fn a_forecast_writes_its_day_as_people_do() {
    let candles = market(120, 3, |_, _| 0.001);
    let asked = questions("A", &candles, &Hours::nse_cash(), None);
    let plan = FoldPlan {
        train_days: 60,
        gap_days: 1,
        test_days: 20,
        anchored: true,
    };
    let made = averages(&asked, &plan, FAR).expect("forecasts");
    let json = serde_json::to_value(&made[0]).expect("JSON");
    assert_eq!(json["day"], made[0].day.to_string());
    let read: Forecast = serde_json::from_value(json).expect("read back");
    assert_eq!(read, made[0]);
}
