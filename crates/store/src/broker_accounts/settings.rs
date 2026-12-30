//! The settings file, `workspace.json`, as far as an account change needs
//! it: read under the settings' own lock, checked as
//! `flinttrade_core.workspace_migrations` checks it, and replaced whole.
//!
//! Only current settings (version 1.4.0) are used. Python still moves older
//! ones on, and finishes the clean-up it may have begun on them.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::contracts::{Kind, Revision, Witness, canonical, sha256};
use super::contracts::{Record, text};
use super::{BrokerAccountsError, Result};
use crate::lease;
use crate::pyjson::{self, Style, Value};
use crate::vault::BrokerSelector;
use crate::vault::identity::{is_canonical_uuid, new_uuid};

const FILE: &str = "workspace.json";
const VERSION: &str = "1.4.0";
/// Where the settings keep the ledger's last change.
const MARKER: &str = "_broker_account_store";
/// Python's own unfinished work on the settings.
const PENDING: &str = ".lmstudio-retirement.transaction.json";
/// What a new workspace starts with: Python's `default_workspace_config`,
/// without the workspace's identity.
const FIRST: &str = include_str!("../../schemas/first_settings.json");
const LOCK_WAIT: Duration = Duration::from_secs(10);
const RENAME_TRIES: u32 = 3;

const REFUSED: BrokerAccountsError = BrokerAccountsError::Workspace;

/// The settings at one revision.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    value: Value,
    revision: Revision,
    brokers: Revision,
}

impl Settings {
    fn new(value: Value) -> Result<Self> {
        let generation = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_i64)
                .filter(|generation| *generation >= 1)
                .ok_or(REFUSED)
        };
        let instance_id = value
            .get("workspace_instance_id")
            .and_then(Value::as_str)
            .filter(|id| is_canonical_uuid(id))
            .ok_or(REFUSED)?
            .to_owned();
        let services = value.get("services").ok_or(REFUSED)?;
        let object = |key: &str| matches!(services.get(key), Some(Value::Object(_)));
        if value.get("version").and_then(Value::as_str) != Some(VERSION)
            || !services
                .get("connection_epoch")
                .and_then(Value::as_i64)
                .is_some_and(|epoch| epoch >= 0)
            || !matches!(services.get("connections"), Some(Value::Array(_)))
            || !object("routing")
            || !object("budgets")
            || !object("access_grants")
        {
            return Err(REFUSED);
        }
        Ok(Self {
            revision: Revision {
                instance_id: instance_id.clone(),
                generation: generation("workspace_generation")?,
            },
            brokers: Revision {
                instance_id,
                generation: generation("broker_authority_generation")?,
            },
            value,
        })
    }

    /// The settings themselves.
    #[must_use]
    pub fn value(&self) -> &Value {
        &self.value
    }

    /// Their revision.
    #[must_use]
    pub fn revision(&self) -> &Revision {
        &self.revision
    }

    /// The revision of their broker section, which other edits leave as it is.
    #[must_use]
    pub fn brokers_revision(&self) -> &Revision {
        &self.brokers
    }

    /// Whether an account is registered.
    #[must_use]
    pub fn registers(&self, selector: &BrokerSelector) -> bool {
        let registered = self
            .value
            .get("brokers")
            .and_then(|brokers| brokers.get("registered"));
        matches!(registered, Some(Value::Array(held)) if held.contains(&Value::Str(name(selector))))
    }

    /// The digest of the broker section.
    pub(super) fn digest(&self) -> Result<String> {
        digest(&self.value)
    }

    pub(super) fn is_marked(&self) -> bool {
        self.value.get(MARKER).is_some()
    }

    /// The ledger's last change, as the settings hold it.
    pub(super) fn witness(&self) -> Result<Witness> {
        self.value
            .get(MARKER)
            .and_then(|marker| Record::from(marker).ok())
            .ok_or(REFUSED)
    }
}

pub(super) fn digest(value: &Value) -> Result<String> {
    let brokers = value.get("brokers").cloned().unwrap_or(Value::Null);
    Ok(sha256(
        "broker-account-domain/v1",
        &canonical(&Value::Array(vec![brokers]))?,
    ))
}

fn name(selector: &BrokerSelector) -> String {
    format!("{}:{}", selector.adapter_id(), selector.account_id())
}

/// What an operation does to the settings' broker section.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Patch<'a> {
    pub(super) kind: Kind,
    pub(super) selector: &'a BrokerSelector,
    pub(super) data_roles: &'a [String],
    pub(super) read_only: bool,
}

impl Patch<'_> {
    /// The settings with the change made. A new account is registered and
    /// takes the data roles asked for, nothing more; a removed one leaves
    /// every place that names it; one that can only read stops being where
    /// orders go.
    pub(super) fn apply(&self, settings: &Value) -> Result<Value> {
        let mut changed = settings.clone();
        let brokers = changed.get_mut("brokers").ok_or(REFUSED)?;
        let selector = Value::Str(name(self.selector));
        if self.kind == Kind::Connect {
            let registered = array(brokers, "registered")?;
            if !registered.contains(&selector) {
                registered.push(selector.clone());
            }
            let data = object(brokers, "data")?;
            for role in self.data_roles {
                data.set(role, selector.clone());
            }
        }
        if self.kind == Kind::Remove {
            array(brokers, "registered")?.retain(|held| *held != selector);
            if let Value::Object(roles) = object(brokers, "data")? {
                for (_, held) in roles.iter_mut().filter(|(_, held)| *held == selector) {
                    *held = text("");
                }
            }
            forget(object(brokers, "account_acls")?, self.selector)?;
        }
        if self.kind == Kind::Remove || self.read_only {
            let execution = object(brokers, "execution")?;
            if execution.get("default") == Some(&selector) {
                execution.set("default", text(""));
            }
            let failover = object(brokers, "failover")?;
            array(failover, "order")?.retain(|held| *held != selector);
        }
        Ok(changed)
    }
}

/// Drops an account's access list, and its broker's when it was the last.
fn forget(lists: &mut Value, selector: &BrokerSelector) -> Result<()> {
    let Value::Object(brokers) = lists else {
        return Err(REFUSED);
    };
    let Some((_, held)) = brokers
        .iter_mut()
        .find(|(adapter, _)| adapter == selector.adapter_id())
    else {
        return Ok(());
    };
    match held {
        Value::Null => return Ok(()),
        Value::Object(accounts) => {
            accounts.retain(|(account, _)| account != selector.account_id());
            if !accounts.is_empty() {
                return Ok(());
            }
        }
        _ => return Err(REFUSED),
    }
    brokers.retain(|(adapter, _)| adapter != selector.adapter_id());
    Ok(())
}

fn array<'a>(value: &'a mut Value, key: &str) -> Result<&'a mut Vec<Value>> {
    match value.get_mut(key) {
        Some(Value::Array(items)) => Ok(items),
        _ => Err(REFUSED),
    }
}

fn object<'a>(value: &'a mut Value, key: &str) -> Result<&'a mut Value> {
    value
        .get_mut(key)
        .filter(|held| matches!(held, Value::Object(_)))
        .ok_or(REFUSED)
}

/// Writes the settings of a new workspace, as Python does on its first
/// start. Settings that are there, or work begun on them, are left as they
/// are.
pub(super) fn begin(root: &Path) -> Result<bool> {
    let _lock =
        lease::lock_within(&root.join(".migration.lock"), LOCK_WAIT).map_err(|_| REFUSED)?;
    let path = root.join(FILE);
    for found in [&path, &root.join(PENDING)] {
        match found.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(REFUSED),
            Ok(_) => return Ok(false),
        }
    }
    let mut first = pyjson::parse(FIRST).map_err(|_| REFUSED)?;
    first.set("workspace_instance_id", text(&new_uuid()));
    first.set("workspace_generation", Value::int(1));
    first.set("broker_authority_generation", Value::int(1));
    let first = Settings::new(first)?;
    replace(&path, pyjson::dumps_indented(first.value()).as_bytes()).map_err(|_| REFUSED)?;
    Ok(true)
}

/// The settings, held under their lock until dropped.
pub(super) struct Held {
    path: PathBuf,
    settings: Settings,
    _lock: File,
}

impl Held {
    /// Takes the settings' lock, waiting up to ten seconds, and reads them.
    pub(super) fn open(root: &Path) -> Result<Self> {
        let lock =
            lease::lock_within(&root.join(".migration.lock"), LOCK_WAIT).map_err(|_| REFUSED)?;
        if root.join(PENDING).symlink_metadata().is_ok() {
            return Err(REFUSED);
        }
        let path = root.join(FILE);
        Ok(Self {
            settings: load(&path)?,
            path,
            _lock: lock,
        })
    }

    pub(super) fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Makes sure a change found in the file is on the disk too.
    pub(super) fn sync(&self) -> Result<()> {
        sync_folder(&self.path).map_err(|_| REFUSED)
    }

    /// Replaces the settings with `changed` at the next revision, marked with
    /// what `witness` makes of that revision.
    pub(super) fn commit(
        &mut self,
        changed: Value,
        witness: impl FnOnce(&Settings) -> Witness,
    ) -> Result<Witness> {
        let current = &self.settings;
        let mut next = Settings::new(changed)?;
        if next.revision != current.revision || next.brokers != current.brokers {
            return Err(REFUSED);
        }
        let raise = |value: &mut Value, key: &str, revision: &Revision| -> Result<()> {
            let next = revision.generation.checked_add(1).ok_or(REFUSED)?;
            value.set(key, Value::int(next));
            Ok(())
        };
        raise(&mut next.value, "workspace_generation", &current.revision)?;
        if authority(&next.value) != authority(&current.value) {
            raise(
                &mut next.value,
                "broker_authority_generation",
                &current.brokers,
            )?;
        }
        let mut next = Settings::new(next.value)?;
        let witness = witness(&next);
        next.value.set(MARKER, witness.value());
        let body = pyjson::dumps_indented(&next.value);
        if replace(&self.path, body.as_bytes()).is_err() {
            // The new file can be in place although reporting it failed.
            // Only this exact revision counts; anything else is the failure.
            if fs::read(&self.path).ok().as_deref() != Some(body.as_bytes()) {
                return Err(REFUSED);
            }
            self.sync()?;
        }
        self.settings = next;
        Ok(witness)
    }
}

/// What the broker section's revision follows, spelt as Python compares it.
fn authority(value: &Value) -> String {
    let sorted = Style {
        sort_keys: true,
        ..Style::DEFAULT
    };
    pyjson::dumps(value.get("brokers").unwrap_or(&Value::Null), sorted)
}

fn load(path: &Path) -> Result<Settings> {
    let body = fs::read_to_string(path).map_err(|_| REFUSED)?;
    Settings::new(pyjson::parse(&body).map_err(|_| REFUSED)?)
}

/// Writes a file beside `path`, on the disk, and moves it into place.
fn replace(path: &Path, body: &[u8]) -> io::Result<()> {
    let draft = path.with_file_name(format!(".{FILE}.{}.tmp", new_uuid()));
    let work = || {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&draft)?;
        file.write_all(body)?;
        file.sync_all()?;
        drop(file);
        // A virus scanner or indexer on Windows can hold the old file for a
        // moment.
        let mut tries = 1;
        while let Err(error) = fs::rename(&draft, path) {
            if error.kind() != io::ErrorKind::PermissionDenied || tries == RENAME_TRIES {
                return Err(error);
            }
            tries += 1;
            std::thread::sleep(Duration::from_millis(50));
        }
        sync_folder(path)
    };
    let done = work();
    if done.is_err() {
        let _ = fs::remove_file(&draft);
    }
    done
}

#[cfg(unix)]
fn sync_folder(path: &Path) -> io::Result<()> {
    File::open(path.parent().unwrap_or(Path::new(".")))?.sync_all()
}

#[cfg(not(unix))]
fn sync_folder(_path: &Path) -> io::Result<()> {
    // Windows cannot sync a folder.
    Ok(())
}
