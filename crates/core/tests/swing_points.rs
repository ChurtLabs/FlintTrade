//! Swing points against the answers of the detector they were rewritten from.

use flinttrade_core::indicators::swing::{
    Confirmed, Swing, SwingPoints, Turn, Turns, swing_points,
};
use serde_json::{Value, json};

fn told(kind: &str, swing: Swing) -> Value {
    let turn = match swing.turn {
        Turn::High => "high",
        Turn::Low => "low",
    };
    json!([kind, turn, swing.price, swing.candle])
}

#[test]
fn the_turns_and_breaks_are_those_of_the_old_detector() {
    let cases: Value =
        serde_json::from_str(include_str!("vectors/indicators/swing_points.json")).expect("json");
    let mut turns = 0;
    for case in cases.as_array().expect("cases") {
        let watches = case["watches"].as_u64().expect("watches");
        let mut points = SwingPoints::new(usize::try_from(watches).expect("small")).expect("new");
        for (at, row) in case["candles"].as_array().expect("rows").iter().enumerate() {
            let price = |index: usize| row[index].as_f64().expect("a price");
            let (high, low, close) = (price(0), price(1), price(2));
            let news = match points.push(high, low, close) {
                Some(Confirmed::New(swing)) => told("new", swing),
                Some(Confirmed::Moved(swing)) => told("moved", swing),
                None => Value::Null,
            };
            turns += usize::from(!news.is_null());
            let same = |one: &Value, other: &Value| {
                one.as_array()
                    .map(|parts| (&parts[0], &parts[1], parts[2].as_f64(), &parts[3]))
                    == other
                        .as_array()
                        .map(|parts| (&parts[0], &parts[1], parts[2].as_f64(), &parts[3]))
            };
            assert!(same(&news, &row[3]), "candle {at}: {news} for {}", row[3]);
            // The old one only looked for lows that broke.
            let broken = points
                .broken(high, low)
                .filter(|one| one.swing.turn == Turn::Low)
                .map(|one| [one.swing.price, one.highest, one.lowest]);
            let wanted = row[4]
                .as_array()
                .map(|parts| [0, 1, 2].map(|at| parts[at].as_f64().expect("a price")));
            assert_eq!(broken, wanted, "candle {at}");
        }
    }
    assert_eq!(turns, 126);
}

#[test]
fn a_turn_is_known_only_at_the_candle_that_confirms_it() {
    // Down to 90, then two candles that close and reach higher.
    let high = [101.0, 96.0, 92.0, 95.0, 97.0, 99.0];
    let low = [99.0, 94.0, 90.0, 91.0, 93.0, 95.0];
    let close = [100.0, 95.0, 91.0, 94.0, 96.0, 98.0];
    let (highs, lows) = swing_points(&high, &low, &close, 2).expect("points");
    assert!(lows[..4].iter().all(|price| price.is_nan()));
    assert_eq!(highs[2], 101.0);
    assert_eq!(lows[4..], [90.0, 90.0]);
}

#[test]
fn a_high_that_breaks_is_told_once() {
    let mut points = SwingPoints::new(1).expect("new");
    points.push(105.0, 100.0, 104.0);
    points.push(103.0, 98.0, 99.0);
    assert_eq!(points.high().map(|swing| swing.price), Some(105.0));
    points.push(106.0, 99.0, 105.5);
    let broken = points.broken(106.0, 99.0);
    // The same candle confirmed a low, so the high is no longer the last turn.
    assert_eq!(broken, None);
    assert_eq!(points.low().map(|swing| swing.price), Some(98.0));
    assert!(points.broken(106.0, 97.0).is_some());
    assert_eq!(points.broken(106.0, 96.0), None);
    assert!(SwingPoints::new(0).is_err());
    assert!(swing_points(&[1.0], &[1.0, 2.0], &[1.0], 2).is_err());
}

#[test]
fn a_high_stands_out_once_the_candles_after_it_are_lower() {
    let mut turns = Turns::new(Turn::High, 2, 1).expect("new");
    let known =
        [3.0, 5.0, 7.0, 6.0, 7.0, 7.0, 4.0, f64::NAN, 9.0, 1.0].map(|high| turns.push(high));
    let (seven, none) = (Some(7.0), None);
    let wanted = [
        none, none, none, seven, seven, seven, seven, seven, seven, seven,
    ];
    assert_eq!(known, wanted);

    let mut turns = Turns::new(Turn::Low, 1, 2).expect("new");
    let known = [5.0, 3.0, 4.0, 4.0, 2.0, 2.0, 3.0, 3.0].map(|low| turns.push(low));
    let wanted = [
        none,
        none,
        none,
        Some(3.0),
        Some(3.0),
        Some(3.0),
        Some(3.0),
        Some(2.0),
    ];
    assert_eq!(known, wanted);
    assert!(Turns::new(Turn::Low, 0, 2).is_err() && Turns::new(Turn::Low, 2, 0).is_err());
}
