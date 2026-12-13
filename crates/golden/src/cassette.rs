//! The cassette: one JSON object per line, one line per exchange.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

use anyhow::{Context, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Bodies larger than this that are not JSON or text are stored as a digest.
pub const MAX_STORED_BINARY: usize = 64 * 1024;

/// A message body as stored in a cassette.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Body {
    /// No body.
    #[default]
    Empty,
    /// A JSON document.
    Json(serde_json::Value),
    /// UTF-8 text that is not JSON.
    Text(String),
    /// Small binary content.
    Base64(String),
    /// Large binary content, kept as its length and SHA-256.
    Omitted { bytes: usize, sha256: String },
}

impl Body {
    /// Classifies raw bytes the way the recorder stores them.
    pub fn from_bytes(bytes: &[u8], content_type: Option<&str>) -> Self {
        if bytes.is_empty() {
            return Self::Empty;
        }
        let looks_json = content_type.is_some_and(|value| value.contains("json"))
            || matches!(bytes.first(), Some(b'{' | b'['));
        if looks_json && let Ok(value) = serde_json::from_slice(bytes) {
            return Self::Json(value);
        }
        match std::str::from_utf8(bytes) {
            Ok(text) if text.len() <= MAX_STORED_BINARY * 4 => Self::Text(text.to_owned()),
            _ if bytes.len() <= MAX_STORED_BINARY => {
                Self::Base64(base64::engine::general_purpose::STANDARD.encode(bytes))
            }
            _ => Self::Omitted {
                bytes: bytes.len(),
                sha256: sha256_hex(bytes),
            },
        }
    }

    /// The bytes to send when the body is replayed.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        Ok(match self {
            Self::Empty | Self::Omitted { .. } => Vec::new(),
            Self::Json(value) => serde_json::to_vec(value)?,
            Self::Text(text) => text.clone().into_bytes(),
            Self::Base64(data) => base64::engine::general_purpose::STANDARD.decode(data)?,
        })
    }

    /// True when the body holds nothing.
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }
}

/// Lower-case hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// An HTTP request as recorded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub method: String,
    /// Path and query, as sent.
    pub path: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Body::is_empty")]
    pub body: Body,
}

/// An HTTP response as recorded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub status: u16,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Body::is_empty")]
    pub body: Body,
}

/// Which side sent a WebSocket frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Client,
    Server,
}

/// One WebSocket message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub dir: Direction,
    /// Milliseconds since the socket opened.
    pub at_ms: u64,
    pub body: Body,
}

/// What happened in one exchange.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    Http {
        request: Request,
        response: Response,
    },
    Websocket {
        path: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        headers: BTreeMap<String, String>,
        frames: Vec<Frame>,
        /// How long the socket stayed open, in milliseconds.
        duration_ms: u64,
    },
}

/// One recorded exchange.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Exchange {
    /// Order in which the request arrived at the recorder.
    pub seq: u64,
    /// Milliseconds since recording started.
    pub at_ms: u64,
    #[serde(flatten)]
    pub kind: Kind,
}

/// Reads a cassette, sorted by arrival order.
pub fn read(path: &Path) -> Result<Vec<Exchange>> {
    let file = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut exchanges = Vec::new();
    for (index, line) in BufReader::new(file).lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let exchange: Exchange = serde_json::from_str(&line)
            .with_context(|| format!("{} line {}", path.display(), index + 1))?;
        exchanges.push(exchange);
    }
    exchanges.sort_by_key(|exchange| exchange.seq);
    Ok(exchanges)
}

/// Appends one exchange as a line and flushes it, so an interrupted
/// recording keeps everything finished so far.
pub fn append(writer: &mut impl Write, exchange: &Exchange) -> Result<()> {
    serde_json::to_writer(&mut *writer, exchange)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bodies_are_classified_by_content() {
        assert_eq!(Body::from_bytes(b"", None), Body::Empty);
        assert!(matches!(
            Body::from_bytes(br#"{"a":1}"#, Some("application/json")),
            Body::Json(_)
        ));
        assert_eq!(
            Body::from_bytes(b"hello", Some("text/plain")),
            Body::Text("hello".into())
        );
        assert!(matches!(
            Body::from_bytes(&[0xff, 0x00], None),
            Body::Base64(_)
        ));
        let big = vec![0xffu8; MAX_STORED_BINARY + 1];
        assert!(matches!(Body::from_bytes(&big, None), Body::Omitted { .. }));
    }

    #[test]
    fn exchanges_round_trip_through_a_line() {
        let exchange = Exchange {
            seq: 3,
            at_ms: 10,
            kind: Kind::Http {
                request: Request {
                    method: "GET".into(),
                    path: "/api/x?y=1".into(),
                    headers: BTreeMap::new(),
                    body: Body::Empty,
                },
                response: Response {
                    status: 200,
                    headers: BTreeMap::new(),
                    body: Body::Json(serde_json::json!({"ok": true})),
                },
            },
        };
        let mut buffer = Vec::new();
        append(&mut buffer, &exchange).unwrap();
        let line = String::from_utf8(buffer).unwrap();
        assert_eq!(
            serde_json::from_str::<Exchange>(line.trim()).unwrap(),
            exchange
        );
    }
}
