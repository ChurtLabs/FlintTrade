//! Trade-log screenshots: data URLs, their base64, and the limits.

use serde::Serialize;

/// The most bytes a screenshot holds once decoded (2 MiB).
pub const MAX_BYTES: usize = 2 * 1024 * 1024;

/// The most base64 characters that can decode within [`MAX_BYTES`].
pub const MAX_BASE64_CHARS: usize = MAX_BYTES.div_ceil(3) * 4;

/// The most characters a trade key holds.
pub const MAX_TRADE_KEY_CHARS: usize = 300;

/// Why a screenshot was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// The trade key is empty or longer than [`MAX_TRADE_KEY_CHARS`].
    TradeKey,
    /// Not a `data:...;base64,...` URL.
    NotDataUrl,
    /// Not PNG, JPEG, WebP or GIF.
    ContentType,
    /// Larger than [`MAX_BYTES`].
    TooLarge,
    /// The payload is not strict base64.
    Base64,
    /// The payload decodes to nothing.
    Empty,
}

impl Refusal {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::TradeKey => "trade_key",
            Self::NotDataUrl => "not_data_url",
            Self::ContentType => "content_type",
            Self::TooLarge => "too_large",
            Self::Base64 => "base64",
            Self::Empty => "empty",
        }
    }
}

/// The file extension for a screenshot's content type; `bin` for any other.
#[must_use]
pub fn extension(content_type: &str) -> &'static str {
    match content_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "bin",
    }
}

/// Whether a trade key is non-empty and at most [`MAX_TRADE_KEY_CHARS`] characters.
#[must_use]
pub fn trade_key_ok(trade_key: &str) -> bool {
    !trade_key.is_empty() && trade_key.chars().count() <= MAX_TRADE_KEY_CHARS
}

/// A decoded screenshot data URL: its content type and bytes.
///
/// # Errors
///
/// The [`Refusal`] for a URL that is not a base64 data URL of a PNG, JPEG,
/// WebP or GIF of at most [`MAX_BYTES`].
pub fn decode_data_url(data_url: &str) -> Result<(&str, Vec<u8>), Refusal> {
    let (prefix, payload) = data_url.split_once(";base64,").ok_or(Refusal::NotDataUrl)?;
    let content_type = prefix.strip_prefix("data:").ok_or(Refusal::NotDataUrl)?;
    if extension(content_type) == "bin" {
        return Err(Refusal::ContentType);
    }
    if payload.chars().count() > MAX_BASE64_CHARS {
        return Err(Refusal::TooLarge);
    }
    let bytes = decode_strict(payload).ok_or(Refusal::Base64)?;
    if bytes.is_empty() {
        return Err(Refusal::Empty);
    }
    if bytes.len() > MAX_BYTES {
        return Err(Refusal::TooLarge);
    }
    Ok((content_type, bytes))
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn sextet(c: u8) -> Option<u32> {
    match c {
        b'A'..=b'Z' => Some(u32::from(c - b'A')),
        b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Python's `base64.b64decode(text, validate=True)`: the standard alphabet
/// only, a length that is a multiple of four, and one or two `=` only at
/// the end of the last group. Unused bits in the last character are ignored.
#[must_use]
pub fn decode_strict(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let data_len = bytes.iter().rposition(|b| *b != b'=').map_or(0, |i| i + 1);
    let pad = bytes.len() - data_len;
    if !bytes.len().is_multiple_of(4) || pad > 2 || (pad > 0 && data_len % 4 != 4 - pad) {
        return None;
    }
    let mut out = Vec::with_capacity(data_len * 3 / 4);
    let mut acc = 0_u32;
    let mut bits = 0;
    for &c in &bytes[..data_len] {
        acc = (acc << 6) | sextet(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((acc >> bits) & 0xff).unwrap_or(0));
        }
    }
    Some(out)
}

/// Standard base64 with padding.
#[must_use]
pub fn encode(bytes: &[u8]) -> String {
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
                let index = usize::try_from((n >> (18 - 6 * i)) & 63).unwrap_or(0);
                out.push(char::from(ALPHABET[index]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A screenshot as a data URL.
#[must_use]
pub fn data_url(content_type: &str, bytes: &[u8]) -> String {
    format!("data:{content_type};base64,{}", encode(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_base64_as_python() {
        assert_eq!(decode_strict("YWJj"), Some(b"abc".to_vec()));
        assert_eq!(decode_strict("YQ=="), Some(b"a".to_vec()));
        assert_eq!(decode_strict("YWI="), Some(b"ab".to_vec()));
        assert_eq!(decode_strict(""), Some(Vec::new()));
        for bad in [
            "YQ=", "YQ", "YQ===", "YQ==YQ==", "Y Q==", "=YQ=", "YW=j", "YW-j", "====",
        ] {
            assert_eq!(decode_strict(bad), None, "{bad}");
        }
        assert_eq!(encode(b"ab"), "YWI=");
        assert_eq!(encode(&[]), "");
    }
}
