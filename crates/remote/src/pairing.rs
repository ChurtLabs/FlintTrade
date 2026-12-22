//! The one-time pairing code.
//!
//! The computer FlintTrade runs on shows a code; a phone or another device
//! types it once to be paired. A code:
//!
//! - is 8 characters from Crockford's base-32 alphabet (no I, L, O or U), about
//!   40 bits, shown as `ABCD-EFGH`;
//! - lasts [`CODE_LIFETIME`] seconds;
//! - works once: the first right answer uses it up;
//! - takes at most [`ATTEMPTS`] answers in all: the last wrong one voids it;
//! - is the only one: a new code replaces the one before.
//!
//! Only the code's SHA-256 is written down, and it is compared in constant
//! time. The gateway also limits pairing attempts per peer address.

use serde::{Deserialize, Serialize};

use crate::secret::{random_bytes, same, sha256_hex};
use crate::store::RemoteDir;

/// How long a code works, in seconds.
pub const CODE_LIFETIME: i64 = 300;
/// How many answers one code takes, right or wrong.
pub const ATTEMPTS: u8 = 5;
const FILE: &str = "pairing.json";
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const LENGTH: usize = 8;

/// A code to show the user: never written down, never logged.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingCode {
    code: String,
    /// When it stops working, in seconds since the Unix epoch.
    pub expires_at: i64,
}

impl PairingCode {
    /// The code as the user types it: `ABCD-EFGH`.
    #[must_use]
    pub fn shown(&self) -> String {
        format!("{}-{}", &self.code[..4], &self.code[4..])
    }
}

impl std::fmt::Debug for PairingCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingCode")
            .field("code", &"..")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// Why a code was not accepted. The gateway gives the user one answer for
/// all of them, so a guesser learns nothing about which it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairRefused {
    /// No code is waiting.
    NoCode,
    /// The code ran out of time.
    Expired,
    /// Not the code (it still has answers left, or this one voided it).
    Wrong,
}

#[derive(Debug, Serialize, Deserialize)]
struct Pending {
    version: u8,
    code_sha256: String,
    expires_at: i64,
    attempts_left: u8,
}

/// Makes a new code at `now` (seconds since the Unix epoch), replacing any
/// code that was waiting.
///
/// # Errors
///
/// When there is no randomness or the file cannot be written.
pub fn issue(dir: &RemoteDir, now: i64) -> std::io::Result<PairingCode> {
    let bytes = random_bytes::<LENGTH>()?;
    // 256 is a multiple of 32, so every character is equally likely.
    let code: String = bytes
        .iter()
        .map(|byte| char::from(ALPHABET[usize::from(byte % 32)]))
        .collect();
    let pending = Pending {
        version: 1,
        code_sha256: sha256_hex(&code),
        expires_at: now + CODE_LIFETIME,
        attempts_left: ATTEMPTS,
    };
    dir.exclusive(|dir| dir.write(FILE, &pending))?;
    Ok(PairingCode {
        code,
        expires_at: pending.expires_at,
    })
}

/// Takes back any waiting code, so nothing can pair.
///
/// # Errors
///
/// When the file cannot be removed.
pub fn withdraw(dir: &RemoteDir) -> std::io::Result<()> {
    dir.exclusive(|dir| dir.remove(FILE))
}

/// Reads what a user typed: case, spaces and dashes do not matter, and
/// `O`, `I` and `L` read as `0`, `1` and `1`, as Crockford's alphabet does.
fn normalise(typed: &str) -> Option<String> {
    let code: String = typed
        .chars()
        .filter(|c| !matches!(c, '-' | ' '))
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect();
    (code.len() == LENGTH && code.bytes().all(|b| ALPHABET.contains(&b))).then_some(code)
}

/// Spends one answer on the waiting code with what the user typed. Must be
/// called with the folder's exclusive lock held; see [`crate::devices`].
pub(crate) fn redeem_locked(
    dir: &RemoteDir,
    typed: &str,
    now: i64,
) -> std::io::Result<Result<(), PairRefused>> {
    let Some(mut pending) = dir.read::<Pending>(FILE)? else {
        return Ok(Err(PairRefused::NoCode));
    };
    if now >= pending.expires_at || pending.attempts_left == 0 || pending.version != 1 {
        dir.remove(FILE)?;
        return Ok(Err(PairRefused::Expired));
    }
    let matches =
        normalise(typed).is_some_and(|code| same(&sha256_hex(&code), &pending.code_sha256));
    if matches {
        // Single use: gone before the device is even written.
        dir.remove(FILE)?;
        return Ok(Ok(()));
    }
    pending.attempts_left -= 1;
    if pending.attempts_left == 0 {
        dir.remove(FILE)?;
    } else {
        dir.write(FILE, &pending)?;
    }
    Ok(Err(PairRefused::Wrong))
}

/// Whether a code is waiting at `now`, and until when.
///
/// # Errors
///
/// When the file cannot be read.
pub fn waiting(dir: &RemoteDir, now: i64) -> std::io::Result<Option<i64>> {
    let pending = dir.shared(|dir| dir.read::<Pending>(FILE))?;
    Ok(pending
        .filter(|p| now < p.expires_at && p.attempts_left > 0)
        .map(|p| p.expires_at))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> (tempfile::TempDir, RemoteDir) {
        let temp = tempfile::tempdir().expect("temp");
        let dir = RemoteDir::at(temp.path().join("remote"));
        (temp, dir)
    }

    fn redeem(dir: &RemoteDir, typed: &str, now: i64) -> Result<(), PairRefused> {
        dir.exclusive(|dir| redeem_locked(dir, typed, now))
            .expect("io")
    }

    #[test]
    fn a_code_works_once() {
        let (_temp, dir) = dir();
        let code = issue(&dir, 1_000).expect("issue");
        assert_eq!(code.expires_at, 1_300);
        assert_eq!(waiting(&dir, 1_000).expect("read"), Some(1_300));
        assert_eq!(redeem(&dir, &code.shown(), 1_010), Ok(()));
        assert_eq!(redeem(&dir, &code.shown(), 1_011), Err(PairRefused::NoCode));
        assert_eq!(waiting(&dir, 1_011).expect("read"), None);
    }

    #[test]
    fn typing_is_forgiving_but_exact() {
        let (_temp, dir) = dir();
        let code = issue(&dir, 0).expect("issue");
        let typed = format!(
            " {} ",
            code.shown().to_ascii_lowercase().replace('-', " - ")
        );
        assert_eq!(redeem(&dir, &typed, 1), Ok(()));
        assert_eq!(normalise("oi1L-zzzz"), Some("0111ZZZZ".to_owned()));
        assert_eq!(normalise("ABCD-EFG"), None);
        assert_eq!(normalise("ABCD-EFGU"), None);
        assert_eq!(normalise("ABCDEFGH9"), None);
    }

    #[test]
    fn a_code_expires() {
        let (_temp, dir) = dir();
        let code = issue(&dir, 0).expect("issue");
        assert_eq!(
            redeem(&dir, &code.shown(), CODE_LIFETIME),
            Err(PairRefused::Expired)
        );
        assert_eq!(redeem(&dir, &code.shown(), 1), Err(PairRefused::NoCode));
    }

    #[test]
    fn five_answers_void_a_code() {
        let (_temp, dir) = dir();
        let code = issue(&dir, 0).expect("issue");
        let wrong = if code.shown() == "0000-0000" {
            "1111-1111"
        } else {
            "0000-0000"
        };
        for _ in 0..ATTEMPTS {
            assert_eq!(redeem(&dir, wrong, 1), Err(PairRefused::Wrong));
        }
        // The right code is no good once the answers are spent.
        assert_eq!(redeem(&dir, &code.shown(), 2), Err(PairRefused::NoCode));
    }

    #[test]
    fn a_new_code_replaces_the_old_and_withdraw_takes_it_back() {
        let (_temp, dir) = dir();
        let old = issue(&dir, 0).expect("issue");
        let new = issue(&dir, 0).expect("issue");
        if old != new {
            assert_eq!(redeem(&dir, &old.shown(), 1), Err(PairRefused::Wrong));
        }
        withdraw(&dir).expect("withdraw");
        assert_eq!(redeem(&dir, &new.shown(), 1), Err(PairRefused::NoCode));
    }

    #[test]
    fn the_code_is_never_written_or_printed() {
        let (_temp, dir) = dir();
        let code = issue(&dir, 0).expect("issue");
        let file = std::fs::read_to_string(dir.root().join(FILE)).expect("file");
        assert!(!file.contains(&code.code));
        assert!(!format!("{code:?}").contains(&code.code));
    }
}
