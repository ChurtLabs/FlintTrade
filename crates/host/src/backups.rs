//! The backup routes, for the desk on this computer only.
//!
//! A restore is opened and checked here, and goes in when FlintTrade next
//! starts ([`finish_restore`]), before anything opens the workspace's files. The
//! desk opens some of them itself, so it has that done by a run of the host's
//! program of its own first ([`helper_mode`]).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flinttrade_store::backup::{
    BackupError, Backups, Choices, KEEP_DAILY, Reason, SecretString, desk_folder,
};
use flinttrade_store::{LeaseError, Workspace, WorkspaceLease};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Map, Value, json};
use time::format_description::well_known::Rfc3339;

use crate::engine;
use crate::local::{SignedIn, refuse};
use crate::proxy::Body;
use crate::updates;

const VERSION: &str = include_str!("../../../VERSION");

/// What the desk runs the host's program with (`engine/launch.rs` there).
const HELPER_ARGUMENT: &str = "--finish-restore";
/// How long the FlintTrade that was just closed gets to let go of the
/// workspace.
const LETS_GO: Duration = Duration::from_secs(15);

/// The backup routes on the host's workspace.
pub struct BackupRoutes {
    backups: Arc<Backups>,
    signed_in: SignedIn,
}

impl std::fmt::Debug for BackupRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BackupRoutes").finish_non_exhaustive()
    }
}

/// Puts the backup that waits in place and ends, when the program was started
/// for that; `None` otherwise.
#[must_use]
pub fn helper_mode() -> Option<ExitCode> {
    if std::env::args_os().nth(1)? != HELPER_ARGUMENT {
        return None;
    }
    Some(match restore_now() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("flinttrade-host: the backup was not restored yet: {why}");
            ExitCode::FAILURE
        }
    })
}

fn restore_now() -> Result<(), String> {
    let workspace = Workspace::resolve().map_err(|error| error.to_string())?;
    let began = Instant::now();
    let lease = loop {
        match WorkspaceLease::acquire_to_run(&workspace) {
            Ok(lease) => break lease,
            Err(LeaseError::Busy(_)) if began.elapsed() < LETS_GO => {
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(error) => return Err(error.to_string()),
        }
    };
    updates::recover(&workspace, &lease).map_err(|error| error.to_string())?;
    finish_restore(&workspace, &lease);
    Ok(())
}

/// Put the backup that waits, if any, in place. A failure leaves the
/// workspace as it was, and FlintTrade starts all the same.
pub fn finish_restore(workspace: &Workspace, lease: &WorkspaceLease) {
    let error = match Backups::new(workspace, desk_folder()).finish_restore(lease) {
        Ok(done) => done.and_then(|done| done.error),
        Err(error) => Some(error.to_string()),
    };
    if let Some(error) = error {
        eprintln!("flinttrade-host: the backup was not restored: {error}");
    }
}

impl BackupRoutes {
    /// The backups of `workspace` and this user's desk.
    #[must_use]
    pub fn of(workspace: &Workspace) -> Self {
        Self::with(workspace, Backups::new(workspace, desk_folder()))
    }

    /// These backups of `workspace`.
    #[must_use]
    pub fn with(workspace: &Workspace, backups: Backups) -> Self {
        Self {
            backups: Arc::new(backups),
            signed_in: SignedIn::new(workspace.root()),
        }
    }

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        path == "/v1/backups" || path.starts_with("/v1/backups/")
    }

    /// Answers a backup route.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let request = match self.signed_in.read(request, peer).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let backups = Arc::clone(&self.backups);
        // Passphrases take a second on purpose, and files take longer.
        let done = tokio::task::spawn_blocking(move || act(&backups, &request)).await;
        engine::answer(
            done.unwrap_or_else(|_| {
                refuse(StatusCode::INTERNAL_SERVER_ERROR, "The backup stopped.")
            }),
        )
    }
}

fn act(backups: &Backups, request: &flinttrade_engine::Request) -> flinttrade_engine::Response {
    let body = request.json_object();
    if request.method == Method::GET {
        return match request.path.as_str() {
            "/v1/backups" => standing(backups),
            _ => refuse(StatusCode::NOT_FOUND, "Not found"),
        };
    }
    let done = match request.path.as_str() {
        "/v1/backups/setup" => match (passphrase(&body), choices(&body)) {
            (Some(passphrase), Some(choices)) => backups.set_up(&passphrase, choices),
            _ => {
                return refuse(
                    StatusCode::BAD_REQUEST,
                    "These backup choices cannot be used.",
                );
            }
        },
        "/v1/backups/make" => {
            let version = VERSION.trim().trim_start_matches('v');
            backups.make(Reason::Asked, version).map(|_| ())
        }
        path @ ("/v1/backups/check" | "/v1/backups/restore") => {
            let (Some(file), Some(passphrase)) = (file(&body), passphrase(&body)) else {
                return refuse(
                    StatusCode::BAD_REQUEST,
                    "Give the backup's full path and its passphrase.",
                );
            };
            if path == "/v1/backups/check" {
                backups.check(&file, &passphrase).map(|_| ())
            } else {
                backups.prepare_restore(&file, &passphrase).map(|_| ())
            }
        }
        "/v1/backups/cancel-restore" => backups.cancel_restore(),
        _ => return refuse(StatusCode::NOT_FOUND, "Not found"),
    };
    match done {
        Ok(()) => standing(backups),
        Err(error) => refuse(status_of(&error), &error.to_string()),
    }
}

/// Everything the backup screen shows.
fn standing(backups: &Backups) -> flinttrade_engine::Response {
    let (settings, settings_error) = match backups.settings() {
        Ok(settings) => (settings, None),
        Err(error) => (None, Some(error.to_string())),
    };
    // A drive that is not plugged in is no reason to hide the rest.
    let (list, list_error) = match backups.list() {
        Ok(list) => (list, None),
        Err(BackupError::NotSetUp | BackupError::Settings) => (Vec::new(), None),
        Err(error) => (Vec::new(), Some(error.to_string())),
    };
    let made: Vec<Value> = list
        .iter()
        .rev()
        .map(|backup| {
            json!({
                "path": backup.path,
                "created_utc": backup.created.format(&Rfc3339).unwrap_or_default(),
                "reason": backup.reason,
                "size": backup.size,
            })
        })
        .collect();
    let waiting = backups.waiting().map(|waiting| {
        json!({
            "path": waiting.path,
            "version": waiting.manifest.version,
            "created_utc": waiting.manifest.created_utc,
            "files": waiting.manifest.files.len(),
        })
    });
    let body = json!({
        "status": "success",
        "data": {
            "set_up": settings.as_ref().map(|settings| json!({
                "folder": settings.folder,
                "keep_daily": settings.keep_daily,
                "include_prices": settings.include_prices,
            })),
            "error": settings_error.or(list_error),
            // Newest first.
            "backups": made,
            "last_try": backups.last_try(),
            // It goes in when FlintTrade next starts.
            "waiting_restore": waiting,
            "last_restore": backups.last_restore(),
        },
    });
    flinttrade_engine::Response::new(StatusCode::OK, body)
}

fn passphrase(body: &Map<String, Value>) -> Option<SecretString> {
    let text = body.get("passphrase")?.as_str()?;
    Some(SecretString::from(text.to_owned()))
}

fn file(body: &Map<String, Value>) -> Option<PathBuf> {
    let path = PathBuf::from(body.get("path")?.as_str()?);
    path.is_absolute().then_some(path)
}

/// The user's choices; `None` when one has the wrong type. What is not given
/// is as [`Choices::default`] has it.
fn choices(body: &Map<String, Value>) -> Option<Choices> {
    let folder = match body.get("folder") {
        None | Some(Value::Null) => None,
        Some(folder) => Some(PathBuf::from(folder.as_str()?)),
    };
    let keep_daily = match body.get("keep_daily") {
        None => KEEP_DAILY,
        Some(keep) => u16::try_from(keep.as_u64()?)
            .ok()
            .filter(|keep| *keep > 0)?,
    };
    let include_prices = match body.get("include_prices") {
        None => false,
        Some(include) => include.as_bool()?,
    };
    Some(Choices {
        folder,
        keep_daily,
        include_prices,
    })
}

fn status_of(error: &BackupError) -> StatusCode {
    match error {
        BackupError::ShortPassphrase
        | BackupError::NoFolder(_)
        | BackupError::BadFolder(_)
        | BackupError::WrongPassphrase
        | BackupError::NotABackup(_)
        | BackupError::Damaged(_)
        | BackupError::Newer => StatusCode::BAD_REQUEST,
        BackupError::NotSetUp | BackupError::Settings | BackupError::Busy => StatusCode::CONFLICT,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}
