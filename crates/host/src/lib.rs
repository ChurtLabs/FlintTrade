//! `flinttrade-host`: the temporary host on port 5100.
//!
//! While the React terminal and the Python backend are still in use, this
//! host owns port 5100. It serves the terminal's built files itself, with the
//! same nonce and security headers Flask sends, and passes every other
//! request to Flask, which it runs as a child on a private loopback port.
//! Routes move from Flask into the host as later phases port them. The whole
//! host is deleted in Phase 10, when the app becomes one process.
//!
//! It listens on loopback only: Flask trusts loopback callers, and behind the
//! host every caller arrives from loopback.

pub mod child;
pub mod proxy;
pub mod terminal;

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use http::{Request, Response};
use http_body_util::BodyExt as _;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::proxy::{Body, Upstream};
use crate::terminal::{Route, Terminal};

/// What the host answers with.
#[derive(Clone)]
pub struct Host {
    terminal: Option<Arc<Terminal>>,
    upstream: Upstream,
}

impl Host {
    /// A host that serves `terminal` (if built) and passes the rest to `upstream`.
    pub fn new(terminal: Option<Terminal>, upstream: SocketAddr) -> Self {
        Self {
            terminal: terminal.map(Arc::new),
            upstream: Upstream::new(upstream),
        }
    }

    /// Answers one request.
    pub async fn handle(&self, request: Request<Incoming>) -> Response<Body> {
        let route = self.terminal.as_ref().map_or(Route::Pass, |terminal| {
            terminal.route(request.method(), request.uri().path())
        });
        match (route, &self.terminal) {
            (Route::Pass, _) | (_, None) => self.upstream.forward(request).await,
            (route, Some(terminal)) => serve_terminal(terminal, route, &request),
        }
    }

    /// Serves connections on `listener` until `shutdown` turns true.
    pub async fn serve(self, listener: TcpListener, mut shutdown: watch::Receiver<bool>) {
        loop {
            let accepted = tokio::select! {
                accepted = listener.accept() => accepted,
                _ = shutdown.changed() => return,
            };
            let Ok((stream, _)) = accepted else {
                continue;
            };
            let _ = stream.set_nodelay(true);
            let host = self.clone();
            tokio::spawn(async move {
                let service = service_fn(move |request| {
                    let host = host.clone();
                    async move { Ok::<_, Infallible>(host.handle(request).await) }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .with_upgrades()
                    .await;
            });
        }
    }
}

fn serve_terminal(
    terminal: &Terminal,
    route: Route,
    request: &Request<Incoming>,
) -> Response<Body> {
    let Ok(nonce) = terminal::nonce() else {
        return proxy::json_error(http::StatusCode::INTERNAL_SERVER_ERROR, "Internal error");
    };
    let method = request.method();
    let answer = match route {
        Route::Index => terminal
            .index_html(&nonce)
            .map(|html| terminal::index_response(html, method)),
        Route::File(path) => terminal::file_response(&path, method, request.headers()),
        Route::Missing => Ok(terminal::not_found()),
        Route::Pass => Err(std::io::Error::other("not the terminal's")),
    };
    let mut response = match answer {
        Ok(response) => response.map(proxy::full),
        Err(_) => proxy::json_error(http::StatusCode::NOT_FOUND, "Not found"),
    };
    terminal::add_security_headers(response.headers_mut(), &nonce);
    response
}

/// Binds `addr`, refusing anything but a loopback address.
pub async fn bind_loopback(addr: SocketAddr) -> Result<TcpListener> {
    if !addr.ip().is_loopback() {
        return Err(anyhow!(
            "the host listens on loopback only; {addr} is not a loopback address"
        ));
    }
    TcpListener::bind(addr)
        .await
        .map_err(|error| anyhow!("could not listen on {addr}: {error}"))
}

/// Reads a whole response body; for tests.
pub async fn collect(body: Body) -> Result<bytes::Bytes> {
    Ok(body.collect().await?.to_bytes())
}
