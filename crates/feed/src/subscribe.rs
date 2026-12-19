//! Upstox subscriptions: which mode each instrument is held in, and the
//! requests that move a connection from the keys it holds to the keys
//! wanted, within Upstox's per-connection limits.
//!
//! The official SDK (`upstox_client`) writes and sends each request and
//! replays the held keys after a reconnect; this module decides what to
//! ask for and refuses, before anything is sent, a plan one connection
//! cannot hold. One connection holds at most, per mode: `ltpc` 5000 keys,
//! `option_greeks` 3000 and `full` 2000 when it is the only mode in use;
//! 2000, 2000 and 1500 when more than one mode is in use. `full_d30` needs
//! Upstox Plus and is refused.

use std::collections::BTreeMap;
use std::fmt;

use flinttrade_core::brokers::upstox::{from_upstox_instrument_key, to_upstox_instrument_key};
#[cfg(feature = "upstox")]
use upstox_client::feeder::Mode as SdkMode;

use crate::FeedError;
use crate::model::{Detail, InstrumentId};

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

    /// The mode that carries `detail`.
    #[must_use]
    pub const fn for_detail(detail: Detail) -> Self {
        match detail {
            Detail::Last => Self::Ltpc,
            Detail::Greeks => Self::OptionGreeks,
            Detail::Depth => Self::Full,
        }
    }

    /// The SDK's name for this mode (the `upstox` feature).
    #[cfg(feature = "upstox")]
    #[must_use]
    pub const fn sdk(self) -> SdkMode {
        match self {
            Self::Ltpc => SdkMode::Ltpc,
            Self::OptionGreeks => SdkMode::OptionGreeks,
            Self::Full => SdkMode::Full,
        }
    }

    /// The mode for the SDK's; `None` for `full_d30`, which FlintTrade does
    /// not use (the `upstox` feature).
    #[cfg(feature = "upstox")]
    #[must_use]
    pub const fn from_sdk(mode: SdkMode) -> Option<Self> {
        match mode {
            SdkMode::Ltpc => Some(Self::Ltpc),
            SdkMode::OptionGreeks => Some(Self::OptionGreeks),
            SdkMode::Full => Some(Self::Full),
            SdkMode::FullD30 => None,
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

/// The Upstox key for an instrument.
///
/// # Errors
///
/// [`FeedError::BadKey`] for an exchange Upstox does not serve.
pub fn key_for(instrument: &InstrumentId) -> Result<String, FeedError> {
    to_upstox_instrument_key(instrument.exchange(), instrument.token())
        .map_err(|_| FeedError::BadKey(instrument.to_string()))
}

/// The instrument an Upstox key names.
///
/// # Errors
///
/// [`FeedError::BadKey`] for a key that is not `SEGMENT|TOKEN` for a
/// segment FlintTrade knows, or a token FlintTrade cannot name.
pub fn instrument_for(key: &str) -> Result<InstrumentId, FeedError> {
    let (exchange, token) =
        from_upstox_instrument_key(key).map_err(|_| FeedError::BadKey(key.to_owned()))?;
    InstrumentId::new(exchange, token).map_err(|_| FeedError::BadKey(key.to_owned()))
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

    /// The keys a connection holds now, each in its mode, as the SDK
    /// tracks them.
    #[must_use]
    pub fn from_held(held: BTreeMap<String, Mode>) -> Self {
        Self { held }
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

/// Refuses `wanted` when it holds more keys in a mode than one connection
/// may.
///
/// # Errors
///
/// [`FeedError::OverLimit`] for the first mode, in [`Mode::ALL`] order,
/// over its limit.
pub fn check_limits(wanted: &BTreeMap<String, Mode>) -> Result<(), FeedError> {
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
    fn maps_details_and_the_sdk_modes() {
        assert_eq!(Mode::for_detail(Detail::Last), Mode::Ltpc);
        assert_eq!(Mode::for_detail(Detail::Greeks), Mode::OptionGreeks);
        assert_eq!(Mode::for_detail(Detail::Depth), Mode::Full);
        #[cfg(feature = "upstox")]
        {
            for mode in Mode::ALL {
                assert_eq!(Mode::from_sdk(mode.sdk()), Some(mode));
                assert_eq!(mode.sdk().as_str(), mode.code());
            }
            assert_eq!(Mode::from_sdk(SdkMode::FullD30), None);
        }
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
        let nfo: InstrumentId = "NFO:35000".parse().expect("id");
        assert_eq!(key_for(&nfo), Ok("NSE_FO|35000".to_owned()));
        let ncdex: InstrumentId = "NCDEX:1".parse().expect("id");
        assert!(key_for(&ncdex).is_err());
        assert_eq!(
            instrument_for("NSE_INDEX|Nifty 50").map(|i| i.to_string()),
            Ok("NSE_INDEX:Nifty 50".to_owned())
        );
        assert!(instrument_for("NSE_FO|").is_err());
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
