//! Replays the en-IN golden vectors recorded from the browser's own en-IN
//! formatting by `scripts/record_view_vectors/en_in.mjs`.

use std::str::FromStr;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_view::en_in;
use serde::Deserialize;
use time::Date;
use time::macros::format_description;

#[derive(Deserialize)]
struct Vectors {
    numbers: Vec<NumberCase>,
    rupees: Vec<NumberCase>,
    dates: Vec<DateCase>,
    times: Vec<TimeCase>,
}

#[derive(Deserialize)]
struct NumberCase {
    value: String,
    places: u32,
    expected: String,
}

#[derive(Deserialize)]
struct DateCase {
    date: String,
    expected: String,
}

#[derive(Deserialize)]
struct TimeCase {
    unix_millis: i64,
    expected: String,
}

fn vectors() -> Vectors {
    serde_json::from_str(include_str!("vectors/en_in.json")).expect("vectors parse")
}

fn decimal(text: &str) -> Decimal {
    Decimal::from_str(text).expect("decimal")
}

#[test]
fn numbers_match_the_browser() {
    let cases = vectors().numbers;
    assert!(cases.len() > 900);
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let got = en_in::number(decimal(&case.value), case.places);
            (got != case.expected).then(|| {
                format!(
                    "{} at {}: {got} != {}",
                    case.value, case.places, case.expected
                )
            })
        })
        .collect();
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn rupees_match_the_browser() {
    let cases = vectors().rupees;
    assert!(cases.len() > 900);
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let got = en_in::rupees(decimal(&case.value), case.places);
            (got != case.expected).then(|| {
                format!(
                    "{} at {}: {got} != {}",
                    case.value, case.places, case.expected
                )
            })
        })
        .collect();
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn dates_match_the_browser() {
    let format = format_description!("[year]-[month]-[day]");
    for case in vectors().dates {
        let date = Date::parse(&case.date, format).expect("date");
        assert_eq!(en_in::date(date), case.expected, "{}", case.date);
    }
}

#[test]
fn ist_times_match_the_browser() {
    for case in vectors().times {
        let moment = IstDateTime::from_unix_millis(case.unix_millis).expect("in range");
        assert_eq!(
            en_in::time(moment.time()),
            case.expected,
            "{}",
            case.unix_millis
        );
    }
}
