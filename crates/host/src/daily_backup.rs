//! The user's daily backup, made while FlintTrade runs.
//!
//! The first look is before the backend starts, when every file is at rest;
//! after that, every quarter of an hour, for a FlintTrade that runs for days.
//! Nothing here can stop FlintTrade from starting: a try that fails is
//! recorded for the settings screen, and tried again.

use std::sync::Arc;
use std::time::Duration;

use flinttrade_store::Workspace;
use flinttrade_store::backup::{Backups, Made, Reason, desk_folder};
use time::OffsetDateTime;

/// How long the start waits for a slow drive. The backup then goes on beside
/// the backend.
const START_WAIT: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(15 * 60);

const VERSION: &str = include_str!("../../../VERSION");

/// Makes the day's backup when it is due.
#[derive(Debug, Clone)]
pub struct DailyBackup {
    backups: Arc<Backups>,
}

impl DailyBackup {
    /// The backups of `workspace` and this user's desk.
    #[must_use]
    pub fn of(workspace: &Workspace) -> Self {
        Self::with(Backups::new(workspace, desk_folder()))
    }

    /// These backups.
    #[must_use]
    pub fn with(backups: Backups) -> Self {
        Self {
            backups: Arc::new(backups),
        }
    }

    /// Make the backup if one is due, waiting a little for it.
    pub async fn before_start(&self) {
        let _ = tokio::time::timeout(START_WAIT, self.look()).await;
    }

    /// Look again and again, for as long as the task is kept.
    pub async fn keep(self) {
        loop {
            tokio::time::sleep(EVERY).await;
            self.look().await;
        }
    }

    /// Make the day's backup if it is due. `None` when it is not, or failed.
    pub async fn look(&self) -> Option<Made> {
        let backups = Arc::clone(&self.backups);
        let done = tokio::task::spawn_blocking(move || {
            if !backups.is_due(OffsetDateTime::now_utc())? {
                return Ok(None);
            }
            let version = VERSION.trim().trim_start_matches('v');
            backups.make(Reason::Daily, version).map(Some)
        });
        match done.await {
            Ok(Ok(made)) => made,
            Ok(Err(error)) => {
                eprintln!("flinttrade-host: the daily backup was not made: {error}");
                None
            }
            Err(error) => {
                eprintln!("flinttrade-host: the daily backup stopped: {error}");
                None
            }
        }
    }
}
