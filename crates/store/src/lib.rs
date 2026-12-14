//! FlintTrade's storage.
//!
//! `flinttrade-store` owns the workspace on disk: where it lives, who may
//! write to it, how its SQLite databases are opened, and the snapshot taken
//! before every migration so that a bad migration or a rollback can put the
//! workspace back exactly as it was. The vault, the other SQLite schemas and
//! the DuckDB and Parquet store join this crate next; each must read and
//! write the files today's Python code writes, unchanged.
//!
//! Everything here works on the same files and locks as the Python backend,
//! so the two can take turns on one workspace during the move.

pub mod lease;
pub mod pyjson;
pub mod snapshot;
pub mod sqlite;
pub mod vault;
pub mod workspace;

pub use lease::{LeaseError, WorkspaceLease};
pub use snapshot::{Restored, Snapshot, SnapshotError, SnapshotFile, SnapshotKind};
pub use vault::{Vault, VaultError};
pub use workspace::{Workspace, WorkspaceError};
