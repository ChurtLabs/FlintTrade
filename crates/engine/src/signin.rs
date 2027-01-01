//! Signing in: the first-run setup, the daily sign-in, the PIN, the
//! authenticator, the mode change and signing out.
//!
//! [`SignIn`] answers the `/v1/auth` routes ([`SignIn::routes`]) with the statuses,
//! messages and fields the Python backend's `auth_routes` gives, on the files
//! it keeps: the account ([`AccountStore`]), the ended sessions and the rate
//! budgets ([`AuthState`]) and the signing secret ([`crate::jwt`]). A session
//! made here is good in the Python and the other way round, so the two can
//! serve different routes of one workspace.
//!
//! Where the Python runs, `setup/vault` belongs to it, because it unlocks the
//! Python process itself ([`SETUP_VAULT_PATH`]). The password reset by email
//! is always the Python's. An account with an authenticator can't reset its password
//! there after signing in here, because the Python never saw the
//! authenticator's secret: it refuses.
//!
//! Stricter than the Python, on purpose:
//!
//! - A mode change that doesn't come from a screen is refused before it
//!   spends any budget ([`screen_switch_refusal`]).
//! - A wrong authenticator or backup code counts towards the lockout, and a
//!   locked account confirms no authenticator.
//! - A session is replaced once: of two requests presenting the same one, the
//!   second is refused.
//! - A new session belongs to the operator who was checked. One who was
//!   replaced in the meantime gets a token that is already void.
//! - A file that can't be read refuses the request with 503.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use flinttrade_core::risk_notice::DATE;
use flinttrade_store::account::{
    NewAccount, SHORTEST_PASSWORD, Standing, VaultPassword, keep_vault_password, vault_open,
};
use flinttrade_store::{AccountError, AccountStore, AuthState, AuthStateError};
use http::{Method, StatusCode};
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use time::macros::format_description;

use crate::http::{Request, Response};
use crate::jwt::{self, JwtVerifier, SecretSource, WorkspaceSecret, unix_now};
use crate::ledger::WorkspaceLedger;
use crate::mode_switch::screen_switch_refusal;
use crate::risk_notice;

/// One route: its method, its path, the name its rate budget is kept under
/// (shared with the Python) and the budget, calls in seconds.
struct Route {
    method: Method,
    path: &'static str,
    budget: &'static str,
    most: u32,
    window: u32,
    act: fn(&SignIn, &Request, f64) -> Answer,
}

/// The route that keeps the vault's password during setup.
pub const SETUP_VAULT_PATH: &str = "/v1/auth/setup/vault";

const SHORT_PASSWORD: &str = "The new password needs at least 8 characters.";
const MINUTE: u32 = 60;
const HOUR: u32 = 3600;

macro_rules! routes {
    ($($method:ident $path:tt $budget:literal $most:literal per $window:ident => $act:ident;)*) => {
        const ROUTES: &[Route] = &[$(Route {
            method: Method::$method,
            path: $path,
            budget: $budget,
            most: $most,
            window: $window,
            act: SignIn::$act,
        }),*];
    };
}

routes! {
    GET "/v1/auth/status" "auth_status" 30 per MINUTE => status;
    POST "/v1/auth/setup" "auth_setup" 3 per MINUTE => setup;
    POST "/v1/auth/setup/resume" "auth_setup_resume" 5 per MINUTE => resume_setup;
    POST SETUP_VAULT_PATH "auth_setup_vault" 5 per MINUTE => keep_vault;
    POST "/v1/auth/setup/complete" "auth_setup_complete" 10 per MINUTE => complete_setup;
    POST "/v1/auth/setup/reset" "auth_setup_reset" 3 per HOUR => reset;
    POST "/v1/auth/setup/regenerate-2fa" "auth_setup_regenerate_2fa" 3 per HOUR => replace_authenticator;
    POST "/v1/auth/login" "auth_login" 5 per MINUTE => login;
    POST "/v1/auth/pin" "auth_pin_verify" 10 per MINUTE => unlock;
    POST "/v1/auth/live" "auth_live_confirm" 10 per MINUTE => to_live;
    POST "/v1/auth/pin/set" "auth_pin_set" 5 per MINUTE => set_pin;
    POST "/v1/auth/password" "auth_password" 5 per MINUTE => change_password;
    POST "/v1/auth/totp/enable" "auth_totp_enable" 5 per MINUTE => confirm_authenticator;
    POST "/v1/auth/mode" "auth_mode_switch" 10 per MINUTE => to_practice;
    POST "/v1/auth/logout" "auth_logout" 10 per MINUTE => logout;
}

/// The scopes a session from before scopes has.
const OLD_SCOPES: [&str; 9] = [
    "admin.observability.read",
    "admin.observability.run",
    "admin.audit.read",
    "admin.audit.verify",
    "admin.activity",
    "admin.health.read",
    "admin.errors.read",
    "admin.logs.read.operational",
    "admin.state.read",
];

/// The scopes a new session has besides those.
const MORE_SCOPES: [&str; 6] = [
    "admin.services.read",
    "admin.services.write",
    "admin.accounts.read",
    "admin.accounts.write",
    "admin.backup.read",
    "admin.backup.write",
];

const LOCKED: &str = "Account locked after too many failed attempts. Reset via email.";
const LOCKED_FOR_NOW: &str = "Account locked after too many failed attempts. Try again later.";
const WRONG_CODE: &str = "Invalid TOTP code.";
const WRONG_PASSWORD: &str = "Invalid password.";
const EXPIRED: &str = "Session expired or invalid. Sign in again.";

/// A refusal, or a store that failed.
type Answer = Result<Response, Box<Response>>;
/// A verified session's claims.
pub type Claims = Map<String, Value>;

/// Sessions end at 08:00 IST, 02:30 UTC.
const SESSION_END_UTC: i64 = 2 * 3600 + 30 * 60;
const DAY: i64 = 24 * 3600;
/// One made less than this before the end lasts a day longer.
const NEAR_SESSION_END: i64 = 3600;

/// The sign-in routes on one workspace.
pub struct SignIn {
    root: PathBuf,
    accounts: AccountStore,
    state: AuthState,
    secret: Arc<WorkspaceSecret>,
    verifier: JwtVerifier,
    now: Arc<dyn Fn() -> f64 + Send + Sync>,
    asks_risk_notice: bool,
}

impl fmt::Debug for SignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignIn").finish_non_exhaustive()
    }
}

/// Why the sign-in routes could not start.
#[derive(Debug)]
pub enum SignInError {
    /// The account's file.
    Account(AccountError),
    /// The ended sessions and rate budgets.
    State(AuthStateError),
    /// The signing secret.
    Secret(std::io::Error),
}

impl fmt::Display for SignInError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Account(error) => write!(f, "the account can't be opened: {error}"),
            Self::State(error) => write!(f, "the sign-in state can't be opened: {error}"),
            Self::Secret(error) => write!(f, "the session secret can't be made: {error}"),
        }
    }
}

impl std::error::Error for SignInError {}

impl SignIn {
    /// The routes on the workspace at `root`, making the files it lacks.
    ///
    /// # Errors
    ///
    /// When a file cannot be opened, or needs an offline migration first.
    pub fn open(root: &Path) -> Result<Self, SignInError> {
        Self::with_clock(root, Arc::new(unix_now))
    }

    /// As [`SignIn::open`], reading "now" in Unix seconds from `now`.
    ///
    /// # Errors
    ///
    /// As [`SignIn::open`].
    pub fn with_clock(
        root: &Path,
        now: Arc<dyn Fn() -> f64 + Send + Sync>,
    ) -> Result<Self, SignInError> {
        jwt::ensure_secret(root).map_err(SignInError::Secret)?;
        let secret = Arc::new(WorkspaceSecret::new(root));
        let clock = Arc::clone(&now);
        Ok(Self {
            root: root.to_path_buf(),
            accounts: AccountStore::open(root).map_err(SignInError::Account)?,
            state: AuthState::open(root).map_err(SignInError::State)?,
            verifier: JwtVerifier::with_clock(
                Box::new(Arc::clone(&secret)),
                Box::new(WorkspaceLedger::new(root)),
                Box::new(move || clock()),
            ),
            secret,
            now,
            asks_risk_notice: false,
        })
    }

    /// The same, going Live only once the risk notice was accepted. Beside
    /// Flask its own page asks for that.
    #[must_use]
    pub fn asking_risk_notice(mut self) -> Self {
        self.asks_risk_notice = true;
        self
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn routes(method: &Method, path: &str) -> bool {
        ROUTES
            .iter()
            .any(|route| route.method == *method && route.path == path)
    }

    /// Answers `request`. It blocks: checking a password takes a moment on
    /// purpose.
    #[must_use]
    pub fn handle(&self, request: &Request) -> Response {
        let Some(route) = ROUTES
            .iter()
            .find(|route| route.method == request.method && route.path == request.path)
        else {
            return Response::error(StatusCode::NOT_FOUND, "Not found");
        };
        // The mode changes only from a screen, whatever else is wrong.
        if [crate::mode_switch::MODE_PATH, crate::mode_switch::LIVE_PATH].contains(&route.path)
            && let Some(refused) = screen_switch_refusal(request)
        {
            return refused;
        }
        if request.method == Method::POST
            && !request.body.is_empty()
            && !request
                .header("Content-Type")
                .to_ascii_lowercase()
                .contains("json")
        {
            // A page elsewhere can post a form or plain text without asking.
            return Response::error(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Content-Type must be application/json",
            );
        }
        let now = (self.now)();
        // Budgets that can't be read admit nobody.
        if !self
            .state
            .admit(route.budget, &request.peer, route.most, route.window, now)
            .unwrap_or(false)
        {
            return Response::error(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many requests. Please try again later.",
            );
        }
        (route.act)(self, request, now).unwrap_or_else(|refused| *refused)
    }

    // ---- the routes -----------------------------------------------------

    fn status(&self, _request: &Request, now: f64) -> Answer {
        let standing = self.standing(now)?;
        Ok(success(
            StatusCode::OK,
            json!({
                "is_setup": standing.is_setup,
                "is_locked": standing.is_locked,
                "has_pin": standing.has_pin,
                "totp_enabled": standing.totp_enabled,
                "vault_open": vault_open(&self.root),
                "setup_finished": standing.setup_finished,
                "vault_presecured": standing.vault_presecured,
                "migration_blocked": standing.two_operators.then_some("two_operators"),
            }),
        ))
    }

    fn setup(&self, request: &Request, now: f64) -> Answer {
        let body = request.json_object();
        let username = text(&body, "username").trim().to_owned();
        let email = text(&body, "email").trim().to_owned();
        let password = text(&body, "password");
        let pin = text(&body, "pin");
        if username.is_empty() || email.is_empty() || password.is_empty() {
            return refuse(
                StatusCode::BAD_REQUEST,
                "Required fields: username, email, password.",
            );
        }
        let presecured = vault_open(&self.root);
        let new = NewAccount {
            username: &username,
            email: &email,
            password: &password,
            pin: &pin,
        };
        let backup_codes = match self.accounts.create(new, now) {
            Ok(codes) => codes,
            Err(AccountError::Exists) => {
                return Err(Box::new(Response::coded(
                    StatusCode::CONFLICT,
                    "operator_exists",
                    "Request conflicts with the current state",
                )));
            }
            Err(AccountError::WeakPassword | AccountError::BadPin) => {
                return refuse(StatusCode::BAD_REQUEST, "Invalid request");
            }
            Err(error) => return Err(unavailable(&error)),
        };
        // The account is made and its codes are shown only once, so a note
        // that only counts Setup's steps must not lose them.
        let _ = self.accounts.record_vault_presecured(presecured);
        let expiry = session_end(now);
        let token = self.setup_session(&username, now, expiry)?;
        Ok(success(
            StatusCode::CREATED,
            json!({
                "backup_codes": backup_codes,
                "totp_uri": self.provisioning_uri()?,
                "token": token,
                "mode": "practice",
                "expires_at": iso(expiry),
            }),
        ))
    }

    fn resume_setup(&self, request: &Request, now: f64) -> Answer {
        let standing = self.may_sign_in(now)?;
        if !standing.is_setup {
            return refuse(
                StatusCode::CONFLICT,
                "Create an operator before continuing setup.",
            );
        }
        if standing.setup_finished {
            return refuse(StatusCode::CONFLICT, "Setup is already complete. Sign in.");
        }
        let binding = self.binding()?;
        self.check_password_and_code(request, now)?;
        let username = self.username()?;
        let expiry = request
            .token()
            .and_then(|token| self.verifier.check(&token).ok())
            .filter(is_session)
            .and_then(|claims| expiry(&claims))
            .unwrap_or_else(|| session_end(now));
        let mut claims = new_claims(&username, "practice", now, expiry)?;
        self.mark_setup(&mut claims)?;
        bind(&mut claims, binding);
        Ok(success(
            StatusCode::OK,
            json!({
                "token": self.sign(&claims)?,
                "username": username,
                "expires_at": iso(expiry),
            }),
        ))
    }

    /// Keeps the vault's password for a setup that is not finished. One that
    /// is already there stays, and the answer never carries either.
    fn keep_vault(&self, request: &Request, _now: f64) -> Answer {
        let Some(token) = request.token() else {
            return refuse(StatusCode::UNAUTHORIZED, "A setup session is required.");
        };
        self.check_setup_session(&token)?;
        let password = text(&request.json_object(), "master_password");
        let already = match keep_vault_password(&self.root, &password) {
            Ok(VaultPassword::Kept) => false,
            Ok(VaultPassword::AlreadyThere) => true,
            Ok(VaultPassword::Unfit) => {
                return refuse(
                    StatusCode::BAD_REQUEST,
                    "Enter a master password of at least 8 characters.",
                );
            }
            Err(_) => {
                return refuse(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "The vault could not be opened.",
                );
            }
        };
        Ok(success(
            StatusCode::OK,
            json!({"opened": true, "already_present": already}),
        ))
    }

    fn complete_setup(&self, request: &Request, now: f64) -> Answer {
        let claims = self.session(
            request,
            "Sign in to continue setup.",
            EXPIRED,
            "Sign in to continue setup.",
        )?;
        let owner = self.accounts.profile().map_err(|e| unavailable(&e))?;
        if owner.is_none_or(|owner| claim(&claims, "sub") != owner.username) {
            return refuse(StatusCode::UNAUTHORIZED, EXPIRED);
        }
        if !self.standing(now)?.is_setup {
            return refuse(
                StatusCode::CONFLICT,
                "Create an operator before finishing setup.",
            );
        }
        if !vault_open(&self.root) {
            return refuse(
                StatusCode::CONFLICT,
                "Open the vault before finishing setup.",
            );
        }
        self.accounts.finish_setup().map_err(|e| unavailable(&e))?;
        Ok(success(StatusCode::OK, json!({"setup_finished": true})))
    }

    fn reset(&self, request: &Request, now: f64) -> Answer {
        let password = text(&request.json_object(), "password");
        let enrolled = self.may_recover(request, now, false)?;
        if !password.is_empty() {
            // With an authenticator the password was already checked.
            if !enrolled && !self.password_is_right(&password, now)? {
                return refuse(StatusCode::UNAUTHORIZED, WRONG_PASSWORD);
            }
        } else {
            let Some(token) = request.token() else {
                return refuse(
                    StatusCode::BAD_REQUEST,
                    "Password required to confirm reset.",
                );
            };
            self.check_setup_session(&token)?;
        }
        // Moving the epoch on ends every session, this one too.
        self.accounts.wipe().map_err(|e| unavailable(&e))?;
        Ok(success(StatusCode::OK, json!({})))
    }

    fn replace_authenticator(&self, request: &Request, now: f64) -> Answer {
        let password = text(&request.json_object(), "password");
        // Whoever lost the phone signed in with a backup code and has no
        // other way to a new authenticator than another of them.
        self.may_recover(request, now, true)?;
        if password.is_empty() {
            return refuse(StatusCode::BAD_REQUEST, "Password required to reset 2FA.");
        }
        let Some(codes) = self
            .accounts
            .replace_authenticator(&password, now)
            .map_err(|e| unavailable(&e))?
        else {
            return refuse(StatusCode::UNAUTHORIZED, WRONG_PASSWORD);
        };
        Ok(success(
            StatusCode::OK,
            json!({"totp_uri": self.provisioning_uri()?, "backup_codes": codes}),
        ))
    }

    fn login(&self, request: &Request, now: f64) -> Answer {
        self.may_sign_in(now)?;
        // Read first: an operator replaced while the password is checked
        // leaves this session void.
        let binding = self.binding()?;
        self.check_password_and_code(request, now)?;
        let username = self.username()?;
        let expiry = session_end(now);
        let mut claims = new_claims(&username, "practice", now, expiry)?;
        bind(&mut claims, binding);
        Ok(success(
            StatusCode::OK,
            json!({
                "token": self.sign(&claims)?,
                "username": username,
                "expires_at": iso(expiry),
                "mode": "practice",
            }),
        ))
    }

    /// The PIN gives back the session as it was; it never changes the mode.
    fn unlock(&self, request: &Request, now: f64) -> Answer {
        let claims = self.pin_session(request)?;
        self.check_pin(request, now)?;
        let mode = claim(&claims, "mode").trim().to_lowercase();
        if !["explore", "practice", "live"].contains(&mode.as_str()) {
            return refuse(
                StatusCode::BAD_REQUEST,
                "The current session has no mode to restore.",
            );
        }
        let live = mode == "live";
        if live {
            self.needs_authenticator(now)?;
        }
        self.replace_session(
            &claims,
            &mode,
            live,
            now,
            "Could not revoke previous session token. Try again.",
        )
    }

    fn to_live(&self, request: &Request, now: f64) -> Answer {
        let claims = self.pin_session(request)?;
        self.check_pin(request, now)?;
        self.needs_authenticator(now)?;
        self.needs_risk_notice(request, now)?;
        self.replace_session(
            &claims,
            "live",
            true,
            now,
            "Could not revoke previous session token. Try again.",
        )
    }

    fn to_practice(&self, request: &Request, now: f64) -> Answer {
        let mode = text(&request.json_object(), "mode").trim().to_lowercase();
        if mode != "practice" {
            return refuse(
                StatusCode::BAD_REQUEST,
                "Only a downgrade to practice is allowed here. Switch to Live via POST /v1/auth/live with PIN verification.",
            );
        }
        let claims = self.session(
            request,
            "Authentication required.",
            "Token invalid or expired.",
            "A full login session is required.",
        )?;
        self.replace_session(
            &claims,
            "practice",
            false,
            now,
            "Could not revoke previous session token. Try again. Staying in Live mode for safety.",
        )
    }

    fn set_pin(&self, request: &Request, now: f64) -> Answer {
        self.session(
            request,
            "Setting a PIN requires an active session. Sign in with password and TOTP first.",
            "Session expired. Sign in with password and TOTP, then set the PIN.",
            "Setting a PIN requires a full login session. Sign in with password and TOTP first.",
        )?;
        if self.standing(now)?.is_locked {
            return refuse(StatusCode::LOCKED, LOCKED_FOR_NOW);
        }
        let body = request.json_object();
        let (password, pin) = (text(&body, "password"), text(&body, "pin"));
        if password.is_empty() || pin.is_empty() {
            return refuse(StatusCode::BAD_REQUEST, "password and pin are required.");
        }
        match self.accounts.set_pin(&password, &pin, now) {
            Ok(true) => Ok(success(StatusCode::OK, json!({"has_pin": true}))),
            Ok(false) => refuse(StatusCode::UNAUTHORIZED, WRONG_PASSWORD),
            Err(AccountError::BadPin) => {
                refuse(StatusCode::BAD_REQUEST, "PIN must be exactly 6 digits.")
            }
            Err(error) => Err(unavailable(&error)),
        }
    }

    /// Every session ends with the old password, and the one that asked gets
    /// another in its place, in the same mode.
    fn change_password(&self, request: &Request, now: f64) -> Answer {
        let mut claims = self.session(
            request,
            "Changing the password requires an active session. Sign in first.",
            "Session expired. Sign in, then change the password.",
            "Changing the password requires a full login session.",
        )?;
        let body = request.json_object();
        let (password, new) = (text(&body, "password"), text(&body, "new_password"));
        if password.is_empty() || new.is_empty() {
            return refuse(
                StatusCode::BAD_REQUEST,
                "password and new_password are required.",
            );
        }
        if self.standing(now)?.is_locked {
            return refuse(StatusCode::LOCKED, LOCKED_FOR_NOW);
        }
        // Before a backup code is spent on it.
        if new.chars().count() < SHORTEST_PASSWORD {
            return refuse(StatusCode::BAD_REQUEST, SHORT_PASSWORD);
        }
        // The code of an authenticator in use is asked for too.
        self.may_recover(request, now, true)?;
        match self.accounts.change_password(&password, &new, now) {
            Ok(true) => {}
            Ok(false) => return refuse(StatusCode::UNAUTHORIZED, WRONG_PASSWORD),
            Err(AccountError::WeakPassword) => {
                return refuse(StatusCode::BAD_REQUEST, SHORT_PASSWORD);
            }
            Err(error) => return Err(unavailable(&error)),
        }
        bind(&mut claims, self.binding()?);
        let mode = claim(&claims, "mode").to_owned();
        let live = claims.get("live_mode_unlocked") == Some(&Value::Bool(true));
        self.replace_session(
            &claims,
            &mode,
            live,
            now,
            "The password was changed. Sign in again with the new one.",
        )
    }

    fn confirm_authenticator(&self, request: &Request, now: f64) -> Answer {
        self.session(
            request,
            "Authenticator enrolment requires an active session. Sign in first.",
            "Session expired. Sign in, then enrol the authenticator.",
            "Authenticator enrolment requires a full login session.",
        )?;
        let code = text(&request.json_object(), "totp_code");
        if code.is_empty() {
            return refuse(StatusCode::BAD_REQUEST, "totp_code is required.");
        }
        if self.standing(now)?.is_locked {
            return refuse(StatusCode::LOCKED, LOCKED_FOR_NOW);
        }
        // The secret is in memory only once the password was checked, so
        // after a restart no code can match: say so, and count no failure.
        if self.provisioning_uri()?.is_none() {
            return Err(Box::new(Response::coded(
                StatusCode::CONFLICT,
                "password_required",
                "FlintTrade restarted since you signed in. Sign in again, then confirm the code.",
            )));
        }
        if !self
            .accounts
            .confirm_authenticator(&code, now)
            .map_err(|e| unavailable(&e))?
        {
            self.count_failure(now)?;
            return refuse(StatusCode::UNAUTHORIZED, WRONG_CODE);
        }
        Ok(success(StatusCode::OK, json!({"totp_enabled": true})))
    }

    fn logout(&self, request: &Request, now: f64) -> Answer {
        let Some(token) = only_token(request)? else {
            return refuse(
                StatusCode::UNAUTHORIZED,
                "A full session is required for logout.",
            );
        };
        // Signing out twice is fine, so an ended session still counts.
        let Ok(claims) = self.verifier.check_signed(&token) else {
            return refuse(
                StatusCode::UNAUTHORIZED,
                "Session invalid or expired; logout target unavailable.",
            );
        };
        if !is_session(&claims) {
            return refuse(
                StatusCode::UNAUTHORIZED,
                "A full session is required for logout.",
            );
        }
        self.state
            .end_session(claim(&claims, "jti"), end_of(&claims), now)
            .map_err(|_| {
                Box::new(Response::coded(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "logout_not_confirmed",
                    "Could not revoke session. Logout is not confirmed; retry.",
                ))
            })?;
        Ok(success(StatusCode::OK, json!({"message": "Logged out."})))
    }

    // ---- what the routes share ------------------------------------------

    fn standing(&self, now: f64) -> Result<Standing, Box<Response>> {
        self.accounts.standing(now).map_err(|e| unavailable(&e))
    }

    fn provisioning_uri(&self) -> Result<Option<String>, Box<Response>> {
        self.accounts
            .provisioning_uri()
            .map_err(|e| unavailable(&e))
    }

    fn username(&self) -> Result<String, Box<Response>> {
        self.accounts
            .profile()
            .map_err(|e| unavailable(&e))?
            .map(|owner| owner.username)
            .filter(|name| !name.is_empty())
            .ok_or_else(no_service)
    }

    fn binding(&self) -> Result<Option<(String, i64)>, Box<Response>> {
        self.accounts.session_binding().map_err(|e| unavailable(&e))
    }

    fn count_failure(&self, now: f64) -> Result<(), Box<Response>> {
        self.accounts
            .record_failure(now)
            .map_err(|e| unavailable(&e))
    }

    fn password_is_right(&self, password: &str, now: f64) -> Result<bool, Box<Response>> {
        self.accounts
            .verify_password(password, now)
            .map_err(|e| unavailable(&e))
    }

    /// No session is made while the update to one operator waits, or while
    /// the account is locked.
    fn may_sign_in(&self, now: f64) -> Result<Standing, Box<Response>> {
        let standing = self.standing(now)?;
        if standing.two_operators {
            return Err(Box::new(Response::new(
                StatusCode::CONFLICT,
                json!({
                    "status": "error",
                    "message": "FlintTrade couldn't finish updating.",
                    "migration_blocked": "two_operators",
                }),
            )));
        }
        if standing.is_locked {
            return refuse(StatusCode::LOCKED, LOCKED);
        }
        Ok(standing)
    }

    /// The password, and once there is an authenticator its code or a backup
    /// code.
    fn check_password_and_code(&self, request: &Request, now: f64) -> Result<(), Box<Response>> {
        let body = request.json_object();
        if !self.password_is_right(&text(&body, "password"), now)? {
            return refuse(StatusCode::UNAUTHORIZED, "Invalid credentials.");
        }
        if !self.standing(now)?.totp_enabled {
            return Ok(());
        }
        let code = text(&body, "totp_code");
        let right = self
            .accounts
            .verify_code(&code, now)
            .and_then(|right| Ok(right || self.accounts.spend_backup_code(&code)?))
            .map_err(|e| unavailable(&e))?;
        if right {
            return Ok(());
        }
        // Asking for the code is not a guess at it.
        if !code.is_empty() {
            self.count_failure(now)?;
        }
        refuse(StatusCode::UNAUTHORIZED, WRONG_CODE)
    }

    /// Whether the account may be reset or given a new authenticator: from a
    /// session, and once an authenticator is enrolled with the password and
    /// its current code too, or a backup code where `backup` allows one.
    /// Answers whether one is enrolled.
    fn may_recover(
        &self,
        request: &Request,
        now: f64,
        backup: bool,
    ) -> Result<bool, Box<Response>> {
        let standing = self.standing(now)?;
        if !standing.is_setup {
            return Ok(false);
        }
        let enrolled = standing.totp_enabled;
        let signed_in = request
            .token()
            .and_then(|token| self.verifier.check(&token).ok())
            .is_some_and(|claims| is_session(&claims));
        if !signed_in {
            let (status, message) = if enrolled {
                (
                    StatusCode::FORBIDDEN,
                    "Sign in to reset this account. You'll need your password and authenticator code.",
                )
            } else {
                (
                    StatusCode::UNAUTHORIZED,
                    "Sign in to reset this account. You'll need your password.",
                )
            };
            return Err(Box::new(Response::new(
                status,
                json!({
                    "status": "error",
                    "message": message,
                    "authenticator_enrolled": enrolled,
                }),
            )));
        }
        if !enrolled {
            return Ok(false);
        }
        let body = request.json_object();
        let (password, code) = (text(&body, "password"), text(&body, "totp_code"));
        if password.is_empty() || code.is_empty() {
            return refuse(
                StatusCode::FORBIDDEN,
                "Account recovery requires your password and the current authenticator code.",
            );
        }
        if !self.password_is_right(&password, now)? {
            return refuse(StatusCode::UNAUTHORIZED, WRONG_PASSWORD);
        }
        if !self
            .accounts
            .verify_code(&code, now)
            .and_then(|right| Ok(right || (backup && self.accounts.spend_backup_code(&code)?)))
            .map_err(|e| unavailable(&e))?
        {
            self.count_failure(now)?;
            return refuse(StatusCode::FORBIDDEN, "Invalid authenticator code.");
        }
        Ok(true)
    }

    /// The session that made this very account, which alone may wipe it
    /// without the password.
    fn check_setup_session(&self, token: &str) -> Result<(), Box<Response>> {
        const INVALID: &str = "Session expired or invalid. Confirm with your password instead.";
        let Ok(claims) = self.verifier.check(token) else {
            return refuse(StatusCode::UNAUTHORIZED, INVALID);
        };
        if !is_session(&claims) || claims.get("setup_session") != Some(&Value::Bool(true)) {
            return refuse(StatusCode::UNAUTHORIZED, "A setup session is required.");
        }
        let owner = self.accounts.profile().map_err(|e| unavailable(&e))?;
        let bound = owner.is_some_and(|owner| {
            !owner.username.is_empty()
                && !owner.created_at.is_empty()
                && claim(&claims, "sub") == owner.username
                && claim(&claims, "setup_bound") == owner.created_at
        });
        if bound {
            Ok(())
        } else {
            refuse(StatusCode::UNAUTHORIZED, INVALID)
        }
    }

    /// The full session `request` carries, or the refusal in this route's
    /// words: for no token, for one that is no longer good, and for one that
    /// is not a sign-in.
    fn session(
        &self,
        request: &Request,
        none: &str,
        over: &str,
        partial: &str,
    ) -> Result<Claims, Box<Response>> {
        let Some(token) = request.token() else {
            return refuse(StatusCode::UNAUTHORIZED, none);
        };
        let Ok(claims) = self.verifier.check(&token) else {
            return refuse(StatusCode::UNAUTHORIZED, over);
        };
        if !is_session(&claims) {
            return refuse(StatusCode::UNAUTHORIZED, partial);
        }
        Ok(claims)
    }

    fn pin_session(&self, request: &Request) -> Result<Claims, Box<Response>> {
        self.session(
            request,
            "PIN unlock requires an active session. Sign in with password and TOTP first.",
            "Session expired. Sign in with password and TOTP, then use the PIN.",
            "PIN unlock requires a full login session. Sign in with password and TOTP first.",
        )
    }

    fn check_pin(&self, request: &Request, now: f64) -> Result<(), Box<Response>> {
        let pin = text(&request.json_object(), "pin");
        if self
            .accounts
            .verify_pin(&pin, now)
            .map_err(|e| unavailable(&e))?
        {
            return Ok(());
        }
        if self.standing(now)?.has_pin {
            return refuse(StatusCode::UNAUTHORIZED, "Invalid PIN.");
        }
        Err(Box::new(Response::coded(
            StatusCode::CONFLICT,
            "pin_not_set",
            "No PIN is set for this account. The optional PIN was skipped at setup. Create one in Settings → Security, then retry.",
        )))
    }

    fn needs_authenticator(&self, now: f64) -> Result<(), Box<Response>> {
        if self.standing(now)?.totp_enabled {
            return Ok(());
        }
        Err(Box::new(Response::coded(
            StatusCode::FORBIDDEN,
            "totp_required",
            "Authenticator enrolment is required before Live. Confirm a one-time code from your authenticator app, then retry.",
        )))
    }

    /// Passes once the risk notice is accepted, here or before. Accepting it
    /// takes the date of the words that were shown and a yes or no on the
    /// broker's undertaking.
    fn needs_risk_notice(&self, request: &Request, now: f64) -> Result<(), Box<Response>> {
        if !self.asks_risk_notice || risk_notice::accepted(&self.root) {
            return Ok(());
        }
        let body = request.json_object();
        let signed = body.get("undertaking_signed").and_then(Value::as_bool);
        let Some(signed) = signed.filter(|_| text(&body, "risk_notice") == DATE) else {
            return Err(Box::new(Response::coded(
                StatusCode::CONFLICT,
                "risk_notice_needed",
                "Read and accept the risk notice before you go Live. Nothing changed.",
            )));
        };
        risk_notice::accept(&self.root, now, signed).map_err(|error| {
            Box::new(Response::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("Your answer could not be saved, so Live stays off: {error}"),
            ))
        })
    }

    /// Ends the session behind `old`, then makes its replacement in `mode`:
    /// the same operator, scopes and end. When the old one can't be ended
    /// (`stuck` says so) or already was, there is no new one.
    fn replace_session(
        &self,
        old: &Claims,
        mode: &str,
        live_unlocked: bool,
        now: f64,
        stuck: &str,
    ) -> Answer {
        let expiry = expiry(old).ok_or_else(no_service)?;
        let mut claims = new_claims(claim(old, "sub"), mode, now, expiry)?;
        claims.insert("live_mode_unlocked".to_owned(), Value::Bool(live_unlocked));
        claims.insert("scopes".to_owned(), json!(scopes(old)));
        for name in ["oid", "epoch"] {
            if let Some(value) = old.get(name) {
                claims.insert(name.to_owned(), value.clone());
            }
        }
        let token = self.sign(&claims)?;
        match self.state.end_session(claim(old, "jti"), end_of(old), now) {
            Ok(true) => {}
            Ok(false) => return refuse(StatusCode::UNAUTHORIZED, EXPIRED),
            Err(_) => return refuse(StatusCode::SERVICE_UNAVAILABLE, stuck),
        }
        Ok(success(
            StatusCode::OK,
            json!({
                "token": token,
                "mode": mode,
                "live_mode_unlocked": live_unlocked,
                "expires_at": iso(expiry),
            }),
        ))
    }

    fn setup_session(
        &self,
        username: &str,
        now: f64,
        expiry: i64,
    ) -> Result<String, Box<Response>> {
        let mut claims = new_claims(username, "practice", now, expiry)?;
        self.mark_setup(&mut claims)?;
        bind(&mut claims, self.binding()?);
        self.sign(&claims)
    }

    /// Marks a session as the one Setup runs on, for this account only.
    fn mark_setup(&self, claims: &mut Claims) -> Result<(), Box<Response>> {
        let owner = self
            .accounts
            .profile()
            .map_err(|e| unavailable(&e))?
            .ok_or_else(no_service)?;
        claims.insert("setup_session".to_owned(), Value::Bool(true));
        claims.insert("setup_bound".to_owned(), Value::String(owner.created_at));
        Ok(())
    }

    fn sign(&self, claims: &Claims) -> Result<String, Box<Response>> {
        let secret = self.secret.secret().ok_or_else(no_service)?;
        Ok(jwt::sign(claims, &secret))
    }
}

fn success(status: StatusCode, data: Value) -> Response {
    let mut body = Map::new();
    body.insert("status".to_owned(), Value::String("success".to_owned()));
    body.insert("data".to_owned(), data);
    Response::new(status, Value::Object(body))
}

fn refuse<T>(status: StatusCode, message: &str) -> Result<T, Box<Response>> {
    Err(Box::new(Response::error(status, message)))
}

fn no_service() -> Box<Response> {
    Box::new(Response::error(
        StatusCode::SERVICE_UNAVAILABLE,
        "Auth service not available.",
    ))
}

/// A store that failed: the reason stays out of the answer.
fn unavailable(_error: &AccountError) -> Box<Response> {
    no_service()
}

/// A field as text: text as it is, a number as written, else empty.
fn text(body: &Map<String, Value>, name: &str) -> String {
    match body.get(name) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

fn claim<'a>(claims: &'a Claims, name: &str) -> &'a str {
    claims.get(name).and_then(Value::as_str).unwrap_or_default()
}

fn is_session(claims: &Claims) -> bool {
    claim(claims, "type") == "session"
}

/// When a verified session ends, in whole seconds.
fn expiry(claims: &Claims) -> Option<i64> {
    let exp = claims.get("exp")?;
    exp.as_i64().or_else(|| {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "whole seconds of a time; a cast from a float saturates"
        )]
        exp.as_f64().map(|seconds| seconds as i64)
    })
}

fn end_of(claims: &Claims) -> f64 {
    claims.get("exp").and_then(Value::as_f64).unwrap_or(0.0)
}

/// The scopes `claims` carries. One without them has the old ones; ones that
/// can't be read are none.
#[must_use]
pub fn scopes(claims: &Claims) -> Vec<String> {
    match claims.get("scopes") {
        None => OLD_SCOPES.map(str::to_owned).to_vec(),
        Some(Value::Array(scopes)) => scopes
            .iter()
            .map(|scope| scope.as_str().map(str::to_owned))
            .collect::<Option<_>>()
            .unwrap_or_default(),
        Some(_) => Vec::new(),
    }
}

/// The claims of a new session, not yet bound to an operator.
fn new_claims(username: &str, mode: &str, now: f64, expiry: i64) -> Result<Claims, Box<Response>> {
    let mut id = [0_u8; 16];
    getrandom::fill(&mut id).map_err(|_| no_service())?;
    let jti = format!("{:032x}", u128::from_be_bytes(id));
    let scopes: Vec<&str> = OLD_SCOPES.into_iter().chain(MORE_SCOPES).collect();
    #[allow(
        clippy::cast_possible_truncation,
        reason = "whole seconds of a time; a cast from a float saturates"
    )]
    let issued = now as i64;
    let claims = json!({
        "sub": username,
        "iat": issued,
        "exp": expiry,
        "type": "session",
        "jti": jti,
        "live_mode_unlocked": false,
        "mode": mode,
        "scopes": scopes,
    });
    match claims {
        Value::Object(claims) => Ok(claims),
        _ => Err(no_service()),
    }
}

fn bind(claims: &mut Claims, binding: Option<(String, i64)>) {
    if let Some((operator, epoch)) = binding {
        claims.insert("oid".to_owned(), Value::String(operator));
        claims.insert("epoch".to_owned(), json!(epoch));
    }
}

/// When a session made at `now` ends: the next 08:00 IST, or the one after
/// when that is less than an hour away.
fn session_end(now: f64) -> i64 {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "whole seconds of a time; a cast from a float saturates"
    )]
    let now = now as i64;
    let next = ((now - SESSION_END_UTC).div_euclid(DAY) + 1) * DAY + SESSION_END_UTC;
    if next - now < NEAR_SESSION_END {
        next + DAY
    } else {
        next
    }
}

/// Unix seconds as the Python writes them: `2026-12-28T02:30:00+00:00`.
fn iso(seconds: i64) -> String {
    OffsetDateTime::from_unix_timestamp(seconds)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
        .format(format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second]+00:00"
        ))
        .unwrap_or_default()
}

/// The one token in the bearer, `X-FlintTrade-Token` and the
/// `flinttrade_session` cookie; two different ones are refused.
fn only_token(request: &Request) -> Result<Option<String>, Box<Response>> {
    let auth = request.header("Authorization");
    let bearer = auth.strip_prefix("Bearer ").unwrap_or_default().trim();
    let header = request.header("X-FlintTrade-Token");
    let cookies = request.header("Cookie");
    let cookie = cookies
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == "flinttrade_session")
        .map_or("", |(_, value)| value.trim_matches('"'));
    let mut found = [bearer, &header, cookie]
        .into_iter()
        .filter(|token| !token.is_empty());
    let first = found.next();
    if let Some(first) = first
        && found.any(|other| other != first)
    {
        return refuse(StatusCode::UNAUTHORIZED, "Conflicting session credentials");
    }
    Ok(first.map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_ends_at_the_next_eight_in_the_morning_ist() {
        // 28 Dec 2026, 02:30 UTC is 08:00 IST.
        let end = 1_798_425_000;
        assert_eq!(iso(end), "2026-12-28T02:30:00+00:00");
        #[allow(clippy::cast_precision_loss)]
        let at = |before: i64| session_end((end - before) as f64);
        assert_eq!(at(DAY - 1), end);
        assert_eq!(at(3600), end, "an hour before still ends today");
        assert_eq!(at(3599), end + DAY);
        assert_eq!(at(0), end + DAY, "at the end itself the next one counts");
    }

    #[test]
    fn scopes_are_kept_and_never_widened() {
        let read = |claims: Value| scopes(claims.as_object().expect("claims"));
        assert_eq!(read(json!({})).len(), OLD_SCOPES.len());
        assert_eq!(read(json!({"scopes": ["a"]})), ["a"]);
        assert!(read(json!({"scopes": []})).is_empty());
        assert!(read(json!({"scopes": ["a", 1]})).is_empty());
        assert!(read(json!({"scopes": "a"})).is_empty());
    }
}
