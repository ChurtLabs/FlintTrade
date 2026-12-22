//! The desk's connection to Unsloth Studio.
//!
//! The user installs and runs Studio with Studio's own installer, makes an
//! API key in Studio's own screens, and types Studio's address and that key
//! into the Studio window's Connection tab. [`StudioRunner`] is one entity
//! the desk keeps for its whole run: it checks the address, asks Studio
//! once whether it takes the key, and holds the key for the Assistant and
//! training. Nothing is sent until the user presses Connect.
//!
//! The address follows the Studio crate's rules
//! ([`flinttrade_studio::address`]): plain `http` only to this computer or a
//! private network (Tailscale's included), `https` to any host. Studio on
//! another computer is started there with its own `--host` on such a
//! network.
//!
//! The key is held in memory only. It is wiped when dropped, it is never
//! written to disk or to the log, and `Debug` never shows it. Disconnect
//! drops it, and so does quitting. The key moves to FlintTrade's vault
//! once the desk opens the vault; until then the user types it again after
//! each start. The address is saved with the desk's other settings.
//!
//! What the runner never does:
//!
//! - install, start, stop or watch Studio;
//! - place, change or cancel an order, or talk to the engine at all;
//! - send the key before the address has passed its rules, or to a server
//!   that does not answer as Studio.

pub mod chat;
pub mod decision;
pub mod train;

pub use flinttrade_desk_core::studio::stream;

use flinttrade_studio::address::{AddressRefused, StudioAddress};
use flinttrade_studio::api::Liveness;
use flinttrade_studio::client::{self, Client};
use flinttrade_studio::key::{Access, ApiKey};
use flinttrade_studio::pin::{UNSLOTH_COMMIT, UNSLOTH_VERSION};
use flinttrade_view::assistant::Reach;
use flinttrade_view::studio::{AddressFault, Connection, KeyFault, StudioStatus, Unreachable};
use gpui_kit::*;

use crate::engine::http::{self, Failure, Limits};
use crate::logbook;

/// The user's one key, held under both of FlintTrade's roles: the
/// Assistant's (chat only) and the engine's (loading models and training).
struct Keys {
    assistant: ApiKey,
    engine: ApiKey,
}

impl Keys {
    fn new(key: ApiKey) -> Self {
        Self {
            assistant: key.for_access(Access::Inference),
            engine: key,
        }
    }
}

/// The desk's connection to Studio.
pub struct StudioRunner {
    /// The address connected to, last tried, or saved in the settings.
    address: Option<StudioAddress>,
    connection: Connection,
    keys: Option<Keys>,
    /// Bumped on every Connect and Disconnect, so a check that finishes
    /// after the user moved on is thrown away.
    round: u64,
    _on_quit: Subscription,
}

impl StudioRunner {
    /// The runner, with the address saved in the settings, if any. Nothing
    /// is sent.
    pub fn new(saved: Option<StudioAddress>, cx: &mut Context<'_, Self>) -> Self {
        let on_quit = cx.on_app_quit(|this: &mut Self, _cx| {
            this.keys = None;
            async {}
        });
        Self {
            address: saved,
            connection: Connection::NotConnected,
            keys: None,
            round: 0,
            _on_quit: on_quit,
        }
    }

    /// What the address field starts with: the address connected to, last
    /// tried or saved, or Studio's usual address on this computer.
    pub fn address_text(&self) -> String {
        self.address.as_ref().map_or_else(
            || StudioAddress::default().base_url(),
            StudioAddress::base_url,
        )
    }

    /// Studio's address, for building requests. Requests are sent only
    /// while [`StudioRunner::reach`] is ready.
    pub fn address(&self) -> StudioAddress {
        self.address.clone().unwrap_or_default()
    }

    /// The key for `access`, while connected.
    pub fn key(&self, access: Access) -> Option<&ApiKey> {
        let keys = self.keys.as_ref()?;
        match access {
            Access::Inference => Some(&keys.assistant),
            Access::Full => Some(&keys.engine),
        }
    }

    /// Where the connection stands.
    pub const fn connection(&self) -> Connection {
        self.connection
    }

    /// Whether the Assistant and training can reach Studio.
    pub const fn reach(&self) -> Reach {
        match self.connection {
            Connection::Connected => Reach::Ready,
            Connection::Connecting => Reach::Connecting,
            _ => Reach::NotConnected,
        }
    }

    /// Everything the Connection tab shows.
    pub fn status(&self) -> StudioStatus {
        StudioStatus {
            connection: self.connection,
            address: self.address.as_ref().map(StudioAddress::base_url),
            encrypted: self.address.as_ref().is_some_and(StudioAddress::is_https),
            version: UNSLOTH_VERSION.to_owned(),
            commit: UNSLOTH_COMMIT.to_owned(),
        }
    }

    /// Where Studio's own screens open in the browser, while connected.
    pub fn browser_url(&self) -> Option<String> {
        if self.connection != Connection::Connected {
            return None;
        }
        self.address.as_ref().map(|a| format!("{}/", a.base_url()))
    }

    /// The user pressed Connect with `address_text` and `key_text`. Checks
    /// the address and the key's form here, then asks Studio in the
    /// background. Returns the address when it passed its rules, for the
    /// settings. `key_text` is wiped whatever happens.
    pub fn connect(
        &mut self,
        address_text: &str,
        key_text: String,
        cx: &mut Context<'_, Self>,
    ) -> Option<StudioAddress> {
        self.round += 1;
        self.keys = None;
        let address = match StudioAddress::parse(address_text) {
            Ok(address) => address,
            Err(refused) => {
                wipe(key_text);
                self.connection = Connection::AddressRefused(address_fault(refused));
                cx.notify();
                return None;
            }
        };
        self.address = Some(address.clone());
        let trimmed = key_text.trim().to_owned();
        wipe(key_text);
        if trimmed.is_empty() {
            self.connection = Connection::KeyRefused(KeyFault::Missing);
            cx.notify();
            return Some(address);
        }
        // A refused text is wiped by `ApiKey::new`.
        let Ok(key) = ApiKey::new(trimmed, Access::Full) else {
            self.connection = Connection::KeyRefused(KeyFault::NotAKey);
            cx.notify();
            return Some(address);
        };
        self.connection = Connection::Connecting;
        let round = self.round;
        let target = address.clone();
        let job = cx
            .background_executor()
            .spawn(async move { (check(&target, &key, Limits::DESK), key) });
        cx.spawn(async move |this, cx| {
            let (checked, key) = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.round != round {
                    // Disconnected, or connected again, meanwhile.
                    return;
                }
                this.connection = match checked {
                    Checked::Connected => {
                        logbook::note("studio: connected");
                        this.keys = Some(Keys::new(key));
                        Connection::Connected
                    }
                    Checked::KeyRefused => {
                        logbook::note("studio: the key was refused");
                        Connection::KeyRefused(KeyFault::Refused)
                    }
                    Checked::Unreachable(why) => {
                        logbook::note(&format!("studio: not reachable ({why:?})"));
                        Connection::Unreachable(why)
                    }
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        Some(address)
    }

    /// The user pressed Disconnect: the key is dropped from memory.
    pub fn disconnect(&mut self, cx: &mut Context<'_, Self>) {
        self.round += 1;
        self.keys = None;
        self.connection = Connection::NotConnected;
        cx.notify();
    }

    /// Studio answered 401 to the key during later work: the key is
    /// dropped, and the user connects again with a key made in Studio.
    pub fn key_refused(&mut self, cx: &mut Context<'_, Self>) {
        if self.keys.is_none() {
            return;
        }
        logbook::note("studio: the key was refused; dropped");
        self.round += 1;
        self.keys = None;
        self.connection = Connection::KeyRefused(KeyFault::Refused);
        cx.notify();
    }
}

/// Wipes a string's bytes before it is freed.
fn wipe(text: String) {
    let mut bytes = text.into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

const fn address_fault(refused: AddressRefused) -> AddressFault {
    match refused {
        AddressRefused::Empty => AddressFault::Empty,
        AddressRefused::NotAnAddress => AddressFault::NotAnAddress,
        AddressRefused::Scheme => AddressFault::Scheme,
        AddressRefused::UserInfo => AddressFault::UserInfo,
        AddressRefused::Path => AddressFault::Path,
        AddressRefused::Query => AddressFault::Query,
        AddressRefused::Fragment => AddressFault::Fragment,
        AddressRefused::Host => AddressFault::Host,
        AddressRefused::Port => AddressFault::Port,
        AddressRefused::Unusable => AddressFault::Unusable,
        AddressRefused::HttpName => AddressFault::HttpName,
        AddressRefused::HttpPublic => AddressFault::HttpPublic,
    }
}

/// What the Connect check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Checked {
    Connected,
    KeyRefused,
    Unreachable(Unreachable),
}

/// Asks Studio at `address` whether it is Studio (`GET /api/liveness`, no
/// key), then whether it takes `key` (`GET /api/inference/status`, a cheap
/// read). Each request is sent once, and the key only after the first
/// answer was Studio's.
fn check(address: &StudioAddress, key: &ApiKey, limits: Limits) -> Checked {
    let client = Client::new(address.clone());
    let live = match http::send_studio(address, client.liveness(), limits) {
        Ok(answer) => answer,
        Err(Failure::NotRunning) => return Checked::Unreachable(Unreachable::NoAnswer),
        Err(Failure::Secure) => return Checked::Unreachable(Unreachable::Secure),
        // Something answered, but not as Studio does.
        Err(_) => return Checked::Unreachable(Unreachable::NotStudio),
    };
    match client::read::<Liveness>(live.status, &live.body) {
        Ok(liveness) if liveness.is_live_studio() => {}
        _ => return Checked::Unreachable(Unreachable::NotStudio),
    }
    let Ok(request) = client.inference_status(key) else {
        return Checked::KeyRefused;
    };
    match http::send_studio(address, request, limits) {
        Ok(answer) if (200..300).contains(&answer.status) => Checked::Connected,
        Ok(answer) if answer.status == 401 || answer.status == 403 => Checked::KeyRefused,
        Ok(_) | Err(Failure::TimedOut | Failure::Broken(_) | Failure::TooLarge) => {
            Checked::Unreachable(Unreachable::Failed)
        }
        Err(Failure::NotRunning) => Checked::Unreachable(Unreachable::NoAnswer),
        Err(Failure::Secure) => Checked::Unreachable(Unreachable::Secure),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::time::Duration;

    const LIVE: &str =
        r#"{"status":"alive","service":"Unsloth UI Backend","desktop_protocol_version":1}"#;

    fn answer(status: u16, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    /// A server on this computer that answers each request in turn with the
    /// next of `answers`, and sends back the request heads it read.
    fn serve(answers: Vec<Vec<u8>>) -> (StudioAddress, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("port").port();
        let (seen_tx, seen) = mpsc::channel();
        std::thread::spawn(move || {
            for reply in answers {
                let Ok((mut socket, _)) = listener.accept() else {
                    return;
                };
                let mut head = Vec::new();
                let mut buffer = [0_u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => head.extend_from_slice(&buffer[..n]),
                    }
                }
                let _ = seen_tx.send(String::from_utf8_lossy(&head).into_owned());
                let _ = socket.write_all(&reply);
            }
        });
        let address =
            StudioAddress::parse(&format!("http://127.0.0.1:{port}")).expect("an address");
        (address, seen)
    }

    fn key() -> ApiKey {
        ApiKey::new("sk-unsloth-made_in_studio".to_owned(), Access::Full).expect("a key")
    }

    fn quick() -> Limits {
        Limits {
            connect: Duration::from_millis(500),
            total: Duration::from_secs(3),
            body: 1 << 16,
        }
    }

    #[::core::prelude::v1::test]
    fn studio_that_takes_the_key_is_connected() {
        let (address, seen) = serve(vec![
            answer(200, LIVE),
            answer(200, r#"{"active_model":null}"#),
        ]);
        assert_eq!(check(&address, &key(), quick()), Checked::Connected);
        let first = seen.recv().expect("liveness");
        assert!(
            first.starts_with("GET /api/liveness HTTP/1.1\r\n"),
            "{first}"
        );
        assert!(!first.contains("Authorization"), "the key went to liveness");
        let second = seen.recv().expect("status");
        assert!(
            second.starts_with("GET /api/inference/status HTTP/1.1\r\n"),
            "{second}"
        );
        assert!(second.contains("Authorization: Bearer sk-unsloth-made_in_studio\r\n"));
    }

    #[::core::prelude::v1::test]
    fn a_refused_key_is_key_refused() {
        for status in [401, 403] {
            let (address, _) = serve(vec![
                answer(200, LIVE),
                answer(status, r#"{"detail":"Invalid API key"}"#),
            ]);
            assert_eq!(check(&address, &key(), quick()), Checked::KeyRefused);
        }
    }

    #[::core::prelude::v1::test]
    fn another_program_gets_no_key() {
        let (address, seen) = serve(vec![answer(200, r#"{"status":"ok"}"#)]);
        assert_eq!(
            check(&address, &key(), quick()),
            Checked::Unreachable(Unreachable::NotStudio)
        );
        let first = seen.recv().expect("liveness");
        assert!(!first.contains("Authorization"));
        // Only the liveness request was sent.
        assert!(seen.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[::core::prelude::v1::test]
    fn nothing_listening_is_no_answer() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("port").port();
        drop(listener);
        let address = StudioAddress::parse(&format!("http://127.0.0.1:{port}")).expect("address");
        assert_eq!(
            check(&address, &key(), quick()),
            Checked::Unreachable(Unreachable::NoAnswer)
        );
    }

    #[::core::prelude::v1::test]
    fn a_server_error_on_the_key_check_is_not_reachable() {
        let (address, _) = serve(vec![answer(200, LIVE), answer(500, "{}")]);
        assert_eq!(
            check(&address, &key(), quick()),
            Checked::Unreachable(Unreachable::Failed)
        );
    }

    #[::core::prelude::v1::test]
    fn every_address_refusal_has_a_fault() {
        for (text, fault) in [
            ("", AddressFault::Empty),
            ("ftp://127.0.0.1:8888", AddressFault::Scheme),
            ("http://me@127.0.0.1:8888", AddressFault::UserInfo),
            ("http://127.0.0.1:8888/api", AddressFault::Path),
            ("http://127.0.0.1:8888/?a=1", AddressFault::Query),
            ("http://127.0.0.1:8888/#a", AddressFault::Fragment),
            ("http://studio.example.com:8888", AddressFault::HttpName),
            ("http://8.8.8.8:8888", AddressFault::HttpPublic),
        ] {
            let refused = StudioAddress::parse(text).expect_err(text);
            assert_eq!(address_fault(refused), fault, "{text}");
        }
    }

    #[::core::prelude::v1::test]
    fn the_runner_starts_no_program_and_writes_no_file() {
        let source = include_str!("mod.rs");
        for banned in [
            concat!("std::process", "::Command"),
            concat!("engine::", "client"),
            concat!("write_", "json"),
            concat!("std::fs", "::write"),
        ] {
            assert!(!source.contains(banned), "{banned}");
        }
    }
}
