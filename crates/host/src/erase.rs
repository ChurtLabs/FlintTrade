//! "Delete everything": the routes, for the desk on this computer only, and
//! the helper that deletes once FlintTrade has closed.
//!
//! It takes the account's PIN. Nothing is sent to a broker: positions and
//! orders there stay as they are.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flinttrade_engine::pin::{PinCheck, WorkspacePin};
use flinttrade_store::Workspace;
use flinttrade_store::account::use_keychain;
use flinttrade_store::erase::{EraseError, Everything, Waits};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};

use crate::engine;
use crate::keychain::SystemKeychain;
use crate::local::{SignedIn, refuse};
use crate::reply::Body;

/// What the helper is started with, before the workspace.
const HELPER_ARGUMENT: &str = "--erase-everything";
/// Left in the user's home folder when something stayed.
const NOTE: &str = "FlintTrade could not delete everything.txt";

/// Delete everything, when this program was started for that. Call it first
/// in `main`.
#[must_use]
pub fn helper_mode() -> Option<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != HELPER_ARGUMENT {
        return None;
    }
    let done = args
        .next()
        .ok_or_else(|| "which workspace?".to_owned())
        .and_then(|root| Workspace::at(PathBuf::from(root)).map_err(|error| error.to_string()))
        .and_then(|workspace| {
            // Asked only when the workspace names an entry in it.
            use_keychain(Box::new(SystemKeychain::default()));
            Everything::of(&workspace)
                .erase(Waits::default())
                .map_err(|error| error.to_string())
        });
    Some(match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            // The desk has closed, and its log may be gone.
            leave_note(&why);
            ExitCode::FAILURE
        }
    })
}

fn leave_note(why: &str) {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    if let Some(home) = home.map(PathBuf::from).filter(|home| home.is_absolute()) {
        let text = format!(
            "You asked FlintTrade to delete everything it keeps on this computer.\n\
             It could not: {why}.\n\
             If FlintTrade or a folder of it is still there, close it and try again, \
             or delete the folder yourself.\n"
        );
        let _ = std::fs::write(home.join(NOTE), text);
    }
}

/// The routes on the host's workspace.
pub struct EraseRoutes {
    everything: Everything,
    root: PathBuf,
    signed_in: SignedIn,
    pin: Arc<WorkspacePin>,
    start: fn(&Path) -> std::io::Result<()>,
    waiting: AtomicBool,
}

impl std::fmt::Debug for EraseRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EraseRoutes").finish_non_exhaustive()
    }
}

impl EraseRoutes {
    /// Everything of `workspace` and this user's desk.
    #[must_use]
    pub fn new(workspace: &Workspace) -> Self {
        Self::with(workspace, Everything::of(workspace), start_helper)
    }

    /// `everything` of `workspace`, which `start` begins to delete.
    #[must_use]
    pub fn with(
        workspace: &Workspace,
        everything: Everything,
        start: fn(&Path) -> std::io::Result<()>,
    ) -> Self {
        Self {
            everything,
            root: workspace.root().to_path_buf(),
            signed_in: SignedIn::new(workspace.root()),
            pin: Arc::new(WorkspacePin::new(workspace.root())),
            start,
            waiting: AtomicBool::new(false),
        }
    }

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        path == "/v1/erase" || path.starts_with("/v1/erase/")
    }

    /// Answers one of the routes.
    pub async fn handle(
        self: &Arc<Self>,
        request: Request<Incoming>,
        peer: SocketAddr,
    ) -> Response<Body> {
        let request = match self.signed_in.read(request, peer).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let this = Arc::clone(self);
        // Sizes are counted, and a PIN takes a while on purpose.
        let done = tokio::task::spawn_blocking(move || this.act(&request)).await;
        engine::answer(
            done.unwrap_or_else(|_| refuse(StatusCode::INTERNAL_SERVER_ERROR, "That stopped.")),
        )
    }

    fn act(&self, request: &flinttrade_engine::Request) -> flinttrade_engine::Response {
        match (&request.method, request.path.as_str()) {
            (&Method::GET, "/v1/erase") => return self.standing(),
            (&Method::POST, "/v1/erase/start") => {}
            _ => return refuse(StatusCode::NOT_FOUND, "Not found"),
        }
        let body = request.json_object();
        let (Some(pin), Some(true)) = (
            body.get("pin").and_then(Value::as_str),
            body.get("sure").and_then(Value::as_bool),
        ) else {
            return refuse(StatusCode::BAD_REQUEST, "Give the PIN, and sure as true.");
        };
        if let Err(error) = self.everything.goes() {
            return refuse(StatusCode::CONFLICT, &error.to_string());
        }
        if let Some(refused) = self.pin.check(pin, &request.peer).refusal() {
            return refused;
        }
        if !self.waiting.swap(true, Ordering::SeqCst)
            && let Err(error) = (self.start)(&self.root)
        {
            self.waiting.store(false, Ordering::SeqCst);
            return refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("Nothing was deleted: the part that deletes did not start ({error})."),
            );
        }
        self.standing()
    }

    fn standing(&self) -> flinttrade_engine::Response {
        let (goes, error) = match self.everything.goes() {
            Ok(goes) => (goes, None),
            Err(error @ EraseError::NotOurs(_)) => (Vec::new(), Some(error.to_string())),
            Err(error) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
        };
        let body = json!({
            "status": "success",
            "data": {
                "goes": goes,
                "stays": self.everything.stays(),
                "backups_go": self.everything.has_backups_inside(),
                // Why it cannot be done here.
                "error": error,
                // The desk closes when this turns true.
                "waiting_for_close": self.waiting.load(Ordering::SeqCst),
            },
        });
        flinttrade_engine::Response::new(StatusCode::OK, body)
    }
}

/// Starts this program again, apart from FlintTrade, to delete `root`.
fn start_helper(root: &Path) -> std::io::Result<()> {
    let program = std::env::current_exe()?;
    // An AppImage's programs go when it closes, so a copy runs, which has no
    // name from the start. Windows keeps the file of a program that runs, and
    // has no AppImage.
    let copy = cfg!(unix).then(|| root.join("erase-helper"));
    if let Some(copy) = &copy {
        std::fs::copy(&program, copy)?;
    }
    let started = flinttrade_update::machine::start_apart(
        Command::new(copy.as_deref().unwrap_or(&program))
            .arg(HELPER_ARGUMENT)
            .arg(root)
            .current_dir(std::env::temp_dir()),
    );
    if let Some(copy) = &copy {
        let _ = std::fs::remove_file(copy);
    }
    started
}
