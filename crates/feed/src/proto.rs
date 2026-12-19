//! The protobuf types of Upstox's V3 market data feed.
//!
//! Written from `proto/MarketDataFeedV3.proto` (package
//! `com.upstox.marketdatafeederv3udapi.rpc.proto`) in the form prost-build
//! 0.14 gives it, and checked in so a build needs no `protoc`. Field names,
//! tags and wire types follow the `.proto` exactly; `tests/proto_pin.rs`
//! pins the `.proto`'s hash, so a change there fails until this file is
//! brought in line.
//!
//! Every price here is an `f64`, as Upstox sends it. Nothing outside
//! [`crate::decode`] reads these types: the decoder turns each price into an
//! exact decimal at once.

use std::collections::HashMap;

/// Last traded price, time and quantity, and the previous close.
#[derive(Clone, Copy, PartialEq, ::prost::Message)]
pub struct Ltpc {
    /// Last traded price.
    #[prost(double, tag = "1")]
    pub ltp: f64,
    /// Last trade time, in milliseconds since the Unix epoch.
    #[prost(int64, tag = "2")]
    pub ltt: i64,
    /// Last traded quantity.
    #[prost(int64, tag = "3")]
    pub ltq: i64,
    /// Previous close.
    #[prost(double, tag = "4")]
    pub cp: f64,
    /// Indicative equilibrium price (`google.protobuf.DoubleValue`).
    #[prost(message, optional, tag = "5")]
    pub iep: Option<f64>,
    /// CTS VWAP for expiry settlement (EQ/INDEX only); unset until published
    /// (`google.protobuf.DoubleValue`).
    #[prost(message, optional, tag = "6")]
    pub cts_vwap: Option<f64>,
}

/// The depth levels of a full feed.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct MarketLevel {
    /// One bid and one ask per level, best first.
    #[prost(message, repeated, tag = "1")]
    pub bid_ask_quote: Vec<Quote>,
}

/// The candles a full feed carries.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct MarketOhlc {
    /// One candle per interval.
    #[prost(message, repeated, tag = "1")]
    pub ohlc: Vec<Ohlc>,
}

/// One depth level: a bid and an ask.
#[derive(Clone, Copy, PartialEq, ::prost::Message)]
pub struct Quote {
    /// Bid quantity.
    #[prost(int64, tag = "1")]
    pub bid_q: i64,
    /// Bid price.
    #[prost(double, tag = "2")]
    pub bid_p: f64,
    /// Ask quantity.
    #[prost(int64, tag = "3")]
    pub ask_q: i64,
    /// Ask price.
    #[prost(double, tag = "4")]
    pub ask_p: f64,
}

/// An option's Greeks.
#[derive(Clone, Copy, PartialEq, ::prost::Message)]
pub struct OptionGreeks {
    /// Delta.
    #[prost(double, tag = "1")]
    pub delta: f64,
    /// Theta.
    #[prost(double, tag = "2")]
    pub theta: f64,
    /// Gamma.
    #[prost(double, tag = "3")]
    pub gamma: f64,
    /// Vega.
    #[prost(double, tag = "4")]
    pub vega: f64,
    /// Rho.
    #[prost(double, tag = "5")]
    pub rho: f64,
}

/// One candle.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Ohlc {
    /// The interval, such as `1d` or `I1`.
    #[prost(string, tag = "1")]
    pub interval: String,
    /// Open.
    #[prost(double, tag = "2")]
    pub open: f64,
    /// High.
    #[prost(double, tag = "3")]
    pub high: f64,
    /// Low.
    #[prost(double, tag = "4")]
    pub low: f64,
    /// Close.
    #[prost(double, tag = "5")]
    pub close: f64,
    /// Volume.
    #[prost(int64, tag = "6")]
    pub vol: i64,
    /// Start time, in milliseconds since the Unix epoch.
    #[prost(int64, tag = "7")]
    pub ts: i64,
}

/// The kind of a feed message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum Type {
    /// The snapshot sent on subscribing.
    InitialFeed = 0,
    /// A live update.
    LiveFeed = 1,
    /// Market status per segment.
    MarketInfo = 2,
}

/// The full feed of a tradable instrument.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct MarketFullFeed {
    /// Last trade and previous close.
    #[prost(message, optional, tag = "1")]
    pub ltpc: Option<Ltpc>,
    /// Five depth levels.
    #[prost(message, optional, tag = "2")]
    pub market_level: Option<MarketLevel>,
    /// Greeks, for an option.
    #[prost(message, optional, tag = "3")]
    pub option_greeks: Option<OptionGreeks>,
    /// Candles.
    #[prost(message, optional, tag = "4")]
    pub market_ohlc: Option<MarketOhlc>,
    /// Average traded price.
    #[prost(double, tag = "5")]
    pub atp: f64,
    /// Volume traded today.
    #[prost(int64, tag = "6")]
    pub vtt: i64,
    /// Open interest.
    #[prost(double, tag = "7")]
    pub oi: f64,
    /// Implied volatility.
    #[prost(double, tag = "8")]
    pub iv: f64,
    /// Total buy quantity.
    #[prost(double, tag = "9")]
    pub tbq: f64,
    /// Total sell quantity.
    #[prost(double, tag = "10")]
    pub tsq: f64,
    /// Indicative equilibrium price.
    #[prost(double, tag = "11")]
    pub iep: f64,
    /// Reference price.
    #[prost(double, tag = "12")]
    pub rp: f64,
    /// Indicative equilibrium quantity.
    #[prost(int64, tag = "13")]
    pub ieq: i64,
    /// Indicative imbalance quantity, total.
    #[prost(int64, tag = "14")]
    pub iiq_total: i64,
    /// Indicative imbalance quantity, market orders.
    #[prost(int64, tag = "15")]
    pub iiq_m: i64,
    /// Whether the instrument takes part in the closing auction session.
    #[prost(bool, tag = "16")]
    pub cas_eligible: bool,
}

/// The full feed of an index.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct IndexFullFeed {
    /// Last value and previous close.
    #[prost(message, optional, tag = "1")]
    pub ltpc: Option<Ltpc>,
    /// Candles.
    #[prost(message, optional, tag = "2")]
    pub market_ohlc: Option<MarketOhlc>,
}

/// A full feed: a tradable instrument's or an index's.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FullFeed {
    /// Which of the two it is.
    #[prost(oneof = "full_feed::FullFeedUnion", tags = "1, 2")]
    pub full_feed_union: Option<full_feed::FullFeedUnion>,
}

/// The `FullFeedUnion` oneof.
pub mod full_feed {
    /// A tradable instrument's or an index's full feed.
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum FullFeedUnion {
        /// A tradable instrument.
        #[prost(message, tag = "1")]
        MarketFf(super::MarketFullFeed),
        /// An index.
        #[prost(message, tag = "2")]
        IndexFf(super::IndexFullFeed),
    }
}

/// The option Greeks feed: last trade, the best level and the Greeks.
#[derive(Clone, Copy, PartialEq, ::prost::Message)]
pub struct FirstLevelWithGreeks {
    /// Last trade and previous close.
    #[prost(message, optional, tag = "1")]
    pub ltpc: Option<Ltpc>,
    /// The best bid and ask.
    #[prost(message, optional, tag = "2")]
    pub first_depth: Option<Quote>,
    /// Greeks.
    #[prost(message, optional, tag = "3")]
    pub option_greeks: Option<OptionGreeks>,
    /// Volume traded today.
    #[prost(int64, tag = "4")]
    pub vtt: i64,
    /// Open interest.
    #[prost(double, tag = "5")]
    pub oi: f64,
    /// Implied volatility.
    #[prost(double, tag = "6")]
    pub iv: f64,
}

/// One instrument's update.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Feed {
    /// The update, in the shape of its mode.
    #[prost(oneof = "feed::FeedUnion", tags = "1, 2, 3")]
    pub feed_union: Option<feed::FeedUnion>,
    /// The mode the instrument is subscribed in.
    #[prost(enumeration = "RequestMode", tag = "4")]
    pub request_mode: i32,
}

/// The `FeedUnion` oneof.
pub mod feed {
    /// An update in the shape of its mode.
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum FeedUnion {
        /// `ltpc` mode.
        #[prost(message, tag = "1")]
        Ltpc(super::Ltpc),
        /// `full` mode.
        #[prost(message, tag = "2")]
        FullFeed(super::FullFeed),
        /// `option_greeks` mode.
        #[prost(message, tag = "3")]
        FirstLevelWithGreeks(super::FirstLevelWithGreeks),
    }
}

/// The mode an instrument is subscribed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum RequestMode {
    /// `ltpc`.
    Ltpc = 0,
    /// `full`: five depth levels.
    FullD5 = 1,
    /// `option_greeks`.
    OptionGreeks = 2,
    /// `full_d30`: thirty depth levels (Upstox Plus).
    FullD30 = 3,
}

/// A segment's market status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum MarketStatus {
    /// Pre-open has started.
    PreOpenStart = 0,
    /// Pre-open has ended.
    PreOpenEnd = 1,
    /// The normal market is open.
    NormalOpen = 2,
    /// The normal market has closed.
    NormalClose = 3,
    /// The closing session has started.
    ClosingStart = 4,
    /// The closing session has ended.
    ClosingEnd = 5,
}

/// A status with the time it changed.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct StatusInfo {
    /// The status, as Upstox words it.
    #[prost(string, tag = "1")]
    pub status: String,
    /// When it changed, in milliseconds since the Unix epoch.
    #[prost(int64, tag = "2")]
    pub updated_time: i64,
}

/// Market status per segment.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct MarketInfo {
    /// Each segment's status, by Upstox segment name.
    #[prost(map = "string, enumeration(MarketStatus)", tag = "1")]
    pub segment_status: HashMap<String, i32>,
    /// The closing auction session's status, by segment.
    #[prost(map = "string, message", tag = "2")]
    pub cas_market_status: HashMap<String, StatusInfo>,
    /// The pre-open session's status, by segment.
    #[prost(map = "string, message", tag = "3")]
    pub pre_open_session_status: HashMap<String, StatusInfo>,
    /// NSE_FO and BSE_FO on index-expiry days, 15:30-15:45 only.
    #[prost(map = "string, message", tag = "4")]
    pub expiring_index_status: HashMap<String, StatusInfo>,
}

/// One message of the feed.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FeedResponse {
    /// Its kind.
    #[prost(enumeration = "Type", tag = "1")]
    pub r#type: i32,
    /// Each instrument's update, by Upstox instrument key.
    #[prost(map = "string, message", tag = "2")]
    pub feeds: HashMap<String, Feed>,
    /// When Upstox sent it, in milliseconds since the Unix epoch.
    #[prost(int64, tag = "3")]
    pub current_ts: i64,
    /// Market status, on a `market_info` message.
    #[prost(message, optional, tag = "4")]
    pub market_info: Option<MarketInfo>,
}
