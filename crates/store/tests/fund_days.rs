//! What foreign and Indian funds bought and sold, kept by day.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_store::fund_days::{DB_NAME, Fund, FundDays, FundDaysError, Traded};
use time::Date;
use time::macros::{date, time};

const MONDAY: Date = date!(2026 - 12 - 28);
const TUESDAY: Date = date!(2026 - 12 - 29);

fn traded(bought: i64, sold: i64) -> Traded {
    Traded {
        bought: Decimal::new(bought, 2),
        sold: Decimal::new(sold, 2),
    }
}

fn evening(day: Date) -> IstDateTime {
    IstDateTime::new(day, time!(18:30))
}

#[test]
fn the_days_are_there_after_a_restart() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join(DB_NAME);
    let monday = [
        (MONDAY, Fund::Foreign, traded(1_000_050, 1_200_000)),
        (MONDAY, Fund::Indian, traded(1_500_000, 1_100_000)),
    ];
    let mut days = FundDays::open(&path).expect("open");
    assert_eq!(days.keep(&monday, evening(MONDAY)).expect("keep"), 2);
    drop(days);

    let mut days = FundDays::open(&path).expect("open");
    let tuesday = [(TUESDAY, Fund::Foreign, traded(5, 7))];
    days.keep(&tuesday, evening(TUESDAY)).expect("keep");
    let found = days.since(MONDAY, evening(TUESDAY)).expect("read");
    assert_eq!(found.len(), 2);
    assert_eq!(found[&MONDAY], [Some(monday[0].2), Some(monday[1].2)]);
    assert_eq!(found[&TUESDAY], [Some(traded(5, 7)), None]);
    let found = days.since(TUESDAY, evening(TUESDAY)).expect("read");
    assert_eq!(found.keys().collect::<Vec<_>>(), [&TUESDAY]);
}

#[test]
fn a_corrected_day_is_read_as_it_was_known() {
    let dir = tempfile::tempdir().expect("dir");
    let mut days = FundDays::open(&dir.path().join(DB_NAME)).expect("open");
    let first = [(MONDAY, Fund::Foreign, traded(100, 50))];
    days.keep(&first, evening(MONDAY)).expect("keep");
    // The same again is nothing new.
    assert_eq!(days.keep(&first, evening(TUESDAY)).expect("keep"), 0);
    let corrected = [(MONDAY, Fund::Foreign, traded(110, 50))];
    assert_eq!(days.keep(&corrected, evening(TUESDAY)).expect("keep"), 1);

    let on = |at| days.since(MONDAY, at).expect("read").get(&MONDAY).copied();
    assert_eq!(on(evening(MONDAY)), Some([Some(traded(100, 50)), None]));
    assert_eq!(on(evening(TUESDAY)), Some([Some(traded(110, 50)), None]));
    // Before the first was seen nothing was known.
    assert_eq!(on(IstDateTime::new(MONDAY, time!(15:30))), None);
}

#[test]
fn a_newer_versions_file_is_left_alone() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join(DB_NAME);
    let days = FundDays::open(&path).expect("open");
    days.connection()
        .execute_batch("PRAGMA user_version = 2")
        .expect("version");
    drop(days);
    assert!(matches!(
        FundDays::open(&path),
        Err(FundDaysError::Newer(2))
    ));
}
