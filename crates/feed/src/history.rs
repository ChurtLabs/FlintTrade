//! Upstox's past candles (`GET /v3/historical-candle`): what to ask for and
//! what the answers say. No network here.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::data::bar::{Bar, check_bar};
use flinttrade_core::data::time::{BarInterval, parse_instant};
use flinttrade_core::history::chunks::date_chunks;
use flinttrade_core::instrument::PriceSign;
use flinttrade_core::ist::IstDateTime;
use serde::Deserialize;
use serde_json::Value;
use time::{Date, Duration, Time};

use crate::error::FeedError;
use crate::model::InstrumentId;
use crate::subscribe::key_for;

/// The first day with candles shorter than a day.
pub const FIRST_INTRADAY: Date = time::macros::date!(2022 - 01 - 01);
/// The first day with daily candles.
pub const FIRST_DAILY: Date = time::macros::date!(2000 - 01 - 01);
/// Days in one ask for one-minute candles: Upstox gives a month.
const INTRADAY_DAYS: i64 = 28;
/// Days in one ask for daily candles: Upstox gives ten years.
const DAILY_DAYS: i64 = 3_650;

/// A length of candle downloaded here. Longer ones are made from these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Length {
    /// One minute.
    Minute,
    /// One day.
    Day,
}

impl Length {
    /// As an interval.
    #[must_use]
    pub fn interval(self) -> BarInterval {
        match self {
            Self::Minute => BarInterval::from_seconds(60).unwrap_or(BarInterval::DAY),
            Self::Day => BarInterval::DAY,
        }
    }
}

/// One past candle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PastCandle {
    /// Its first moment.
    pub open_at: IstDateTime,
    /// Its end. A daily candle ends at the next midnight, not at the close:
    /// the exchange settles the day's figures in the evening.
    pub end_at: IstDateTime,
    /// Its values.
    pub bar: Bar,
}

/// An answer's candles, oldest first, and how many rows did not read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    /// The candles.
    pub candles: Vec<PastCandle>,
    /// Rows left out: not seven values, outside the days asked for, or
    /// prices no candle can have.
    pub unread: usize,
}

/// The asks that cover `from` to `to`, oldest first; none before Upstox's
/// first day.
#[must_use]
pub fn asks(length: Length, from: Date, to: Date) -> Vec<(Date, Date)> {
    let (first, days) = match length {
        Length::Minute => (FIRST_INTRADAY, INTRADAY_DAYS),
        Length::Day => (FIRST_DAILY, DAILY_DAYS),
    };
    date_chunks(from.max(first), to, days).unwrap_or_default()
}

/// The path of the ask for `days`.
///
/// # Errors
///
/// When Upstox does not list `instrument`'s exchange.
pub fn path(
    instrument: &InstrumentId,
    length: Length,
    days: (Date, Date),
) -> Result<String, FeedError> {
    let unit = unit(length);
    let key = encoded_key(instrument)?;
    Ok(format!(
        "/v3/historical-candle/{key}/{unit}/1/{}/{}",
        days.1, days.0
    ))
}

/// The path of the ask for the trading day under way, which the ask for past
/// days leaves out.
///
/// # Errors
///
/// When Upstox does not list `instrument`'s exchange.
pub fn today_path(instrument: &InstrumentId, length: Length) -> Result<String, FeedError> {
    let unit = unit(length);
    let key = encoded_key(instrument)?;
    Ok(format!("/v3/historical-candle/intraday/{key}/{unit}/1"))
}

const fn unit(length: Length) -> &'static str {
    match length {
        Length::Minute => "minutes",
        Length::Day => "days",
    }
}

/// Upstox's key for `instrument`, ready for a path or a query.
///
/// # Errors
///
/// When Upstox does not list `instrument`'s exchange.
pub fn encoded_key(instrument: &InstrumentId) -> Result<String, FeedError> {
    let mut key = String::new();
    for byte in key_for(instrument)?.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            key.push(char::from(byte));
        } else {
            key.push_str(&format!("%{byte:02X}"));
        }
    }
    Ok(key)
}

#[derive(Deserialize)]
struct Answer {
    status: String,
    data: Data,
}

#[derive(Deserialize)]
struct Data {
    candles: Vec<Vec<Value>>,
}

fn number(value: &Value) -> Option<Decimal> {
    let Value::Number(number) = value else {
        return None;
    };
    let text = number.to_string();
    text.parse()
        .or_else(|_| Decimal::from_scientific(&text))
        .ok()
}

fn candle(row: &[Value], index: bool, length: Length, days: (Date, Date)) -> Option<PastCandle> {
    let [at, open, high, low, close, volume, oi] = row else {
        return None;
    };
    let open_at = parse_instant(at.as_str()?).ok()?;
    if open_at.date() < days.0 || open_at.date() > days.1 {
        return None;
    }
    let end_at = match length {
        Length::Minute => IstDateTime::from_offset(open_at.as_offset() + Duration::MINUTE),
        Length::Day => IstDateTime::new(open_at.date().next_day()?, Time::MIDNIGHT),
    };
    let given = |value: Decimal| (!index || !value.is_zero()).then_some(value);
    let bar = Bar {
        open: number(open)?,
        high: number(high)?,
        low: number(low)?,
        close: number(close)?,
        volume: given(number(volume)?),
        oi: given(number(oi)?),
    };
    check_bar(&bar, PriceSign::Positive).ok()?;
    Some(PastCandle {
        open_at,
        end_at,
        bar,
    })
}

/// Reads the answer to the ask for `days`. `None` when it is not a success
/// or not in Upstox's shape: a day must not count as downloaded on such an
/// answer.
///
/// Upstox writes a minute in which nothing traded as a candle at the last
/// price with a volume of zero, and it is kept so. An index is not traded:
/// the zeros Upstox writes for its volume and open interest are left out.
#[must_use]
pub fn read(
    answer: &[u8],
    instrument: &InstrumentId,
    length: Length,
    days: (Date, Date),
) -> Option<Page> {
    let answer: Answer = serde_json::from_slice(answer).ok()?;
    if answer.status != "success" {
        return None;
    }
    let index = matches!(
        instrument.exchange(),
        Exchange::NseIndex | Exchange::BseIndex | Exchange::McxIndex | Exchange::GlobalIndex
    );
    let rows = answer.data.candles;
    let mut candles: Vec<_> = rows
        .iter()
        .filter_map(|row| candle(row, index, length, days))
        .collect();
    let unread = rows.len() - candles.len();
    // Upstox does not say which end it starts from.
    candles.sort_by_key(|candle| candle.open_at);
    candles.dedup_by_key(|candle| candle.open_at);
    Some(Page { candles, unread })
}
