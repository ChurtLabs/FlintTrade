//! The gate: any missing, late or odd answer is a skipped trade.

mod support;

use flinttrade_agent::forms::{Brief, Candidate, Forecast, OrderRequest, Pause, Risk, Skip, id};
use flinttrade_agent::gate::{Choice, Reading, decide};
use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use support::{FIRST_DAY, at};
use time::macros::time;

fn candidate() -> Candidate {
    Candidate {
        playbook: "breakout".into(),
        version: "v2".into(),
        symbol: "A".into(),
        side: Side::Buy,
        entry: Decimal::from(100),
        stop: Some(Decimal::from(98)),
        cost: Decimal::new(1, 3),
        known_at: at(FIRST_DAY, time!(10:00)),
    }
}

fn forecast() -> Forecast {
    Forecast {
        version: "f1".into(),
        symbol: "A".into(),
        day: FIRST_DAY,
        moment: 0,
        known_at: at(FIRST_DAY, time!(09:00)),
        variance: 1e-4,
        range: 0.0123,
        range_low: 0.005,
        range_high: 0.02,
        big_move: 0.018,
        big_move_odds: 0.25,
    }
}

fn choice() -> Choice {
    Choice {
        candidate: id(&candidate()),
        odds: 0.61,
        take: true,
        at: at(FIRST_DAY, time!(10:00:10)),
    }
}

fn brief() -> Brief {
    Brief {
        version: "r1".into(),
        day: FIRST_DAY,
        known_at: at(FIRST_DAY, time!(08:30)),
        risk: Risk::Usual,
        summary: String::new(),
        pauses: Vec::new(),
        playbooks: vec!["breakout".into()],
    }
}

fn pause(symbols: &[&str]) -> Pause {
    Pause {
        from: at(FIRST_DAY, time!(09:55)),
        until: at(FIRST_DAY, time!(10:15)),
        symbols: symbols.iter().map(|s| (*s).to_owned()).collect(),
        reason: "RBI".into(),
        sources: vec!["e1".into()],
    }
}

fn skip(
    candidate: &Candidate,
    forecast: Option<&Forecast>,
    reading: Reading<'_>,
    choice: Option<&Choice>,
) -> Option<Skip> {
    let now = at(FIRST_DAY, time!(10:00:20));
    let deadline = at(FIRST_DAY, time!(10:00:30));
    let decision = decide("c1", candidate, forecast, reading, choice, now, deadline);
    assert_eq!(decision.take(), decision.skip.is_none());
    decision.skip
}

#[test]
fn a_complete_set_of_answers_is_taken() {
    let (one, two, three, four) = (candidate(), forecast(), brief(), choice());
    let calendar = Reading::Calendar(&[]);
    assert_eq!(skip(&one, Some(&two), calendar, Some(&four)), None);
    let reader = Reading::Reader(Some(&three));
    assert_eq!(skip(&one, Some(&two), reader, Some(&four)), None);
}

#[test]
fn every_gap_is_a_skip_with_its_reason() {
    let (one, two, four) = (candidate(), forecast(), choice());
    let calendar = Reading::Calendar(&[]);

    for stop in [None, Some(100), Some(0)] {
        let mut wrong = one.clone();
        wrong.stop = stop.map(Decimal::from);
        let got = skip(&wrong, Some(&two), calendar, Some(&four));
        assert_eq!(got, Some(Skip::NoStop), "{stop:?}");
    }
    let got = skip(&one, Some(&two), Reading::Reader(None), Some(&four));
    assert_eq!(got, Some(Skip::NoBrief));
    let mut old = brief();
    old.day = FIRST_DAY - time::Duration::DAY;
    let got = skip(&one, Some(&two), Reading::Reader(Some(&old)), Some(&four));
    assert_eq!(got, Some(Skip::NoBrief), "yesterday's brief is no brief");
    let mut off = brief();
    off.playbooks.clear();
    let got = skip(&one, Some(&two), Reading::Reader(Some(&off)), Some(&four));
    assert_eq!(got, Some(Skip::PlaybookOff));

    for (symbols, expected) in [
        (&[][..], Some(Skip::Paused)),
        (&["A"][..], Some(Skip::Paused)),
        (&["B"][..], None),
    ] {
        let pauses = [pause(symbols)];
        let got = skip(&one, Some(&two), Reading::Calendar(&pauses), Some(&four));
        assert_eq!(got, expected);
        let mut quiet = brief();
        quiet.pauses = pauses.to_vec();
        let got = skip(&one, Some(&two), Reading::Reader(Some(&quiet)), Some(&four));
        assert_eq!(got, expected);
    }

    assert_eq!(
        skip(&one, None, calendar, Some(&four)),
        Some(Skip::NoForecast)
    );
    let mut other = two.clone();
    other.symbol = "B".into();
    assert_eq!(
        skip(&one, Some(&other), calendar, Some(&four)),
        Some(Skip::NoForecast)
    );
    assert_eq!(skip(&one, Some(&two), calendar, None), Some(Skip::NoAnswer));
    let changed = |change: fn(&mut Choice)| {
        let mut answer = choice();
        change(&mut answer);
        skip(&one, Some(&two), calendar, Some(&answer))
    };
    let late = changed(|a| a.at = at(FIRST_DAY, time!(10:00:31)));
    assert_eq!(late, Some(Skip::NoAnswer));
    assert_eq!(changed(|a| a.odds = f64::NAN), Some(Skip::BadAnswer));
    assert_eq!(changed(|a| a.odds = 1.2), Some(Skip::BadAnswer));
    assert_eq!(changed(|a| a.candidate.clear()), Some(Skip::BadAnswer));
    assert_eq!(changed(|a| a.take = false), Some(Skip::NotWorthIt));
}

#[test]
fn the_order_is_one_lot_and_its_note_is_the_facts() {
    let (one, two, four) = (candidate(), forecast(), choice());
    let now = at(FIRST_DAY, time!(10:00:20));
    let calendar = Reading::Calendar(&[]);
    let taken = decide("c1", &one, Some(&two), calendar, Some(&four), now, now);
    let order = OrderRequest::of(&taken, &one, &two).expect("an order");
    assert_eq!((order.lots, order.limit), (1, one.entry));
    assert_eq!(order.stop, Decimal::from(98));
    assert_eq!(
        order.note,
        "Playbook breakout, version v2. Enter at 100, stop at 98. Expected range to the close \
         1.23%, with 25% odds of a big move. Odds of a gain after costs 61%."
    );

    let skipped = decide("c1", &one, Some(&two), calendar, None, now, now);
    assert_eq!(OrderRequest::of(&skipped, &one, &two), None);
    let mut other = one.clone();
    other.entry = Decimal::from(200);
    assert_eq!(OrderRequest::of(&taken, &other, &two), None);
}
