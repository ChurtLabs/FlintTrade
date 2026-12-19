//! The WebSocket to Upstox's price feed: blocking, on the feed's own
//! thread, over rustls with the ring provider and the computer's own
//! trusted certificates (the same settings the Studio connection uses,
//! [`crate::studio::net`]). tungstenite does the WebSocket handshake and
//! framing only; none of its own TLS features are on, so there is no
//! aws-lc and no OpenSSL.
//!
//! The address is the one-time `wss://` address the engine gave. It holds
//! a one-time code, so it is never logged: errors here name the kind of
//! failure, never the address.

use std::io;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs as _};
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::{ClientConnection, StreamOwned};
use tungstenite::{Message, WebSocket, error::Error as WsError, handshake::HandshakeError};

use super::source::{Connection, Incoming, OpenError, Transport};

/// How long a connection, the TLS handshake and the WebSocket handshake may
/// each take.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The biggest frame the desk reads. Upstox's frames are a few kilobytes;
/// a snapshot of every subscribed key stays well under this.
const MAX_MESSAGE: usize = 8 * 1024 * 1024;

/// The host and port of a `wss://` address, and whether it is one the desk
/// opens: `wss` only, a host, no user part.
#[must_use]
pub fn host_port(address: &str) -> Option<(String, u16)> {
    let rest = address.strip_prefix("wss://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.contains(']') || host.ends_with(']') => {
            (host, port.parse().ok()?)
        }
        _ => (authority, 443),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() {
        return None;
    }
    Some((host.to_owned(), port))
}

/// Opens real connections.
#[derive(Debug, Clone, Copy, Default)]
pub struct Wss;

/// One open feed connection.
pub struct Socket {
    ws: WebSocket<StreamOwned<ClientConnection, TcpStream>>,
}

impl std::fmt::Debug for Socket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Socket")
    }
}

impl Transport for Wss {
    type Conn = Socket;

    fn open(&mut self, address: &str) -> Result<Socket, OpenError> {
        let (host, port) = host_port(address).ok_or(OpenError::Refused)?;
        let targets: Vec<SocketAddr> = (host.as_str(), port)
            .to_socket_addrs()
            .map_err(|_| OpenError::NoAnswer)?
            .collect();
        let tcp = targets
            .iter()
            .find_map(|target| TcpStream::connect_timeout(target, CONNECT_TIMEOUT).ok())
            .ok_or(OpenError::NoAnswer)?;
        let _ = tcp.set_nodelay(true);
        tcp.set_read_timeout(Some(CONNECT_TIMEOUT))
            .map_err(|_| OpenError::NoAnswer)?;
        tcp.set_write_timeout(Some(CONNECT_TIMEOUT))
            .map_err(|_| OpenError::NoAnswer)?;
        let config = crate::studio::net::config().ok_or(OpenError::Secure)?;
        let name = ServerName::try_from(host).map_err(|_| OpenError::Refused)?;
        let connection = ClientConnection::new(config, name).map_err(|_| OpenError::Secure)?;
        let mut tls = StreamOwned::new(connection, tcp);
        while tls.conn.is_handshaking() {
            tls.conn
                .complete_io(&mut tls.sock)
                .map_err(|_| OpenError::Secure)?;
        }
        let config = tungstenite::protocol::WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let (ws, _) = tungstenite::client::client_with_config(address, tls, Some(config)).map_err(
            |error| match error {
                HandshakeError::Failure(WsError::Http(answer)) => {
                    handshake_refusal(answer.status().as_u16())
                }
                HandshakeError::Failure(_) | HandshakeError::Interrupted(_) => OpenError::NoAnswer,
            },
        )?;
        Ok(Socket { ws })
    }
}

/// What a refused WebSocket handshake means: 401 and 403 are a sign-in
/// that has run out (Upstox tokens end early every morning); anything else
/// may pass.
#[must_use]
pub const fn handshake_refusal(status: u16) -> OpenError {
    match status {
        401 | 403 => OpenError::Unauthorised,
        _ => OpenError::NoAnswer,
    }
}

impl Connection for Socket {
    fn send(&mut self, frame: Vec<u8>) -> io::Result<()> {
        self.ws
            .send(Message::binary(frame))
            .map_err(|_| io::Error::other("feed send failed"))
    }

    fn next(&mut self, wait: Duration) -> Incoming {
        let _ = self.ws.get_ref().sock.set_read_timeout(Some(wait));
        match self.ws.read() {
            Ok(Message::Binary(bytes)) => Incoming::Frame(bytes.to_vec()),
            // Pings are answered by tungstenite on the next read or write;
            // text and pongs carry nothing the desk reads.
            Ok(Message::Ping(_) | Message::Pong(_) | Message::Text(_) | Message::Frame(_)) => {
                Incoming::Quiet
            }
            Ok(Message::Close(_)) | Err(WsError::ConnectionClosed | WsError::AlreadyClosed) => {
                Incoming::Closed
            }
            Err(WsError::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Incoming::Quiet
            }
            Err(_) => Incoming::Failed,
        }
    }

    fn close(&mut self) {
        let _ = self.ws.close(None);
        let _ = self.ws.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_wss_address_with_a_host_is_opened() {
        assert_eq!(
            host_port("wss://feed.example.invalid/market-data-feeder/v3/feeds?code=x"),
            Some(("feed.example.invalid".to_owned(), 443))
        );
        assert_eq!(
            host_port("wss://feed.example.invalid:8443?code=x"),
            Some(("feed.example.invalid".to_owned(), 8443))
        );
        assert_eq!(
            host_port("wss://[::1]:9443/x"),
            Some(("::1".to_owned(), 9443))
        );
        for refused in [
            "ws://feed.example.invalid/x",
            "https://feed.example.invalid/x",
            "wss:///x",
            "wss://user@feed.example.invalid/x",
            "wss://feed.example.invalid:port/x",
            "",
        ] {
            assert_eq!(host_port(refused), None, "{refused}");
        }
    }

    #[test]
    fn a_refused_handshake_reads_as_signed_out_only_for_401_and_403() {
        assert_eq!(handshake_refusal(401), OpenError::Unauthorised);
        assert_eq!(handshake_refusal(403), OpenError::Unauthorised);
        assert_eq!(handshake_refusal(500), OpenError::NoAnswer);
        assert_eq!(handshake_refusal(429), OpenError::NoAnswer);
    }

    #[test]
    fn an_address_that_is_not_wss_is_refused_before_any_connection() {
        assert_eq!(
            Wss.open("ws://127.0.0.1:1/x").map(|_| ()),
            Err(OpenError::Refused)
        );
    }
}
