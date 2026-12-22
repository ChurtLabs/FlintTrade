//! Paired devices and their credentials.
//!
//! Pairing gives a device one credential, `ftd1.<device id>.<secret>`, with
//! a 256-bit random secret. The device sends it on every request in
//! [`DEVICE_HEADER`]; only its SHA-256 is written down, and it is compared
//! in constant time. A device can be listed and revoked; a revoked or
//! unknown device gets 401 for everything.
//!
//! A credential only says which paired device is asking. It opens nothing
//! by itself: the device still signs in to FlintTrade as anyone must.

use serde::{Deserialize, Serialize};

use crate::pairing::{self, PairRefused};
use crate::secret::{hex, random_bytes, same, sha256_hex};
use crate::store::RemoteDir;

/// The header a paired device sends its credential in. The gateway drops it
/// before passing a request on.
pub const DEVICE_HEADER: &str = "x-flinttrade-device";
/// The most devices paired at once.
pub const MAX_DEVICES: usize = 20;
/// The longest device name, in characters.
pub const NAME_LIMIT: usize = 40;
const FILE: &str = "devices.json";
const PREFIX: &str = "ftd1";

/// A device's id: 16 hex digits, not a secret.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceId(String);

impl DeviceId {
    /// The id as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Reads an id the user typed (to revoke).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        (text.len() == 16
            && text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        .then(|| Self(text.to_owned()))
    }
}

impl std::fmt::Display for DeviceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A device's credential, handed over once at pairing: never written down,
/// never logged.
#[derive(Clone, PartialEq, Eq)]
pub struct Credential(String);

impl Credential {
    /// The credential, to send to the device once.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credential(..)")
    }
}

/// A paired device as listed: no secret in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    /// Its id.
    pub id: DeviceId,
    /// The name the device gave.
    pub name: String,
    /// When it was paired, in seconds since the Unix epoch.
    pub paired_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Stored {
    id: DeviceId,
    name: String,
    paired_at: i64,
    credential_sha256: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Book {
    version: u8,
    devices: Vec<Stored>,
}

/// Why pairing gave no credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairError {
    /// The code was not accepted.
    Code(PairRefused),
    /// The device name is empty, too long or has control characters.
    BadName,
    /// [`MAX_DEVICES`] are paired already.
    Full,
}

/// Reads a device's name: trimmed, 1 to [`NAME_LIMIT`] characters, no
/// control characters.
#[must_use]
pub fn check_name(name: &str) -> Option<String> {
    let name = name.trim();
    let count = name.chars().count();
    ((1..=NAME_LIMIT).contains(&count) && !name.chars().any(char::is_control))
        .then(|| name.to_owned())
}

fn load(dir: &RemoteDir) -> std::io::Result<Book> {
    let book = dir.read::<Book>(FILE)?.unwrap_or(Book {
        version: 1,
        devices: Vec::new(),
    });
    if book.version != 1 {
        return Err(std::io::Error::other("devices.json has an unknown version"));
    }
    Ok(book)
}

/// Redeems `code` and, if it is accepted, pairs a device called `name`:
/// both under one lock, so a code pairs exactly one device.
///
/// # Errors
///
/// The outer error is a file that cannot be read or written; the inner one
/// is why pairing was refused.
pub fn pair(
    dir: &RemoteDir,
    code: &str,
    name: &str,
    now: i64,
) -> std::io::Result<Result<(Device, Credential), PairError>> {
    dir.exclusive(|dir| {
        // The code is spent first, even when the name is wrong, so a
        // guesser cannot probe it for free.
        if let Err(why) = pairing::redeem_locked(dir, code, now)? {
            return Ok(Err(PairError::Code(why)));
        }
        let Some(name) = check_name(name) else {
            return Ok(Err(PairError::BadName));
        };
        let mut book = load(dir)?;
        if book.devices.len() >= MAX_DEVICES {
            return Ok(Err(PairError::Full));
        }
        let id = DeviceId(hex(&random_bytes::<8>()?));
        let secret = hex(&random_bytes::<32>()?);
        let credential = Credential(format!("{PREFIX}.{id}.{secret}"));
        let device = Device {
            id: id.clone(),
            name: name.clone(),
            paired_at: now,
        };
        book.devices.push(Stored {
            id,
            name,
            paired_at: now,
            credential_sha256: sha256_hex(&secret),
        });
        dir.write(FILE, &book)?;
        Ok(Ok((device, credential)))
    })
}

/// The paired devices, oldest first.
///
/// # Errors
///
/// When the file cannot be read.
pub fn list(dir: &RemoteDir) -> std::io::Result<Vec<Device>> {
    let book = dir.shared(load)?;
    Ok(book
        .devices
        .into_iter()
        .map(|stored| Device {
            id: stored.id,
            name: stored.name,
            paired_at: stored.paired_at,
        })
        .collect())
}

/// Revokes a device: from now on it gets 401. `false` when no such device.
///
/// # Errors
///
/// When the file cannot be read or written.
pub fn revoke(dir: &RemoteDir, id: &DeviceId) -> std::io::Result<bool> {
    dir.exclusive(|dir| {
        let mut book = load(dir)?;
        let before = book.devices.len();
        book.devices.retain(|stored| &stored.id != id);
        if book.devices.len() == before {
            return Ok(false);
        }
        dir.write(FILE, &book)?;
        Ok(true)
    })
}

/// Which paired device a presented credential belongs to; `None` for
/// anything else: malformed, unknown or revoked. A file that cannot be read
/// also answers `None`, so the gateway fails closed.
#[must_use]
pub fn authenticate(dir: &RemoteDir, presented: &str) -> Option<Device> {
    let mut parts = presented.trim().splitn(3, '.');
    let (prefix, id, secret) = (parts.next()?, parts.next()?, parts.next()?);
    if prefix != PREFIX || secret.len() != 64 {
        return None;
    }
    let id = DeviceId::parse(id)?;
    let book = dir.shared(load).ok()?;
    let stored = book.devices.into_iter().find(|stored| stored.id == id)?;
    same(&sha256_hex(secret), &stored.credential_sha256).then_some(Device {
        id: stored.id,
        name: stored.name,
        paired_at: stored.paired_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> (tempfile::TempDir, RemoteDir) {
        let temp = tempfile::tempdir().expect("temp");
        let dir = RemoteDir::at(temp.path().join("remote"));
        (temp, dir)
    }

    fn paired(dir: &RemoteDir, name: &str) -> (Device, Credential) {
        let code = pairing::issue(dir, 0).expect("issue");
        pair(dir, &code.shown(), name, 5)
            .expect("io")
            .expect("paired")
    }

    #[test]
    fn pairing_gives_a_credential_stored_only_as_a_hash() {
        let (_temp, dir) = dir();
        let (device, credential) = paired(&dir, " Pixel 9 ");
        assert_eq!(device.name, "Pixel 9");
        assert_eq!(device.paired_at, 5);
        assert!(credential.expose().starts_with("ftd1."));
        let secret = credential.expose().rsplit('.').next().expect("secret");
        let file = std::fs::read_to_string(dir.root().join(FILE)).expect("file");
        assert!(!file.contains(secret));
        assert!(file.contains(&sha256_hex(secret)));
        assert_eq!(format!("{credential:?}"), "Credential(..)");
        assert_eq!(authenticate(&dir, credential.expose()), Some(device));
    }

    #[test]
    fn a_code_pairs_one_device_only() {
        let (_temp, dir) = dir();
        let code = pairing::issue(&dir, 0).expect("issue");
        assert!(pair(&dir, &code.shown(), "One", 1).expect("io").is_ok());
        assert_eq!(
            pair(&dir, &code.shown(), "Two", 2).expect("io"),
            Err(PairError::Code(PairRefused::NoCode))
        );
        assert_eq!(list(&dir).expect("list").len(), 1);
    }

    #[test]
    fn a_bad_name_still_spends_the_code() {
        let (_temp, dir) = dir();
        let code = pairing::issue(&dir, 0).expect("issue");
        assert_eq!(
            pair(&dir, &code.shown(), "bad\nname", 1).expect("io"),
            Err(PairError::BadName)
        );
        assert_eq!(
            pair(&dir, &code.shown(), "Good", 1).expect("io"),
            Err(PairError::Code(PairRefused::NoCode))
        );
        assert_eq!(check_name(""), None);
        assert_eq!(check_name(&"x".repeat(NAME_LIMIT + 1)), None);
        assert_eq!(check_name("फ़ोन"), Some("फ़ोन".to_owned()));
    }

    #[test]
    fn unknown_wrong_and_revoked_credentials_are_refused() {
        let (_temp, dir) = dir();
        let (device, credential) = paired(&dir, "Phone");
        let text = credential.expose();
        let wrong_secret = format!(
            "{}{}",
            &text[..text.len() - 1],
            if text.ends_with('0') { '1' } else { '0' }
        );
        assert_eq!(authenticate(&dir, &wrong_secret), None);
        assert_eq!(
            authenticate(&dir, "ftd1.0000000000000000.".to_owned().as_str()),
            None
        );
        assert_eq!(authenticate(&dir, ""), None);
        assert_eq!(authenticate(&dir, &text.replace("ftd1", "ftd2")), None);
        assert!(authenticate(&dir, text).is_some());
        assert!(revoke(&dir, &device.id).expect("revoke"));
        assert!(!revoke(&dir, &device.id).expect("revoke twice"));
        assert_eq!(authenticate(&dir, text), None);
        assert!(list(&dir).expect("list").is_empty());
    }

    #[test]
    fn an_unreadable_book_fails_closed() {
        let (_temp, dir) = dir();
        let (_device, credential) = paired(&dir, "Phone");
        std::fs::write(dir.root().join(FILE), b"{not json").expect("write");
        assert_eq!(authenticate(&dir, credential.expose()), None);
    }

    #[test]
    fn there_is_a_limit_on_devices() {
        let (_temp, dir) = dir();
        for n in 0..MAX_DEVICES {
            paired(&dir, &format!("Device {n}"));
        }
        let code = pairing::issue(&dir, 0).expect("issue");
        assert_eq!(
            pair(&dir, &code.shown(), "One more", 1).expect("io"),
            Err(PairError::Full)
        );
    }

    #[test]
    fn ids_parse_strictly() {
        assert!(DeviceId::parse("0123456789abcdef").is_some());
        assert!(DeviceId::parse("0123456789ABCDEF").is_none());
        assert!(DeviceId::parse("0123456789abcde").is_none());
        assert!(DeviceId::parse("../../etc/passwd").is_none());
    }
}
