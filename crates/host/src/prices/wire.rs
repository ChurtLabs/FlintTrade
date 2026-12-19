//! The price stream's messages: FlintTrade's common model written as the
//! desk reads it ([`flinttrade_view::engine::PriceEvent`]), one server-sent
//! event each.

use bytes::Bytes;
use flinttrade_feed::model::{Quote, SegmentStatus};
use flinttrade_view::engine::{
    FeedStatus, MarketState, PriceEvent, PriceGreeks, PriceLevel, PriceQuote,
};

/// A quote as the desk reads it. `snapshot` marks the last values held when
/// a stream opens, or the broker's own snapshot.
#[must_use]
pub fn quote(quote: &Quote, snapshot: bool) -> PriceEvent {
    PriceEvent::Quote(PriceQuote {
        instrument: quote.instrument.to_string(),
        detail: quote.detail.map(|detail| detail.code().to_owned()),
        snapshot,
        last_price: quote.last_price,
        last_quantity: quote.last_quantity,
        last_traded_at: quote.last_traded_at,
        previous_close: quote.previous_close,
        volume: quote.volume,
        open_interest: quote.open_interest,
        greeks: quote.greeks.map(|greeks| PriceGreeks {
            iv: greeks.iv,
            delta: greeks.delta,
            gamma: greeks.gamma,
            theta: greeks.theta,
            vega: greeks.vega,
        }),
        depth: quote
            .depth
            .iter()
            .map(|level| PriceLevel {
                bid_price: level.bid_price,
                bid_quantity: level.bid_quantity,
                ask_price: level.ask_price,
                ask_quantity: level.ask_quantity,
            })
            .collect(),
    })
}

/// A segment's market status, when FlintTrade knows the exchange and the
/// phase.
#[must_use]
pub fn market(status: &SegmentStatus) -> Option<PriceEvent> {
    Some(PriceEvent::Market(MarketState {
        exchange: status.exchange?.code().to_owned(),
        phase: status.phase?.code().to_owned(),
    }))
}

/// The feed's status as an event.
#[must_use]
pub fn status(status: &FeedStatus) -> PriceEvent {
    PriceEvent::Status(status.clone())
}

/// One event as server-sent event bytes: `event: <type>` and one `data`
/// line of JSON (which never holds a line break).
#[must_use]
pub fn sse(event: &PriceEvent) -> Bytes {
    // Every field serialises; an empty object stands in if one ever did not.
    let json = serde_json::to_string(event).unwrap_or_else(|_| "{}".to_owned());
    Bytes::from(format!("event: {}\ndata: {json}\n\n", event.name()))
}

/// The keep-alive comment, which also finds a desk that has gone.
pub const KEEP_ALIVE: &[u8] = b": keep-alive\n\n";
