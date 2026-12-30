//! A small HTTP/1.1 transport to the engine on this computer, and to Studio.
//!
//! The desk talks to the engine's host on a loopback address,
//! with a handful of JSON requests a minute. That needs no HTTP library:
//! one blocking request per connection over [`std::net::TcpStream`], with a
//! connect timeout, a deadline for the whole exchange and a size limit on
//! the answer. It runs on the background executor, never the UI thread.
//!
//! Studio's requests go through the same exchange ([`send_studio`]), over
//! the connection [`crate::studio::net`] opens to the address the user gave:
//! plain to this computer or a private network, secure (`https`) to any
//! other host.
//!
//! What it refuses to do keeps the session safe:
//!
//! - It connects to the engine only at a loopback address ([`Address`]
//!   cannot hold any other), so the session is never sent across a network,
//!   and it never asks DNS: `localhost` is taken as `127.0.0.1`.
//! - It sends each request once. A failed request is reported, never sent
//!   again, so nothing the engine does can happen twice because of the desk.
//! - It follows no redirect and keeps no cookie.
//! - Every buffer that held the session or a password is wiped when dropped
//!   ([`Zeroizing`]), and nothing here writes a request or an answer to the
//!   log.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use flinttrade_core::codes::Mode;
use zeroize::Zeroizing;

/// The engine's address until the user sets another: the host on port 5100.
pub const DEFAULT_URL: &str = "http://127.0.0.1:5100";

/// The engine's address: always a loopback address and a port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Address {
    socket: SocketAddr,
}

/// Why an address was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressRefused {
    /// Not `http://host:port`, or with a path, a user or a query.
    NotAnAddress,
    /// A host that is not this computer's loopback address.
    NotLocal,
}

impl Address {
    /// Reads `http://127.0.0.1:5100`, `http://localhost:5100` or
    /// `http://[::1]:5100`, with or without a trailing slash. Any other
    /// scheme, host, path, user or query is refused; so is a missing port.
    pub fn parse(text: &str) -> Result<Self, AddressRefused> {
        let rest = text
            .trim()
            .strip_prefix("http://")
            .ok_or(AddressRefused::NotAnAddress)?;
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        if rest.is_empty() || rest.contains(['/', '?', '#', '@', ' ', '\\']) {
            return Err(AddressRefused::NotAnAddress);
        }
        let (host, port) = if let Some(bracketed) = rest.strip_prefix('[') {
            let (host, port) = bracketed
                .split_once("]:")
                .ok_or(AddressRefused::NotAnAddress)?;
            let ip: IpAddr = host.parse().map_err(|_| AddressRefused::NotLocal)?;
            (ip, port)
        } else {
            let (host, port) = rest.rsplit_once(':').ok_or(AddressRefused::NotAnAddress)?;
            let ip = if host.eq_ignore_ascii_case("localhost") {
                IpAddr::V4(Ipv4Addr::LOCALHOST)
            } else {
                host.parse::<Ipv4Addr>()
                    .map(IpAddr::V4)
                    .map_err(|_| AddressRefused::NotLocal)?
            };
            (ip, port)
        };
        if !ip_is_loopback(host) {
            return Err(AddressRefused::NotLocal);
        }
        let port: u16 = port.parse().map_err(|_| AddressRefused::NotAnAddress)?;
        if port == 0 {
            return Err(AddressRefused::NotAnAddress);
        }
        Ok(Self {
            socket: SocketAddr::new(host, port),
        })
    }

    /// A loopback socket address, such as a server the tests start on this
    /// computer.
    #[cfg(test)]
    pub fn from_socket(socket: SocketAddr) -> Option<Self> {
        ip_is_loopback(socket.ip()).then_some(Self { socket })
    }

    /// The address as the desk shows it: `http://127.0.0.1:5100`.
    #[must_use]
    pub fn url(self) -> String {
        format!("http://{}", self.socket)
    }

    /// The socket address.
    pub(super) const fn socket(self) -> SocketAddr {
        self.socket
    }

    /// The Host header: the address and port.
    pub(super) fn host_header(self) -> String {
        self.socket.to_string()
    }
}

fn ip_is_loopback(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback(),
    }
}

/// How long the transport waits, and how much it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// For the connection to open. On loopback a refusal is immediate; this
    /// bounds a computer too busy to answer.
    pub connect: Duration,
    /// For the whole exchange, connect included.
    pub total: Duration,
    /// The longest answer body read.
    pub body: usize,
}

impl Limits {
    /// The desk's limits: 1.5 s to connect, 6 s in all, 1 MiB of answer.
    /// The engine's health check samples the processor for about half a
    /// second, so the total leaves room for that.
    pub const DESK: Self = Self {
        connect: Duration::from_millis(1500),
        total: Duration::from_secs(6),
        body: 1 << 20,
    };

    /// For reads the engine passes on to a broker (the live prices'
    /// instruments, and the head of the price stream, which waits on the
    /// engine's checks of the session and the account): 1.5 s to connect,
    /// 30 s in all, since the engine waits on the broker's own pages, and
    /// 1 MiB of answer.
    pub const BROKER: Self = Self {
        connect: Duration::from_millis(1500),
        total: Duration::from_secs(30),
        body: 1 << 20,
    };

    /// For a read the engine may first have to download a month of an
    /// exchange's daily files for: 1.5 s to connect, two minutes in all, and
    /// 1 MiB of answer.
    pub const FILES: Self = Self {
        connect: Duration::from_millis(1500),
        total: Duration::from_mins(2),
        body: 1 << 20,
    };

    /// For closing every account with the kill switch: the engine lets the
    /// order on its way in first (25 s) and then gives the brokers two
    /// minutes. 1.5 s to connect, three minutes in all, 1 MiB of answer.
    pub const CLOSING: Self = Self {
        connect: Duration::from_millis(1500),
        total: Duration::from_mins(3),
        body: 1 << 20,
    };

    /// For an act of the engine's own that can take minutes (a large
    /// backup, an update's download): 1.5 s to connect, 15 minutes in all,
    /// and 1 MiB of answer.
    pub const LONG: Self = Self {
        connect: Duration::from_millis(1500),
        total: Duration::from_mins(15),
        body: 1 << 20,
    };
}

/// The longest header block read.
pub(super) const HEAD_LIMIT: usize = 16 * 1024;

/// A request's method. Only these three are ever sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// Reads.
    Get,
    /// Signing in and out, of FlintTrade and of a broker, and orders.
    Post,
    /// Saving the day's journal note and the order limits only.
    Put,
    /// Turning the kill switch off, ending the AI permission and removing a
    /// broker account only.
    Delete,
}

/// One request.
pub struct Request<'a> {
    /// GET, POST, PUT or DELETE.
    pub method: Method,
    /// The path and query, starting with `/`.
    pub path: &'a str,
    /// The session, sent as `Authorization: Bearer`.
    pub bearer: Option<&'a str>,
    /// A body, for all but GET: JSON unless `content_type` says otherwise.
    pub json: Option<&'a [u8]>,
    /// The body's type when it is not JSON: only Studio's dataset upload,
    /// which is multipart.
    pub content_type: Option<&'a str>,
    /// Sends `X-FlintTrade-Mode`: the engine refuses the request unless the
    /// session's signed mode claim is this one too, so an order never goes
    /// out in a mode the person was not shown. Only what touches orders sets
    /// it.
    pub mode: Option<Mode>,
    /// Sent as `Idempotency-Key`: the engine does a change to a broker
    /// account once for each, and answers a repeat with what came of it.
    pub once: Option<&'a str>,
}

/// The engine's answer.
pub struct Response {
    /// The HTTP status.
    pub status: u16,
    /// The body, wiped when dropped: a sign-in answer holds the session.
    pub body: Zeroizing<Vec<u8>>,
}

impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status)
            .field("body_len", &self.body.len())
            .finish()
    }
}

/// Why a request got no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// Nothing listens at the address, or it did not accept in time.
    NotRunning,
    /// Connected, but the answer did not come in time.
    TimedOut,
    /// The answer was not HTTP the transport reads, or broke off.
    Broken(&'static str),
    /// The answer was longer than [`Limits::body`].
    TooLarge,
    /// The secure connection to Studio failed. The engine is never reached
    /// this way.
    Secure,
}

/// A connection the exchange can bound in time.
trait Pipe: Read + Write {
    /// Sets how long one read and one write may wait.
    fn wait_at_most(&self, left: Duration) -> std::io::Result<()>;
}

impl Pipe for TcpStream {
    fn wait_at_most(&self, left: Duration) -> std::io::Result<()> {
        self.set_read_timeout(Some(left))?;
        self.set_write_timeout(Some(left))
    }
}

impl Pipe for crate::studio::net::Wire {
    fn wait_at_most(&self, left: Duration) -> std::io::Result<()> {
        self.set_read_timeout(left)?;
        self.set_write_timeout(left)
    }
}

/// Sends one request and reads the answer. Never sends it twice.
pub fn send(address: Address, request: &Request<'_>, limits: Limits) -> Result<Response, Failure> {
    let started = Instant::now();
    let mut stream = TcpStream::connect_timeout(&address.socket, limits.connect)
        .map_err(|_| Failure::NotRunning)?;
    let _ = stream.set_nodelay(true);
    exchange(
        &mut stream,
        &address.host_header(),
        request,
        limits,
        started,
    )
}

/// Writes `request` on an open connection and reads the answer.
fn exchange(
    stream: &mut impl Pipe,
    host: &str,
    request: &Request<'_>,
    limits: Limits,
    started: Instant,
) -> Result<Response, Failure> {
    let head = encode(host, request);
    let left = remaining(started, limits.total).ok_or(Failure::TimedOut)?;
    stream
        .wait_at_most(left)
        .map_err(|_| Failure::Broken("socket"))?;
    stream
        .write_all(&head)
        .map_err(|e| timed_out_or(&e, "write"))?;
    if let Some(json) = request.json {
        stream
            .write_all(json)
            .map_err(|e| timed_out_or(&e, "write"))?;
    }
    stream.flush().map_err(|e| timed_out_or(&e, "write"))?;
    let raw = read_all(stream, started, limits)?;
    parse(&raw, limits.body)
}

pub(super) fn remaining(started: Instant, total: Duration) -> Option<Duration> {
    total
        .checked_sub(started.elapsed())
        .filter(|left| !left.is_zero())
}

pub(super) fn timed_out_or(error: &std::io::Error, what: &'static str) -> Failure {
    match error.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => Failure::TimedOut,
        _ => Failure::Broken(what),
    }
}

/// The request line and headers, wiped when dropped: they hold the session.
fn encode(host: &str, request: &Request<'_>) -> Zeroizing<Vec<u8>> {
    encode_accepting(host, request, "application/json")
}

/// [`encode`] with another `Accept`: the price stream asks for
/// `text/event-stream`.
pub(super) fn encode_accepting(
    host: &str,
    request: &Request<'_>,
    accept: &str,
) -> Zeroizing<Vec<u8>> {
    let mut head = Zeroizing::new(Vec::with_capacity(512));
    let method = match request.method {
        Method::Get => "GET",
        Method::Post => "POST",
        Method::Put => "PUT",
        Method::Delete => "DELETE",
    };
    let mut put = |text: &str| head.extend_from_slice(text.as_bytes());
    put(method);
    put(" ");
    put(request.path);
    put(" HTTP/1.1\r\nHost: ");
    put(host);
    put("\r\nUser-Agent: flinttrade-desk/");
    put(env!("CARGO_PKG_VERSION"));
    put("\r\nAccept: ");
    put(accept);
    put("\r\nConnection: close\r\n");
    if let Some(bearer) = request.bearer {
        put("Authorization: Bearer ");
        put(bearer);
        put("\r\n");
    }
    if let Some(mode) = request.mode {
        put("X-FlintTrade-Mode: ");
        put(mode.code());
        put("\r\n");
    }
    if let Some(once) = request.once {
        put("Idempotency-Key: ");
        put(once);
        put("\r\n");
    }
    match request.json {
        Some(json) => {
            put("Content-Type: ");
            put(request.content_type.unwrap_or("application/json"));
            put("\r\nContent-Length: ");
            put(&json.len().to_string());
            put("\r\n");
        }
        None if request.method != Method::Get => put("Content-Length: 0\r\n"),
        None => {}
    }
    put("\r\n");
    head
}

/// Reads until the server closes, the declared length is in, or a limit is
/// reached.
fn read_all(
    stream: &mut impl Pipe,
    started: Instant,
    limits: Limits,
) -> Result<Zeroizing<Vec<u8>>, Failure> {
    let mut raw = Zeroizing::new(Vec::with_capacity(4096));
    let mut chunk = Zeroizing::new([0_u8; 8192]);
    loop {
        if complete(&raw) {
            return Ok(raw);
        }
        let left = remaining(started, limits.total).ok_or(Failure::TimedOut)?;
        stream
            .wait_at_most(left)
            .map_err(|_| Failure::Broken("socket"))?;
        let read = match stream.read(&mut chunk[..]) {
            Ok(read) => read,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(timed_out_or(&e, "read")),
        };
        if read == 0 {
            return Ok(raw);
        }
        raw.extend_from_slice(&chunk[..read]);
        if raw.len() > HEAD_LIMIT + limits.body + 64 * 1024 {
            return Err(Failure::TooLarge);
        }
    }
}

/// Whether `raw` already holds a whole answer, so the transport need not
/// wait for the server to close.
pub(super) fn complete(raw: &[u8]) -> bool {
    let Some(end) = find(raw, b"\r\n\r\n") else {
        return false;
    };
    let Ok(head) = std::str::from_utf8(&raw[..end]) else {
        return false;
    };
    let body = &raw[end + 4..];
    match framing(head) {
        Framing::Length(length) => body.len() >= length,
        Framing::Chunked => dechunk(body, usize::MAX).is_ok(),
        Framing::UntilClose => false,
    }
}

pub(super) enum Framing {
    Length(usize),
    Chunked,
    UntilClose,
}

pub(super) fn framing(head: &str) -> Framing {
    let mut length = None;
    for line in head.split("\r\n").skip(1) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.trim().eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            return Framing::Chunked;
        }
        if name.trim().eq_ignore_ascii_case("content-length") {
            length = value.parse().ok();
        }
    }
    length.map_or(Framing::UntilClose, Framing::Length)
}

pub(super) fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Reads the status and the body out of a whole answer.
pub(super) fn parse(raw: &[u8], body_limit: usize) -> Result<Response, Failure> {
    let end = find(raw, b"\r\n\r\n").ok_or(Failure::Broken("no header end"))?;
    if end > HEAD_LIMIT {
        return Err(Failure::TooLarge);
    }
    let head = std::str::from_utf8(&raw[..end]).map_err(|_| Failure::Broken("header text"))?;
    let status_line = head.split("\r\n").next().unwrap_or_default();
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    if !version.starts_with("HTTP/1.") {
        return Err(Failure::Broken("not HTTP/1"));
    }
    let status: u16 = parts
        .next()
        .and_then(|code| code.parse().ok())
        .filter(|code| (100..600).contains(code))
        .ok_or(Failure::Broken("status"))?;
    let rest = &raw[end + 4..];
    let body = match framing(head) {
        Framing::Length(length) => {
            if length > body_limit {
                return Err(Failure::TooLarge);
            }
            let bytes = rest.get(..length).ok_or(Failure::Broken("short body"))?;
            Zeroizing::new(bytes.to_vec())
        }
        Framing::Chunked => dechunk(rest, body_limit)?,
        Framing::UntilClose => {
            if rest.len() > body_limit {
                return Err(Failure::TooLarge);
            }
            Zeroizing::new(rest.to_vec())
        }
    };
    Ok(Response { status, body })
}

/// Joins a chunked body.
fn dechunk(mut rest: &[u8], body_limit: usize) -> Result<Zeroizing<Vec<u8>>, Failure> {
    let mut body = Zeroizing::new(Vec::new());
    loop {
        let line_end = find(rest, b"\r\n").ok_or(Failure::Broken("chunk size"))?;
        let size_text =
            std::str::from_utf8(&rest[..line_end]).map_err(|_| Failure::Broken("chunk size"))?;
        let size_text = size_text.split(';').next().unwrap_or_default().trim();
        let size =
            usize::from_str_radix(size_text, 16).map_err(|_| Failure::Broken("chunk size"))?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Ok(body);
        }
        if body.len().saturating_add(size) > body_limit {
            return Err(Failure::TooLarge);
        }
        let data = rest.get(..size).ok_or(Failure::Broken("short chunk"))?;
        body.extend_from_slice(data);
        rest = rest
            .get(size..)
            .and_then(|after| after.strip_prefix(b"\r\n"))
            .ok_or(Failure::Broken("chunk end"))?;
    }
}

/// Sends one request the Studio crate built to Studio at `address`,
/// through this same exchange: the URL must start with `address`'s base
/// URL, and the bearer is taken from the `Authorization` header. The
/// request's header values and body are wiped once sent, since they hold
/// the key.
///
/// # Errors
///
/// [`Failure`] as for [`send`], [`Failure::Secure`] when an `https`
/// connection fails its checks, and [`Failure::Broken`] for a request that
/// is not for `address`.
pub fn send_studio(
    address: &flinttrade_studio::address::StudioAddress,
    mut request: flinttrade_studio::client::Request,
    limits: Limits,
) -> Result<Response, Failure> {
    let result = studio_exchange(address, &request, limits);
    for (_, value) in &mut request.headers {
        let mut bytes = std::mem::take(value).into_bytes();
        bytes.fill(0);
        std::hint::black_box(&bytes);
    }
    if let Some(body) = request.body.as_mut() {
        body.fill(0);
        std::hint::black_box(&body);
    }
    result
}

fn studio_exchange(
    address: &flinttrade_studio::address::StudioAddress,
    request: &flinttrade_studio::client::Request,
    limits: Limits,
) -> Result<Response, Failure> {
    use crate::studio::net::{self, Refused};
    use flinttrade_studio::client::Method as StudioMethod;
    let started = Instant::now();
    let base = address.base_url();
    let path = request
        .url
        .strip_prefix(&base)
        .filter(|path| path.starts_with('/'))
        .ok_or(Failure::Broken("not Studio's address"))?;
    let bearer = request
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("Authorization"))
        .and_then(|(_, value)| value.strip_prefix("Bearer "));
    let content_type = request
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("Content-Type"))
        .map(|(_, value)| value.as_str())
        .filter(|value| *value != "application/json");
    let method = match request.method {
        StudioMethod::Get => Method::Get,
        StudioMethod::Post => Method::Post,
        // Studio's Decision API settings only.
        StudioMethod::Put => Method::Put,
        // Renaming and revoking Studio keys, deleting models and reading
        // file headers: the client builds them, but the desk sends none
        // yet, and this transport, shared with the engine, sends only the
        // three methods above.
        StudioMethod::Patch | StudioMethod::Delete | StudioMethod::Head => {
            return Err(Failure::Broken("method the desk does not send"));
        }
    };
    let mut wire = net::connect(address, limits.connect).map_err(|refused| match refused {
        Refused::NoAnswer => Failure::NotRunning,
        Refused::Secure => Failure::Secure,
    })?;
    exchange(
        &mut wire,
        &address.host_header(),
        &Request {
            method,
            path,
            bearer,
            json: request.body.as_deref(),
            content_type,
            mode: None,
            once: None,
        },
        limits,
        started,
    )
}

/// Writes `text` as a JSON string, quotes included, into `out`.
pub fn json_string(out: &mut Vec<u8>, text: &[u8]) {
    out.push(b'"');
    for &byte in text {
        match byte {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            0..=0x1f => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                out.extend_from_slice(b"\\u00");
                out.push(HEX[usize::from(byte >> 4)]);
                out.push(HEX[usize::from(byte & 0xf)]);
            }
            _ => out.push(byte),
        }
    }
    out.push(b'"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_addresses_are_read() {
        for good in [
            "http://127.0.0.1:5100",
            "http://127.0.0.1:5100/",
            " http://localhost:5100 ",
            "http://LOCALHOST:8080",
            "http://[::1]:5100",
            "http://127.1.2.3:443",
        ] {
            assert!(Address::parse(good).is_ok(), "{good}");
        }
        assert_eq!(
            Address::parse("http://localhost:5100").map(Address::url),
            Ok("http://127.0.0.1:5100".to_owned())
        );
        for (bad, why) in [
            ("https://127.0.0.1:5100", AddressRefused::NotAnAddress),
            ("127.0.0.1:5100", AddressRefused::NotAnAddress),
            ("http://127.0.0.1", AddressRefused::NotAnAddress),
            ("http://127.0.0.1:0", AddressRefused::NotAnAddress),
            ("http://127.0.0.1:70000", AddressRefused::NotAnAddress),
            ("http://127.0.0.1:5100/api", AddressRefused::NotAnAddress),
            ("http://user@127.0.0.1:5100", AddressRefused::NotAnAddress),
            ("http://127.0.0.1:5100?x=1", AddressRefused::NotAnAddress),
            ("http://192.168.1.4:5100", AddressRefused::NotLocal),
            ("http://0.0.0.0:5100", AddressRefused::NotLocal),
            ("http://example.com:5100", AddressRefused::NotLocal),
            (
                "http://localhost.example.com:5100",
                AddressRefused::NotLocal,
            ),
            ("http://[::]:5100", AddressRefused::NotLocal),
            ("http://[fe80::1]:5100", AddressRefused::NotLocal),
            ("", AddressRefused::NotAnAddress),
        ] {
            assert_eq!(Address::parse(bad), Err(why), "{bad}");
        }
        assert!(Address::parse(DEFAULT_URL).is_ok());
    }

    #[test]
    fn requests_carry_the_session_only_when_given() {
        let address = Address::parse(DEFAULT_URL).expect("address");
        let plain = encode(
            &address.host_header(),
            &Request {
                method: Method::Get,
                path: "/healthz",
                bearer: None,
                json: None,
                content_type: None,
                mode: None,
                once: None,
            },
        );
        let text = String::from_utf8(plain.to_vec()).expect("text");
        assert!(text.starts_with("GET /healthz HTTP/1.1\r\nHost: 127.0.0.1:5100\r\n"));
        assert!(text.contains("Connection: close\r\n"));
        assert!(!text.contains("Authorization"));
        assert!(text.ends_with("\r\n\r\n"));
        let session = "abc.def.ghi";
        let posted = encode(
            &address.host_header(),
            &Request {
                method: Method::Post,
                path: "/v1/auth/logout",
                bearer: Some(session),
                json: None,
                content_type: None,
                mode: None,
                once: None,
            },
        );
        let text = String::from_utf8(posted.to_vec()).expect("text");
        assert!(text.contains("Authorization: Bearer abc.def.ghi\r\n"));
        assert!(text.contains("Content-Length: 0\r\n"));
        assert!(!text.contains("X-FlintTrade-Mode"));
        // A Practice order says so, and says nothing else about a mode.
        let order = encode(
            &address.host_header(),
            &Request {
                method: Method::Post,
                path: "/api/v1/orders/place",
                bearer: Some(session),
                json: Some(b"{}"),
                content_type: None,
                mode: Some(Mode::Practice),
                once: None,
            },
        );
        let text = String::from_utf8(order.to_vec()).expect("text");
        assert_eq!(text.matches("X-FlintTrade-Mode").count(), 1);
        assert!(text.contains("X-FlintTrade-Mode: practice\r\n"));
    }

    #[test]
    fn both_framings_are_read() {
        let sized = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
        assert!(complete(sized));
        let response = parse(sized, 1024).expect("sized");
        assert_eq!(
            (response.status, response.body.as_slice()),
            (200, b"{}".as_slice())
        );
        let chunked = b"HTTP/1.1 503 Service Unavailable\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n{\"a\r\n4;x=y\r\n\":1}\r\n0\r\n\r\n";
        assert!(complete(chunked));
        let response = parse(chunked, 1024).expect("chunked");
        assert_eq!(response.status, 503);
        assert_eq!(response.body.as_slice(), b"{\"a\":1}");
        let until_close = b"HTTP/1.0 200 OK\r\n\r\nhello";
        assert!(!complete(until_close));
        assert_eq!(
            parse(until_close, 1024).expect("close").body.as_slice(),
            b"hello"
        );
        assert_eq!(
            parse(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n{}", 1024).map(|r| r.status),
            Err(Failure::Broken("short body"))
        );
        assert_eq!(
            parse(b"HTTP/1.1 200 OK\r\nContent-Length: 2048\r\n\r\n", 1024).map(|r| r.status),
            Err(Failure::TooLarge)
        );
        assert_eq!(
            parse(b"SSH-2.0\r\n\r\n", 1024).map(|r| r.status),
            Err(Failure::Broken("not HTTP/1"))
        );
        assert_eq!(
            parse(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n",
                1024
            )
            .map(|r| r.status),
            Err(Failure::Broken("chunk size"))
        );
    }

    #[test]
    fn studio_requests_go_through_the_same_transport() {
        use flinttrade_studio::address::StudioAddress;
        use flinttrade_studio::client::Client;
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("port").port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut seen = Vec::new();
            let mut buf = [0_u8; 1024];
            while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut buf).expect("read");
                if n == 0 {
                    break;
                }
                seen.extend_from_slice(&buf[..n]);
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\n\r\n{\"status\":\"ok\"}")
                .expect("write");
            String::from_utf8(seen).expect("text")
        });
        let address = StudioAddress::parse(&format!("http://127.0.0.1:{port}")).expect("address");
        let response = send_studio(
            &address,
            Client::new(address.clone()).liveness(),
            Limits::DESK,
        )
        .expect("send");
        assert_eq!(response.status, 200);
        let seen = server.join().expect("server");
        assert!(seen.starts_with("GET /api/liveness HTTP/1.1\r\n"), "{seen}");
        assert!(
            seen.contains(&format!("Host: 127.0.0.1:{port}\r\n")),
            "{seen}"
        );
        assert!(!seen.contains("Authorization"));

        // A request built for another address is refused, not sent.
        let other =
            StudioAddress::parse(&format!("http://127.0.0.1:{}", port.wrapping_add(1).max(1)))
                .expect("other");
        assert_eq!(
            send_studio(&address, Client::new(other).liveness(), Limits::DESK).map(|r| r.status),
            Err(Failure::Broken("not Studio's address"))
        );
    }

    #[test]
    fn json_strings_are_escaped() {
        let mut out = Vec::new();
        json_string(&mut out, b"a\"b\\c\nd\x01e \xe2\x82\xb9");
        assert_eq!(
            String::from_utf8(out).expect("text"),
            "\"a\\\"b\\\\c\\nd\\u0001e ₹\""
        );
        let mut out = Vec::new();
        json_string(&mut out, "pass\"word\\".as_bytes());
        let back: String = serde_json::from_slice(&out).expect("json");
        assert_eq!(back, "pass\"word\\");
    }
}
