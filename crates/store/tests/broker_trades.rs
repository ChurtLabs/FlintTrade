//! The brokers' fills as the journal keeps and shows them.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::codes::Side::{Buy, Sell};
use flinttrade_core::ist::IstDateTime;
use flinttrade_store::broker_trades::{
    AccountDay, BrokerFill, BrokerTradesDb, BrokerTradesError, Contract, JournalFill, Opening,
};
use time::macros::{date, time};
use time::{Date, Duration, Weekday};

const MAIN: &str = "upstox:main";
/// A Monday.
const MONDAY: Date = date!(2026 - 12 - 28);

struct Kept {
    dir: tempfile::TempDir,
    db: BrokerTradesDb,
}

fn kept() -> Kept {
    let dir = tempfile::tempdir().expect("dir");
    let db = BrokerTradesDb::open(&dir.path().join("broker_trades.sqlite")).expect("open");
    Kept { dir, db }
}

fn contract(symbol: &str, exchange: &str, product: &str) -> Contract {
    [exchange, symbol, product].map(ToOwned::to_owned)
}

fn call() -> Contract {
    contract("NIFTY05JAN2726000CE", "NFO", "NRML")
}

/// The day's `number`th fill.
fn fill(day: Date, number: i64, side: Side, quantity: i64, price: i64) -> BrokerFill {
    let morning = IstDateTime::new(day, time!(10:00)).as_offset();
    BrokerFill {
        trade_id: format!("T{number}"),
        order_id: format!("O{number}"),
        contract: call(),
        side,
        quantity,
        price: price.into(),
        at: IstDateTime::from_offset(morning + Duration::minutes(number)),
        lot: Some(65),
    }
}

fn look(day: Date, began: (i64, Option<i64>), fills: Vec<BrokerFill>) -> AccountDay {
    AccountDay {
        day,
        fills,
        openings: vec![Opening {
            contract: call(),
            quantity: began.0,
            average: began.1.map(Decimal::from),
        }],
        unnamed: Vec::new(),
        ended: true,
    }
}

impl Kept {
    fn keep(&mut self, look: &AccountDay) {
        self.db.keep(MAIN, look).expect("kept");
    }

    fn from(&mut self, first: Date) -> Vec<JournalFill> {
        self.db.journal(first, date!(2027 - 12 - 31)).expect("read")
    }

    fn unclear(&mut self) -> Vec<bool> {
        let fills = self.from(MONDAY);
        fills.iter().map(|fill| fill.unclear).collect()
    }

    fn results(&mut self) -> Vec<Option<Decimal>> {
        self.from(MONDAY).iter().map(|fill| fill.pnl).collect()
    }
}

fn made(rupees: i64) -> Option<Decimal> {
    Some(rupees.into())
}

#[test]
fn a_day_opened_and_closed_has_its_result() {
    let mut kept = kept();
    let day = look(
        MONDAY,
        (0, None),
        vec![
            fill(MONDAY, 1, Buy, 65, 100),
            fill(MONDAY, 2, Buy, 65, 110),
            fill(MONDAY, 3, Sell, 65, 125),
            fill(MONDAY, 4, Sell, 130, 90),
        ],
    );
    // Read twice, it is there once.
    kept.keep(&day);
    kept.keep(&day);
    // The last closed one lot and sold one short.
    assert_eq!(kept.results(), [None, None, made(1_300), made(-975)]);
    let told = kept.from(MONDAY);
    assert_eq!(told[2].entry_price, made(105));
    assert_eq!(told[2].exit_price, made(125));
    assert_eq!(told[0].timestamp, "2026-12-28T04:31:00");
    assert_eq!((told[0].mode, told[0].account.as_str()), ("live", MAIN));
    assert!(told.iter().all(|fill| fill.fees > Some(Decimal::ZERO)));
}

#[test]
fn a_look_that_lacks_the_names_does_not_lose_them() {
    let mut kept = kept();
    let mut early = look(MONDAY, (0, None), vec![fill(MONDAY, 1, Buy, 65, 100)]);
    let named = early.clone();
    let theirs = contract("NIFTY 26000 CE 05 JAN 27", "NFO", "NRML");
    early.fills[0].contract.clone_from(&theirs);
    early.fills[0].lot = None;
    early.openings[0].contract.clone_from(&theirs);
    early.unnamed = vec![theirs.clone()];
    // The broker's own name until there is a better one, and never after.
    kept.keep(&early);
    assert_eq!(kept.from(MONDAY)[0].symbol, theirs[1]);
    kept.keep(&named);
    let best = kept.from(MONDAY);
    assert_eq!(best[0].symbol, call()[1]);
    assert!(best[0].fees > Some(Decimal::ZERO));
    kept.keep(&early);
    assert_eq!(kept.from(MONDAY), best);
}

#[test]
fn a_position_carried_over_keeps_its_cost() {
    let mut kept = kept();
    let tuesday = MONDAY + Duration::days(1);
    kept.keep(&look(
        MONDAY,
        (0, None),
        vec![fill(MONDAY, 1, Buy, 65, 100)],
    ));
    // The broker's own average is the day's settlement price.
    kept.keep(&look(
        tuesday,
        (65, Some(120)),
        vec![fill(tuesday, 1, Sell, 65, 130)],
    ));
    assert_eq!(kept.results(), [None, made(1_950)]);
    // Asked for alone, the day still knows what it closed.
    let one = kept.from(tuesday);
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].pnl, made(1_950));
}

#[test]
fn a_weekend_is_not_a_missed_day_and_a_weekday_is() {
    let friday = date!(2027 - 01 - 01);
    assert_eq!(friday.weekday(), Weekday::Friday);
    for (sold_on, result) in [
        (date!(2027 - 01 - 04), made(1_950)),
        // Monday was not read: what was held may have changed hands.
        (date!(2027 - 01 - 05), made(650)),
    ] {
        let mut kept = kept();
        kept.keep(&look(
            friday,
            (0, None),
            vec![fill(friday, 1, Buy, 65, 100)],
        ));
        kept.keep(&look(
            sold_on,
            (65, Some(120)),
            vec![fill(sold_on, 1, Sell, 65, 130)],
        ));
        assert_eq!(kept.results(), [None, result], "{sold_on}");
    }
}

#[test]
fn what_is_not_known_gives_no_result() {
    // Held from before, at a price the broker does not say.
    let mut unsaid = kept();
    let sold = vec![
        fill(MONDAY, 1, Sell, 65, 130),
        fill(MONDAY, 2, Buy, 65, 100),
        fill(MONDAY, 3, Sell, 65, 110),
    ];
    unsaid.keep(&look(MONDAY, (65, None), sold.clone()));
    // Flat once, so what follows is known.
    assert_eq!(unsaid.results(), [None, None, made(650)]);
    // A close without a result is told apart from an opening.
    assert_eq!(unsaid.unclear(), [true, false, false]);

    // The average is kept from a look before the contract traded.
    let mut before = kept();
    let mut first = look(MONDAY, (65, Some(100)), Vec::new());
    first.ended = false;
    before.keep(&first);
    before.keep(&look(MONDAY, (65, None), sold));
    assert_eq!(before.results()[0], made(1_950));

    // What the day began with was not kept at all.
    let mut lost = kept();
    let mut day = look(MONDAY, (0, None), vec![fill(MONDAY, 1, Sell, 65, 130)]);
    day.fills.push(fill(MONDAY, 2, Buy, 65, 100));
    day.openings.clear();
    lost.keep(&day);
    assert_eq!(lost.results(), [None, None]);
    assert_eq!(lost.unclear(), [true, true]);
}

#[test]
fn a_commodity_has_no_result_or_charges() {
    let mut kept = kept();
    let gold = contract("GOLDM05JAN27FUT", "MCX", "NRML");
    let mut day = look(
        MONDAY,
        (0, None),
        vec![fill(MONDAY, 1, Buy, 1, 100), fill(MONDAY, 2, Sell, 1, 110)],
    );
    for fill in &mut day.fills {
        fill.contract.clone_from(&gold);
    }
    day.openings[0].contract = gold;
    kept.keep(&day);
    for fill in kept.from(MONDAY) {
        assert_eq!((fill.pnl, fill.fees), (None, None));
    }
    assert_eq!(kept.unclear(), [false, true]);
}

#[test]
fn an_orders_charges_are_counted_once_and_shared() {
    let mut parts = kept();
    let mut fills: Vec<_> = (1..=3).map(|n| fill(MONDAY, n, Buy, 65, 100)).collect();
    for fill in &mut fills {
        fill.order_id = "O1".to_owned();
    }
    parts.keep(&look(MONDAY, (0, None), fills));
    let mut whole = kept();
    whole.keep(&look(
        MONDAY,
        (0, None),
        vec![fill(MONDAY, 1, Buy, 195, 100)],
    ));
    let sum = |told: Vec<JournalFill>| -> Decimal { told.iter().filter_map(|f| f.fees).sum() };
    let one = sum(whole.from(MONDAY));
    // Upstox asks 20 rupees an order, with GST on it.
    assert!(one > Decimal::from(23), "{one}");
    assert_eq!(sum(parts.from(MONDAY)), one);
}

#[test]
fn accounts_are_kept_apart() {
    let mut kept = kept();
    kept.keep(&look(
        MONDAY,
        (0, None),
        vec![fill(MONDAY, 1, Buy, 65, 100)],
    ));
    let other = look(MONDAY, (0, None), vec![fill(MONDAY, 1, Sell, 65, 130)]);
    kept.db.keep("zerodha:main", &other).expect("kept");
    assert_eq!(kept.results(), [None, None]);
}

#[test]
fn what_cannot_be_read_is_an_error() {
    let Kept { dir, db } = kept();
    drop(db);
    let path = dir.path().join("broker_trades.sqlite");
    let raw = rusqlite::Connection::open(&path).expect("open");
    raw.execute_batch(
        "INSERT INTO fills VALUES ('upstox:main', '2026-12-28', 'NSE', 'T', 'O', 'SBIN', 'CNC',
                                   'BUY', 1, 'dear', 1, 1);",
    )
    .expect("written");
    let mut db = BrokerTradesDb::open(&path).expect("open");
    let told = db.journal(MONDAY, MONDAY);
    assert!(matches!(told, Err(BrokerTradesError::Unreadable("price"))));
    raw.execute_batch("PRAGMA user_version = 9").expect("newer");
    let newer = BrokerTradesDb::open(&path);
    assert!(matches!(newer, Err(BrokerTradesError::Newer(9))));
}
