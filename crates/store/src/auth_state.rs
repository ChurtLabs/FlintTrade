//! `auth_state.sqlite`: the sessions that were ended and the sign-in routes'
//! request budgets.
//!
//! The file is the one Python's `AuthState` keeps, an authority file: a
//! `.auth_state.sqlite.authority` marker beside it says it was made, so a
//! file that goes missing later is an error and never an empty start, which
//! would let ended sessions back in. Every operation opens the file again
//! and checks the marker.
//!
//! A workspace still holding the DuckDB file from before, or a migration that
//! did not finish, is refused: that move is the Python's offline command.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, TransactionBehavior, params};

use crate::databases::{self, AUTHORITY_MARKER};
use crate::sqlite::{self, Durability, OpenOptions};
use crate::vault::files;

/// The file in the workspace.
pub const AUTH_STATE_FILE: &str = "auth_state.sqlite";
const MARKER_FILE: &str = ".auth_state.sqlite.authority";
/// What an unfinished or unmade move from DuckDB leaves in the workspace.
const LEGACY_FILES: [&str; 7] = [
    "auth_state.duckdb",
    "auth_state.duckdb.wal",
    "auth_state.duckdb-wal",
    "auth_state.duckdb-shm",
    "auth_state.duckdb-journal",
    ".auth_state.sqlite.migration.json.tmp",
    "auth_state.sqlite.new",
];

/// Why the file could not be used. Nothing falls back to an empty one.
#[derive(Debug, thiserror::Error)]
pub enum AuthStateError {
    /// The older DuckDB file, or a move that did not finish.
    #[error("{0} needs the offline sign-in migration first")]
    Legacy(String),
    /// The file is gone but its marker or a sidecar is there.
    #[error("the sign-in state file is missing")]
    Lost,
    /// The file or its marker is not what it should be.
    #[error("the sign-in state file or its marker is not usable")]
    Unusable,
    /// SQLite failed.
    #[error("the sign-in state failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// The files could not be read or made.
    #[error("the sign-in state could not be opened: {0}")]
    Io(#[from] io::Error),
}

type Result<T> = std::result::Result<T, AuthStateError>;

/// The sign-in state in one workspace.
#[derive(Debug, Clone)]
pub struct AuthState {
    root: PathBuf,
}

fn present(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn plain_file(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| meta.is_file())
}

impl AuthState {
    /// The state in the workspace at `root`, made when it never was.
    ///
    /// # Errors
    ///
    /// When it was made and is gone, an older file is waiting to be moved, or
    /// the files cannot be used.
    pub fn open(root: &Path) -> Result<Self> {
        let state = Self {
            root: root.to_path_buf(),
        };
        fs::create_dir_all(root)?;
        for name in LEGACY_FILES {
            if present(&root.join(name)) {
                return Err(AuthStateError::Legacy(name.to_owned()));
            }
        }
        if !present(&state.path()) {
            state.make()?;
        }
        state.connect()?;
        Ok(state)
    }

    fn path(&self) -> PathBuf {
        self.root.join(AUTH_STATE_FILE)
    }

    fn make(&self) -> Result<()> {
        let path = self.path();
        let left = [MARKER_FILE, ".auth_state.sqlite.migration.json"]
            .iter()
            .any(|name| present(&self.root.join(name)));
        if left
            || files::MEMBERS
                .iter()
                .any(|suffix| present(&files::member(&path, suffix)))
        {
            return Err(AuthStateError::Lost);
        }
        let marker = self.root.join(MARKER_FILE);
        files::create_private(&marker)?;
        let mut written = fs::OpenOptions::new().write(true).open(&marker)?;
        written.write_all(AUTHORITY_MARKER)?;
        written.sync_all()?;
        files::create_private(&path)?;
        let mut db = open_file(&path)?;
        let known = databases::identify(AUTH_STATE_FILE).expect("the catalogue names it");
        let write = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for kind in ["table", "index"] {
            for object in known.schema.iter().filter(|object| object.kind == kind) {
                if let Some(sql) = &object.sql {
                    write.execute_batch(sql)?;
                }
            }
        }
        write.commit()?;
        Ok(())
    }

    fn connect(&self) -> Result<Connection> {
        let (path, marker) = (self.path(), self.root.join(MARKER_FILE));
        if !present(&path) {
            return Err(AuthStateError::Lost);
        }
        if !plain_file(&path) || !plain_file(&marker) || fs::read(&marker)? != AUTHORITY_MARKER {
            return Err(AuthStateError::Unusable);
        }
        Ok(open_file(&path)?)
    }

    /// Ends the session `jti`, which would have lasted until `exp` (Unix
    /// seconds). Answers whether it was still open, so of two requests that
    /// replace one session only the first gets a new one. Sessions past
    /// their own end are forgotten.
    ///
    /// # Errors
    ///
    /// When it could not be written: the session must then be taken as open.
    pub fn end_session(&self, jti: &str, exp: f64, now: f64) -> Result<bool> {
        let mut db = self.connect()?;
        let write = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let added = write.execute(
            "INSERT OR IGNORE INTO revoked_jtis (jti, exp, revoked_at) VALUES (?1, ?2, ?3)",
            params![jti, exp, now],
        )?;
        write.execute("DELETE FROM revoked_jtis WHERE exp <= ?1", [now])?;
        write.commit()?;
        Ok(added == 1)
    }

    /// Whether the session `jti` was ended.
    ///
    /// # Errors
    ///
    /// When it could not be read.
    pub fn session_ended(&self, jti: &str) -> Result<bool> {
        Ok(self.connect()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM revoked_jtis WHERE jti = ?1)",
            [jti],
            |row| row.get(0),
        )?)
    }

    /// Whether `peer` may call `endpoint` once more: at most `most` calls in
    /// any `window` seconds. A call that may is counted; one that may not is
    /// not. The budget is shared with the Python backend and outlives a
    /// restart.
    ///
    /// # Errors
    ///
    /// When it could not be read or written; the call must then be refused.
    pub fn admit(
        &self,
        endpoint: &str,
        peer: &str,
        most: u32,
        window: u32,
        now: f64,
    ) -> Result<bool> {
        let mut db = self.connect()?;
        let write = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        write.execute(
            "DELETE FROM rate_limit_events WHERE endpoint = ?1 AND ip = ?2 AND ts <= ?3",
            params![endpoint, peer, now - f64::from(window)],
        )?;
        let calls: u32 = write.query_row(
            "SELECT COUNT(*) FROM rate_limit_events WHERE endpoint = ?1 AND ip = ?2",
            [endpoint, peer],
            |row| row.get(0),
        )?;
        let admitted = calls < most;
        if admitted {
            write.execute(
                "INSERT INTO rate_limit_events VALUES (?1, ?2, ?3)",
                params![endpoint, peer, now],
            )?;
        }
        write.commit()?;
        Ok(admitted)
    }
}

fn open_file(path: &Path) -> rusqlite::Result<Connection> {
    sqlite::open(
        path,
        OpenOptions {
            durability: Durability::Full,
            strict_existing: true,
            ..OpenOptions::default()
        },
    )
}
