//! Pieces the data and RAG routes share: multipart forms with text fields
//! and several files, a reader for Studio's event streams, the links Studio
//! signs for a file, and the plain answers (`{"ok": true}`, an empty 204).

use std::fmt;

use serde::Deserialize;
use serde_json::Value;

use crate::client::{AnswerError, BuildRefused, read};

/// A file name as a form part carries it: the last path step, with only
/// letters, digits, `.`, `_` and `-` kept and the rest written as `_`.
#[must_use]
pub fn form_file_name(file_name: &str) -> String {
    let last = file_name.rsplit(['/', '\\']).next().unwrap_or_default();
    last.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// The extension of `file_name`, lower case with its dot (`.pdf`), or
/// `None` when it has none.
#[must_use]
pub fn extension(file_name: &str) -> Option<String> {
    let name = form_file_name(file_name);
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() {
        return None;
    }
    Some(format!(".{}", ext.to_ascii_lowercase()))
}

enum Part<'a> {
    Text(&'a str, String),
    File(&'a str, String, &'a [u8]),
}

/// A multipart form built a part at a time.
#[derive(Default)]
pub(crate) struct Form<'a> {
    parts: Vec<Part<'a>>,
}

impl<'a> Form<'a> {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// A text field.
    pub(crate) fn text(mut self, name: &'a str, value: impl Into<String>) -> Self {
        self.parts.push(Part::Text(name, value.into()));
        self
    }

    /// A text field when there is a value.
    pub(crate) fn opt(self, name: &'a str, value: Option<String>) -> Self {
        match value {
            Some(value) => self.text(name, value),
            None => self,
        }
    }

    /// A file, named as [`form_file_name`] makes it.
    pub(crate) fn file(mut self, name: &'a str, file_name: &str, bytes: &'a [u8]) -> Self {
        self.parts
            .push(Part::File(name, form_file_name(file_name), bytes));
        self
    }

    /// The body and its content type.
    pub(crate) fn finish(self) -> (Vec<u8>, String) {
        let clashes = |boundary: &str| {
            self.parts.iter().any(|part| {
                let bytes: &[u8] = match part {
                    Part::Text(_, value) => value.as_bytes(),
                    Part::File(_, _, bytes) => bytes,
                };
                bytes
                    .windows(boundary.len())
                    .any(|window| window == boundary.as_bytes())
            })
        };
        let boundary = (0_u32..)
            .map(|n| format!("flinttrade-form-{n:08x}"))
            .find(|boundary| !clashes(boundary))
            .unwrap_or_default();
        let mut body = Vec::new();
        for part in &self.parts {
            body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            match part {
                Part::Text(name, value) => {
                    body.extend_from_slice(
                        format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n")
                            .as_bytes(),
                    );
                    body.extend_from_slice(value.as_bytes());
                }
                Part::File(name, file_name, bytes) => {
                    body.extend_from_slice(
                        format!(
                            "Content-Disposition: form-data; name=\"{name}\"; \
                             filename=\"{file_name}\"\r\n"
                        )
                        .as_bytes(),
                    );
                    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
                    body.extend_from_slice(bytes);
                }
            }
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        (body, format!("multipart/form-data; boundary={boundary}"))
    }
}

/// One event of a Studio event stream: its `id`, its `event` name and its
/// `data`, as sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// `id:`, when the stream numbers its events: the number to resume
    /// after.
    pub id: Option<u64>,
    /// `event:`, when the stream names its events.
    pub event: Option<String>,
    /// `data:`, its lines joined with `\n`.
    pub data: String,
}

impl Frame {
    /// The data read as `T`.
    ///
    /// # Errors
    ///
    /// [`AnswerError::Unreadable`] when it is not.
    pub fn parse<T: for<'de> Deserialize<'de>>(&self) -> Result<T, AnswerError> {
        serde_json::from_str(&self.data).map_err(|e| AnswerError::Unreadable(e.to_string()))
    }

    /// The `data: [DONE]` that ends the RAG streams.
    #[must_use]
    pub fn is_done(&self) -> bool {
        self.data == "[DONE]"
    }
}

/// Reads an event stream in any pieces: comment lines (keep-alives) are
/// skipped, and each blank line ends an event.
#[derive(Debug, Default)]
pub struct FrameReader {
    line: Vec<u8>,
    data: Vec<String>,
    id: Option<u64>,
    event: Option<String>,
    last_id: Option<u64>,
}

/// The longest line the reader holds before refusing the stream.
const LINE_LIMIT: usize = 16 * 1024 * 1024;

impl FrameReader {
    /// A reader at the start of a stream.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The last event id read: send it as `after` to pick the stream up
    /// again.
    #[must_use]
    pub const fn last_id(&self) -> Option<u64> {
        self.last_id
    }

    /// Takes the next bytes and returns the events they complete.
    ///
    /// # Errors
    ///
    /// [`AnswerError::Unreadable`] for a line that is not UTF-8 or longer
    /// than 16 MiB.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Frame>, AnswerError> {
        let mut out = Vec::new();
        for &byte in bytes {
            if byte != b'\n' {
                if self.line.len() >= LINE_LIMIT {
                    return Err(AnswerError::Unreadable(
                        "an event line is too long".to_owned(),
                    ));
                }
                self.line.push(byte);
                continue;
            }
            let mut line = std::mem::take(&mut self.line);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let line = String::from_utf8(line)
                .map_err(|_| AnswerError::Unreadable("an event line is not UTF-8".to_owned()))?;
            if line.is_empty() {
                if !self.data.is_empty() || self.event.is_some() {
                    let frame = Frame {
                        id: self.id.take(),
                        event: self.event.take(),
                        data: std::mem::take(&mut self.data).join("\n"),
                    };
                    if frame.id.is_some() {
                        self.last_id = frame.id;
                    }
                    out.push(frame);
                }
                self.id = None;
                self.event = None;
                continue;
            }
            if line.starts_with(':') {
                continue;
            }
            let (field, value) = line.split_once(':').unwrap_or((line.as_str(), ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "data" => self.data.push(value.to_owned()),
                "event" => self.event = Some(value.to_owned()),
                "id" => self.id = value.trim().parse().ok(),
                _ => {}
            }
        }
        Ok(out)
    }
}

/// A link Studio signed for one file, as its `file-url` or `stream-url`
/// answer gives it: a path under Studio's address with a short-lived
/// `token`. Opening it takes no key. Its `Debug` hides the token.
#[derive(Clone, PartialEq, Eq)]
pub struct SignedLink(String);

impl SignedLink {
    /// Takes a link from Studio's answer; `None` unless it is a path under
    /// `prefix` with a `token` in its query and nothing that would leave
    /// the route (`..`, a scheme, a host, control characters).
    #[must_use]
    pub fn new(link: &str, prefix: &str) -> Option<Self> {
        let (path, query) = link.split_once('?')?;
        // The owner's document token is `expiry..mac`, so `..` is only
        // refused in the path.
        let ok = path.starts_with(prefix)
            && link.len() <= 16 * 1024
            && !link.chars().any(|c| c.is_control() || c.is_whitespace())
            && !path.contains("..")
            && !path.contains("//")
            && !link.contains('#')
            && !link.contains('\\')
            && query.split('&').any(|pair| pair.starts_with("token="));
        ok.then(|| Self(link.to_owned()))
    }

    /// The path and query.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path, without the query.
    #[must_use]
    pub fn path(&self) -> &str {
        self.0.split_once('?').map_or(self.0.as_str(), |(p, _)| p)
    }
}

impl fmt::Debug for SignedLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SignedLink({}?token=(hidden))", self.path())
    }
}

/// `{"ok": true}`, which many of these routes answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Done {
    /// Always true on success.
    #[serde(default)]
    pub ok: bool,
}

/// Reads an answer whose body does not matter: a 204, or a success whose
/// body the caller reads itself (a file, a picture, a PDF).
///
/// # Errors
///
/// [`AnswerError`] for a status other than 2xx.
pub fn read_success(status: u16, body: &[u8]) -> Result<(), AnswerError> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    read::<Value>(status, body).map(|_| ())
}

/// Encodes `bytes` as standard base64 with padding, for the one route
/// (`POST /api/data-recipe/seed/inspect-upload`) that takes a file so.
#[must_use]
pub fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(TABLE[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Checks an id Studio takes in a path as letters, digits, `_` and `-`
/// only (recipe seed blocks and files).
pub(crate) fn safe_id(id: &str) -> Result<(), BuildRefused> {
    let ok = !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(BuildRefused::BadPart)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe]), "//4=");
    }

    #[test]
    fn frames_read_in_any_pieces() {
        let stream =
            b": keepalive\n\nid: 7\nevent: job.started\ndata: {\"a\":1}\n\ndata: [DONE]\n\n";
        let mut whole = FrameReader::new();
        let frames = whole.feed(stream).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].id, Some(7));
        assert_eq!(frames[0].event.as_deref(), Some("job.started"));
        assert!(frames[1].is_done());
        assert_eq!(whole.last_id(), Some(7));
        let mut bytewise = FrameReader::new();
        let mut again = Vec::new();
        for byte in stream {
            again.extend(bytewise.feed(&[*byte]).unwrap());
        }
        assert_eq!(again, frames);
    }

    #[test]
    fn a_form_boundary_never_occurs_in_a_part() {
        let (body, content_type) = Form::new()
            .text("block_id", "flinttrade-form-00000000")
            .file("file", "../a b.pdf", b"%PDF")
            .finish();
        let boundary = content_type.rsplit_once("boundary=").unwrap().1;
        assert_ne!(boundary, "flinttrade-form-00000000");
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("filename=\"a_b.pdf\""));
        assert!(text.ends_with(&format!("--{boundary}--\r\n")));
    }

    #[test]
    fn signed_links_stay_on_their_route() {
        let prefix = "/api/rag/documents/";
        assert!(
            SignedLink::new("/api/rag/documents/d1/file-signed?token=1.x.ab", prefix).is_some()
        );
        assert!(SignedLink::new("/api/rag/documents/d1/file-signed?token=1..ab", prefix).is_some());
        for bad in [
            "/api/rag/documents/d1/file-signed",
            "https://elsewhere.example/api/rag/documents/d1?token=1",
            "/api/rag/documents/../../x?token=1",
            "/api/library/items/stream?token=1",
            "/api/rag/documents/d1?token=1\nX: y",
        ] {
            assert!(SignedLink::new(bad, prefix).is_none(), "{bad}");
        }
        let link =
            SignedLink::new("/api/rag/documents/d1/file-signed?token=secret", prefix).unwrap();
        assert!(!format!("{link:?}").contains("secret"));
    }

    #[test]
    fn extensions_read_lower_case() {
        assert_eq!(extension("Circular.PDF").as_deref(), Some(".pdf"));
        assert_eq!(extension("notes"), None);
        assert_eq!(extension(".hidden"), None);
    }
}
