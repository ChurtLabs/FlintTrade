//! `sandbox/state.sqlite`: the Practice account, kept as Python's
//! `SandboxEngine` keeps it.
//!
//! [`PracticeStore`] holds the account for the engine that trades it. Every
//! change ([`PracticeStore::change`]) is one transaction: take the account's
//! lock, read what the other engine wrote since, work the change on the
//! [`PracticeBook`], write only the rows it touched and commit. When any of
//! that fails nothing is kept and the book is put back as it was, so the
//! book in memory never holds an order the file does not.
//!
//! [`read`] answers what `GET /v1/sandbox/...` shows, field for field as
//! Python's routes do, from the file alone.
//!
//! **Two engines, one account.** Until the Python engine is gone both work on
//! this file: Rust places orders while Python still runs the server-side
//! exits, reset and restore. Python decides from what it reads before it
//! opens its transaction, so SQLite's own lock is not enough; both take
//! `state.sqlite.lock` around the whole of each change (Python only while the
//! Rust order routes are on).
//!
//! Where there is a Python engine the file and its schema are its to make and
//! to upgrade; without one [`make`] makes a new account. An account that is not
//! there yet, or holds a row this version cannot read, is refused, never
//! changed.
//!
//! Money in the file is SQLite `REAL`, as Python wrote it. A price read is
//! the decimal Python would print for it.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::expiry::contract_expiry_date;
use flinttrade_core::orders::symbol::parse_option_symbol;
use flinttrade_core::practice::{
    Capital, DailyPnl, FillCharges, PracticeBook, PracticeConfig, PracticeOrder, PracticePosition,
    PracticeStatus, PracticeTrade, PriceSource, RESTORED_FROM_BACKUP,
};
use rusqlite::{Connection, OptionalExtension as _, Row, params};
use serde_json::{Value, json};
use time::macros::format_description;
use time::{Date, OffsetDateTime, Time, UtcOffset};

use crate::audit_chain::iso;
use crate::files;
use crate::journal::uuid4;
use crate::lease::{self, LeaseError};
use crate::pyjson::{self, Style, float_repr};
use crate::sqlite::{self, OpenOptions};
use crate::workspace;

/// The account's file in the workspace.
pub const PRACTICE_FILE: &str = "sandbox/state.sqlite";
/// The tables of a new account.
const SCHEMA: &str = include_str!("practice.sql");
/// How long a change waits for the other engine's.
const LOCK_WAIT: Duration = Duration::from_secs(2);
/// The ids of the instruments behind open positions and resting orders.
const WATCHED_FILE: &str = "watched_instruments.json";

/// Why the account could not be used. Nothing was changed.
#[derive(Debug, thiserror::Error)]
pub enum PracticeStoreError {
    /// Python has not made the account yet.
    #[error("the Practice account has not been made yet")]
    NotReady,
    /// A row this version cannot read.
    #[error("the Practice account holds a {0} that cannot be read")]
    Unreadable(&'static str),
    /// The other engine held the account too long, or the lock is not
    /// usable.
    #[error(transparent)]
    Lock(#[from] LeaseError),
    /// SQLite failed.
    #[error("the Practice account failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// A file could not be read or written.
    #[error("the Practice account could not be used: {0}")]
    Io(#[from] io::Error),
}

type Result<T> = std::result::Result<T, PracticeStoreError>;
use PracticeStoreError::{NotReady, Unreadable};

/// The account's file for the workspace at `root`: `SANDBOX_STATE_PATH` or
/// `SANDBOX_DB_PATH` when set, as Python reads them, else
/// [`PRACTICE_FILE`].
#[must_use]
pub fn practice_path(root: &Path) -> PathBuf {
    ["SANDBOX_STATE_PATH", "SANDBOX_DB_PATH"]
        .iter()
        .find_map(|name| std::env::var_os(name).filter(|value| !value.is_empty()))
        .map_or_else(
            || root.join(PRACTICE_FILE),
            |chosen| workspace::expand_user(PathBuf::from(chosen)),
        )
}

/// The ids the account knows its orders by, against the book's numbers for
/// them. The numbers are given afresh each time the account is read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrderIds(BTreeMap<u64, String>);

impl OrderIds {
    /// The order's id in the account.
    #[must_use]
    pub fn id(&self, number: u64) -> Option<&str> {
        self.0.get(&number).map(String::as_str)
    }

    /// The book's number for the order with this id.
    #[must_use]
    pub fn number(&self, id: &str) -> Option<u64> {
        self.0
            .iter()
            .find_map(|(number, held)| (held == id).then_some(*number))
    }
}

/// A live price that marked a contract.
#[derive(Debug, Clone, Copy)]
pub struct Mark<'a> {
    /// Its exchange.
    pub exchange: &'a str,
    /// Its symbol.
    pub symbol: &'a str,
    /// The price.
    pub ltp: Decimal,
    /// When it traded.
    pub at: IstDateTime,
}

/// The last price each open position was marked at, by `EXCHANGE:SYMBOL`.
pub type LastMarks = BTreeMap<String, (Decimal, IstDateTime)>;

struct Open {
    connection: Connection,
    /// SQLite's count of the other connections' commits, as last read;
    /// `None` until the account was read.
    version: Option<i64>,
    /// The account as the file holds it.
    saved: Option<PracticeBook>,
    ids: OrderIds,
    marks: LastMarks,
}

/// The Practice account's file, held open by the engine that trades it.
pub struct PracticeStore {
    path: PathBuf,
    open: Option<Open>,
    watched: Option<BTreeMap<String, String>>,
}

impl std::fmt::Debug for PracticeStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PracticeStore").finish_non_exhaustive()
    }
}

impl PracticeStore {
    /// The account in the file at `path`, opened when it is first used.
    #[must_use]
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            open: None,
            watched: None,
        }
    }

    /// The account of the workspace at `root`.
    #[must_use]
    pub fn for_workspace(root: &Path) -> Self {
        Self::at(practice_path(root))
    }

    /// Its file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The orders' ids, as last read or written.
    #[must_use]
    pub fn ids(&self) -> Option<&OrderIds> {
        self.open.as_ref().map(|open| &open.ids)
    }

    /// The marks of the open positions, as last read from the file.
    #[must_use]
    pub fn marks(&self) -> Option<&LastMarks> {
        self.open.as_ref().map(|open| &open.marks)
    }

    /// Brings `book` up to what the file holds. It costs next to nothing
    /// when no one else wrote to it.
    ///
    /// # Errors
    ///
    /// When the account cannot be read; `book` is then as it was.
    pub fn sync(&mut self, book: &mut PracticeBook, now: IstDateTime) -> Result<()> {
        if let Some(open) = &self.open
            && open.version.is_some()
            && open.version == Some(data_version(&open.connection)?)
        {
            return Ok(());
        }
        self.change(book, now, None, |_, _| ())
    }

    /// Works one change on `book` and saves it, or neither.
    ///
    /// `change` is given the account as it stands in the file, and the ids of
    /// its orders. `mark` is the live price that brought the change, kept as
    /// the last mark of the contract's open positions.
    ///
    /// The overtrading guard is not in the file (a restart starts it afresh,
    /// as Python's does): `book` keeps its own, and it hears of the
    /// positions the other engine closed. What it counted stays counted when
    /// a change is not saved.
    ///
    /// # Errors
    ///
    /// When the account could not be read or written. Nothing is saved, and
    /// `book` is the account as the file holds it.
    pub fn change<T>(
        &mut self,
        book: &mut PracticeBook,
        now: IstDateTime,
        mark: Option<Mark<'_>>,
        change: impl FnOnce(&mut PracticeBook, &OrderIds) -> T,
    ) -> Result<T> {
        if !self.path.is_file() {
            self.open = None;
            return Err(NotReady);
        }
        let _held = self.lock()?;
        if self.open.is_none() {
            let connection = sqlite::open(
                &self.path,
                OpenOptions {
                    strict_existing: true,
                    ..OpenOptions::default()
                },
            )?;
            self.open = Some(Open {
                connection,
                version: None,
                saved: None,
                ids: OrderIds::default(),
                marks: LastMarks::new(),
            });
        }
        let open = self.open.as_mut().ok_or(NotReady)?;
        open.connection.execute_batch("BEGIN IMMEDIATE")?;
        let done = open.refresh(book, now).and_then(|()| {
            let out = change(book, &open.ids);
            let new = open.save(book, mark)?;
            open.connection.execute_batch("COMMIT")?;
            Ok((out, new))
        });
        match done {
            Ok((out, new)) => {
                open.ids.0.extend(new);
                match &mut open.saved {
                    Some(saved) => catch_up(saved, book),
                    None => open.saved = Some(book.clone()),
                }
                Ok(out)
            }
            Err(error) => {
                if open.connection.execute_batch("ROLLBACK").is_err() {
                    // Not in a transaction the connection can leave: start
                    // again from the file next time.
                    open.version = None;
                }
                if let Some(saved) = &open.saved {
                    let guard = std::mem::take(&mut book.overtrading);
                    let coins = std::mem::take(&mut book.coins_worth);
                    *book = saved.clone();
                    book.overtrading = guard;
                    book.coins_worth = coins;
                }
                Err(error)
            }
        }
    }

    /// Starts the account again: every order, fill, position and day goes,
    /// and the capital is the starting capital. The policy stays, and so
    /// does `book`'s overtrading guard. All of it or nothing.
    ///
    /// # Errors
    ///
    /// When the account could not be read or written. Nothing is then lost,
    /// and `book` is as it was.
    pub fn start_again(&mut self, book: &mut PracticeBook, now: IstDateTime) -> Result<()> {
        // Opened, migrated and read by the one way in.
        self.sync(book, now)?;
        {
            let _held = self.lock()?;
            let open = self.open.as_mut().ok_or(NotReady)?;
            let change = open.connection.transaction()?;
            change.execute_batch(
                "DELETE FROM exits; DELETE FROM mtm; DELETE FROM trades; DELETE FROM orders;
                 DELETE FROM positions; DELETE FROM pnl; DELETE FROM capital;",
            )?;
            change.execute(
                "INSERT INTO capital (initial, current, updated_at)
                 SELECT starting_capital, starting_capital, ?1 FROM sandbox_config
                 WHERE id = 'default'",
                [unix(now)],
            )?;
            change.commit()?;
            // Read afresh: the numbers the old orders had mean nothing now.
            open.version = None;
            open.saved = None;
        }
        self.sync(book, now)
    }

    /// Keeps the id a contract's live prices are asked for by, so an order
    /// left resting, or an open position, is watched again after a restart.
    /// Contracts `book` no longer has business in are dropped.
    ///
    /// # Errors
    ///
    /// When the file beside the account could not be written.
    pub fn watch(
        &mut self,
        book: &PracticeBook,
        exchange: &str,
        symbol: &str,
        instrument: &str,
    ) -> Result<()> {
        let live = in_use(book);
        let held = self.watched().clone();
        let mut next: BTreeMap<String, String> = held
            .iter()
            .filter(|(contract, _)| live.contains(*contract))
            .map(|(contract, id)| (contract.clone(), id.clone()))
            .collect();
        next.insert(
            contract_key(
                &exchange.trim().to_uppercase(),
                &symbol.trim().to_uppercase(),
            ),
            instrument.to_owned(),
        );
        if next != held {
            let path = self.path.with_file_name(WATCHED_FILE);
            let partial = self.path.with_file_name(format!(".{WATCHED_FILE}.tmp"));
            fs::write(&partial, json!(next).to_string())?;
            fs::rename(&partial, &path)?;
            self.watched = Some(next);
        }
        Ok(())
    }

    /// The contracts to watch for `book`: `(exchange, symbol, instrument)`
    /// for every open position and resting order, the instrument where its
    /// id was kept.
    #[must_use]
    pub fn to_watch(&mut self, book: &PracticeBook) -> Vec<(String, String, Option<String>)> {
        let watched = self.watched();
        in_use(book)
            .into_iter()
            .filter_map(|contract| {
                let instrument = watched.get(&contract).cloned();
                let (exchange, symbol) = contract.split_once(':')?;
                Some((exchange.to_owned(), symbol.to_owned(), instrument))
            })
            .collect()
    }

    fn watched(&mut self) -> &BTreeMap<String, String> {
        let path = self.path.with_file_name(WATCHED_FILE);
        self.watched.get_or_insert_with(|| {
            fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default()
        })
    }

    fn lock(&self) -> Result<File> {
        lock(&self.path)
    }
}

fn lock(account: &Path) -> Result<File> {
    let mut name = account.file_name().unwrap_or_default().to_os_string();
    name.push(".lock");
    Ok(lease::lock_within(
        &account.with_file_name(name),
        LOCK_WAIT,
    )?)
}

/// Makes the account at `path` with its starting capital, where there is no
/// Python engine to. One that is there is left as it is.
///
/// # Errors
///
/// When it could not be made. Nothing of it is then kept.
pub fn make(path: &Path, now: IstDateTime) -> Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    files::create_private_folders(folder)?;
    let _held = lock(path)?;
    match files::private_new_file(path) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let mut connection = sqlite::open(path, OpenOptions::default())?;
    let new = connection.transaction()?;
    // Empty, too, when an earlier start ended before the commit below.
    let tables: i64 = new.query_row("SELECT COUNT(*) FROM sqlite_master", [], |row| row.get(0))?;
    if tables > 0 {
        return Ok(());
    }
    new.execute_batch(SCHEMA)?;
    let config = PracticeConfig::default();
    let capital = real(config.starting_capital);
    new.execute(
        "INSERT INTO sandbox_config (starting_capital, equity_leverage, futures_leverage,
             option_buy_leverage, option_sell_leverage, squareoff_time, fno_squareoff_time,
             mcx_squareoff_time, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            capital,
            config.equity_leverage,
            config.futures_leverage,
            config.option_buy_leverage,
            config.option_sell_leverage,
            clock_text(config.square_off),
            clock_text(config.fno_square_off),
            clock_text(config.mcx_square_off),
            unix(now),
        ],
    )?;
    new.execute(
        "INSERT INTO capital (initial, current, updated_at) VALUES (?1, ?1, ?2)",
        params![capital, unix(now)],
    )?;
    new.commit()?;
    Ok(())
}

fn contract_key(exchange: &str, symbol: &str) -> String {
    format!("{exchange}:{symbol}")
}

fn in_use(book: &PracticeBook) -> std::collections::BTreeSet<String> {
    let resting = book
        .orders
        .iter()
        .filter(|order| {
            order.status == PracticeStatus::Pending && order.strategy != RESTORED_FROM_BACKUP
        })
        .map(|order| contract_key(&order.exchange, &order.symbol));
    let held = book
        .positions
        .iter()
        .filter(|position| position.net_qty != 0)
        .map(|position| contract_key(&position.exchange, &position.symbol));
    resting.chain(held).collect()
}

fn data_version(connection: &Connection) -> rusqlite::Result<i64> {
    connection.query_row("PRAGMA data_version", [], |row| row.get(0))
}

/// Makes `saved` equal to `book` (their guards aside), copying only what
/// differs. Orders, positions, fills and days are only ever added at the end.
fn catch_up(saved: &mut PracticeBook, book: &PracticeBook) {
    fn rows<T: Clone + PartialEq>(saved: &mut Vec<T>, now: &[T]) {
        for (old, new) in saved.iter_mut().zip(now) {
            if old != new {
                *old = new.clone();
            }
        }
        saved.extend_from_slice(now.get(saved.len()..).unwrap_or_default());
    }
    saved.config = book.config.clone();
    saved.capital = book.capital.clone();
    rows(&mut saved.orders, &book.orders);
    rows(&mut saved.positions, &book.positions);
    // A fill never changes once made.
    saved
        .trades
        .extend_from_slice(book.trades.get(saved.trades.len()..).unwrap_or_default());
    rows(&mut saved.daily, &book.daily);
    saved.next_order_id = book.next_order_id;
    saved.next_trade_id = book.next_trade_id;
}

// ---------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------

/// The decimal Python prints for this float. A number too small for a
/// decimal's 28 places is rounded to 20.
fn decimal(value: f64, what: &'static str) -> Result<Decimal> {
    if !value.is_finite() {
        return Err(Unreadable(what));
    }
    let text = float_repr(value);
    if text.contains('e') {
        Decimal::from_scientific(&text)
    } else {
        Decimal::from_str_exact(&text)
    }
    .or_else(|_| Decimal::from_str_exact(&format!("{value:.20}")))
    .map_err(|_| Unreadable(what))
}

fn real(value: Decimal) -> f64 {
    value.to_string().parse().unwrap_or_default()
}

/// The moment of a Unix time in seconds, to the microsecond, as Python's
/// `datetime.fromtimestamp` rounds it.
fn moment(seconds: f64, what: &'static str) -> Result<OffsetDateTime> {
    if !seconds.is_finite() || seconds.abs() > 1e11 {
        return Err(Unreadable(what));
    }
    #[allow(clippy::cast_possible_truncation)]
    let micros = i128::from(seconds.trunc() as i64) * 1_000_000
        + (seconds.fract() * 1e6).round_ties_even() as i128;
    OffsetDateTime::from_unix_timestamp_nanos(micros * 1_000).map_err(|_| Unreadable(what))
}

fn ist(seconds: f64, what: &'static str) -> Result<IstDateTime> {
    moment(seconds, what).map(IstDateTime::from_offset)
}

fn unix(at: IstDateTime) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let micros = (at.as_offset().unix_timestamp_nanos() / 1_000) as f64;
    micros / 1e6
}

fn units(value: i64, what: &'static str) -> Result<u64> {
    u64::try_from(value).map_err(|_| Unreadable(what))
}

fn whole(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn source(text: Option<&str>) -> Option<PriceSource> {
    text.and_then(|text| PriceSource::from_code(text).ok())
}

fn day_text(day: Date) -> String {
    day.format(format_description!("[year]-[month]-[day]"))
        .unwrap_or_default()
}

fn clock(text: &str) -> Result<Time> {
    Time::parse(text, format_description!("[hour]:[minute]")).map_err(|_| Unreadable("policy"))
}

fn clock_text(at: Time) -> String {
    format!("{:02}:{:02}", at.hour(), at.minute())
}

// ---------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------

/// Every row of `sql`, each read by `read` and then checked by `make`.
fn rows<R, T>(
    connection: &Connection,
    sql: &str,
    read: impl FnMut(&Row<'_>) -> rusqlite::Result<R>,
    make: impl FnMut(R) -> Result<T>,
) -> Result<Vec<T>> {
    let mut statement = connection.prepare_cached(sql)?;
    let found: Vec<R> = statement
        .query_map([], read)?
        .collect::<rusqlite::Result<_>>()?;
    found.into_iter().map(make).collect()
}

fn load_config(connection: &Connection) -> Result<PracticeConfig> {
    let (capital, leverage, [square_off, fno, mcx]) = connection
        .query_row(
            "SELECT starting_capital, equity_leverage, futures_leverage, option_buy_leverage,
                    option_sell_leverage, squareoff_time, fno_squareoff_time,
                    mcx_squareoff_time
             FROM sandbox_config WHERE id = 'default'",
            [],
            |row| {
                Ok((
                    row.get::<_, f64>(0)?,
                    [row.get::<_, u32>(1)?, row.get(2)?, row.get(3)?, row.get(4)?],
                    [row.get::<_, String>(5)?, row.get(6)?, row.get(7)?],
                ))
            },
        )
        .optional()?
        .ok_or(NotReady)?;
    let config = PracticeConfig {
        starting_capital: decimal(capital, "policy")?,
        equity_leverage: leverage[0],
        futures_leverage: leverage[1],
        option_buy_leverage: leverage[2],
        option_sell_leverage: leverage[3],
        square_off: clock(&square_off)?,
        fno_square_off: clock(&fno)?,
        mcx_square_off: clock(&mcx)?,
    };
    config.validate().map_err(|_| Unreadable("policy"))?;
    Ok(config)
}

type OrderRow = (
    (String, String, String, String, i64, f64, f64, bool),
    (String, String, String, String, i64),
    (
        Option<f64>,
        Option<f64>,
        Option<String>,
        f64,
        f64,
        Option<f64>,
        bool,
    ),
);

fn order(row: OrderRow) -> Result<Option<(String, PracticeOrder)>> {
    let (
        (order_id, symbol, exchange, action, quantity, price, trigger, stop_triggered),
        (order_type, product, strategy, status, filled),
        (fill_price, fill_time, price_source, created, updated, unit_margin, exit_only),
    ) = row;
    let what = "order";
    let codes = (
        Side::from_code(&action),
        OrderType::from_code(&order_type),
        Product::from_code(&product),
        PracticeStatus::from_code(&status),
    );
    let (Ok(side), Ok(order_type), Ok(product), Ok(status)) = codes else {
        // A finished order moves nothing any more; a resting one does.
        return if matches!(status.as_str(), "COMPLETE" | "CANCELLED" | "REJECTED") {
            Ok(None)
        } else {
            Err(Unreadable(what))
        };
    };
    Ok(Some((
        order_id,
        PracticeOrder {
            id: 0,
            symbol,
            exchange,
            side,
            quantity: units(quantity, what)?,
            price: decimal(price, what)?,
            trigger_price: decimal(trigger, what)?,
            stop_triggered,
            order_type,
            product,
            strategy,
            status,
            filled_qty: units(filled, what)?,
            fill_price: fill_price.map(|price| decimal(price, what)).transpose()?,
            fill_time: fill_time.map(|at| ist(at, what)).transpose()?,
            price_source: source(price_source.as_deref()),
            unit_margin: unit_margin
                .map(|margin| decimal(margin, what))
                .transpose()?,
            exit_only,
            created_at: ist(created, what)?,
            updated_at: ist(updated, what)?,
        },
    )))
}

fn load_orders(connection: &Connection) -> Result<(Vec<PracticeOrder>, OrderIds)> {
    let found = rows(
        connection,
        "SELECT order_id, symbol, exchange, action, quantity, price, trigger_price,
                stop_triggered, pricetype, product, strategy, status, filled_qty, avg_fill_px,
                fill_time, price_source, created_at, updated_at, unit_margin, exit_only
         FROM orders ORDER BY created_at, order_id",
        |row| {
            Ok((
                (
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ),
                (
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                    row.get(12)?,
                ),
                (
                    row.get(13)?,
                    row.get(14)?,
                    row.get(15)?,
                    row.get(16)?,
                    row.get(17)?,
                    row.get(18)?,
                    row.get(19)?,
                ),
            ))
        },
        order,
    )?;
    let mut ids = OrderIds::default();
    let mut orders = Vec::with_capacity(found.len());
    for (number, (id, mut order)) in (1_u64..).zip(found.into_iter().flatten()) {
        order.id = number;
        ids.0.insert(number, id);
        orders.push(order);
    }
    Ok((orders, ids))
}

fn load_positions(connection: &Connection) -> Result<(Vec<PracticePosition>, LastMarks)> {
    let what = "position";
    let mut marks = LastMarks::new();
    let positions = rows(
        connection,
        "SELECT p.symbol, p.exchange, p.product, p.net_qty, p.avg_price, p.buy_qty, p.buy_value,
                p.sell_qty, p.sell_value, p.realised_pnl, p.unrealised_pnl, p.price_source,
                p.updated_at, m.ltp, m.tick_ts, p.unit_margin
         FROM positions p LEFT JOIN mtm m ON m.id = (
             SELECT id FROM mtm WHERE position_id = p.position_id
             ORDER BY tick_ts DESC, id DESC LIMIT 1)
         ORDER BY p.rowid",
        |row| {
            Ok((
                [row.get::<_, String>(0)?, row.get(1)?, row.get(2)?],
                [row.get::<_, i64>(3)?, row.get(5)?, row.get(7)?],
                [
                    row.get::<_, f64>(4)?,
                    row.get(6)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                ],
                row.get::<_, Option<String>>(11)?,
                row.get::<_, f64>(12)?,
                row.get::<_, Option<f64>>(13)?
                    .zip(row.get::<_, Option<f64>>(14)?),
                row.get::<_, Option<f64>>(15)?,
            ))
        },
        |([symbol, exchange, product], [net, buys, sells], money, from, updated, mark, short)| {
            let [
                avg_price,
                buy_value,
                sell_value,
                realised_pnl,
                unrealised_pnl,
            ] = {
                let mut read = [Decimal::ZERO; 5];
                for (slot, value) in read.iter_mut().zip(money) {
                    *slot = decimal(value, what)?;
                }
                read
            };
            let last_mark = mark
                .map(|(ltp, at)| Ok::<_, PracticeStoreError>((decimal(ltp, what)?, ist(at, what)?)))
                .transpose()?;
            if let Some(mark) = last_mark
                && net != 0
            {
                let held = marks
                    .entry(contract_key(&exchange, &symbol))
                    .or_insert(mark);
                if held.1 < mark.1 {
                    *held = mark;
                }
            }
            Ok(PracticePosition {
                product: Product::from_code(&product).map_err(|_| Unreadable(what))?,
                symbol,
                exchange,
                net_qty: net,
                avg_price,
                buy_qty: units(buys, what)?,
                buy_value,
                sell_qty: units(sells, what)?,
                sell_value,
                realised_pnl,
                unrealised_pnl,
                price_source: source(from.as_deref()),
                last_mark: last_mark.map(|(ltp, _)| ltp),
                unit_margin: short.map(|margin| decimal(margin, what)).transpose()?,
                updated_at: ist(updated, what)?,
            })
        },
    )?;
    Ok((positions, marks))
}

fn load_trades(connection: &Connection, ids: &OrderIds) -> Result<Vec<PracticeTrade>> {
    let what = "fill";
    let numbers: BTreeMap<&str, u64> = ids
        .0
        .iter()
        .map(|(number, id)| (id.as_str(), *number))
        .collect();
    let mut trades = rows(
        connection,
        "SELECT order_id, symbol, exchange, action, quantity, price, product, strategy,
                price_source, traded_at, charges
         FROM trades ORDER BY traded_at, rowid",
        |row| {
            Ok((
                [
                    row.get::<_, String>(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(6)?,
                    row.get(7)?,
                ],
                row.get::<_, i64>(4)?,
                row.get::<_, Option<String>>(8)?,
                [row.get::<_, f64>(5)?, row.get(9)?, row.get(10)?],
            ))
        },
        |(
            [order_id, symbol, exchange, action, product, strategy],
            quantity,
            from,
            [price, at, charges],
        )| {
            Ok(PracticeTrade {
                id: 0,
                // An order this version could not read has no number: 0.
                order_id: numbers.get(order_id.as_str()).copied().unwrap_or_default(),
                symbol,
                exchange,
                side: Side::from_code(&action).map_err(|_| Unreadable(what))?,
                quantity: units(quantity, what)?,
                price: decimal(price, what)?,
                product: Product::from_code(&product).map_err(|_| Unreadable(what))?,
                strategy,
                price_source: source(from.as_deref()),
                traded_at: ist(at, what)?,
                charges: FillCharges::Recorded(decimal(charges, what)?),
            })
        },
    )?;
    for (number, trade) in (1_u64..).zip(&mut trades) {
        trade.id = number;
    }
    Ok(trades)
}

fn load_daily(connection: &Connection) -> Result<Vec<DailyPnl>> {
    let what = "day's P&L";
    rows(
        connection,
        "SELECT session_date, realised_total, unrealised_total, gross_pnl, charges, net_pnl,
                high_water_mark, max_drawdown, updated_at, total_trades
         FROM pnl ORDER BY session_date",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                [
                    row.get::<_, f64>(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ],
                row.get::<_, f64>(8)?,
                row.get::<_, i64>(9)?,
            ))
        },
        |(day, money, updated, count)| {
            let mut read = [Decimal::ZERO; 7];
            for (slot, value) in read.iter_mut().zip(money) {
                *slot = decimal(value, what)?;
            }
            let [
                realised,
                unrealised,
                gross,
                charges,
                net,
                high_water_mark,
                max_drawdown,
            ] = read;
            Ok(DailyPnl {
                session_date: Date::parse(&day, format_description!("[year]-[month]-[day]"))
                    .map_err(|_| Unreadable(what))?,
                realised,
                unrealised,
                gross,
                charges,
                net,
                total_trades: units(count, what)?,
                high_water_mark,
                max_drawdown,
                updated_at: ist(updated, what)?,
            })
        },
    )
}

fn load(connection: &Connection) -> Result<(PracticeBook, OrderIds, LastMarks)> {
    let config = load_config(connection)?;
    let [initial, current, used_margin] = connection
        .query_row(
            "SELECT initial, current, used_margin FROM capital WHERE id = 'default'",
            [],
            |row| Ok([row.get::<_, f64>(0)?, row.get(1)?, row.get(2)?]),
        )
        .optional()?
        .ok_or(NotReady)?;
    let mut book = PracticeBook::new(config).map_err(|_| Unreadable("policy"))?;
    book.capital = Capital {
        initial: decimal(initial, "capital")?,
        current: decimal(current, "capital")?,
        used_margin: decimal(used_margin, "capital")?,
    };
    let (orders, ids) = load_orders(connection)?;
    let (positions, marks) = load_positions(connection)?;
    book.trades = load_trades(connection, &ids)?;
    book.daily = load_daily(connection)?;
    book.next_order_id = whole_len(orders.len());
    book.next_trade_id = whole_len(book.trades.len());
    book.orders = orders;
    book.positions = positions;
    Ok((book, ids, marks))
}

fn whole_len(held: usize) -> u64 {
    u64::try_from(held).unwrap_or(u64::MAX).saturating_add(1)
}

/// What the other engine realised between `old` and `new`: for each contract
/// with a new fill, the change in its realised P&L.
fn realised_since(old: &PracticeBook, new: &PracticeBook) -> Vec<Decimal> {
    let fills = |book: &PracticeBook, position: &PracticePosition| {
        book.trades
            .iter()
            .filter(|trade| {
                trade.symbol == position.symbol
                    && trade.exchange == position.exchange
                    && trade.product == position.product
            })
            .count()
    };
    new.positions
        .iter()
        .filter_map(|now| {
            let before = old
                .position(&now.symbol, &now.exchange, now.product)
                .map_or(Decimal::ZERO, |held| held.realised_pnl);
            // Less than a paisa is the float's rounding, not a trade's.
            let realised = (now.realised_pnl - before).round_dp(4);
            (!realised.is_zero() && fills(new, now) > fills(old, now)).then_some(realised)
        })
        .collect()
}

impl Open {
    /// Reads the account again if another connection wrote to it.
    fn refresh(&mut self, book: &mut PracticeBook, now: IstDateTime) -> Result<()> {
        let version = data_version(&self.connection)?;
        if self.version == Some(version) {
            return Ok(());
        }
        let (mut fresh, ids, marks) = load(&self.connection)?;
        fresh.overtrading = std::mem::take(&mut book.overtrading);
        fresh.slippage = book.slippage;
        if let Some(saved) = &self.saved {
            for realised in realised_since(saved, &fresh) {
                fresh.overtrading.record_trade_result(realised, now);
            }
        }
        fresh.coins_worth = std::mem::take(&mut book.coins_worth);
        *book = fresh;
        self.saved = Some(book.clone());
        self.ids = ids;
        self.marks = marks;
        self.version = Some(version);
        Ok(())
    }

    /// Writes what `book` has that the file does not. Answers the ids given
    /// to new orders.
    fn save(&self, book: &PracticeBook, mark: Option<Mark<'_>>) -> Result<Vec<(u64, String)>> {
        let Some(saved) = &self.saved else {
            return Err(NotReady);
        };
        let db = &self.connection;
        let updated = |fallback: f64| {
            book.orders
                .iter()
                .map(|order| unix(order.updated_at))
                .chain(book.positions.iter().map(|held| unix(held.updated_at)))
                .fold(fallback, f64::max)
        };
        let mut new_ids = Vec::new();
        for (index, order) in book.orders.iter().enumerate() {
            match saved.orders.get(index) {
                Some(old) if old == order => {}
                Some(_) => {
                    let id = self.ids.id(order.id).ok_or(Unreadable("order"))?;
                    update_order(db, id, order)?;
                }
                None => {
                    let id = uuid4();
                    insert_order(db, &id, order)?;
                    new_ids.push((order.id, id));
                }
            }
        }
        for trade in book.trades.iter().skip(saved.trades.len()) {
            let order = new_ids
                .iter()
                .find_map(|(number, id)| (*number == trade.order_id).then_some(id.as_str()))
                .or_else(|| self.ids.id(trade.order_id))
                .ok_or(Unreadable("fill"))?;
            insert_trade(db, order, trade)?;
        }
        for (index, position) in book.positions.iter().enumerate() {
            if saved.positions.get(index) != Some(position) {
                save_position(db, position)?;
            }
        }
        if let Some(mark) = mark {
            db.prepare_cached(
                "INSERT INTO mtm (position_id, tick_ts, ltp, qty, unrealised)
                 SELECT position_id, ?1, ?2, net_qty, unrealised_pnl FROM positions
                 WHERE exchange = ?3 AND symbol = ?4 AND net_qty != 0",
            )?
            .execute(params![
                unix(mark.at),
                real(mark.ltp),
                mark.exchange,
                mark.symbol
            ])?;
        }
        for (index, day) in book.daily.iter().enumerate() {
            if saved.daily.get(index) != Some(day) {
                save_day(db, day)?;
            }
        }
        if saved.capital != book.capital {
            db.prepare_cached(
                "UPDATE capital SET initial = ?, current = ?, used_margin = ?,
                        updated_at = MAX(updated_at, ?) WHERE id = 'default'",
            )?
            .execute(params![
                real(book.capital.initial),
                real(book.capital.current),
                real(book.capital.used_margin),
                updated(0.0),
            ])?;
        }
        if saved.config != book.config {
            let config = &book.config;
            db.execute(
                "UPDATE sandbox_config SET starting_capital = ?, equity_leverage = ?,
                        futures_leverage = ?, option_buy_leverage = ?, option_sell_leverage = ?,
                        squareoff_time = ?, fno_squareoff_time = ?, mcx_squareoff_time = ?,
                        updated_at = MAX(updated_at, ?) WHERE id = 'default'",
                params![
                    real(config.starting_capital),
                    config.equity_leverage,
                    config.futures_leverage,
                    config.option_buy_leverage,
                    config.option_sell_leverage,
                    clock_text(config.square_off),
                    clock_text(config.fno_square_off),
                    clock_text(config.mcx_square_off),
                    updated(0.0),
                ],
            )?;
        }
        Ok(new_ids)
    }
}

// ---------------------------------------------------------------------------
// Saving
// ---------------------------------------------------------------------------

fn insert_order(db: &Connection, id: &str, order: &PracticeOrder) -> rusqlite::Result<()> {
    db.prepare_cached(
        "INSERT INTO orders (order_id, symbol, exchange, action, quantity, price, trigger_price,
                stop_triggered, pricetype, product, strategy, status, filled_qty, avg_fill_px,
                fill_time, price_source, created_at, updated_at, unit_margin, exit_only)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )?
    .execute(params![
        id,
        order.symbol,
        order.exchange,
        order.side.code(),
        whole(order.quantity),
        real(order.price),
        real(order.trigger_price),
        order.stop_triggered,
        order.order_type.code(),
        order.product.code(),
        order.strategy,
        order.status.code(),
        whole(order.filled_qty),
        order.fill_price.map(real),
        order.fill_time.map(unix),
        order.price_source.map(PriceSource::code),
        unix(order.created_at),
        unix(order.updated_at),
        order.unit_margin.map(real),
        order.exit_only,
    ])
    .map(drop)
}

fn update_order(db: &Connection, id: &str, order: &PracticeOrder) -> Result<()> {
    let changed = db
        .prepare_cached(
            "UPDATE orders SET quantity = ?, price = ?, trigger_price = ?, stop_triggered = ?,
                    pricetype = ?, status = ?, filled_qty = ?, avg_fill_px = ?, fill_time = ?,
                    updated_at = ?
             WHERE order_id = ? AND status = 'PENDING'",
        )?
        .execute(params![
            whole(order.quantity),
            real(order.price),
            real(order.trigger_price),
            order.stop_triggered,
            order.order_type.code(),
            order.status.code(),
            whole(order.filled_qty),
            order.fill_price.map(real),
            order.fill_time.map(unix),
            unix(order.updated_at),
            id,
        ])?;
    if changed == 1 {
        Ok(())
    } else {
        Err(Unreadable("order"))
    }
}

fn charges_json(charges: &FillCharges) -> String {
    let float = |amount: Decimal| pyjson::Value::Float(real(amount));
    let fields: Vec<(&str, pyjson::Value)> = match charges {
        FillCharges::Estimated(sum) => vec![
            ("stt", float(sum.stt)),
            ("exchange_charges", float(sum.exchange_charges)),
            (
                "exchange_label",
                pyjson::Value::Str(format!("{} transaction", sum.exchange.code())),
            ),
            ("sebi_fee", float(sum.sebi_fee)),
            ("stamp_duty", float(sum.stamp_duty)),
            ("gst", float(sum.gst)),
            ("brokerage", float(sum.brokerage)),
            ("total", float(sum.total)),
        ],
        FillCharges::Unavailable(code) => {
            vec![("unavailable", pyjson::Value::Str((*code).to_owned()))]
        }
        FillCharges::NotEstimated | FillCharges::Recorded(_) => Vec::new(),
    };
    let object = fields
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
    pyjson::dumps(&pyjson::Value::Object(object), Style::DEFAULT)
}

fn insert_trade(db: &Connection, order: &str, trade: &PracticeTrade) -> rusqlite::Result<()> {
    db.prepare_cached(
        "INSERT INTO trades (trade_id, order_id, symbol, exchange, action, quantity, price,
                product, strategy, price_source, traded_at, charges, charges_json)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )?
    .execute(params![
        uuid4(),
        order,
        trade.symbol,
        trade.exchange,
        trade.side.code(),
        whole(trade.quantity),
        real(trade.price),
        trade.product.code(),
        trade.strategy,
        trade.price_source.map(PriceSource::code),
        unix(trade.traded_at),
        real(trade.charges.total()),
        charges_json(&trade.charges),
    ])
    .map(drop)
}

fn save_position(db: &Connection, held: &PracticePosition) -> rusqlite::Result<()> {
    db.prepare_cached(
        "INSERT INTO positions (position_id, symbol, exchange, product, net_qty, avg_price,
                buy_qty, buy_value, sell_qty, sell_value, realised_pnl, unrealised_pnl,
                price_source, price_age_s, updated_at, unit_margin)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?)
         ON CONFLICT (symbol, exchange, product) DO UPDATE SET
             net_qty = excluded.net_qty, avg_price = excluded.avg_price,
             buy_qty = excluded.buy_qty, buy_value = excluded.buy_value,
             sell_qty = excluded.sell_qty, sell_value = excluded.sell_value,
             realised_pnl = excluded.realised_pnl, unrealised_pnl = excluded.unrealised_pnl,
             price_source = excluded.price_source, price_age_s = NULL,
             updated_at = excluded.updated_at, unit_margin = excluded.unit_margin",
    )?
    .execute(params![
        uuid4(),
        held.symbol,
        held.exchange,
        held.product.code(),
        held.net_qty,
        real(held.avg_price),
        whole(held.buy_qty),
        real(held.buy_value),
        whole(held.sell_qty),
        real(held.sell_value),
        real(held.realised_pnl),
        real(held.unrealised_pnl),
        held.price_source.map(PriceSource::code),
        unix(held.updated_at),
        held.unit_margin.map(real),
    ])
    .map(drop)
}

fn save_day(db: &Connection, day: &DailyPnl) -> rusqlite::Result<()> {
    db.prepare_cached(
        "INSERT INTO pnl (session_date, realised_total, unrealised_total, gross_pnl, charges,
                net_pnl, total_trades, high_water_mark, max_drawdown, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (session_date) DO UPDATE SET
             realised_total = excluded.realised_total,
             unrealised_total = excluded.unrealised_total, gross_pnl = excluded.gross_pnl,
             charges = excluded.charges, net_pnl = excluded.net_pnl,
             total_trades = excluded.total_trades, high_water_mark = excluded.high_water_mark,
             max_drawdown = excluded.max_drawdown, updated_at = excluded.updated_at",
    )?
    .execute(params![
        day_text(day.session_date),
        real(day.realised),
        real(day.unrealised),
        real(day.gross),
        real(day.charges),
        real(day.net),
        whole(day.total_trades),
        real(day.high_water_mark),
        real(day.max_drawdown),
        unix(day.updated_at),
    ])
    .map(drop)
}

// ---------------------------------------------------------------------------
// What the reads show
// ---------------------------------------------------------------------------

/// One of the account's reads, `GET /v1/sandbox/<name>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PracticeRead {
    /// `config`: the policy.
    Config,
    /// `capital`: the capital and its free part.
    Capital,
    /// `funds`: the capital in the retired engine's shape.
    Funds,
    /// `status`: the account in one line.
    Status,
    /// `positions`: the open positions.
    Positions,
    /// `orders`: today's orders.
    Orders,
    /// `trades`: every fill.
    Trades,
    /// `pnl`: the P&L over every position.
    Pnl,
    /// `pnl/history`: the P&L of each day.
    PnlHistory,
}

impl PracticeRead {
    /// Every read.
    pub const ALL: [Self; 9] = [
        Self::Config,
        Self::Capital,
        Self::Funds,
        Self::Status,
        Self::Positions,
        Self::Orders,
        Self::Trades,
        Self::Pnl,
        Self::PnlHistory,
    ];

    /// Its name after `/v1/sandbox/`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::Capital => "capital",
            Self::Funds => "funds",
            Self::Status => "status",
            Self::Positions => "positions",
            Self::Orders => "orders",
            Self::Trades => "trades",
            Self::Pnl => "pnl",
            Self::PnlHistory => "pnl/history",
        }
    }

    /// The read with this name.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|read| read.name() == name)
    }
}

/// Answers `what` from the account at `path`, as the `data` of Python's
/// route, on one unchanging view of the file. `now` is the time, for today's
/// orders and what has expired.
///
/// # Errors
///
/// When the account is not there or could not be read.
pub fn read(path: &Path, what: PracticeRead, now: IstDateTime) -> Result<Value> {
    if !path.is_file() {
        return Err(NotReady);
    }
    let mut connection = sqlite::open(
        path,
        OpenOptions {
            strict_existing: true,
            cache_size_kib: 2_048,
            ..OpenOptions::default()
        },
    )?;
    let view = connection.transaction()?;
    let db: &Connection = &view;
    Ok(match what {
        PracticeRead::Config => json!({"config": config_view(db)?}),
        PracticeRead::Capital => json!({"capital": Funds::read(db)?.capital()}),
        PracticeRead::Funds => json!({"funds": funds_view(db)?}),
        PracticeRead::Status => status_view(db)?,
        PracticeRead::Positions => json!({"positions": positions_view(db, now.date())?}),
        PracticeRead::Orders => json!({"orders": orders_view(db, now.date())?}),
        PracticeRead::Trades => json!({"trades": trades_view(db)?}),
        PracticeRead::Pnl => json!({"pnl": Pnl::read(db)?.view()}),
        PracticeRead::PnlHistory => json!({"pnl_history": history_view(db)?}),
    })
}

/// One fill as the trade journal shows it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct JournalFill {
    /// When it filled: ISO 8601 in UTC, with no offset.
    pub timestamp: String,
    /// The order's id.
    pub orderid: String,
    /// The symbol as the exchange writes it.
    pub symbol: String,
    /// The exchange segment.
    pub exchange: String,
    /// BUY or SELL.
    pub action: String,
    /// Units.
    pub quantity: i64,
    /// The fill price.
    pub price: f64,
    /// The product.
    pub product: String,
    /// The strategy, or `manual`.
    pub strategy: String,
    /// The average price of what a closing fill closed.
    pub entry_price: Option<f64>,
    /// The closing fill's price.
    pub exit_price: Option<f64>,
    /// What a closing fill made or lost, before charges.
    pub pnl: Option<f64>,
    /// It closed something, and its result can't be worked out.
    #[serde(skip)]
    pub unclear: bool,
    /// Practice measures none.
    pub slippage: Option<f64>,
    /// The estimated charges.
    pub fees: f64,
    /// Whether they could be worked out. When not, [`Self::fees`] is zero.
    #[serde(skip)]
    pub fees_known: bool,
    /// Always `practice`.
    pub mode: &'static str,
}

/// The fills of the IST days `first` to `last`, both included, oldest first,
/// of one strategy when `strategy` names one. None when the account has not
/// been made yet.
///
/// The account keeps no result for each fill. It is worked out by running
/// every fill again with the average cost the account itself uses, and left
/// out for a contract whose fills do not add up to the position held (part
/// of a restored one, say): no result rather than a wrong one.
///
/// # Errors
///
/// When the account could not be read.
pub fn journal_fills(
    path: &Path,
    first: Date,
    last: Date,
    strategy: Option<&str>,
) -> Result<Vec<JournalFill>> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let mut connection = sqlite::open(
        path,
        OpenOptions {
            strict_existing: true,
            cache_size_kib: 2_048,
            ..OpenOptions::default()
        },
    )?;
    let view = connection.transaction()?;
    let mut books: BTreeMap<[String; 3], (i64, f64)> = BTreeMap::new();
    let mut fills = rows(
        &view,
        "SELECT order_id, symbol, exchange, action, quantity, price, product, strategy,
                traded_at, charges, charges_json LIKE '%unavailable%'
         FROM trades ORDER BY traded_at, rowid",
        |row| {
            Ok(JournalFill {
                timestamp: String::new(),
                orderid: row.get(0)?,
                symbol: row.get(1)?,
                exchange: row.get(2)?,
                action: row.get(3)?,
                quantity: row.get(4)?,
                price: row.get(5)?,
                product: row.get(6)?,
                strategy: row.get::<_, Option<String>>(7)?.unwrap_or_default(),
                entry_price: None,
                exit_price: None,
                pnl: None,
                unclear: false,
                slippage: None,
                fees: row.get::<_, Option<f64>>(9)?.unwrap_or_default(),
                fees_known: !row.get::<_, Option<bool>>(10)?.unwrap_or_default(),
                mode: "practice",
            })
            .and_then(|fill| Ok((fill, row.get::<_, f64>(8)?)))
        },
        |(mut fill, traded_at)| {
            let at = moment(traded_at, "fill")?;
            // As the account's own times are written, less the offset.
            fill.timestamp = iso(at.to_offset(UtcOffset::UTC)).replace("+00:00", "");
            if fill.strategy.is_empty() {
                "manual".clone_into(&mut fill.strategy);
            }
            let book = books.entry(contract(&fill)).or_default();
            run_again(book, &mut fill)?;
            Ok((fill, IstDateTime::from_offset(at).date()))
        },
    )?;
    let held: BTreeMap<[String; 3], i64> = rows(
        &view,
        "SELECT symbol, exchange, product, net_qty FROM positions",
        |row| Ok(([row.get(0)?, row.get(1)?, row.get(2)?], row.get(3)?)),
        Ok,
    )?
    .into_iter()
    .collect();
    fills.retain(|(fill, day)| {
        (first..=last).contains(day) && strategy.is_none_or(|only| only == fill.strategy)
    });
    Ok(fills
        .into_iter()
        .map(|(mut fill, _)| {
            let contract = contract(&fill);
            let explained = books.get(&contract).map_or(0, |book| book.0);
            if explained != held.get(&contract).copied().unwrap_or_default() {
                fill.unclear = fill.pnl.is_some();
                (fill.entry_price, fill.exit_price, fill.pnl) = (None, None, None);
            }
            fill
        })
        .collect())
}

fn contract(fill: &JournalFill) -> [String; 3] {
    [&fill.symbol, &fill.exchange, &fill.product].map(Clone::clone)
}

/// Puts `fill` on its contract's net quantity and average price, and its
/// result on the fill when it closes something.
#[allow(clippy::cast_precision_loss)]
fn run_again((net, average): &mut (i64, f64), fill: &mut JournalFill) -> Result<()> {
    let signed = match Side::from_code(&fill.action) {
        Ok(Side::Buy) => fill.quantity,
        Ok(Side::Sell) => -fill.quantity,
        Err(_) => return Err(Unreadable("fill")),
    };
    let after = net.checked_add(signed).ok_or(Unreadable("fill"))?;
    let against = net.signum() * signed.signum() < 0;
    if against {
        let closing = fill.quantity.min(net.abs()) as f64;
        fill.entry_price = Some(*average);
        fill.exit_price = Some(fill.price);
        fill.pnl = Some(closing * (fill.price - *average) * net.signum() as f64);
        // Through flat: the rest opens at this price.
        if net.signum() * after.signum() < 0 {
            *average = fill.price;
        }
    } else if after == 0 {
        *average = fill.price;
    } else {
        *average =
            (net.abs() as f64 * *average + fill.quantity as f64 * fill.price) / after.abs() as f64;
    }
    *net = after;
    Ok(())
}

/// The time as the routes write it: ISO 8601 in UTC.
fn stamp(seconds: f64) -> Result<String> {
    moment(seconds, "time").map(|at| iso(at.to_offset(UtcOffset::UTC)))
}

fn charged(db: &Connection) -> rusqlite::Result<f64> {
    db.query_row(
        "SELECT COALESCE(SUM(charges), 0.0) FROM trades",
        [],
        |row| row.get(0),
    )
}

struct Funds {
    initial: f64,
    current: f64,
    used_margin: f64,
    charges: f64,
}

impl Funds {
    fn read(db: &Connection) -> Result<Self> {
        let (initial, current, used_margin) = db
            .query_row(
                "SELECT initial, current, used_margin FROM capital WHERE id = 'default'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .ok_or(NotReady)?;
        Ok(Self {
            initial,
            current,
            used_margin,
            charges: charged(db)?,
        })
    }

    fn available(&self) -> f64 {
        (self.current - self.used_margin).max(0.0)
    }

    fn capital(&self) -> Value {
        json!({
            "initial": self.initial,
            "current": self.current,
            "available": self.available(),
            "used_margin": self.used_margin,
            "estimated_charges": self.charges,
        })
    }
}

struct Pnl {
    realised: f64,
    unrealised: f64,
    charges: f64,
}

impl Pnl {
    fn read(db: &Connection) -> Result<Self> {
        let (realised, unrealised) = db.query_row(
            "SELECT COALESCE(SUM(realised_pnl), 0.0), COALESCE(SUM(unrealised_pnl), 0.0)
             FROM positions",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(Self {
            realised,
            unrealised,
            charges: charged(db)?,
        })
    }

    fn gross(&self) -> f64 {
        self.realised + self.unrealised
    }

    fn view(&self) -> Value {
        json!({
            "realised": self.realised,
            "unrealised": self.unrealised,
            "gross": self.gross(),
            "charges": self.charges,
            "net": self.gross() - self.charges,
            "total": self.gross(),
        })
    }
}

fn config_view(db: &Connection) -> Result<Value> {
    db.query_row(
        "SELECT starting_capital, equity_leverage, futures_leverage, option_buy_leverage,
                option_sell_leverage, squareoff_time, fno_squareoff_time, mcx_squareoff_time
         FROM sandbox_config WHERE id = 'default'",
        [],
        |row| {
            Ok(json!({
                "starting_capital": row.get::<_, f64>(0)?,
                "equity_leverage": row.get::<_, i64>(1)?,
                "futures_leverage": row.get::<_, i64>(2)?,
                "option_buy_leverage": row.get::<_, i64>(3)?,
                "option_sell_leverage": row.get::<_, i64>(4)?,
                "squareoff_time": row.get::<_, String>(5)?,
                "fno_squareoff_time": row.get::<_, String>(6)?,
                "mcx_squareoff_time": row.get::<_, String>(7)?,
            }))
        },
    )
    .optional()?
    .ok_or(NotReady)
}

fn funds_view(db: &Connection) -> Result<Value> {
    let funds = Funds::read(db)?;
    let pnl = Pnl::read(db)?;
    // Cash for net worth: the entry value of every open position whose cash
    // moves only when it is realised. A future's never does.
    let open = rows(
        db,
        "SELECT symbol, exchange, net_qty, avg_price FROM positions
         WHERE net_qty != 0 ORDER BY updated_at DESC",
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, f64>(3)?,
            ))
        },
        Ok,
    )?;
    #[allow(clippy::cast_precision_loss)]
    let ledger = open
        .iter()
        .filter(|(symbol, exchange, ..)| {
            !flinttrade_core::practice::margin::is_future_position(symbol, exchange)
        })
        .fold(funds.current, |ledger, (_, _, quantity, price)| {
            ledger - *quantity as f64 * price
        });
    Ok(json!({
        "starting_capital": funds.initial,
        "used_margin": funds.used_margin,
        "realized_pnl": pnl.realised,
        "available_balance": funds.available(),
        "current_balance": funds.current,
        "ledger_balance": ledger,
        "futures_mtm_in_ledger": false,
        "estimated_charges": funds.charges,
        "total_equity": funds.current + pnl.unrealised,
    }))
}

fn status_view(db: &Connection) -> Result<Value> {
    let funds = Funds::read(db)?;
    let pnl = Pnl::read(db)?;
    let count: i64 = db.query_row("SELECT COUNT(*) FROM trades", [], |row| row.get(0))?;
    Ok(json!({
        "capital": funds.current,
        "initial_capital": funds.initial,
        "pnl": pnl.gross() - pnl.charges,
        "gross_pnl": pnl.gross(),
        "charges": pnl.charges,
        "trades_count": count,
    }))
}

fn positions_view(db: &Connection, today: Date) -> Result<Vec<Value>> {
    // A contract is restored when every fill of it came from a backup.
    let mut statement = db.prepare(
        "SELECT p.symbol, p.exchange, p.product, p.net_qty, p.avg_price, p.buy_qty, p.buy_value,
                p.sell_qty, p.sell_value, p.realised_pnl, p.unrealised_pnl, p.updated_at,
                p.price_source, p.price_age_s,
                CASE WHEN p.exchange = 'CRYPTO' THEN p.unit_margin END,
                COALESCE((SELECT MIN(t.strategy = ?) FROM trades t
                          WHERE t.symbol = p.symbol AND t.exchange = p.exchange
                                AND t.product = p.product), 0)
         FROM positions p WHERE p.net_qty != 0 ORDER BY p.updated_at DESC",
    )?;
    let mut found = statement.query([RESTORED_FROM_BACKUP])?;
    let mut out = Vec::new();
    while let Some(row) = found.next()? {
        let symbol: String = row.get(0)?;
        let exchange: String = row.get(1)?;
        let realised: f64 = row.get(9)?;
        let unrealised: f64 = row.get(10)?;
        let mut view = json!({
            "product": row.get::<_, String>(2)?,
            "net_qty": row.get::<_, i64>(3)?,
            "avg_price": row.get::<_, f64>(4)?,
            "buy_qty": row.get::<_, i64>(5)?,
            "buy_value": row.get::<_, f64>(6)?,
            "sell_qty": row.get::<_, i64>(7)?,
            "sell_value": row.get::<_, f64>(8)?,
            "realised_pnl": realised,
            "unrealised_pnl": unrealised,
            "realized_pnl": realised,
            "unrealized_pnl": unrealised,
            "updated_at": stamp(row.get(11)?)?,
            "restored": row.get::<_, bool>(15)?,
        });
        let expiry = parse_option_symbol(&symbol).and_then(|parts| {
            contract_expiry_date(&parts.expiry, &exchange)
                .ok()
                .flatten()
        });
        if let Some(expiry) = expiry {
            view["expiry_date"] = json!(day_text(expiry));
            view["expired"] = json!(expiry < today);
        }
        if let Some(source) = row
            .get::<_, Option<String>>(12)?
            .filter(|text| !text.is_empty())
        {
            view["price_source"] = json!(source);
        }
        if let Some(age) = row.get::<_, Option<i64>>(13)? {
            view["price_age_s"] = json!(age);
        }
        // What is at stake in a crypto future: its liquidation goes by it.
        if let Some(margin) = row.get::<_, Option<f64>>(14)? {
            view["unit_margin"] = json!(margin.to_string());
        }
        view["symbol"] = json!(symbol);
        view["exchange"] = json!(exchange);
        out.push(view);
    }
    Ok(out)
}

/// The orders placed on `today`, and any older one still waiting: it can fill
/// yet, as one for a crypto future does at any hour.
fn orders_view(db: &Connection, today: Date) -> Result<Vec<Value>> {
    let mut statement = db.prepare(
        "SELECT order_id, symbol, exchange, action, quantity, price, trigger_price,
                stop_triggered, pricetype, product, strategy, status, filled_qty, avg_fill_px,
                fill_time, created_at
         FROM orders WHERE date(created_at, 'unixepoch', '+5 hours', '+30 minutes') = ?
             OR status = 'PENDING'
         ORDER BY created_at DESC",
    )?;
    let mut found = statement.query([day_text(today)])?;
    let mut out = Vec::new();
    while let Some(row) = found.next()? {
        let order_type: String = row.get(8)?;
        let fill: Option<f64> = row.get(13)?;
        out.push(json!({
            "order_id": row.get::<_, String>(0)?,
            "symbol": row.get::<_, String>(1)?,
            "exchange": row.get::<_, String>(2)?,
            "action": row.get::<_, String>(3)?,
            "quantity": row.get::<_, i64>(4)?,
            "price": row.get::<_, f64>(5)?,
            "trigger_price": row.get::<_, f64>(6)?,
            "stop_triggered": row.get::<_, bool>(7)?,
            "order_type": order_type,
            "pricetype": order_type,
            "product": row.get::<_, String>(9)?,
            "strategy": row.get::<_, String>(10)?,
            "status": row.get::<_, String>(11)?,
            "filled_qty": row.get::<_, i64>(12)?,
            "avg_fill_px": fill,
            "fill_price": fill,
            "fill_time": row.get::<_, Option<f64>>(14)?.map(stamp).transpose()?,
            "created_at": stamp(row.get(15)?)?,
        }));
    }
    Ok(out)
}

/// A fill's breakdown as the route shows it: nothing for one the table
/// could not price, and an empty one for a fill with none.
fn breakdown(raw: Option<&str>) -> Value {
    let Ok(pyjson::Value::Object(fields)) = pyjson::parse(raw.unwrap_or_default()) else {
        return json!({});
    };
    if fields.iter().any(|(name, _)| name == "unavailable") {
        return Value::Null;
    }
    Value::Object(
        fields
            .into_iter()
            .map(|(name, value)| {
                let value = match value {
                    pyjson::Value::Float(amount) => json!(amount),
                    pyjson::Value::Str(text) => json!(text),
                    other => serde_json::from_str(&pyjson::dumps(&other, Style::DEFAULT))
                        .unwrap_or_default(),
                };
                (name, value)
            })
            .collect(),
    )
}

fn trades_view(db: &Connection) -> Result<Vec<Value>> {
    let mut statement = db.prepare(
        "SELECT trade_id, order_id, symbol, exchange, action, quantity, price, product,
                strategy, traded_at, charges, charges_json
         FROM trades ORDER BY traded_at DESC, trade_id DESC",
    )?;
    let mut found = statement.query([])?;
    let mut out = Vec::new();
    while let Some(row) = found.next()? {
        out.push(json!({
            "trade_id": row.get::<_, String>(0)?,
            "order_id": row.get::<_, String>(1)?,
            "symbol": row.get::<_, String>(2)?,
            "exchange": row.get::<_, String>(3)?,
            "action": row.get::<_, String>(4)?,
            "quantity": row.get::<_, i64>(5)?,
            "price": row.get::<_, f64>(6)?,
            "product": row.get::<_, String>(7)?,
            "strategy": row.get::<_, String>(8)?,
            "traded_at": stamp(row.get(9)?)?,
            "charges": row.get::<_, Option<f64>>(10)?.unwrap_or_default(),
            "charges_breakdown": breakdown(row.get::<_, Option<String>>(11)?.as_deref()),
        }));
    }
    Ok(out)
}

fn history_view(db: &Connection) -> Result<Vec<Value>> {
    let mut statement = db.prepare(
        "SELECT session_date, realised_total, unrealised_total, gross_pnl, charges, net_pnl,
                total_trades, high_water_mark, max_drawdown, updated_at
         FROM pnl ORDER BY session_date DESC",
    )?;
    let mut found = statement.query([])?;
    let mut out = Vec::new();
    while let Some(row) = found.next()? {
        let realised: f64 = row.get(1)?;
        let unrealised: f64 = row.get(2)?;
        let net: f64 = row.get(5)?;
        let updated = stamp(row.get(9)?)?;
        out.push(json!({
            "date": row.get::<_, String>(0)?,
            "realised": realised,
            "unrealised": unrealised,
            "gross_pnl": row.get::<_, f64>(3)?,
            "charges": row.get::<_, f64>(4)?,
            "net_pnl": net,
            "total": net,
            "total_trades": row.get::<_, i64>(6)?,
            "high_water_mark": row.get::<_, f64>(7)?,
            "max_drawdown": row.get::<_, f64>(8)?,
            "updated_at": updated,
            "recorded_at": updated,
            "realized_pnl": realised,
            "unrealized_pnl": unrealised,
        }));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_become_the_decimal_python_prints_and_go_back_unchanged() {
        for value in [
            0.0,
            800.5,
            2945.55,
            1_000_000.0,
            0.1 + 0.2,
            1e-7,
            -8_005.250_000_000_001,
            2.273_736_754_432_320_6e-10,
        ] {
            let read = decimal(value, "price").expect("decimal");
            assert_eq!(real(read).to_bits(), value.to_bits(), "{value}");
        }
        // Below a decimal's 28 places it is rounded, not refused.
        let noise = decimal(2.273_736_754_432_320_6e-13, "price").expect("noise");
        assert!(real(noise) > 2.2e-13 && real(noise) < 2.3e-13);
        assert_eq!(decimal(1e-40, "price").expect("tiny"), Decimal::ZERO);
        assert!(decimal(f64::NAN, "price").is_err());
    }

    #[test]
    fn times_round_to_the_microsecond_and_go_back() {
        let at = ist(1_797_827_460.123_456, "time").expect("time");
        assert!((unix(at) - 1_797_827_460.123_456).abs() < f64::EPSILON);
        assert_eq!(
            stamp(1_797_827_460.0).expect("stamp"),
            "2026-12-21T04:31:00+00:00"
        );
        assert!(ist(f64::INFINITY, "time").is_err());
    }
}
