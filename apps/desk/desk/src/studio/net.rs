//! The connection to Studio at the address the user gave.
//!
//! The address has already passed the Studio crate's rules
//! ([`StudioAddress::parse`]): plain `http` only to this computer or a
//! private network, `https` to any host. This module opens the connection
//! those rules allow and nothing else:
//!
//! - An IP address is connected to directly. `localhost` is taken as
//!   `127.0.0.1`, so it never goes to DNS.
//! - A name is looked up only for `https` (the address rules refuse a name
//!   over plain `http`), and each address the name gives is tried in turn.
//! - `https` checks Studio's certificate against the computer's own trusted
//!   certificates, through rustls with the ring provider. There is no way
//!   to skip that check.
//!
//! Each caller sends one request per connection and reads the answer; the
//! [`Wire`] is the byte pipe both kinds of connection share.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs as _};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use flinttrade_studio::address::{Host, StudioAddress};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

/// Why a connection could not be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Nothing answered at the address in time, or the name did not
    /// resolve.
    NoAnswer,
    /// The secure connection failed: the certificate was not trusted, did
    /// not name the host, or the server does not speak `https`.
    Secure,
}

/// An open connection to Studio, plain or secure.
pub enum Wire {
    /// `http`: this computer or a private network.
    Plain(TcpStream),
    /// `https`.
    Secure(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl std::fmt::Debug for Wire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Plain(_) => "Wire::Plain",
            Self::Secure(_) => "Wire::Secure",
        })
    }
}

impl Wire {
    fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(tcp) => tcp,
            Self::Secure(tls) => tls.get_ref(),
        }
    }

    /// Sets how long one read may wait.
    ///
    /// # Errors
    ///
    /// The socket's error.
    pub fn set_read_timeout(&self, timeout: Duration) -> io::Result<()> {
        self.tcp().set_read_timeout(Some(timeout))
    }

    /// Sets how long one write may wait.
    ///
    /// # Errors
    ///
    /// The socket's error.
    pub fn set_write_timeout(&self, timeout: Duration) -> io::Result<()> {
        self.tcp().set_write_timeout(Some(timeout))
    }
}

impl Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(tcp) => tcp.read(buf),
            Self::Secure(tls) => match tls.read(buf) {
                // A server that closes without saying so ends the body the
                // same way as over plain http.
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
                other => other,
            },
        }
    }
}

impl Write for Wire {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(tcp) => tcp.write(buf),
            Self::Secure(tls) => tls.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(tcp) => tcp.flush(),
            Self::Secure(tls) => tls.flush(),
        }
    }
}

/// Opens a connection to `address`, waiting at most `timeout` for each
/// address tried and for the secure handshake.
///
/// # Errors
///
/// [`Refused`].
pub fn connect(address: &StudioAddress, timeout: Duration) -> Result<Wire, Refused> {
    let tcp = open(address, timeout)?;
    let _ = tcp.set_nodelay(true);
    if !address.is_https() {
        return Ok(Wire::Plain(tcp));
    }
    let config = config().ok_or(Refused::Secure)?;
    let name = server_name(address.host()).ok_or(Refused::Secure)?;
    let connection = ClientConnection::new(config, name).map_err(|_| Refused::Secure)?;
    let mut tls = StreamOwned::new(connection, tcp);
    tls.sock
        .set_read_timeout(Some(timeout))
        .map_err(|_| Refused::NoAnswer)?;
    tls.sock
        .set_write_timeout(Some(timeout))
        .map_err(|_| Refused::NoAnswer)?;
    while tls.conn.is_handshaking() {
        tls.conn
            .complete_io(&mut tls.sock)
            .map_err(|_| Refused::Secure)?;
    }
    Ok(Wire::Secure(Box::new(tls)))
}

fn open(address: &StudioAddress, timeout: Duration) -> Result<TcpStream, Refused> {
    let port = address.port();
    let targets: Vec<SocketAddr> = match address.host() {
        Host::Ip(ip) => vec![SocketAddr::new(*ip, port)],
        host if host.is_localhost() => {
            vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)]
        }
        Host::Name(name) if address.is_https() => (name.as_str(), port)
            .to_socket_addrs()
            .map_err(|_| Refused::NoAnswer)?
            .collect(),
        // The address rules never let a name through over plain http.
        Host::Name(_) => return Err(Refused::NoAnswer),
    };
    targets
        .iter()
        .find_map(|target| TcpStream::connect_timeout(target, timeout).ok())
        .ok_or(Refused::NoAnswer)
}

fn server_name(host: &Host) -> Option<ServerName<'static>> {
    match host {
        Host::Ip(ip) => Some(ServerName::IpAddress((*ip).into())),
        Host::Name(name) => ServerName::try_from(name.clone()).ok(),
    }
}

/// The secure-connection settings, built once: the computer's trusted
/// certificates, rustls's safe protocol versions, no client certificate.
pub(crate) fn config() -> Option<Arc<ClientConfig>> {
    static CONFIG: OnceLock<Option<Arc<ClientConfig>>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let mut roots = RootCertStore::empty();
            let found = rustls_native_certs::load_native_certs();
            let _ = roots.add_parsable_certificates(found.certs);
            if roots.is_empty() {
                log::warn!("studio: no trusted certificates found on this computer");
            }
            // rustls marks the ring provider as without post-quantum key
            // exchange. The provider that has it, aws-lc-rs, is not in this
            // lock and needs a C build; ring is what gpui's own HTTP client
            // uses here. TLS 1.2 and 1.3 with ring's default suites.
            #[expect(deprecated, reason = "ring is the provider already in the lock")]
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .ok()
                .map(|builder| {
                    Arc::new(builder.with_root_certificates(roots).with_no_client_auth())
                })
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn plain_http_reaches_a_server_on_this_computer() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("port").port();
        for text in [
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}"),
        ] {
            let address = StudioAddress::parse(&text).expect("address");
            let wire = connect(&address, Duration::from_secs(2)).expect("connect");
            assert!(matches!(wire, Wire::Plain(_)), "{text}");
            let _ = listener.accept().expect("accept");
        }
    }

    #[test]
    fn nothing_listening_is_no_answer() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("port").port();
        drop(listener);
        let address = StudioAddress::parse(&format!("http://127.0.0.1:{port}")).expect("address");
        assert_eq!(
            connect(&address, Duration::from_millis(500)).map(|_| ()),
            Err(Refused::NoAnswer)
        );
    }

    #[test]
    fn https_to_a_server_that_is_not_secure_is_refused() {
        // A plain server answers the secure greeting with plain text, which
        // fails the handshake. Nothing is sent before the handshake ends.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("port").port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0_u8; 512];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
        });
        let address = StudioAddress::parse(&format!("https://127.0.0.1:{port}")).expect("address");
        assert_eq!(
            connect(&address, Duration::from_secs(2)).map(|_| ()),
            Err(Refused::Secure)
        );
        server.join().expect("server");
    }

    #[test]
    fn names_become_server_names_for_the_certificate_check() {
        assert!(server_name(&Host::Name("studio.example.com".to_owned())).is_some());
        assert!(server_name(&Host::Ip(IpAddr::V4(Ipv4Addr::LOCALHOST))).is_some());
    }
}
