//! FlintTrade's storage.
//!
//! This crate owns the workspace on disk: where it lives ([`workspace`]), who
//! may write to it ([`lease`]), how its SQLite databases are opened
//! ([`sqlite`]), and the [`snapshot`] taken before every change of a file's
//! layout, so a bad one can be undone.
//!
//! - Sign-in and keys: [`account`] is the operator's password, PIN,
//!   authenticator and lockout; [`auth_state`] the ended sessions and sign-in
//!   budgets; [`vault`] the broker credentials; [`broker_accounts`] changes
//!   the vault and the settings as one recorded operation; [`ai_keys`] the
//!   keys at AI providers, encrypted.
//! - Money and safety: [`practice`] is the Practice account; [`order_limits`]
//!   the user's limits, each account's day of loss and its overtrading guard;
//!   [`live_attempts`] the Live orders whose outcome is not known;
//!   [`emergency_journal`] the kill switch's latch and the emergency broker
//!   writes; [`audit_chain`] the hash-chained audit log.
//! - Records: [`journal`], [`broker_trades`], [`notices`], [`scan_alerts`],
//!   [`agent_runs`], [`strategies`] with every version saved, and [`tries`],
//!   every backtest version that was tried, for good.
//! - Market data: [`calendars`] and the downloaded days, and `candles`, the
//!   price history with when each candle was known. Only these need DuckDB,
//!   behind the `duckdb` feature.
//! - `backup` makes the user's one encrypted backup file and restores it,
//!   and `erase` deletes everything.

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
#[cfg(feature = "duckdb")]
pub mod delivery;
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
pub mod workspace;

pub use account::{AccountError, AccountStore};
pub use audit_chain::{AuditChain, AuditError};
pub use auth_state::{AuthState, AuthStateError};
pub use broker_accounts::{BrokerAccounts, BrokerAccountsError};
pub use broker_trades::{BrokerTradesDb, BrokerTradesError};
pub use emergency_journal::{EmergencyJournal, EmergencyJournalError};
pub use lease::{LeaseError, WorkspaceLease};
pub use live_attempts::{LiveAttemptsDb, LiveAttemptsError};
pub use order_limits::{OrderLimitsDb, OrderLimitsError};
pub use practice::{PracticeRead, PracticeStore, PracticeStoreError};
pub use snapshot::{Restored, Snapshot, SnapshotError, SnapshotFile, SnapshotKind};
pub use vault::{Vault, VaultError};
pub use workspace::{Workspace, WorkspaceError};
