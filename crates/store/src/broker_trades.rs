//! What was traded at the brokers, `broker_trades.sqlite`: the journal's
//! real fills.
//!
//! A broker lists only the day's fills, so each is kept here as it is read,
//! under its account. A fill read again is the same fill, as last read. Beside them is
//! what each contract held as its day began, and which days were read to
//! their end.
//!
//! A closing fill's result is worked out when it is asked for, by running
//! every kept fill again on the average cost of what was held. It is given
//! only when that cost is known: from the fills kept, when every weekday
//! since the last one was read to its end and they add up to what the day
//! began with, else from the broker's own average. Charges are estimates, at
//! the broker's published price for orders through its API.
//!
//! Anything unreadable is an error, never an empty list. Rust owns the schema
//! from the start (`user_version` 1).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::brokerage::{Channel, estimate};
use flinttrade_core::orders::parse_date;
use rusqlite::{Connection, params};
use serde::Serialize;
use time::{Date, OffsetDateTime, UtcOffset};

use crate::sqlite::{self, OpenOptions};

/// The database's file name in the workspace.
pub const DB_NAME: &str = "broker_trades.sqlite";

/// The schema version this store writes.
pub const USER_VERSION: i64 = 1;

const BUSY: Duration = Duration::from_secs(2);

/// The tables. `average` is empty where the broker gave none, and `lot` where
/// the contract file did not list the contract.
pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS fills (
    account  TEXT NOT NULL,
    day      TEXT NOT NULL,
    exchange TEXT NOT NULL,
    trade_id TEXT NOT NULL,
    order_id TEXT NOT NULL,
    symbol   TEXT NOT NULL,
    product  TEXT NOT NULL,
    side     TEXT NOT NULL,
    quantity INTEGER NOT NULL,
    price    TEXT NOT NULL,
    at_ms    INTEGER NOT NULL,
    lot      INTEGER,
    PRIMARY KEY (account, day, exchange, trade_id, order_id)
);
CREATE TABLE IF NOT EXISTS openings (
    account  TEXT NOT NULL,
    day      TEXT NOT NULL,
    exchange TEXT NOT NULL,
    symbol   TEXT NOT NULL,
    product  TEXT NOT NULL,
    quantity INTEGER NOT NULL,
    average  TEXT,
    PRIMARY KEY (account, day, exchange, symbol, product)
);
CREATE TABLE IF NOT EXISTS whole_days (
    account TEXT NOT NULL,
    day     TEXT NOT NULL,
    PRIMARY KEY (account, day)
);
";

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum BrokerTradesError {
    /// SQLite failed: a locked or corrupt file.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// The parent directory could not be made.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// A saved value does not read.
    #[error("broker_trades.sqlite holds an unreadable {0}")]
    Unreadable(&'static str),
    /// The file holds a newer schema than this store knows.
    #[error(
        "broker_trades.sqlite has schema version {0}; this FlintTrade knows version {USER_VERSION}"
    )]
    Newer(i64),
}

use BrokerTradesError::Unreadable;

/// A `Result` with [`BrokerTradesError`].
pub type Result<T> = std::result::Result<T, BrokerTradesError>;

/// One contract in one product: exchange, symbol, product.
pub type Contract = [String; 3];

/// One fill, as the broker listed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerFill {
    /// The exchange's id of the trade.
    pub trade_id: String,
    /// The broker's id of the order it filled.
    pub order_id: String,
    /// What was traded.
    pub contract: Contract,
    /// Bought or sold.
    pub side: Side,
    /// Units, above zero.
    pub quantity: i64,
    /// The price.
    pub price: Decimal,
    /// When it filled.
    pub at: IstDateTime,
    /// Units in one lot, where the contract file says.
    pub lot: Option<u64>,
}

/// What one contract held as the day began.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opening {
    /// The contract.
    pub contract: Contract,
    /// Net units: negative when short.
    pub quantity: i64,
    /// Their average price, where the broker says.
    pub average: Option<Decimal>,
}

/// One look at an account's day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountDay {
    /// The day (IST).
    pub day: Date,
    /// Every fill of it so far.
    pub fills: Vec<BrokerFill>,
    /// What each contract traded or held began the day with.
    pub openings: Vec<Opening>,
    /// The contracts above that FlintTrade had no name for, under the
    /// broker's own: its contract file was not here, or does not list them.
    pub unnamed: Vec<Contract>,
    /// The markets for shares and their contracts had closed, so nothing
    /// more fills there.
    pub ended: bool,
}

/// One fill as the trade journal shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JournalFill {
    /// When it filled: ISO 8601 in UTC, with no offset.
    pub timestamp: String,
    /// The broker's order id.
    pub orderid: String,
    /// The symbol.
    pub symbol: String,
    /// The exchange segment.
    pub exchange: String,
    /// BUY or SELL.
    pub action: String,
    /// Units.
    pub quantity: i64,
    /// The fill price.
    #[serde(with = "flinttrade_core::journal::money::wire")]
    pub price: Decimal,
    /// The product.
    pub product: String,
    /// No broker says which strategy an order came from.
    pub strategy: Option<String>,
    /// The average price of what a closing fill closed, where known.
    #[serde(with = "flinttrade_core::journal::money::wire::option")]
    pub entry_price: Option<Decimal>,
    /// The closing fill's price.
    #[serde(with = "flinttrade_core::journal::money::wire::option")]
    pub exit_price: Option<Decimal>,
    /// What a closing fill made or lost, before charges.
    #[serde(with = "flinttrade_core::journal::money::wire::option")]
    pub pnl: Option<Decimal>,
    /// It closed something, or may have, and its result can't be worked out.
    #[serde(skip)]
    pub unclear: bool,
    /// Not measured.
    pub slippage: Option<f64>,
    /// The estimated charges, where the broker's price is known.
    #[serde(with = "flinttrade_core::journal::money::wire::option")]
    pub fees: Option<Decimal>,
    /// Always `live`.
    pub mode: &'static str,
    /// The account, as `broker:account`.
    pub account: String,
}

/// The brokers' fills.
#[derive(Debug)]
pub struct BrokerTradesDb {
    connection: Connection,
}

impl BrokerTradesDb {
    /// Opens the database at `path`, making its parent directory and the
    /// tables if they are missing.
    ///
    /// # Errors
    ///
    /// When the directory cannot be made, the file cannot be opened or is not
    /// a SQLite database, or it holds a newer schema.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let connection = sqlite::open(path, OpenOptions::default())?;
        connection.busy_timeout(BUSY)?;
        let version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > USER_VERSION {
            return Err(BrokerTradesError::Newer(version));
        }
        if version < USER_VERSION {
            connection.execute_batch(&format!(
                "BEGIN; {SCHEMA} PRAGMA user_version = {USER_VERSION}; COMMIT;"
            ))?;
        }
        Ok(Self { connection })
    }

    /// Keeps one look at `account`'s day. What was kept of the day before
    /// stays, whatever this look leaves out.
    ///
    /// # Errors
    ///
    /// When SQLite fails; nothing of the look is then kept.
    pub fn keep(&mut self, account: &str, look: &AccountDay) -> Result<()> {
        let day = look.day.to_string();
        let change = self.connection.transaction()?;
        for fill in &look.fills {
            let [exchange, symbol, product] = &fill.contract;
            change.execute(
                "INSERT INTO fills (account, day, exchange, trade_id, order_id, symbol, product,
                                    side, quantity, price, at_ms, lot)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT DO UPDATE SET
                     quantity = excluded.quantity, price = excluded.price,
                     at_ms = excluded.at_ms,
                     symbol = CASE WHEN ?13 THEN excluded.symbol ELSE symbol END,
                     lot = COALESCE(excluded.lot, lot)",
                params![
                    account,
                    day,
                    exchange,
                    fill.trade_id,
                    fill.order_id,
                    symbol,
                    product,
                    fill.side.code(),
                    fill.quantity,
                    fill.price.to_string(),
                    fill.at.unix_millis(),
                    fill.lot.and_then(|lot| i64::try_from(lot).ok()),
                    // A name FlintTrade gave it before is the better one.
                    !look.unnamed.contains(&fill.contract),
                ],
            )?;
        }
        for opening in &look.openings {
            let [exchange, symbol, product] = &opening.contract;
            // A broker may stop giving the average once the contract trades.
            change.execute(
                "INSERT INTO openings (account, day, exchange, symbol, product, quantity, average)
                 VALUES (?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT DO UPDATE SET
                     average = CASE WHEN quantity = excluded.quantity
                                    THEN COALESCE(average, excluded.average)
                                    ELSE excluded.average END,
                     quantity = excluded.quantity",
                params![
                    account,
                    day,
                    exchange,
                    symbol,
                    product,
                    opening.quantity,
                    opening.average.map(|price| price.to_string()),
                ],
            )?;
        }
        if look.ended {
            change.execute(
                "INSERT INTO whole_days (account, day) VALUES (?, ?) ON CONFLICT DO NOTHING",
                params![account, day],
            )?;
        }
        change.commit()?;
        Ok(())
    }

    /// The fills of the IST days `first` to `last`, both included, of every
    /// account, oldest first.
    ///
    /// # Errors
    ///
    /// When SQLite fails or a kept value does not read.
    pub fn journal(&mut self, first: Date, last: Date) -> Result<Vec<JournalFill>> {
        let view = self.connection.transaction()?;
        let whole = whole_days(&view)?;
        let openings = openings(&view)?;
        let mut kept = fills(&view, last)?;
        kept.sort_by_key(|(_, fill)| fill.at.as_offset());
        let mut fees = fees(&kept, first);
        let mut books: BTreeMap<(&str, &Contract), Book> = BTreeMap::new();
        let mut shown = Vec::new();
        for (account, fill) in &kept {
            let day = fill.at.date();
            let book = books.entry((account, &fill.contract)).or_default();
            if book.day != Some(day) {
                let began = openings.get(&(account.clone(), day, fill.contract.clone()));
                book.begin(day, began, |on| whole.contains(&(account.clone(), on)));
            }
            let may_close = book.may_close(fill);
            let closed = book.take(fill).filter(|_| in_rupees_a_unit(fill));
            if day < first {
                continue;
            }
            let [exchange, symbol, product] = fill.contract.clone();
            shown.push(JournalFill {
                timestamp: utc(fill.at)?,
                orderid: fill.order_id.clone(),
                symbol,
                exchange,
                action: fill.side.code().to_owned(),
                quantity: fill.quantity,
                price: fill.price,
                product,
                strategy: None,
                entry_price: closed.map(|(entry, _)| entry),
                exit_price: closed.map(|_| fill.price),
                pnl: closed.map(|(_, pnl)| pnl),
                unclear: may_close && closed.is_none(),
                slippage: None,
                fees: fees.remove(&fill_key(account, fill)),
                mode: "live",
                account: account.clone(),
            });
        }
        Ok(shown)
    }
}

/// Whether one unit is one share, so that units times price is rupees. How a
/// broker counts a commodity or a currency contract is not certain.
fn in_rupees_a_unit(fill: &BrokerFill) -> bool {
    matches!(
        Exchange::from_code(&fill.contract[0]),
        Ok(Exchange::Nse | Exchange::Bse | Exchange::Nfo | Exchange::Bfo)
    )
}

/// One contract's position, as the fills run again leave it.
#[derive(Debug, Default)]
struct Book {
    day: Option<Date>,
    net: i64,
    /// `None` while the cost of what is held is not known.
    average: Option<Decimal>,
    /// What the day began with is not known.
    lost: bool,
}

impl Book {
    /// Begins `day`, which began with `opening`.
    fn begin(&mut self, day: Date, opening: Option<&Opening>, whole: impl Fn(Date) -> bool) {
        let before = self.day.replace(day);
        let Some(opening) = opening else {
            self.lost = true;
            return;
        };
        let follows = !self.lost
            && self.net == opening.quantity
            && self.average.is_some()
            && before.is_some_and(|before| {
                std::iter::successors(Some(before), |on| on.next_day())
                    .take_while(|on| *on < day)
                    .filter(|on| *on == before || on.weekday().number_from_monday() < 6)
                    .all(whole)
            });
        if !follows {
            self.net = opening.quantity;
            self.average = opening.average;
        }
        self.lost = false;
    }

    /// Whether `fill` closes something, or nobody knows if it does.
    fn may_close(&self, fill: &BrokerFill) -> bool {
        let side = match fill.side {
            Side::Buy => 1,
            Side::Sell => -1,
        };
        self.lost || self.net.signum() == -side
    }

    /// Puts `fill` on the position; what it closed cost and made, when it
    /// closed something and the cost is known.
    fn take(&mut self, fill: &BrokerFill) -> Option<(Decimal, Decimal)> {
        if self.lost {
            return None;
        }
        let signed = match fill.side {
            Side::Buy => fill.quantity,
            Side::Sell => -fill.quantity,
        };
        let closing = if self.net.signum() == -signed.signum() {
            fill.quantity.min(self.net.saturating_abs())
        } else {
            0
        };
        let result = self.average.filter(|_| closing > 0).and_then(|entry| {
            let gain = fill.price.checked_sub(entry)?;
            let signed = Decimal::from(closing) * Decimal::from(self.net.signum());
            Some((entry, gain.checked_mul(signed)?))
        });
        let opening = fill.quantity - closing;
        let left = self.net.saturating_abs() - closing;
        if left == 0 {
            self.average = Some(fill.price);
        } else if opening > 0 {
            self.average = self.average.and_then(|average| {
                let held = average.checked_mul(left.into())?;
                let more = fill.price.checked_mul(opening.into())?;
                held.checked_add(more)?
                    .checked_div(left.checked_add(opening)?.into())
            });
        }
        self.net = self.net.saturating_add(signed);
        result
    }
}

/// An account's fill.
type FillKey = (String, Date, String, String, String);

fn fill_key(account: &str, fill: &BrokerFill) -> FillKey {
    (
        account.to_owned(),
        fill.at.date(),
        fill.contract[0].clone(),
        fill.trade_id.clone(),
        fill.order_id.clone(),
    )
}

/// The charges on each fill from `first` on. Brokerage is asked for once an
/// order, so an order's charges are worked out whole and shared among its
/// fills by value, the last taking what rounding leaves.
fn fees(kept: &[(String, BrokerFill)], first: Date) -> BTreeMap<FillKey, Decimal> {
    let mut orders: BTreeMap<_, Vec<&BrokerFill>> = BTreeMap::new();
    for (account, fill) in kept {
        if fill.at.date() >= first && in_rupees_a_unit(fill) {
            let order = (account, fill.at.date(), &fill.contract, &fill.order_id);
            orders.entry(order).or_default().push(fill);
        }
    }
    let mut fees = BTreeMap::new();
    for ((account, ..), fills) in orders {
        for (fill, fee) in fills
            .iter()
            .zip(order_fees(account, &fills).unwrap_or_default())
        {
            fees.insert(fill_key(account, fill), fee);
        }
    }
    fees
}

fn order_fees(account: &str, fills: &[&BrokerFill]) -> Option<Vec<Decimal>> {
    let (first, (broker, _)) = (fills.first()?, account.split_once(':')?);
    let [exchange, symbol, product] = &first.contract;
    let value = |fill: &BrokerFill| fill.price.checked_mul(fill.quantity.into());
    let mut whole = Decimal::ZERO;
    let mut quantity: i64 = 0;
    for fill in fills {
        whole = whole.checked_add(value(fill)?)?;
        quantity = quantity.checked_add(fill.quantity)?;
    }
    let lot = match Exchange::from_code(exchange) {
        Ok(Exchange::Nse | Exchange::Bse) => 1,
        _ => first.lot?,
    };
    let price = whole.checked_div(quantity.into())?;
    let on = first.at.date();
    let quantity = u64::try_from(quantity).ok()?;
    let estimated = estimate(
        symbol,
        exchange,
        product,
        first.side,
        quantity,
        price,
        lot,
        broker,
        None,
        None,
        Channel::Api,
        on,
    )
    .ok()
    .filter(|estimated| estimated.brokerage_known)?;
    let total = estimated.charges.total;
    let mut left = total;
    let mut shares = Vec::new();
    for (at, fill) in fills.iter().enumerate() {
        let share = if at + 1 == fills.len() {
            left
        } else {
            total
                .checked_mul(value(fill)?)?
                .checked_div(whole)?
                .round_dp(2)
        };
        left = left.checked_sub(share)?;
        shares.push(share);
    }
    Some(shares)
}

fn day_of(text: &str) -> Result<Date> {
    parse_date(text).ok_or(Unreadable("day"))
}

fn price_of(text: &str) -> Result<Decimal> {
    text.parse().map_err(|_| Unreadable("price"))
}

fn whole_days(view: &Connection) -> Result<BTreeSet<(String, Date)>> {
    let mut read = view.prepare("SELECT account, day FROM whole_days")?;
    let mut rows = read.query([])?;
    let mut days = BTreeSet::new();
    while let Some(row) = rows.next()? {
        days.insert((row.get(0)?, day_of(&row.get::<_, String>(1)?)?));
    }
    Ok(days)
}

fn openings(view: &Connection) -> Result<BTreeMap<(String, Date, Contract), Opening>> {
    let mut read = view.prepare(
        "SELECT account, day, exchange, symbol, product, quantity, average FROM openings",
    )?;
    let mut rows = read.query([])?;
    let mut openings = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let contract: Contract = [row.get(2)?, row.get(3)?, row.get(4)?];
        let average: Option<String> = row.get(6)?;
        let opening = Opening {
            contract: contract.clone(),
            quantity: row.get(5)?,
            average: average.as_deref().map(price_of).transpose()?,
        };
        let day = day_of(&row.get::<_, String>(1)?)?;
        openings.insert((row.get(0)?, day, contract), opening);
    }
    Ok(openings)
}

fn fills(view: &Connection, last: Date) -> Result<Vec<(String, BrokerFill)>> {
    let mut read = view.prepare(
        "SELECT account, exchange, symbol, product, trade_id, order_id, side, quantity, price,
                at_ms, lot
         FROM fills WHERE day <= ? ORDER BY at_ms, rowid",
    )?;
    let mut rows = read.query([last.to_string()])?;
    let mut fills = Vec::new();
    while let Some(row) = rows.next()? {
        let quantity: i64 = row.get(7)?;
        let at = i128::from(row.get::<_, i64>(9)?) * 1_000_000;
        let at = OffsetDateTime::from_unix_timestamp_nanos(at).map_err(|_| Unreadable("time"))?;
        let lot = row.get::<_, Option<i64>>(10)?.map(u64::try_from);
        fills.push((
            row.get(0)?,
            BrokerFill {
                contract: [row.get(1)?, row.get(2)?, row.get(3)?],
                trade_id: row.get(4)?,
                order_id: row.get(5)?,
                side: Side::from_code(&row.get::<_, String>(6)?).map_err(|_| Unreadable("side"))?,
                quantity: Some(quantity)
                    .filter(|units| *units > 0)
                    .ok_or(Unreadable("quantity"))?,
                price: price_of(&row.get::<_, String>(8)?)?,
                at: IstDateTime::from_offset(at),
                lot: lot.transpose().map_err(|_| Unreadable("lot"))?,
            },
        ));
    }
    Ok(fills)
}

/// The time as the journal writes it.
fn utc(at: IstDateTime) -> Result<String> {
    at.as_offset()
        .to_offset(UtcOffset::UTC)
        .format(time::macros::format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second]"
        ))
        .map_err(|_| Unreadable("time"))
}
