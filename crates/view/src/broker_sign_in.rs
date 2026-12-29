//! Signing in to a broker from the desk, in words: why the engine did not
//! do it, what can be typed as an account's id, and where each broker keeps
//! its keys. Nothing here holds a key, a token or a PIN.

use crate::engine::{AccountRefusal, LoginMethod};
use crate::words::broker_sign_in as w;

/// Why a sign-in or a removal was not done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// The store for keys is not open.
    VaultClosed,
    /// Something is missing or malformed.
    Invalid,
    /// Another change is on its way.
    Busy,
    /// No such account.
    NotFound,
    /// What is kept cannot sign in by itself.
    FreshNeeded,
    /// The broker's page was open too long.
    PageExpired,
    /// The person did not agree.
    Cancelled,
    /// The broker said no.
    Refused,
    /// The broker gave no clear answer.
    Unconfirmed,
    /// Another user signed in.
    WrongUser,
    /// The same user is connected already.
    AlreadyConnected,
    /// Another broker's account has the id.
    NameTaken,
    /// It could not be kept.
    NotSaved,
    /// The session may not change accounts.
    NotAllowed,
    /// Asked again too soon.
    TooSoon,
    /// The desk got no answer.
    NoReply,
    /// The page's address is not one to open.
    BadPage,
    /// A code this client does not know.
    Unknown,
}

impl Problem {
    /// The engine's refusal, by its code.
    #[must_use]
    pub fn of(refusal: &AccountRefusal) -> Self {
        match refusal.error.as_deref().unwrap_or_default() {
            "account_setup_vault_closed" => Self::VaultClosed,
            "account_setup_invalid" => Self::Invalid,
            "account_setup_conflict" => Self::Busy,
            "account_not_found" => Self::NotFound,
            "account_fresh_sign_in_needed" => Self::FreshNeeded,
            "account_sign_in_expired" => Self::PageExpired,
            "account_sign_in_cancelled" => Self::Cancelled,
            "account_sign_in_refused" => Self::Refused,
            "account_sign_in_unconfirmed" => Self::Unconfirmed,
            "account_wrong_user" => Self::WrongUser,
            "account_already_connected" => Self::AlreadyConnected,
            "account_name_taken" => Self::NameTaken,
            "account_not_saved" => Self::NotSaved,
            "account_scope_required" | "account_setup_scope_required" => Self::NotAllowed,
            "account_reconnect_cooldown" => Self::TooSoon,
            _ => Self::Unknown,
        }
    }

    /// What it says, about the broker named.
    #[must_use]
    pub fn words(self, broker: &str) -> String {
        match self {
            Self::VaultClosed => w::VAULT_CLOSED,
            Self::Invalid => w::INVALID,
            Self::Busy => w::BUSY,
            Self::NotFound => w::NOT_FOUND,
            Self::FreshNeeded => w::FRESH_NEEDED,
            Self::PageExpired => w::PAGE_EXPIRED,
            Self::Cancelled => w::CANCELLED,
            Self::AlreadyConnected => w::ALREADY_CONNECTED,
            Self::NameTaken => w::NAME_TAKEN,
            Self::NotSaved => w::NOT_SAVED,
            Self::NotAllowed => w::NOT_ALLOWED,
            Self::TooSoon => w::TOO_SOON,
            Self::NoReply => w::NO_REPLY,
            Self::BadPage => w::BAD_PAGE,
            Self::Unknown => w::UNKNOWN,
            Self::Refused => return w::refused(broker),
            Self::Unconfirmed => return w::unconfirmed(broker),
            Self::WrongUser => return w::wrong_user(broker),
        }
        .to_owned()
    }
}

/// Whether `id` can be an account's id in FlintTrade: 1 to 128 letters,
/// digits and `. _ : @ + -`, with at least one letter or digit.
#[must_use]
pub fn id_is_good(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:@+-".contains(&b))
        && id.bytes().any(|b| b.is_ascii_alphanumeric())
}

/// The box of `method` that asks for the client id itself, when it has one:
/// the account goes by the same id, so it is asked for once.
#[must_use]
pub fn asks_for_id(method: &LoginMethod) -> bool {
    method.fields.iter().any(|field| field.name == CLIENT_ID)
}

/// The box that asks for the client id.
pub const CLIENT_ID: &str = "client_id";

/// The page where the person makes a key at the broker, for the brokers
/// that have one to go to.
#[must_use]
pub fn site(adapter: &str) -> Option<&'static str> {
    Some(match adapter {
        "upstox" => "https://account.upstox.com/developer/apps",
        "zerodha" => "https://developers.kite.trade/",
        "dhan" => "https://web.dhan.co/",
        "groww" => "https://groww.in/trade-api/api-keys",
        "indmoney" => "https://www.indstocks.com/features/api-trading",
        _ => return None,
    })
}

/// The host of a page the desk may open: over HTTPS, with a plain host name
/// and nothing before it.
#[must_use]
pub fn page_host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    let plain = host.contains('.')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    plain.then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_refusal_says_what_to_do() {
        let of = |code: &str| {
            Problem::of(&AccountRefusal {
                error: Some(code.to_owned()),
                retry_after: None,
            })
        };
        assert_eq!(of("account_wrong_user"), Problem::WrongUser);
        assert_eq!(of("account_reconnect_cooldown"), Problem::TooSoon);
        assert_eq!(of("something_new"), Problem::Unknown);
        assert!(
            of("account_sign_in_refused")
                .words("Upstox")
                .starts_with("Upstox did not accept these.")
        );
    }

    #[test]
    fn an_account_id_is_what_the_vault_takes() {
        for good in ["AB1234", "1100001234", "main-2", "a@b"] {
            assert!(id_is_good(good), "{good}");
        }
        for bad in ["", "two words", "a/b", "--", "₹1", &"x".repeat(129)] {
            assert!(!id_is_good(bad), "{bad}");
        }
    }

    #[test]
    fn only_a_plain_https_page_is_opened() {
        assert_eq!(
            page_host("https://api.upstox.com/v2/login?x=1"),
            Some("api.upstox.com")
        );
        assert_eq!(
            page_host("https://kite.zerodha.com"),
            Some("kite.zerodha.com")
        );
        for bad in [
            "http://api.upstox.com/",
            "file:///etc/passwd",
            "https://api.upstox.com@evil.example/",
            "https://localhost/",
            "https:///x",
        ] {
            assert_eq!(page_host(bad), None, "{bad}");
        }
        for broker in ["upstox", "zerodha", "dhan", "groww", "indmoney"] {
            assert!(page_host(site(broker).expect("a site")).is_some());
        }
    }
}
