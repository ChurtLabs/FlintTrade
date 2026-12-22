//! The gateway: the one door other devices have into FlintTrade.
//!
//! It listens only on the Tailscale addresses the user turned remote access
//! on for ([`crate::listen`]), answers only Tailscale peers, and for each
//! request, in order:
//!
//! 1. checks `Host` is one of its own addresses, so a web page elsewhere
//!    cannot rebind a name to it, and refuses a request another site's page
//!    sent (`Origin` not its own, or `Sec-Fetch-Site: cross-site`); there is
//!    no CORS, so no wildcard either;
//! 2. answers pairing itself (`POST /remote/v1/pair`), limited per peer;
//! 3. needs a paired device's credential on everything else: unknown or
//!    revoked is 401, and a peer that keeps trying is limited;
//! 4. limits each device's requests and writes, and the body to 1 MiB;
//! 5. judges the request ([`crate::policy`]): Live writes are refused,
//!    reads, Practice and the kill switch pass;
//! 6. passes it to the host on loopback, without the device credential, any
//!    forwarded-address header, any API key or the host's private link
//!    header, and marked remote (`X-FlintTrade-Remote: 1` and the device's
//!    id), so the engine can tell too;
//! 7. answers with strict headers: no CORS headers, `nosniff`, no framing,
//!    no referrer, a locked-down content policy when the engine sent none,
//!    and `no-store` on the API.
//!
//! It writes no log. Nothing secret (a credential, a pairing code, a
//! session token) is kept beyond the request or printed anywhere.

use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use http::header::{
    CACHE_CONTROL, CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, HOST, ORIGIN, UPGRADE,
};
use http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, Uri};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use serde::Deserialize;
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::devices::{self, DEVICE_HEADER, Device, DeviceId, PairError};
use crate::limits::{
    BODY_LIMIT, Buckets, DEVICE_REQUESTS, DEVICE_WRITES, PAIR_BODY_LIMIT, PAIRING, UNPAIRED,
};
use crate::listen::{ListenRefused, PeerRule, RemoteAccess, check_listen, is_tailscale};
use crate::pairing::PairRefused;
use crate::policy::{self, Asked, Refusal};
use crate::store::RemoteDir;

/// The body the gateway answers with.
pub type Body = BoxBody<Bytes, hyper::Error>;

/// The pairing route, answered by the gateway itself.
pub const PAIR_PATH: &str = "/remote/v1/pair";
/// The route a paired device asks which device it is.
pub const DEVICE_PATH: &str = "/remote/v1/device";
/// The header the gateway marks every request it passes on with.
pub const REMOTE_HEADER: &str = "x-flinttrade-remote";
/// The header naming the paired device a passed-on request came from.
pub const REMOTE_DEVICE_HEADER: &str = "x-flinttrade-remote-device";

/// Request headers never passed on: the device credential, any forwarded
/// address (the engine must not trust one), API keys, the host's private
/// link and any remote mark a client sent itself.
const DROPPED: &[&str] = &[
    DEVICE_HEADER,
    REMOTE_HEADER,
    REMOTE_DEVICE_HEADER,
    "x-flinttrade-host-link",
    "x-api-key",
    "forwarded",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-forwarded-port",
    "x-forwarded-prefix",
    "x-real-ip",
];

const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// The content policy for an answer that brought none.
const LOCKED_CSP: &str =
    "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

/// How the gateway is set up.
#[derive(Debug, Clone)]
pub struct GatewayConfig {
    /// The host on loopback, where requests are passed.
    pub upstream: SocketAddr,
    /// The remote-access folder: pairing code and paired devices.
    pub dir: RemoteDir,
    /// Names the computer has on the tailnet (MagicDNS), besides its
    /// addresses, that `Host` may carry.
    pub names: Vec<String>,
    /// Which peers are answered.
    pub peers: PeerRule,
}

struct Limits {
    unpaired: Buckets<IpAddr>,
    pairing: Buckets<IpAddr>,
    requests: Buckets<DeviceId>,
    writes: Buckets<DeviceId>,
}

struct Inner {
    config: GatewayConfig,
    authorities: Vec<String>,
    client: Client<HttpConnector, Body>,
    limits: Mutex<Limits>,
}

/// The gateway. Cheap to clone.
#[derive(Clone)]
pub struct Gateway {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Gateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gateway")
            .field("upstream", &self.inner.config.upstream)
            .field("authorities", &self.inner.authorities)
            .finish_non_exhaustive()
    }
}

/// Binds each address remote access is on for. Off binds nothing; an
/// address that is not a Tailscale address is refused even here.
///
/// # Errors
///
/// The first address refused or that could not be bound.
pub async fn bind(access: &RemoteAccess) -> anyhow::Result<Vec<TcpListener>> {
    let mut listeners = Vec::new();
    for addr in access.addresses() {
        let addr =
            check_listen(*addr).map_err(|why: ListenRefused| anyhow::anyhow!("{addr}: {why}"))?;
        let listener = TcpListener::bind(addr)
            .await
            .map_err(|error| anyhow::anyhow!("could not listen on {addr}: {error}"))?;
        listeners.push(listener);
    }
    Ok(listeners)
}

impl Gateway {
    /// A gateway that answers on `listening` (for `Host`) and passes to
    /// `config.upstream`.
    #[must_use]
    pub fn new(config: GatewayConfig, listening: &[SocketAddr]) -> Self {
        let mut authorities = Vec::new();
        for addr in listening {
            authorities.push(addr.to_string());
            for name in &config.names {
                authorities.push(format!("{}:{}", name.to_ascii_lowercase(), addr.port()));
            }
        }
        let mut connector = HttpConnector::new();
        connector.set_nodelay(true);
        let client = Client::builder(TokioExecutor::new())
            .retry_canceled_requests(false)
            .pool_idle_timeout(std::time::Duration::from_secs(1))
            .pool_timer(TokioTimer::new())
            .build(connector);
        Self {
            inner: Arc::new(Inner {
                config,
                authorities,
                client,
                limits: Mutex::new(Limits {
                    unpaired: Buckets::new(UNPAIRED),
                    pairing: Buckets::new(PAIRING),
                    requests: Buckets::new(DEVICE_REQUESTS),
                    writes: Buckets::new(DEVICE_WRITES),
                }),
            }),
        }
    }

    /// Serves `listener` until `shutdown` turns true. A connection from a
    /// peer the rule does not admit is closed unanswered.
    pub async fn serve(self, listener: TcpListener, mut shutdown: watch::Receiver<bool>) {
        let Ok(local) = listener.local_addr() else {
            return;
        };
        if self.inner.config.peers == PeerRule::Tailscale && !is_tailscale(local.ip()) {
            return;
        }
        loop {
            let accepted = tokio::select! {
                accepted = listener.accept() => accepted,
                _ = shutdown.changed() => return,
            };
            let Ok((stream, peer)) = accepted else {
                continue;
            };
            if !self.inner.config.peers.admits(peer.ip()) {
                drop(stream);
                continue;
            }
            let _ = stream.set_nodelay(true);
            let gateway = self.clone();
            tokio::spawn(async move {
                let service = service_fn(move |request| {
                    let gateway = gateway.clone();
                    async move { Ok::<_, Infallible>(gateway.handle(request, peer.ip()).await) }
                });
                // No upgrades: the gateway refuses them.
                let _ = hyper::server::conn::http1::Builder::new()
                    .max_buf_size(64 * 1024)
                    .header_read_timeout(std::time::Duration::from_secs(10))
                    .timer(TokioTimer::new())
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    }

    /// Answers one request from `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: IpAddr) -> Response<Body> {
        let api = request.uri().path().starts_with("/api/")
            || request.uri().path().starts_with("/v1/")
            || request.uri().path().starts_with("/ft-api/")
            || request.uri().path().starts_with("/remote/");
        let mut response = match self.answer(request, peer).await {
            Ok(response) => response,
            Err(refusal) => refused(refusal),
        };
        harden(response.headers_mut(), api);
        response
    }

    async fn answer(
        &self,
        request: Request<Incoming>,
        peer: IpAddr,
    ) -> Result<Response<Body>, Refusal> {
        self.check_host_and_origin(&request)?;
        let path = request.uri().path().to_owned();
        if path == PAIR_PATH {
            return self.pair(request, peer).await;
        }
        let device = self.device(request.headers(), peer).await?;
        let write = !matches!(*request.method(), Method::GET | Method::HEAD);
        {
            let mut limits = self.limits();
            let now = Instant::now();
            if !limits.requests.take(&device.id, now)
                || (write && !limits.writes.take(&device.id, now))
            {
                return Err(policy::RATE_LIMITED);
            }
        }
        if path == DEVICE_PATH {
            return if *request.method() == Method::GET {
                Ok(json(
                    StatusCode::OK,
                    &serde_json::json!({
                        "status": "success",
                        "data": {"device_id": device.id.as_str(), "device_name": device.name},
                    }),
                ))
            } else {
                Err(policy::METHOD)
            };
        }
        let upgrade = is_upgrade(request.headers());
        let (parts, body) = request.into_parts();
        let body = read_body(&parts.headers, body, BODY_LIMIT).await?;
        policy::judge(&Asked {
            method: &parts.method,
            path: parts.uri.path(),
            query: parts.uri.query(),
            headers: &parts.headers,
            body: &body,
            upgrade,
        })?;
        Ok(self.forward(parts, body, &device).await)
    }

    fn limits(&self) -> std::sync::MutexGuard<'_, Limits> {
        self.inner
            .limits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn check_host_and_origin(&self, request: &Request<Incoming>) -> Result<(), Refusal> {
        // Only origin-form targets (`/path`): never a proxy-style absolute URI.
        if request.uri().scheme().is_some() || request.uri().authority().is_some() {
            return Err(policy::PATH);
        }
        let mut hosts = request.headers().get_all(HOST).iter();
        let (Some(host), None) = (hosts.next(), hosts.next()) else {
            return Err(policy::HOST);
        };
        let host = host
            .to_str()
            .map_err(|_| policy::HOST)?
            .to_ascii_lowercase();
        if !self.inner.authorities.iter().any(|known| known == &host) {
            return Err(policy::HOST);
        }
        if request
            .headers()
            .get("sec-fetch-site")
            .is_some_and(|site| site.as_bytes().eq_ignore_ascii_case(b"cross-site"))
        {
            return Err(policy::ORIGIN);
        }
        let mut origins = request.headers().get_all(ORIGIN).iter();
        match (origins.next(), origins.next()) {
            (None, _) => Ok(()),
            (Some(origin), None)
                if origin
                    .as_bytes()
                    .eq_ignore_ascii_case(format!("http://{host}").as_bytes()) =>
            {
                Ok(())
            }
            _ => Err(policy::ORIGIN),
        }
    }

    async fn device(&self, headers: &HeaderMap, peer: IpAddr) -> Result<Device, Refusal> {
        let mut values = headers.get_all(DEVICE_HEADER).iter();
        let presented = match (values.next(), values.next()) {
            (Some(value), None) => value.to_str().ok().map(str::to_owned),
            _ => None,
        };
        let found = match presented {
            Some(presented) => {
                let dir = self.inner.config.dir.clone();
                tokio::task::spawn_blocking(move || devices::authenticate(&dir, &presented))
                    .await
                    .map_err(|_| policy::INTERNAL)?
            }
            None => None,
        };
        found.ok_or_else(|| {
            if self.limits().unpaired.take(&peer, Instant::now()) {
                policy::DEVICE_UNKNOWN
            } else {
                policy::RATE_LIMITED
            }
        })
    }

    async fn pair(
        &self,
        request: Request<Incoming>,
        peer: IpAddr,
    ) -> Result<Response<Body>, Refusal> {
        if *request.method() != Method::POST {
            return Err(policy::METHOD);
        }
        {
            let mut limits = self.limits();
            let now = Instant::now();
            if !limits.pairing.take(&peer, now) || !limits.unpaired.take(&peer, now) {
                return Err(policy::RATE_LIMITED);
            }
        }
        let (parts, body) = request.into_parts();
        let body = read_body(&parts.headers, body, PAIR_BODY_LIMIT).await?;
        #[derive(Deserialize)]
        struct PairBody {
            code: String,
            device_name: String,
        }
        let asked: PairBody = serde_json::from_slice(&body).map_err(|_| policy::BODY_UNREADABLE)?;
        let dir = self.inner.config.dir.clone();
        let now = unix_now();
        let outcome = tokio::task::spawn_blocking(move || {
            devices::pair(&dir, &asked.code, &asked.device_name, now)
        })
        .await
        .map_err(|_| policy::INTERNAL)?
        .map_err(|_| policy::INTERNAL)?;
        match outcome {
            Ok((device, credential)) => Ok(json(
                StatusCode::CREATED,
                &serde_json::json!({
                    "status": "success",
                    "data": {
                        "device_id": device.id.as_str(),
                        "device_name": device.name,
                        "credential": credential.expose(),
                        "header": "X-FlintTrade-Device",
                    },
                }),
            )),
            Err(PairError::Code(
                PairRefused::NoCode | PairRefused::Expired | PairRefused::Wrong,
            )) => Err(policy::PAIRING_CODE),
            Err(PairError::BadName) => Err(policy::PAIRING_NAME),
            Err(PairError::Full) => Err(policy::PAIRING_FULL),
        }
    }

    async fn forward(
        &self,
        mut parts: http::request::Parts,
        body: Bytes,
        device: &Device,
    ) -> Response<Body> {
        let target = parts.uri.path_and_query().map_or("/", |p| p.as_str());
        let Ok(uri) = format!("http://{}{target}", self.inner.config.upstream).parse::<Uri>()
        else {
            return refused(policy::PATH);
        };
        parts.uri = uri;
        strip_hop_by_hop(&mut parts.headers);
        for name in DROPPED {
            parts.headers.remove(*name);
        }
        parts
            .headers
            .insert(REMOTE_HEADER, HeaderValue::from_static("1"));
        if let Ok(id) = HeaderValue::from_str(device.id.as_str()) {
            parts.headers.insert(REMOTE_DEVICE_HEADER, id);
        }
        parts.headers.remove(CONTENT_LENGTH);
        if !body.is_empty() {
            parts
                .headers
                .insert(CONTENT_LENGTH, HeaderValue::from(body.len()));
        }
        let request = Request::from_parts(parts, full(body));
        match self.inner.client.request(request).await {
            Ok(response) => {
                let (mut parts, body) = response.into_parts();
                strip_hop_by_hop(&mut parts.headers);
                Response::from_parts(parts, body.boxed())
            }
            Err(_) => json(
                StatusCode::BAD_GATEWAY,
                &serde_json::json!({"status": "error", "message": "Backend unavailable"}),
            ),
        }
    }
}

/// Reads a whole body within `limit`; a declared length over it is refused
/// before a byte is read.
async fn read_body(headers: &HeaderMap, body: Incoming, limit: usize) -> Result<Bytes, Refusal> {
    let declared = headers
        .get_all(CONTENT_LENGTH)
        .iter()
        .map(|value| {
            value
                .to_str()
                .ok()
                .and_then(|text| text.trim().parse::<u64>().ok())
        })
        .collect::<Vec<_>>();
    if declared.iter().any(Option::is_none) || declared.len() > 1 {
        return Err(policy::BODY_UNREADABLE);
    }
    if declared
        .first()
        .copied()
        .flatten()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(policy::BODY_TOO_LARGE);
    }
    match Limited::new(body, limit).collect().await {
        Ok(collected) => Ok(collected.to_bytes()),
        Err(error)
            if error
                .downcast_ref::<http_body_util::LengthLimitError>()
                .is_some() =>
        {
            Err(policy::BODY_TOO_LARGE)
        }
        Err(_) => Err(policy::BODY_UNREADABLE),
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        })
}

fn is_upgrade(headers: &HeaderMap) -> bool {
    headers.contains_key(UPGRADE)
        || headers
            .get_all(CONNECTION)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
}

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
        headers.remove(*name);
    }
}

/// The strict answer headers. `api` answers are never stored.
fn harden(headers: &mut HeaderMap, api: bool) {
    let cors: Vec<HeaderName> = headers
        .keys()
        .filter(|name| name.as_str().starts_with("access-control-"))
        .cloned()
        .collect();
    for name in cors {
        headers.remove(name);
    }
    headers.remove("server");
    headers.remove("x-powered-by");
    let set = |headers: &mut HeaderMap, name: &'static str, value: &'static str| {
        headers.insert(name, HeaderValue::from_static(value));
    };
    set(headers, "x-content-type-options", "nosniff");
    set(headers, "x-frame-options", "DENY");
    set(headers, "referrer-policy", "no-referrer");
    set(headers, "cross-origin-opener-policy", "same-origin");
    set(headers, "cross-origin-resource-policy", "same-origin");
    if !headers.contains_key("permissions-policy") {
        set(
            headers,
            "permissions-policy",
            "camera=(), microphone=(self), geolocation=()",
        );
    }
    if !headers.contains_key("content-security-policy") {
        set(headers, "content-security-policy", LOCKED_CSP);
    }
    if api {
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
}

fn full(bytes: Bytes) -> Body {
    Full::new(bytes).map_err(|never| match never {}).boxed()
}

fn json(status: StatusCode, value: &serde_json::Value) -> Response<Body> {
    let mut text = serde_json::to_vec(value).unwrap_or_default();
    text.push(b'\n');
    let mut response = Response::new(full(Bytes::from(text)));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response
}

/// A refusal in the engine's error shape, with its stable code.
#[must_use]
pub fn refused(refusal: Refusal) -> Response<Body> {
    json(
        refusal.status,
        &serde_json::json!({
            "status": "error",
            "code": refusal.code,
            "message": refusal.message,
        }),
    )
}

#[cfg(test)]
mod tests;
