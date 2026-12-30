//! Delivery figures: what was known, and when.
#![allow(clippy::unwrap_used, reason = "tests")]

use flinttrade_core::data::nse_delivery::Delivery;
use flinttrade_core::ist::IstDateTime;
use flinttrade_store::delivery::{Delivered, Deliveries};
use tempfile::TempDir;
use time::Date;
use time::macros::{date, time};

const DAY: Date = date!(2026 - 12 - 28);
const NEXT: Date = date!(2026 - 12 - 29);

fn itc(traded: u64, delivered: Option<u64>) -> Delivery {
    Delivery {
        symbol: "ITC".to_owned(),
        series: "EQ".to_owned(),
        traded,
        delivered,
    }
}

fn figures(store: &Deliveries, as_of: IstDateTime) -> Vec<(u64, Option<u64>)> {
    let found = store.read("ITC", (DAY, NEXT), as_of).unwrap();
    found.iter().map(|d| (d.traded, d.delivered)).collect()
}

#[test]
fn a_correction_is_kept_beside_the_first_figure() {
    let folder = TempDir::new().unwrap();
    let mut store = Deliveries::open(folder.path()).unwrap();
    let morning = IstDateTime::new(NEXT, time!(9:00));
    store.save(DAY, morning, &[itc(100, None)]).unwrap();
    store.save(DAY, morning, &[itc(100, None)]).unwrap();
    let noon = IstDateTime::new(NEXT, time!(12:00));
    store.save(DAY, noon, &[itc(100, Some(60))]).unwrap();
    drop(store);

    let store = Deliveries::open(folder.path()).unwrap();
    let evening = IstDateTime::new(DAY, time!(23:59));
    assert_eq!(figures(&store, evening), []);
    let midnight = IstDateTime::new(NEXT, time!(0:00));
    assert_eq!(figures(&store, midnight), [(100, None)]);
    assert_eq!(figures(&store, noon), [(100, Some(60))]);
    // The one in use says from when, and the one before it is still there.
    let of = |found: Vec<Delivered>| -> Vec<_> {
        found.iter().map(|d| (d.delivered, d.known_at)).collect()
    };
    let days = (DAY, NEXT);
    let last = store.read("ITC", days, noon).unwrap();
    assert_eq!(of(last), [(Some(60), noon)]);
    let all = |as_of| of(store.versions("ITC", days, as_of).unwrap());
    assert_eq!(all(noon), [(None, midnight), (Some(60), noon)]);
    assert_eq!(all(midnight), [(None, midnight)]);
}

#[test]
fn a_figure_read_the_same_evening_is_known_from_then() {
    let folder = TempDir::new().unwrap();
    let mut store = Deliveries::open(folder.path()).unwrap();
    let evening = IstDateTime::new(DAY, time!(20:00));
    store.save(DAY, evening, &[itc(100, Some(60))]).unwrap();
    assert_eq!(figures(&store, evening), [(100, Some(60))]);
}

#[test]
fn a_day_without_trading_is_not_asked_for_again() {
    let folder = TempDir::new().unwrap();
    let mut store = Deliveries::open(folder.path()).unwrap();
    let days = (date!(2026 - 12 - 27), NEXT);
    let now = IstDateTime::new(NEXT, time!(9:00));
    store.save(date!(2026 - 12 - 27), now, &[]).unwrap();
    assert_eq!(store.missing(days).unwrap(), [DAY, NEXT]);
}

#[test]
fn a_usual_day_is_the_average_of_the_days_with_trading() {
    let folder = TempDir::new().unwrap();
    let mut store = Deliveries::open(folder.path()).unwrap();
    let row = |symbol: &str, series: &str, traded| Delivery {
        symbol: symbol.to_owned(),
        series: series.to_owned(),
        ..itc(traded, None)
    };
    let first = date!(2026 - 12 - 24);
    let now = IstDateTime::new(date!(2026 - 12 - 30), time!(9:00));
    store
        .save(
            first,
            now,
            &[itc(100, None), row("ITC", "BE", 50), row("IOC", "EQ", 7)],
        )
        .unwrap();
    store
        .save(DAY, now, &[itc(9_999, None), row("IOC", "EQ", 0)])
        .unwrap();
    let later = IstDateTime::new(date!(2026 - 12 - 30), time!(10:00));
    // Corrected.
    store.save(DAY, later, &[itc(250, None)]).unwrap();
    let usual = |days, least| store.usual(days, least, later).unwrap();
    let itc = ("ITC".to_owned(), 200);
    assert_eq!(usual((first, DAY), 2), std::slice::from_ref(&itc));
    assert_eq!(usual((first, DAY), 1), [("IOC".to_owned(), 7), itc]);
    assert_eq!(usual((DAY, DAY), 1), [("ITC".to_owned(), 250)]);
}
