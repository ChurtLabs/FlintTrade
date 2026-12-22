//! The Studio window's view model: the desk's connection to Unsloth Studio,
//! in words.
//!
//! The user installs and runs Studio with its own installer, on this
//! computer or on another machine, and gives the desk its address and an API
//! key made in Studio. The desk's runner fills a [`StudioStatus`] from its
//! own state (the address, whether a connection is being checked, how the
//! last check ended) and [`connection_lines`] words it for the Connection
//! tab. This crate does not depend on the Studio crate, so the runner maps
//! its own types onto the plain ones here.
//!
//! Read only. Nothing here connects to anything, and no key is ever part of
//! the status.

use crate::system::{Line, Tone};
use crate::words::studio as w;

/// Why an address was refused, before anything was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressFault {
    /// Nothing was typed.
    Empty,
    /// Not written as `scheme://host:port`.
    NotAnAddress,
    /// A scheme other than `http` or `https`.
    Scheme,
    /// A user name or password in the address.
    UserInfo,
    /// A path other than `/`.
    Path,
    /// A query.
    Query,
    /// A fragment.
    Fragment,
    /// A host that is not an IP address or a well-formed name.
    Host,
    /// A port that is not a number from 1 to 65535.
    Port,
    /// An address no server listens on.
    Unusable,
    /// Plain `http` with a host name other than `localhost`.
    HttpName,
    /// Plain `http` outside this computer and the private ranges.
    HttpPublic,
}

impl AddressFault {
    /// The reason, as a short phrase after "Address refused: ".
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Empty => w::ADDRESS_EMPTY,
            Self::NotAnAddress => w::ADDRESS_NOT_AN_ADDRESS,
            Self::Scheme => w::ADDRESS_SCHEME,
            Self::UserInfo => w::ADDRESS_USER_INFO,
            Self::Path => w::ADDRESS_PATH,
            Self::Query => w::ADDRESS_QUERY,
            Self::Fragment => w::ADDRESS_FRAGMENT,
            Self::Host => w::ADDRESS_HOST,
            Self::Port => w::ADDRESS_PORT,
            Self::Unusable => w::ADDRESS_UNUSABLE,
            Self::HttpName => w::ADDRESS_HTTP_NAME,
            Self::HttpPublic => w::ADDRESS_HTTP_PUBLIC,
        }
    }
}

/// Why the key was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyFault {
    /// No key was typed.
    Missing,
    /// What was typed is not a Studio key.
    NotAKey,
    /// Studio did not accept it.
    Refused,
}

impl KeyFault {
    /// The words for it, a whole sentence.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Missing => w::KEY_MISSING,
            Self::NotAKey => w::KEY_NOT_A_KEY,
            Self::Refused => w::KEY_REFUSED_DETAIL,
        }
    }
}

/// Why Studio could not be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreachable {
    /// Nothing answered at the address, or not in time.
    NoAnswer,
    /// Something answered, but not Studio.
    NotStudio,
    /// The encrypted connection could not be made: the certificate is not
    /// trusted, or the server does not speak https.
    Secure,
    /// Studio answered with an error.
    Failed,
}

impl Unreachable {
    /// The words for it, a whole sentence.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::NoAnswer => w::UNREACHABLE_NO_ANSWER,
            Self::NotStudio => w::UNREACHABLE_NOT_STUDIO,
            Self::Secure => w::UNREACHABLE_SECURE,
            Self::Failed => w::UNREACHABLE_FAILED,
        }
    }
}

/// Where the desk's connection to Studio stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Connection {
    /// No key held: never connected, or disconnected.
    #[default]
    NotConnected,
    /// Checking the address and the key.
    Connecting,
    /// Studio answered and took the key.
    Connected,
    /// The address was refused before anything was sent.
    AddressRefused(AddressFault),
    /// The key was refused, by the desk or by Studio. The desk holds no key.
    KeyRefused(KeyFault),
    /// Studio could not be reached. The desk holds no key.
    Unreachable(Unreachable),
}

/// Everything the Connection tab shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StudioStatus {
    /// Where the connection stands.
    pub connection: Connection,
    /// The address connected to, or last tried, as the desk writes it.
    pub address: Option<String>,
    /// Whether that address is `https`.
    pub encrypted: bool,
    /// The release the desk's client was written for, `2026.12.14`.
    pub version: String,
    /// Its commit, in full.
    pub commit: String,
}

fn line(label: &'static str, value: impl Into<String>, tone: Tone) -> Line {
    Line {
        label,
        value: value.into(),
        detail: None,
        tone,
    }
}

fn with_detail(mut l: Line, detail: &str) -> Line {
    l.detail = Some(detail.to_owned());
    l
}

/// The status line: Not connected, Connecting, Connected, Address refused
/// with its reason, Key refused or Studio not reachable, with why.
#[must_use]
pub fn status_line(connection: Connection) -> Line {
    match connection {
        Connection::NotConnected => with_detail(
            line(w::STATUS, w::NOT_CONNECTED, Tone::Plain),
            w::NOT_CONNECTED_DETAIL,
        ),
        Connection::Connecting => line(w::STATUS, w::CONNECTING, Tone::Plain),
        Connection::Connected => line(w::STATUS, w::CONNECTED, Tone::Good),
        Connection::AddressRefused(fault) => {
            line(w::STATUS, w::address_refused(fault.label()), Tone::Bad)
        }
        Connection::KeyRefused(fault) => {
            with_detail(line(w::STATUS, w::KEY_REFUSED, Tone::Bad), fault.label())
        }
        Connection::Unreachable(why) => {
            with_detail(line(w::STATUS, w::UNREACHABLE, Tone::Bad), why.label())
        }
    }
}

/// The Connection tab's lines, in order: the status, the address with
/// whether the key travels encrypted, where the key is kept, and the release
/// the desk was written for.
#[must_use]
pub fn connection_lines(status: &StudioStatus) -> Vec<Line> {
    let mut lines = vec![status_line(status.connection)];
    if let Some(address) = &status.address {
        let detail = if status.encrypted {
            w::ENCRYPTED
        } else {
            w::NOT_ENCRYPTED
        };
        lines.push(with_detail(
            line(w::ADDRESS, address.clone(), Tone::Plain),
            detail,
        ));
    }
    let key = if status.connection == Connection::Connected {
        line(w::KEY, w::KEY_HELD, Tone::Good)
    } else {
        line(w::KEY, w::KEY_NONE, Tone::Plain)
    };
    lines.push(with_detail(key, w::KEY_DETAIL));
    lines.push(with_detail(
        line(
            w::VERSION,
            w::version(&status.version, &status.commit),
            Tone::Plain,
        ),
        w::VERSION_DETAIL,
    ));
    lines
}

/// What the Connection tab's buttons may do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Buttons {
    /// Connect (or connect again with what is typed) is allowed.
    pub connect: bool,
    /// Disconnect is allowed.
    pub disconnect: bool,
    /// Open Studio in the browser is allowed.
    pub open: bool,
}

/// Which buttons are live: Connect whenever no check is running,
/// Disconnect and the browser only while connected.
#[must_use]
pub const fn buttons(connection: Connection) -> Buttons {
    let connected = matches!(connection, Connection::Connected);
    Buttons {
        connect: !matches!(connection, Connection::Connecting),
        disconnect: connected,
        open: connected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> StudioStatus {
        StudioStatus {
            connection: Connection::Connected,
            address: Some("http://127.0.0.1:8888".to_owned()),
            encrypted: false,
            version: "2026.12.14".to_owned(),
            commit: "01bb3ee8504b776179b984d7db728372f96187ae".to_owned(),
        }
    }

    #[test]
    fn lines_come_in_order() {
        let lines = connection_lines(&status());
        let labels: Vec<_> = lines.iter().map(|l| l.label).collect();
        assert_eq!(labels, [w::STATUS, w::ADDRESS, w::KEY, w::VERSION]);
        assert_eq!(lines[0].value, w::CONNECTED);
        assert_eq!(lines[0].tone, Tone::Good);
        assert_eq!(lines[1].detail.as_deref(), Some(w::NOT_ENCRYPTED));
        assert_eq!(lines[2].value, w::KEY_HELD);
        assert_eq!(lines[3].value, "2026.12.14 (01bb3ee)");
    }

    #[test]
    fn no_address_no_address_line_and_no_key() {
        let s = StudioStatus {
            connection: Connection::NotConnected,
            address: None,
            ..status()
        };
        let lines = connection_lines(&s);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].value, w::NOT_CONNECTED);
        assert_eq!(lines[1].value, w::KEY_NONE);
        let https = StudioStatus {
            encrypted: true,
            ..status()
        };
        assert_eq!(
            connection_lines(&https)[1].detail.as_deref(),
            Some(w::ENCRYPTED)
        );
    }

    #[test]
    fn each_state_says_what_happened() {
        for (connection, value, tone) in [
            (Connection::NotConnected, w::NOT_CONNECTED, Tone::Plain),
            (Connection::Connecting, w::CONNECTING, Tone::Plain),
            (Connection::Connected, w::CONNECTED, Tone::Good),
            (
                Connection::KeyRefused(KeyFault::Refused),
                w::KEY_REFUSED,
                Tone::Bad,
            ),
            (
                Connection::Unreachable(Unreachable::NoAnswer),
                w::UNREACHABLE,
                Tone::Bad,
            ),
        ] {
            let l = status_line(connection);
            assert_eq!((l.value.as_str(), l.tone), (value, tone), "{connection:?}");
        }
        let refused = status_line(Connection::AddressRefused(AddressFault::HttpPublic));
        assert_eq!(
            refused.value,
            format!("Address refused: {}", w::ADDRESS_HTTP_PUBLIC)
        );
        assert_eq!(refused.tone, Tone::Bad);
        let key = status_line(Connection::KeyRefused(KeyFault::NotAKey));
        assert_eq!(key.detail.as_deref(), Some(w::KEY_NOT_A_KEY));
        let secure = status_line(Connection::Unreachable(Unreachable::Secure));
        assert_eq!(secure.detail.as_deref(), Some(w::UNREACHABLE_SECURE));
    }

    #[test]
    fn every_reason_has_its_own_words() {
        let faults = [
            AddressFault::Empty,
            AddressFault::NotAnAddress,
            AddressFault::Scheme,
            AddressFault::UserInfo,
            AddressFault::Path,
            AddressFault::Query,
            AddressFault::Fragment,
            AddressFault::Host,
            AddressFault::Port,
            AddressFault::Unusable,
            AddressFault::HttpName,
            AddressFault::HttpPublic,
        ];
        let mut seen = std::collections::HashSet::new();
        for fault in faults {
            assert!(seen.insert(fault.label()), "{fault:?}");
            assert!(!fault.label().is_empty());
        }
    }

    #[test]
    fn buttons_follow_the_connection() {
        let connected = buttons(Connection::Connected);
        assert!(connected.connect && connected.disconnect && connected.open);
        let checking = buttons(Connection::Connecting);
        assert!(!checking.connect && !checking.disconnect && !checking.open);
        for connection in [
            Connection::NotConnected,
            Connection::AddressRefused(AddressFault::Path),
            Connection::KeyRefused(KeyFault::Refused),
            Connection::Unreachable(Unreachable::NotStudio),
        ] {
            let b = buttons(connection);
            assert!(b.connect && !b.disconnect && !b.open, "{connection:?}");
        }
    }
}
