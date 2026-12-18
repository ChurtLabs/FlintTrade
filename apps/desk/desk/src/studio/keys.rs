//! Signing in to Studio as its owner and minting the desk's two keys.
//!
//! Each time Studio comes up the desk reads Studio's desktop secret from
//! the Studio home under the workspace (asking Studio to write one first if
//! it is missing), trades it for a session, revokes the keys an earlier run
//! left under FlintTrade's two names, mints the Assistant's key and the
//! engine's key, and drops the session. The keys are held in memory only:
//! never written to a file, a setting or a log. A Studio with several
//! accounts gives no session, and the desk then mints nothing.

use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use flinttrade_studio::client::{AnswerError, Request, Route, read};
use flinttrade_studio::key::{Access, ApiKey};
use flinttrade_studio::launch::StudioAddress;
use flinttrade_studio::owner::{
    self, DesktopSecret, KeyList, MintFailed, SignIn, create_key, desktop_login, list_keys,
    read_created_key, read_sign_in, revoke_key, stale_keys,
};
use flinttrade_view::studio::KeyFault;
use zeroize::Zeroizing;

use super::process::open_log;
use crate::engine::http::{self, Failure, Limits};

/// The desk's two keys to Studio.
pub struct Minted {
    /// The Assistant's key: chat and reading only.
    pub assistant: ApiKey,
    /// The engine's key: loading models and training too.
    pub engine: ApiKey,
}

impl std::fmt::Debug for Minted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Minted(..)")
    }
}

impl Minted {
    /// The key for `access`.
    pub const fn key(&self, access: Access) -> &ApiKey {
        match access {
            Access::Inference => &self.assistant,
            Access::Full => &self.engine,
        }
    }
}

/// How the sign-in ended without keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoKeys {
    /// Studio has several accounts: nothing was minted.
    AccountsInUse,
    /// The sign-in or a mint failed.
    Failed(KeyFault),
}

/// Sends a request to Studio and returns the status and body.
pub trait Transport {
    /// Sends `request` once.
    ///
    /// # Errors
    ///
    /// The transport's [`Failure`].
    fn send(&mut self, request: Request) -> Result<(u16, Zeroizing<Vec<u8>>), Failure>;
}

/// Studio on this computer, through the desk's loopback transport.
pub struct Loopback(pub StudioAddress);

/// The desktop sign-in hashes the secret slowly on Studio's side.
const SIGN_IN_LIMITS: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(30),
    body: 64 << 10,
};

const KEY_LIMITS: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(10),
    body: 1 << 20,
};

impl Transport for Loopback {
    fn send(&mut self, request: Request) -> Result<(u16, Zeroizing<Vec<u8>>), Failure> {
        let limits = if request.route == Route::DesktopLogin {
            SIGN_IN_LIMITS
        } else {
            KEY_LIMITS
        };
        http::send_studio(self.0, request, limits).map(|r| (r.status, r.body))
    }
}

/// Asks the Studio in a home to write its desktop secret.
pub trait Provision {
    /// Runs Studio's own command that writes the secret, and waits.
    ///
    /// # Errors
    ///
    /// When it could not run or did not succeed.
    fn provision(&mut self, home: &Path) -> Result<(), ()>;
}

/// Runs `unsloth studio provision-desktop-auth`, output to Studio's log.
pub struct ProvisionProcess {
    /// Studio's log.
    pub log: std::path::PathBuf,
}

impl Provision for ProvisionProcess {
    fn provision(&mut self, home: &Path) -> Result<(), ()> {
        let command = owner::provision_command(home, super::install::this_system());
        let out = open_log(&self.log).map_err(drop)?;
        let err = out.try_clone().map_err(drop)?;
        let status = Command::new(&command.program)
            .args(&command.args)
            .envs(command.env.iter().map(|(k, v)| (*k, v.as_str())))
            .current_dir(&command.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .status()
            .map_err(drop)?;
        if status.success() { Ok(()) } else { Err(()) }
    }
}

/// The longest secret file read: Studio writes 73 bytes.
const SECRET_FILE_LIMIT: u64 = 4096;

fn read_secret(home: &Path) -> Result<DesktopSecret, NoKeys> {
    let path = owner::secret_path(home);
    let mut text = String::new();
    let read = std::fs::File::open(&path)
        .and_then(|file| file.take(SECRET_FILE_LIMIT).read_to_string(&mut text));
    if read.is_err() {
        let mut bytes = std::mem::take(&mut text).into_bytes();
        bytes.fill(0);
        std::hint::black_box(&bytes);
        return Err(NoKeys::Failed(KeyFault::NoSecret));
    }
    DesktopSecret::from_file(text).map_err(|_| NoKeys::Failed(KeyFault::BadSecret))
}

fn unreachable(_: Failure) -> NoKeys {
    NoKeys::Failed(KeyFault::Unreachable)
}

fn sign_in_fault(error: &AnswerError) -> KeyFault {
    match error {
        AnswerError::Unauthorized | AnswerError::Forbidden => KeyFault::Refused,
        AnswerError::Refused { status: 429, .. } => KeyFault::TooMany,
        AnswerError::Unreadable(_) => KeyFault::Unreadable,
        AnswerError::Failed { .. } => KeyFault::Unreachable,
        AnswerError::Refused { .. } | AnswerError::NotFound(_) => KeyFault::Refused,
    }
}

fn mint_fault(error: &AnswerError) -> KeyFault {
    match error {
        AnswerError::Unreadable(_) => KeyFault::Unreadable,
        AnswerError::Refused { status: 429, .. } => KeyFault::TooMany,
        _ => KeyFault::MintRefused,
    }
}

/// Signs in to the Studio in `home` and mints the desk's keys. Blocks; run
/// it on the background executor. The secret is read from `home` only.
///
/// # Errors
///
/// [`NoKeys`] with why nothing was minted.
pub fn mint(
    home: &Path,
    address: StudioAddress,
    transport: &mut dyn Transport,
    provision: &mut dyn Provision,
) -> Result<Minted, NoKeys> {
    if !owner::secret_path(home).exists() && provision.provision(home).is_err() {
        return Err(NoKeys::Failed(KeyFault::NoSecret));
    }
    let secret = read_secret(home)?;
    let (status, body) = transport
        .send(desktop_login(address, &secret))
        .map_err(unreachable)?;
    drop(secret);
    let session = match read_sign_in(status, &body) {
        Ok(SignIn::Signed(session)) => session,
        Ok(SignIn::AccountsInUse) => return Err(NoKeys::AccountsInUse),
        Err(error) => return Err(NoKeys::Failed(sign_in_fault(&error))),
    };
    drop(body);

    let (status, body) = transport
        .send(list_keys(address, &session))
        .map_err(unreachable)?;
    let list: KeyList = read(status, &body).map_err(|e| NoKeys::Failed(mint_fault(&e)))?;
    for id in stale_keys(&list) {
        // A key that cannot be revoked lapses within a day by itself.
        let _ = transport.send(revoke_key(address, &session, id));
    }

    let mut one = |access: Access| -> Result<ApiKey, NoKeys> {
        let (status, body) = transport
            .send(create_key(address, &session, access))
            .map_err(unreachable)?;
        read_created_key(status, &body, access)
            .map(|(key, _)| key)
            .map_err(|failed| match failed {
                MintFailed::Answer(error) => NoKeys::Failed(mint_fault(&error)),
                MintFailed::WrongName(_) | MintFailed::NotAKey(_) => {
                    NoKeys::Failed(KeyFault::Unreadable)
                }
            })
    };
    let assistant = one(Access::Inference)?;
    let engine = one(Access::Full)?;
    drop(session);
    Ok(Minted { assistant, engine })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_studio::client::Method;

    macro_rules! fixture {
        ($name:literal) => {
            include_bytes!(concat!(
                "../../../../../crates/studio/tests/fixtures/",
                $name
            ))
            .as_slice()
        };
    }

    const SECRET: &str =
        "desktop-Zx_9-Zx_9-Zx_9-Zx_9-Zx_9-Zx_9-Zx_9-Zx_9-Zx_9-Zx_9-Zx_9-Zx_9-abcd\n";

    fn created(name: &str, key: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "key": key,
            "api_key": {
                "id": 10, "name": name, "key_prefix": "fixturek",
                "created_at": "2026-12-16T04:30:00+00:00", "last_used_at": null,
                "expires_at": "2026-12-17T04:30:00+00:00", "is_active": true
            }
        }))
        .expect("json")
    }

    /// Answers each route from a script and records what was asked.
    struct Fake {
        login: (u16, Vec<u8>),
        down_after: Option<usize>,
        sent: Vec<(Route, Method, String, bool)>,
    }

    impl Fake {
        fn signed() -> Self {
            Self {
                login: (200, fixture!("desktop_login.json").to_vec()),
                down_after: None,
                sent: Vec::new(),
            }
        }
    }

    impl Transport for Fake {
        fn send(&mut self, request: Request) -> Result<(u16, Zeroizing<Vec<u8>>), Failure> {
            if self.down_after.is_some_and(|n| self.sent.len() >= n) {
                return Err(Failure::NotRunning);
            }
            let bearer = request
                .headers
                .iter()
                .any(|(name, _)| *name == "Authorization");
            let path = request
                .url
                .trim_start_matches("http://127.0.0.1:5120")
                .to_owned();
            self.sent
                .push((request.route, request.method, path, bearer));
            let (status, body) = match request.route {
                Route::DesktopLogin => self.login.clone(),
                Route::ApiKeys => (200, fixture!("api_keys.json").to_vec()),
                Route::RevokeApiKey => (200, fixture!("api_key_revoked.json").to_vec()),
                Route::CreateApiKey => {
                    let sent: serde_json::Value =
                        serde_json::from_slice(request.body.as_deref().unwrap_or_default())
                            .expect("body");
                    let name = sent["name"].as_str().unwrap_or_default().to_owned();
                    let key = if name == "flinttrade-assistant" {
                        "sk-unsloth-assistant01"
                    } else {
                        "sk-unsloth-engine01"
                    };
                    (200, created(&name, key))
                }
                _ => (404, b"{}".to_vec()),
            };
            Ok((status, Zeroizing::new(body)))
        }
    }

    struct Provisioner {
        writes: Option<&'static str>,
        ran: bool,
    }

    impl Provision for Provisioner {
        fn provision(&mut self, home: &Path) -> Result<(), ()> {
            self.ran = true;
            let Some(text) = self.writes else {
                return Err(());
            };
            let path = owner::secret_path(home);
            std::fs::create_dir_all(path.parent().ok_or(())?).map_err(drop)?;
            std::fs::write(path, text).map_err(drop)
        }
    }

    fn home(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flinttrade-studio-keys-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn address() -> StudioAddress {
        StudioAddress::local(5120).expect("address")
    }

    #[test]
    fn a_missing_secret_is_provisioned_then_both_keys_minted_and_stale_ones_revoked() {
        let home = home("fresh");
        let mut fake = Fake::signed();
        let mut provisioner = Provisioner {
            writes: Some(SECRET),
            ran: false,
        };
        let minted = mint(&home, address(), &mut fake, &mut provisioner).expect("minted");
        assert!(provisioner.ran);
        assert_eq!(minted.key(Access::Inference).access(), Access::Inference);
        assert_eq!(minted.key(Access::Full).access(), Access::Full);
        assert_eq!(format!("{minted:?}"), "Minted(..)");
        let routes: Vec<_> = fake.sent.iter().map(|s| (s.0, s.2.as_str(), s.3)).collect();
        assert_eq!(
            routes,
            [
                (Route::DesktopLogin, "/api/auth/desktop-login", false),
                (Route::ApiKeys, "/api/auth/api-keys", true),
                // Only FlintTrade's own active keys: 7 and 8, never 3 or 5.
                (Route::RevokeApiKey, "/api/auth/api-keys/7", true),
                (Route::RevokeApiKey, "/api/auth/api-keys/8", true),
                (Route::CreateApiKey, "/api/auth/api-keys", true),
                (Route::CreateApiKey, "/api/auth/api-keys", true),
            ]
        );
        assert_eq!(fake.sent[2].1, Method::Delete);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_secret_already_there_is_not_replaced() {
        let home = home("kept");
        let path = owner::secret_path(&home);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(&path, SECRET).expect("write");
        let mut provisioner = Provisioner {
            writes: None,
            ran: false,
        };
        assert!(mint(&home, address(), &mut Fake::signed(), &mut provisioner).is_ok());
        assert!(!provisioner.ran);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn several_accounts_mint_nothing() {
        let home = home("accounts");
        let mut fake = Fake::signed();
        fake.login = (200, fixture!("desktop_login_accounts.json").to_vec());
        let mut provisioner = Provisioner {
            writes: Some(SECRET),
            ran: false,
        };
        let outcome = mint(&home, address(), &mut fake, &mut provisioner).unwrap_err();
        assert_eq!(outcome, NoKeys::AccountsInUse);
        assert_eq!(fake.sent.len(), 1);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A case's name, its secret file, the sign-in's answer, the step that
    /// breaks (if any) and the fault the desk shows.
    type Case = (
        &'static str,
        Option<&'static str>,
        (u16, Vec<u8>),
        Option<usize>,
        KeyFault,
    );

    #[test]
    fn failures_say_why() {
        let cases: [Case; 6] = [
            ("noprov", None, (200, Vec::new()), None, KeyFault::NoSecret),
            (
                "bad",
                Some("laptop-nope\n"),
                (200, Vec::new()),
                None,
                KeyFault::BadSecret,
            ),
            (
                "refused",
                Some(SECRET),
                (401, fixture!("error_unauthorized.json").to_vec()),
                None,
                KeyFault::Refused,
            ),
            (
                "slow",
                Some(SECRET),
                (429, br#"{"detail":"Too many"}"#.to_vec()),
                None,
                KeyFault::TooMany,
            ),
            (
                "down",
                Some(SECRET),
                (200, Vec::new()),
                Some(0),
                KeyFault::Unreachable,
            ),
            (
                "midway",
                Some(SECRET),
                (200, fixture!("desktop_login.json").to_vec()),
                Some(4),
                KeyFault::Unreachable,
            ),
        ];
        for (tag, writes, login, down_after, fault) in cases {
            let home = home(tag);
            let mut fake = Fake {
                login,
                down_after,
                sent: Vec::new(),
            };
            let mut provisioner = Provisioner { writes, ran: false };
            assert_eq!(
                mint(&home, address(), &mut fake, &mut provisioner).unwrap_err(),
                NoKeys::Failed(fault),
                "{tag}"
            );
            let _ = std::fs::remove_dir_all(&home);
        }
    }
}
