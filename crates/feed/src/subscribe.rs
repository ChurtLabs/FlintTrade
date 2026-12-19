//! Subscriptions: the requests that move a connection from the instruments
//! it has to the instruments wanted.
//!
//! A request is JSON, sent as a binary WebSocket frame:
//! `{"guid": "...", "method": "sub", "data": {"mode": "full",
//! "instrumentKeys": ["NSE_FO|35000"]}}`. `method` is `sub`, `change_mode`
//! or `unsub`; an `unsub` carries no mode. The caller gives each request's
//! `guid`, so nothing here needs a clock or randomness.
//!
//! One connection holds at most, per mode: `ltpc` 5000 keys, `option_greeks`
//! 3000 and `full` 2000 when it is the only mode in use; 2000, 2000 and 1500
//! when more than one mode is in use. `full_d30` needs Upstox Plus and is
//! refused.

use std::collections::BTreeMap;
use std::fmt;

use flinttrade_core::brokers::upstox::{from_upstox_instrument_key, to_upstox_instrument_key};
use flinttrade_core::codes::Exchange;
use serde::Serialize;

use crate::FeedError;

/// A subscription mode FlintTrade uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mode {
    /// Last price, time and quantity, and the previous close.
    Ltpc,
    /// Last price, the best level, volume, open interest, IV and the Greeks.
    OptionGreeks,
    /// Everything in `ltpc`, five depth levels, volume, open interest, IV
    /// and, for an option, the Greeks.
    Full,
}

impl Mode {
    /// Every mode, in the order requests for them are sent.
    pub const ALL: [Self; 3] = [Self::Ltpc, Self::OptionGreeks, Self::Full];

    /// The wire name: `ltpc`, `option_greeks` or `full`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Ltpc => "ltpc",
            Self::OptionGreeks => "option_greeks",
            Self::Full => "full",
        }
    }

    /// The mode a wire name names.
    ///
    /// # Errors
    ///
    /// [`FeedError::ModeNotSupported`] for `full_d30` (Upstox Plus) and any
    /// other name.
    pub fn parse(code: &str) -> Result<Self, FeedError> {
        Self::ALL
            .into_iter()
            .find(|mode| mode.code() == code)
            .ok_or_else(|| FeedError::ModeNotSupported(code.to_owned()))
    }

    /// The most keys one connection may hold in this mode: `alone` when it
    /// is the only mode in use.
    #[must_use]
    pub const fn limit(self, alone: bool) -> usize {
        match (self, alone) {
            (Self::Ltpc, true) => 5000,
            (Self::OptionGreeks, true) => 3000,
            (Self::Full, true) => 2000,
            (Self::Ltpc | Self::OptionGreeks, false) => 2000,
            (Self::Full, false) => 1500,
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

/// What a request asks of the feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// Start sending these keys in a mode.
    Subscribe,
    /// Send these subscribed keys in another mode.
    ChangeMode,
    /// Stop sending these keys.
    Unsubscribe,
}

impl Method {
    /// The wire name: `sub`, `change_mode` or `unsub`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Subscribe => "sub",
            Self::ChangeMode => "change_mode",
            Self::Unsubscribe => "unsub",
        }
    }
}

/// One request to the feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// What it asks.
    pub method: Method,
    /// The mode, for a subscribe or a change of mode.
    pub mode: Option<Mode>,
    /// The Upstox instrument keys, in order.
    pub keys: Vec<String>,
}

#[derive(Serialize)]
struct Wire<'a> {
    guid: &'a str,
    method: &'a str,
    data: WireData<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireData<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<&'a str>,
    instrument_keys: &'a [String],
}

impl Request {
    /// The request as JSON text with `guid`.
    #[must_use]
    pub fn json(&self, guid: &str) -> String {
        let wire = Wire {
            guid,
            method: self.method.code(),
            data: WireData {
                mode: self.mode.map(Mode::code),
                instrument_keys: &self.keys,
            },
        };
        // A struct of strings always serialises.
        serde_json::to_string(&wire).unwrap_or_default()
    }

    /// The bytes of the binary frame to send: [`Request::json`] as UTF-8.
    #[must_use]
    pub fn frame(&self, guid: &str) -> Vec<u8> {
        self.json(guid).into_bytes()
    }
}

/// The Upstox key for an instrument FlintTrade names by exchange and token.
///
/// # Errors
///
/// [`FeedError::BadKey`] for an exchange Upstox does not serve or a token it
/// cannot hold.
pub fn key_for(exchange: Exchange, token: &str) -> Result<String, FeedError> {
    to_upstox_instrument_key(exchange, token).map_err(|_| FeedError::BadKey(token.to_owned()))
}

/// The keys one connection holds, each in its mode.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Subscriptions {
    held: BTreeMap<String, Mode>,
}

impl Subscriptions {
    /// None held.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The keys held, each in its mode.
    #[must_use]
    pub fn held(&self) -> &BTreeMap<String, Mode> {
        &self.held
    }

    /// The requests that take this connection to `wanted`: unsubscribes
    /// first, then changes of mode, then subscribes, so the connection
    /// never holds more than it ends with. Within each, modes go in
    /// [`Mode::ALL`] order and keys in sorted order. Nothing changes until
    /// [`Subscriptions::apply`].
    ///
    /// # Errors
    ///
    /// [`FeedError::BadKey`] for a key that is not one FlintTrade reads, and
    /// [`FeedError::OverLimit`] when `wanted` holds more keys in a mode
    /// than one connection may.
    pub fn plan(&self, wanted: &BTreeMap<String, Mode>) -> Result<Vec<Request>, FeedError> {
        for key in wanted.keys() {
            if from_upstox_instrument_key(key).is_err() {
                return Err(FeedError::BadKey(key.clone()));
            }
        }
        check_limits(wanted)?;

        let mut requests = Vec::new();
        let gone: Vec<String> = self
            .held
            .keys()
            .filter(|key| !wanted.contains_key(*key))
            .cloned()
            .collect();
        if !gone.is_empty() {
            requests.push(Request {
                method: Method::Unsubscribe,
                mode: None,
                keys: gone,
            });
        }
        for (method, moved) in [(Method::ChangeMode, true), (Method::Subscribe, false)] {
            for mode in Mode::ALL {
                let keys: Vec<String> = wanted
                    .iter()
                    .filter(|(key, want)| {
                        **want == mode
                            && match self.held.get(*key) {
                                Some(held) => moved && *held != mode,
                                None => !moved,
                            }
                    })
                    .map(|(key, _)| key.clone())
                    .collect();
                if !keys.is_empty() {
                    requests.push(Request {
                        method,
                        mode: Some(mode),
                        keys,
                    });
                }
            }
        }
        Ok(requests)
    }

    /// Records that `requests` were sent.
    pub fn apply(&mut self, requests: &[Request]) {
        for request in requests {
            match (request.method, request.mode) {
                (Method::Unsubscribe, _) => {
                    for key in &request.keys {
                        self.held.remove(key);
                    }
                }
                (Method::Subscribe | Method::ChangeMode, Some(mode)) => {
                    for key in &request.keys {
                        self.held.insert(key.clone(), mode);
                    }
                }
                (Method::Subscribe | Method::ChangeMode, None) => {}
            }
        }
    }

    /// Forgets every key, as after the connection closes: the next
    /// connection starts with nothing held, so planning for it subscribes
    /// every wanted key again.
    pub fn clear(&mut self) {
        self.held.clear();
    }
}

fn check_limits(wanted: &BTreeMap<String, Mode>) -> Result<(), FeedError> {
    let mut counts: BTreeMap<Mode, usize> = BTreeMap::new();
    for mode in wanted.values() {
        *counts.entry(*mode).or_default() += 1;
    }
    let alone = counts.len() <= 1;
    for (mode, wanted) in counts {
        let limit = mode.limit(alone);
        if wanted > limit {
            return Err(FeedError::OverLimit {
                mode,
                wanted,
                limit,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want(pairs: &[(&str, Mode)]) -> BTreeMap<String, Mode> {
        pairs
            .iter()
            .map(|(key, mode)| ((*key).to_owned(), *mode))
            .collect()
    }

    #[test]
    fn parses_modes_and_refuses_thirty_levels() {
        assert_eq!(Mode::parse("full"), Ok(Mode::Full));
        assert_eq!(Mode::parse("option_greeks"), Ok(Mode::OptionGreeks));
        assert_eq!(Mode::parse("ltpc"), Ok(Mode::Ltpc));
        assert_eq!(
            Mode::parse("full_d30"),
            Err(FeedError::ModeNotSupported("full_d30".to_owned()))
        );
        assert!(Mode::parse("FULL").is_err());
    }

    #[test]
    fn writes_the_request_upstox_reads() {
        let request = Request {
            method: Method::Subscribe,
            mode: Some(Mode::Full),
            keys: vec!["NSE_FO|35000".to_owned(), "NSE_INDEX|Nifty 50".to_owned()],
        };
        assert_eq!(
            request.json("g-1"),
            r#"{"guid":"g-1","method":"sub","data":{"mode":"full","instrumentKeys":["NSE_FO|35000","NSE_INDEX|Nifty 50"]}}"#
        );
        let unsub = Request {
            method: Method::Unsubscribe,
            mode: None,
            keys: vec!["NSE_FO|35000".to_owned()],
        };
        assert_eq!(
            unsub.frame("g-2"),
            br#"{"guid":"g-2","method":"unsub","data":{"instrumentKeys":["NSE_FO|35000"]}}"#
                .to_vec()
        );
    }

    #[test]
    fn plans_unsubscribes_then_changes_then_subscribes() {
        let mut subs = Subscriptions::new();
        let first = subs
            .plan(&want(&[
                ("NSE_FO|1", Mode::Full),
                ("NSE_FO|2", Mode::Ltpc),
                ("NSE_FO|3", Mode::Ltpc),
            ]))
            .expect("plan");
        assert_eq!(
            first,
            [
                Request {
                    method: Method::Subscribe,
                    mode: Some(Mode::Ltpc),
                    keys: vec!["NSE_FO|2".to_owned(), "NSE_FO|3".to_owned()],
                },
                Request {
                    method: Method::Subscribe,
                    mode: Some(Mode::Full),
                    keys: vec!["NSE_FO|1".to_owned()],
                },
            ]
        );
        subs.apply(&first);

        let next = subs
            .plan(&want(&[
                ("NSE_FO|2", Mode::OptionGreeks),
                ("NSE_FO|3", Mode::Ltpc),
                ("NSE_FO|4", Mode::Full),
            ]))
            .expect("plan");
        assert_eq!(
            next,
            [
                Request {
                    method: Method::Unsubscribe,
                    mode: None,
                    keys: vec!["NSE_FO|1".to_owned()],
                },
                Request {
                    method: Method::ChangeMode,
                    mode: Some(Mode::OptionGreeks),
                    keys: vec!["NSE_FO|2".to_owned()],
                },
                Request {
                    method: Method::Subscribe,
                    mode: Some(Mode::Full),
                    keys: vec!["NSE_FO|4".to_owned()],
                },
            ]
        );
        subs.apply(&next);
        assert_eq!(
            subs.held(),
            &want(&[
                ("NSE_FO|2", Mode::OptionGreeks),
                ("NSE_FO|3", Mode::Ltpc),
                ("NSE_FO|4", Mode::Full),
            ])
        );
        assert_eq!(subs.plan(&subs.held().clone()), Ok(Vec::new()));
        subs.clear();
        assert_eq!(
            subs.plan(&want(&[("NSE_FO|2", Mode::Ltpc)]))
                .map(|r| r.len()),
            Ok(1)
        );
    }

    #[test]
    fn refuses_a_key_it_cannot_read() {
        let subs = Subscriptions::new();
        assert_eq!(
            subs.plan(&want(&[("NSE_FO", Mode::Ltpc)])),
            Err(FeedError::BadKey("NSE_FO".to_owned()))
        );
        assert_eq!(
            subs.plan(&want(&[("XX_FO|1", Mode::Ltpc)])),
            Err(FeedError::BadKey("XX_FO|1".to_owned()))
        );
        assert_eq!(
            key_for(Exchange::Nfo, "35000"),
            Ok("NSE_FO|35000".to_owned())
        );
        assert!(key_for(Exchange::Nfo, "").is_err());
    }

    fn many(prefix: &str, count: usize, mode: Mode) -> Vec<(String, Mode)> {
        (0..count)
            .map(|i| (format!("{prefix}|{i}"), mode))
            .collect()
    }

    #[test]
    fn keeps_within_the_limits_of_one_connection() {
        let subs = Subscriptions::new();
        for (mode, alone) in [
            (Mode::Ltpc, 5000),
            (Mode::OptionGreeks, 3000),
            (Mode::Full, 2000),
        ] {
            let at: BTreeMap<_, _> = many("NSE_FO", alone, mode).into_iter().collect();
            assert!(subs.plan(&at).is_ok(), "{mode} at {alone}");
            let over: BTreeMap<_, _> = many("NSE_FO", alone + 1, mode).into_iter().collect();
            assert_eq!(
                subs.plan(&over),
                Err(FeedError::OverLimit {
                    mode,
                    wanted: alone + 1,
                    limit: alone
                })
            );
        }

        // Mixed: full 1500 beside ltpc 2000.
        let mut mixed: BTreeMap<_, _> = many("NSE_FO", 1500, Mode::Full).into_iter().collect();
        mixed.extend(many("NSE_EQ", 2000, Mode::Ltpc));
        assert!(subs.plan(&mixed).is_ok());
        mixed.insert("BSE_FO|1".to_owned(), Mode::Full);
        assert_eq!(
            subs.plan(&mixed),
            Err(FeedError::OverLimit {
                mode: Mode::Full,
                wanted: 1501,
                limit: 1500
            })
        );

        let mut greeks: BTreeMap<_, _> = many("NSE_FO", 2001, Mode::OptionGreeks)
            .into_iter()
            .collect();
        greeks.insert("NSE_EQ|1".to_owned(), Mode::Ltpc);
        assert_eq!(
            subs.plan(&greeks),
            Err(FeedError::OverLimit {
                mode: Mode::OptionGreeks,
                wanted: 2001,
                limit: 2000
            })
        );
    }
}
