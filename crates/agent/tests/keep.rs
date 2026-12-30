//! Open trades: an answer can close one or bring its stop nearer, and nothing
//! else. The test tells a real edge from none.

mod support;

use flinttrade_agent::forms::{Act, Forecast, Held, Keep, id};
use flinttrade_agent::gate::{Care, mind};
use flinttrade_agent::keep::{
    FACTS, Fills, KeepError, Keeper, Learned, Method, Moment, Past, ask, nearer, past, prove,
    read_answer, sealed_check,
};
use flinttrade_backtest::monte_carlo::Xoshiro256;
use flinttrade_backtest::proof::FoldPlan;
use flinttrade_backtest::replay::{Candle, Trade};
use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::data::bar::Bar;
use support::{FIRST_DAY, Tries, at, noise};
use time::macros::time;
use time::{Date, Duration, Time};

const FAR: Date = time::macros::date!(2030 - 01 - 01);

fn forecast(known: Time) -> Forecast {
    Forecast {
        version: "f1".into(),
        symbol: "A".into(),
        day: FIRST_DAY,
        moment: 1,
        known_at: at(FIRST_DAY, known),
        variance: 1e-4,
        range: 0.02,
        range_low: 0.01,
        range_high: 0.04,
        big_move: 0.03,
        big_move_odds: 0.2,
    }
}

fn held(side: Side, stop: i64) -> Held {
    Held {
        decision: "d".into(),
        symbol: "A".into(),
        side,
        entry: Decimal::from(100),
        stop: Decimal::from(stop),
        price: Decimal::from(102),
        tick: Decimal::new(5, 2),
        opened_at: at(FIRST_DAY, time!(09:45)),
        known_at: at(FIRST_DAY, time!(10:15)),
        changed: false,
    }
}

fn care(held: &Held, act: Act) -> Care {
    Care {
        held: id(held),
        act,
        at: at(FIRST_DAY, time!(10:15:05)),
    }
}

const NOW: Time = time!(10:15:06);
const DEADLINE: Time = time!(10:15:30);

#[test]
fn a_good_answer_holds_leaves_or_halves_the_way_to_the_stop() {
    let forecast = forecast(time!(10:15));
    for (side, stop, moved) in [(Side::Buy, 99, "100.50"), (Side::Sell, 105, "103.50")] {
        let held = held(side, stop);
        for (act, stop) in [
            (Act::Hold, held.stop),
            (Act::Leave, held.stop),
            (Act::Tighten, moved.parse().expect("a price")),
        ] {
            let step = mind(
                "k1",
                &held,
                Some(&forecast),
                Some(&care(&held, act)),
                at(FIRST_DAY, NOW),
                at(FIRST_DAY, DEADLINE),
            );
            assert_eq!((step.act, step.stop, step.kept), (act, stop, None));
            assert_eq!(step.held, id(&held));
            assert_eq!(step.forecast, Some(id(&forecast)));
        }
    }
}

#[test]
fn anything_late_missing_or_odd_leaves_the_trade_as_it_was() {
    let good = held(Side::Buy, 99);
    let answer = care(&good, Act::Leave);
    let fresh = forecast(time!(10:15));
    let check = |held: &Held, forecast: Option<&Forecast>, answer: Option<&Care>, now: Time| {
        let step = mind(
            "k1",
            held,
            forecast,
            answer,
            at(FIRST_DAY, now),
            at(FIRST_DAY, DEADLINE),
        );
        assert_eq!((step.act, step.stop), (Act::Hold, held.stop));
        step.kept.expect("a reason")
    };
    assert_eq!(check(&good, Some(&fresh), None, NOW), Keep::NoAnswer);
    let late = Care {
        at: at(FIRST_DAY, time!(10:15:31)),
        ..answer.clone()
    };
    assert_eq!(check(&good, Some(&fresh), Some(&late), NOW), Keep::NoAnswer);
    let after = time!(10:15:31);
    assert_eq!(
        check(&good, Some(&fresh), Some(&answer), after),
        Keep::NoAnswer
    );
    assert_eq!(check(&good, None, Some(&answer), NOW), Keep::NoForecast);
    let unknown = forecast(time!(11:15));
    assert_eq!(
        check(&good, Some(&unknown), Some(&answer), NOW),
        Keep::NoForecast
    );

    let other = Held {
        entry: Decimal::from(101),
        ..good.clone()
    };
    assert_eq!(
        check(&other, Some(&fresh), Some(&answer), NOW),
        Keep::BadAnswer
    );
    let changed = Held {
        changed: true,
        ..good.clone()
    };
    let about = care(&changed, Act::Leave);
    assert_eq!(
        check(&changed, Some(&fresh), Some(&about), NOW),
        Keep::AlreadyChanged
    );
    // The stop is closing it already; a second exit would turn it round.
    for stop in [102, 103, 0] {
        let past = held(Side::Buy, stop);
        let about = care(&past, Act::Leave);
        assert_eq!(check(&past, Some(&fresh), Some(&about), NOW), Keep::AtStop);
    }
    let close = Held {
        price: Decimal::new(9905, 2),
        ..good
    };
    let about = care(&close, Act::Tighten);
    assert_eq!(check(&close, Some(&fresh), Some(&about), NOW), Keep::NoRoom);
}

#[test]
fn a_stop_only_ever_comes_nearer() {
    let mut random = Xoshiro256::new(3);
    let mut moved = 0;
    for _ in 0..20_000 {
        let price = Decimal::new(random.below(20_000) as i64, 2);
        let stop = Decimal::new(random.below(20_000) as i64 - 100, 2);
        let tick = Decimal::new(random.below(12) as i64 - 1, 2);
        for side in [Side::Buy, Side::Sell] {
            let Some(new) = nearer(side, price, stop, tick) else {
                continue;
            };
            moved += 1;
            assert!((new % tick).is_zero());
            let (old_room, room) = ((price - stop).abs(), (price - new).abs());
            assert!(room < old_room && room + room >= old_room);
            match side {
                Side::Buy => assert!(stop < new && new < price),
                Side::Sell => assert!(price < new && new < stop),
            }
        }
    }
    assert!(moved > 5_000);
}

/// Five-minute candles from 09:15 at the given open, high, low and close.
fn candles(bars: &[[i64; 4]]) -> Vec<Candle> {
    let mut open_at = at(FIRST_DAY, time!(09:15));
    bars.iter()
        .map(|[open, high, low, close]| {
            let end_at = at(FIRST_DAY, open_at.time() + Duration::minutes(5));
            let candle = Candle {
                open_at,
                end_at,
                known_at: end_at,
                bar: Bar {
                    open: Decimal::from(*open),
                    high: Decimal::from(*high),
                    low: Decimal::from(*low),
                    close: Decimal::from(*close),
                    volume: Some(Decimal::from(10)),
                    oi: None,
                },
            };
            open_at = end_at;
            candle
        })
        .collect()
}

fn bought(closed: Time, exit: i64) -> Trade {
    let gross = Decimal::from((exit - 1000) * 10);
    Trade {
        side: Side::Buy,
        units: 10,
        opened_at: at(FIRST_DAY, time!(09:20)),
        closed_at: at(FIRST_DAY, closed),
        entry: Decimal::from(1000),
        exit: Decimal::from(exit),
        gross,
        charges: Decimal::from(20),
        net: gross - Decimal::from(20),
    }
}

const FILLS: Fills = Fills {
    tick: Decimal::ONE,
    slippage: 0.0,
};

#[test]
fn a_moment_shows_what_was_known_and_what_each_change_would_have_done() {
    // Bought at 1000 at 09:20 with a stop at 960. At 09:30 the price is 1020,
    // so the nearer stop is 990.
    let made = |later: &[[i64; 4]], closed, exit| {
        let mut bars = vec![
            [990, 1100, 900, 1000],
            [1000, 1030, 995, 1010],
            [1010, 1025, 1005, 1020],
        ];
        bars.extend(later);
        let trades = [(bought(closed, exit), Decimal::from(960))];
        let all = past(
            &trades,
            "A",
            &candles(&bars),
            &[forecast(time!(09:30)), forecast(time!(09:45))],
            FILLS,
        );
        assert_eq!(all.len(), 1);
        all[0].clone()
    };
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} {b}");

    let up = made(
        &[[1022, 1040, 1015, 1035], [1035, 1050, 1030, 1050]],
        time!(09:40),
        1050,
    );
    near(up.gain, 0.048);
    // At 09:45 it was over.
    assert_eq!(up.moments.len(), 1);
    let first = &up.moments[0];
    near(first.facts[2], 1.02_f64.ln() / 0.02);
    // The high of 1100 was before the trade.
    near(first.facts[3], 1.03_f64.ln() / 0.02);
    near(first.facts[4], (1020.0_f64 / 960.0).ln() / 0.02);
    near(first.facts[5], 1.0 / 6.0);
    near(first.facts[6], 9.5);
    near(first.leave, 0.02);
    near(first.tighten.expect("room"), up.gain);

    // Touched at 990 before it went on to 1050.
    let dip = made(
        &[[1022, 1040, 985, 1035], [1035, 1050, 1030, 1050]],
        time!(09:40),
        1050,
    );
    near(dip.moments[0].tighten.expect("room"), -0.012);
    // Opened below the nearer stop: it fills there, not at the stop.
    let gap = made(
        &[[1022, 1040, 1015, 1035], [975, 980, 950, 955]],
        time!(09:40),
        960,
    );
    near(gap.moments[0].tighten.expect("room"), -0.027);
    // Closed at the open of a candle that fell later on.
    let before = made(
        &[[1022, 1040, 1015, 1035], [1035, 1036, 900, 910]],
        time!(09:35),
        1035,
    );
    near(before.moments[0].tighten.expect("room"), before.gain);
    // Closed at the open where the change would have been made.
    assert!(
        made(&[[1022, 1040, 1015, 1035]], time!(09:30), 1022)
            .moments
            .is_empty()
    );

    // What comes later changes the results and never the facts.
    assert_eq!(dip.moments[0].facts, first.facts);
    assert_eq!(gap.moments[0].facts, first.facts);
}

fn plan() -> FoldPlan {
    FoldPlan {
        train_days: 200,
        gap_days: 5,
        test_days: 60,
        anchored: true,
    }
}

/// Two trades a day, each asked about three times. When `edge` is set, a
/// trade far below its best goes on to lose, so leaving helps.
fn made_up(edge: bool, seed: u64) -> Vec<Past> {
    let mut random = Xoshiro256::new(seed);
    let mut out = Vec::new();
    for number in 0..500_i64 {
        let day = FIRST_DAY + Duration::days(number);
        for _ in 0..2 {
            let bad = random.below(3) == 0;
            let push = if edge && bad { -0.01 } else { 0.0 };
            let gain = push + 0.005 * noise(&mut random);
            let moments = [time!(10:15), time!(11:15), time!(12:15)]
                .map(|clock| {
                    let mut facts = [0.0; FACTS.len()];
                    facts[2] = if bad { -1.0 } else { 1.0 } + 0.1 * noise(&mut random);
                    facts[6] = f64::from(clock.hour());
                    Moment {
                        known_at: at(day, clock),
                        facts,
                        leave: 0.005 * noise(&mut random),
                        tighten: Some(gain + 0.001 * noise(&mut random)),
                    }
                })
                .to_vec();
            out.push(Past {
                day,
                ended_on: day,
                gain,
                moments,
            });
        }
    }
    out
}

#[test]
fn a_real_edge_passes_and_luck_does_not() {
    let versions: Vec<Box<dyn Method>> = vec![Box::new(Learned::new(0.5))];
    let mut record = Tries::default();
    let good = prove(
        "edge",
        &made_up(true, 1),
        &versions,
        &plan(),
        FAR,
        &mut record,
    )
    .expect("a proof");
    assert!(good.passed(), "{good:?}");
    assert!(good.gain > good.gain_alone && good.left > good.tightened);
    assert_eq!(record.tried["open trades: edge"].len(), 1);
    for seed in 2..6 {
        let luck = prove(
            "luck",
            &made_up(false, seed),
            &versions,
            &plan(),
            FAR,
            &mut record,
        )
        .expect("a proof");
        assert!(!luck.passed(), "{luck:?}");
    }
}

/// Always gives one answer, and refuses to learn from a trade that had not
/// ended by a given day.
#[derive(Clone, Copy)]
struct Always(Act, Date);

impl Method for Always {
    fn name(&self) -> &str {
        "always"
    }
    fn learn(&self, past: &[&Past]) -> Result<Box<dyn Keeper>, KeepError> {
        assert!(past.iter().all(|trade| trade.ended_on < self.1));
        assert!(!past.is_empty());
        Ok(Box::new(*self))
    }
}

impl Keeper for Always {
    fn acts(&self, facts: &[[f64; FACTS.len()]]) -> Result<Vec<Act>, KeepError> {
        Ok(vec![self.0; facts.len()])
    }
}

#[test]
fn only_the_first_change_counts_and_holding_never_passes() {
    let sealed = FIRST_DAY + Duration::days(400);
    let mut trades = made_up(true, 8);
    for trade in &mut trades {
        // Held for a month.
        trade.ended_on = trade.day + Duration::days(30);
        trade.gain = 0.0;
        for (moment, leave) in trade.moments.iter_mut().zip([0.01, -0.5, -0.5]) {
            moment.leave = leave;
            moment.tighten = None;
        }
    }
    let check = |act| {
        let mut record = Tries::default();
        sealed_check("x", &trades, &Always(act, sealed), sealed, &mut record).expect("a proof")
    };
    let left = check(Act::Leave);
    assert_eq!((left.asked, left.left), (200, 200));
    assert!((left.gain - 0.01).abs() < 1e-12);
    // Nowhere to move the stop to, so nothing was changed.
    for act in [Act::Hold, Act::Tighten] {
        let none = check(act);
        assert_eq!((none.left, none.tightened, none.gain), (0, 0, 0.0));
        assert!(!none.passed());
    }
}

#[test]
fn a_model_that_answers_in_text_gets_the_facts_and_nothing_else() {
    let ask = ask(Side::Buy, &[0.5; FACTS.len()]);
    let user: serde_json::Value = serde_json::from_str(&ask.user).expect("JSON");
    assert_eq!(user.as_object().expect("an object").len(), 2);
    assert_eq!(user["facts"].as_object().expect("facts").len(), FACTS.len());
    assert_eq!(
        read_answer(" {\"act\": \"tighten\"}\n").expect("an act"),
        Act::Tighten
    );
    for bad in [
        "{\"act\": \"add\"}",
        "{\"act\": \"tighten\", \"stop\": 90}",
        "leave",
        "{}",
    ] {
        assert!(read_answer(bad).is_err(), "{bad}");
    }
}
