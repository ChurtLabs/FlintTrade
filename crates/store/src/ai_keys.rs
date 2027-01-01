//! The user's keys at AI providers, encrypted with the vault's password.
//!
//! Each provider has one entry: the address the key is for, where the user
//! named one, and the key as a Fernet token under a key of its own, made from
//! the vault's password and the entry's salt like every row of the vault
//! ([`crate::vault`]). The address is encrypted with the key too, so a key
//! can't be sent elsewhere by changing the file. Backups leave the folder
//! out, as they do every key.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};

use crate::account::vault_password;
use crate::files::{create_private_folders, save_whole};
use crate::vault::fernet::{Key, SALT_BYTES};

/// The file, in the workspace.
pub const AI_KEYS_FILE: &str = "secrets/ai_providers.json";

/// Why a key could not be kept or read.
#[derive(Debug, thiserror::Error)]
pub enum AiKeyError {
    /// The workspace has no vault password yet.
    #[error("the vault has no password on this computer")]
    NoVault,
    /// The entry was changed, or kept under another password.
    #[error("the key kept for this provider can't be opened")]
    Unopened,
    /// The file is not one of these.
    #[error("the file with the AI providers' keys can't be read")]
    Unreadable,
    /// The operating system's.
    #[error("{0}")]
    Io(#[from] io::Error),
}

/// What is known of a provider without opening its key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connected {
    /// The address the user named.
    pub address: Option<String>,
    /// Whether a key is kept.
    pub has_key: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    address: Option<String>,
    salt: Option<String>,
    token: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Sealed {
    provider: String,
    address: Option<String>,
    key: String,
}

type Entries = BTreeMap<String, Entry>;

/// The keys of one workspace.
#[derive(Debug)]
pub struct AiKeys {
    root: PathBuf,
    /// One change at a time.
    changing: Mutex<()>,
}

impl AiKeys {
    /// The keys of the workspace at `root`.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            changing: Mutex::new(()),
        }
    }

    fn changing(&self) -> MutexGuard<'_, ()> {
        self.changing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn read(&self) -> Result<Entries, AiKeyError> {
        match std::fs::read(self.root.join(AI_KEYS_FILE)) {
            Ok(text) => serde_json::from_slice(&text).map_err(|_| AiKeyError::Unreadable),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Entries::new()),
            Err(error) => Err(error.into()),
        }
    }

    fn write(&self, entries: &Entries) -> Result<(), AiKeyError> {
        let path = self.root.join(AI_KEYS_FILE);
        if let Some(folder) = path.parent() {
            create_private_folders(folder)?;
        }
        let text = serde_json::to_vec_pretty(entries).map_err(|_| AiKeyError::Unreadable)?;
        Ok(save_whole(&path, &text)?)
    }

    /// The providers the user connected, by code.
    ///
    /// # Errors
    ///
    /// [`AiKeyError`].
    pub fn connected(&self) -> Result<BTreeMap<String, Connected>, AiKeyError> {
        let entries = self.read()?.into_iter();
        Ok(entries
            .map(|(provider, entry)| {
                let connected = Connected {
                    address: entry.address,
                    has_key: entry.token.is_some(),
                };
                (provider, connected)
            })
            .collect())
    }

    /// Keeps `provider`'s address and key in place of the ones before.
    ///
    /// # Errors
    ///
    /// [`AiKeyError`]. Then the ones before still stand.
    pub fn keep(
        &self,
        provider: &str,
        address: Option<&str>,
        key: Option<&str>,
    ) -> Result<(), AiKeyError> {
        let _one = self.changing();
        let mut entries = self.read()?;
        let mut entry = Entry {
            address: address.map(str::to_owned),
            salt: None,
            token: None,
        };
        if let Some(key) = key {
            let password = vault_password(&self.root).ok_or(AiKeyError::NoVault)?;
            let (mut salt, mut iv) = ([0; SALT_BYTES], [0; 16]);
            getrandom::fill(&mut salt).map_err(io::Error::from)?;
            getrandom::fill(&mut iv).map_err(io::Error::from)?;
            let sealed = Sealed {
                provider: provider.to_owned(),
                address: entry.address.clone(),
                key: key.to_owned(),
            };
            let sealed = serde_json::to_vec(&sealed).map_err(|_| AiKeyError::Unreadable)?;
            let now = SystemTime::now().duration_since(UNIX_EPOCH);
            let token = Key::derive(password.as_bytes(), &salt).encrypt_with(
                &sealed,
                now.map_or(0, |now| now.as_secs()),
                iv,
            );
            entry.salt = Some(STANDARD.encode(salt));
            entry.token = Some(String::from_utf8(token).map_err(|_| AiKeyError::Unreadable)?);
        }
        entries.insert(provider.to_owned(), entry);
        self.write(&entries)
    }

    /// `provider`'s key, to send it to the address it was kept for. `None`
    /// when none is kept.
    ///
    /// # Errors
    ///
    /// [`AiKeyError`].
    pub fn key(&self, provider: &str) -> Result<Option<String>, AiKeyError> {
        let Some(entry) = self.read()?.remove(provider) else {
            return Ok(None);
        };
        let Some(token) = entry.token else {
            return Ok(None);
        };
        let password = vault_password(&self.root).ok_or(AiKeyError::NoVault)?;
        let salt = entry.salt.and_then(|salt| STANDARD.decode(salt).ok());
        let salt = salt.ok_or(AiKeyError::Unopened)?;
        let sealed = Key::derive(password.as_bytes(), &salt)
            .decrypt(token.as_bytes())
            .map_err(|_| AiKeyError::Unopened)?;
        let sealed: Sealed = serde_json::from_slice(&sealed).map_err(|_| AiKeyError::Unopened)?;
        if sealed.provider != provider || sealed.address != entry.address {
            return Err(AiKeyError::Unopened);
        }
        Ok(Some(sealed.key))
    }

    /// Forgets `provider`: its address and its key. Whether there was one.
    ///
    /// # Errors
    ///
    /// [`AiKeyError`].
    pub fn forget(&self, provider: &str) -> Result<bool, AiKeyError> {
        let _one = self.changing();
        let mut entries = self.read()?;
        let was = entries.remove(provider).is_some();
        if was {
            self.write(&entries)?;
        }
        Ok(was)
    }
}
