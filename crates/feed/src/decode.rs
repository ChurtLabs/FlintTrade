//! Upstox's V3 market data, read into FlintTrade's common price model.
//!
//! [`decode_frame`] reads one binary frame and [`decode_response`] one
//! `FeedResponse` that the official Upstox SDK (`upstox_client`) already
//! decoded. Both give a [`Frame`] of the broker-neutral types in
//! [`crate::model`]: the quotes, one per instrument in instrument order,
//! and the market status per segment. Every price is an exact decimal on
//! its instrument's tick ([`crate::price`]) and every time is IST. Upstox's
//! instrument keys (`NSE_FO|35000`) become FlintTrade's instrument ids
//! (`NFO:35000`) here, and nothing past this module sees them.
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
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::journal::money;
use prost::Message;
use rust_decimal::prelude::ToPrimitive;
use upstox_client::feeder::proto::{
    self, FeedResponse, MarketStatus, RequestMode, Type, feed::FeedUnion, full_feed::FullFeedUnion,
};

use crate::FeedError;
use crate::model::{
    DepthLevel, Detail, Frame, FrameKind, Greeks, InstrumentId, MarketPhase, Quote, Refused,
    SegmentStatus,
};
use crate::price::{Ticks, on_tick};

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
    Ok(decode_response(&message, ticks))
}

/// Reads one message the SDK decoded; `None` as [`decode_frame`] gives it.
#[must_use]
pub fn decode_response(message: &FeedResponse, ticks: &Ticks) -> Option<Frame> {
    let Ok(kind) = Type::try_from(message.r#type) else {
        return None;
    };
    let kind = match kind {
        Type::InitialFeed => FrameKind::Snapshot,
        Type::LiveFeed => FrameKind::Live,
        Type::MarketInfo => FrameKind::MarketInfo,
    };

    let mut keys: Vec<&String> = message.feeds.keys().collect();
    keys.sort();
    let mut quotes: Vec<Quote> = Vec::new();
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
        return None;
    }
    // Two Upstox keys never name one instrument, but keep the order by
    // FlintTrade's id, which is what the model promises.
    quotes.sort_by(|a, b| a.instrument.cmp(&b.instrument));
    Some(Frame {
        kind,
        sent_at: moment(message.current_ts),
        quotes,
        segments,
        refused,
    })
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
    let instrument = InstrumentId::new(exchange, token).map_err(|_| "instrument_key")?;
    let Some(parts) = parts(feed) else {
        return Ok(None);
    };
    let tick = ticks.for_instrument(&instrument);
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
        instrument,
        detail: match RequestMode::try_from(feed.request_mode) {
            Ok(RequestMode::Ltpc) => Some(Detail::Last),
            Ok(RequestMode::OptionGreeks) => Some(Detail::Greeks),
            Ok(RequestMode::FullD5) => Some(Detail::Depth),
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
