//! Dhan's binary market feed: the packets its live-feed and market-depth
//! sockets send, decoded into ticks and depth messages.
//!
//! Pure decoding: the socket, subscriptions and reconnects stay in the
//! adapter. Every packet is little-endian. A short, truncated or unknown
//! packet decodes to nothing, never an error, because the feed carries
//! packet kinds FlintTrade does not read.
//!
//! Dhan sends prices in live-feed packets as 32-bit floats; they become
//! decimals rounded to two places. Depth-feed prices are 64-bit floats and
//! keep every digit they carry. A packet whose price is not a finite number
//! a decimal can hold decodes to nothing.

use rust_decimal::Decimal;

use crate::codes::Exchange;

/// Ticker packet, as the subscription request code some builds echo back.
pub const FEED_TICKER: u8 = 15;
/// Quote packet, as the subscription request code.
pub const FEED_QUOTE: u8 = 17;
/// Ticker packet, as Dhan's documented response code.
pub const FEED_TICKER_RESPONSE: u8 = 2;
/// Quote packet, as Dhan's documented response code.
pub const FEED_QUOTE_RESPONSE: u8 = 4;
/// Full packet (quote, open interest and five depth levels).
pub const FEED_FULL_RESPONSE: u8 = 8;

/// The previous close, sent once.
pub const FEED_PREVIOUS_CLOSE: u8 = 6;
/// The end of a connection, on either feed.
pub const FEED_END: u8 = 50;

/// A depth-feed message for the bid side.
pub const DEPTH_BID: u8 = 41;
/// A depth-feed message for the ask side.
pub const DEPTH_ASK: u8 = 51;

const TICKER_LEN: usize = 16;
const QUOTE_LEN: usize = 50;
const FULL_LEN: usize = 162;
const DEPTH_HEADER_LEN: usize = 12;
const DEPTH_ROW_LEN: usize = 16;
const DEPTH_MAX_ROWS: usize = 200;
const FULL_DEPTH_LEVELS: usize = 5;
const FULL_DEPTH_LEVEL_LEN: usize = 20;

/// The exchange a feed segment byte names, if FlintTrade knows it.
#[must_use]
pub const fn segment_exchange(segment: u8) -> Option<Exchange> {
    match segment {
        0 => Some(Exchange::NseIndex),
        1 => Some(Exchange::Nse),
        2 => Some(Exchange::Nfo),
        3 => Some(Exchange::Cds),
        4 => Some(Exchange::Bse),
        5 => Some(Exchange::Mcx),
        7 => Some(Exchange::Bcd),
        8 => Some(Exchange::Bfo),
        _ => None,
    }
}

/// The session's open, previous close, high and low.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ohlc {
    /// Today's open.
    pub open: Decimal,
    /// The previous close, as Dhan reports it.
    pub close: Decimal,
    /// Today's high.
    pub high: Decimal,
    /// Today's low.
    pub low: Decimal,
}

/// One of the five depth levels a Full packet carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuoteLevel {
    /// Quantity bid at this level.
    pub bid_quantity: u32,
    /// Quantity offered at this level.
    pub ask_quantity: u32,
    /// Orders bidding at this level.
    pub bid_orders: u16,
    /// Orders offering at this level.
    pub ask_orders: u16,
    /// Bid price, to two places.
    pub bid_price: Decimal,
    /// Ask price, to two places.
    pub ask_price: Decimal,
}

/// What a live-feed packet adds beyond the last price.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TickDetail {
    /// A Ticker packet: the last price only.
    Ticker,
    /// A Quote packet.
    Quote {
        /// Volume traded today.
        volume: u32,
        /// Open, close, high and low.
        ohlc: Ohlc,
    },
    /// A Full packet.
    Full {
        /// Volume traded today.
        volume: u32,
        /// Open interest.
        open_interest: u32,
        /// Open, close, high and low.
        ohlc: Ohlc,
        /// The five best levels on each side.
        depth: Vec<QuoteLevel>,
    },
}

/// One decoded live-feed packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tick {
    /// The packet's first byte, as sent.
    pub code: u8,
    /// Dhan's security id.
    pub security_id: u32,
    /// The exchange, when the segment byte is one FlintTrade knows.
    pub exchange: Option<Exchange>,
    /// Last traded price, to two places.
    pub ltp: Decimal,
    /// How many last traded; a Ticker packet does not say.
    pub last_quantity: Option<u16>,
    /// When, in seconds; 0 for no trade. Dhan does not say from what, and
    /// its own SDK reads it as an Indian clock's time.
    pub last_traded: u32,
    /// The rest of the packet.
    pub detail: TickDetail,
}

/// Which side a depth-feed message describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepthSide {
    /// Bids.
    Bid,
    /// Offers.
    Ask,
}

impl DepthSide {
    /// The stable code: `bid` or `ask`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Bid => "bid",
            Self::Ask => "ask",
        }
    }
}

/// One row of a 20- or 200-level depth message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepthRow {
    /// Price, with every digit the feed sent.
    pub price: Decimal,
    /// Quantity at the price.
    pub quantity: u32,
    /// Orders at the price.
    pub orders: u32,
}

/// One side of one instrument from a 20- or 200-level depth frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepthMessage {
    /// The message's response code, 41 or 51.
    pub code: u8,
    /// Bids or offers.
    pub side: DepthSide,
    /// Dhan's security id, as sent (a signed field on this feed).
    pub security_id: i32,
    /// The exchange, when the segment byte is one FlintTrade knows.
    pub exchange: Option<Exchange>,
    /// The header's last field: a sequence number on the 20-level feed and
    /// the row count on the 200-level feed.
    pub rows: u32,
    /// The rows the message's body holds, at most 200.
    pub depth: Vec<DepthRow>,
}

struct Reader<'a> {
    data: &'a [u8],
}

impl Reader<'_> {
    fn u8(&self, at: usize) -> u8 {
        self.data[at]
    }

    fn u16(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.data[at], self.data[at + 1]])
    }

    fn i16(&self, at: usize) -> i16 {
        i16::from_le_bytes([self.data[at], self.data[at + 1]])
    }

    fn bytes4(&self, at: usize) -> [u8; 4] {
        [
            self.data[at],
            self.data[at + 1],
            self.data[at + 2],
            self.data[at + 3],
        ]
    }

    fn u32(&self, at: usize) -> u32 {
        u32::from_le_bytes(self.bytes4(at))
    }

    fn i32(&self, at: usize) -> i32 {
        i32::from_le_bytes(self.bytes4(at))
    }

    fn f32(&self, at: usize) -> f32 {
        f32::from_le_bytes(self.bytes4(at))
    }

    fn f64(&self, at: usize) -> f64 {
        let mut bytes = [0_u8; 8];
        bytes.copy_from_slice(&self.data[at..at + 8]);
        f64::from_le_bytes(bytes)
    }

    fn price(&self, at: usize) -> Option<Decimal> {
        two_places(f64::from(self.f32(at)))
    }

    fn ohlc(&self, at: usize) -> Option<Ohlc> {
        Some(Ohlc {
            open: self.price(at)?,
            close: self.price(at + 4)?,
            high: self.price(at + 8)?,
            low: self.price(at + 12)?,
        })
    }
}

/// `value` rounded half to even, on its exact binary value, to two places.
fn two_places(value: f64) -> Option<Decimal> {
    if !value.is_finite() {
        return None;
    }
    format!("{value:.2}").parse().ok()
}

/// `value` with exactly the digits its shortest round-trip form has, or
/// `None` when a decimal cannot hold them all.
fn every_digit(value: f64) -> Option<Decimal> {
    if !value.is_finite() {
        return None;
    }
    let decimal: Decimal = format!("{value}").parse().ok()?;
    let back: f64 = decimal.to_string().parse().ok()?;
    (back == value).then_some(decimal)
}

/// Decodes one live-feed packet.
///
/// Ticker packets (15 or 2) need 16 bytes, Quote packets (17 or 4) 50 and
/// Full packets (8) 162. Anything shorter, any other code, and any packet
/// with a price a decimal cannot hold, decodes to `None`.
#[must_use]
pub fn decode_tick(data: &[u8]) -> Option<Tick> {
    if data.len() < TICKER_LEN {
        return None;
    }
    let read = Reader { data };
    let code = read.u8(0);
    let header = |detail| {
        let (last_quantity, traded_at) = match detail {
            TickDetail::Ticker => (None, 12),
            _ => (Some(read.u16(12)), 14),
        };
        Some(Tick {
            code,
            security_id: read.u32(4),
            exchange: segment_exchange(read.u8(3)),
            ltp: read.price(8)?,
            last_quantity,
            last_traded: read.u32(traded_at),
            detail,
        })
    };
    match code {
        FEED_TICKER | FEED_TICKER_RESPONSE => header(TickDetail::Ticker),
        FEED_QUOTE | FEED_QUOTE_RESPONSE if data.len() >= QUOTE_LEN => {
            // code, length, segment, id, ltp, ltq u16, ltt, atp, volume,
            // sell quantity, buy quantity, then open, close, high, low.
            header(TickDetail::Quote {
                volume: read.u32(22),
                ohlc: read.ohlc(34)?,
            })
        }
        FEED_FULL_RESPONSE if data.len() >= FULL_LEN => {
            // As Quote to the buy quantity, then open interest, its high and
            // low, open, close, high, low and five 20-byte depth levels.
            let mut depth = Vec::with_capacity(FULL_DEPTH_LEVELS);
            for level in 0..FULL_DEPTH_LEVELS {
                let at = 62 + level * FULL_DEPTH_LEVEL_LEN;
                depth.push(QuoteLevel {
                    bid_quantity: read.u32(at),
                    ask_quantity: read.u32(at + 4),
                    bid_orders: read.u16(at + 8),
                    ask_orders: read.u16(at + 10),
                    bid_price: read.price(at + 12)?,
                    ask_price: read.price(at + 16)?,
                });
            }
            header(TickDetail::Full {
                volume: read.u32(22),
                open_interest: read.u32(34),
                ohlc: read.ohlc(46)?,
                depth,
            })
        }
        _ => None,
    }
}

/// The previous close, which Dhan sends once in a packet of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviousClose {
    /// Dhan's security id.
    pub security_id: u32,
    /// The exchange, when the segment byte is one FlintTrade knows.
    pub exchange: Option<Exchange>,
    /// The close, to two places.
    pub price: Decimal,
}

/// Decodes the live feed's previous close packet.
#[must_use]
pub fn decode_previous_close(data: &[u8]) -> Option<PreviousClose> {
    if data.len() < TICKER_LEN || data.first() != Some(&FEED_PREVIOUS_CLOSE) {
        return None;
    }
    let read = Reader { data };
    Some(PreviousClose {
        security_id: read.u32(4),
        exchange: segment_exchange(read.u8(3)),
        price: read.price(8)?,
    })
}

/// The reason in the packet the live feed ends a connection with.
#[must_use]
pub fn decode_end(data: &[u8]) -> Option<u32> {
    let end = data.len() >= 10 && data.first() == Some(&FEED_END);
    end.then(|| Reader { data }.u16(8).into())
}

/// The reason in the message the depth feed ends a connection with.
#[must_use]
pub fn decode_depth_end(data: &[u8]) -> Option<u32> {
    let end = data.len() >= DEPTH_HEADER_LEN && data.get(2) == Some(&FEED_END);
    end.then(|| {
        // Two bytes in Dhan's papers, and the header's last four in its SDK.
        Reader { data }.u32(8) & 0xffff
    })
}

/// Decodes a 20- or 200-level depth frame into its messages.
///
/// A frame can hold several messages, each a 12-byte header and 16-byte
/// rows. Decoding stops at a message whose length is not positive or runs
/// past the frame; messages with a code other than 41 or 51, and any whose
/// rows hold a price a decimal cannot hold, are skipped.
#[must_use]
pub fn decode_depth(data: &[u8]) -> Vec<DepthMessage> {
    let read = Reader { data };
    let mut out = Vec::new();
    let mut offset = 0;
    while offset + DEPTH_HEADER_LEN <= data.len() {
        let Ok(length) = usize::try_from(read.i16(offset)) else {
            break;
        };
        if length == 0 || offset + length > data.len() {
            break;
        }
        let code = read.u8(offset + 2);
        let side = match code {
            DEPTH_BID => Some(DepthSide::Bid),
            DEPTH_ASK => Some(DepthSide::Ask),
            _ => None,
        };
        if let Some(side) = side {
            let body = offset + DEPTH_HEADER_LEN;
            let count =
                (length.saturating_sub(DEPTH_HEADER_LEN) / DEPTH_ROW_LEN).min(DEPTH_MAX_ROWS);
            let depth: Option<Vec<DepthRow>> = (0..count)
                .map(|row| {
                    let at = body + row * DEPTH_ROW_LEN;
                    Some(DepthRow {
                        price: every_digit(read.f64(at))?,
                        quantity: read.u32(at + 8),
                        orders: read.u32(at + 12),
                    })
                })
                .collect();
            if let Some(depth) = depth {
                out.push(DepthMessage {
                    code,
                    side,
                    security_id: read.i32(offset + 4),
                    exchange: segment_exchange(read.u8(offset + 3)),
                    rows: read.u32(offset + 8),
                    depth,
                });
            }
        }
        offset += length;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(code: u8, length: u16, segment: u8, id: u32, ltp: f32) -> Vec<u8> {
        let mut packet = vec![code];
        packet.extend_from_slice(&length.to_le_bytes());
        packet.push(segment);
        packet.extend_from_slice(&id.to_le_bytes());
        packet.extend_from_slice(&ltp.to_le_bytes());
        packet
    }

    fn dec(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    #[test]
    fn ticker() {
        let mut packet = header(2, 16, 2, 49_081, 24_513.35);
        packet.extend_from_slice(&1_765_700_000_u32.to_le_bytes());
        let tick = decode_tick(&packet).expect("tick");
        assert_eq!(tick.code, 2);
        assert_eq!(tick.security_id, 49_081);
        assert_eq!(tick.exchange, Some(Exchange::Nfo));
        assert_eq!(tick.ltp, dec("24513.35"));
        assert_eq!(tick.detail, TickDetail::Ticker);
        assert_eq!(
            (tick.last_quantity, tick.last_traded),
            (None, 1_765_700_000)
        );
        assert_eq!(decode_tick(&packet[..15]), None);
    }

    #[test]
    fn quote_and_full() {
        let mut quote = header(4, 50, 1, 2885, 1402.5);
        quote.extend_from_slice(&5_u16.to_le_bytes()); // ltq
        quote.extend_from_slice(&1_765_700_000_u32.to_le_bytes()); // ltt
        quote.extend_from_slice(&1401.0_f32.to_le_bytes()); // atp
        quote.extend_from_slice(&123_456_u32.to_le_bytes()); // volume
        quote.extend_from_slice(&[0; 8]); // sell, buy quantity
        for value in [1390.0_f32, 1395.25, 1410.75, 1388.1] {
            quote.extend_from_slice(&value.to_le_bytes());
        }
        let tick = decode_tick(&quote).expect("quote");
        assert_eq!(
            tick.detail,
            TickDetail::Quote {
                volume: 123_456,
                ohlc: Ohlc {
                    open: dec("1390.00"),
                    close: dec("1395.25"),
                    high: dec("1410.75"),
                    low: dec("1388.10"),
                },
            }
        );
        assert_eq!(
            (tick.last_quantity, tick.last_traded),
            (Some(5), 1_765_700_000)
        );
        // A Quote code on a packet too short for a quote is nothing.
        assert_eq!(decode_tick(&quote[..49]), None);

        let mut full = quote[..34].to_vec();
        full[0] = 8;
        full.extend_from_slice(&777_u32.to_le_bytes()); // oi
        full.extend_from_slice(&[0; 8]); // oi high, low
        full.extend_from_slice(&quote[34..50]);
        for level in 0..5_u16 {
            full.extend_from_slice(&u32::from(level + 1).to_le_bytes());
            full.extend_from_slice(&u32::from(level + 2).to_le_bytes());
            full.extend_from_slice(&level.to_le_bytes());
            full.extend_from_slice(&(level + 1).to_le_bytes());
            full.extend_from_slice(&1400.05_f32.to_le_bytes());
            full.extend_from_slice(&1400.1_f32.to_le_bytes());
        }
        assert_eq!(full.len(), 162);
        let tick = decode_tick(&full).expect("full");
        let TickDetail::Full {
            volume,
            open_interest,
            depth,
            ..
        } = tick.detail
        else {
            panic!("not a full packet");
        };
        assert_eq!((volume, open_interest, depth.len()), (123_456, 777, 5));
        assert_eq!(depth[4].bid_quantity, 5);
        assert_eq!(depth[4].bid_price, dec("1400.05"));
        assert_eq!(depth[4].ask_price, dec("1400.10"));
        // 21 is a request code the feed never sends back; it is not decoded.
        full[0] = 21;
        assert_eq!(decode_tick(&full), None);
    }

    #[test]
    fn previous_close_and_end() {
        let mut close = header(6, 16, 2, 49_081, 24_400.5);
        close.extend_from_slice(&0_u32.to_le_bytes());
        assert_eq!(decode_tick(&close), None);
        let read = decode_previous_close(&close).expect("close");
        assert_eq!(
            (read.security_id, read.exchange, read.price),
            (49_081, Some(Exchange::Nfo), dec("24400.50"))
        );
        assert_eq!(decode_previous_close(&close[..15]), None);

        let mut end = vec![50, 10, 0, 0, 0, 0, 0, 0];
        end.extend_from_slice(&807_u16.to_le_bytes());
        assert_eq!(decode_end(&end), Some(807));
        assert_eq!(decode_end(&end[..9]), None);
        assert_eq!(decode_end(&close), None);
        let mut end = vec![12, 0, 50, 0, 0, 0, 0, 0];
        end.extend_from_slice(&806_u32.to_le_bytes());
        assert_eq!(decode_depth_end(&end), Some(806));
        assert_eq!(decode_depth_end(&end[..11]), None);
    }

    #[test]
    fn prices_round_on_their_exact_value() {
        // 0.125 is exact in binary and rounds to even; 0.135 is just below.
        assert_eq!(two_places(0.125), Some(dec("0.12")));
        assert_eq!(two_places(f64::from(0.135_f32)), Some(dec("0.14")));
        assert_eq!(two_places(f64::NAN), None);
        assert_eq!(two_places(f64::from(f32::MAX)), None);
    }

    fn depth_message(code: u8, id: i32, rows: &[(f64, u32, u32)]) -> Vec<u8> {
        let length = i16::try_from(DEPTH_HEADER_LEN + rows.len() * DEPTH_ROW_LEN).expect("len");
        let mut message = length.to_le_bytes().to_vec();
        message.push(code);
        message.push(2);
        message.extend_from_slice(&id.to_le_bytes());
        message.extend_from_slice(&9_u32.to_le_bytes());
        for (price, quantity, orders) in rows {
            message.extend_from_slice(&price.to_le_bytes());
            message.extend_from_slice(&quantity.to_le_bytes());
            message.extend_from_slice(&orders.to_le_bytes());
        }
        message
    }

    #[test]
    fn depth_frames() {
        let mut frame = depth_message(41, 35_001, &[(24_500.05, 75, 3), (24_500.0, 150, 4)]);
        frame.extend(depth_message(99, 35_001, &[(1.0, 1, 1)]));
        frame.extend(depth_message(51, 35_001, &[(24_500.1, 50, 1)]));
        frame.extend_from_slice(&[1, 2, 3]); // a trailer too short for a header
        let messages = decode_depth(&frame);
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert_eq!(messages[0].side, DepthSide::Bid);
        assert_eq!(messages[0].exchange, Some(Exchange::Nfo));
        assert_eq!(messages[0].rows, 9);
        assert_eq!(messages[0].depth[0].price, dec("24500.05"));
        assert_eq!(messages[0].depth[1].quantity, 150);
        assert_eq!(messages[1].side, DepthSide::Ask);
        assert_eq!(messages[1].depth[0].price, dec("24500.1"));

        let mut cut = depth_message(41, 1, &[(1.0, 1, 1)]);
        cut.truncate(cut.len() - 1);
        assert!(decode_depth(&cut).is_empty());
        assert!(decode_depth(&[]).is_empty());
    }
}
