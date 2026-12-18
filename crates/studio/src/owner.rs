//! Owning the Studio FlintTrade installs: its desktop secret, the session it
//! buys, and FlintTrade's two keys.
//!
//! At the pinned commit a Studio install trusts whoever holds its *desktop
//! secret*, a 0600 file under the Studio's home written by the hidden
//! `unsloth studio provision-desktop-auth` command. Unsloth's own desktop app
//! uses it the same way: `POST /api/auth/desktop-login` trades the secret for
//! a short session (an hour), and the session may list, mint and revoke API
//! keys. The desk's runner does exactly that each time Studio comes up:
//!
//! 1. if the secret file is missing, run [`provision_command`] once;
//! 2. read the secret ([`DesktopSecret::from_file`]) and sign in
//!    ([`desktop_login`], [`read_sign_in`]);
//! 3. revoke the keys an earlier run left behind ([`list_keys`],
//!    [`stale_keys`], [`revoke_key`]): FlintTrade never writes a key down,
//!    so a key from an earlier run is one nobody can use any more;
//! 4. mint the Assistant's and the engine's keys ([`create_key`],
//!    [`read_created_key`]), each lasting [`KEY_DAYS`] day, and drop the
//!    session.
//!
//! Every secret here (the desktop secret, the session, a minted key) never
//! prints: `Debug` hides it, nothing serialises it back, and its text is
//! overwritten when dropped. On an install with several accounts the secret
//! proves only that FlintTrade owns the Studio, not who uses it, and Studio
//! answers [`SignIn::AccountsInUse`]; the desk then says so and mints nothing.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::client::{AnswerError, Request, Route, read};
use crate::install::System;
use crate::key::{Access, ApiKey, KeyRefused};
use crate::launch::{LaunchCommand, StudioAddress, unsloth_command};

/// The desktop secret's file name, under `<home>/auth/`.
pub const SECRET_FILE: &str = ".desktop_secret";

/// What every desktop secret starts with.
pub const SECRET_PREFIX: &str = "desktop-";

/// How many days a minted key lasts. The runner mints new keys each time
/// Studio comes up, and again when Studio answers 401 to one.
pub const KEY_DAYS: u32 = 1;

/// Where the Studio in `home` keeps its desktop secret.
#[must_use]
pub fn secret_path(home: &Path) -> PathBuf {
    home.join("auth").join(SECRET_FILE)
}

/// The command that writes a fresh desktop secret for the Studio in `home`
/// (Studio's hidden `provision-desktop-auth`). It replaces any secret
/// written before, so the runner runs it only when the file is missing.
#[must_use]
pub fn provision_command(home: &Path, system: System) -> LaunchCommand {
    unsloth_command(home, system, &["studio", "provision-desktop-auth"])
}

fn wipe(text: &mut String) {
    let mut bytes = std::mem::take(text).into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

fn url_safe(text: &str) -> bool {
    text.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Why a desktop secret's file was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretRefused {
    /// Not `desktop-` and 64 URL-safe characters, the one shape Studio
    /// mints.
    NotADesktopSecret,
}

/// The Studio's desktop secret, as its file holds it.
pub struct DesktopSecret {
    text: String,
}

impl DesktopSecret {
    /// Takes the secret file's text: `desktop-` and 64 URL-safe characters,
    /// with the one line ending Studio writes.
    ///
    /// # Errors
    ///
    /// [`SecretRefused::NotADesktopSecret`] for anything else. The text is
    /// wiped either way.
    pub fn from_file(mut text: String) -> Result<Self, SecretRefused> {
        let body = text
            .strip_suffix("\r\n")
            .or_else(|| text.strip_suffix('\n'))
            .unwrap_or(&text);
        let ok = body
            .strip_prefix(SECRET_PREFIX)
            .is_some_and(|rest| rest.len() == 64 && url_safe(rest));
        if !ok {
            wipe(&mut text);
            return Err(SecretRefused::NotADesktopSecret);
        }
        let end = body.len();
        text.truncate(end);
        Ok(Self { text })
    }
}

impl fmt::Debug for DesktopSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DesktopSecret(..)")
    }
}

impl Drop for DesktopSecret {
    fn drop(&mut self) {
        wipe(&mut self.text);
    }
}

/// A Studio session bought with the desktop secret. It lasts an hour, and
/// the runner keeps it only while it mints keys.
pub struct Session {
    access: String,
}

impl Session {
    fn bearer(&self) -> String {
        format!("Bearer {}", self.access)
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Session(..)")
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        wipe(&mut self.access);
    }
}

/// What the desktop sign-in gave.
#[derive(Debug)]
pub enum SignIn {
    /// A session for the owner's account.
    Signed(Session),
    /// The install has several accounts: the secret proves FlintTrade owns
    /// the Studio, not who is using it, so Studio gives no session.
    AccountsInUse,
}

/// The desktop sign-in's answer, as Studio sends it.
#[derive(Deserialize)]
struct TokenAnswer {
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    token_type: Option<String>,
    #[serde(default)]
    login_required: bool,
}

impl Drop for TokenAnswer {
    fn drop(&mut self) {
        if let Some(token) = self.access_token.as_mut() {
            wipe(token);
        }
    }
}

#[derive(Serialize)]
struct SecretBody<'a> {
    secret: &'a str,
}

#[derive(Serialize)]
struct CreateBody {
    name: &'static str,
    expires_in_days: u32,
}

fn request(
    address: StudioAddress,
    route: Route,
    path: String,
    bearer: Option<String>,
    body: Option<Vec<u8>>,
) -> Request {
    let mut headers = vec![("Accept", "application/json".to_owned())];
    if let Some(bearer) = bearer {
        headers.push(("Authorization", bearer));
    }
    if body.is_some() {
        headers.push(("Content-Type", "application/json".to_owned()));
    }
    Request {
        route,
        method: route.method(),
        url: format!("{}{}", address.base_url(), path),
        headers,
        body,
    }
}

/// `POST /api/auth/desktop-login` with the secret. The body holds the
/// secret: send it and drop it.
#[must_use]
pub fn desktop_login(address: StudioAddress, secret: &DesktopSecret) -> Request {
    let body = serde_json::to_vec(&SecretBody {
        secret: &secret.text,
    })
    .unwrap_or_default();
    request(
        address,
        Route::DesktopLogin,
        Route::DesktopLogin.path().to_owned(),
        None,
        Some(body),
    )
}

/// Reads the desktop sign-in's answer.
///
/// # Errors
///
/// [`AnswerError::Unauthorized`] for a secret Studio does not hold (after
/// another program wrote a new one); [`AnswerError::Refused`] with 429 when
/// Studio is slowing sign-ins down; [`AnswerError::Unreadable`] for an
/// answer with neither a bearer session nor the several-accounts mark.
pub fn read_sign_in(status: u16, body: &[u8]) -> Result<SignIn, AnswerError> {
    let mut answer: TokenAnswer = read(status, body)?;
    if answer.login_required {
        return Ok(SignIn::AccountsInUse);
    }
    let bearer = answer
        .token_type
        .as_deref()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("bearer"));
    match answer.access_token.take() {
        Some(access) if bearer && !access.is_empty() && url_safe_token(&access) => {
            Ok(SignIn::Signed(Session { access }))
        }
        Some(mut access) => {
            wipe(&mut access);
            Err(AnswerError::Unreadable("not a bearer session".to_owned()))
        }
        None => Err(AnswerError::Unreadable("no session".to_owned())),
    }
}

/// A session is a JWT: URL-safe base64 parts joined by dots. Anything else
/// could not go in a header safely.
fn url_safe_token(text: &str) -> bool {
    text.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// One key in Studio's list. The list never holds a key's text.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct KeyInfo {
    /// Studio's id for the key.
    pub id: i64,
    /// The name it was minted under.
    pub name: String,
    /// Its first eight characters after `sk-unsloth-`, for display.
    pub key_prefix: String,
    /// When it was minted.
    pub created_at: String,
    /// When it was last used.
    #[serde(default)]
    pub last_used_at: Option<String>,
    /// When it stops working.
    #[serde(default)]
    pub expires_at: Option<String>,
    /// Whether it still works.
    pub is_active: bool,
}

/// `GET /api/auth/api-keys`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct KeyList {
    /// The keys, revoked ones included.
    pub api_keys: Vec<KeyInfo>,
}

/// `GET /api/auth/api-keys`.
#[must_use]
pub fn list_keys(address: StudioAddress, session: &Session) -> Request {
    request(
        address,
        Route::ApiKeys,
        Route::ApiKeys.path().to_owned(),
        Some(session.bearer()),
        None,
    )
}

/// The ids of active keys under FlintTrade's two names: left by an earlier
/// run, so nobody holds their text any more. Keys under other names are the
/// owner's own and are never touched.
#[must_use]
pub fn stale_keys(list: &KeyList) -> Vec<i64> {
    let ours = [Access::Inference.key_name(), Access::Full.key_name()];
    list.api_keys
        .iter()
        .filter(|key| key.is_active && ours.contains(&key.name.as_str()))
        .map(|key| key.id)
        .collect()
}

/// `DELETE /api/auth/api-keys/{id}`, for an id [`stale_keys`] gave.
#[must_use]
pub fn revoke_key(address: StudioAddress, session: &Session, id: i64) -> Request {
    request(
        address,
        Route::RevokeApiKey,
        format!("{}/{id}", Route::RevokeApiKey.path()),
        Some(session.bearer()),
        None,
    )
}

/// `DELETE /api/auth/api-keys/{id}`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Revoked {
    /// Studio's words.
    pub detail: String,
}

/// `POST /api/auth/api-keys` for the key with role `access`, under its
/// name, lasting [`KEY_DAYS`].
#[must_use]
pub fn create_key(address: StudioAddress, session: &Session, access: Access) -> Request {
    let body = serde_json::to_vec(&CreateBody {
        name: access.key_name(),
        expires_in_days: KEY_DAYS,
    })
    .unwrap_or_default();
    request(
        address,
        Route::CreateApiKey,
        Route::CreateApiKey.path().to_owned(),
        Some(session.bearer()),
        Some(body),
    )
}

#[derive(Deserialize)]
struct CreatedAnswer {
    key: String,
    api_key: KeyInfo,
}

impl Drop for CreatedAnswer {
    fn drop(&mut self) {
        wipe(&mut self.key);
    }
}

/// Why a minted key's answer was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MintFailed {
    /// Studio refused or failed.
    Answer(AnswerError),
    /// Studio minted it under another name than the one asked for.
    WrongName(String),
    /// The text is not a Studio key.
    NotAKey(KeyRefused),
}

/// Reads `POST /api/auth/api-keys`'s answer as the key with role `access`.
///
/// # Errors
///
/// [`MintFailed`] when Studio refused, or answered with something that is
/// not the key asked for.
pub fn read_created_key(
    status: u16,
    body: &[u8],
    access: Access,
) -> Result<(ApiKey, KeyInfo), MintFailed> {
    let mut answer: CreatedAnswer = read(status, body).map_err(MintFailed::Answer)?;
    if answer.api_key.name != access.key_name() {
        return Err(MintFailed::WrongName(answer.api_key.name.clone()));
    }
    let text = std::mem::take(&mut answer.key);
    let key = ApiKey::new(text, access).map_err(MintFailed::NotAKey)?;
    Ok((key, answer.api_key.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret_text() -> String {
        format!("{SECRET_PREFIX}{}\n", "A".repeat(32) + &"b_-9".repeat(8))
    }

    #[test]
    fn only_studios_secret_shape_is_taken() {
        let secret = DesktopSecret::from_file(secret_text()).unwrap();
        assert_eq!(format!("{secret:?}"), "DesktopSecret(..)");
        assert!(DesktopSecret::from_file(secret_text().replace('\n', "\r\n")).is_ok());
        for bad in [
            String::new(),
            "desktop-short\n".to_owned(),
            secret_text().replacen("desktop-", "laptop-", 1),
            secret_text().replacen('A', "+", 1),
            secret_text() + "x",
        ] {
            assert_eq!(
                DesktopSecret::from_file(bad).unwrap_err(),
                SecretRefused::NotADesktopSecret
            );
        }
    }

    #[test]
    fn the_secret_file_and_the_provision_command() {
        let home = Path::new("/w/studio/home");
        assert_eq!(
            secret_path(home),
            Path::new("/w/studio/home/auth/.desktop_secret")
        );
        let command = provision_command(home, System::Linux);
        assert_eq!(command.program, Path::new("/w/studio/home/bin/unsloth"));
        assert_eq!(command.args, ["studio", "provision-desktop-auth"]);
        assert_eq!(
            command.env,
            [("UNSLOTH_STUDIO_HOME", "/w/studio/home".to_owned())]
        );
        let windows = provision_command(home, System::Windows);
        assert_eq!(
            windows.program,
            Path::new("/w/studio/home/unsloth_studio/Scripts/python.exe")
        );
        assert_eq!(windows.args[4..], ["studio", "provision-desktop-auth"]);
        assert_eq!(windows.cwd, home);
    }

    #[test]
    fn only_our_active_keys_are_stale() {
        let key = |id, name: &str, is_active| KeyInfo {
            id,
            name: name.to_owned(),
            key_prefix: "abcdefgh".to_owned(),
            created_at: "2026-12-16T00:00:00+00:00".to_owned(),
            last_used_at: None,
            expires_at: None,
            is_active,
        };
        let list = KeyList {
            api_keys: vec![
                key(1, "flinttrade-assistant", true),
                key(2, "flinttrade-engine", false),
                key(3, "my own key", true),
                key(4, "flinttrade-engine", true),
            ],
        };
        assert_eq!(stale_keys(&list), [1, 4]);
    }
}
