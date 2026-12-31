//! What the Practice agent did, `practice_agent_runs.sqlite`.
//!
//! `agent_runs` holds one row for each time the agent was started: what it
//! was told to do, how it stands and how it stood when it was last saved.
//! `agent_run_events` is the record of a run, one row for each thing that
//! happened, in order. The tables are those of the earlier Python engine, so
//! a workspace that has them keeps its history.
//!
//! The database itself lets only one run be at work. Times come from the
//! caller: the store reads no clock. Nothing here starts an agent or places
//! an order.

use std::fs;
use std::io;
use std::path::Path;

use flinttrade_core::ist::IstDateTime;
use rusqlite::{Connection, OptionalExtension, Row};
use serde::Serialize;
use serde_json::Value;
use time::UtcOffset;
use time::format_description::well_known::Rfc3339;

/// The database's file name in the workspace.
pub const DB_NAME: &str = "practice_agent_runs.sqlite";

/// The tables, letter for letter as the Python engine makes them.
pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS agent_runs (
                        run_id TEXT PRIMARY KEY,
                        mode TEXT NOT NULL CHECK (mode = 'practice'),
                        status TEXT NOT NULL CHECK (status IN (
                            'starting', 'waiting', 'running', 'stopping', 'stopped',
                            'completed', 'failed', 'reconciliation_required'
                        )),
                        config TEXT NOT NULL,
                        snapshot TEXT NOT NULL,
                        error TEXT,
                        created_at TEXT NOT NULL,
                        updated_at TEXT NOT NULL
                    );
CREATE UNIQUE INDEX IF NOT EXISTS agent_runs_one_active ON agent_runs ((1))
                    WHERE status IN ('starting', 'waiting', 'running', 'stopping', 'reconciliation_required')
                    ;
CREATE INDEX IF NOT EXISTS agent_runs_newest ON agent_runs (created_at DESC, run_id DESC);
CREATE TABLE IF NOT EXISTS agent_run_events (
                        seq INTEGER PRIMARY KEY AUTOINCREMENT,
                        run_id TEXT NOT NULL REFERENCES agent_runs(run_id),
                        kind TEXT NOT NULL,
                        data TEXT NOT NULL,
                        created_at TEXT NOT NULL
                    );
CREATE INDEX IF NOT EXISTS agent_run_events_by_run ON agent_run_events (run_id, seq);
";

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum AgentRunsError {
    /// SQLite failed: a locked or corrupt file, or a second run at work.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// The parent directory could not be made.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// A `Result` with [`AgentRunsError`].
pub type Result<T> = std::result::Result<T, AgentRunsError>;

/// One run.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AgentRunRow {
    /// Its id.
    pub run_id: String,
    /// Always `practice`.
    pub mode: String,
    /// How it stands, by code.
    pub status: String,
    /// What it was told to do.
    pub config: Value,
    /// How it stood when it was last saved.
    pub snapshot: Value,
    /// What ended it, when that was a fault.
    pub error: String,
    /// When it began.
    pub created_at: String,
    /// When it was last saved.
    pub updated_at: String,
}

/// One entry of a run's record.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AgentEventRow {
    /// Its place; later ones are higher.
    pub seq: i64,
    /// The run it belongs to.
    pub run_id: String,
    /// What it records, by code.
    pub kind: String,
    /// What it holds.
    pub data: Value,
    /// When it was written.
    pub created_at: String,
}

/// The agent's runs and their record.
#[derive(Debug)]
pub struct AgentRunsDb {
    connection: Connection,
}

const RUN: &str =
    "SELECT run_id, mode, status, config, snapshot, error, created_at, updated_at FROM agent_runs";

/// `at` as the record writes it: in UTC, so that text order is time order.
#[must_use]
pub fn stamp(at: IstDateTime) -> String {
    let utc = at.as_offset().to_offset(UtcOffset::UTC);
    utc.format(&Rfc3339).unwrap_or_default()
}

fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_default()
}

fn run(row: &Row<'_>) -> rusqlite::Result<AgentRunRow> {
    Ok(AgentRunRow {
        run_id: row.get(0)?,
        mode: row.get(1)?,
        status: row.get(2)?,
        config: json(&row.get::<_, String>(3)?),
        snapshot: json(&row.get::<_, String>(4)?),
        error: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

impl AgentRunsDb {
    /// Opens the database at `path`, making its parent directory and the
    /// tables if they are missing.
    ///
    /// # Errors
    ///
    /// When the directory cannot be made, or the file cannot be opened or is
    /// not a SQLite database.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        // Fully durable: what an agent did is still there after a power cut.
        let options = crate::sqlite::OpenOptions {
            durability: crate::sqlite::Durability::Full,
            ..Default::default()
        };
        let connection = crate::sqlite::open(path, options)?;
        connection.execute_batch(SCHEMA)?;
        Ok(Self { connection })
    }

    /// Saves a run that starts at `now`.
    ///
    /// # Errors
    ///
    /// When SQLite fails, or another run is still at work.
    pub fn begin(
        &self,
        run_id: &str,
        config: &Value,
        snapshot: &Value,
        now: IstDateTime,
    ) -> Result<()> {
        let at = stamp(now);
        self.connection.execute(
            "INSERT INTO agent_runs (run_id, mode, status, config, snapshot, created_at, updated_at) \
             VALUES (?, 'practice', 'starting', ?, ?, ?, ?)",
            rusqlite::params![run_id, config.to_string(), snapshot.to_string(), at, at],
        )?;
        Ok(())
    }

    /// Saves how `run_id` stands.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn save(
        &self,
        run_id: &str,
        (status, error): (&str, &str),
        snapshot: &Value,
        now: IstDateTime,
    ) -> Result<()> {
        self.connection.execute(
            "UPDATE agent_runs SET status = ?, error = NULLIF(?, ''), snapshot = ?, updated_at = ? \
             WHERE run_id = ?",
            rusqlite::params![status, error, snapshot.to_string(), stamp(now), run_id],
        )?;
        Ok(())
    }

    /// Adds an entry to the record of `run_id`.
    ///
    /// # Errors
    ///
    /// When SQLite fails, or there is no such run.
    pub fn record(&self, run_id: &str, kind: &str, data: &Value, now: IstDateTime) -> Result<()> {
        self.connection.execute(
            "INSERT INTO agent_run_events (run_id, kind, data, created_at) VALUES (?, ?, ?, ?)",
            rusqlite::params![run_id, kind, data.to_string(), stamp(now)],
        )?;
        Ok(())
    }

    /// Marks the runs that were at work when the program ended as failed,
    /// with `why`. None of them goes on by itself. Answers how many.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn end_interrupted(&self, why: &str, now: IstDateTime) -> Result<usize> {
        let ended = self.connection.execute(
            "UPDATE agent_runs SET status = 'failed', error = ?, updated_at = ? WHERE status IN \
             ('starting', 'waiting', 'running', 'stopping', 'reconciliation_required')",
            rusqlite::params![why, stamp(now)],
        )?;
        Ok(ended)
    }

    /// The last `limit` runs, the newest first.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn runs(&self, limit: usize) -> Result<Vec<AgentRunRow>> {
        let mut read = self.connection.prepare(&format!(
            "{RUN} ORDER BY created_at DESC, run_id DESC LIMIT ?"
        ))?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let runs = read.query_map([limit], run)?;
        Ok(runs.collect::<rusqlite::Result<_>>()?)
    }

    /// The run `run_id`, if there is one.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn run(&self, run_id: &str) -> Result<Option<AgentRunRow>> {
        let found = self
            .connection
            .query_row(&format!("{RUN} WHERE run_id = ?"), [run_id], run);
        Ok(found.optional()?)
    }

    /// The first `limit` entries of the record of `run_id` after place
    /// `after`, in order.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn events(&self, run_id: &str, after: i64, limit: usize) -> Result<Vec<AgentEventRow>> {
        let mut read = self.connection.prepare(
            "SELECT seq, run_id, kind, data, created_at FROM agent_run_events \
             WHERE run_id = ? AND seq > ? ORDER BY seq LIMIT ?",
        )?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let events = read.query_map(rusqlite::params![run_id, after, limit], |row| {
            Ok(AgentEventRow {
                seq: row.get(0)?,
                run_id: row.get(1)?,
                kind: row.get(2)?,
                data: json(&row.get::<_, String>(3)?),
                created_at: row.get(4)?,
            })
        })?;
        Ok(events.collect::<rusqlite::Result<_>>()?)
    }
}
