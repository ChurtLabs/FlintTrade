//! Going to Live and back to Practice: the four requests a person's step
//! takes, and what each refusal means.
//!
//! The mode is the session's own signed claim, so a step ends the session it
//! was asked with and answers with a new one ([`Client::go_live`],
//! [`Client::go_practice`]). When the answer is lost the old session may be
//! gone already: [`StepError::Lost`], and the person signs in again, in
//! Practice. A new password ends every session the same way
//! ([`Client::change_password`]). Live needs the account's PIN and a confirmed authenticator
//! ([`Client::new_authenticator`], [`Client::confirm_authenticator`]).
//!
//! No password, PIN or code is kept: each body is built in a buffer wiped
//! when dropped.

use flinttrade_core::risk_notice::DATE;
use flinttrade_view::engine::{Refusal, route};
use serde::Deserialize;
use zeroize::Zeroizing;

use super::client::{Client, Session, session_of};
use super::http::{self, Failure, Method, Request, Response};

/// Why a step was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepError {
    /// Nothing answered, so nothing changed.
    NotRunning,
    /// The session is over: sign in again.
    SessionEnded,
    /// The answer was lost, so the old session may be over: sign in again.
    Lost,
    /// The PIN, password or code is wrong.
    Wrong,
    /// The account has no PIN.
    NoPin,
    /// The account has no confirmed authenticator.
    NoAuthenticator,
    /// The engine started again since the password was typed, so it no
    /// longer holds the new authenticator: make another.
    AskPassword,
    /// The account is locked after too many wrong tries.
    Locked,
    /// Too many tries in a minute.
    TooManyTries,
    /// Refused for another reason, in the engine's words when it gave them.
    Refused(Option<String>),
}

/// A new authenticator, waiting for its first code. Shown once and wiped
/// when dropped; its `Debug` leaves the secret out.
pub struct NewAuthenticator {
    /// The secret, as an authenticator app takes it when typed.
    pub key: Zeroizing<String>,
    /// Codes that work once each when the app is lost.
    pub backup_codes: Vec<Zeroizing<String>>,
}

impl std::fmt::Debug for NewAuthenticator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewAuthenticator").finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct Made {
    data: MadeData,
}

#[derive(Deserialize)]
struct MadeData {
    totp_uri: Option<Wiped>,
    #[serde(default)]
    backup_codes: Vec<Wiped>,
}

/// Text wiped when dropped.
#[derive(Deserialize)]
#[serde(from = "String")]
struct Wiped(Zeroizing<String>);

impl From<String> for Wiped {
    fn from(text: String) -> Self {
        Self(Zeroizing::new(text))
    }
}

/// The secret in an `otpauth://` address.
fn key_in(uri: &str) -> Option<Zeroizing<String>> {
    let (_, query) = uri.split_once('?')?;
    let key = query
        .split('&')
        .find_map(|part| part.strip_prefix("secret="))?;
    let plain = !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric());
    plain.then(|| Zeroizing::new(key.to_owned()))
}

/// The engine words that mean what was typed is wrong. Any other 401 is a
/// session that is over; neither carries a code.
const WRONG: [&str; 3] = ["Invalid PIN.", "Invalid password.", "Invalid TOTP code."];

/// What a refusal means.
fn refusal(answer: &Response) -> StepError {
    let refusal = serde_json::from_slice::<Refusal>(&answer.body).ok();
    let code = refusal.as_ref().and_then(|r| r.code.as_deref());
    let message = refusal.as_ref().and_then(|r| r.message.as_deref());
    match (answer.status, code) {
        (401, _) if message.is_some_and(|m| WRONG.contains(&m)) => StepError::Wrong,
        (401, _) => StepError::SessionEnded,
        (403, Some("totp_required")) => StepError::NoAuthenticator,
        (409, Some("pin_not_set")) => StepError::NoPin,
        (409, Some("password_required")) => StepError::AskPassword,
        (423, _) => StepError::Locked,
        (429, _) => StepError::TooManyTries,
        // The engine's own answer to a step it did not make.
        (400..=499 | 503, _) if refusal.is_some() => StepError::Refused(message.map(str::to_owned)),
        _ => StepError::Lost,
    }
}

impl Client {
    /// Goes to Live with the account's `pin`. The answer is the session to
    /// use from now; `session` is over. `signed` goes with accepting the risk
    /// notice as this desk shows it: whether the person says they signed
    /// their broker's undertaking.
    ///
    /// # Errors
    ///
    /// Why not.
    pub fn go_live(
        &self,
        session: &Session,
        pin: &[u8],
        signed: Option<bool>,
    ) -> Result<Session, StepError> {
        let mut body = one(b"pin", pin);
        if let Some(signed) = signed {
            let accepts = format!(",\"risk_notice\":\"{DATE}\",\"undertaking_signed\":{signed}}}");
            let mut whole = Zeroizing::new(Vec::with_capacity(body.len() + accepts.len()));
            whole.extend_from_slice(&body[..body.len() - 1]);
            whole.extend_from_slice(accepts.as_bytes());
            body = whole;
        }
        self.new_session(session, route::GO_LIVE, &body)
    }

    /// Goes back to Practice, as [`Self::go_live`] goes to Live.
    ///
    /// # Errors
    ///
    /// Why not.
    pub fn go_practice(&self, session: &Session) -> Result<Session, StepError> {
        self.new_session(session, route::GO_PRACTICE, &one(b"mode", b"practice"))
    }

    /// Changes the account's `password` to `new`, with the `code` of an
    /// authenticator in use. Every session ends; the answer is the one to
    /// use from now, in the same mode.
    ///
    /// # Errors
    ///
    /// Why not.
    pub fn change_password(
        &self,
        session: &Session,
        password: &[u8],
        code: &[u8],
        new: &[u8],
    ) -> Result<Session, StepError> {
        let body = object(&[
            (b"password", password),
            (b"totp_code", code),
            (b"new_password", new),
        ]);
        self.new_session(session, route::CHANGE_PASSWORD, &body)
    }

    /// Sets the account's PIN to `pin`, with its `password`.
    ///
    /// # Errors
    ///
    /// Why not.
    pub fn set_pin(&self, session: &Session, password: &[u8], pin: &[u8]) -> Result<(), StepError> {
        let body = object(&[(b"password", password), (b"pin", pin)]);
        self.step(session, route::SET_PIN, &body).map(|_| ())
    }

    /// Makes a new authenticator with the account's `password`, and the
    /// `code` of the one in use, if any: that one then stops working.
    ///
    /// # Errors
    ///
    /// Why not.
    pub fn new_authenticator(
        &self,
        session: &Session,
        password: &[u8],
        code: &[u8],
    ) -> Result<NewAuthenticator, StepError> {
        let body = object(&[(b"password", password), (b"totp_code", code)]);
        let answer = self.step(session, route::NEW_AUTHENTICATOR, &body)?;
        // Kept in wiped text from the first read.
        let made: Made = serde_json::from_slice(&answer.body).map_err(|_| StepError::Lost)?;
        let key = made.data.totp_uri.as_ref().and_then(|uri| key_in(&uri.0));
        Ok(NewAuthenticator {
            key: key.ok_or(StepError::Lost)?,
            backup_codes: made.data.backup_codes.into_iter().map(|c| c.0).collect(),
        })
    }

    /// Confirms the new authenticator with a `code` from it.
    ///
    /// # Errors
    ///
    /// Why not.
    pub fn confirm_authenticator(&self, session: &Session, code: &[u8]) -> Result<(), StepError> {
        let body = one(b"totp_code", code);
        self.step(session, route::CONFIRM_AUTHENTICATOR, &body)
            .map(|_| ())
    }

    fn new_session(&self, old: &Session, path: &str, body: &[u8]) -> Result<Session, StepError> {
        let answer = self.step(old, path, body)?;
        let mut session = session_of(&answer).map_err(|_| StepError::Lost)?;
        // The answer leaves the name out.
        session.username = session.username.or_else(|| old.username.clone());
        Ok(session)
    }

    fn step(&self, session: &Session, path: &str, body: &[u8]) -> Result<Response, StepError> {
        let answer = http::send(
            self.address,
            &Request {
                method: Method::Post,
                path,
                bearer: Some(session.bearer.as_str()),
                json: Some(body),
                content_type: None,
                mode: None,
                once: None,
            },
            self.broker_limits(),
        )
        .map_err(|failure| match failure {
            Failure::NotRunning => StepError::NotRunning,
            _ => StepError::Lost,
        })?;
        if answer.status == 200 {
            Ok(answer)
        } else {
            Err(refusal(&answer))
        }
    }
}

/// `{"name": "value"}`.
fn one(name: &[u8], value: &[u8]) -> Zeroizing<Vec<u8>> {
    object(&[(name, value)])
}

/// An object of texts, in a buffer with room for all of it, so that it
/// never moves and leaves a copy. An empty value is left out.
fn object(fields: &[(&[u8], &[u8])]) -> Zeroizing<Vec<u8>> {
    let room: usize = fields
        .iter()
        .map(|(n, v)| 6 * (n.len() + v.len()) + 8)
        .sum();
    let mut body = Zeroizing::new(Vec::with_capacity(room + 2));
    body.push(b'{');
    for (name, value) in fields.iter().filter(|(_, value)| !value.is_empty()) {
        if body.len() > 1 {
            body.push(b',');
        }
        http::json_string(&mut body, name);
        body.push(b':');
        http::json_string(&mut body, value);
    }
    body.push(b'}');
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_is_read_from_the_authenticators_address() {
        let uri = "otpauth://totp/FlintTrade:me?secret=ABCD2345&issuer=FlintTrade";
        assert_eq!(key_in(uri).expect("key").as_str(), "ABCD2345");
        for odd in ["otpauth://totp/x", "otpauth://totp/x?issuer=a", "x?secret="] {
            assert!(key_in(odd).is_none(), "{odd}");
        }
    }
}
