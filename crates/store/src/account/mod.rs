//! The operator's account, `auth.db`: the password, the quick-unlock PIN,
//! the authenticator, the backup codes and the lockout.
//!
//! The file is the one Python's `AuthService` keeps: the same tables, the same
//! Argon2id, PBKDF2 and Fernet texts, and the same steps to bring an older
//! file up to date. Either side can create it, and an account made by one
//! signs in through the other. Every operation opens its own connection, so
//! the store works beside a running Python backend and notices a file that was
//! replaced.
//!
//! Stricter than the Python, on purpose:
//!
//! - A wrong authenticator or backup code counts as a failed sign-in
//!   ([`AccountStore::record_failure`]), so guessing codes locks the account
//!   as guessing passwords does.
//! - An authenticator code must be six ASCII digits, and it is checked against
//!   the secret only while that secret is still the account's: a code for an
//!   authenticator that has been replaced never counts.
//! - A stored hash that cannot be read is an error, not a wrong password.
//! - The secrets from before Fernet (`FLINTTRADE_ALLOW_LEGACY_TOTP`) are not
//!   read; the Python migrates those.
//!
//! The authenticator's secret is encrypted under the password, so a code can
//! be checked only after the password was, in the same process: the secret is
//! then kept in memory, as the Python keeps it.
//!
//! Times are Unix seconds and always come from the caller.

mod password;
mod totp;

use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use rusqlite::{Connection, ErrorCode, OptionalExtension as _, TransactionBehavior, params};
use time::OffsetDateTime;
use time::macros::format_description;

pub use password::{SHORTEST_PASSWORD, is_pin};

use crate::databases;
use crate::sqlite::{self, Durability, OpenOptions};
use crate::vault::{files, identity};

/// The account's file in the workspace.
pub const ACCOUNT_FILE: &str = "auth.db";
/// The vault's master password, in the workspace.
const MASTER_PASSWORD_FILE: &str = "master_password";
/// The longest master password read, in bytes.
const LONGEST_MASTER_PASSWORD: u64 = 4096;
/// The fewest characters a new one has.
const SHORTEST_MASTER_PASSWORD: usize = 8;
/// Failed tries within [`LOCKOUT_SECONDS`] that lock the account.
pub const MOST_FAILURES: i64 = 5;
/// How long a failed try counts.
pub const LOCKOUT_SECONDS: f64 = 900.0;
/// How many backup codes an account has.
pub const BACKUP_CODES: usize = 8;

/// Why an account operation failed.
#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    /// An account already exists.
    #[error("Account already set up")]
    Exists,
    /// There is no account.
    #[error("Account is not set up")]
    Missing,
    /// The password is shorter than [`SHORTEST_PASSWORD`].
    #[error("Password too weak. Minimum 8 characters")]
    WeakPassword,
    /// The PIN is not six digits.
    #[error("PIN must be exactly 6 digits")]
    BadPin,
    /// A stored hash cannot be read, or one could not be made.
    #[error("the account holds a hash that cannot be read")]
    Hash,
    /// The operating system gave no random numbers.
    #[error("no random numbers from the operating system")]
    NoRandomness,
    /// SQLite failed.
    #[error("the account database failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// The file could not be made.
    #[error("the account database could not be made: {0}")]
    Io(#[from] io::Error),
}

type Result<T> = std::result::Result<T, AccountError>;

/// Who the account belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// The name the operator signs in as.
    pub username: String,
    /// The operator's email.
    pub email: String,
    /// When the account was made, as stored.
    pub created_at: String,
}

/// What a new account is made from.
#[derive(Clone, Copy)]
pub struct NewAccount<'a> {
    /// The name.
    pub username: &'a str,
    /// The email.
    pub email: &'a str,
    /// The password.
    pub password: &'a str,
    /// The PIN, or empty for none.
    pub pin: &'a str,
}

/// Where the account stands: nothing here is secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent facts, each shown"
)]
pub struct Standing {
    /// There is an account.
    pub is_setup: bool,
    /// Too many failed tries lately.
    pub is_locked: bool,
    /// A PIN is set.
    pub has_pin: bool,
    /// The authenticator was confirmed.
    pub totp_enabled: bool,
    /// First-run setup was finished.
    pub setup_finished: bool,
    /// Whether the vault was already open when the account was made.
    pub vault_presecured: Option<bool>,
    /// More than one operator row: the update is paused.
    pub two_operators: bool,
}

/// The authenticator's secret after the password opened it, with the token it
/// came from.
struct Opened {
    token: Vec<u8>,
    secret: String,
}

/// The account in one workspace.
pub struct AccountStore {
    path: PathBuf,
    authenticator: Mutex<Option<Opened>>,
    // Held over "is it locked, does it match, record it", so tries at the same
    // moment cannot slip past the lockout.
    tries: Mutex<()>,
}

impl std::fmt::Debug for AccountStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountStore")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl AccountStore {
    /// The account in the workspace at `root`, making the file or bringing an
    /// older one up to date. A file with more than one operator is left as it
    /// is ([`Standing::two_operators`]).
    ///
    /// # Errors
    ///
    /// When the file cannot be made, read or updated.
    pub fn open(root: &Path) -> Result<Self> {
        let store = Self {
            path: root.join(ACCOUNT_FILE),
            authenticator: Mutex::new(None),
            tries: Mutex::new(()),
        };
        fs::create_dir_all(root)?;
        match files::create_private(&store.path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        store.bring_up_to_date()?;
        Ok(store)
    }

    fn connect(&self) -> Result<Connection> {
        Ok(sqlite::open(
            &self.path,
            OpenOptions {
                durability: Durability::Full,
                strict_existing: true,
                ..OpenOptions::default()
            },
        )?)
    }

    /// Runs `f` in one reserved write: it is committed whole or not at all.
    fn write<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let mut db = self.connect()?;
        let write = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&write)?;
        write.commit()?;
        Ok(out)
    }

    /// `AuthService._init_db`: the missing tables and columns.
    fn bring_up_to_date(&self) -> Result<()> {
        let known = databases::identify(ACCOUNT_FILE).expect("the catalogue names the account");
        self.write(|db| {
            for table in known
                .schema
                .iter()
                .filter(|object| object.kind == "table" && !object.name.starts_with("sqlite_"))
            {
                if columns(db, &table.name)?.is_empty()
                    && let Some(sql) = &table.sql
                {
                    db.execute_batch(sql)?;
                }
            }
            let have = columns(db, "account")?;
            let lacks = |name: &str| !have.iter().any(|column| column == name);
            if lacks("password_changed_at") {
                db.execute_batch(
                    "ALTER TABLE account ADD COLUMN password_changed_at REAL NOT NULL DEFAULT 0",
                )?;
            }
            if lacks("totp_enabled") {
                // Accounts from before the column had confirmed theirs.
                db.execute_batch(
                    "ALTER TABLE account ADD COLUMN totp_enabled INTEGER NOT NULL DEFAULT 1",
                )?;
            }
            if lacks("setup_finished") {
                db.execute_batch(
                    "ALTER TABLE account ADD COLUMN setup_finished INTEGER NOT NULL DEFAULT 0;
                     UPDATE account SET setup_finished = 1;",
                )?;
            }
            if lacks("setup_vault_presecured") {
                db.execute_batch("ALTER TABLE account ADD COLUMN setup_vault_presecured INTEGER")?;
            }
            if operators(db)? <= 1 {
                db.execute_batch(
                    "CREATE UNIQUE INDEX IF NOT EXISTS account_one_operator ON account ((1))",
                )?;
            }
            if exists(db)? && binding(db)?.is_none() {
                bind_new_operator(db)?;
            }
            Ok(())
        })
    }

    /// Where the account stands at `now`.
    ///
    /// # Errors
    ///
    /// When the file cannot be read.
    pub fn standing(&self, now: f64) -> Result<Standing> {
        let db = self.connect()?;
        let row = db
            .query_row(
                "SELECT pin_hash, totp_enabled, setup_finished, setup_vault_presecured
                 FROM account WHERE id = 1",
                [],
                |row| {
                    Ok((
                        !row.get::<_, String>(0)?.is_empty(),
                        row.get::<_, i64>(1)? != 0,
                        row.get::<_, i64>(2)? != 0,
                        row.get::<_, Option<i64>>(3)?.map(|value| value != 0),
                    ))
                },
            )
            .optional()?;
        let is_setup = row.is_some();
        let (has_pin, totp_enabled, setup_finished, vault_presecured) =
            row.unwrap_or((false, false, false, None));
        Ok(Standing {
            is_setup,
            is_locked: locked(&db, now)?,
            has_pin,
            totp_enabled,
            setup_finished,
            vault_presecured,
            two_operators: operators(&db)? > 1,
        })
    }

    /// Who the account belongs to, if there is one.
    ///
    /// # Errors
    ///
    /// When the file cannot be read.
    pub fn profile(&self) -> Result<Option<Profile>> {
        Ok(self
            .connect()?
            .query_row(
                "SELECT username, email, created_at FROM account WHERE id = 1",
                [],
                |row| {
                    Ok(Profile {
                        username: row.get(0)?,
                        email: row.get(1)?,
                        created_at: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// The operator's id and the account's epoch, which every session names;
    /// `None` before the first account.
    ///
    /// # Errors
    ///
    /// When the file cannot be read.
    pub fn session_binding(&self) -> Result<Option<(String, i64)>> {
        binding(&self.connect()?)
    }

    /// Makes the account and answers its backup codes, which are not kept.
    ///
    /// # Errors
    ///
    /// [`AccountError::Exists`] when there is an account,
    /// [`AccountError::WeakPassword`] or [`AccountError::BadPin`] when the
    /// details are refused.
    pub fn create(&self, new: NewAccount<'_>, now: f64) -> Result<Vec<String>> {
        if self.profile()?.is_some() {
            return Err(AccountError::Exists);
        }
        if new.password.chars().count() < SHORTEST_PASSWORD {
            return Err(AccountError::WeakPassword);
        }
        if !new.pin.is_empty() && !is_pin(new.pin) {
            return Err(AccountError::BadPin);
        }
        let password_hash = password::hash(new.password)?;
        let pin_hash = if new.pin.is_empty() {
            String::new()
        } else {
            password::hash_pin(new.pin)?
        };
        let secret = totp::new_secret()?;
        let (token, salt) = totp::wrap(&secret, new.password, now)?;
        // The slow hashes are made before the write, so it is held briefly.
        let (codes, hashes) = new_backup_codes()?;
        let made = self.write(|db| {
            if exists(db)? {
                return Err(AccountError::Exists);
            }
            db.execute("DELETE FROM backup_codes", [])?;
            insert_backup_codes(db, &hashes)?;
            db.execute(
                "INSERT INTO account (id, username, email, password_hash, pin_hash,
                   totp_secret_encrypted, totp_salt, totp_enabled, created_at)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)",
                params![
                    new.username,
                    new.email,
                    password_hash,
                    pin_hash,
                    token,
                    salt.as_slice(),
                    iso_utc(now)
                ],
            )?;
            bind_new_operator(db)
        });
        match made {
            Err(AccountError::Sqlite(rusqlite::Error::SqliteFailure(error, _)))
                if error.code == ErrorCode::ConstraintViolation =>
            {
                return Err(AccountError::Exists);
            }
            made => made?,
        }
        self.keep_opened(Some(Opened { token, secret }));
        Ok(codes)
    }

    /// Whether `password` is the account's. A wrong one counts towards the
    /// lockout; while locked nothing is checked and the answer is no. A right
    /// one opens the authenticator's secret for the codes that follow.
    ///
    /// # Errors
    ///
    /// When the file or the stored hash cannot be read.
    pub fn verify_password(&self, password: &str, now: f64) -> Result<bool> {
        let _one_at_a_time = self.tries.lock().unwrap_or_else(PoisonError::into_inner);
        let db = self.connect()?;
        if locked(&db, now)? {
            return Ok(false);
        }
        let row: Option<(String, Vec<u8>, Vec<u8>)> = db
            .query_row(
                "SELECT password_hash, totp_secret_encrypted, totp_salt FROM account WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((stored, token, salt)) = row else {
            return Ok(false);
        };
        let right = password::matches(&stored, password)?;
        record(&db, now, right)?;
        if right {
            let opened =
                totp::unwrap(&token, &salt, password).map(|secret| Opened { token, secret });
            self.keep_opened(opened);
        }
        Ok(right)
    }

    /// Whether `pin` is the account's; no when none is set or the account is
    /// locked. A wrong one counts towards the lockout.
    ///
    /// # Errors
    ///
    /// When the file or the stored hash cannot be read.
    pub fn verify_pin(&self, pin: &str, now: f64) -> Result<bool> {
        let _one_at_a_time = self.tries.lock().unwrap_or_else(PoisonError::into_inner);
        let db = self.connect()?;
        if locked(&db, now)? {
            return Ok(false);
        }
        let stored: Option<String> = db
            .query_row("SELECT pin_hash FROM account WHERE id = 1", [], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(stored) = stored.filter(|stored| !stored.is_empty()) else {
            return Ok(false);
        };
        let right = password::pin_matches(&stored, pin)?;
        record(&db, now, right)?;
        Ok(right)
    }

    /// Counts a failed try that no check here records: a wrong second factor.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn record_failure(&self, now: f64) -> Result<()> {
        record(&self.connect()?, now, false)
    }

    /// Whether `code` is the authenticator's at `now`. No until the password
    /// was checked in this process.
    ///
    /// # Errors
    ///
    /// When the file cannot be read.
    pub fn verify_code(&self, code: &str, now: f64) -> Result<bool> {
        Ok(self
            .opened_secret()?
            .is_some_and(|secret| totp::verify(&secret, code, now)))
    }

    /// Whether `code` is an unused backup code; it is then used.
    ///
    /// # Errors
    ///
    /// When the file or a stored hash cannot be read.
    pub fn spend_backup_code(&self, code: &str) -> Result<bool> {
        // Every code made is eight hex digits; anything else is spared the
        // eight slow checks.
        if code.len() != 8 || !code.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Ok(false);
        }
        let db = self.connect()?;
        let hashes: Vec<String> = db
            .prepare("SELECT code_hash FROM backup_codes WHERE used = 0")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for hash in hashes {
            if password::matches(&hash, code)? {
                // Only one of two requests with the same code changes the row.
                return Ok(db.execute(
                    "UPDATE backup_codes SET used = 1 WHERE code_hash = ?1 AND used = 0",
                    [&hash],
                )? == 1);
            }
        }
        Ok(false)
    }

    /// Confirms the authenticator with a code from it. No when the code is
    /// wrong or the password was not checked in this process.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or written.
    pub fn confirm_authenticator(&self, code: &str, now: f64) -> Result<bool> {
        if !self.verify_code(code, now)? {
            return Ok(false);
        }
        self.write(|db| {
            db.execute("UPDATE account SET totp_enabled = 1 WHERE id = 1", [])?;
            Ok(())
        })?;
        Ok(true)
    }

    /// Sets the PIN, given the password. No when the password is wrong.
    ///
    /// # Errors
    ///
    /// [`AccountError::BadPin`] when the PIN is not six digits.
    pub fn set_pin(&self, password: &str, pin: &str, now: f64) -> Result<bool> {
        if !is_pin(pin) {
            return Err(AccountError::BadPin);
        }
        if !self.verify_password(password, now)? {
            return Ok(false);
        }
        let hash = password::hash_pin(pin)?;
        self.write(|db| {
            db.execute("UPDATE account SET pin_hash = ?1 WHERE id = 1", [hash])?;
            Ok(())
        })?;
        Ok(true)
    }

    /// Replaces the authenticator and the backup codes, given the password,
    /// and answers the new codes. The authenticator is then unconfirmed.
    /// `None` when the password is wrong.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or written.
    pub fn replace_authenticator(&self, password: &str, now: f64) -> Result<Option<Vec<String>>> {
        if !self.verify_password(password, now)? {
            return Ok(None);
        }
        let secret = totp::new_secret()?;
        let (token, salt) = totp::wrap(&secret, password, now)?;
        let (codes, hashes) = new_backup_codes()?;
        self.write(|db| {
            db.execute(
                "UPDATE account SET totp_secret_encrypted = ?1, totp_salt = ?2, totp_enabled = 0
                 WHERE id = 1",
                params![token, salt.as_slice()],
            )?;
            db.execute("DELETE FROM backup_codes", [])?;
            insert_backup_codes(db, &hashes)
        })?;
        self.keep_opened(Some(Opened { token, secret }));
        Ok(Some(codes))
    }

    /// The address for the authenticator's QR code; `None` until the password
    /// was checked in this process.
    ///
    /// # Errors
    ///
    /// When the file cannot be read.
    pub fn provisioning_uri(&self) -> Result<Option<String>> {
        let (Some(secret), Some(profile)) = (self.opened_secret()?, self.profile()?) else {
            return Ok(None);
        };
        Ok(Some(totp::provisioning_uri(&secret, &profile.email)))
    }

    /// Deletes the account, its backup codes and its tries, and ends every
    /// session by moving the epoch on.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn wipe(&self) -> Result<()> {
        self.write(|db| {
            db.execute_batch(
                "DELETE FROM account WHERE id = 1;
                 DELETE FROM backup_codes;
                 DELETE FROM login_attempts;",
            )?;
            if db.execute(
                "UPDATE account_session SET epoch = epoch + 1 WHERE id = 1",
                [],
            )? == 0
            {
                bind_new_operator(db)?;
            }
            Ok(())
        })?;
        self.keep_opened(None);
        Ok(())
    }

    /// Records that first-run setup is finished.
    ///
    /// # Errors
    ///
    /// [`AccountError::Missing`] when there is no account.
    pub fn finish_setup(&self) -> Result<()> {
        self.write(|db| {
            match db.execute("UPDATE account SET setup_finished = 1 WHERE id = 1", [])? {
                0 => Err(AccountError::Missing),
                _ => Ok(()),
            }
        })
    }

    /// Records whether the vault was open when the account was made. Only the
    /// first answer is kept.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn record_vault_presecured(&self, presecured: bool) -> Result<()> {
        self.write(|db| {
            db.execute(
                "UPDATE account SET setup_vault_presecured = ?1
                 WHERE id = 1 AND setup_vault_presecured IS NULL",
                [i64::from(presecured)],
            )?;
            Ok(())
        })
    }

    fn keep_opened(&self, opened: Option<Opened>) {
        *self
            .authenticator
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = opened;
    }

    /// The secret in memory, if it is still the account's.
    fn opened_secret(&self) -> Result<Option<String>> {
        let token: Option<Vec<u8>> = self
            .connect()?
            .query_row(
                "SELECT totp_secret_encrypted FROM account WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let held = self
            .authenticator
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Ok(held
            .as_ref()
            .filter(|opened| token.as_deref() == Some(&opened.token))
            .map(|opened| opened.secret.clone()))
    }
}

/// Whether the workspace at `root` holds the credential vault's master
/// password, as [`vault_password`] reads it. One that cannot be read counts
/// as none, so Setup still asks for it.
#[must_use]
pub fn vault_open(root: &Path) -> bool {
    vault_password(root).is_some()
}

/// The credential vault's master password from the workspace at `root`: the
/// text of a file of the user's own, not a link, without the space around it.
/// `None` when there is none or it cannot be read.
#[must_use]
pub fn vault_password(root: &Path) -> Option<String> {
    kept_vault_password(root).ok().flatten()
}

/// As [`vault_password`], but an error for one that is there and cannot be
/// read, so that nothing is ever written over it.
fn kept_vault_password(root: &Path) -> io::Result<Option<String>> {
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

/// Keeps `password` as the credential vault's master password in the
/// workspace at `root`, in a file of the user's own, unless one is there.
///
/// # Errors
///
/// When the one that is there cannot be read, which leaves it as it is, or
/// this one cannot be written.
pub fn keep_vault_password(root: &Path, password: &str) -> io::Result<VaultPassword> {
    // Two setups at once must not each write their own.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _held = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    if kept_vault_password(root)?.is_some() {
        return Ok(VaultPassword::AlreadyThere);
    }
    if password != password.trim()
        || password.chars().count() < SHORTEST_MASTER_PASSWORD
        || password.len() as u64 > LONGEST_MASTER_PASSWORD
    {
        return Ok(VaultPassword::Unfit);
    }
    write_vault_password(root, password)?;
    if kept_vault_password(root)?.as_deref() != Some(password) {
        return Err(io::Error::other("the vault's password was not kept"));
    }
    Ok(VaultPassword::Kept)
}

fn columns(db: &Connection, table: &str) -> Result<Vec<String>> {
    Ok(db
        .prepare("SELECT name FROM pragma_table_info(?1)")?
        .query_map([table], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn operators(db: &Connection) -> Result<i64> {
    Ok(db.query_row("SELECT COUNT(*) FROM account", [], |row| row.get(0))?)
}

fn exists(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS (SELECT 1 FROM account WHERE id = 1)",
        [],
        |row| row.get(0),
    )?)
}

fn binding(db: &Connection) -> Result<Option<(String, i64)>> {
    Ok(db
        .query_row(
            "SELECT operator_id, epoch FROM account_session WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

/// A new operator id, on the next epoch where there was one before.
fn bind_new_operator(db: &Connection) -> Result<()> {
    db.execute(
        "INSERT INTO account_session (id, operator_id, epoch) VALUES (1, ?1, 1)
         ON CONFLICT (id) DO UPDATE SET operator_id = excluded.operator_id, epoch = epoch + 1",
        [identity::new_uuid()],
    )?;
    Ok(())
}

fn locked(db: &Connection, now: f64) -> Result<bool> {
    let failures: i64 = db.query_row(
        "SELECT COUNT(*) FROM login_attempts WHERE timestamp > ?1 AND success = 0",
        [now - LOCKOUT_SECONDS],
        |row| row.get(0),
    )?;
    Ok(failures >= MOST_FAILURES)
}

fn record(db: &Connection, now: f64, success: bool) -> Result<()> {
    db.execute(
        "INSERT INTO login_attempts (timestamp, success) VALUES (?1, ?2)",
        params![now, i64::from(success)],
    )?;
    Ok(())
}

/// New backup codes and their hashes: eight upper-case hex digits each.
fn new_backup_codes() -> Result<(Vec<String>, Vec<String>)> {
    let mut codes = Vec::with_capacity(BACKUP_CODES);
    let mut hashes = Vec::with_capacity(BACKUP_CODES);
    for _ in 0..BACKUP_CODES {
        let mut bytes = [0_u8; 4];
        getrandom::fill(&mut bytes).map_err(password::no_randomness)?;
        let code = password::hex(&bytes).to_uppercase();
        hashes.push(password::hash(&code)?);
        codes.push(code);
    }
    Ok((codes, hashes))
}

fn insert_backup_codes(db: &Connection, hashes: &[String]) -> Result<()> {
    for hash in hashes {
        db.execute(
            "INSERT INTO backup_codes (code_hash, used) VALUES (?1, 0)",
            [hash],
        )?;
    }
    Ok(())
}

/// Python's `datetime.now(UTC).isoformat()`.
fn iso_utc(now: f64) -> String {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "microseconds since the epoch fit; a cast from a float saturates"
    )]
    let nanos = (now * 1e6) as i128 * 1000;
    OffsetDateTime::from_unix_timestamp_nanos(nanos)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
        .format(format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:6]+00:00"
        ))
        .unwrap_or_default()
}
