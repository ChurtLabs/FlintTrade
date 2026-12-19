//! One binary frame of the feed, read into FlintTrade's types.
//!
//! [`decode_frame`] reads a `FeedResponse` and gives a [`Frame`]: the
//! quotes, one per instrument key in key order, and the market status per
//! segment. Every price is an exact decimal on its instrument's tick
//! ([`crate::price`]) and every time is IST.
//!
//! Upstox's protobuf is proto3, so a field it did not set reads as zero. A
//! last price, previous close, trade time or depth price of zero therefore
//! reads as "none" (`None`), never as ₹0, and a last traded quantity of
//! zero as no quantity. Volume and open interest are kept
//! as sent, zero included, in the modes that carry them.
//!
//! Bytes that are not a feed message are an error. A message of a kind
//! this crate does not know, or one with nothing in it, gives `None`. One
//! instrument whose fields cannot be read (an unknown segment, a price that
//! is not a finite number, a negative quantity, a fractional open interest)
//! is left out of [`Frame::quotes`] and named in [`Frame::refused`]; the
//! rest of the frame still reads.

use flinttrade_core::Decimal;
use flinttrade_core::brokers::upstox::{from_upstox_exchange, from_upstox_instrument_key};
use flinttrade_core::codes::Exchange;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::journal::money;
use prost::Message;
use rust_decimal::prelude::ToPrimitive;

use crate::FeedError;
use crate::price::{Ticks, on_tick};
use crate::proto::{
    self, FeedResponse, MarketStatus, RequestMode, Type, feed::FeedUnion, full_feed::FullFeedUnion,
};
use crate::subscribe::Mode;

/// What kind of message a frame was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// The snapshot Upstox sends when keys are subscribed.
    Snapshot,
    /// A live update.
    Live,
    /// Market status per segment.
    MarketInfo,
}

/// One decoded frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// Its kind.
    pub kind: FrameKind,
    /// When Upstox sent it, when it says.
    pub sent_at: Option<IstDateTime>,
    /// One quote per instrument key, in key order.
    pub quotes: Vec<Quote>,
    /// Each segment's market status, in segment order.
    pub segments: Vec<SegmentStatus>,
    /// The instruments left out because a field could not be read, in key
    /// order.
    pub refused: Vec<Refused>,
}

/// One instrument's update.
#[derive(Debug, Clone, PartialEq)]
pub struct Quote {
    /// Upstox's instrument key, as sent (`NSE_FO|35000`).
    pub key: String,
    /// The exchange the key's segment names.
    pub exchange: Exchange,
    /// The token after the segment.
    pub token: String,
    /// The mode it is subscribed in; `None` for one FlintTrade does not use.
    pub mode: Option<Mode>,
    /// Last traded price; `None` before the first trade.
    pub last_price: Option<Decimal>,
    /// Last traded quantity.
    pub last_quantity: Option<u64>,
    /// When the last trade happened, IST.
    pub last_traded_at: Option<IstDateTime>,
    /// Previous close.
    pub previous_close: Option<Decimal>,
    /// Volume traded today, cumulative, in the modes that carry it.
    pub volume: Option<u64>,
    /// Open interest, in the modes that carry it.
    pub open_interest: Option<u64>,
    /// IV and the Greeks, for an option in a mode that carries them.
    pub greeks: Option<Greeks>,
    /// Depth, best level first: five levels in `full` mode, the best level
    /// in `option_greeks` mode, none in `ltpc` mode.
    pub depth: Vec<DepthLevel>,
}

/// IV and an option's Greeks, as Upstox sends them. Not money, so they stay
/// floats.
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

/// A segment's market status.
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

/// One segment's status from a `market_info` message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentStatus {
    /// Upstox's segment name, as sent (`NSE_FO`).
    pub segment: String,
    /// The exchange it names, when FlintTrade knows it.
    pub exchange: Option<Exchange>,
    /// The status; `None` for a value this crate does not know.
    pub phase: Option<MarketPhase>,
}

/// An instrument left out of a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// Upstox's instrument key, as sent.
    pub key: String,
    /// The field that could not be read: `instrument_key`, `ltp`, `ltt`,
    /// `ltq`, `cp`, `vtt`, `oi`, `greeks` or `depth`.
    pub field: &'static str,
}

/// Reads one binary frame.
///
/// `Ok(None)` for a message of a kind this crate does not know and for one
/// with no quote, no segment status and nothing refused (an empty frame).
///
/// # Errors
///
/// [`FeedError::Malformed`] when the bytes are not a feed message.
pub fn decode_frame(bytes: &[u8], ticks: &Ticks) -> Result<Option<Frame>, FeedError> {
    let message =
        FeedResponse::decode(bytes).map_err(|error| FeedError::Malformed(error.to_string()))?;
    let Ok(kind) = Type::try_from(message.r#type) else {
        return Ok(None);
    };
    let kind = match kind {
        Type::InitialFeed => FrameKind::Snapshot,
        Type::LiveFeed => FrameKind::Live,
        Type::MarketInfo => FrameKind::MarketInfo,
    };

    let mut keys: Vec<&String> = message.feeds.keys().collect();
    keys.sort();
    let mut quotes = Vec::new();
    let mut refused = Vec::new();
    for key in keys {
        let feed = &message.feeds[key];
        match quote(key, feed, ticks) {
            Ok(Some(quote)) => quotes.push(quote),
            Ok(None) => {}
            Err(field) => refused.push(Refused {
                key: key.clone(),
                field,
            }),
        }
    }

    let mut segments: Vec<SegmentStatus> = message
        .market_info
        .iter()
        .flat_map(|info| info.segment_status.iter())
        .map(|(segment, status)| SegmentStatus {
            segment: segment.clone(),
            exchange: from_upstox_exchange(segment).ok(),
            phase: MarketStatus::try_from(*status).ok().map(phase),
        })
        .collect();
    segments.sort_by(|a, b| a.segment.cmp(&b.segment));

    if quotes.is_empty() && segments.is_empty() && refused.is_empty() {
        return Ok(None);
    }
    Ok(Some(Frame {
        kind,
        sent_at: moment(message.current_ts),
        quotes,
        segments,
        refused,
    }))
}

const fn phase(status: MarketStatus) -> MarketPhase {
    match status {
        MarketStatus::PreOpenStart => MarketPhase::PreOpenStart,
        MarketStatus::PreOpenEnd => MarketPhase::PreOpenEnd,
        MarketStatus::NormalOpen => MarketPhase::Open,
        MarketStatus::NormalClose => MarketPhase::Closed,
        MarketStatus::ClosingStart => MarketPhase::ClosingStart,
        MarketStatus::ClosingEnd => MarketPhase::ClosingEnd,
    }
}

/// A moment in epoch milliseconds; `None` for zero, a moment before the
/// epoch, or one out of range.
fn moment(millis: i64) -> Option<IstDateTime> {
    if millis <= 0 {
        return None;
    }
    IstDateTime::from_unix_millis(millis)
}

/// What one instrument's fields read as, before they are checked.
#[derive(Default)]
struct Parts {
    ltpc: Option<proto::Ltpc>,
    volume: Option<i64>,
    open_interest: Option<f64>,
    iv: Option<f64>,
    greeks: Option<proto::OptionGreeks>,
    depth: Vec<proto::Quote>,
}

fn parts(feed: &proto::Feed) -> Option<Parts> {
    let parts = match feed.feed_union.as_ref()? {
        FeedUnion::Ltpc(ltpc) => Parts {
            ltpc: Some(*ltpc),
            ..Parts::default()
        },
        FeedUnion::FullFeed(full) => match full.full_feed_union.as_ref()? {
            FullFeedUnion::MarketFf(market) => Parts {
                ltpc: market.ltpc,
                volume: Some(market.vtt),
                open_interest: Some(market.oi),
                iv: Some(market.iv),
                greeks: market.option_greeks,
                depth: market
                    .market_level
                    .as_ref()
                    .map(|level| level.bid_ask_quote.clone())
                    .unwrap_or_default(),
            },
            FullFeedUnion::IndexFf(index) => Parts {
                ltpc: index.ltpc,
                ..Parts::default()
            },
        },
        FeedUnion::FirstLevelWithGreeks(first) => Parts {
            ltpc: first.ltpc,
            volume: Some(first.vtt),
            open_interest: Some(first.oi),
            iv: Some(first.iv),
            greeks: first.option_greeks,
            depth: first.first_depth.into_iter().collect(),
        },
    };
    Some(parts)
}

/// One instrument's quote; `Ok(None)` when the feed carries nothing, and
/// `Err` with the field that could not be read.
fn quote(key: &str, feed: &proto::Feed, ticks: &Ticks) -> Result<Option<Quote>, &'static str> {
    let (exchange, token) = from_upstox_instrument_key(key).map_err(|_| "instrument_key")?;
    let Some(parts) = parts(feed) else {
        return Ok(None);
    };
    let tick = ticks.for_key(key, exchange);
    let price = |value: f64, field: &'static str| -> Result<Option<Decimal>, &'static str> {
        if value == 0.0 {
            return Ok(None);
        }
        on_tick(value, tick).map(Some).ok_or(field)
    };

    let (last_price, last_quantity, last_traded_at, previous_close) = match parts.ltpc {
        Some(ltpc) => (
            price(ltpc.ltp, "ltp")?,
            match ltpc.ltq {
                0 => None,
                quantity => count(quantity, "ltq")?,
            },
            match ltpc.ltt {
                0 => None,
                millis => Some(moment(millis).ok_or("ltt")?),
            },
            price(ltpc.cp, "cp")?,
        ),
        None => (None, None, None, None),
    };
    let volume = match parts.volume {
        Some(value) => count(value, "vtt")?,
        None => None,
    };
    let open_interest = match parts.open_interest {
        Some(value) => Some(whole(value).ok_or("oi")?),
        None => None,
    };
    let greeks = match parts.greeks {
        Some(greeks) => {
            let read = Greeks {
                iv: parts.iv.unwrap_or_default(),
                delta: greeks.delta,
                gamma: greeks.gamma,
                theta: greeks.theta,
                vega: greeks.vega,
            };
            let all = [read.iv, read.delta, read.gamma, read.theta, read.vega];
            if !all.iter().all(|value| value.is_finite()) {
                return Err("greeks");
            }
            Some(read)
        }
        None => None,
    };
    let depth = parts
        .depth
        .iter()
        .map(|level| {
            Ok(DepthLevel {
                bid_price: price(level.bid_p, "depth")?,
                bid_quantity: count(level.bid_q, "depth")?.unwrap_or(0),
                ask_price: price(level.ask_p, "depth")?,
                ask_quantity: count(level.ask_q, "depth")?.unwrap_or(0),
            })
        })
        .collect::<Result<Vec<_>, &'static str>>()?;

    Ok(Some(Quote {
        key: key.to_owned(),
        exchange,
        token: token.to_owned(),
        mode: match RequestMode::try_from(feed.request_mode) {
            Ok(RequestMode::Ltpc) => Some(Mode::Ltpc),
            Ok(RequestMode::FullD5) => Some(Mode::Full),
            Ok(RequestMode::OptionGreeks) => Some(Mode::OptionGreeks),
            Ok(RequestMode::FullD30) | Err(_) => None,
        },
        last_price,
        last_quantity,
        last_traded_at,
        previous_close,
        volume,
        open_interest,
        greeks,
        depth,
    }))
}

/// A count as sent: `Err` when negative.
fn count(value: i64, field: &'static str) -> Result<Option<u64>, &'static str> {
    u64::try_from(value).map(Some).map_err(|_| field)
}

/// A whole, non-negative number sent as a float.
fn whole(value: f64) -> Option<u64> {
    let exact = money::exact(value)?;
    if (exact.is_sign_negative() && !exact.is_zero()) || !exact.fract().is_zero() {
        return None;
    }
    exact.to_u64()
}
