//! A strategy's record on the Practice account.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::journal::forward::{Event, What};
use flinttrade_store::strategy_record::{DB_NAME, Ran, RecordError, StrategyRecordDb};
use serde_json::json;
use time::macros::datetime;

fn ran(version: i64, symbol: &str) -> Ran {
    Ran {
        strategy: 7,
        version,
        name: "Up".to_owned(),
        settings: json!({"period": 9}),
        exchange: "NSE".to_owned(),
        symbol: symbol.to_owned(),
        product: "MIS".to_owned(),
    }
}

fn event(second: i64, what: What) -> Event {
    let at = datetime!(2026-12-18 09:25:00.123 +5:30) + time::Duration::seconds(second);
    Event {
        run: "one".to_owned(),
        at: IstDateTime::from_offset(at),
        what,
    }
}

fn bought(price: Option<Decimal>) -> What {
    What::Filled {
        is_buy: true,
        units: Decimal::from(10),
        price,
        charges: Decimal::new(1234, 2),
        reason: "entry".to_owned(),
    }
}

#[test]
fn what_was_added_is_read_back_by_what_ran() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("made").join(DB_NAME);
    let refused = What::Refused {
        code: "decision_model_denied".to_owned(),
    };
    let first = event(0, bought(Some(Decimal::new(10_605, 2))));
    let second = event(1, refused);
    let third = event(2, bought(None));
    let db = StrategyRecordDb::open(&path).expect("open");
    db.add(&ran(1, "SBIN"), &first).expect("add");
    db.add(&ran(2, "SBIN"), &second).expect("add");
    db.add(&ran(1, "SBIN"), &third).expect("add");
    db.add(&ran(1, "ITC"), &third).expect("add");
    drop(db);

    let db = StrategyRecordDb::open(&path).expect("open again");
    let wanted = vec![
        (ran(1, "ITC"), vec![third.clone()]),
        (ran(1, "SBIN"), vec![first, third]),
        (ran(2, "SBIN"), vec![second]),
    ];
    assert_eq!(db.of(7).expect("read"), wanted);
    assert!(db.of(8).expect("read").is_empty());
}

#[test]
fn nothing_in_it_can_be_changed_or_removed() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join(DB_NAME);
    let db = StrategyRecordDb::open(&path).expect("open");
    db.add(&ran(1, "SBIN"), &event(0, bought(None)))
        .expect("add");
    for change in ["DELETE FROM events", "UPDATE events SET price = '1'"] {
        let error = db.connection().execute(change, []).expect_err(change);
        assert!(error.to_string().contains("permanent"), "{error}");
    }
    let newer = "PRAGMA user_version = 2";
    db.connection().execute_batch(newer).expect("newer");
    let error = StrategyRecordDb::open(&path).expect_err("newer");
    assert!(matches!(error, RecordError::Newer(2)), "{error}");
}
