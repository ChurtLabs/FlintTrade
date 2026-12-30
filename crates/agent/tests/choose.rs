//! The chooser: its facts come from before the trade, and its test tells a
//! real edge from none.

mod support;

use flinttrade_agent::choose::{
    Case, ChooseError, Chooser, Ended, Entries, FACTS, Learned, Method, Odds, WideOrCalm, ask,
    cases, prove, raised, read_answer, sealed_check,
};
use flinttrade_agent::forms::{Candidate, Forecast};
use flinttrade_backtest::money::to_f64;
use flinttrade_backtest::monte_carlo::Xoshiro256;
use flinttrade_backtest::proof::FoldPlan;
use flinttrade_backtest::replay::{Candle, StrategyReplay, Trade};
use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_strategy::code;
use support::{FIRST_DAY, Tries, at, market, noise};
use time::macros::time;
use time::{Date, Duration};

const FAR: Date = time::macros::date!(2030 - 01 - 01);

/// Buys once a day at the market, when the 10:00 candle has begun.
const AT_OPEN: &str = r#"strategy("Ten", candle="5m", holding="intraday")

def on_candle():
    if time == "09:55" and position == 0:
        buy(equity_percent=50)
"#;

fn plan() -> FoldPlan {
    FoldPlan {
        train_days: 200,
        gap_days: 5,
        test_days: 60,
        anchored: true,
    }
}

fn forecast(day: Date, moment: usize, known: time::Time, range: f64) -> Forecast {
    Forecast {
        version: "v".into(),
        symbol: "A".into(),
        day,
        moment,
        known_at: at(
            if moment == 0 {
                day - Duration::DAY
            } else {
                day
            },
            known,
        ),
        variance: 1e-4,
        range,
        range_low: range / 2.0,
        range_high: range * 2.0,
        big_move: 0.02,
        big_move_odds: 0.2,
    }
}

fn trade(day: Date, opened: time::Time) -> Trade {
    Trade {
        side: Side::Buy,
        units: 10,
        opened_at: at(day, opened),
        closed_at: at(day, time!(15:20)),
        entry: Decimal::from(1000),
        exit: Decimal::from(1010),
        gross: Decimal::from(100),
        charges: Decimal::from(20),
        net: Decimal::from(80),
    }
}

#[test]
fn a_case_shows_nothing_from_the_trade_or_after() {
    let candles = market(3, 1, |_, _| 0.001);
    let day = FIRST_DAY + Duration::days(2);
    let forecasts = [
        forecast(day, 0, time!(15:30), 0.01),
        forecast(day, 1, time!(10:15), 0.5),
    ];
    let made = |candles: &[Candle], entries, opened| {
        cases(
            "A",
            &[trade(day, opened)],
            candles,
            &forecasts,
            entries,
            0.001,
        )
    };
    // At the open of the 10:00 candle everything until 10:00 was known. The
    // 10:15 forecast was not.
    let at_open = made(&candles, Entries::AtOpen, time!(10:00));
    assert_eq!(at_open.len(), 1);
    assert_eq!(at_open[0].known_at, at(day, time!(10:00)));
    assert!((at_open[0].facts[0] - 0.01_f64.ln()).abs() < 1e-12);
    let ended = at_open[0].ended.expect("ended");
    assert_eq!(ended.on, day);
    assert!((ended.gain - 0.008).abs() < 1e-12);
    // A stop filled somewhere inside the candle that ended at 10:00: only
    // candles until 09:55 were finished when it was.
    let inside = made(&candles, Entries::InsideCandle, time!(10:00));
    assert_eq!(inside[0].known_at, at(day, time!(09:55)));

    let mut changed = candles.clone();
    for candle in &mut changed {
        if candle.open_at >= at(day, time!(10:00)) {
            candle.bar.high = Decimal::from(9999);
            candle.bar.close = Decimal::from(9999);
        }
    }
    assert_eq!(made(&changed, Entries::AtOpen, time!(10:00)), at_open);
    // With no forecast for the day there is no case.
    let none = cases(
        "A",
        &[trade(day - Duration::DAY, time!(10:00))],
        &candles,
        &forecasts,
        Entries::AtOpen,
        0.001,
    );
    assert!(none.is_empty());
}

/// Two trades a day; they win on days with a wide forecast when `edge` is
/// set, and by luck otherwise.
fn made_up(edge: bool, seed: u64) -> Vec<Case> {
    let mut random = Xoshiro256::new(seed);
    let mut out = Vec::new();
    for number in 0..500_i64 {
        let day = FIRST_DAY + Duration::days(number);
        let wide = random.below(2) == 1;
        for clock in [time!(10:00), time!(11:00)] {
            let mut facts = [0.0; FACTS.len()];
            facts[0] = if wide { 1.0 } else { -1.0 } + 0.1 * noise(&mut random);
            facts[5] = f64::from(clock.hour());
            let push = match (edge, wide) {
                (false, _) => 0.0,
                (true, true) => 0.005,
                (true, false) => -0.005,
            };
            out.push(Case {
                symbol: "A".into(),
                day,
                known_at: at(day, clock),
                facts,
                ended: Some(Ended {
                    on: day,
                    gain: push + 0.01 * noise(&mut random),
                }),
            });
        }
    }
    out
}

fn versions() -> Vec<Box<dyn Method>> {
    vec![Box::new(WideOrCalm), Box::new(Learned::new(0.5))]
}

#[test]
fn a_real_edge_passes_and_luck_does_not() {
    let mut record = Tries::default();
    let good = prove(
        "edge",
        &made_up(true, 1),
        &versions(),
        &plan(),
        FAR,
        &mut record,
    )
    .expect("a proof");
    assert!(good.passed(), "{good:?}");
    assert!(good.taken < good.asked);
    assert_eq!(record.tried["chooser: edge"].len(), 2);
    for seed in 2..6 {
        let luck = prove(
            "luck",
            &made_up(false, seed),
            &versions(),
            &plan(),
            FAR,
            &mut record,
        )
        .expect("a proof");
        assert!(!luck.passed(), "{luck:?}");
    }
}

struct Fixed(bool);

impl Method for Fixed {
    fn name(&self) -> &str {
        if self.0 { "all" } else { "none" }
    }
    fn learn(&self, past: &[&Case]) -> Result<Box<dyn Chooser>, ChooseError> {
        assert!(past.iter().all(|case| case.ended.is_some()));
        Ok(Box::new(Self(self.0)))
    }
}

impl Chooser for Fixed {
    fn odds(&self, cases: &[&Case]) -> Result<Vec<Odds>, ChooseError> {
        let gain = if self.0 { 1.0 } else { -1.0 };
        Ok(vec![Odds { win: 0.5, gain }; cases.len()])
    }
}

#[test]
fn taking_every_trade_or_none_never_passes() {
    let mut cases = made_up(true, 7);
    for case in &mut cases {
        case.ended.as_mut().expect("ended").gain = case.ended.expect("ended").gain.abs();
    }
    for all in [true, false] {
        let mut record = Tries::default();
        let one: Vec<Box<dyn Method>> = vec![Box::new(Fixed(all))];
        let proof = prove("x", &cases, &one, &plan(), FAR, &mut record).expect("a proof");
        assert_eq!(proof.taken, if all { proof.asked } else { 0 });
        assert!(!proof.passed());
    }
}

/// Refuses to learn from a trade that had not ended by a given day.
struct Watchful(Date);

impl Method for Watchful {
    fn name(&self) -> &str {
        "watchful"
    }
    fn learn(&self, past: &[&Case]) -> Result<Box<dyn Chooser>, ChooseError> {
        assert!(past.iter().all(|c| c.ended.expect("ended").on < self.0));
        assert!(!past.is_empty());
        Ok(Box::new(Fixed(true)))
    }
}

#[test]
fn a_trade_still_open_when_the_test_began_teaches_nothing() {
    let sealed = FIRST_DAY + Duration::days(400);
    let mut cases = made_up(true, 8);
    for case in &mut cases {
        // Held for a month.
        case.ended.as_mut().expect("ended").on = case.day + Duration::days(30);
    }
    let mut record = Tries::default();
    let proof = sealed_check("x", &cases, &Watchful(sealed), sealed, &mut record);
    assert_eq!(proof.expect("a proof").asked, 200);
}

#[test]
fn a_model_that_answers_in_text_gets_the_facts_and_nothing_else() {
    let candidate = Candidate {
        playbook: "secret playbook".into(),
        version: "v1".into(),
        symbol: "A".into(),
        side: Side::Buy,
        entry: Decimal::from(100),
        stop: Some(Decimal::from(99)),
        cost: Decimal::new(1, 3),
        known_at: at(FIRST_DAY, time!(10:00)),
    };
    let ask = ask(&candidate, &[0.5; FACTS.len()]);
    // No name, date or price an LLM could remember the outcome of.
    for word in ["secret", "2024", "\"A\"", "100"] {
        assert!(!ask.user.contains(word), "{word}");
    }
    assert!((read_answer(" {\"odds\": 0.4}\n").expect("odds") - 0.4).abs() < 1e-12);
    for bad in [
        "{\"odds\": 1.4}",
        "{\"odds\": 0.4, \"lots\": 5}",
        "take it",
        "{}",
    ] {
        assert!(read_answer(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_strategys_trades_become_cases_and_only_where_a_forecast_was_known() {
    let candles = market(30, 5, |_, _| 0.002);
    let setup = support::share("A");
    let day = FIRST_DAY + Duration::days(20);
    let forecasts = [
        forecast(day, 0, time!(15:30), 0.01),
        forecast(day + Duration::DAY, 0, time!(15:30), 0.02),
    ];
    // At the market once the candle that ends at 10:00 has finished.
    let at_open = code::read(AT_OPEN).expect("rules");
    let found = raised(&setup, &candles, &at_open, &forecasts);
    let found = found.expect("a replay").expect("trades");
    let days: Vec<Date> = found.iter().map(|case| case.day).collect();
    assert_eq!(days, [day, day + Duration::DAY]);
    assert_eq!(found[0].known_at, at(day, time!(10:00)));
    let ran = StrategyReplay::run(&setup, &candles, &at_open).expect("a replay");
    let first = &ran.replay.trades[0];
    let trade = ran.replay.trades.iter().find(|t| t.opened_at.date() == day);
    let trade = trade.expect("a trade");
    let used = to_f64(trade.entry) * trade.units as f64;
    let gain = found[0].ended.expect("ended").gain;
    assert!((gain - to_f64(trade.net) / used).abs() < 1e-12);
    let cost = to_f64(first.charges) / (to_f64(first.entry) * first.units as f64);
    assert!(cost > 0.0);
    assert!((found[0].facts[6] - cost / 0.01).abs() < 1e-12);

    // A stop fills somewhere inside a candle, which is then not shown.
    let stop =
        code::read(&AT_OPEN.replace("equity_percent=50", "equity_percent=50, trigger=close"));
    let stop = stop.expect("rules");
    let ran = StrategyReplay::run(&setup, &candles, &stop).expect("a replay");
    let found = raised(&setup, &candles, &stop, &forecasts);
    let found = found.expect("a replay").expect("trades");
    assert!(!found.is_empty());
    for case in found {
        let opened = ran.replay.trades.iter().map(|trade| trade.opened_at);
        let opened = opened.filter(|at| at.date() == case.day).min();
        assert!(Some(case.known_at) < opened, "{case:?}");
    }

    // Trades without a forecast are no cases, and no trades are not that.
    let found = raised(&setup, &candles, &at_open, &[]).expect("a replay");
    assert_eq!(found, Some(Vec::new()));
    let never = code::read(&AT_OPEN.replace("equity_percent=50", "equity_percent=0.000001"));
    let found = raised(&setup, &candles, &never.expect("rules"), &forecasts);
    assert_eq!(found.expect("a replay"), None);
}
