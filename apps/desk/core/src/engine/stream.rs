//! The engine's live price stream: one long GET over the same loopback
//! HTTP/1.1 transport as every other read ([`super::http`]), whose body is
//! read as it arrives instead of all at once.
//!
//! The engine host answers `GET /api/v1/prices/stream` with server-sent
//! events and keeps the connection open; it sends a keep-alive comment
//! every 15 seconds while nothing else is sent. [`EventStream`] reads the
//! body in small waits, so the thread that holds it can look at the desk's
//! orders between them, undoes the chunked transfer encoding (or reads to
//! the close when there is none), and hands each event's `data` to the
//! caller through [`flinttrade_view::engine::SseReader`]. A stream that
//! stays quiet past [`IDLE_LIMIT`], well past the keep-alive, is taken as
//! dropped.
//!
//! The same rules as the rest of the link hold: loopback only, the request
//! is sent once, no redirect is followed, the request's buffer (it holds
//! the session) is wiped once written, and nothing here logs a request or
//! an answer.

use std::collections::VecDeque;
use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use flinttrade_view::engine::SseReader;
use zeroize::Zeroizing;

use super::http::{self, Address, Failure, Framing, HEAD_LIMIT, Limits, Method, Request, Response};

/// How long the stream may stay quiet before it counts as dropped: three
/// times the engine's 15 second keep-alive.
pub const IDLE_LIMIT: Duration = Duration::from_secs(45);

/// The longest chunk size line read.
const SIZE_LINE: usize = 64;

/// How the stream is opened and read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamLimits {
    /// For the connection, the request and the answer's head (and, for a
    /// refusal, its whole body). The engine checks the session and the
    /// account before it answers, so this is [`Limits::BROKER`]'s.
    pub open: Limits,
    /// How long the open stream may stay quiet.
    pub idle: Duration,
}

impl StreamLimits {
    /// The desk's limits.
    pub const DESK: Self = Self {
        open: Limits::BROKER,
        idle: IDLE_LIMIT,
    };
}

/// What opening the stream gave.
#[derive(Debug)]
pub enum Opened {
    /// The engine answered 200 and the events follow.
    Stream(EventStream),
    /// The engine refused before streaming: its whole answer.
    Refused(Response),
}

/// What one read of the stream gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// One event's `data`.
    Data(String),
    /// Nothing whole within the wait.
    Quiet,
    /// The engine ended the stream.
    Ended,
    /// The stream broke, or stayed quiet past its limit.
    Broken(&'static str),
}

/// The body's framing, read as it arrives.
#[derive(Debug)]
enum Body {
    /// Chunked: undone by the [`Dechunker`].
    Chunked(Dechunker),
    /// Until the engine closes, or this many bytes more.
    Plain(Option<usize>),
}

/// An open price stream. Dropping it closes the connection.
pub struct EventStream {
    socket: TcpStream,
    body: Body,
    sse: SseReader,
    ready: VecDeque<String>,
    quiet_since: Instant,
    idle: Duration,
    ended: bool,
    /// Why the body broke, told once the events before it are read.
    broken: Option<&'static str>,
}

impl std::fmt::Debug for EventStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventStream")
            .field("ready", &self.ready.len())
            .field("ended", &self.ended)
            .finish_non_exhaustive()
    }
}

/// Opens the stream at `path` with the session `bearer`.
///
/// # Errors
///
/// [`Failure`] as for [`http::send`] while connecting and reading the head.
pub fn open(
    address: Address,
    path: &str,
    bearer: &str,
    limits: StreamLimits,
) -> Result<Opened, Failure> {
    let started = Instant::now();
    let mut socket = TcpStream::connect_timeout(&address.socket(), limits.open.connect)
        .map_err(|_| Failure::NotRunning)?;
    let _ = socket.set_nodelay(true);
    let head = http::encode_accepting(
        &address.host_header(),
        &Request {
            method: Method::Get,
            path,
            bearer: Some(bearer),
            json: None,
            content_type: None,
            practice_only: false,
            once: None,
        },
        "text/event-stream",
    );
    let left = http::remaining(started, limits.open.total).ok_or(Failure::TimedOut)?;
    socket
        .set_write_timeout(Some(left))
        .map_err(|_| Failure::Broken("socket"))?;
    socket
        .write_all(&head)
        .map_err(|e| http::timed_out_or(&e, "write"))?;
    drop(head);
    socket
        .flush()
        .map_err(|e| http::timed_out_or(&e, "write"))?;

    // The head, and whatever of the body came with it.
    let mut raw = Zeroizing::new(Vec::with_capacity(4096));
    let mut chunk = [0_u8; 4096];
    let end = loop {
        if let Some(end) = http::find(&raw, b"\r\n\r\n") {
            break end;
        }
        if raw.len() > HEAD_LIMIT {
            return Err(Failure::TooLarge);
        }
        let read = read_some(&mut socket, &mut chunk, started, limits.open.total)?;
        if read == 0 {
            return Err(Failure::Broken("no header end"));
        }
        raw.extend_from_slice(&chunk[..read]);
    };
    let head = std::str::from_utf8(&raw[..end]).map_err(|_| Failure::Broken("header text"))?;
    let status = status_of(head)?;
    if status != 200 {
        // A refusal is a short JSON answer: read it whole.
        loop {
            if http::complete(&raw) {
                break;
            }
            let read = read_some(&mut socket, &mut chunk, started, limits.open.total)?;
            if read == 0 {
                break;
            }
            raw.extend_from_slice(&chunk[..read]);
            if raw.len() > HEAD_LIMIT + limits.open.body + 64 * 1024 {
                return Err(Failure::TooLarge);
            }
        }
        return http::parse(&raw, limits.open.body).map(Opened::Refused);
    }
    let body = match http::framing(head) {
        Framing::Chunked => Body::Chunked(Dechunker::default()),
        Framing::Length(length) => Body::Plain(Some(length)),
        Framing::UntilClose => Body::Plain(None),
    };
    let mut stream = EventStream {
        socket,
        body,
        sse: SseReader::new(),
        ready: VecDeque::new(),
        quiet_since: Instant::now(),
        idle: limits.idle,
        ended: false,
        broken: None,
    };
    let rest = raw[end + 4..].to_vec();
    stream.take(&rest);
    Ok(Opened::Stream(stream))
}

fn status_of(head: &str) -> Result<u16, Failure> {
    let status_line = head.split("\r\n").next().unwrap_or_default();
    let mut parts = status_line.splitn(3, ' ');
    if !parts.next().unwrap_or_default().starts_with("HTTP/1.") {
        return Err(Failure::Broken("not HTTP/1"));
    }
    parts
        .next()
        .and_then(|code| code.parse().ok())
        .filter(|code| (100..600).contains(code))
        .ok_or(Failure::Broken("status"))
}

/// One read before the deadline.
fn read_some(
    socket: &mut TcpStream,
    chunk: &mut [u8],
    started: Instant,
    total: Duration,
) -> Result<usize, Failure> {
    loop {
        let left = http::remaining(started, total).ok_or(Failure::TimedOut)?;
        socket
            .set_read_timeout(Some(left))
            .map_err(|_| Failure::Broken("socket"))?;
        match socket.read(chunk) {
            Ok(read) => return Ok(read),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(http::timed_out_or(&e, "read")),
        }
    }
}

impl EventStream {
    /// The next event's `data`, waiting at most `wait` for more bytes.
    pub fn next(&mut self, wait: Duration) -> Next {
        if let Some(data) = self.ready.pop_front() {
            return Next::Data(data);
        }
        if let Some(what) = self.broken {
            return Next::Broken(what);
        }
        if self.ended {
            return Next::Ended;
        }
        let quiet = self.quiet_since.elapsed();
        if quiet >= self.idle {
            return Next::Broken("quiet too long");
        }
        let wait = wait.min(self.idle - quiet).max(Duration::from_millis(1));
        if self.socket.set_read_timeout(Some(wait)).is_err() {
            return Next::Broken("socket");
        }
        let mut chunk = [0_u8; 8192];
        let read = match self.socket.read(&mut chunk) {
            Ok(read) => read,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                return if self.quiet_since.elapsed() >= self.idle {
                    Next::Broken("quiet too long")
                } else {
                    Next::Quiet
                };
            }
            Err(_) => return Next::Broken("read"),
        };
        if read == 0 {
            self.ended = true;
        } else {
            self.quiet_since = Instant::now();
            self.take(&chunk[..read]);
        }
        match (self.ready.pop_front(), self.broken) {
            (Some(data), _) => Next::Data(data),
            (None, Some(what)) => Next::Broken(what),
            (None, None) if self.ended => Next::Ended,
            (None, None) => Next::Quiet,
        }
    }

    /// Takes body bytes as they arrived. A body that breaks is noted in
    /// [`Self::broken`]; nothing more is read after it.
    fn take(&mut self, bytes: &[u8]) {
        if self.broken.is_some() {
            return;
        }
        let payload = match &mut self.body {
            Body::Chunked(dechunker) => match dechunker.push(bytes) {
                Ok(payload) => {
                    if dechunker.is_done() {
                        self.ended = true;
                    }
                    payload
                }
                Err(failure) => {
                    self.broken = Some(match failure {
                        Failure::Broken(what) => what,
                        _ => "body",
                    });
                    return;
                }
            },
            Body::Plain(None) => bytes.to_vec(),
            Body::Plain(Some(left)) => {
                let take = bytes.len().min(*left);
                *left -= take;
                if *left == 0 {
                    self.ended = true;
                }
                bytes[..take].to_vec()
            }
        };
        self.ready.extend(self.sse.push(&payload));
        if self.sse.is_broken() {
            self.broken = Some("event too long");
        }
    }
}

/// Undoes HTTP/1.1's chunked transfer encoding as the bytes arrive.
#[derive(Debug, Default)]
pub struct Dechunker {
    state: Chunk,
    line: Vec<u8>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Chunk {
    /// Reading a size line.
    #[default]
    Size,
    /// Reading this many bytes of data.
    Data(usize),
    /// Skipping the line end after a chunk's data.
    DataEnd,
    /// The last chunk came; the rest (trailers) is not read.
    Done,
}

impl Dechunker {
    /// Whether the last chunk has come.
    #[must_use]
    pub fn is_done(&self) -> bool {
        self.state == Chunk::Done
    }

    /// Reads `bytes` and returns the data they carry.
    ///
    /// # Errors
    ///
    /// [`Failure::Broken`] for a size line that is not hexadecimal, too
    /// long, or a chunk not followed by its line end.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Failure> {
        let mut data = Vec::with_capacity(bytes.len());
        let mut rest = bytes;
        while !rest.is_empty() {
            match self.state {
                Chunk::Done => break,
                Chunk::Data(left) => {
                    let take = rest.len().min(left);
                    data.extend_from_slice(&rest[..take]);
                    rest = &rest[take..];
                    self.state = if take == left {
                        Chunk::DataEnd
                    } else {
                        Chunk::Data(left - take)
                    };
                }
                Chunk::Size | Chunk::DataEnd => {
                    let byte = rest[0];
                    rest = &rest[1..];
                    if byte != b'\n' {
                        if self.line.len() >= SIZE_LINE {
                            return Err(Failure::Broken("chunk size"));
                        }
                        self.line.push(byte);
                        continue;
                    }
                    let line = std::mem::take(&mut self.line);
                    let line = line.strip_suffix(b"\r").unwrap_or(&line);
                    if self.state == Chunk::DataEnd {
                        if !line.is_empty() {
                            return Err(Failure::Broken("chunk end"));
                        }
                        self.state = Chunk::Size;
                        continue;
                    }
                    let text =
                        std::str::from_utf8(line).map_err(|_| Failure::Broken("chunk size"))?;
                    let text = text.split(';').next().unwrap_or_default().trim();
                    let size = usize::from_str_radix(text, 16)
                        .map_err(|_| Failure::Broken("chunk size"))?;
                    self.state = if size == 0 {
                        Chunk::Done
                    } else {
                        Chunk::Data(size)
                    };
                }
            }
        }
        Ok(data)
    }
}
