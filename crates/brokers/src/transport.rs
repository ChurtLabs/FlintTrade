//! The HTTP layer, behind a trait so tests answer from a mock.

use std::future::Future;

use crate::secret::AccessToken;

/// An HTTP method a broker write or read uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// GET.
    Get,
    /// POST.
    Post,
    /// PUT.
    Put,
    /// DELETE.
    Delete,
}

impl Method {
    /// The method's name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }
}

/// One request to a broker, before the host and the token are added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The method.
    pub method: Method,
    /// The API path, such as `/v2/order/place`.
    pub path: &'static str,
    /// Query parameters, in order, not yet encoded.
    pub query: Vec<(&'static str, String)>,
    /// The JSON body, when there is one.
    pub body: Option<String>,
}

/// A broker's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// The HTTP status.
    pub status: u16,
    /// The status line's reason phrase, or empty.
    pub reason: String,
    /// The body, as text.
    pub body: String,
}

/// Why a request got no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    /// The request could not be sent or its answer read. Whether the broker
    /// acted on it is unknown.
    Failed,
    /// The client is set up so that it will not send this request (the
    /// sandbox does not serve the path).
    Refused,
}

impl TransportError {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Failed => "transport_failed",
            Self::Refused => "transport_refused",
        }
    }
}

/// Sends a request and reads the whole answer.
///
/// Any HTTP status is an answer; only a request that got none is an error.
pub trait Transport {
    /// Sends `request` with `token` as its bearer token.
    fn send(
        &self,
        token: &AccessToken,
        request: &Request,
    ) -> impl Future<Output = Result<Response, TransportError>>;
}

/// The query string for `params`, percent-encoding everything outside the
/// unreserved characters.
#[must_use]
pub fn encode_query(params: &[(&str, String)]) -> String {
    let mut out = String::new();
    for (index, (key, value)) in params.iter().enumerate() {
        if index > 0 {
            out.push('&');
        }
        encode_into(&mut out, key);
        out.push('=');
        encode_into(&mut out, value);
    }
    out
}

/// `text` percent-encoded, as one part of a path.
pub(crate) fn encode(text: &str) -> String {
    let mut out = String::new();
    encode_into(&mut out, text);
    out
}

fn encode_into(out: &mut String, text: &str) {
    use std::fmt::Write as _;
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_is_percent_encoded() {
        let query = encode_query(&[("order_id", "25 01|x".to_owned()), ("a", "~b".to_owned())]);
        assert_eq!(query, "order_id=25%2001%7Cx&a=~b");
    }
}
