//! The replayer: sends a cassette's requests to a server and compares what
//! comes back with what was recorded.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http::Request as HttpRequest;
use http_body_util::{BodyExt, Full};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde_json::Value;
use similar::TextDiff;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::cassette::{Body, Direction, Exchange, Frame, Kind, Request, Response};
use crate::normalize::{Rules, mask_text, shape};
use crate::scrub::{Env, Missing, whole_placeholder};

/// How a replay is set up.
#[derive(Debug, Clone)]
pub struct Options {
    /// Base URL of the server under test, like `http://127.0.0.1:5100`.
    pub target: String,
    pub rules: Rules,
    pub secrets: Vec<(String, String)>,
    /// The longest a WebSocket is kept open after its last recorded frame.
    pub websocket_wait: Duration,
}

/// What happened to one exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Same,
    /// The response differs; holds a readable diff.
    Differs(String),
    /// The exchange could not be replayed; holds the reason.
    Skipped(String),
    /// `golden.toml` says not to replay this route.
    Ignored,
}

/// One replayed exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub seq: u64,
    /// `GET /path` or `WS /path`.
    pub label: String,
    pub verdict: Verdict,
}

/// A whole replay.
#[derive(Debug, Clone, Default)]
pub struct Report {
    pub outcomes: Vec<Outcome>,
}

impl Report {
    pub fn same(&self) -> usize {
        self.count(|verdict| matches!(verdict, Verdict::Same))
    }

    pub fn differs(&self) -> usize {
        self.count(|verdict| matches!(verdict, Verdict::Differs(_)))
    }

    pub fn skipped(&self) -> usize {
        self.count(|verdict| matches!(verdict, Verdict::Skipped(_)))
    }

    pub fn ignored(&self) -> usize {
        self.count(|verdict| matches!(verdict, Verdict::Ignored))
    }

    fn count(&self, pick: impl Fn(&Verdict) -> bool) -> usize {
        self.outcomes
            .iter()
            .filter(|outcome| pick(&outcome.verdict))
            .count()
    }

    /// A readable report: one line per exchange, diffs underneath.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for outcome in &self.outcomes {
            let mark = match &outcome.verdict {
                Verdict::Same => "ok  ",
                Verdict::Differs(_) => "DIFF",
                Verdict::Skipped(_) => "skip",
                Verdict::Ignored => "-   ",
            };
            let _ = writeln!(out, "{mark} #{} {}", outcome.seq, outcome.label);
            match &outcome.verdict {
                Verdict::Differs(diff) => {
                    for line in diff.lines() {
                        let _ = writeln!(out, "       {line}");
                    }
                }
                Verdict::Skipped(reason) => {
                    let _ = writeln!(out, "       {reason}");
                }
                Verdict::Same | Verdict::Ignored => {}
            }
        }
        let _ = writeln!(
            out,
            "\n{} same, {} different, {} skipped, {} ignored",
            self.same(),
            self.differs(),
            self.skipped(),
            self.ignored()
        );
        out
    }
}

/// Replays every exchange in order.
pub async fn replay(exchanges: &[Exchange], options: &Options) -> Result<Report> {
    let target: http::Uri = options
        .target
        .parse()
        .with_context(|| format!("target {:?} is not a URL", options.target))?;
    if target.scheme_str() != Some("http") {
        return Err(anyhow!("target must be an http:// URL"));
    }
    let base = options.target.trim_end_matches('/').to_owned();
    let client: Client<HttpConnector, Full<Bytes>> =
        Client::builder(TokioExecutor::new()).build_http();
    let mut env = Env::with_secrets(options.secrets.iter().cloned());
    let mut report = Report::default();

    for exchange in exchanges {
        let outcome = match &exchange.kind {
            Kind::Http { request, response } => {
                let label = format!("{} {}", request.method, request.path);
                let verdict = if options.rules.skips(&request.method, &request.path) {
                    Verdict::Ignored
                } else {
                    replay_http(&client, &base, &mut env, &options.rules, request, response).await
                };
                Outcome {
                    seq: exchange.seq,
                    label,
                    verdict,
                }
            }
            Kind::Websocket {
                path,
                headers,
                frames,
                duration_ms: _,
            } => {
                let label = format!("WS {path}");
                let verdict = if options.rules.skips("WS", path) {
                    Verdict::Ignored
                } else {
                    // Wait the full allowance, not the recorded duration: a
                    // fresh backend may answer more slowly than the recorded
                    // one did. The replay stops early once every recorded
                    // message kind has arrived.
                    replay_websocket(&base, &env, path, headers, frames, options.websocket_wait)
                        .await
                };
                Outcome {
                    seq: exchange.seq,
                    label,
                    verdict,
                }
            }
        };
        report.outcomes.push(outcome);
    }
    Ok(report)
}

fn missing(reason: &Missing) -> Verdict {
    Verdict::Skipped(format!(
        "needs {} (set it with --secret or FLINT_GOLDEN_SECRET_*, or record the step that hands it out)",
        reason.0
    ))
}

/// A request with its placeholders filled: path, headers and body.
type RenderedRequest = (String, Vec<(String, String)>, Vec<u8>);

async fn replay_http(
    client: &Client<HttpConnector, Full<Bytes>>,
    base: &str,
    env: &mut Env,
    rules: &Rules,
    request: &Request,
    recorded: &Response,
) -> Verdict {
    let rendered = (|| -> Result<RenderedRequest, Missing> {
        let path = env.render(&request.path)?;
        let headers = request
            .headers
            .iter()
            .map(|(name, value)| Ok((name.clone(), env.render(value)?)))
            .collect::<Result<Vec<_>, Missing>>()?;
        let body = env
            .render_body(&request.body)?
            .to_bytes()
            .unwrap_or_default();
        Ok((path, headers, body))
    })();
    let (path, headers, body) = match rendered {
        Ok(parts) => parts,
        Err(reason) => return missing(&reason),
    };

    let recorded_stream = recorded
        .headers
        .get("content-type")
        .and_then(|values| values.first())
        .is_some_and(|value| crate::record::is_event_stream(Some(value)));
    if recorded_stream {
        return Verdict::Skipped("event streams are passed through but not replayed yet".into());
    }

    let mut builder = HttpRequest::builder()
        .method(request.method.as_str())
        .uri(format!("{base}{path}"));
    for (name, value) in &headers {
        builder = builder.header(name, value);
    }
    let sent = match builder.body(Full::new(Bytes::from(body))) {
        Ok(sent) => sent,
        Err(error) => return Verdict::Skipped(format!("could not build the request: {error}")),
    };
    let response = match client.request(sent).await {
        Ok(response) => response,
        Err(error) => return Verdict::Differs(format!("request failed: {error}")),
    };
    let (parts, body) = response.into_parts();
    let bytes = match body.collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(error) => return Verdict::Differs(format!("reading the response failed: {error}")),
    };
    let content_type = parts
        .headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    let actual = Body::from_bytes(&bytes, content_type);
    let cookies: Vec<String> = parts
        .headers
        .get_all(http::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok().map(str::to_owned))
        .collect();
    env.learn(recorded, &actual, &cookies);

    let recorded_type = recorded
        .headers
        .get("content-type")
        .and_then(|values| values.first())
        .map(String::as_str);
    let expected = canonical(
        rules,
        request,
        recorded.status,
        recorded_type,
        &recorded.body,
        None,
    );
    let got = canonical(
        rules,
        request,
        parts.status.as_u16(),
        content_type,
        &actual,
        Some(&recorded.body),
    );
    compare(&expected, &got)
}

fn mime(content_type: Option<&str>) -> String {
    content_type
        .and_then(|value| value.split(';').next())
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default()
}

/// Puts the bind and redacted placeholders from the recording back where
/// they were, so a fresh token or recovery code compares equal to the
/// recorded one.
fn restore_binds(recorded: &Value, actual: &Value) -> Value {
    match (recorded, actual) {
        (Value::String(placeholder), Value::String(_))
            if whole_placeholder(placeholder)
                .is_some_and(|(kind, _)| kind == "bind" || kind == "redacted") =>
        {
            recorded.clone()
        }
        (Value::String(placeholder), _)
            if whole_placeholder(placeholder).is_some_and(|(kind, _)| kind == "redacted") =>
        {
            recorded.clone()
        }
        (Value::Object(recorded), Value::Object(actual)) => Value::Object(
            actual
                .iter()
                .map(|(key, item)| {
                    let restored = match recorded.get(key) {
                        Some(expected) => restore_binds(expected, item),
                        None => item.clone(),
                    };
                    (key.clone(), restored)
                })
                .collect(),
        ),
        (Value::Array(recorded), Value::Array(actual)) => Value::Array(
            actual
                .iter()
                .enumerate()
                .map(|(index, item)| match recorded.get(index) {
                    Some(expected) => restore_binds(expected, item),
                    None => item.clone(),
                })
                .collect(),
        ),
        _ => actual.clone(),
    }
}

/// The text two responses are compared by.
fn canonical(
    rules: &Rules,
    request: &Request,
    status: u16,
    content_type: Option<&str>,
    body: &Body,
    recorded: Option<&Body>,
) -> String {
    let body = match (body, recorded) {
        (Body::Json(actual), Some(Body::Json(expected))) => {
            let restored = restore_binds(expected, actual);
            pretty(&rules.normalize(&request.method, &request.path, &restored))
        }
        (Body::Json(value), _) => pretty(&rules.normalize(&request.method, &request.path, value)),
        (Body::Text(text), _) => mask_text(text),
        (Body::Base64(data), _) => format!("<{} base64 characters>\n{data}", data.len()),
        (Body::Omitted { bytes, sha256 }, _) => format!("<{bytes} bytes, sha256 {sha256}>"),
        (Body::Empty, _) => String::new(),
    };
    format!(
        "status {status}\ncontent-type {}\n\n{body}\n",
        mime(content_type)
    )
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

fn compare(expected: &str, actual: &str) -> Verdict {
    if expected == actual {
        return Verdict::Same;
    }
    let diff = TextDiff::from_lines(expected, actual)
        .unified_diff()
        .context_radius(3)
        .header("recorded", "replayed")
        .to_string();
    Verdict::Differs(diff)
}

/// The shape of one WebSocket message, for comparing streams whose values
/// move (prices, clocks) but whose kinds of message should not.
fn frame_signature(body: &Body) -> String {
    match body {
        Body::Json(value) => serde_json::to_string(&shape(value)).unwrap_or_default(),
        Body::Text(_) => "<text>".into(),
        Body::Base64(_) | Body::Omitted { .. } => "<binary>".into(),
        Body::Empty => "<empty>".into(),
    }
}

async fn replay_websocket(
    base: &str,
    env: &Env,
    path: &str,
    headers: &std::collections::BTreeMap<String, String>,
    frames: &[Frame],
    wait: Duration,
) -> Verdict {
    let rendered = (|| -> Result<_, Missing> {
        let path = env.render(path)?;
        let headers = headers
            .iter()
            .map(|(name, value)| Ok((name.clone(), env.render(value)?)))
            .collect::<Result<Vec<_>, Missing>>()?;
        let sends = frames
            .iter()
            .filter(|frame| frame.dir == Direction::Client)
            .map(|frame| Ok((frame.at_ms, env.render_body(&frame.body)?)))
            .collect::<Result<Vec<_>, Missing>>()?;
        Ok((path, headers, sends))
    })();
    let (path, headers, sends) = match rendered {
        Ok(parts) => parts,
        Err(reason) => return missing(&reason),
    };

    let url = format!("ws{}{path}", base.trim_start_matches("http"));
    let mut request = match url.as_str().into_client_request() {
        Ok(request) => request,
        Err(error) => return Verdict::Skipped(format!("bad WebSocket URL: {error}")),
    };
    for (name, value) in headers {
        if let (Ok(name), Ok(value)) = (
            http::HeaderName::from_bytes(name.as_bytes()),
            http::HeaderValue::from_str(&value),
        ) {
            request.headers_mut().insert(name, value);
        }
    }
    let socket = match tokio_tungstenite::connect_async(request).await {
        Ok((socket, _)) => socket,
        Err(error) => return Verdict::Differs(format!("WebSocket connect failed: {error}")),
    };
    let (mut tx, mut rx) = socket.split();
    let opened = Instant::now();
    let last_send = sends.last().map_or(0, |(at_ms, _)| *at_ms);

    let sender = async {
        for (at_ms, body) in sends {
            let due = Duration::from_millis(at_ms);
            if let Some(left) = due.checked_sub(opened.elapsed()) {
                tokio::time::sleep(left).await;
            }
            let message = match body {
                Body::Json(value) => Message::text(value.to_string()),
                Body::Text(text) => Message::text(text),
                other => Message::binary(other.to_bytes().unwrap_or_default()),
            };
            if tx.send(message).await.is_err() {
                break;
            }
        }
        tx
    };
    let deadline = Duration::from_millis(last_send) + wait;
    let expected: BTreeSet<String> = frames
        .iter()
        .filter(|frame| frame.dir == Direction::Server)
        .map(|frame| frame_signature(&frame.body))
        .collect();
    let receiver = async {
        let mut seen = BTreeSet::new();
        loop {
            // Every recorded kind has arrived, so nothing later can change
            // the verdict: stop instead of waiting out the allowance.
            if expected.is_subset(&seen) {
                break;
            }
            let left = deadline.saturating_sub(opened.elapsed());
            match tokio::time::timeout(left, rx.next()).await {
                Ok(Some(Ok(message))) => {
                    let body = match &message {
                        Message::Text(text) => {
                            Body::from_bytes(text.as_bytes(), Some("application/json"))
                        }
                        Message::Binary(bytes) => Body::from_bytes(bytes, None),
                        Message::Close(_) => break,
                        _ => continue,
                    };
                    seen.insert(frame_signature(&body));
                }
                _ => break,
            }
        }
        seen
    };
    let (mut tx, seen) = tokio::join!(sender, receiver);
    let _ = tx.close().await;

    let lost: Vec<&String> = expected.difference(&seen).collect();
    if lost.is_empty() {
        Verdict::Same
    } else {
        let mut diff = String::from("message kinds the server sent when recorded but not now:\n");
        for signature in lost {
            let _ = writeln!(diff, "- {signature}");
        }
        let new: Vec<&String> = seen.difference(&expected).collect();
        if !new.is_empty() {
            diff.push_str("message kinds it sends now instead:\n");
            for signature in new {
                let _ = writeln!(diff, "+ {signature}");
            }
        }
        Verdict::Differs(diff)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fresh_tokens_compare_equal_to_recorded_binds() {
        let recorded = json!({"data": {"token": "${bind:token}", "user": "demo"}});
        let actual = json!({"data": {"token": "new-token", "user": "demo"}});
        assert_eq!(restore_binds(&recorded, &actual), recorded);
        let changed = json!({"data": {"token": "new-token", "user": "other"}});
        assert_ne!(restore_binds(&recorded, &changed), recorded);
    }

    #[test]
    fn differences_come_with_a_diff() {
        let Verdict::Differs(diff) = compare("status 200\n", "status 500\n") else {
            panic!("expected a difference");
        };
        assert!(diff.contains("-status 200"));
        assert!(diff.contains("+status 500"));
        assert_eq!(compare("same\n", "same\n"), Verdict::Same);
    }
}
