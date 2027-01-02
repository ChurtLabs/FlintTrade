//! The sign-in routes: setup, signing in, the PIN, the authenticator, the
//! mode and signing out ([`SignIn`]), served by the host.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use flinttrade_engine::signin::{SignIn, SignInError};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;

use crate::engine;
use crate::reply::{self, Body};

/// The sign-in routes on the host's workspace.
#[derive(Debug)]
pub struct SignInRoutes {
    routes: Arc<SignIn>,
}

impl SignInRoutes {
    /// The routes on the workspace at `root`.
    ///
    /// # Errors
    ///
    /// When a file of the workspace cannot be opened.
    pub fn open(root: &Path) -> Result<Self, SignInError> {
        SignIn::open(root).map(|routes| Self {
            routes: Arc::new(routes),
        })
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        SignIn::routes(method, path)
    }

    /// Answers a sign-in route for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let request = match engine::read(request, &peer.ip().to_string()).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let routes = Arc::clone(&self.routes);
        // Checking a password takes a moment on purpose, so off the runtime.
        match tokio::task::spawn_blocking(move || routes.handle(&request)).await {
            Ok(response) => engine::answer(response),
            Err(_) => reply::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error"),
        }
    }
}
