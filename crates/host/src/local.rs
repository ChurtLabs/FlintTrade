//! What the routes for the desk on this computer share: a signed-in user, and
//! JSON that a page elsewhere cannot send without asking. Remote devices are
//! refused by the gateway.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use flinttrade_engine::jwt::{JwtVerifier, WorkspaceSecret};
use flinttrade_engine::ledger::WorkspaceLedger;
use flinttrade_engine::session::{Session, session};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;

use crate::engine;
use crate::proxy::Body;

/// Who is signed in to one workspace.
pub(crate) struct SignedIn(JwtVerifier);

impl SignedIn {
    pub(crate) fn new(root: &Path) -> Self {
        Self(JwtVerifier::new(
            Box::new(Arc::new(WorkspaceSecret::new(root))),
            Box::new(WorkspaceLedger::new(root)),
        ))
    }

    /// The request, if a signed-in user sent it: a read, or a POST of JSON.
    pub(crate) async fn read(
        &self,
        request: Request<Incoming>,
        peer: SocketAddr,
    ) -> Result<flinttrade_engine::Request, Box<Response<Body>>> {
        Ok(self.read_as(request, peer).await?.0)
    }

    /// The same, with the session it was sent in.
    pub(crate) async fn read_as(
        &self,
        request: Request<Incoming>,
        peer: SocketAddr,
    ) -> Result<(flinttrade_engine::Request, Session), Box<Response<Body>>> {
        self.read_change(request, peer, &Method::POST).await
    }

    /// The same for a route changed with `change` instead of a POST.
    pub(crate) async fn read_change(
        &self,
        request: Request<Incoming>,
        peer: SocketAddr,
        change: &Method,
    ) -> Result<(flinttrade_engine::Request, Session), Box<Response<Body>>> {
        let request = engine::read(request, &peer.ip().to_string()).await?;
        let refused = |status, message| Err(Box::new(engine::answer(refuse(status, message))));
        let Some(session) = session(&self.0, &request).filter(Session::is_full_session) else {
            return refused(StatusCode::UNAUTHORIZED, "Sign in first.");
        };
        if request.method == Method::GET {
            return Ok((request, session));
        }
        if request.method != *change {
            return refused(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        // A page elsewhere can post a form or plain text without asking.
        if !request
            .header("Content-Type")
            .to_ascii_lowercase()
            .contains("json")
        {
            return refused(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Content-Type must be application/json",
            );
        }
        Ok((request, session))
    }
}

pub(crate) fn refuse(status: StatusCode, message: &str) -> flinttrade_engine::Response {
    flinttrade_engine::Response::error(status, message)
}
