//! The credential vault's master password: in the system keychain where there
//! is one, or else in a file of the user's own.
//!
//! The workspace's `master_password` file always says which. In the keychain's
//! case it holds only the name of the entry, so a copy of the workspace opens
//! no broker key.

use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::vault::files;

/// The vault's master password, in the workspace.
const MASTER_PASSWORD_FILE: &str = "master_password";
/// The longest master password read, in bytes.
const LONGEST_MASTER_PASSWORD: u64 = 4096;
/// The fewest characters a new one has.
const SHORTEST_MASTER_PASSWORD: usize = 8;
/// What the file starts with when the password is in the keychain; the
/// entry's name follows. Python refuses a file that starts like this.
const IN_KEYCHAIN: &str = "keychain:v1:";

/// The system's store for passwords: Secret Service, Keychain or Credential
/// Manager.
pub trait Keychain: Send + Sync {
    /// The secret of `entry`; `None` when there is no such entry.
    ///
    /// # Errors
    ///
    /// When the keychain cannot be reached or stays locked.
    fn read(&self, entry: &str) -> io::Result<Option<String>>;

    /// Keeps `secret` as `entry`.
    ///
    /// # Errors
    ///
    /// When the keychain refuses or cannot be reached.
    fn keep(&self, entry: &str, secret: &str) -> io::Result<()>;

    /// Removes `entry`, if it is there.
    ///
    /// # Errors
    ///
    /// When the keychain refuses or cannot be reached.
    fn forget(&self, entry: &str) -> io::Result<()>;
}

static KEYCHAIN: OnceLock<Box<dyn Keychain>> = OnceLock::new();

/// Keeps new master passwords in `keychain` from now on. Only the first call
/// counts. One already in a file stays there.
pub fn use_keychain(keychain: Box<dyn Keychain>) {
    let _ = KEYCHAIN.set(keychain);
}

/// Whether the workspace at `root` holds the credential vault's master
/// password, as [`vault_password`] reads it. One that cannot be read counts
/// as none, so Setup still asks for it.
#[must_use]
pub fn vault_open(root: &Path) -> bool {
    // A keychain may ask its user to unlock it, so this does not ask it.
    kept_text(root).ok().flatten().is_some()
}

/// The credential vault's master password for the workspace at `root`: from
/// the system keychain where the file names an entry in it, or else the text
/// of the file, which is the user's own and not a link, without the space
/// around it. `None` when there is none or it cannot be read.
///
/// It may wait for the user to unlock their keychain.
#[must_use]
pub fn vault_password(root: &Path) -> Option<String> {
    read(root, KEYCHAIN.get().map(AsRef::as_ref)).ok().flatten()
}

fn read(root: &Path, keychain: Option<&dyn Keychain>) -> io::Result<Option<String>> {
    let Some(text) = kept_text(root)? else {
        return Ok(None);
    };
    let Some(entry) = text.strip_prefix(IN_KEYCHAIN) else {
        return Ok(Some(text));
    };
    let keychain = keychain.ok_or(io::ErrorKind::Unsupported)?;
    match keychain.read(entry)? {
        Some(password) => Ok(Some(password)),
        None => Err(io::ErrorKind::NotFound.into()),
    }
}

/// What the file holds, but an error for one that is there and cannot be
/// read, so that nothing is ever written over it.
fn kept_text(root: &Path) -> io::Result<Option<String>> {
    let path = root.join(MASTER_PASSWORD_FILE);
    match files::check_file(&path) {
        Ok(true) | Err(files::FileProblem::NotHardened) => {}
        Ok(false) => return Ok(None),
        Err(files::FileProblem::Unsafe) => return Err(io::ErrorKind::InvalidInput.into()),
        Err(files::FileProblem::Io(error)) => return Err(error),
    }
    let mut text = String::new();
    let length = fs::File::open(&path)?
        .take(LONGEST_MASTER_PASSWORD + 1)
        .read_to_string(&mut text)?;
    if length as u64 > LONGEST_MASTER_PASSWORD {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let password = text.trim();
    Ok((!password.is_empty()).then(|| password.to_owned()))
}

/// Writes the file whole or not at all.
fn write_vault_password(root: &Path, password: &str) -> io::Result<()> {
    let saving = root.join(format!("{MASTER_PASSWORD_FILE}.saving"));
    match fs::remove_file(&saving) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let write = || {
        files::create_private(&saving)?;
        let mut file = fs::OpenOptions::new().write(true).open(&saving)?;
        file.write_all(password.as_bytes())?;
        file.sync_all()?;
        fs::rename(&saving, root.join(MASTER_PASSWORD_FILE))?;
        #[cfg(unix)]
        fs::File::open(root)?.sync_all()?;
        Ok(())
    };
    write().inspect_err(|_: &io::Error| {
        let _ = fs::remove_file(&saving);
    })
}

/// What [`keep_vault_password`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultPassword {
    /// The workspace had none, and now keeps this one.
    Kept,
    /// The workspace already had one, which stays.
    AlreadyThere,
    /// The workspace has none, and this one is too short, too long, or has
    /// space around it.
    Unfit,
}

/// Keeps `password` as the credential vault's master password for the
/// workspace at `root`, unless one is there: in the system keychain when
/// [`use_keychain`] gave one and it takes the password, or else in a file of
/// the user's own.
///
/// # Errors
///
/// When the one that is there cannot be read, which leaves it as it is, or
/// this one cannot be written.
pub fn keep_vault_password(root: &Path, password: &str) -> io::Result<VaultPassword> {
    keep(root, password, KEYCHAIN.get().map(AsRef::as_ref))
}

fn keep(root: &Path, password: &str, keychain: Option<&dyn Keychain>) -> io::Result<VaultPassword> {
    // Two setups at once must not each write their own.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _held = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    if kept_text(root)?.is_some() {
        return Ok(VaultPassword::AlreadyThere);
    }
    if password != password.trim()
        || password.starts_with(IN_KEYCHAIN)
        || password.chars().count() < SHORTEST_MASTER_PASSWORD
        || password.len() as u64 > LONGEST_MASTER_PASSWORD
    {
        return Ok(VaultPassword::Unfit);
    }
    let entry = keychain.and_then(|keychain| {
        let entry = new_entry()?;
        keychain.keep(&entry, password).ok()?;
        // Only one that comes back is relied on.
        let back = keychain.read(&entry).ok().flatten();
        (back.as_deref() == Some(password)).then_some(entry)
    });
    let text = entry.map_or_else(
        || password.to_owned(),
        |entry| format!("{IN_KEYCHAIN}{entry}"),
    );
    write_vault_password(root, &text)?;
    if kept_text(root)?.as_deref() != Some(text.as_str()) {
        return Err(io::Error::other("the vault's password was not kept"));
    }
    Ok(VaultPassword::Kept)
}

/// Removes the master password of the workspace at `root` from the system
/// keychain, if it is there. The workspace's file stays, for whoever deletes
/// the workspace.
///
/// # Errors
///
/// When the keychain refuses.
pub fn forget_vault_password(root: &Path) -> io::Result<()> {
    forget(root, KEYCHAIN.get().map(AsRef::as_ref))
}

fn forget(root: &Path, keychain: Option<&dyn Keychain>) -> io::Result<()> {
    let text = kept_text(root)?;
    match text
        .as_deref()
        .and_then(|text| text.strip_prefix(IN_KEYCHAIN))
    {
        Some(entry) => keychain.ok_or(io::ErrorKind::Unsupported)?.forget(entry),
        None => Ok(()),
    }
}

/// A name for one workspace's entry that no other workspace has.
fn new_entry() -> Option<String> {
    let mut random = [0_u8; 16];
    getrandom::fill(&mut random).ok()?;
    Some(data_encoding::HEXLOWER.encode(&random))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    const PASSWORD: &str = "a stand-in password";

    #[derive(Default)]
    struct Stand {
        kept: Mutex<BTreeMap<String, String>>,
        refuses: bool,
        loses: bool,
    }

    impl Keychain for Stand {
        fn read(&self, entry: &str) -> io::Result<Option<String>> {
            Ok(self.kept.lock().expect("lock").get(entry).cloned())
        }

        fn keep(&self, entry: &str, secret: &str) -> io::Result<()> {
            if self.refuses {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            if !self.loses {
                let mut kept = self.kept.lock().expect("lock");
                kept.insert(entry.to_owned(), secret.to_owned());
            }
            Ok(())
        }

        fn forget(&self, entry: &str) -> io::Result<()> {
            self.kept.lock().expect("lock").remove(entry);
            Ok(())
        }
    }

    fn file(root: &Path) -> String {
        fs::read_to_string(root.join(MASTER_PASSWORD_FILE)).expect("file")
    }

    #[test]
    fn a_keychain_keeps_the_password_and_the_file_only_names_it() {
        let dir = tempfile::tempdir().expect("dir");
        let chain = Stand::default();
        assert!(!vault_open(dir.path()));
        let kept = keep(dir.path(), PASSWORD, Some(&chain)).expect("kept");
        assert_eq!(kept, VaultPassword::Kept);
        assert!(file(dir.path()).starts_with(IN_KEYCHAIN));
        assert!(!file(dir.path()).contains(PASSWORD));
        assert!(vault_open(dir.path()));
        let read_back = read(dir.path(), Some(&chain)).expect("read");
        assert_eq!(read_back.as_deref(), Some(PASSWORD));
        // A second setup changes nothing.
        let again = keep(dir.path(), "another password", Some(&chain)).expect("kept");
        assert_eq!(again, VaultPassword::AlreadyThere);
        forget(dir.path(), Some(&chain)).expect("forgotten");
        assert!(chain.kept.lock().expect("lock").is_empty());
    }

    #[test]
    fn without_a_keychain_that_works_the_file_keeps_it() {
        let refuses = Stand {
            refuses: true,
            ..Stand::default()
        };
        let loses = Stand {
            loses: true,
            ..Stand::default()
        };
        for chain in [None, Some(&refuses as &dyn Keychain), Some(&loses)] {
            let dir = tempfile::tempdir().expect("dir");
            keep(dir.path(), PASSWORD, chain).expect("kept");
            assert_eq!(file(dir.path()), PASSWORD);
            let read_back = read(dir.path(), chain).expect("read");
            assert_eq!(read_back.as_deref(), Some(PASSWORD));
            forget(dir.path(), chain).expect("nothing to forget");
        }
    }

    #[test]
    fn a_closed_keychain_is_an_error_and_never_a_new_password() {
        let dir = tempfile::tempdir().expect("dir");
        keep(dir.path(), PASSWORD, Some(&Stand::default())).expect("kept");
        let before = file(dir.path());
        // Another computer's keychain, or none at all.
        for chain in [None, Some(&Stand::default() as &dyn Keychain)] {
            assert!(read(dir.path(), chain).is_err());
            let again = keep(dir.path(), PASSWORD, chain).expect("kept");
            assert_eq!(again, VaultPassword::AlreadyThere);
        }
        assert_eq!(file(dir.path()), before);
        // Text that reads as an entry is no password.
        let other = tempfile::tempdir().expect("dir");
        let unfit = keep(other.path(), &before, None).expect("read");
        assert_eq!(unfit, VaultPassword::Unfit);
    }
}
