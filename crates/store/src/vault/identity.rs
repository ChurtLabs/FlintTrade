//! Broker selectors, vault identities and the inert setup record, checked as
//! the Python vault checks them.

use std::fmt;
use std::net::Ipv6Addr;

use crate::pyjson::{self, Style, Value};

/// The largest generation a selector can reach (`i64::MAX`).
pub const GENERATION_MAX: i64 = i64::MAX;

/// The adapter id older FlintTrade releases used for a bridge account. Older
/// vaults can hold it, so it is recognised here, but nothing reads, writes or
/// lists credentials under it.
pub(crate) const BRIDGE_ADAPTER: &str = "openalgo";
pub(crate) const BRIDGE_ACCOUNT: &str = "default";

/// One account within one routing adapter, compared exactly.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BrokerSelector {
    adapter_id: String,
    account_id: String,
}

/// A selector or version that is not well formed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("broker_selector_invalid")]
pub struct SelectorInvalid;

impl BrokerSelector {
    /// A selector, if both parts are well formed: the adapter is 1 to 64 of
    /// `a-z 0-9 _ -` starting with a letter or digit, and the account is 1 to
    /// 128 of `A-Z a-z 0-9 . _ : @ + -` with at least one letter or digit.
    ///
    /// # Errors
    ///
    /// [`SelectorInvalid`] otherwise.
    pub fn new(adapter_id: &str, account_id: &str) -> Result<BrokerSelector, SelectorInvalid> {
        if !adapter_valid(adapter_id) || !account_valid(account_id) {
            return Err(SelectorInvalid);
        }
        Ok(BrokerSelector {
            adapter_id: adapter_id.to_owned(),
            account_id: account_id.to_owned(),
        })
    }

    /// The routing adapter.
    #[must_use]
    pub fn adapter_id(&self) -> &str {
        &self.adapter_id
    }

    /// The account within it.
    #[must_use]
    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    pub(crate) fn is_bridge(&self) -> bool {
        self.adapter_id == BRIDGE_ADAPTER
    }

    pub(crate) fn is_reserved_bridge(&self) -> bool {
        self.adapter_id == BRIDGE_ADAPTER && self.account_id == BRIDGE_ACCOUNT
    }
}

impl fmt::Display for BrokerSelector {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:{}", self.adapter_id, self.account_id)
    }
}

pub(crate) fn adapter_valid(value: &str) -> bool {
    let bytes = value.as_bytes();
    (1..=64).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

pub(crate) fn account_valid(value: &str) -> bool {
    let bytes = value.as_bytes();
    (1..=128).contains(&bytes.len())
        && bytes.iter().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'@' | b'+' | b'-')
        })
        && bytes.iter().any(u8::is_ascii_alphanumeric)
}

/// A random version-4 UUID in canonical lower-case text.
pub(crate) fn new_uuid() -> String {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).expect("the operating system's random source");
    uuid4_from(bytes)
}

/// The version-4 UUID made of these bytes, as Python's
/// `UUID(bytes=..., version=4)` makes it.
pub(crate) fn uuid4_from(mut bytes: [u8; 16]) -> String {
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// Whether text is a version-4 RFC 4122 UUID written exactly as Python's
/// `str(UUID(...))` writes it.
pub(crate) fn is_canonical_uuid4(value: &str) -> bool {
    let bytes = value.as_bytes();
    is_canonical_uuid(value) && bytes[14] == b'4' && matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
}

/// Whether text is a UUID of any version, written as Python's
/// `str(UUID(...))` writes it.
pub(crate) fn is_canonical_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(byte),
        })
}

/// The canonical text of a bridge setup record, or `None` if it is not one
/// the Python vault accepts. Setup records exist only for the bridge adapter:
/// a `base_url` of `http` or `https`, a host and an optional port, and an
/// optional `ws_port`.
pub(crate) fn normalise_setup(selector: &BrokerSelector, setup: &Value) -> Option<String> {
    if !selector.is_bridge() {
        return None;
    }
    let Value::Object(entries) = setup else {
        return None;
    };
    let keys: Vec<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
    if !(keys == ["base_url"]
        || (keys.len() == 2 && keys.contains(&"base_url") && keys.contains(&"ws_port")))
    {
        return None;
    }
    let base = setup.get("base_url")?.as_str()?;
    if base.len() > 2048
        || !base.is_ascii()
        || base
            .bytes()
            .any(|byte| byte <= 32 || byte == 127 || matches!(byte, b'\\' | b'?' | b'#'))
    {
        return None;
    }
    let (scheme, netloc, path) = split_url(base)?;
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https")
        || netloc.is_empty()
        || !matches!(path, "" | "/")
        || netloc.contains('@')
        || netloc.contains('%')
    {
        return None;
    }
    let (host, tail) = if let Some(inner) = netloc.strip_prefix('[') {
        let end = inner.find(']')?;
        let address: Ipv6Addr = inner[..end].parse().ok()?;
        (format!("[{address}]"), &inner[end + 1..])
    } else {
        let (host, tail) = match netloc.find(':') {
            Some(colon) => (&netloc[..colon], &netloc[colon..]),
            None => (netloc, ""),
        };
        let labels = host.strip_suffix('.').unwrap_or(host);
        if host.is_empty() || host.len() > 253 || !labels.split('.').all(label_valid) {
            return None;
        }
        (host.to_ascii_lowercase(), tail)
    };
    if !tail.is_empty() {
        let port = tail.strip_prefix(':')?;
        if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let number = port.trim_start_matches('0');
        if number.is_empty()
            || number.len() > 5
            || !(1..=65_535).contains(&number.parse::<u32>().ok()?)
        {
            return None;
        }
    }
    let mut result = vec![(
        "base_url".to_owned(),
        Value::Str(format!("{scheme}://{host}{tail}")),
    )];
    if let Some(ws_port) = setup.get("ws_port") {
        let port = ws_port.as_i64()?;
        if !(1..=65_535).contains(&port) {
            return None;
        }
        result.push(("ws_port".to_owned(), Value::int(port)));
    }
    let encoded = pyjson::dumps(
        &Value::Object(result),
        Style {
            sort_keys: true,
            ..Style::COMPACT
        },
    );
    (encoded.len() <= 4096).then_some(encoded)
}

fn label_valid(label: &str) -> bool {
    let bytes = label.as_bytes();
    (1..=63).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
}

/// `urllib.parse.urlsplit`'s scheme, netloc and path for the ASCII text that
/// reaches it here (no query, fragment, spaces or controls).
fn split_url(url: &str) -> Option<(&str, &str, &str)> {
    let colon = url.find(':')?;
    let scheme = &url[..colon];
    let first = scheme.bytes().next()?;
    if !first.is_ascii_alphabetic()
        || !scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
    {
        return None;
    }
    let rest = &url[colon + 1..];
    let Some(after) = rest.strip_prefix("//") else {
        return Some((scheme, "", rest));
    };
    let end = after.find('/').unwrap_or(after.len());
    let netloc = &after[..end];
    if netloc.contains('[') != netloc.contains(']') {
        return None;
    }
    Some((scheme, netloc, &after[end..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bridge() -> BrokerSelector {
        BrokerSelector::new(BRIDGE_ADAPTER, "desk").expect("valid")
    }

    #[test]
    fn selectors_follow_the_python_rules() {
        assert!(BrokerSelector::new("dhan", "AB1234").is_ok());
        assert!(BrokerSelector::new("dhan_sandbox", "a.b:c@d+e-f").is_ok());
        for (adapter, account) in [
            ("Dhan", "A1"),
            ("_dhan", "A1"),
            ("dhan", "..."),
            ("dhan", ""),
            ("dhan", "a b"),
        ] {
            assert_eq!(
                BrokerSelector::new(adapter, account),
                Err(SelectorInvalid),
                "{adapter}:{account}"
            );
        }
        assert!(BrokerSelector::new(&"a".repeat(64), "x").is_ok());
        assert!(BrokerSelector::new(&"a".repeat(65), "x").is_err());
    }

    #[test]
    fn uuids_are_version_four_and_canonical() {
        for _ in 0..32 {
            assert!(is_canonical_uuid4(&new_uuid()));
        }
        assert!(is_canonical_uuid4("384bdd4b-929f-4ead-b171-d8351c9eb9b0"));
        assert!(!is_canonical_uuid4("384BDD4B-929F-4EAD-B171-D8351C9EB9B0"));
        assert!(!is_canonical_uuid4("384bdd4b-929f-1ead-b171-d8351c9eb9b0"));
        assert!(!is_canonical_uuid4("384bdd4b-929f-4ead-c171-d8351c9eb9b0"));
    }

    #[test]
    fn setup_records_match_the_recorded_python_answers() {
        let text = include_str!("../../tests/fixtures/vault/setup_cases.json");
        let Value::Array(cases) = pyjson::parse(text).expect("setup_cases.json") else {
            panic!("a list of cases");
        };
        assert!(cases.len() > 20);
        for case in &cases {
            let adapter = case
                .get("adapter")
                .and_then(Value::as_str)
                .expect("adapter");
            let selector = BrokerSelector::new(adapter, "default").expect("selector");
            let setup = case.get("setup").expect("setup");
            let expected = case.get("normalised").and_then(Value::as_str);
            assert_eq!(
                normalise_setup(&selector, setup).as_deref(),
                expected,
                "{}",
                pyjson::dumps(setup, Style::COMPACT)
            );
        }
    }

    #[test]
    fn setup_records_normalise_as_python_does() {
        let cases = [
            (
                r#"{"base_url": "HTTP://Example.COM:0080/"}"#,
                Some(r#"{"base_url":"http://example.com:0080"}"#),
            ),
            (
                r#"{"ws_port": 8765, "base_url": "https://[::FFFF:1.2.3.4]"}"#,
                Some(r#"{"base_url":"https://[::ffff:1.2.3.4]","ws_port":8765}"#),
            ),
            (
                r#"{"base_url": "http://host."}"#,
                Some(r#"{"base_url":"http://host."}"#),
            ),
            (r#"{"base_url": "http://a@b"}"#, None),
            (r#"{"base_url": "http://host/path"}"#, None),
            (r#"{"base_url": "ftp://host"}"#, None),
            (r#"{"base_url": "http://host:0"}"#, None),
            (r#"{"base_url": "http://-host"}"#, None),
            (r#"{"base_url": "http://host", "extra": 1}"#, None),
            (r#"{"base_url": "http://host", "ws_port": 70000}"#, None),
        ];
        for (text, expected) in cases {
            let value = pyjson::parse(text).expect("json");
            assert_eq!(
                normalise_setup(&bridge(), &value).as_deref(),
                expected,
                "{text}"
            );
        }
        let plain = BrokerSelector::new("dhan", "A1").expect("valid");
        assert_eq!(
            normalise_setup(
                &plain,
                &pyjson::parse(r#"{"base_url": "http://h"}"#).expect("json")
            ),
            None
        );
    }
}
