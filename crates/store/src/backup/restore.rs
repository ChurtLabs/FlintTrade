//! Putting a backup back.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use age::secrecy::SecretString;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rusqlite::{Connection, OpenFlags};

use super::archive::{self, Opened};
use super::kinds::{self, Kind, SAFETY};
use super::{
    BackupError, Backups, DESK_PART, FORMAT, KEEP_DAILY, Manifest, Result, Settings, WORK,
    WORKSPACE_PART, fresh_dir, io_error, is_desk_file,
};
use crate::lease::WorkspaceLease;
use crate::pyjson::{self, Value};
use crate::snapshot::{private_new_file, slash_path, workspace_files};
use crate::sqlite;
use crate::swap::{self, Change};
use crate::vault::VAULT_FILE;

const WORKSPACE_JSON: &str = "workspace.json";
/// The settings that belong with this computer's keys: they name the vault's
/// accounts, and the files that hold the service keys.
const WITH_KEYS: &[&str] = &[
    "brokers",
    "_broker_account_store",
    "broker_authority_generation",
    "workspace_instance_id",
    "services",
    "llm",
    "notifications",
];
/// The settings' revision, which only ever goes up.
const REVISION: &str = "workspace_generation";

/// What became of the broker accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accounts {
    /// This computer's own accounts and keys stay as they were.
    Kept,
    /// There were none here: each broker is to be connected again.
    ToConnect,
}

/// What a restore did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredBackup {
    /// What the backup says about itself.
    pub manifest: Manifest,
    /// How many of its files were put back.
    pub restored: usize,
    /// This computer's safety records that stayed, in place of the backup's.
    pub kept: Vec<String>,
    /// Where the files it replaced are, if there were any.
    pub replaced_dir: Option<PathBuf>,
    /// The broker accounts.
    pub accounts: Accounts,
}

impl Backups {
    /// Read a backup through and check every file in it, changing nothing.
    ///
    /// # Errors
    ///
    /// When the passphrase is wrong, or the backup is damaged or not one.
    pub fn check(&self, file: &Path, passphrase: &SecretString) -> Result<Manifest> {
        let _lock = self.lock()?;
        let work = self.own_dir().join(WORK);
        fresh_dir(&work)?;
        let opened = archive::open(file, passphrase, &work);
        let _ = fs::remove_dir_all(&work);
        Ok(opened?.manifest)
    }

    /// Put the backup `file` back into the leased workspace, which must be
    /// the one these backups are of. See the module's own words for what
    /// stays as it is.
    ///
    /// # Errors
    ///
    /// When the backup cannot be opened, or a file cannot be put in place;
    /// the workspace is then as it was before.
    pub fn restore(
        &self,
        lease: &WorkspaceLease,
        file: &Path,
        passphrase: &SecretString,
    ) -> Result<RestoredBackup> {
        let here = Self::new(lease.workspace(), self.desk.clone());
        let _lock = here.lock()?;
        let work = here.own_dir().join(WORK);
        let done =
            fresh_dir(&work).and_then(|()| here.restore_from(lease, file, passphrase, &work));
        let _ = fs::remove_dir_all(&work);
        done
    }

    fn restore_from(
        &self,
        lease: &WorkspaceLease,
        file: &Path,
        passphrase: &SecretString,
        work: &Path,
    ) -> Result<RestoredBackup> {
        let opened = archive::open(file, passphrase, work)?;
        let accounts = self.settle_settings(&work.join(WORKSPACE_PART))?;
        let (changes, restored, kept) = self.plan(&opened.manifest, work)?;
        let (replaced_dir, _) = swap::swap(lease, &changes)?;
        self.adopt(&opened)?;
        Ok(RestoredBackup {
            manifest: opened.manifest,
            restored,
            kept,
            replaced_dir,
            accounts,
        })
    }

    /// The changes that put the backup in place, how many of its files they
    /// use, and the safety records that stay.
    fn plan(&self, manifest: &Manifest, work: &Path) -> Result<(Vec<Change>, usize, Vec<String>)> {
        let root = self.workspace.root();
        let mut links = BTreeSet::new();
        let here: BTreeSet<String> = workspace_files(root, &mut |path| {
            links.insert(slash_path(path));
            Ok(())
        })?
        .iter()
        .map(|path| slash_path(path))
        .collect();
        let healthy: Vec<bool> = (0..SAFETY.len())
            .map(|group| {
                let mut members = here
                    .iter()
                    .filter(|path| kinds::kind(path) == Kind::Safety(group))
                    .peekable();
                members.peek().is_some() && members.all(|path| is_sound(&root.join(path)))
            })
            .collect();
        let stays = |path: &str| match kinds::kind(path) {
            Kind::Safety(group) => healthy[group],
            Kind::Key | Kind::Scratch => true,
            Kind::Own | Kind::Prices => false,
        };

        let mut changes = Vec::new();
        let mut incoming = BTreeSet::new();
        for file in &manifest.files {
            let source = Some(work.join(&file.path));
            if let Some(path) = file.path.strip_prefix("workspace/") {
                // A key is never in a backup FlintTrade made; one that is
                // there anyway is not trusted.
                if stays(path) {
                    continue;
                }
                incoming.insert(path.to_owned());
                changes.push(Change {
                    target: root.join(path),
                    aside: path.to_owned(),
                    source,
                });
            } else if let Some(name) = file.path.strip_prefix("desk/")
                && is_desk_file(name)
            {
                if let Some(desk) = &self.desk {
                    changes.push(Change {
                        target: desk.join(name),
                        aside: format!("{DESK_PART}/{name}"),
                        source,
                    });
                }
            } else {
                return Err(BackupError::Damaged(
                    "it holds something FlintTrade never writes",
                ));
            }
        }
        // Through a link, a file would land outside the workspace.
        if let Some(path) = incoming.iter().find(|path| is_linked(path, &links)) {
            return Err(BackupError::Linked(root.join(path)));
        }
        let restored = changes.len();

        // What the backup never had goes too, or old and new would mix; what
        // it says it left out stays.
        let left_out: BTreeSet<&str> = manifest
            .left_out
            .iter()
            .map(|left| left.path.as_str())
            .collect();
        let mut away: BTreeSet<String> = here
            .iter()
            .filter(|path| {
                !incoming.contains(*path)
                    && !stays(path)
                    && !is_desk_file(path)
                    && kinds::kind(path) != Kind::Prices
                    && !left_out.contains(path.as_str())
            })
            .cloned()
            .collect();
        for path in &incoming {
            for log in ["-wal", "-shm", "-journal", ".wal"] {
                let log = format!("{path}{log}");
                if !incoming.contains(&log) && root.join(&log).symlink_metadata().is_ok() {
                    away.insert(log);
                }
            }
        }
        changes.extend(away.into_iter().map(|path| Change {
            target: root.join(&path),
            aside: path,
            source: None,
        }));
        let kept = here
            .into_iter()
            .filter(|path| matches!(kinds::kind(path), Kind::Safety(group) if healthy[group]))
            .collect();
        Ok((changes, restored, kept))
    }

    /// Make the backup's settings fit this computer's keys, in the copy that
    /// is about to be put in place.
    fn settle_settings(&self, backup: &Path) -> Result<Accounts> {
        let root = self.workspace.root();
        let has_vault = root.join(VAULT_FILE).symlink_metadata().is_ok();
        let accounts = if has_vault {
            Accounts::Kept
        } else {
            Accounts::ToConnect
        };
        let path = backup.join(WORKSPACE_JSON);
        let Ok(body) = fs::read_to_string(&path) else {
            // No settings in the backup: nothing on this computer changes.
            return Ok(accounts);
        };
        let mut settings = pyjson::parse(&body)
            .map_err(|_| BackupError::Damaged("its settings cannot be read"))?;
        let here = fs::read_to_string(root.join(WORKSPACE_JSON))
            .ok()
            .and_then(|body| pyjson::parse(&body).ok());
        match &here {
            Some(here) => {
                for key in WITH_KEYS {
                    match here.get(key) {
                        Some(held) => settings.set(key, held.clone()),
                        None => forget(&mut settings, key),
                    }
                }
            }
            None if has_vault => return Err(BackupError::CurrentSettings),
            None => {
                // A new computer: no vault and no service keys.
                for key in WITH_KEYS {
                    if !matches!(
                        *key,
                        "broker_authority_generation" | "workspace_instance_id"
                    ) {
                        forget(&mut settings, key);
                    }
                }
                for (key, value) in empty_sections() {
                    settings.set(key, value);
                }
                raise(&mut settings, "broker_authority_generation", 0);
            }
        }
        let newest = here
            .as_ref()
            .and_then(|here| here.get(REVISION))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        raise(&mut settings, REVISION, newest);
        fs::remove_file(&path).map_err(io_error("cannot rewrite", &path))?;
        let mut file = private_new_file(&path)?;
        std::io::Write::write_all(&mut file, pyjson::dumps_indented(&settings).as_bytes())
            .map_err(io_error("cannot rewrite", &path))?;
        Ok(accounts)
    }

    /// On a computer where backups are not set up yet, go on with the
    /// restored backup's passphrase.
    fn adopt(&self, opened: &Opened) -> Result<()> {
        if matches!(self.settings(), Ok(Some(_))) {
            return Ok(());
        }
        self.save(&Settings {
            format: FORMAT,
            public_key: opened.public.clone(),
            wrapped_key: STANDARD.encode(&opened.wrapped),
            folder: None,
            keep_daily: KEEP_DAILY,
            include_prices: false,
        })
    }
}

/// The settings a new computer starts with where the backup's named keys, as
/// `flinttrade_core.workspace_migrations.default_workspace_config` has them.
fn empty_sections() -> [(&'static str, Value); 4] {
    let read = |text: &str| pyjson::parse(text).unwrap_or(Value::Null);
    [
        (
            "services",
            read(
                r#"{"connection_epoch": 0, "connections": [], "routing": {}, "budgets": {}, "access_grants": {}}"#,
            ),
        ),
        (
            "brokers",
            read(
                r#"{"registered": [], "account_acls": {}, "execution": {"default": ""}, "data": {"ticks": "", "historical": "", "option_chains": "", "quote": "", "global_indices": ""}, "failover": {"enabled": false, "order": []}, "cost_aware": {"enabled": false, "tasks": []}}"#,
            ),
        ),
        (
            "llm",
            read(r#"{"provider": "", "host": "", "model": "", "api_key_ref": ""}"#),
        ),
        (
            "notifications",
            read(
                r#"{"telegram_enabled": false, "telegram_bot_token_ref": "", "telegram_chat_id": ""}"#,
            ),
        ),
    ]
}

/// Set a revision past both its own value and `floor`. Settings too old to
/// have one stay without.
fn raise(settings: &mut Value, key: &str, floor: i64) {
    if let Some(held) = settings.get(key).and_then(Value::as_i64) {
        settings.set(key, Value::int(held.max(floor).saturating_add(1)));
    }
}

fn forget(settings: &mut Value, key: &str) {
    if let Value::Object(entries) = settings {
        entries.retain(|(name, _)| name != key);
    }
}

/// Whether a safety record can be read. Only a SQLite database can say.
fn is_sound(path: &Path) -> bool {
    match sqlite::is_sqlite_file(path) {
        Ok(true) => {}
        // Not a database at all, though its name says so.
        Ok(false) => {
            return !path
                .extension()
                .is_some_and(|ending| ending == "sqlite" || ending == "sqlite3");
        }
        Err(_) => return false,
    }
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .and_then(|db| db.query_row("PRAGMA quick_check(1)", [], |row| row.get::<_, String>(0)))
    .is_ok_and(|answer| answer == "ok")
}

/// Whether `path` is one of `links`, or in a folder that is.
fn is_linked(path: &str, links: &BTreeSet<String>) -> bool {
    links.iter().any(|link| {
        path.strip_prefix(link.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}
