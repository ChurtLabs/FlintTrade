//! Where a provider is.
//!
//! The companies' own addresses are fixed here. For a server the user names,
//! the address is checked the way Unsloth Studio's is
//! ([`flinttrade_studio::address`]): `https` may name any host, and plain
//! `http` is taken only for this computer and private networks, so a key
//! never crosses the internet unencrypted.

use flinttrade_models::jobs::Provider;
use flinttrade_studio::address::{Scheme, StudioAddress};

/// Ollama's own address on this computer, which the screen suggests.
pub const SUGGESTED: &str = "http://127.0.0.1:11434/v1";

/// How a provider is spoken to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speech {
    /// OpenAI's chat.
    OpenAi,
    /// Anthropic's messages.
    Claude,
    /// Google's content.
    Gemini,
    /// xAI's chat.
    Grok,
    /// OpenRouter's chat.
    OpenRouter,
    /// A server that answers as OpenAI's chat does.
    Alike,
}

/// Why an address was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// It is not an address, or it has more than a host, a port and a path.
    NotAnAddress,
    /// Plain `http` to somewhere outside this computer and private networks.
    Unencrypted,
    /// A server of the user's own is on this computer or a private network.
    NotOwn,
    /// Another company's server is reached by `https`.
    NotHttps,
}

/// One provider's place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    speech: Speech,
    /// Without a `/` at the end.
    base: String,
}

impl Place {
    /// Where `provider` is; `None` for one that has no fixed place.
    #[must_use]
    pub fn of(provider: Provider) -> Option<Self> {
        let (speech, base) = match provider {
            Provider::OpenAi => (Speech::OpenAi, "https://api.openai.com/v1"),
            Provider::Claude => (Speech::Claude, "https://api.anthropic.com/v1"),
            Provider::Gemini => (
                Speech::Gemini,
                "https://generativelanguage.googleapis.com/v1beta",
            ),
            Provider::Grok => (Speech::Grok, "https://api.grok.com/v1"),
            Provider::OpenRouter => (Speech::OpenRouter, "https://openrouter.ai/api/v1"),
            Provider::Local | Provider::OwnServer | Provider::Other | Provider::Copilot => {
                return None;
            }
        };
        Some(Self::at(speech, base))
    }

    /// A place spoken to as `speech` at `base`: for tests and for
    /// [`typed`](Self::typed), which checks it.
    #[must_use]
    pub fn at(speech: Speech, base: &str) -> Self {
        Self {
            speech,
            base: base.trim_end_matches('/').to_owned(),
        }
    }

    /// The place the user typed for `provider`, which is one they name.
    /// Without a path, `/v1` is meant.
    ///
    /// # Errors
    ///
    /// [`Refused`].
    pub fn typed(provider: Provider, text: &str) -> Result<Self, Refused> {
        let text = text.trim().trim_end_matches('/');
        let after = text.find("://").ok_or(Refused::NotAnAddress)? + 3;
        let slash = text[after..].find('/').map_or(text.len(), |at| after + at);
        let (server, path) = text.split_at(slash);
        let address = StudioAddress::parse(server).map_err(|why| {
            use flinttrade_studio::address::AddressRefused as Why;
            match why {
                Why::HttpName | Why::HttpPublic => Refused::Unencrypted,
                _ => Refused::NotAnAddress,
            }
        })?;
        let plain = |part: &str| {
            !part.is_empty()
                && !part.chars().all(|c| c == '.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
        };
        if !path.is_empty() && !path[1..].split('/').all(plain) {
            return Err(Refused::NotAnAddress);
        }
        match provider {
            // Plain http has passed only for this computer and private
            // networks.
            Provider::OwnServer
                if address.scheme() == Scheme::Http || address.is_this_computer() => {}
            Provider::OwnServer => return Err(Refused::NotOwn),
            _ if address.is_https() && !address.is_this_computer() => {}
            _ => return Err(Refused::NotHttps),
        }
        let path = if path.is_empty() { "/v1" } else { path };
        Ok(Self::at(
            Speech::Alike,
            &format!("{}{path}", address.base_url()),
        ))
    }

    /// How it is spoken to.
    #[must_use]
    pub const fn speech(&self) -> Speech {
        self.speech
    }

    /// Its address, with no `/` at the end.
    #[must_use]
    pub fn base(&self) -> &str {
        &self.base
    }
}
