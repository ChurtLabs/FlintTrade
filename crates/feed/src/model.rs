//! FlintTrade's common price model, the same for every broker.
//!
//! A broker's feed is decoded into these types and nothing past decode sees
//! the broker's own: an instrument is named by FlintTrade's exchange code
//! and the exchange's token ([`InstrumentId`]), a price is an exact
//! [`Decimal`], and a time is IST. The Upstox decoder
//! (`decode`, behind the `upstox` feature) fills them today; another
//! broker's feed (Dhan's, for one) can fill the same types later.

use std::fmt;
use std::str::FromStr;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::ist::IstDateTime;

/// The longest token FlintTrade accepts, in bytes.
pub const MAX_TOKEN_LEN: usize = 64;

/// An instrument as FlintTrade names it: an exchange and the exchange's
/// token for it (`NFO:54321`, `NSE_INDEX:Nifty 50`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InstrumentId {
    exchange: Exchange,
    token: String,
}

/// Text that does not name an instrument.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not an instrument FlintTrade names as EXCHANGE:TOKEN")]
pub struct BadInstrument(pub String);

impl InstrumentId {
    /// The instrument with `token` on `exchange`.
    ///
    /// # Errors
    ///
    /// [`BadInstrument`] for an empty token, one longer than
    /// [`MAX_TOKEN_LEN`], one with space at either end, or one holding `|`,
    /// `:`, `,` or a control character.
    pub fn new(exchange: Exchange, token: &str) -> Result<Self, BadInstrument> {
        let fits = !token.is_empty()
            && token.len() <= MAX_TOKEN_LEN
            && token.trim() == token
            && !token
                .chars()
                .any(|c| c.is_control() || matches!(c, '|' | ':' | ','));
        if fits {
            Ok(Self {
                exchange,
                token: token.to_owned(),
            })
        } else {
            Err(BadInstrument(format!("{}:{token}", exchange.code())))
        }
    }

    /// The exchange.
    #[must_use]
    pub const fn exchange(&self) -> Exchange {
        self.exchange
    }

    /// The exchange's token.
    #[must_use]
    pub fn token(&self) -> &str {
        &self.token
    }
}

impl fmt::Display for InstrumentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.exchange.code(), self.token)
    }
}

impl FromStr for InstrumentId {
    type Err = BadInstrument;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (exchange, token) = text
            .split_once(':')
            .ok_or_else(|| BadInstrument(text.to_owned()))?;
        let exchange = Exchange::from_code(exchange).map_err(|_| BadInstrument(text.to_owned()))?;
        Self::new(exchange, token).map_err(|_| BadInstrument(text.to_owned()))
    }
}

impl serde::Serialize for InstrumentId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for InstrumentId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// How much a subscription carries, each level holding the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Detail {
    /// The last price, quantity and trade time, and the previous close.
    Last,
    /// As `Last`, with volume, open interest, IV, the Greeks and the best
    /// bid and ask.
    Greeks,
    /// As `Greeks`, with the depth the broker gives: five levels from most,
    /// twenty from Dhan for NSE.
    Depth,
}

impl Detail {
    /// Every level, least first.
    pub const ALL: [Self; 3] = [Self::Last, Self::Greeks, Self::Depth];

    /// The stable code: `last`, `greeks` or `depth`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Last => "last",
            Self::Greeks => "greeks",
            Self::Depth => "depth",
        }
    }

    /// The level a code names.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|detail| detail.code() == code)
    }
}

/// What kind of message a frame was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// The snapshot sent when instruments are subscribed.
    Snapshot,
    /// A live update.
    Live,
    /// Market status per exchange.
    MarketInfo,
}

/// One decoded frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// Its kind.
    pub kind: FrameKind,
    /// When the broker sent it, when it says.
    pub sent_at: Option<IstDateTime>,
    /// One quote per instrument, in instrument order.
    pub quotes: Vec<Quote>,
    /// Each exchange's market status, in the order the broker names them.
    pub segments: Vec<SegmentStatus>,
    /// The instruments left out because a field could not be read.
    pub refused: Vec<Refused>,
}

/// One instrument's update.
#[derive(Debug, Clone, PartialEq)]
pub struct Quote {
    /// The instrument.
    pub instrument: InstrumentId,
    /// The detail it is subscribed in; `None` for one FlintTrade does not use.
    pub detail: Option<Detail>,
    /// Last traded price; `None` before the first trade.
    pub last_price: Option<Decimal>,
    /// Last traded quantity.
    pub last_quantity: Option<u64>,
    /// When the last trade happened, IST.
    pub last_traded_at: Option<IstDateTime>,
    /// Previous close.
    pub previous_close: Option<Decimal>,
    /// Volume traded today, cumulative, when the detail carries it.
    pub volume: Option<u64>,
    /// Open interest, when the detail carries it.
    pub open_interest: Option<u64>,
    /// IV and the Greeks, for an option, when the detail carries them.
    pub greeks: Option<Greeks>,
    /// Depth, best level first.
    pub depth: Vec<DepthLevel>,
}

impl Quote {
    /// The instrument's exchange.
    #[must_use]
    pub const fn exchange(&self) -> Exchange {
        self.instrument.exchange()
    }
}

/// IV and an option's Greeks, as the broker sends them. Not money, so they
/// stay floats.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Greeks {
    /// Implied volatility.
    pub iv: f64,
    /// Delta.
    pub delta: f64,
    /// Gamma.
    pub gamma: f64,
    /// Theta.
    pub theta: f64,
    /// Vega.
    pub vega: f64,
}

/// One depth level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepthLevel {
    /// Bid price; `None` when the level has no bid.
    pub bid_price: Option<Decimal>,
    /// Bid quantity.
    pub bid_quantity: u64,
    /// Ask price; `None` when the level has no ask.
    pub ask_price: Option<Decimal>,
    /// Ask quantity.
    pub ask_quantity: u64,
}

/// An exchange's market status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarketPhase {
    /// Pre-open has started.
    PreOpenStart,
    /// Pre-open has ended.
    PreOpenEnd,
    /// The normal market is open.
    Open,
    /// The normal market has closed.
    Closed,
    /// The closing session has started.
    ClosingStart,
    /// The closing session has ended.
    ClosingEnd,
}

impl MarketPhase {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::PreOpenStart => "pre_open_start",
            Self::PreOpenEnd => "pre_open_end",
            Self::Open => "open",
            Self::Closed => "closed",
            Self::ClosingStart => "closing_start",
            Self::ClosingEnd => "closing_end",
        }
    }
}

/// One exchange's status from a market status message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentStatus {
    /// The broker's name for the segment, as sent, for logs.
    pub segment: String,
    /// The exchange it names, when FlintTrade knows it.
    pub exchange: Option<Exchange>,
    /// The status; `None` for a value FlintTrade does not know.
    pub phase: Option<MarketPhase>,
}

/// An instrument left out of a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// The broker's key for it, as sent, for logs.
    pub key: String,
    /// The field that could not be read: `instrument_key`, `ltp`, `ltt`,
    /// `ltq`, `cp`, `vtt`, `oi`, `greeks` or `depth`.
    pub field: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_instruments_as_exchange_and_token() {
        let id: InstrumentId = "NFO:54321".parse().expect("id");
        assert_eq!((id.exchange(), id.token()), (Exchange::Nfo, "54321"));
        assert_eq!(id.to_string(), "NFO:54321");
        let index: InstrumentId = "NSE_INDEX:Nifty 50".parse().expect("index");
        assert_eq!(index.token(), "Nifty 50");
        for bad in [
            "", "NFO", "NFO:", "XX:1", "NFO: 1", "NFO:1|2", "NFO:1,2", "NFO:a:b", "NFO:\n",
        ] {
            assert!(bad.parse::<InstrumentId>().is_err(), "{bad:?}");
        }
        let long = format!("NFO:{}", "9".repeat(MAX_TOKEN_LEN + 1));
        assert!(long.parse::<InstrumentId>().is_err());
        assert_eq!(serde_json::to_string(&id).expect("json"), "\"NFO:54321\"");
    }

    #[test]
    fn detail_levels_hold_the_one_before() {
        assert!(Detail::Last < Detail::Greeks && Detail::Greeks < Detail::Depth);
        for detail in Detail::ALL {
            assert_eq!(Detail::from_code(detail.code()), Some(detail));
        }
        assert_eq!(Detail::from_code("full"), None);
    }
}
