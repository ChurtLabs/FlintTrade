//! Studio's streamed chat answers, read as they arrive.
//!
//! [`stream`] sends one request the Studio crate built (a streamed chat, so
//! `Accept: text/event-stream`) to Studio at the address the user gave and
//! hands the answer's body to [`StreamReader`] piece by piece, so the
//! Assistant shows the reply while the model writes it. It is the desk's
//! small transport again, with what a long answer needs:
//!
//! - It connects through [`super::net`]: plain only to this computer or a
//!   private network, secure (`https`) to any other host.
//! - It sends the request once, follows no redirect and keeps no cookie.
//! - It reads a body sent with a length, one sent until the server closes,
//!   and one sent in chunks (Studio's server sends a stream in chunks).
//! - An idle timeout, not a deadline: a model may write for minutes, but a
//!   server that goes quiet for [`StreamLimits::idle`] is given up on.
//! - A cap on the whole answer, so a server that never stops cannot fill
//!   memory.
//! - A cancel flag, checked between reads, for the Stop button. Returning
//!   drops the socket, which closes the connection, and Studio stops the
//!   answer when its client goes away.
//!
//! The request's header values (the key) and its body are wiped once sent,
//! and nothing here writes a request or an answer to the log.

use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use flinttrade_studio::address::StudioAddress;
use flinttrade_studio::client::{self, AnswerError, Request};
use flinttrade_studio::progress::{ProgressEvent, ProgressReader};
use flinttrade_studio::sse::{StreamError, StreamEvent, StreamReader};
use zeroize::Zeroizing;

/// How long a stream may wait, and how much it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamLimits {
    /// For the connection to open.
    pub connect: Duration,
    /// The longest quiet spell: no bytes for this long gives up. Loading a
    /// prompt into a model on a slow computer can take a while before the
    /// first word.
    pub idle: Duration,
    /// The most bytes read in all, headers included.
    pub total: usize,
    /// How often the cancel flag is looked at while no bytes come.
    pub poll: Duration,
}

impl StreamLimits {
    /// The Assistant's limits: 1.5 s to connect, 2 minutes of quiet at
    /// most, 4 MiB in all, the Stop button looked at every 200 ms.
    pub const ASSISTANT: Self = Self {
        connect: Duration::from_millis(1500),
        idle: Duration::from_secs(120),
        total: 4 << 20,
        poll: Duration::from_millis(200),
    };

    /// A training run's progress: 1.5 s to connect, 2 minutes of quiet at
    /// most (Studio sends a heartbeat every 10 s at the slowest), 16 MiB in
    /// all before the window opens the stream again, Stop looked at every
    /// 200 ms.
    pub const TRAINING: Self = Self {
        connect: Duration::from_millis(1500),
        idle: Duration::from_secs(120),
        total: 16 << 20,
        poll: Duration::from_millis(200),
    };
}

/// What reads a stream's frames: the chat's [`StreamReader`] or training's
/// [`ProgressReader`].
pub trait Frames {
    /// One event the reader hands over.
    type Event;
    /// Reads the next bytes of the body.
    ///
    /// # Errors
    ///
    /// [`StreamError`] when a frame cannot be read.
    fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Self::Event>, StreamError>;
    /// Whether the stream said it is over.
    fn is_done(&self) -> bool;
}

impl Frames for StreamReader {
    type Event = StreamEvent;
    fn feed(&mut self, bytes: &[u8]) -> Result<Vec<StreamEvent>, StreamError> {
        Self::feed(self, bytes)
    }
    fn is_done(&self) -> bool {
        Self::is_done(self)
    }
}

impl<R: Frames> Frames for &mut R {
    type Event = R::Event;
    fn feed(&mut self, bytes: &[u8]) -> Result<Vec<R::Event>, StreamError> {
        (**self).feed(bytes)
    }
    fn is_done(&self) -> bool {
        (**self).is_done()
    }
}

impl Frames for ProgressReader {
    type Event = ProgressEvent;
    fn feed(&mut self, bytes: &[u8]) -> Result<Vec<ProgressEvent>, StreamError> {
        Self::feed(self, bytes)
    }
    fn is_done(&self) -> bool {
        Self::is_done(self)
    }
}

/// The longest header block read.
const HEAD_LIMIT: usize = 16 * 1024;
/// The longest chunk-size line read.
const CHUNK_LINE_LIMIT: usize = 1024;
/// The most read from a refusal's body.
const REFUSAL_LIMIT: usize = 64 * 1024;

/// How a stream that was read to its end ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// `[DONE]` came, or the reader's own end (training's complete, error
    /// or busy).
    Done,
    /// The body ended without the reader's end.
    BrokeOff,
    /// The cancel flag was set.
    Cancelled,
}

/// Why a stream could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamFailure {
    /// Nothing listens at the address, or it did not accept in time.
    NotRunning,
    /// The secure connection failed its checks.
    Secure,
    /// No bytes came for [`StreamLimits::idle`].
    TimedOut,
    /// The answer was not HTTP this transport reads, or broke off mid-way.
    Broken(&'static str),
    /// The answer was longer than [`StreamLimits::total`].
    TooLarge,
    /// Studio answered with an error status instead of a stream.
    Answer(AnswerError),
    /// A frame of the stream could not be read.
    Stream(StreamError),
}

/// Sends `request` to Studio at `address` once and hands each batch of
/// events to `on_events` as it is read, until `[DONE]`, the end of the
/// body, or `cancel`. The request's header values and body are wiped once
/// sent, whatever happens.
///
/// # Errors
///
/// [`StreamFailure`]; events already handed over stay handed over.
pub fn stream(
    address: &StudioAddress,
    request: Request,
    limits: StreamLimits,
    cancel: &AtomicBool,
    on_events: impl FnMut(Vec<StreamEvent>),
) -> Result<Ended, StreamFailure> {
    stream_with(
        address,
        request,
        limits,
        cancel,
        StreamReader::new(),
        on_events,
    )
}

/// [`stream`] with another reader: a training run's progress is read by a
/// [`ProgressReader`], and its end is the reader's, not `[DONE]`.
///
/// # Errors
///
/// [`StreamFailure`]; events already handed over stay handed over.
pub fn stream_with<R: Frames>(
    address: &StudioAddress,
    mut request: Request,
    limits: StreamLimits,
    cancel: &AtomicBool,
    reader: R,
    on_events: impl FnMut(Vec<R::Event>),
) -> Result<Ended, StreamFailure> {
    let result = exchange(address, &request, limits, cancel, reader, on_events);
    wipe(&mut request);
    result
}

fn wipe(request: &mut Request) {
    for (_, value) in &mut request.headers {
        let mut bytes = std::mem::take(value).into_bytes();
        bytes.fill(0);
        std::hint::black_box(&bytes);
    }
    if let Some(body) = request.body.as_mut() {
        body.fill(0);
        std::hint::black_box(&body);
    }
}

fn exchange<R: Frames>(
    address: &StudioAddress,
    request: &Request,
    limits: StreamLimits,
    cancel: &AtomicBool,
    reader: R,
    on_events: impl FnMut(Vec<R::Event>),
) -> Result<Ended, StreamFailure> {
    let path = request
        .url
        .strip_prefix(&address.base_url())
        .filter(|path| path.starts_with('/'))
        .ok_or(StreamFailure::Broken("not Studio's address"))?;
    let head = encode(&address.host_header(), path, request)?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(Ended::Cancelled);
    }
    let mut tcp =
        super::net::connect(address, limits.connect).map_err(|refused| match refused {
            super::net::Refused::NoAnswer => StreamFailure::NotRunning,
            super::net::Refused::Secure => StreamFailure::Secure,
        })?;
    tcp.set_write_timeout(limits.idle)
        .map_err(|_| StreamFailure::Broken("socket"))?;
    tcp.write_all(&head).map_err(|e| io_failure(&e, "write"))?;
    if let Some(body) = request.body.as_deref() {
        tcp.write_all(body).map_err(|e| io_failure(&e, "write"))?;
    }
    tcp.flush().map_err(|e| io_failure(&e, "write"))?;
    tcp.set_read_timeout(limits.poll)
        .map_err(|_| StreamFailure::Broken("socket"))?;
    Reading::new(limits, cancel).run(&mut tcp, reader, on_events)
}

fn io_failure(error: &std::io::Error, what: &'static str) -> StreamFailure {
    match error.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => StreamFailure::TimedOut,
        _ => StreamFailure::Broken(what),
    }
}

/// The request line and headers, wiped when dropped: they hold the key.
fn encode(host: &str, path: &str, request: &Request) -> Result<Zeroizing<Vec<u8>>, StreamFailure> {
    use flinttrade_studio::client::Method;
    let mut head = Zeroizing::new(Vec::with_capacity(512));
    let method = match request.method {
        Method::Get => "GET",
        Method::Post => "POST",
        Method::Put => "PUT",
        // Streams are POSTs; nothing streams from these.
        Method::Patch | Method::Delete | Method::Head => {
            return Err(StreamFailure::Broken("request"));
        }
    };
    let clean = |text: &str| !text.contains(['\r', '\n']);
    if !clean(path) {
        return Err(StreamFailure::Broken("request"));
    }
    let mut put = |text: &str| head.extend_from_slice(text.as_bytes());
    put(method);
    put(" ");
    put(path);
    put(" HTTP/1.1\r\nHost: ");
    put(host);
    put("\r\nUser-Agent: flinttrade-desk/");
    put(env!("CARGO_PKG_VERSION"));
    put("\r\nConnection: close\r\n");
    for (name, value) in &request.headers {
        // The transport writes these itself.
        if ["host", "connection", "content-length", "transfer-encoding"]
            .iter()
            .any(|own| name.eq_ignore_ascii_case(own))
        {
            continue;
        }
        if !clean(name) || !clean(value) {
            return Err(StreamFailure::Broken("request"));
        }
        put(name);
        put(": ");
        put(value);
        put("\r\n");
    }
    match request.body.as_deref() {
        Some(body) => {
            put("Content-Length: ");
            put(&body.len().to_string());
            put("\r\n");
        }
        None if request.method != Method::Get => put("Content-Length: 0\r\n"),
        None => {}
    }
    put("\r\n");
    Ok(head)
}

/// How the body is framed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    Length(usize),
    Chunked,
    UntilClose,
}

/// Where a chunked body stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chunk {
    /// Reading a chunk-size line.
    Size,
    /// This many bytes of chunk data are left.
    Data(usize),
    /// The CRLF after a chunk's data.
    DataEnd,
    /// The last chunk came; the trailers are ignored.
    Last,
}

/// Turns the bytes of a body, in its framing, into body bytes.
#[derive(Debug)]
struct Body {
    framing: Framing,
    chunk: Chunk,
    line: Vec<u8>,
    /// For [`Framing::Length`]: body bytes still to come.
    left: usize,
}

impl Body {
    fn new(framing: Framing) -> Self {
        Self {
            framing,
            chunk: Chunk::Size,
            line: Vec::new(),
            left: match framing {
                Framing::Length(length) => length,
                Framing::Chunked | Framing::UntilClose => 0,
            },
        }
    }

    /// Whether the body has ended by its own framing.
    const fn ended(&self) -> bool {
        match self.framing {
            Framing::Length(_) => self.left == 0,
            Framing::Chunked => matches!(self.chunk, Chunk::Last),
            Framing::UntilClose => false,
        }
    }

    /// The body bytes in `bytes`, appended to `out`.
    fn take(&mut self, bytes: &[u8], out: &mut Vec<u8>) -> Result<(), StreamFailure> {
        match self.framing {
            Framing::UntilClose => out.extend_from_slice(bytes),
            Framing::Length(_) => {
                let n = bytes.len().min(self.left);
                out.extend_from_slice(&bytes[..n]);
                self.left -= n;
            }
            Framing::Chunked => self.dechunk(bytes, out)?,
        }
        Ok(())
    }

    fn dechunk(&mut self, mut bytes: &[u8], out: &mut Vec<u8>) -> Result<(), StreamFailure> {
        while !bytes.is_empty() {
            match self.chunk {
                Chunk::Size => {
                    let (&byte, rest) = bytes.split_first().unwrap_or((&0, &[]));
                    bytes = rest;
                    if byte != b'\n' {
                        self.line.push(byte);
                        if self.line.len() > CHUNK_LINE_LIMIT {
                            return Err(StreamFailure::Broken("chunk size"));
                        }
                        continue;
                    }
                    let line = std::mem::take(&mut self.line);
                    let text = std::str::from_utf8(&line)
                        .map_err(|_| StreamFailure::Broken("chunk size"))?;
                    let text = text.trim_end_matches('\r');
                    let text = text.split(';').next().unwrap_or_default().trim();
                    let size = usize::from_str_radix(text, 16)
                        .map_err(|_| StreamFailure::Broken("chunk size"))?;
                    self.chunk = if size == 0 {
                        Chunk::Last
                    } else {
                        Chunk::Data(size)
                    };
                }
                Chunk::Data(left) => {
                    let n = bytes.len().min(left);
                    out.extend_from_slice(&bytes[..n]);
                    bytes = &bytes[n..];
                    self.chunk = if n == left {
                        Chunk::DataEnd
                    } else {
                        Chunk::Data(left - n)
                    };
                }
                Chunk::DataEnd => {
                    let (&byte, rest) = bytes.split_first().unwrap_or((&0, &[]));
                    bytes = rest;
                    match byte {
                        b'\r' => {}
                        b'\n' => self.chunk = Chunk::Size,
                        _ => return Err(StreamFailure::Broken("chunk end")),
                    }
                }
                Chunk::Last => return Ok(()),
            }
        }
        Ok(())
    }
}

/// One response being read.
struct Reading<'a> {
    limits: StreamLimits,
    cancel: &'a AtomicBool,
    read: usize,
    last_byte: Instant,
}

impl<'a> Reading<'a> {
    fn new(limits: StreamLimits, cancel: &'a AtomicBool) -> Self {
        Self {
            limits,
            cancel,
            read: 0,
            last_byte: Instant::now(),
        }
    }

    /// The next bytes, or `None` at the end; `Err(None)` when cancelled.
    fn next(
        &mut self,
        tcp: &mut impl std::io::Read,
        buffer: &mut [u8],
    ) -> Result<Option<usize>, Option<StreamFailure>> {
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(None);
            }
            match tcp.read(buffer) {
                Ok(0) => return Ok(None),
                Ok(n) => {
                    self.read = self.read.saturating_add(n);
                    if self.read > self.limits.total {
                        return Err(Some(StreamFailure::TooLarge));
                    }
                    self.last_byte = Instant::now();
                    return Ok(Some(n));
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    if self.last_byte.elapsed() >= self.limits.idle {
                        return Err(Some(StreamFailure::TimedOut));
                    }
                }
                Err(_) => return Err(Some(StreamFailure::Broken("read"))),
            }
        }
    }

    fn run<R: Frames>(
        mut self,
        tcp: &mut impl std::io::Read,
        mut reader: R,
        mut on_events: impl FnMut(Vec<R::Event>),
    ) -> Result<Ended, StreamFailure> {
        let mut buffer = [0_u8; 8192];
        // The head.
        let mut raw = Vec::with_capacity(1024);
        let end = loop {
            if let Some(end) = find(&raw, b"\r\n\r\n") {
                break end;
            }
            if raw.len() > HEAD_LIMIT {
                return Err(StreamFailure::TooLarge);
            }
            match self.next(tcp, &mut buffer) {
                Ok(Some(n)) => raw.extend_from_slice(&buffer[..n]),
                Ok(None) => return Err(StreamFailure::Broken("no header end")),
                Err(None) => return Ok(Ended::Cancelled),
                Err(Some(failure)) => return Err(failure),
            }
        };
        let head =
            std::str::from_utf8(&raw[..end]).map_err(|_| StreamFailure::Broken("header text"))?;
        let (status, framing) = read_head(head)?;
        let mut body = Body::new(framing);
        let mut bytes = Vec::new();
        body.take(&raw[end + 4..], &mut bytes)?;
        drop(raw);

        if !(200..300).contains(&status) {
            // A refusal: read its body and word it as the client does.
            while !body.ended() && bytes.len() <= REFUSAL_LIMIT {
                match self.next(tcp, &mut buffer) {
                    Ok(Some(n)) => body.take(&buffer[..n], &mut bytes)?,
                    Ok(None) => break,
                    Err(None) => return Ok(Ended::Cancelled),
                    Err(Some(failure)) => return Err(failure),
                }
            }
            let error = match client::read::<serde_json::Value>(status, &bytes) {
                Err(error) => error,
                Ok(_) => AnswerError::Failed {
                    status,
                    detail: String::new(),
                },
            };
            return Err(StreamFailure::Answer(error));
        }

        loop {
            if !bytes.is_empty() {
                let events = reader.feed(&bytes).map_err(StreamFailure::Stream)?;
                bytes.clear();
                if !events.is_empty() {
                    on_events(events);
                }
                if reader.is_done() {
                    return Ok(Ended::Done);
                }
            }
            if body.ended() {
                return Ok(Ended::BrokeOff);
            }
            match self.next(tcp, &mut buffer) {
                Ok(Some(n)) => body.take(&buffer[..n], &mut bytes)?,
                Ok(None) if body.framing == Framing::UntilClose => return Ok(Ended::BrokeOff),
                Ok(None) => return Err(StreamFailure::Broken("body broke off")),
                Err(None) => return Ok(Ended::Cancelled),
                Err(Some(failure)) => return Err(failure),
            }
        }
    }
}

/// The status and the body's framing.
fn read_head(head: &str) -> Result<(u16, Framing), StreamFailure> {
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let mut parts = status_line.splitn(3, ' ');
    if !parts.next().unwrap_or_default().starts_with("HTTP/1.") {
        return Err(StreamFailure::Broken("not HTTP/1"));
    }
    let status: u16 = parts
        .next()
        .and_then(|code| code.parse().ok())
        .filter(|code| (100..600).contains(code))
        .ok_or(StreamFailure::Broken("status"))?;
    let mut length = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let (name, value) = (name.trim(), value.trim());
        if name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            return Ok((status, Framing::Chunked));
        }
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(
                value
                    .parse::<usize>()
                    .map_err(|_| StreamFailure::Broken("length"))?,
            );
        }
    }
    Ok((status, length.map_or(Framing::UntilClose, Framing::Length)))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_studio::api::{ChatMessage, ChatRequest, Role};
    use flinttrade_studio::client::Client;
    use flinttrade_studio::key::{Access, ApiKey};
    use flinttrade_studio::sse::answer_text;
    use std::io::Read as _;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::thread;

    const FIXTURE: &str =
        include_str!("../../../../../crates/studio/tests/fixtures/chat_stream.txt");

    fn key() -> ApiKey {
        ApiKey::new("sk-unsloth-fixture_inference".to_owned(), Access::Inference).expect("a key")
    }

    fn local(port: u16) -> StudioAddress {
        StudioAddress::parse(&format!("http://127.0.0.1:{port}")).expect("an address")
    }

    fn chat(address: StudioAddress) -> Request {
        let request = ChatRequest {
            model: "unsloth/Qwen3-4B-Instruct-2507-GGUF".to_owned(),
            messages: vec![ChatMessage {
                role: Role::User,
                content: "Which strike has the most open interest?".to_owned(),
            }],
            stream: true,
            temperature: None,
            top_p: None,
            max_tokens: None,
            ..ChatRequest::default()
        };
        Client::new(address)
            .chat_stream(&key(), &request)
            .expect("a streamed chat")
    }

    /// A server on this computer that reads one request, sends it back on
    /// `seen`, and then writes `answer` in `pieces` with `pause` between.
    fn serve(
        answer: Vec<u8>,
        piece: usize,
        pause: Duration,
        hold_open: Duration,
    ) -> (StudioAddress, mpsc::Receiver<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("address").port();
        let (seen_tx, seen) = mpsc::channel();
        thread::spawn(move || {
            let Ok((mut socket, _)) = listener.accept() else {
                return;
            };
            let mut request = Vec::new();
            let mut buffer = [0_u8; 4096];
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .expect("timeout");
            while let Ok(n) = socket.read(&mut buffer) {
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..n]);
                if let Some(end) = find(&request, b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                    let length = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            let _ = seen_tx.send(request);
            for part in answer.chunks(piece.max(1)) {
                if socket.write_all(part).is_err() {
                    return;
                }
                let _ = socket.flush();
                thread::sleep(pause);
            }
            thread::sleep(hold_open);
        });
        (local(port), seen)
    }

    fn chunked(body: &[u8], size: usize) -> Vec<u8> {
        let mut out = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream; charset=utf-8\r\ntransfer-encoding: chunked\r\n\r\n".to_vec();
        for part in body.chunks(size) {
            out.extend_from_slice(format!("{:x};ext=1\r\n", part.len()).as_bytes());
            out.extend_from_slice(part);
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b"0\r\n\r\n");
        out
    }

    fn quick() -> StreamLimits {
        StreamLimits {
            connect: Duration::from_millis(500),
            idle: Duration::from_secs(5),
            total: 4 << 20,
            poll: Duration::from_millis(20),
        }
    }

    fn run(
        address: StudioAddress,
        limits: StreamLimits,
    ) -> (Result<Ended, StreamFailure>, Vec<StreamEvent>) {
        let mut events = Vec::new();
        let cancel = AtomicBool::new(false);
        let result = stream(&address, chat(address.clone()), limits, &cancel, |batch| {
            events.extend(batch);
        });
        (result, events)
    }

    #[test]
    fn a_chunked_stream_reads_as_it_comes() {
        let (address, seen) = serve(
            chunked(FIXTURE.as_bytes(), 37),
            11,
            Duration::from_millis(1),
            Duration::ZERO,
        );
        let (result, events) = run(address, quick());
        assert_eq!(result, Ok(Ended::Done));
        assert_eq!(events.last(), Some(&StreamEvent::Done));
        assert_eq!(
            answer_text(&events),
            "The 24,000 call has the most open interest."
        );
        let request = String::from_utf8(seen.recv().expect("a request")).expect("text");
        assert!(request.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"));
        assert!(request.contains("\r\nAccept: text/event-stream\r\n"));
        assert!(request.contains("\r\nConnection: close\r\n"));
        assert!(request.contains("\"stream\":true"));
        assert!(!request.contains("application/json\r\nAccept"));
    }

    #[test]
    fn a_stream_with_a_length_or_until_close_reads_too() {
        let mut with_length = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\n\r\n",
            FIXTURE.len()
        )
        .into_bytes();
        with_length.extend_from_slice(FIXTURE.as_bytes());
        let (address, _) = serve(with_length, 64, Duration::ZERO, Duration::ZERO);
        let (result, events) = run(address, quick());
        assert_eq!(result, Ok(Ended::Done));
        assert_eq!(events.len(), 4);

        let mut until_close =
            b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n".to_vec();
        // Without [DONE]: the answer broke off.
        let cut = FIXTURE.find("data: [DONE]").expect("done frame");
        until_close.extend_from_slice(&FIXTURE.as_bytes()[..cut]);
        let (address, _) = serve(until_close, 100, Duration::ZERO, Duration::ZERO);
        let (result, events) = run(address, quick());
        assert_eq!(result, Ok(Ended::BrokeOff));
        assert_eq!(events.len(), 3);
    }

    #[test]
    fn an_error_frame_is_handed_over() {
        let body = b"data: {\"error\": {\"message\": \"Model crashed\", \"type\": \"server_error\"}}\n\ndata: [DONE]\n\n";
        let (address, _) = serve(chunked(body, 16), 7, Duration::ZERO, Duration::ZERO);
        let (result, events) = run(address, quick());
        assert_eq!(result, Ok(Ended::Done));
        assert_eq!(
            events.first(),
            Some(&StreamEvent::Failed {
                message: "Model crashed".to_owned(),
                kind: "server_error".to_owned()
            })
        );
    }

    #[test]
    fn a_refusal_is_worded_as_the_client_words_it() {
        let body = br#"{"detail":"Invalid or expired API key"}"#;
        let mut answer = format!(
            "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        answer.extend_from_slice(body);
        let (address, _) = serve(answer, 1024, Duration::ZERO, Duration::from_millis(200));
        let (result, events) = run(address, quick());
        assert_eq!(
            result,
            Err(StreamFailure::Answer(AnswerError::Unauthorized))
        );
        assert!(events.is_empty());

        let body = br#"{"detail":"No model loaded"}"#;
        let mut answer = b"HTTP/1.1 400 Bad Request\r\ntransfer-encoding: chunked\r\n\r\n".to_vec();
        answer.extend_from_slice(format!("{:x}\r\n", body.len()).as_bytes());
        answer.extend_from_slice(body);
        answer.extend_from_slice(b"\r\n0\r\n\r\n");
        let (address, _) = serve(answer, 5, Duration::ZERO, Duration::from_millis(200));
        let (result, _) = run(address, quick());
        assert_eq!(
            result,
            Err(StreamFailure::Answer(AnswerError::Refused {
                status: 400,
                detail: "No model loaded".to_owned()
            }))
        );
    }

    #[test]
    fn stop_ends_the_stream_between_reads() {
        // One frame, then the server goes quiet but keeps the connection.
        let first_end = FIXTURE.find("\n\n").expect("a frame") + 2;
        let mut answer = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n".to_vec();
        answer.extend_from_slice(format!("{first_end:x}\r\n").as_bytes());
        answer.extend_from_slice(&FIXTURE.as_bytes()[..first_end]);
        answer.extend_from_slice(b"\r\n");
        let (address, _) = serve(answer, 4096, Duration::ZERO, Duration::from_secs(5));
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancel);
        let started = Instant::now();
        let mut events = Vec::new();
        let result = stream(&address, chat(address.clone()), quick(), &cancel, |batch| {
            events.extend(batch);
            stop.store(true, Ordering::Relaxed);
        });
        assert_eq!(result, Ok(Ended::Cancelled));
        assert_eq!(events.len(), 1);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_quiet_server_is_given_up_on() {
        let answer = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n".to_vec();
        let (address, _) = serve(answer, 4096, Duration::ZERO, Duration::from_secs(3));
        let limits = StreamLimits {
            idle: Duration::from_millis(300),
            ..quick()
        };
        let (result, _) = run(address, limits);
        assert_eq!(result, Err(StreamFailure::TimedOut));
    }

    #[test]
    fn a_stream_past_the_cap_is_refused() {
        let frame = FIXTURE.split("\n\n").nth(1).expect("a content frame");
        let body = format!("{frame}\n\n").repeat(200);
        let (address, _) = serve(
            chunked(body.as_bytes(), 512),
            4096,
            Duration::ZERO,
            Duration::ZERO,
        );
        let limits = StreamLimits {
            total: 8 * 1024,
            ..quick()
        };
        let (result, events) = run(address, limits);
        assert_eq!(result, Err(StreamFailure::TooLarge));
        assert!(!events.is_empty());
    }

    #[test]
    fn nothing_listening_is_not_running() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("address").port();
        drop(listener);
        let (result, _) = run(local(port), quick());
        assert_eq!(result, Err(StreamFailure::NotRunning));
    }

    #[test]
    fn a_request_for_another_address_is_not_sent() {
        let (address, _) = serve(Vec::new(), 1, Duration::ZERO, Duration::ZERO);
        let other = local(address.port().wrapping_add(1).max(1));
        let cancel = AtomicBool::new(false);
        let result = stream(&address, chat(other), quick(), &cancel, |_| {});
        assert_eq!(result, Err(StreamFailure::Broken("not Studio's address")));
    }

    #[test]
    fn chunks_split_anywhere_decode_the_same() {
        let wire = chunked(FIXTURE.as_bytes(), 23);
        let start = find(&wire, b"\r\n\r\n").expect("head") + 4;
        for size in [1, 2, 3, 5, 64] {
            let mut body = Body::new(Framing::Chunked);
            let mut out = Vec::new();
            for part in wire[start..].chunks(size) {
                body.take(part, &mut out).expect("chunks");
            }
            assert!(body.ended());
            assert_eq!(out, FIXTURE.as_bytes());
        }
    }
}
