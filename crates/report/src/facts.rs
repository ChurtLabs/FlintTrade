//! The facts a report may hold. Each has a closed list or a fixed shape.

use std::fmt;

use serde::{Deserialize, Serialize};

/// A closed list of names, each with the word a report shows.
macro_rules! names {
    ($(#[$doc:meta])* $name:ident { $($(#[$item:meta])* $variant:ident = $key:literal, $label:literal;)+ }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name {
            $($(#[$item])* #[serde(rename = $key)] $variant,)+
        }

        impl $name {
            /// Every one of them.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            /// The one named `key`, or `None`.
            #[must_use]
            pub fn from_key(key: &str) -> Option<Self> {
                match key {
                    $($key => Some(Self::$variant),)+
                    _ => None,
                }
            }

            /// Its name in requests and files.
            #[must_use]
            pub const fn key(self) -> &'static str {
                match self {
                    $(Self::$variant => $key,)+
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(match self {
                    $(Self::$variant => $label,)+
                })
            }
        }
    };
}

names! {
    /// Which of FlintTrade's programs failed.
    App {
        /// The window.
        Desk = "desk", "the desk";
        /// The program that runs beside it.
        Engine = "engine", "the engine";
    }
}

names! {
    /// Practice or Live.
    Mode {
        /// Practice.
        Practice = "practice", "Practice";
        /// Live.
        Live = "live", "Live";
    }
}

names! {
    /// The brokers FlintTrade knows.
    Broker {
        /// Delta Exchange.
        Delta = "delta", "Delta Exchange";
        /// Dhan.
        Dhan = "dhan", "Dhan";
        /// Groww.
        Groww = "groww", "Groww";
        /// INDmoney.
        IndMoney = "indmoney", "INDmoney";
        /// Kotak Neo.
        KotakNeo = "kotakneo", "Kotak Neo";
        /// TradeSmart.
        TradeSmart = "tradesmart", "TradeSmart";
        /// Upstox.
        Upstox = "upstox", "Upstox";
        /// Zerodha.
        Zerodha = "zerodha", "Zerodha";
    }
}

names! {
    /// The part of the app the problem is in.
    Screen {
        /// The AI agent.
        Agent = "agent", "AI agent";
        /// Strategies, schedules and scan alerts.
        Automation = "automation", "Automation";
        /// Backtests.
        Backtest = "backtest", "Backtest";
        /// Backup and restore.
        Backup = "backup", "Backup";
        /// Connecting a broker.
        Brokers = "brokers", "Brokers";
        /// Charts.
        Chart = "chart", "Chart";
        /// First run and sign-in.
        SignIn = "sign_in", "Sign-in";
        /// The trade journal.
        Journal = "journal", "Journal";
        /// Lessons.
        Learn = "learn", "Learn";
        /// News.
        News = "news", "News";
        /// The option chain and the option tools.
        Options = "options", "Options";
        /// The order ticket, the basket and the scalper.
        Order = "order", "Order";
        /// Orders and trades.
        Orders = "orders", "Orders";
        /// Holdings, positions and funds.
        Portfolio = "portfolio", "Portfolio";
        /// Remote access.
        Remote = "remote", "Remote access";
        /// Limits and the stop button.
        Safety = "safety", "Safety";
        /// Settings.
        Settings = "settings", "Settings";
        /// Updates.
        Updates = "updates", "Updates";
        /// The watchlist.
        Watchlist = "watchlist", "Watchlist";
        /// Something else.
        Other = "other", "Somewhere else";
    }
}

/// What a report says happened. Every part is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Facts {
    /// The program that crashed; `None` when the user reports a problem.
    pub crash: Option<App>,
    /// Where in the code it failed, as [`place`] writes it.
    pub place: Option<String>,
    /// The part of the app.
    pub screen: Option<Screen>,
    /// FlintTrade's own error code.
    pub code: Option<String>,
    /// The broker.
    pub broker: Option<Broker>,
    /// The broker's own error code.
    pub broker_code: Option<String>,
    /// Practice or Live.
    pub mode: Option<Mode>,
}

impl Facts {
    /// These facts without any code or place that does not have the shape
    /// one has. What does not fit is dropped, never shortened.
    #[must_use]
    pub fn checked(mut self) -> Self {
        self.code = self.code.filter(|code| is_code(code));
        let broker = self.broker;
        self.broker_code = self
            .broker_code
            .filter(|code| broker.is_some_and(|broker| is_broker_code(broker, code)));
        self.place = self.place.filter(|place| is_place(place));
        self
    }
}

/// Whether `code` looks like one of ours: `order_rule_blocked`. One word on
/// its own could be a name, so it needs an underscore.
fn is_code(code: &str) -> bool {
    code.len() <= 60
        && code.contains('_')
        && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

/// Whether `code` has the shape of `broker`'s error codes, or is an HTTP
/// status. An account number has neither.
fn is_broker_code(broker: Broker, code: &str) -> bool {
    let digits = |text: &str, from: usize, to: usize| {
        (from..=to).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
    };
    let after = |start: &str| code.strip_prefix(start);
    if digits(code, 3, 3) {
        return true;
    }
    match broker {
        Broker::Upstox => after("UDAPI").is_some_and(|rest| digits(rest, 3, 6)),
        Broker::Dhan => after("DH-").is_some_and(|rest| digits(rest, 3, 4)),
        Broker::Groww => after("GA").is_some_and(|rest| digits(rest, 3, 3)),
        Broker::Zerodha | Broker::IndMoney => code
            .strip_suffix("Exception")
            .is_some_and(|rest| rest.len() <= 40 && rest.bytes().all(|b| b.is_ascii_alphabetic())),
        Broker::Delta => is_code(code),
        Broker::KotakNeo | Broker::TradeSmart => false,
    }
}

/// Outside FlintTrade's and its libraries' code, or not known.
const ELSEWHERE: &str = "somewhere else";

/// Where in the code `file` and `line` are, without the folder it was built
/// in: that can hold a person's name.
#[must_use]
pub fn place(file: &str, line: u32) -> String {
    let file = file.replace('\\', "/");
    let after = |mark: &str| file.rfind(mark).map(|at| &file[at + mark.len()..]);
    let short = if let Some(rest) = after("/registry/src/") {
        // index.crates.io-1949cf8c6b5b557f/tokio-1.54.2/src/…
        rest.split_once('/').map(|(_, rest)| rest.to_owned())
    } else if let Some(rest) = after("/git/checkouts/") {
        // gpui-kit-0123456789abcdef/0123abc/crates/ui/src/…
        let mut parts = rest.splitn(3, '/');
        match (parts.next(), parts.next(), parts.next()) {
            (Some(name), Some(_), Some(rest)) => {
                let name = name.rsplit_once('-').map_or(name, |(name, _)| name);
                Some(format!("{name}/{rest}"))
            }
            _ => None,
        }
    } else if file.starts_with("/rustc/") || file.contains("/rustlib/src/rust/") {
        after("/library/").map(|rest| format!("library/{rest}"))
    } else if let Some(rest) = after("/crates/").or_else(|| file.strip_prefix("crates/")) {
        Some(format!("crates/{rest}"))
    } else if let Some(rest) = after("/apps/desk/") {
        Some(format!("apps/desk/{rest}"))
    } else if ["desk/src/", "core/src/", "ui/src/", "screens/src/"]
        .iter()
        .any(|start| file.starts_with(start))
    {
        Some(format!("apps/desk/{file}"))
    } else {
        None
    };
    short
        .map(|short| format!("{short}:{line}"))
        .filter(|place| is_place(place))
        .unwrap_or_else(|| ELSEWHERE.to_owned())
}

/// Whether `place` is one [`place`] could have written: a Rust source file,
/// relative, and its line.
fn is_place(place: &str) -> bool {
    if place == ELSEWHERE {
        return true;
    }
    let Some((file, line)) = place.rsplit_once(':') else {
        return false;
    };
    place.len() <= 160
        && file.ends_with(".rs")
        && file.contains("/src/")
        && !file.starts_with('/')
        && !file
            .split('/')
            .any(|part| part.is_empty() || part.starts_with('.'))
        && file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-+".contains(&b))
        && (1..=6).contains(&line.len())
        && line.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_never_holds_the_folder_it_was_built_in() {
        let cases = [
            (
                "/home/asha/FlintTrade/crates/host/src/child.rs",
                "crates/host/src/child.rs:7",
            ),
            ("crates/engine/src/live.rs", "crates/engine/src/live.rs:7"),
            (
                r"C:\Users\asha\FlintTrade\crates\view\src\agent.rs",
                "crates/view/src/agent.rs:7",
            ),
            ("desk/src/app.rs", "apps/desk/desk/src/app.rs:7"),
            (
                "/Users/asha/ft/apps/desk/ui/src/x.rs",
                "apps/desk/ui/src/x.rs:7",
            ),
            (
                "/home/asha/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tokio-1.54.2/src/sync/mutex.rs",
                "tokio-1.54.2/src/sync/mutex.rs:7",
            ),
            (
                "/home/asha/.cargo/git/checkouts/gpui-kit-0123456789abcdef/0123abc/crates/ui/src/x.rs",
                "gpui-kit/crates/ui/src/x.rs:7",
            ),
            (
                "/rustc/0123456789abcdef/library/core/src/option.rs",
                "library/core/src/option.rs:7",
            ),
            ("/home/asha/notes.rs", ELSEWHERE),
            ("/home/crates/asha b/src/x.rs", ELSEWHERE),
        ];
        for (file, expected) in cases {
            assert_eq!(place(file, 7), expected, "{file}");
        }
    }

    #[test]
    fn a_code_that_could_be_something_else_is_dropped() {
        let facts = |code: &str, broker, broker_code: &str| {
            Facts {
                code: Some(code.to_owned()),
                broker,
                broker_code: Some(broker_code.to_owned()),
                ..Facts::default()
            }
            .checked()
        };
        let kept = facts("order_rule_blocked", Some(Broker::Upstox), "UDAPI100050");
        assert_eq!(kept.code.as_deref(), Some("order_rule_blocked"));
        assert_eq!(kept.broker_code.as_deref(), Some("UDAPI100050"));
        for (broker, code) in [
            (Broker::Dhan, "DH-905"),
            (Broker::Groww, "GA001"),
            (Broker::Zerodha, "TokenException"),
            (Broker::Delta, "insufficient_margin"),
            (Broker::KotakNeo, "503"),
        ] {
            assert!(
                facts("", Some(broker), code).broker_code.is_some(),
                "{code}"
            );
        }
        for account in ["AB1234", "1100012345", "4XA77B", "asha", "UDAPI1000501234"] {
            for broker in Broker::ALL {
                let dropped = facts(account, Some(*broker), account);
                assert_eq!(
                    (dropped.code, dropped.broker_code),
                    (None, None),
                    "{account}"
                );
            }
        }
        assert_eq!(facts("", None, "DH-905").broker_code, None);
    }
}
