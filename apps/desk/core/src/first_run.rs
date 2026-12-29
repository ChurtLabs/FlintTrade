//! The first ten minutes, without a window: what the account's boxes take,
//! where setup stands, and the kinds of trader a desk is laid out for.
//!
//! The engine makes the account and has the last word on what it takes;
//! these checks only say what is wrong before anything is sent.

use flinttrade_view::{engine::AuthStatus, words::first_run as w};

/// The fewest characters in a password, as the engine has it.
pub const PASSWORD_LEAST: usize = 8;

/// What setup still needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// There is no account.
    Account,
    /// There is one, but setup stopped before the end.
    Finish,
}

/// What setup still needs, from the engine's answer. An engine too old to
/// say whether setup finished is taken to have finished it.
#[must_use]
pub fn need(status: &AuthStatus) -> Option<Need> {
    if status.migration_blocked.is_some() || status.is_locked {
        None
    } else if !status.is_setup {
        Some(Need::Account)
    } else if status.setup_finished == Some(false) {
        Some(Need::Finish)
    } else {
        None
    }
}

/// Whether `name` is a username: 3 to 32 letters, digits, `_` or `-`.
#[must_use]
pub fn username_ok(name: &str) -> bool {
    (3..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Whether `email` reads as an address: something, an `@`, and a host with
/// a dot inside it.
#[must_use]
pub fn email_ok(email: &str) -> bool {
    let Some((name, host)) = email.split_once('@') else {
        return false;
    };
    !name.is_empty()
        && email.len() <= 254
        && !host.contains('@')
        && host.split('.').count() > 1
        && host.split('.').all(|part| !part.is_empty())
        && !email.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Whether `password` is long enough. It is counted in characters.
#[must_use]
pub fn password_ok(password: &[u8]) -> bool {
    std::str::from_utf8(password).is_ok_and(|p| p.chars().count() >= PASSWORD_LEAST)
}

/// What is wrong with `pin`, if anything: not six digits, or one anybody
/// would try first (all the same, or counting up or down).
#[must_use]
pub fn pin_fault(pin: &[u8]) -> Option<&'static str> {
    if !crate::pin::is_six_digit_pin(pin) {
        return Some(w::PIN_WRONG);
    }
    let steps = |by: i16| {
        pin.windows(2)
            .all(|two| i16::from(two[1]) - i16::from(two[0]) == by)
    };
    (steps(0) || steps(1) || steps(-1)).then_some(w::PIN_EASY)
}

/// The kinds of trader the desk has screens for today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraderKind {
    /// Still learning.
    Learning,
    /// Buys options.
    BuyOptions,
    /// Sells options.
    SellOptions,
    /// In and out within minutes.
    Scalp,
    /// Trades futures.
    Futures,
    /// Buys and sells shares within the day.
    SharesToday,
    /// Holds shares for days or weeks.
    Hold,
    /// Buys today and sells tomorrow.
    Tomorrow,
    /// Pledges shares for margin.
    Pledge,
    /// Runs strategies.
    Strategies,
}

impl TraderKind {
    /// Every kind, in the order the window shows them.
    pub const ALL: [Self; 10] = [
        Self::Learning,
        Self::BuyOptions,
        Self::SellOptions,
        Self::Scalp,
        Self::Futures,
        Self::SharesToday,
        Self::Hold,
        Self::Tomorrow,
        Self::Pledge,
        Self::Strategies,
    ];

    /// Its name, then what its layout holds.
    #[must_use]
    pub const fn words(self) -> (&'static str, &'static str) {
        match self {
            Self::Learning => w::LEARNING,
            Self::BuyOptions => w::BUY_OPTIONS,
            Self::SellOptions => w::SELL_OPTIONS,
            Self::Scalp => w::SCALP,
            Self::Futures => w::FUTURES,
            Self::SharesToday => w::SHARES_TODAY,
            Self::Hold => w::HOLD,
            Self::Tomorrow => w::TOMORROW,
            Self::Pledge => w::PLEDGE,
            Self::Strategies => w::STRATEGIES,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(json: serde_json::Value) -> AuthStatus {
        serde_json::from_value(json).expect("a status")
    }

    #[test]
    fn setup_is_needed_only_until_it_has_finished() {
        let s = |set_up: bool, finished: Option<bool>| {
            status(serde_json::json!({"is_setup": set_up, "is_locked": false,
                "has_pin": set_up, "setup_finished": finished}))
        };
        assert_eq!(need(&s(false, Some(false))), Some(Need::Account));
        assert_eq!(need(&s(false, None)), Some(Need::Account));
        assert_eq!(need(&s(true, Some(false))), Some(Need::Finish));
        assert_eq!(need(&s(true, Some(true))), None);
        assert_eq!(need(&s(true, None)), None);
        // Start-up paused, or sign-in locked: that comes first.
        let paused = status(serde_json::json!({"is_setup": false, "is_locked": false,
            "has_pin": false, "migration_blocked": "why"}));
        assert_eq!(need(&paused), None);
        let locked = status(serde_json::json!({"is_setup": true, "is_locked": true,
            "has_pin": true, "setup_finished": false}));
        assert_eq!(need(&locked), None);
    }

    #[test]
    fn the_boxes_say_what_is_wrong_before_anything_is_sent() {
        assert!(username_ok("asha_k-7"));
        for bad in ["", "ab", "asha k", "asha.k", "आशा", &"a".repeat(33)] {
            assert!(!username_ok(bad), "{bad}");
        }
        assert!(email_ok("asha@example.co.in"));
        for bad in [
            "",
            "asha",
            "@example.com",
            "asha@",
            "asha@example",
            "a b@example.com",
            "asha@example.",
            "a@b@example.com",
        ] {
            assert!(!email_ok(bad), "{bad}");
        }
        // Passwords of one length, built and not written out. Each Hindi
        // letter is three bytes, so bytes counted for characters would show.
        for letters in ['a'..='z', 'क'..='ह'] {
            let typed = |many: usize| letters.clone().take(many).collect::<String>();
            assert!(password_ok(typed(PASSWORD_LEAST).as_bytes()));
            assert!(!password_ok(typed(PASSWORD_LEAST - 1).as_bytes()));
        }
        assert_eq!(pin_fault(b"482913"), None);
        for easy in [b"111111", b"123456", b"987654"] {
            assert_eq!(pin_fault(easy), Some(w::PIN_EASY));
        }
        for bad in [&b"12345"[..], b"12a456", b""] {
            assert_eq!(pin_fault(bad), Some(w::PIN_WRONG));
        }
    }

    #[test]
    fn every_kind_has_its_own_name() {
        let names: Vec<_> = TraderKind::ALL.iter().map(|k| k.words().0).collect();
        for (i, name) in names.iter().enumerate() {
            assert!(!names[i + 1..].contains(name), "{name}");
        }
    }
}
