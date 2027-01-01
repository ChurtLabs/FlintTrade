//! The sign-in routes in Rust, served by the host behind a switch.
//!
//! With the switch off (the default, [`SWITCH_ENV`] unset) every `/v1/auth`
//! request goes to Flask as before. With it on, [`SignIn`] answers the setup,
//! sign-in, PIN, authenticator, mode and sign-out routes here, on the same
//! workspace files, so a session made here is good on Flask's routes too.
//! Opening the vault, the password reset by email and the brokers' own
//! sign-in stay with Flask. With no Flask, setup opens the vault here too
//! ([`SignInRoutes::open_alone`]).

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use flinttrade_engine::signin::{SETUP_VAULT_PATH, SignIn, SignInError};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;

use crate::engine;
use crate::proxy::{self, Body};

/// The switch: `true` serves the Rust sign-in routes.
pub const SWITCH_ENV: &str = "FLINTTRADE_RUST_SIGN_IN";

/// The prefix the terminal may put before an API path; Flask drops it.
const PREFIX: &str = "/ft-api";

/// The sign-in routes on the host's workspace.
#[derive(Debug)]
pub struct SignInRoutes {
    routes: Arc<SignIn>,
    flask: bool,
}

fn plain(path: &str) -> &str {
    path.strip_prefix(PREFIX).unwrap_or(path)
}

impl SignInRoutes {
    /// The routes on the workspace at `root`. Call it once Flask is up, so
    /// that Flask has made or updated its files first.
    ///
    /// # Errors
    ///
    /// When a file of the workspace cannot be opened.
    pub fn open(root: &Path) -> Result<Self, SignInError> {
        SignIn::open(root).map(|routes| Self {
            routes: Arc::new(routes),
            flask: true,
        })
    }

    /// The routes where no Flask runs, which keep the vault's password too
    /// and ask for the risk notice before Live. Flask must keep the password
    /// itself, because it unlocks its own process with it.
    ///
    /// # Errors
    ///
    /// As [`SignInRoutes::open`].
    pub fn open_alone(root: &Path) -> Result<Self, SignInError> {
        SignIn::open(root).map(|routes| Self {
            routes: Arc::new(routes.asking_risk_notice()),
            flask: false,
        })
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(&self, method: &Method, path: &str) -> bool {
        let path = plain(path);
        SignIn::routes(method, path) && !(self.flask && path == SETUP_VAULT_PATH)
    }

    /// Answers a sign-in route for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let mut request = match engine::read(request, &peer.ip().to_string()).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        request.path = plain(&request.path).to_owned();
        let routes = Arc::clone(&self.routes);
        // Checking a password takes a moment on purpose, so off the runtime.
        match tokio::task::spawn_blocking(move || routes.handle(&request)).await {
            Ok(response) => engine::answer(response),
            Err(_) => proxy::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error"),
        }
    }
}
