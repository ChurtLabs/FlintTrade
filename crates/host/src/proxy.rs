//! Passing a request to the Flask child unchanged, and its answer back.
//!
//! Flask checks `Origin` against `Host`, so `Host` is kept exactly as the
//! browser sent it. Bodies stream both ways without buffering, so the
//! server-sent event routes keep working, and an upgrade request is carried
//! on its own connection so a WebSocket can pass through.

use std::net::SocketAddr;

use bytes::Bytes;
use http::header::{CONNECTION, UPGRADE};
use http::{HeaderMap, HeaderName, Method, Request, Response, StatusCode, Uri};
use http_body_util::BodyExt;
use http_body_util::combinators::BoxBody;
use hyper::body::Incoming;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};

/// The body type the host answers with.
pub type Body = BoxBody<Bytes, hyper::Error>;

/// Headers that describe one connection and are never passed on. `Host`
/// is not among them: it is passed on as it came.
const HOP_BY_HOP: [&str; 8] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// How long an idle connection to Flask is kept for the next request.
const IDLE_CONNECTION: std::time::Duration = std::time::Duration::from_secs(1);

/// The HTTP client every call to Flask goes through.
pub(crate) fn flask_client<B>() -> Client<HttpConnector, B>
where
    B: hyper::body::Body + Send,
    B::Data: Send,
{
    let mut connector = HttpConnector::new();
    connector.set_nodelay(true);
    Client::builder(TokioExecutor::new())
        // Flask answers on a fixed host; never retry a request it may have acted on.
        .retry_canceled_requests(false)
        // Flask's graceful stop waits for open connections, so an idle
        // one must not outlive a burst of requests by much.
        .pool_idle_timeout(IDLE_CONNECTION)
        .pool_timer(TokioTimer::new())
        .build(connector)
}

/// A client for the Flask child on one loopback port, or for none.
#[derive(Clone)]
pub struct Upstream {
    addr: Option<SocketAddr>,
    client: Client<HttpConnector, Body>,
}

impl Upstream {
    /// A client for `addr`.
    pub fn new(addr: SocketAddr) -> Self {
        Self::to(Some(addr))
    }

    /// No Flask: every request that comes here is one Rust does not answer
    /// yet, and is told so.
    #[must_use]
    pub fn none() -> Self {
        Self::to(None)
    }

    fn to(addr: Option<SocketAddr>) -> Self {
        Self {
            addr,
            client: flask_client(),
        }
    }

    /// Where the child listens, when there is one.
    pub fn addr(&self) -> Option<SocketAddr> {
        self.addr
    }

    /// Sends `request` on and returns the answer as it streams.
    pub async fn forward(&self, request: Request<Incoming>) -> Response<Body> {
        let Some(addr) = self.addr else {
            return without_flask(&request);
        };
        if is_upgrade(request.headers()) {
            return Self::forward_upgrade(addr, request).await;
        }
        self.send(request.map(BodyExt::boxed)).await
    }

    /// Sends on a request whose body has been read already.
    pub async fn send(&self, request: Request<Body>) -> Response<Body> {
        let Some(addr) = self.addr else {
            return not_here();
        };
        let (mut parts, body) = request.into_parts();
        let Some(uri) = child_uri(addr, &parts.uri) else {
            return bad_gateway();
        };
        parts.uri = uri;
        strip_hop_by_hop(&mut parts.headers);
        let request = Request::from_parts(parts, body);
        match self.client.request(request).await {
            Ok(response) => {
                let (mut parts, body) = response.into_parts();
                strip_hop_by_hop(&mut parts.headers);
                Response::from_parts(parts, body.boxed())
            }
            Err(_) => bad_gateway(),
        }
    }

    /// An upgrade goes on a connection of its own; on 101 both sides are
    /// joined until either closes. Any other answer is passed back as it is.
    async fn forward_upgrade(addr: SocketAddr, mut request: Request<Incoming>) -> Response<Body> {
        let Ok(stream) = tokio::net::TcpStream::connect(addr).await else {
            return bad_gateway();
        };
        let _ = stream.set_nodelay(true);
        let Ok((mut sender, connection)) =
            hyper::client::conn::http1::handshake(TokioIo::new(stream)).await
        else {
            return bad_gateway();
        };
        tokio::spawn(async move {
            let _ = connection.with_upgrades().await;
        });

        let client_upgrade = hyper::upgrade::on(&mut request);
        let (mut parts, body) = request.into_parts();
        let Some(path) = parts.uri.path_and_query().cloned() else {
            return bad_gateway();
        };
        parts.uri = Uri::from(path);
        // Keep Connection and Upgrade: they are the request.
        for name in ["keep-alive", "proxy-authorization", "te", "trailer"] {
            parts.headers.remove(name);
        }
        let upstream_request = Request::from_parts(parts, body.boxed());
        let Ok(mut response) = sender.send_request(upstream_request).await else {
            return bad_gateway();
        };
        if response.status() != StatusCode::SWITCHING_PROTOCOLS {
            let (mut parts, body) = response.into_parts();
            strip_hop_by_hop(&mut parts.headers);
            return Response::from_parts(parts, body.boxed());
        }
        let server_upgrade = hyper::upgrade::on(&mut response);
        tokio::spawn(async move {
            if let (Ok(client), Ok(server)) = (client_upgrade.await, server_upgrade.await) {
                let mut client = TokioIo::new(client);
                let mut server = TokioIo::new(server);
                let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
            }
        });
        let (parts, _) = response.into_parts();
        Response::from_parts(parts, empty())
    }
}

fn child_uri(addr: SocketAddr, uri: &Uri) -> Option<Uri> {
    let path = uri.path_and_query().map_or("/", |p| p.as_str());
    format!("http://{addr}{path}").parse().ok()
}

/// The answer to a request only Flask could serve, when there is none. The
/// desk reads 503 as "not open" and goes on with the rest.
fn without_flask(request: &Request<Incoming>) -> Response<Body> {
    if request.method() == Method::GET && request.uri().path() == "/healthz" {
        let mut response = json_error(StatusCode::OK, "");
        *response.body_mut() = full(Bytes::from_static(b"{\"status\":\"ok\"}\n"));
        return response;
    }
    not_here()
}

fn not_here() -> Response<Body> {
    json_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "This part of FlintTrade is not in this version yet",
    )
}

fn is_upgrade(headers: &HeaderMap) -> bool {
    headers.contains_key(UPGRADE)
        && headers
            .get_all(CONNECTION)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
}

/// Removes the hop-by-hop headers and any header `Connection` names.
fn strip_hop_by_hop(headers: &mut HeaderMap) {
    let named: Vec<HeaderName> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|token| HeaderName::from_bytes(token.trim().as_bytes()).ok())
        .collect();
    for name in named {
        headers.remove(name);
    }
    for name in HOP_BY_HOP {
        headers.remove(name);
    }
}

/// An empty body.
pub fn empty() -> Body {
    http_body_util::Empty::<Bytes>::new()
        .map_err(|never| match never {})
        .boxed()
}

/// A whole body.
pub fn full(bytes: Bytes) -> Body {
    http_body_util::Full::new(bytes)
        .map_err(|never| match never {})
        .boxed()
}

/// The answer when Flask cannot be reached.
pub fn bad_gateway() -> Response<Body> {
    json_error(StatusCode::BAD_GATEWAY, "Backend unavailable")
}

/// A JSON error in the shape Flask uses.
pub fn json_error(status: StatusCode, message: &str) -> Response<Body> {
    let body = format!("{{\"message\":\"{message}\",\"status\":\"error\"}}\n");
    let mut response = Response::new(full(Bytes::from(body)));
    *response.status_mut() = status;
    response.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/json"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_host_and_drops_connection_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("host", "127.0.0.1:5100".parse().expect("host"));
        headers.insert("connection", "keep-alive, x-private".parse().expect("c"));
        headers.insert("x-private", "1".parse().expect("p"));
        headers.insert("authorization", "Bearer t".parse().expect("a"));
        headers.insert("transfer-encoding", "chunked".parse().expect("te"));
        strip_hop_by_hop(&mut headers);
        assert_eq!(headers["host"], "127.0.0.1:5100");
        assert_eq!(headers["authorization"], "Bearer t");
        assert!(!headers.contains_key("connection"));
        assert!(!headers.contains_key("x-private"));
        assert!(!headers.contains_key("transfer-encoding"));
    }

    #[test]
    fn spots_upgrades() {
        let mut headers = HeaderMap::new();
        headers.insert("connection", "keep-alive, Upgrade".parse().expect("c"));
        assert!(!is_upgrade(&headers));
        headers.insert("upgrade", "websocket".parse().expect("u"));
        assert!(is_upgrade(&headers));
    }
}
