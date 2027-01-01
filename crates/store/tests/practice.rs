//! The Practice account against one today's Python kept
//! (`scripts/record_store_fixtures/practice.py`), and one changed here for
//! Python to go on from
//! (`packages/core/data/tests/test_rust_practice_account.py`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr as _;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::{
    ModifyRequest, PlaceRequest, PracticeBook, PracticeConfig, PracticeStatus, PriceSource, Refusal,
};
use flinttrade_store::practice::{
    Mark, PracticeRead, PracticeStore, PracticeStoreError, journal_fills, make, read,
};
use rusqlite::Connection;
use rusqlite::types::Value as Sql;
use serde_json::Value;
use time::macros::date;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/practice")
        .join(name)
}

fn recorded(name: &str) -> Value {
    serde_json::from_str(&fs::read_to_string(fixture(name)).expect("fixture")).expect("JSON")
}

fn d(text: &str) -> Decimal {
    Decimal::from_str(text).expect("decimal")
}

fn at(hour: u8, minute: u8, second: u8) -> IstDateTime {
    IstDateTime::new(
        date!(2026 - 12 - 24),
        time::Time::from_hms(hour, minute, second).expect("time"),
    )
}

fn new_book() -> PracticeBook {
    PracticeBook::new(PracticeConfig::default()).expect("book")
}

/// A private copy of the recorded account.
struct Account {
    _dir: tempfile::TempDir,
    path: PathBuf,
    store: PracticeStore,
    book: PracticeBook,
}

fn account() -> Account {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("state.sqlite");
    fs::copy(fixture("state.sqlite"), &path).expect("copy");
    Account {
        store: PracticeStore::at(&path),
        path,
        _dir: dir,
        book: new_book(),
    }
}

impl Account {
    fn place(&mut self, now: IstDateTime, request: &PlaceRequest) -> String {
        let placed = self
            .store
            .change(&mut self.book, now, None, |book, _| {
                book.place(request, now).expect("placed")
            })
            .expect("saved");
        let ids = self.store.ids().expect("ids");
        ids.id(placed.order_id).expect("id").to_owned()
    }

    fn tick(&mut self, now: IstDateTime, exchange: &str, symbol: &str, ltp: &str) -> usize {
        let ltp = d(ltp);
        let mark = Mark {
            exchange,
            symbol,
            ltp,
            at: now,
        };
        self.store
            .change(&mut self.book, now, Some(mark), |book, _| {
                book.process_tick(exchange, symbol, ltp, now).len()
            })
            .expect("saved")
    }

    /// The changes `steps` makes in the recorder.
    fn steps(&mut self) {
        let ltp = Some(PriceSource::Ltp);
        let mut buy = PlaceRequest::market("INFY", "NSE", Side::Buy, 20, d("1490.55"));
        buy.price_source = ltp;
        self.place(at(10, 0, 0), &buy);
        let mut sell = PlaceRequest::market("INFY", "NSE", Side::Sell, 20, d("1500"));
        sell.order_type = OrderType::Limit;
        sell.strategy = "Target".to_owned();
        self.place(at(10, 1, 0), &sell);
        assert_eq!(self.tick(at(10, 2, 0), "NSE", "INFY", "1501.25"), 1);

        let symbol = "NIFTY29DEC2624000CE";
        let mut call = PlaceRequest::market(symbol, "NFO", Side::Buy, 75, d("120"));
        call.order_type = OrderType::Limit;
        call.product = Product::Nrml;
        let id = self.place(at(10, 3, 0), &call);
        let cheaper = ModifyRequest {
            price: Some(d("118.05")),
            ..ModifyRequest::default()
        };
        self.store
            .change(&mut self.book, at(10, 4, 0), None, |book, ids| {
                let number = ids.number(&id).expect("number");
                book.modify(number, &cheaper, at(10, 4, 0))
            })
            .expect("saved")
            .expect("modified");
        assert_eq!(self.tick(at(10, 5, 0), "NFO", symbol, "117.4"), 1);

        let mut dollars =
            PlaceRequest::market("EURUSD26DECFUT", "CDS", Side::Buy, 1000, d("1.0823"));
        dollars.product = Product::Nrml;
        self.place(at(10, 6, 0), &dollars);
        let mut itc = PlaceRequest::market("ITC", "NSE", Side::Buy, 5, d("400"));
        itc.order_type = OrderType::Limit;
        itc.product = Product::Cnc;
        let id = self.place(at(10, 7, 0), &itc);
        self.store
            .change(&mut self.book, at(10, 8, 0), None, |book, ids| {
                book.cancel(ids.number(&id).expect("number"), at(10, 8, 0))
            })
            .expect("saved")
            .expect("cancelled");
        assert_eq!(self.tick(at(10, 9, 0), "NSE", "SBIN", "790"), 1);
        assert_eq!(self.tick(at(15, 20, 0), "NSE", "SBIN", "795.05"), 0);
        let marks = BTreeMap::from([("NSE:SBIN".to_owned(), (d("795.05"), at(15, 20, 0)))]);
        let now = at(15, 20, 5);
        let closed = self
            .store
            .change(&mut self.book, now, None, |book, _| {
                book.square_off_intraday(&marks, |_, _| Some(true), now)
            })
            .expect("saved");
        assert_eq!((closed.closed.len(), closed.cancelled.len()), (1, 1));
    }
}

/// The columns `after.json` holds for each table.
const TABLES: [(&str, &str); 6] = [
    ("capital", "initial, current, used_margin"),
    (
        "sandbox_config",
        "starting_capital, futures_leverage, squareoff_time, fno_squareoff_time, mcx_squareoff_time",
    ),
    (
        "positions",
        "symbol, exchange, product, net_qty, avg_price, buy_qty, buy_value, sell_qty, sell_value,
         realised_pnl, unrealised_pnl, price_source, updated_at",
    ),
    (
        "orders",
        "symbol, exchange, action, quantity, price, trigger_price, stop_triggered, pricetype,
         product, strategy, status, filled_qty, avg_fill_px, fill_time, price_source, created_at,
         updated_at",
    ),
    (
        "trades",
        "symbol, exchange, action, quantity, price, product, strategy, price_source, traded_at,
         charges, charges_json",
    ),
    (
        "pnl",
        "session_date, realised_total, unrealised_total, gross_pnl, charges, net_pnl,
         total_trades, high_water_mark, max_drawdown, updated_at",
    ),
];

fn dump(path: &Path, table: &str, columns: &str) -> Vec<Vec<Sql>> {
    let db = Connection::open(path).expect("open");
    let order = if table == "pnl" {
        "session_date"
    } else {
        "rowid"
    };
    let mut statement = db
        .prepare(&format!("SELECT {columns} FROM {table} ORDER BY {order}"))
        .expect("query");
    let count = statement.column_count();
    statement
        .query_map([], |row| (0..count).map(|i| row.get(i)).collect())
        .expect("rows")
        .collect::<Result<_, _>>()
        .expect("rows")
}

/// Rust's exact decimals and Python's floats may differ in the last digits.
fn same(ours: &Sql, theirs: &Value) -> bool {
    match (ours, theirs) {
        (Sql::Null, Value::Null) => true,
        (Sql::Integer(a), Value::Number(b)) => b.as_i64() == Some(*a),
        (Sql::Real(a), Value::Number(b)) => {
            let b = b.as_f64().expect("float");
            (a - b).abs() <= 1e-12 * a.abs().max(b.abs()).max(1_000.0)
        }
        (Sql::Text(a), Value::String(b)) => a == b,
        _ => false,
    }
}

#[test]
fn every_read_answers_as_pythons_route_did() {
    let account = account();
    let recorded = recorded("reads.json");
    for what in PracticeRead::ALL {
        let ours = read(&account.path, what, at(10, 0, 0)).expect("read");
        assert_eq!(ours, recorded["reads"][what.name()], "{}", what.name());
        assert_eq!(PracticeRead::from_name(what.name()), Some(what));
    }
    assert_eq!(PracticeRead::from_name("export"), None);
}

#[test]
fn a_book_read_and_not_changed_leaves_every_row_as_it_was() {
    let mut account = account();
    let before: Vec<_> = TABLES.map(|(t, _)| dump(&account.path, t, "*")).into();
    account
        .store
        .sync(&mut account.book, at(10, 0, 0))
        .expect("sync");
    assert_eq!(account.book.config.futures_leverage, 5);
    assert_eq!(account.book.orders.len(), 12);
    assert_eq!(account.book.trades.len(), 9);
    assert_eq!(account.book.total_charges(), d("112.49"));
    let resting = |book: &PracticeBook| {
        book.orders
            .iter()
            .filter(|o| o.status == PracticeStatus::Pending)
            .count()
    };
    assert_eq!(resting(&account.book), 2);
    assert_eq!(
        account.store.marks().expect("marks")["NSE:SBIN"].0,
        d("799.9")
    );
    let after: Vec<_> = TABLES.map(|(t, _)| dump(&account.path, t, "*")).into();
    assert_eq!(before, after);
}

#[test]
fn the_same_changes_leave_the_same_rows() {
    let mut account = account();
    account.steps();
    let expected = recorded("after.json");
    for (table, columns) in TABLES {
        let ours = dump(&account.path, table, columns);
        let theirs = expected[table].as_array().expect("rows");
        assert_eq!(ours.len(), theirs.len(), "{table}");
        for (row, (ours, theirs)) in ours.iter().zip(theirs).enumerate() {
            for (column, (ours, theirs)) in
                ours.iter().zip(theirs.as_array().expect("row")).enumerate()
            {
                assert!(
                    same(ours, theirs),
                    "{table} row {row} column {column}: {ours:?} is not {theirs}"
                );
            }
        }
    }

    // A second engine on the file reads the book the first one holds.
    let mut other = PracticeStore::at(&account.path);
    let mut book = new_book();
    other.sync(&mut book, at(15, 21, 0)).expect("sync");
    assert_eq!(book.orders.len(), account.book.orders.len());
    assert_eq!(
        book.capital_view().used_margin,
        account.book.capital_view().used_margin
    );
}

#[test]
fn a_change_that_cannot_be_saved_is_not_made() {
    let mut account = account();
    let now = at(10, 0, 0);
    account.store.sync(&mut account.book, now).expect("sync");
    Connection::open(&account.path)
        .expect("open")
        .execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON trades
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .expect("trigger");
    let (orders, capital) = (account.book.orders.len(), account.book.capital.clone());
    let request = PlaceRequest::market("INFY", "NSE", Side::Buy, 1, d("1500"));
    let refused = account
        .store
        .change(&mut account.book, now, None, |book, _| {
            book.place_entry(&request, now).expect("placed")
        });
    assert!(matches!(refused, Err(PracticeStoreError::Sqlite(_))));
    assert_eq!(account.book.orders.len(), orders);
    assert_eq!(account.book.capital, capital);
    assert_eq!(dump(&account.path, "orders", "order_id").len(), orders);
    // The guard still counted the entry: a second one is too soon.
    assert!(account.book.admit_entry(&request, now).is_err());

    Connection::open(&account.path)
        .expect("open")
        .execute_batch("DROP TRIGGER full")
        .expect("drop");
    account.place(now, &request);
    assert_eq!(dump(&account.path, "orders", "order_id").len(), orders + 1);
}

#[test]
fn what_the_other_engine_did_is_read_before_the_next_change() {
    let mut account = account();
    let now = at(10, 0, 0);
    account.store.sync(&mut account.book, now).expect("sync");
    let resting = account
        .book
        .orders
        .iter()
        .find(|o| o.symbol == "HDFCBANK")
        .expect("order")
        .id;
    let id = account
        .store
        .ids()
        .expect("ids")
        .id(resting)
        .expect("id")
        .to_owned();

    // The other engine cancels it, and closes three losing trades.
    let mut other = PracticeStore::at(&account.path);
    let mut theirs = new_book();
    other
        .change(&mut theirs, now, None, |book, ids| {
            book.cancel(ids.number(&id).expect("number"), now)
        })
        .expect("saved")
        .expect("cancelled");
    let cancelled = account
        .store
        .change(&mut account.book, now, None, |book, ids| {
            book.cancel(ids.number(&id).expect("number"), now)
        })
        .expect("saved");
    assert_eq!(cancelled, Err(Refusal::NotPending));

    for _ in 0..3 {
        for (side, price) in [(Side::Buy, "1500"), (Side::Sell, "1490")] {
            other
                .change(&mut theirs, now, None, |book, _| {
                    let request = PlaceRequest::market("INFY", "NSE", side, 1, d(price));
                    book.place(&request, now).expect("placed")
                })
                .expect("saved");
        }
        account.store.sync(&mut account.book, now).expect("sync");
    }
    // Its losses count for this book's guard: every entry is paused.
    assert!(theirs.overtrading.is_paused(now));
    assert!(account.book.overtrading.is_paused(now));
}

#[test]
fn a_missing_or_unreadable_account_is_refused_and_left_alone() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("state.sqlite");
    let now = at(10, 0, 0);
    let mut store = PracticeStore::at(&path);
    let mut book = new_book();
    assert!(matches!(
        store.sync(&mut book, now),
        Err(PracticeStoreError::NotReady)
    ));
    assert!(matches!(
        read(&path, PracticeRead::Funds, now),
        Err(PracticeStoreError::NotReady)
    ));
    assert!(!path.exists());

    // Finished orders of a kind this version does not know are passed over;
    // a resting one is not.
    let mut account = account();
    let db = Connection::open(&account.path).expect("open");
    db.execute(
        "UPDATE orders SET product = 'BO' WHERE status = 'CANCELLED'",
        [],
    )
    .expect("update");
    account.store.sync(&mut account.book, now).expect("sync");
    assert_eq!(account.book.orders.len(), 11);
    db.execute(
        "UPDATE orders SET product = 'BO' WHERE symbol = 'HDFCBANK'",
        [],
    )
    .expect("update");
    assert!(matches!(
        account.store.sync(&mut account.book, now),
        Err(PracticeStoreError::Unreadable("order"))
    ));
    db.execute(
        "UPDATE orders SET product = 'MIS' WHERE symbol = 'HDFCBANK'",
        [],
    )
    .expect("update");
    account.store.sync(&mut account.book, now).expect("sync");
}

#[test]
fn a_change_waits_for_the_accounts_lock() {
    let mut account = account();
    let now = at(10, 0, 0);
    let path = account.path.with_file_name("state.sqlite.lock");
    let held = fs::File::create(&path).expect("lock file");
    held.lock().expect("lock");
    assert!(matches!(
        account.store.sync(&mut account.book, now),
        Err(PracticeStoreError::Lock(_))
    ));
    drop(held);
    account.store.sync(&mut account.book, now).expect("sync");
}

#[test]
fn instruments_in_use_are_known_again_after_a_restart() {
    let mut account = account();
    let now = at(10, 0, 0);
    account.store.sync(&mut account.book, now).expect("sync");
    for (exchange, symbol, instrument) in [
        ("NSE", "HDFCBANK", "NSE:1333"),
        ("nse", " sbin", "NSE:3045"),
        ("NSE", "GONE", "NSE:1"),
    ] {
        account
            .store
            .watch(&account.book, exchange, symbol, instrument)
            .expect("kept");
    }
    let mut again = PracticeStore::at(&account.path);
    let mut book = new_book();
    again.sync(&mut book, now).expect("sync");
    let watched = again.to_watch(&book);
    let ids: Vec<&str> = watched
        .iter()
        .filter_map(|(.., id)| id.as_deref())
        .collect();
    assert_eq!(ids, ["NSE:1333", "NSE:3045"]);
}

// ---------------------------------------------------------------------------
// For Python to go on from
// ---------------------------------------------------------------------------

#[test]
fn an_account_changed_here_is_kept_for_python() {
    if std::env::var_os("FLINTTRADE_RECORD_FIXTURES").is_some() {
        let mut account = account();
        account.steps();
        let path = account.path.clone();
        drop(account.store);
        Connection::open(&path)
            .expect("open")
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA journal_mode = DELETE;")
            .expect("one file");
        fs::copy(&path, fixture("rust.sqlite")).expect("keep");
    }
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("state.sqlite");
    fs::copy(fixture("rust.sqlite"), &path).expect("copy");
    let mut book = new_book();
    PracticeStore::at(&path)
        .sync(&mut book, at(15, 30, 0))
        .expect("sync");
    assert_eq!(book.trades.len(), 15);
}

#[test]
fn an_account_made_here_is_the_one_python_makes() {
    let tables = |path: &Path| -> Vec<(String, String)> {
        let db = rusqlite::Connection::open(path).expect("open");
        let mut all = db
            .prepare("SELECT name, sql FROM sqlite_master WHERE sql NOT NULL ORDER BY name")
            .expect("query");
        let rows = all.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
        rows.expect("rows").collect::<Result<_, _>>().expect("row")
    };
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("sandbox").join("state.sqlite");
    make(&path, at(9, 0, 0)).expect("made");
    let python = tempfile::tempdir().expect("dir");
    let recorded = python.path().join("state.sqlite");
    fs::copy(fixture("state.sqlite"), &recorded).expect("copy");
    assert_eq!(tables(&path), tables(&recorded));

    let mut mine = Account {
        store: PracticeStore::at(&path),
        path: path.clone(),
        _dir: dir,
        book: new_book(),
    };
    mine.store
        .sync(&mut mine.book, at(9, 0, 1))
        .expect("readable");
    assert_eq!(mine.book, new_book());
    for what in PracticeRead::ALL {
        assert!(read(&path, what, at(9, 0, 2)).is_ok(), "{}", what.name());
    }

    // One already there is left as it is, and one cut short is finished.
    let fills = |path: &Path| read(path, PracticeRead::Trades, at(9, 0, 1)).expect("read");
    let before = fills(&recorded);
    make(&recorded, at(9, 0, 0)).expect("left");
    assert_eq!(fills(&recorded), before);
    assert_ne!(before, fills(&path));
    let cut = python.path().join("cut.sqlite");
    fs::write(&cut, "").expect("empty");
    make(&cut, at(9, 0, 0)).expect("finished");
    assert!(read(&cut, PracticeRead::Funds, at(9, 0, 1)).is_ok());
}

/// One share's fills, a minute apart from the end of 9 October in IST, and the quantity
/// the account says it holds, as the journal reads them.
fn journalled(fills: &[(&str, i64, f64)], net: i64) -> Vec<(Option<f64>, Option<f64>)> {
    let account = account();
    let db = Connection::open(&account.path).expect("open");
    db.execute_batch("PRAGMA foreign_keys = OFF; DELETE FROM trades; DELETE FROM positions;")
        .expect("emptied");
    for (minute, (action, quantity, price)) in fills.iter().enumerate() {
        db.execute(
            "INSERT INTO trades (trade_id, order_id, symbol, exchange, action, quantity, price,
                    product, strategy, traded_at, charges)
             VALUES (?1, 'P-1', 'INFY', 'NSE', ?2, ?3, ?4, 'MIS', '', ?5, 1.5)",
            rusqlite::params![
                format!("T-{minute}"),
                action,
                quantity,
                price,
                1_760_034_540.0 + 60.0 * f64::from(u32::try_from(minute).expect("minute"))
            ],
        )
        .expect("fill");
    }
    db.execute(
        "INSERT INTO positions (position_id, symbol, exchange, product, net_qty, updated_at)
         VALUES ('N-1', 'INFY', 'NSE', 'MIS', ?1, 1760034540.0)",
        [net],
    )
    .expect("position");
    journal_fills(
        &account.path,
        date!(2025 - 10 - 01),
        date!(2025 - 10 - 31),
        None,
    )
    .expect("read")
    .into_iter()
    .map(|fill| (fill.entry_price, fill.pnl))
    .collect()
}

// The cases of packages/core/data/tests/test_practice_journal.py.
#[test]
fn the_journal_puts_the_result_on_the_closing_fill() {
    let results = |fills: &[(&str, i64, f64)], net| -> Vec<Option<f64>> {
        journalled(fills, net)
            .into_iter()
            .map(|(_, pnl)| pnl)
            .collect()
    };
    let (buy, sell) = ("BUY", "SELL");
    assert_eq!(
        results(&[(buy, 10, 100.0), (buy, 10, 110.0), (sell, 20, 108.0)], 0),
        [None, None, Some(60.0)]
    );
    assert_eq!(
        results(
            &[(sell, 10, 100.0), (sell, 10, 110.0), (buy, 5, 100.0)],
            -15
        ),
        [None, None, Some(25.0)]
    );
    // Through flat: the part that closes has a result, the rest opens at
    // the fill's price.
    assert_eq!(
        results(&[(buy, 10, 100.0), (sell, 15, 90.0), (buy, 5, 80.0)], 0),
        [None, Some(-100.0), Some(50.0)]
    );
    assert_eq!(
        results(&[(sell, 10, 100.0), (buy, 15, 90.0), (sell, 5, 95.0)], 0),
        [None, Some(100.0), Some(25.0)]
    );
    // The fills do not explain the position: no result is made up.
    assert_eq!(
        journalled(&[(sell, 5, 90.0), (buy, 2, 80.0)], 7),
        [(None, None); 2]
    );
}

#[test]
fn the_journal_reads_ist_days_and_adds_up_to_the_account() {
    let mut account = account();
    let now = at(10, 0, 0);
    let day = now.date();
    for (side, quantity, price) in [
        (Side::Buy, 10, "100"),
        (Side::Buy, 6, "104"),
        (Side::Sell, 12, "99"),
        (Side::Sell, 4, "107"),
    ] {
        let mut order = PlaceRequest::market("WIPRO", "NSE", side, quantity, d(price));
        order.strategy = "momentum".to_owned();
        account.place(now, &order);
    }
    let read =
        |first, last, strategy| journal_fills(&account.path, first, last, strategy).expect("read");
    let fills = read(day, day, Some("momentum"));
    assert_eq!(fills.len(), 4);
    assert_eq!(fills[0].timestamp, "2026-12-24T04:30:00");
    let results: f64 = fills.iter().filter_map(|fill| fill.pnl).sum();
    let db = Connection::open(&account.path).expect("open");
    let realised: f64 = db
        .query_row(
            "SELECT realised_pnl FROM positions WHERE symbol = 'WIPRO' AND product = 'MIS'",
            [],
            |row| row.get(0),
        )
        .expect("position");
    assert!((results - realised).abs() < 1e-9, "{results} {realised}");
    let tomorrow = day.next_day().expect("day");
    assert!(read(tomorrow, tomorrow, None).is_empty());
    // Charges that could not be worked out are told apart from none.
    assert!(fills.iter().all(|fill| fill.fees_known));
    db.execute(
        "UPDATE trades SET charges = 0, charges_json = '{\"unavailable\": \"no_rates\"}'
         WHERE order_id = ?1",
        [&fills[0].orderid],
    )
    .expect("unknown");
    let known: Vec<bool> = read(day, day, Some("momentum"))
        .iter()
        .map(|fill| fill.fees_known)
        .collect();
    assert_eq!(known, [false, true, true, true]);
    let none = account.path.with_file_name("none.sqlite");
    assert!(
        journal_fills(&none, day, day, None)
            .expect("none")
            .is_empty()
    );
}

#[test]
fn an_order_still_waiting_is_listed_after_its_day() {
    let mut account = account();
    let now = at(23, 50, 0);
    let mut order = PlaceRequest::market("BTCUSD", "CRYPTO", Side::Buy, 2, d("8415.0425"));
    order.product = Product::Nrml;
    order.order_type = OrderType::Limit;
    order.unit_margin = Some(d("841.50425"));
    let id = account.place(now, &order);
    let tomorrow = IstDateTime::new(date!(2026 - 12 - 25), time::Time::MIDNIGHT);
    let listed = read(&account.path, PracticeRead::Orders, tomorrow).expect("read");
    let orders = listed["orders"].as_array().expect("orders");
    assert_eq!(orders[0]["order_id"], id);
    // The day's finished ones are gone.
    let waits = |order: &Value| order["status"] == orders[0]["status"];
    assert!(orders.iter().all(waits), "{orders:?}");
}

#[test]
fn starting_again_leaves_the_starting_capital_and_nothing_else() {
    let mut account = account();
    let now = at(10, 0, 0);
    account.store.sync(&mut account.book, now).expect("sync");
    let config = account.book.config.clone();
    account
        .store
        .start_again(&mut account.book, now)
        .expect("start again");

    let empty = |book: &PracticeBook| {
        book.orders.is_empty()
            && book.trades.is_empty()
            && book.positions.is_empty()
            && book.daily.is_empty()
    };
    assert!(empty(&account.book));
    assert_eq!(account.book.config, config, "the policy stays");
    assert_eq!(account.book.capital.current, config.starting_capital);
    assert_eq!(account.book.capital.used_margin, d("0"));
    for table in ["mtm", "exits", "pnl"] {
        assert!(dump(&account.path, table, "*").is_empty(), "{table}");
    }

    // The next order is the account's first, and another engine reads the
    // same account.
    let request = PlaceRequest::market("INFY", "NSE", Side::Buy, 1, d("1500"));
    account
        .store
        .change(&mut account.book, now, None, |book, _| {
            book.place_entry(&request, now).expect("placed")
        })
        .expect("saved");
    let mut other = (PracticeStore::at(&account.path), new_book());
    other.0.sync(&mut other.1, now).expect("sync");
    assert_eq!(other.1.orders.len(), 1);
    assert_eq!(other.1.trades.len(), 1);
}

#[test]
fn an_account_that_cannot_be_emptied_is_left_whole() {
    let mut account = account();
    let now = at(10, 0, 0);
    account.store.sync(&mut account.book, now).expect("sync");
    Connection::open(&account.path)
        .expect("open")
        .execute_batch(
            "CREATE TRIGGER stuck BEFORE DELETE ON capital
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .expect("trigger");
    let before = account.book.clone();
    assert!(account.store.start_again(&mut account.book, now).is_err());
    account.store.sync(&mut account.book, now).expect("sync");
    assert_eq!(account.book, before);
}
