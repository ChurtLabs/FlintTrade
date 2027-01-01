//! The order limits' database, `order_limits.sqlite`.
//!
//! It keeps what the order checks must remember through a restart:
//!
//! - `limits_changes`: every change to
//!   [`OrderLimits`](flinttrade_core::safety::limits::OrderLimits), whole,
//!   with when it was made; the last one is in force, and with none the
//!   starting limits are.
//! - `day_state`: for each account and IST day, the money it opened with and
//!   whether the day's loss has paused entries or closed everything. What
//!   stops only AI has a row of its own ([`ai_account`]).
//! - `unfinished_close`: each account the day's loss is closing that still
//!   holds something, so the close goes on after midnight and a restart.
//! - `kill_switch`: the kill switch's last press while it is on: why, when,
//!   and what it still has to close. Whether it is on is the emergency
//!   journal's to say ([`crate::EmergencyJournal`]).
//! - `ai_permission`: the one AI allowed to trade Live, on which account and
//!   until when.
//! - `ai_permission_log`: every permission given and every one ended early,
//!   by whom and why. Written with the change itself, so neither is there
//!   without the other.
//! - `guard_state`: each account's overtrading guard
//!   ([`GuardRecord`]), so a restart does not end a wait or a day's count.
//! - `group_stops`: each stop set for a group of positions, and how far its
//!   closing is ([`GroupStop`]).
//! - `position_exits`: each stop, target and time at which one position, or a
//!   part of it, closes ([`PositionExit`]).
//! - `account_pauses`: each Live account the person paused, and since when.
//!
//! Anything unreadable is an error, never a default: the caller then refuses
//! new entries. Times come from the caller. Rust owns the schema from the
//! start (`user_version` 6), and a commit waits for the disk.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::ai_orders::AiSource;
use flinttrade_core::codes::Product;
use flinttrade_core::orders::parse_date;
use flinttrade_core::safety::daily::{Effect, Latch, State};
use flinttrade_core::safety::limits::OrderLimits;
use flinttrade_core::safety::overtrading::GuardRecord;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Map, Value};
use time::Date;

use crate::sqlite::{self, Durability, OpenOptions};

/// The database's file name in the workspace.
pub const DB_NAME: &str = "order_limits.sqlite";

/// The schema version this store writes.
pub const USER_VERSION: i64 = 6;

/// How long a statement waits for another process's lock. An order or a tick
/// waits with it, so it is short.
const BUSY: Duration = Duration::from_millis(200);

/// The tables.
pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS limits_changes (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    limits     TEXT NOT NULL,
    changed_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS day_state (
    account         TEXT NOT NULL,
    day             TEXT NOT NULL,
    opening_capital TEXT NOT NULL,
    paused          INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1)),
    closed          INTEGER NOT NULL DEFAULT 0 CHECK (closed IN (0, 1)),
    PRIMARY KEY (account, day)
);
CREATE TABLE IF NOT EXISTS unfinished_close (
    account TEXT PRIMARY KEY,
    day     TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS kill_switch (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    reason     TEXT NOT NULL,
    pressed_ms INTEGER NOT NULL,
    closing    INTEGER NOT NULL CHECK (closing IN (0, 1)),
    live       INTEGER NOT NULL CHECK (live IN (0, 1)),
    journalled INTEGER NOT NULL CHECK (journalled IN (0, 1))
);
CREATE TABLE IF NOT EXISTS ai_permission (
    id       INTEGER PRIMARY KEY CHECK (id = 1),
    ai       TEXT NOT NULL,
    account  TEXT NOT NULL,
    until    TEXT NOT NULL,
    given_ms INTEGER NOT NULL,
    presses  INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS ai_permission_log (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    ended   TEXT CHECK (ended IN ('stopped', 'kill_switch')),
    ai      TEXT NOT NULL,
    account TEXT NOT NULL,
    until   TEXT NOT NULL,
    at_ms   INTEGER,
    by      TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS guard_state (
    account TEXT PRIMARY KEY,
    record  TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS group_stops (
    id     INTEGER PRIMARY KEY AUTOINCREMENT,
    record TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS position_exits (
    id     INTEGER PRIMARY KEY AUTOINCREMENT,
    record TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS account_pauses (
    account   TEXT PRIMARY KEY,
    paused_ms INTEGER NOT NULL
);
";

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum OrderLimitsError {
    /// SQLite failed: a locked or corrupt file.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// The parent directory could not be made.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// A saved value does not read.
    #[error("order_limits.sqlite holds an unreadable {0}")]
    Unreadable(&'static str),
    /// The file holds a newer schema than this store knows.
    #[error(
        "order_limits.sqlite has schema version {0}; this FlintTrade knows version {USER_VERSION}"
    )]
    Newer(i64),
}

/// A `Result` with [`OrderLimitsError`].
pub type Result<T> = std::result::Result<T, OrderLimitsError>;

/// What an AI account's name begins with here. No broker account's does: the
/// part before its `:` is an adapter's name.
const AI: &str = "ai/";

/// One position of a group that has a stop of its own.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GroupLeg {
    /// The exchange.
    pub exchange: String,
    /// The contract.
    pub symbol: String,
    /// The product.
    pub product: Product,
    /// Whether it was bought.
    pub bought: bool,
    /// What the position had already realised when the stop was set.
    pub realised_before: Decimal,
    /// What it had made for the group once it was closed. It then takes no
    /// part in the group any more.
    pub ended: Option<Decimal>,
}

/// Which side of the stop a group reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupReason {
    /// The joint loss.
    Loss,
    /// The joint profit.
    Profit,
}

/// The stop reached.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GroupReached {
    /// Which side.
    pub reason: GroupReason,
    /// The joint profit or loss then.
    pub pnl: Decimal,
    /// When, in milliseconds.
    pub at_ms: i64,
}

/// One stop for a group of positions, which close together.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GroupStop {
    /// The user's name for it.
    pub name: String,
    /// Its positions.
    pub legs: Vec<GroupLeg>,
    /// The joint loss, in rupees, at which it closes.
    pub loss: Option<Decimal>,
    /// The joint profit at which it closes.
    pub profit: Option<Decimal>,
    /// When it was set, in milliseconds.
    pub set_ms: i64,
    /// Set once either was reached. It then closes, whatever prices do.
    pub reached: Option<GroupReached>,
    /// When none of its positions was left, in milliseconds.
    pub finished_ms: Option<i64>,
}

/// What a position's exit reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitReason {
    /// Its stop-loss.
    Stop,
    /// Its target.
    Target,
    /// Its time.
    Time,
}

/// An exit reached.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExitReached {
    /// What it reached.
    pub reason: ExitReason,
    /// The price then, when a price reached it.
    pub price: Option<Decimal>,
    /// When, in milliseconds.
    pub at_ms: i64,
}

/// Where one position, or a part of it, closes by itself.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PositionExit {
    /// The exchange.
    pub exchange: String,
    /// The contract.
    pub symbol: String,
    /// The product.
    pub product: Product,
    /// Whether the position was bought.
    pub bought: bool,
    /// The units it closes; `None` for the whole position, whatever its size
    /// then.
    pub units: Option<u64>,
    /// The order it waits for, until that has filled.
    pub entry: Option<String>,
    /// The price at which it closes at a loss.
    pub stop: Option<Decimal>,
    /// The price at which it closes at a profit.
    pub target: Option<Decimal>,
    /// How far from the entry's own fill the stop is set, once it has one.
    pub stop_gap: Option<Decimal>,
    /// How far from it the target is set.
    pub target_gap: Option<Decimal>,
    /// When it closes whatever its price, in milliseconds.
    pub at_ms: Option<i64>,
    /// When it was set, in milliseconds.
    pub set_ms: i64,
    /// Set once any of them was reached. It then closes, whatever prices do.
    pub reached: Option<ExitReached>,
    /// When it was over, in milliseconds.
    pub finished_ms: Option<i64>,
}

/// The name under which the day of AI's orders on `account` is kept.
#[must_use]
pub fn ai_account(account: &str) -> String {
    format!("{AI}{account}")
}

/// The limits in force, and when they were set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedLimits {
    /// The limits.
    pub limits: OrderLimits,
    /// When they were changed, in milliseconds since the Unix epoch; `None`
    /// for the limits FlintTrade starts with.
    pub changed_ms: Option<i64>,
}

/// The kill switch's last press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KillPress {
    /// The reason given.
    pub reason: String,
    /// When, in milliseconds since the Unix epoch.
    pub pressed_ms: i64,
    /// It closes everything, rather than only stopping new orders.
    pub closing: bool,
    /// Live accounts were to be closed too.
    pub live: bool,
    /// The emergency journal has it.
    pub journalled: bool,
}

/// Which AI may trade Live, where and until when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiPermission {
    /// The AI.
    pub ai: AiSource,
    /// The account, as `broker:account`.
    pub account: String,
    /// The last day it may open anything (IST).
    pub until: Date,
    /// When it was given, in milliseconds since the Unix epoch.
    pub given_ms: i64,
    /// The newest kill switch press in the emergency journal when it was
    /// given; any other there now ends it.
    pub presses: i64,
}

/// What ended an AI permission before its last day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiEnd {
    /// The person took it away.
    Stopped,
    /// The kill switch was pressed.
    KillSwitch,
}

impl AiEnd {
    /// Its name in the file and on the route.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::KillSwitch => "kill_switch",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        [Self::Stopped, Self::KillSwitch]
            .into_iter()
            .find(|end| end.code() == code)
    }
}

/// How an AI permission was ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiEnding {
    /// What ended it.
    pub end: AiEnd,
    /// When, in milliseconds since the Unix epoch; `None` for a kill switch
    /// pressed in another program.
    pub at_ms: Option<i64>,
    /// The signed-in subject who did it, or empty when not known.
    pub by: String,
}

/// One line of the AI permission's history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiPermissionChange {
    /// What ended it, or `None` when it was given. One given while another
    /// stood took its place.
    pub ended: Option<AiEnd>,
    /// The AI.
    pub ai: AiSource,
    /// The account, as `broker:account`.
    pub account: String,
    /// The last day it was given for (IST).
    pub until: Date,
    /// When, in milliseconds since the Unix epoch, where known.
    pub at_ms: Option<i64>,
    /// The signed-in subject who did it, or empty when not known.
    pub by: String,
}

/// The order limits' database.
#[derive(Debug)]
pub struct OrderLimitsDb {
    connection: Connection,
}

impl OrderLimitsDb {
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
        let connection = sqlite::open(
            path,
            OpenOptions {
                durability: Durability::Full,
                cache_size_kib: 1_024,
                ..OpenOptions::default()
            },
        )?;
        connection.busy_timeout(BUSY)?;
        Self::ready(connection)
    }

    /// The same tables with no file: what a run without a workspace keeps.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn in_memory() -> Result<Self> {
        Self::ready(Connection::open_in_memory()?)
    }

    fn ready(connection: Connection) -> Result<Self> {
        let version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > USER_VERSION {
            return Err(OrderLimitsError::Newer(version));
        }
        if version < USER_VERSION {
            connection.execute_batch(&format!(
                "BEGIN; {SCHEMA} PRAGMA user_version = {USER_VERSION}; COMMIT;"
            ))?;
        }
        Ok(Self { connection })
    }

    /// The connection, for tests and checks.
    #[must_use]
    pub const fn connection(&self) -> &Connection {
        &self.connection
    }

    /// The limits in force.
    ///
    /// # Errors
    ///
    /// When SQLite fails or the saved limits do not read.
    pub fn limits(&self) -> Result<SavedLimits> {
        let saved: Option<(String, i64)> = self
            .connection
            .query_row(
                "SELECT limits, changed_ms FROM limits_changes ORDER BY id DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((text, changed_ms)) = saved else {
            return Ok(SavedLimits {
                limits: OrderLimits::START,
                changed_ms: None,
            });
        };
        serde_json::from_str::<Map<String, Value>>(&text)
            .ok()
            .and_then(|map| OrderLimits::START.change(&map).ok())
            .map(|limits| SavedLimits {
                limits,
                changed_ms: Some(changed_ms),
            })
            .ok_or(OrderLimitsError::Unreadable("limit"))
    }

    /// Puts `limits` in force. What a loss step that is now off stopped on
    /// `today` is lifted from every account, so switching it on again starts
    /// afresh; AI stays stopped until the next day. A close that is not
    /// finished goes on.
    ///
    /// # Errors
    ///
    /// When SQLite fails; the earlier limits stay in force.
    pub fn save_limits(&self, limits: &OrderLimits, now_ms: i64, today: Date) -> Result<()> {
        let off = rusqlite::params![
            today.to_string(),
            !limits.pauses_on_loss(),
            !limits.closes_on_loss(),
            AI
        ];
        let change = self.connection.unchecked_transaction()?;
        change.execute(
            "INSERT INTO day_state (account, day, opening_capital, paused)
             SELECT ?4 || account, day, opening_capital, 1 FROM day_state
             WHERE day = ?1 AND substr(account, 1, length(?4)) <> ?4
                 AND ((?2 AND paused) OR (?3 AND closed))
             ON CONFLICT (account, day) DO UPDATE SET paused = 1",
            off,
        )?;
        change.execute(
            "UPDATE day_state SET paused = paused AND NOT ?2, closed = closed AND NOT ?3
             WHERE day = ?1 AND substr(account, 1, length(?4)) <> ?4",
            off,
        )?;
        change.execute(
            "INSERT INTO limits_changes (limits, changed_ms) VALUES (?, ?)",
            rusqlite::params![Value::Object(limits.to_json()).to_string(), now_ms],
        )?;
        change.commit()?;
        Ok(())
    }

    /// The day `account` is having, once it has a state.
    ///
    /// # Errors
    ///
    /// When SQLite fails or the saved money does not read.
    pub fn day(&self, account: &str, day: Date) -> Result<Option<State>> {
        let saved: Option<(String, bool, bool)> = self
            .connection
            .query_row(
                "SELECT opening_capital, paused, closed FROM day_state WHERE account = ? AND day = ?",
                [account, &day.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        saved
            .map(|(capital, paused, killed)| {
                Ok(State {
                    opening_risk_capital: capital
                        .parse::<Decimal>()
                        .map_err(|_| OrderLimitsError::Unreadable("opening capital"))?,
                    paused,
                    killed,
                })
            })
            .transpose()
    }

    /// Saves what a check of the day asked for. The day's opening money is
    /// kept as first saved, and a latch is only ever set.
    ///
    /// # Errors
    ///
    /// When SQLite fails, or a latch is asked for on a day with no state.
    pub fn apply_day(&self, account: &str, day: Date, effect: Effect) -> Result<()> {
        if effect == Effect::default() {
            return Ok(());
        }
        let day = day.to_string();
        let change = self.connection.unchecked_transaction()?;
        if let Some(capital) = effect.freeze {
            change.execute(
                "INSERT INTO day_state (account, day, opening_capital) VALUES (?, ?, ?)
                 ON CONFLICT (account, day) DO NOTHING",
                [account, &day, &capital.to_string()],
            )?;
        }
        if let Some(latch) = effect.latch {
            let column = match latch {
                Latch::Pause => "paused",
                Latch::HardStop => "closed",
            };
            let set = change.execute(
                &format!("UPDATE day_state SET {column} = 1 WHERE account = ? AND day = ?"),
                [account, &day],
            )?;
            if set == 0 {
                return Err(OrderLimitsError::Unreadable("day"));
            }
            if latch == Latch::HardStop {
                change.execute(
                    "INSERT INTO unfinished_close (account, day) VALUES (?, ?)
                     ON CONFLICT (account) DO UPDATE SET day = excluded.day",
                    [account, &day],
                )?;
            }
        }
        change.commit()?;
        Ok(())
    }

    /// Forgets the day `account` was having, and AI's on it: a Practice
    /// account that was started again.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn clear_day(&self, account: &str, day: Date) -> Result<()> {
        self.connection.execute(
            "DELETE FROM day_state WHERE account IN (?, ?) AND day = ?",
            [account, &ai_account(account), &day.to_string()],
        )?;
        self.close_finished(account)
    }

    /// The accounts a day's loss is still closing.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn unfinished_closes(&self) -> Result<Vec<String>> {
        let mut query = self
            .connection
            .prepare("SELECT account FROM unfinished_close ORDER BY account")?;
        let rows = query.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// `account` holds nothing more to close.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn close_finished(&self, account: &str) -> Result<()> {
        self.connection
            .execute("DELETE FROM unfinished_close WHERE account = ?", [account])?;
        Ok(())
    }

    /// The kill switch's last press, when it was not turned off since.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn kill_press(&self) -> Result<Option<KillPress>> {
        Ok(self
            .connection
            .query_row(
                "SELECT reason, pressed_ms, closing, live, journalled FROM kill_switch",
                [],
                |row| {
                    Ok(KillPress {
                        reason: row.get(0)?,
                        pressed_ms: row.get(1)?,
                        closing: row.get(2)?,
                        live: row.get(3)?,
                        journalled: row.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    /// Saves the kill switch's last press, or that it was turned off.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn save_kill_press(&self, press: Option<&KillPress>) -> Result<()> {
        match press {
            Some(press) => self.connection.execute(
                "INSERT OR REPLACE INTO kill_switch
                     (id, reason, pressed_ms, closing, live, journalled)
                 VALUES (1, ?, ?, ?, ?, ?)",
                rusqlite::params![
                    press.reason,
                    press.pressed_ms,
                    press.closing,
                    press.live,
                    press.journalled
                ],
            )?,
            None => self.connection.execute("DELETE FROM kill_switch", [])?,
        };
        Ok(())
    }

    /// The AI permission given last, when it was not ended since.
    ///
    /// # Errors
    ///
    /// When SQLite fails or it does not read.
    pub fn ai_permission(&self) -> Result<Option<AiPermission>> {
        let saved: Option<(String, String, String, i64, i64)> = self
            .connection
            .query_row(
                "SELECT ai, account, until, given_ms, presses FROM ai_permission",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        saved
            .map(|(ai, account, until, given_ms, presses)| {
                let unreadable = || OrderLimitsError::Unreadable("AI permission");
                Ok(AiPermission {
                    ai: AiSource::from_code(&ai).ok_or_else(unreadable)?,
                    account,
                    until: parse_date(&until).ok_or_else(unreadable)?,
                    given_ms,
                    presses,
                })
            })
            .transpose()
    }

    /// Saves `permission` in place of any other.
    ///
    /// # Errors
    ///
    /// When SQLite fails; the earlier one stays.
    pub fn save_ai_permission(&mut self, permission: &AiPermission, by: &str) -> Result<()> {
        let until = permission.until.to_string();
        let change = self.connection.transaction()?;
        change.execute(
            "INSERT OR REPLACE INTO ai_permission (id, ai, account, until, given_ms, presses)
             VALUES (1, ?, ?, ?, ?, ?)",
            rusqlite::params![
                permission.ai.code(),
                permission.account,
                until,
                permission.given_ms,
                permission.presses
            ],
        )?;
        change.execute(
            "INSERT INTO ai_permission_log (ai, account, until, at_ms, by) VALUES (?, ?, ?, ?, ?)",
            rusqlite::params![
                permission.ai.code(),
                permission.account,
                until,
                permission.given_ms,
                by
            ],
        )?;
        change.commit()?;
        Ok(())
    }

    /// Ends the AI permission.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn end_ai_permission(&mut self, ending: &AiEnding) -> Result<()> {
        let change = self.connection.transaction()?;
        change.execute(
            "INSERT INTO ai_permission_log (ended, ai, account, until, at_ms, by)
             SELECT ?, ai, account, until, ?, ? FROM ai_permission",
            rusqlite::params![ending.end.code(), ending.at_ms, ending.by],
        )?;
        change.execute("DELETE FROM ai_permission", [])?;
        change.commit()?;
        Ok(())
    }

    /// The newest `most` lines of the AI permission's history, newest first.
    ///
    /// # Errors
    ///
    /// When SQLite fails or a line does not read.
    pub fn ai_permission_log(&self, most: u32) -> Result<Vec<AiPermissionChange>> {
        let mut read = self.connection.prepare(
            "SELECT ended, ai, account, until, at_ms, by FROM ai_permission_log
             ORDER BY id DESC LIMIT ?",
        )?;
        let mut rows = read.query([most])?;
        let mut changes = Vec::new();
        while let Some(row) = rows.next()? {
            let unreadable = || OrderLimitsError::Unreadable("AI permission");
            let ended = row
                .get::<_, Option<String>>(0)?
                .map(|code| AiEnd::from_code(&code).ok_or_else(unreadable))
                .transpose()?;
            changes.push(AiPermissionChange {
                ended,
                ai: AiSource::from_code(&row.get::<_, String>(1)?).ok_or_else(unreadable)?,
                account: row.get(2)?,
                until: parse_date(&row.get::<_, String>(3)?).ok_or_else(unreadable)?,
                at_ms: row.get(4)?,
                by: row.get(5)?,
            });
        }
        Ok(changes)
    }

    /// The overtrading guard saved for each account.
    ///
    /// # Errors
    ///
    /// When SQLite fails or a record does not read.
    pub fn guards(&self) -> Result<Vec<(String, GuardRecord)>> {
        let mut query = self
            .connection
            .prepare("SELECT account, record FROM guard_state ORDER BY account")?;
        let rows = query.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (account, record) = row?;
            let record = serde_json::from_str(&record)
                .map_err(|_| OrderLimitsError::Unreadable("overtrading guard"))?;
            Ok((account, record))
        })
        .collect()
    }

    /// Saves the overtrading guard of `account`.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn save_guard(&self, account: &str, record: &GuardRecord) -> Result<()> {
        let record = serde_json::to_string(record)
            .map_err(|_| OrderLimitsError::Unreadable("overtrading guard"))?;
        self.connection.execute(
            "INSERT INTO guard_state (account, record) VALUES (?, ?)
             ON CONFLICT (account) DO UPDATE SET record = excluded.record",
            [account, &record],
        )?;
        Ok(())
    }

    /// The Live accounts the person paused.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn account_pauses(&self) -> Result<Vec<String>> {
        let mut query = self
            .connection
            .prepare("SELECT account FROM account_pauses ORDER BY account")?;
        let rows = query.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Pauses `account` at `paused_ms`, or ends its pause.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn save_account_pause(&self, account: &str, paused_ms: Option<i64>) -> Result<()> {
        match paused_ms {
            Some(at) => self.connection.execute(
                "INSERT INTO account_pauses (account, paused_ms) VALUES (?, ?)
                 ON CONFLICT (account) DO NOTHING",
                rusqlite::params![account, at],
            )?,
            None => self
                .connection
                .execute("DELETE FROM account_pauses WHERE account = ?", [account])?,
        };
        Ok(())
    }

    /// The stops of groups of positions, the first set first.
    ///
    /// # Errors
    ///
    /// When SQLite fails or a record does not read.
    pub fn group_stops(&self) -> Result<Vec<(i64, GroupStop)>> {
        self.records("group_stops", "group stop")
    }

    /// Saves a new group's stop and answers its number, which no other gets.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn add_group_stop(&self, stop: &GroupStop) -> Result<i64> {
        self.add_record("group_stops", "group stop", stop)
    }

    /// Saves a change to one, or removes it.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn save_group_stop(&self, id: i64, stop: Option<&GroupStop>) -> Result<()> {
        self.save_record("group_stops", "group stop", id, stop)
    }

    /// The exits of single positions, the first set first.
    ///
    /// # Errors
    ///
    /// When SQLite fails or a record does not read.
    pub fn position_exits(&self) -> Result<Vec<(i64, PositionExit)>> {
        self.records("position_exits", "position exit")
    }

    /// Saves a new exit and answers its number, which no other gets.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn add_position_exit(&self, exit: &PositionExit) -> Result<i64> {
        self.add_record("position_exits", "position exit", exit)
    }

    /// Saves a change to one, or removes it.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn save_position_exit(&self, id: i64, exit: Option<&PositionExit>) -> Result<()> {
        self.save_record("position_exits", "position exit", id, exit)
    }

    /// Every record of `table`, one of the two kept as JSON.
    fn records<T: serde::de::DeserializeOwned>(
        &self,
        table: &'static str,
        what: &'static str,
    ) -> Result<Vec<(i64, T)>> {
        let mut query = self
            .connection
            .prepare(&format!("SELECT id, record FROM {table} ORDER BY id"))?;
        let rows = query.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (id, record) = row?;
            let record =
                serde_json::from_str(&record).map_err(|_| OrderLimitsError::Unreadable(what))?;
            Ok((id, record))
        })
        .collect()
    }

    fn add_record<T: serde::Serialize>(
        &self,
        table: &'static str,
        what: &'static str,
        record: &T,
    ) -> Result<i64> {
        self.connection.execute(
            &format!("INSERT INTO {table} (record) VALUES (?)"),
            [written(what, record)?],
        )?;
        Ok(self.connection.last_insert_rowid())
    }

    fn save_record<T: serde::Serialize>(
        &self,
        table: &'static str,
        what: &'static str,
        id: i64,
        record: Option<&T>,
    ) -> Result<()> {
        match record {
            Some(record) => self.connection.execute(
                &format!("UPDATE {table} SET record = ? WHERE id = ?"),
                rusqlite::params![written(what, record)?, id],
            )?,
            None => self
                .connection
                .execute(&format!("DELETE FROM {table} WHERE id = ?"), [id])?,
        };
        Ok(())
    }
}

fn written<T: serde::Serialize>(what: &'static str, record: &T) -> Result<String> {
    serde_json::to_string(record).map_err(|_| OrderLimitsError::Unreadable(what))
}
