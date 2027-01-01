//! FlintTrade's storage.
//!
//! `flinttrade-store` owns the workspace on disk: where it lives, who may
//! write to it, how its SQLite databases are opened, and the snapshot taken
//! before every migration so that a bad migration or a rollback can put the
//! workspace back exactly as it was, the credential vault ([`vault`]) and
//! every other database file the workspace holds: the SQLite ones
//! ([`databases`]) and the DuckDB ones with the market data's Parquet export
//! and import ([`duck`]). Each reads and writes the files today's Python code
//! writes, unchanged. [`scan_alerts`] is the first database Rust owns from
//! the start: the scan alerts' definitions and when each symbol last
//! notified. [`notices`] is the second: the history of the notices the app
//! showed (fills and refusals, safety blocks, system and AI notices), which
//! needs only SQLite, so the desk uses it without the DuckDB feature.
//! [`account`] is the operator's password, PIN, authenticator and lockout,
//! and [`auth_state`] the sessions that were ended and the sign-in budgets.
//! [`audit_chain`] appends to the hash-chained audit log, and
//! [`emergency_journal`] keeps the kill switch's durable latch and the
//! emergency broker writes that were sent. [`broker_accounts`] adds, changes
//! and removes broker accounts across the vault and the settings as one
//! recorded operation. [`practice`] keeps the Practice account the engine
//! trades. [`order_limits`] is the third database Rust owns: the order limits
//! the user set, each account's day of loss and its overtrading guard.
//! [`tries`] is the fourth: every backtest version that was tried, for good.
//! [`strategies`] is the fifth: the user's strategies with every version saved
//! and the original of each import.
//! [`backup`] makes the user's one encrypted backup file and restores it.
//! [`live_attempts`] is the sixth: the Live orders whose outcome is not known.
//! [`broker_trades`] is the seventh: what was traded at the brokers, for the
//! journal.
//! [`calendars`] keeps the exchanges' holiday lists as they were published.
//! [`ai_keys`] keeps the user's keys at AI providers, encrypted.
//! `candles` keeps downloaded price history with when each candle was known.
//!
//! Everything here works on the same files and locks as the Python backend,
//! so the two can take turns on one workspace during the move.

pub mod account;
pub mod agent_runs;
pub mod ai_keys;
pub mod audit_chain;
pub mod auth_state;
#[cfg(feature = "backup")]
pub mod backup;
pub mod broker_accounts;
pub mod broker_trades;
pub mod calendars;
#[cfg(feature = "duckdb")]
pub mod candles;
pub mod databases;
#[cfg(feature = "duckdb")]
pub mod delivery;
#[cfg(feature = "duckdb")]
pub mod duck;
pub mod emergency_journal;
#[cfg(feature = "backup")]
pub mod erase;
#[cfg(feature = "duckdb")]
pub mod events;
pub mod files;
pub mod fund_days;
pub mod journal;
pub mod lease;
pub mod live_attempts;
pub mod notices;
#[cfg(feature = "duckdb")]
mod nse_days;
pub mod order_limits;
pub mod practice;
pub mod pyjson;
pub mod scan_alerts;
#[cfg(feature = "duckdb")]
pub mod settlement;
pub mod snapshot;
pub mod sqlite;
pub mod strategies;
pub mod strategy_record;
mod swap;
pub mod tries;
pub mod vault;
pub mod watchlist;
pub mod workspace;

pub use account::{AccountError, AccountStore};
pub use audit_chain::{AuditChain, AuditError};
pub use auth_state::{AuthState, AuthStateError};
pub use broker_accounts::{BrokerAccounts, BrokerAccountsError};
pub use broker_trades::{BrokerTradesDb, BrokerTradesError};
pub use databases::{Database, DatabaseError};
#[cfg(feature = "duckdb")]
pub use duck::{DuckDatabase, DuckdbRow, ParquetFilter};
pub use emergency_journal::{EmergencyJournal, EmergencyJournalError};
#[cfg(unix)]
pub use lease::SharedLocks;
pub use lease::{LeaseError, WorkspaceLease};
pub use live_attempts::{LiveAttemptsDb, LiveAttemptsError};
pub use order_limits::{OrderLimitsDb, OrderLimitsError};
pub use practice::{PracticeRead, PracticeStore, PracticeStoreError};
pub use snapshot::{Restored, Snapshot, SnapshotError, SnapshotFile, SnapshotKind};
pub use vault::{Vault, VaultError};
pub use workspace::{Workspace, WorkspaceError};
