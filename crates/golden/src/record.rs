//! The recorder: a reverse proxy that writes every exchange to a cassette.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http::{HeaderMap, HeaderValue, Request as HttpRequest, Response as HttpResponse, StatusCode};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::{Mutex, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

use crate::cassette::{self, Body, Direction, Exchange, Frame, Kind, Request, Response};
use crate::scrub::Scrubber;

/// Request headers worth keeping in a cassette.
pub const REQUEST_HEADERS: &[&str] = &[
    "accept",
    "authorization",
    "content-type",
    "cookie",
    "sec-websocket-protocol",
    "x-api-key",
    "x-csrf-token",
    "x-requested-with",
];

/// Response headers worth keeping in a cassette.
pub const RESPONSE_HEADERS: &[&str] = &["content-type", "location", "set-cookie"];

/// Headers that belong to one connection and are never forwarded.
const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
    "content-length",
];

/// How the recorder is set up.
#[derive(Debug, Clone)]
pub struct Options {
    pub listen: SocketAddr,
    /// Base URL of the server being recorded, like `http://127.0.0.1:5100`.
    pub upstream: String,
    pub out: PathBuf,
}

struct State {
    upstream: http::Uri,
    client: Client<HttpConnector, Full<Bytes>>,
    started: Instant,
    seq: AtomicU64,
    sink: Mutex<Sink>,
}

struct Sink {
    file: tokio::fs::File,
    scrubber: Scrubber,
    count: usize,
}

impl State {
    fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Scrubs an exchange and appends it to the cassette.
    async fn write(&self, mut exchange: Exchange) -> Result<()> {
        let mut sink = self.sink.lock().await;
        match &mut exchange.kind {
            Kind::Http { request, response } => {
                sink.scrubber.scrub_request(request);
                sink.scrubber.scrub_response(response);
            }
            Kind::Websocket {
                path,
                headers,
                frames,
                ..
            } => {
                *path = sink.scrubber.scrub_path(path);
                sink.scrubber.scrub_request_headers(headers);
                for frame in frames {
                    match frame.dir {
                        Direction::Client => sink.scrubber.scrub_client_frame(&mut frame.body),
                        Direction::Server => sink.scrubber.scrub_server_frame(&mut frame.body),
                    }
                }
            }
        }
        let mut line = Vec::new();
        cassette::append(&mut line, &exchange)?;
        sink.file.write_all(&line).await?;
        sink.file.flush().await?;
        sink.count += 1;
        Ok(())
    }
}

/// A running recorder.
pub struct Recorder {
    /// Where it listens; useful when `listen` asked for port 0.
    pub addr: SocketAddr,
    shutdown: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
    state: Arc<State>,
}

impl Recorder {
    /// Starts listening and recording.
    pub async fn start(options: Options) -> Result<Self> {
        let upstream: http::Uri = options
            .upstream
            .parse()
            .with_context(|| format!("upstream {:?} is not a URL", options.upstream))?;
        if upstream.scheme_str() != Some("http") {
            return Err(anyhow!("upstream must be an http:// URL"));
        }
        if let Some(parent) = options.out.parent().filter(|p| !p.as_os_str().is_empty()) {
            tokio::fs::create_dir_all(parent).await?;
        }
        let file = tokio::fs::File::create(&options.out)
            .await
            .with_context(|| format!("creating {}", options.out.display()))?;
        let listener = TcpListener::bind(options.listen)
            .await
            .with_context(|| format!("listening on {}", options.listen))?;
        let addr = listener.local_addr()?;
        let state = Arc::new(State {
            upstream,
            client: Client::builder(TokioExecutor::new()).build_http(),
            started: Instant::now(),
            seq: AtomicU64::new(0),
            sink: Mutex::new(Sink {
                file,
                scrubber: Scrubber::default(),
                count: 0,
            }),
        });
        let (shutdown, mut stop) = watch::channel(false);
        let accept_state = Arc::clone(&state);
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop.changed() => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { continue };
                        let state = Arc::clone(&accept_state);
                        tokio::spawn(async move {
                            let service = service_fn(move |request| {
                                let state = Arc::clone(&state);
                                async move { Ok::<_, std::convert::Infallible>(handle(state, request).await) }
                            });
                            let connection = hyper::server::conn::http1::Builder::new()
                                .serve_connection(TokioIo::new(stream), service)
                                .with_upgrades();
                            let _ = connection.await;
                        });
                    }
                }
            }
        });
        Ok(Self {
            addr,
            shutdown,
            task,
            state,
        })
    }

    /// Stops accepting connections and returns how many exchanges were written.
    /// Exchanges still in flight finish writing on their own.
    pub async fn stop(self) -> usize {
        let _ = self.shutdown.send(true);
        let _ = self.task.await;
        // Give in-flight sockets a moment to finish their last write.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        self.state.sink.lock().await.count
    }
}

/// What the recorder answers with: whole bodies, or a stream passed through.
type ProxyBody = BoxBody<Bytes, hyper::Error>;

fn full(bytes: Bytes) -> ProxyBody {
    Full::new(bytes).map_err(|never| match never {}).boxed()
}

/// True for a response that streams until the client leaves.
pub fn is_event_stream(content_type: Option<&str>) -> bool {
    content_type.is_some_and(|value| value.trim_start().starts_with("text/event-stream"))
}

fn plain(status: StatusCode, text: &str) -> HttpResponse<ProxyBody> {
    let mut response = HttpResponse::new(full(Bytes::from(text.to_owned())));
    *response.status_mut() = status;
    response
}

fn kept_request_headers(headers: &HeaderMap) -> BTreeMap<String, String> {
    REQUEST_HEADERS
        .iter()
        .filter_map(|name| {
            let values: Vec<&str> = headers
                .get_all(*name)
                .iter()
                .filter_map(|value| value.to_str().ok())
                .collect();
            (!values.is_empty()).then(|| ((*name).to_owned(), values.join(", ")))
        })
        .collect()
}

fn kept_response_headers(headers: &HeaderMap) -> BTreeMap<String, Vec<String>> {
    RESPONSE_HEADERS
        .iter()
        .filter_map(|name| {
            let values: Vec<String> = headers
                .get_all(*name)
                .iter()
                .filter_map(|value| value.to_str().ok().map(str::to_owned))
                .collect();
            (!values.is_empty()).then(|| ((*name).to_owned(), values))
        })
        .collect()
}

fn is_websocket_upgrade(request: &HttpRequest<Incoming>) -> bool {
    request
        .headers()
        .get(http::header::UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
}

async fn handle(state: Arc<State>, request: HttpRequest<Incoming>) -> HttpResponse<ProxyBody> {
    let seq = state.seq.fetch_add(1, Ordering::SeqCst);
    let at_ms = state.elapsed_ms();
    let result = if is_websocket_upgrade(&request) {
        websocket(Arc::clone(&state), seq, at_ms, request).await
    } else {
        http(Arc::clone(&state), seq, at_ms, request).await
    };
    result.unwrap_or_else(|error| {
        plain(
            StatusCode::BAD_GATEWAY,
            &format!("golden recorder: {error:#}"),
        )
    })
}

fn upstream_uri(state: &State, path: &str, scheme: &str) -> Result<http::Uri> {
    let authority = state
        .upstream
        .authority()
        .ok_or_else(|| anyhow!("upstream has no host"))?;
    let base = state.upstream.path().trim_end_matches('/');
    Ok(format!("{scheme}://{authority}{base}{path}").parse()?)
}

async fn http(
    state: Arc<State>,
    seq: u64,
    at_ms: u64,
    request: HttpRequest<Incoming>,
) -> Result<HttpResponse<ProxyBody>> {
    let (parts, body) = request.into_parts();
    let path = parts
        .uri
        .path_and_query()
        .map_or_else(|| "/".to_owned(), ToString::to_string);
    let body = body.collect().await?.to_bytes();

    let mut forward = HttpRequest::builder()
        .method(parts.method.clone())
        .uri(upstream_uri(&state, &path, "http")?);
    for (name, value) in &parts.headers {
        if !HOP_BY_HOP.contains(&name.as_str()) {
            forward = forward.header(name, value);
        }
    }
    let upstream_response = state
        .client
        .request(forward.body(Full::new(body.clone()))?)
        .await?;
    let (response_parts, response_body) = upstream_response.into_parts();
    let streaming = is_event_stream(
        response_parts
            .headers
            .get(http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
    );
    // An event stream never ends on its own: pass it through and record
    // only that it was opened. Its events are not part of the contract yet.
    let (response_bytes, passthrough) = if streaming {
        (Bytes::new(), Some(response_body.boxed()))
    } else {
        (response_body.collect().await?.to_bytes(), None)
    };

    let request_type = parts
        .headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok());
    let response_type = response_parts
        .headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok());
    let exchange = Exchange {
        seq,
        at_ms,
        kind: Kind::Http {
            request: Request {
                method: parts.method.to_string(),
                path,
                headers: kept_request_headers(&parts.headers),
                body: Body::from_bytes(&body, request_type),
            },
            response: Response {
                status: response_parts.status.as_u16(),
                headers: kept_response_headers(&response_parts.headers),
                body: Body::from_bytes(&response_bytes, response_type),
            },
        },
    };
    state.write(exchange).await?;

    let mut response = HttpResponse::new(passthrough.unwrap_or_else(|| full(response_bytes)));
    *response.status_mut() = response_parts.status;
    for (name, value) in &response_parts.headers {
        if !HOP_BY_HOP.contains(&name.as_str()) {
            response.headers_mut().append(name, value.clone());
        }
    }
    Ok(response)
}

fn frame_body(message: &Message) -> Option<Body> {
    match message {
        Message::Text(text) => Some(Body::from_bytes(text.as_bytes(), Some("application/json"))),
        Message::Binary(bytes) => Some(Body::from_bytes(bytes, None)),
        _ => None,
    }
}

async fn websocket(
    state: Arc<State>,
    seq: u64,
    at_ms: u64,
    mut request: HttpRequest<Incoming>,
) -> Result<HttpResponse<ProxyBody>> {
    let path = request
        .uri()
        .path_and_query()
        .map_or_else(|| "/".to_owned(), ToString::to_string);
    let key = request
        .headers()
        .get("sec-websocket-key")
        .ok_or_else(|| anyhow!("WebSocket upgrade without a key"))?
        .clone();

    // Connect upstream first, so the client gets the protocol it chose.
    let mut upstream_request = upstream_uri(&state, &path, "ws")?
        .to_string()
        .into_client_request()?;
    for name in [
        "cookie",
        "authorization",
        "sec-websocket-protocol",
        "origin",
        "x-api-key",
    ] {
        if let Some(value) = request.headers().get(name) {
            upstream_request.headers_mut().insert(name, value.clone());
        }
    }
    let (upstream, upstream_response) = tokio_tungstenite::connect_async(upstream_request).await?;
    let protocol = upstream_response
        .headers()
        .get("sec-websocket-protocol")
        .cloned();
    let headers = kept_request_headers(request.headers());

    let upgrade = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        let Ok(upgraded) = upgrade.await else { return };
        let client = tokio_tungstenite::WebSocketStream::from_raw_socket(
            TokioIo::new(upgraded),
            Role::Server,
            None,
        )
        .await;
        let opened = Instant::now();
        let frames = Arc::new(std::sync::Mutex::new(Vec::<Frame>::new()));
        let (mut client_tx, mut client_rx) = client.split();
        let (mut upstream_tx, mut upstream_rx) = upstream.split();
        let stamp = move || u64::try_from(opened.elapsed().as_millis()).unwrap_or(u64::MAX);

        let client_frames = Arc::clone(&frames);
        let to_upstream = async move {
            while let Some(Ok(message)) = client_rx.next().await {
                if let Some(body) = frame_body(&message)
                    && let Ok(mut frames) = client_frames.lock()
                {
                    frames.push(Frame {
                        dir: Direction::Client,
                        at_ms: stamp(),
                        body,
                    });
                }
                let closing = message.is_close();
                if upstream_tx.send(message).await.is_err() || closing {
                    break;
                }
            }
            let _ = upstream_tx.close().await;
        };
        let server_frames = Arc::clone(&frames);
        let to_client = async move {
            while let Some(Ok(message)) = upstream_rx.next().await {
                if let Some(body) = frame_body(&message)
                    && let Ok(mut frames) = server_frames.lock()
                {
                    frames.push(Frame {
                        dir: Direction::Server,
                        at_ms: stamp(),
                        body,
                    });
                }
                let closing = message.is_close();
                if client_tx.send(message).await.is_err() || closing {
                    break;
                }
            }
            let _ = client_tx.close().await;
        };
        tokio::select! {
            () = to_upstream => {},
            () = to_client => {},
        }
        let frames = frames
            .lock()
            .map(|frames| frames.clone())
            .unwrap_or_default();
        let exchange = Exchange {
            seq,
            at_ms,
            kind: Kind::Websocket {
                path,
                headers,
                frames,
                duration_ms: stamp(),
            },
        };
        if let Err(error) = state.write(exchange).await {
            eprintln!("golden recorder: could not write a WebSocket exchange: {error:#}");
        }
    });

    let mut response = HttpResponse::new(full(Bytes::new()));
    *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let headers = response.headers_mut();
    headers.insert(
        http::header::CONNECTION,
        HeaderValue::from_static("upgrade"),
    );
    headers.insert(http::header::UPGRADE, HeaderValue::from_static("websocket"));
    headers.insert(
        "sec-websocket-accept",
        HeaderValue::from_str(&derive_accept_key(key.as_bytes()))?,
    );
    if let Some(protocol) = protocol {
        headers.insert("sec-websocket-protocol", protocol);
    }
    Ok(response)
}
