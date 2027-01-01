//! The system keychain, which keeps the broker vault's master password:
//! Secret Service on Linux (GNOME Keyring, KWallet), Keychain on macOS and
//! Credential Manager on Windows. The Mac's is reached another way
//! (`mac_keychain`).
//!
//! A keychain may ask its user to unlock it, so each call runs on a thread of
//! its own and is given up on after [`PATIENCE`]. After one that failed, the
//! next waits [`PAUSE`], so the user is not asked again and again.

use std::io;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use flinttrade_store::account::Keychain;

/// What every entry is filed under.
const SERVICE: &str = "FlintTrade vault";
/// How long an unlock may take the user.
const PATIENCE: Duration = Duration::from_secs(60);
/// How long a failure stands before the keychain is asked again.
const PAUSE: Duration = Duration::from_secs(60);

/// This computer's keychain.
#[derive(Debug, Default)]
pub struct SystemKeychain {
    failed: Mutex<Option<Instant>>,
}

impl SystemKeychain {
    fn ask<T: Send + 'static>(
        &self,
        entry: &str,
        ask: impl FnOnce(&str) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let mut failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner);
        if failed.is_some_and(|at| at.elapsed() < PAUSE) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let entry = entry.to_owned();
        let answer = within(PATIENCE, move || ask(&entry));
        *failed = answer.is_err().then(Instant::now);
        answer
    }
}

impl Keychain for SystemKeychain {
    fn read(&self, entry: &str) -> io::Result<Option<String>> {
        self.ask(entry, place::read)
    }

    fn keep(&self, entry: &str, secret: &str) -> io::Result<()> {
        let secret = secret.to_owned();
        self.ask(entry, move |entry| place::keep(entry, &secret))
    }

    fn forget(&self, entry: &str) -> io::Result<()> {
        self.ask(entry, place::forget)
    }
}

/// Runs `ask` on a thread of its own, for at most `patience`.
fn within<T: Send + 'static>(
    patience: Duration,
    ask: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let (tell, told) = channel();
    std::thread::Builder::new()
        .name("keychain".to_owned())
        .spawn(move || {
            let _ = tell.send(ask());
        })?;
    match told.recv_timeout(patience) {
        Ok(answer) => answer,
        Err(RecvTimeoutError::Timeout) => Err(io::ErrorKind::TimedOut.into()),
        Err(RecvTimeoutError::Disconnected) => Err(io::Error::other("the keychain stopped")),
    }
}

#[cfg(target_os = "macos")]
mod place {
    use std::io;

    use super::SERVICE;
    use crate::mac_keychain::Security;

    pub(super) fn read(entry: &str) -> io::Result<Option<String>> {
        Security::default().read(SERVICE, entry)
    }

    pub(super) fn keep(entry: &str, secret: &str) -> io::Result<()> {
        Security::default().keep(SERVICE, entry, secret)
    }

    pub(super) fn forget(entry: &str) -> io::Result<()> {
        Security::default().forget(SERVICE, entry)
    }
}

#[cfg(not(target_os = "macos"))]
mod place {
    use std::io;
    use std::sync::Arc;

    use keyring_core::{CredentialStore, Entry, Error};

    use super::SERVICE;

    pub(super) fn read(entry: &str) -> io::Result<Option<String>> {
        match open(entry)?.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(Error::NoEntry) => Ok(None),
            Err(error) => Err(kind(error)),
        }
    }

    pub(super) fn keep(entry: &str, secret: &str) -> io::Result<()> {
        open(entry)?.set_password(secret).map_err(kind)
    }

    pub(super) fn forget(entry: &str) -> io::Result<()> {
        match open(entry)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(error) => Err(kind(error)),
        }
    }

    fn open(entry: &str) -> io::Result<Entry> {
        let store = store().map_err(kind)?;
        Entry::new_in_store(&store, SERVICE, entry).map_err(kind)
    }

    /// The keychain's own words could name what it holds, so only the kind
    /// of failure goes on.
    fn kind(error: Error) -> io::Error {
        match error {
            Error::NoStorageAccess(_) => io::ErrorKind::PermissionDenied.into(),
            _ => io::Error::other("the system keychain refused"),
        }
    }

    #[cfg(target_os = "linux")]
    fn store() -> keyring_core::Result<Arc<CredentialStore>> {
        Ok(zbus_secret_service_keyring_store::Store::new()?)
    }

    #[cfg(windows)]
    fn store() -> keyring_core::Result<Arc<CredentialStore>> {
        Ok(windows_native_keyring_store::Store::new()?)
    }

    #[cfg(not(any(target_os = "linux", windows)))]
    fn store() -> keyring_core::Result<Arc<CredentialStore>> {
        Err(Error::NoDefaultStore)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keychain_that_waits_for_ever_is_given_up_on() {
        let late = within(Duration::from_millis(20), || {
            std::thread::sleep(Duration::from_secs(5));
            Ok(())
        });
        assert_eq!(late.map_err(|e| e.kind()), Err(io::ErrorKind::TimedOut));
        assert_eq!(within(PATIENCE, || Ok(7)).ok(), Some(7));
    }

    #[test]
    fn after_a_failure_the_keychain_is_left_alone_for_a_while() {
        let keychain = SystemKeychain {
            failed: Mutex::new(Some(Instant::now())),
        };
        assert_eq!(
            keychain.read("none").map_err(|e| e.kind()),
            Err(io::ErrorKind::WouldBlock)
        );
    }

    /// Writes to the real keychain: run it by hand, in a session that has
    /// one.
    #[test]
    #[ignore = "writes an entry to this computer's keychain, then removes it"]
    fn this_computers_keychain_keeps_and_forgets() {
        let keychain = SystemKeychain::default();
        let entry = format!("try{}", std::process::id());
        assert_eq!(keychain.read(&entry).expect("read"), None);
        keychain.keep(&entry, "a stand-in").expect("kept");
        assert_eq!(
            keychain.read(&entry).expect("read").as_deref(),
            Some("a stand-in")
        );
        keychain.forget(&entry).expect("forgotten");
        assert_eq!(keychain.read(&entry).expect("read"), None);
    }
}
