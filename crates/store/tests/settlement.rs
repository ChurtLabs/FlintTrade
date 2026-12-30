//! Settlement prices: what was known, and when.
#![allow(clippy::unwrap_used, reason = "tests")]

use flinttrade_core::data::nse_settlement::Settlement;
use flinttrade_core::ist::IstDateTime;
use flinttrade_store::settlement::{LastDay, Settlements};
use tempfile::TempDir;
use time::Date;
use time::macros::{date, time};

const DAY: Date = date!(2026 - 12 - 28);
const NEXT: Date = date!(2026 - 12 - 29);
const CALL: &str = "NFO:NIFTY:2026-12-29:26000:CE";

fn call(price: &str) -> Settlement {
    Settlement {
        contract: CALL.to_owned(),
        price: price.parse().unwrap(),
        lot: 65,
        final_level: Some("25919.5".parse().unwrap()),
        underlying: Some("25390.65".parse().unwrap()),
    }
}

#[test]
fn a_price_is_known_from_midnight_and_its_correction_from_its_download() {
    let folder = TempDir::new().unwrap();
    let mut store = Settlements::open(folder.path()).unwrap();
    let days = (date!(2026 - 12 - 27), NEXT);
    let morning = IstDateTime::new(NEXT, time!(9:00));
    let noon = IstDateTime::new(NEXT, time!(12:00));
    store.save(date!(2026 - 12 - 27), morning, &[]).unwrap();
    store.save(DAY, morning, &[call("0.05")]).unwrap();
    store.save(DAY, morning, &[call("0.0500")]).unwrap();
    store.save(DAY, noon, &[call("0.1")]).unwrap();
    assert_eq!(store.missing(days).unwrap(), [NEXT]);

    let evening = IstDateTime::new(DAY, time!(23:59));
    assert_eq!(store.read(CALL, days, evening).unwrap(), []);
    let midnight = IstDateTime::new(NEXT, time!(0:00));
    let first = store.read(CALL, days, midnight).unwrap();
    assert_eq!((first.len(), first[0].day), (1, DAY));
    assert_eq!(first[0].price.to_string(), "0.05");
    assert_eq!(first[0].lot, 65);
    assert_eq!(first[0].underlying.unwrap().to_string(), "25390.65");
    assert_eq!(first[0].final_level.unwrap().to_string(), "25919.5");
    assert_eq!(first[0].known_at, midnight);
    let corrected = store.read(CALL, days, noon).unwrap();
    assert_eq!(corrected[0].price.to_string(), "0.1");
    assert_eq!(corrected[0].known_at, noon);
    let later = IstDateTime::new(NEXT, time!(13:00));
    let lot = Settlement {
        lot: 75,
        ..call("0.1")
    };
    store.save(DAY, later, &[lot]).unwrap();
    assert_eq!(store.read(CALL, days, later).unwrap()[0].lot, 75);
}

#[test]
fn a_last_day_gives_the_final_level_and_tells_a_holiday_from_a_missing_file() {
    let folder = TempDir::new().unwrap();
    let mut store = Settlements::open(folder.path()).unwrap();
    let evening = IstDateTime::new(NEXT, time!(21:05));
    let going_on = Settlement {
        contract: "NFO:NIFTYNXT50:2027-01-26:FUT".to_owned(),
        final_level: None,
        ..call("70000")
    };
    assert_eq!(store.last_day("NFO:NIFTY", NEXT).unwrap(), LastDay::NoFile);
    store.save(DAY, evening, &[]).unwrap();
    assert_eq!(store.last_day("NFO:NIFTY", DAY).unwrap(), LastDay::Closed);
    store.save(NEXT, evening, &[call("0"), going_on]).unwrap();
    let level = LastDay::Traded("25919.5".parse().ok());
    assert_eq!(store.last_day("NFO:NIFTY", NEXT).unwrap(), level);
    let none = LastDay::Traded(None);
    assert_eq!(store.last_day("NFO:NIFTYNXT50", NEXT).unwrap(), none);
    assert_eq!(store.last_day("NFO:NIFT", NEXT).unwrap(), none);

    let corrected = Settlement {
        final_level: "25920".parse().ok(),
        ..call("0")
    };
    let night = IstDateTime::new(NEXT, time!(23:00));
    store.save(NEXT, night, &[corrected]).unwrap();
    let level = LastDay::Traded("25920".parse().ok());
    assert_eq!(store.last_day("NFO:NIFTY", NEXT).unwrap(), level);
}
