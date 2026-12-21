//! The broker access token, kept out of every printout.

/// A broker session's access token.
///
/// It has no `Display`, and its `Debug` shows only that a token is there, so
/// logging a session, a request or an error never writes it. A transport
/// reads it with [`expose_secret`](Self::expose_secret), only to put it in
/// the request's authorization header.
pub struct AccessToken(String);

impl AccessToken {
    /// Wraps a token.
    #[must_use]
    pub const fn new(token: String) -> Self {
        Self(token)
    }

    /// The token's text, for the authorization header and nothing else.
    #[must_use]
    pub fn expose_secret(&self) -> &str {
        &self.0
    }

    /// Whether the token is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccessToken(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_the_token() {
        let token = AccessToken::new("eyJ-made-up-token".to_owned());
        let printed = format!("{token:?} {:?}", Some(&token));
        assert!(!printed.contains("made-up"), "{printed}");
        assert_eq!(token.expose_secret(), "eyJ-made-up-token");
    }
}
