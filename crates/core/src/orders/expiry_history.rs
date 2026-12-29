//! Which day a contract expired on, and how its last price was set, by date.
//!
//! [`super::expiry`] answers for the contracts trading now. The exchanges have
//! moved expiry days often, so a backtest needs the day in force at the time:
//! Bank Nifty's monthly contract alone has expired on a Thursday, a Wednesday,
//! a Thursday again and a Tuesday since 2023. The rows, with their sources,
//! are in `crates/core/data/orders/expiry_history.json`.
//!
//! A contract or a date the rows do not cover is `None`. A caller must treat
//! that as unknown, not take today's weekday for it.

use std::sync::OnceLock;

use serde::Deserialize;
use time::{Date, Duration, Month, Time, Weekday};

use super::expiry::{last_weekday_of_month, previous_trading_day, weekday_from_monday};
use super::{OrderError, parse_date, round_paise, rule_files};
use crate::Decimal;

const TABLE_NAME: &str = "expiry_history.json";

const NSE_VENUES: &[&str] = &["NFO", "NSE_FO", "NSE_FNO"];
const BSE_VENUES: &[&str] = &["BFO", "BSE_FO", "BSE_FNO"];
const NSE_STOCKS: &str = "NSE_STOCKS";
const BSE_STOCKS: &str = "BSE_STOCKS";

crate::codes::codes! {
    /// How often a contract expires.
    Cycle, "expiry cycle" {
        /// Every week.
        Weekly => "weekly",
        /// Every month. Quarterly and half-yearly contracts share its day.
        Monthly => "monthly",
    }
}

crate::codes::codes! {
    /// How the final price of an expiring index or stock contract is set.
    Settlement, "settlement method" {
        /// The volume-weighted average of 15:00 to 15:30 in the cash market.
        LastHalfHour => "last_half_hour",
        /// The cash market's closing auction price.
        ClosingAuction => "closing_auction",
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTable {
    version: u32,
    #[allow(dead_code)]
    notes: String,
    weekdays: Vec<RawWeekday>,
    settlement: Vec<RawSettlement>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWeekday {
    underlyings: Vec<String>,
    cycle: String,
    weekday: u8,
    effective_from: String,
    effective_to: Option<String>,
    #[allow(dead_code)]
    source: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSettlement {
    method: String,
    effective_from: Option<String>,
    effective_to: Option<String>,
    #[allow(dead_code)]
    source: String,
}

#[derive(Debug)]
struct Dates {
    from: Date,
    to: Date,
}

impl Dates {
    fn read(from: Option<&str>, to: Option<&str>) -> Option<Self> {
        let read = |text: Option<&str>, open: Date| text.map_or(Some(open), parse_date);
        let dates = Self {
            from: read(from, Date::MIN)?,
            to: read(to, Date::MAX)?,
        };
        (dates.from <= dates.to).then_some(dates)
    }

    fn hold(&self, on: Date) -> bool {
        self.from <= on && on <= self.to
    }
}

#[derive(Debug)]
struct WeekdayRow {
    underlyings: Vec<String>,
    cycle: Cycle,
    weekday: Weekday,
    dates: Dates,
}

#[derive(Debug)]
pub(super) struct Table {
    weekdays: Vec<WeekdayRow>,
    settlement: Vec<(Settlement, Dates)>,
}

fn invalid(detail: String) -> OrderError {
    OrderError::TableInvalid {
        table: TABLE_NAME,
        detail,
    }
}

pub(super) fn parse_table(json: &str) -> Result<Table, OrderError> {
    let raw: RawTable = serde_json::from_str(json).map_err(|error| invalid(error.to_string()))?;
    if raw.version != 1 {
        return Err(invalid(format!("version {}", raw.version)));
    }
    let dates = |from: Option<&str>, to: Option<&str>| {
        Dates::read(from, to).ok_or_else(|| invalid(format!("dates {from:?} to {to:?}")))
    };
    Ok(Table {
        weekdays: raw
            .weekdays
            .into_iter()
            .map(|row| {
                Ok(WeekdayRow {
                    cycle: Cycle::from_code(&row.cycle)
                        .map_err(|_| invalid(format!("cycle {:?}", row.cycle)))?,
                    weekday: weekday_from_monday(row.weekday)
                        .ok_or_else(|| invalid(format!("weekday {}", row.weekday)))?,
                    dates: dates(Some(&row.effective_from), row.effective_to.as_deref())?,
                    underlyings: row.underlyings,
                })
            })
            .collect::<Result<_, OrderError>>()?,
        settlement: raw
            .settlement
            .into_iter()
            .map(|row| {
                Ok((
                    Settlement::from_code(&row.method)
                        .map_err(|_| invalid(format!("method {:?}", row.method)))?,
                    dates(row.effective_from.as_deref(), row.effective_to.as_deref())?,
                ))
            })
            .collect::<Result<_, OrderError>>()?,
    })
}

static TABLE: OnceLock<Result<Table, OrderError>> = OnceLock::new();

fn table() -> Result<&'static Table, OrderError> {
    TABLE
        .get_or_init(|| parse_table(rule_files::text(TABLE_NAME)))
        .as_ref()
        .map_err(Clone::clone)
}

/// The rows of one contract. A name with no rows of its own is a stock on
/// the exchange it trades on.
fn rows(
    underlying: &str,
    exchange: &str,
    cycle: Cycle,
) -> Result<Vec<&'static WeekdayRow>, OrderError> {
    let table = table()?;
    let name = underlying.trim().to_uppercase();
    let exchange = exchange.trim().to_uppercase();
    let listed = |name: &str| {
        table
            .weekdays
            .iter()
            .any(|row| row.underlyings.iter().any(|known| known == name))
    };
    let key = if listed(&name) {
        name.as_str()
    } else if NSE_VENUES.contains(&exchange.as_str()) {
        NSE_STOCKS
    } else if BSE_VENUES.contains(&exchange.as_str()) {
        BSE_STOCKS
    } else {
        return Ok(Vec::new());
    };
    Ok(table
        .weekdays
        .iter()
        .filter(|row| row.cycle == cycle && row.underlyings.iter().any(|known| known == key))
        .collect())
}

/// The weekday contracts expiring around `on` expire on.
///
/// `exchange` (`NFO` or `BFO`) decides only for stock contracts.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the table did not parse.
pub fn expiry_weekday(
    underlying: &str,
    exchange: &str,
    cycle: Cycle,
    on: Date,
) -> Result<Option<Weekday>, OrderError> {
    Ok(rows(underlying, exchange, cycle)?
        .into_iter()
        .find(|row| row.dates.hold(on))
        .map(|row| row.weekday))
}

fn scheduled_monthly(
    underlying: &str,
    exchange: &str,
    year: i32,
    month: Month,
) -> Result<Option<Date>, OrderError> {
    Ok(rows(underlying, exchange, Cycle::Monthly)?
        .into_iter()
        .find_map(|row| {
            last_weekday_of_month(year, month, row.weekday).filter(|day| row.dates.hold(*day))
        }))
}

/// The day a monthly contract expires, moved earlier for `holidays`.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the table did not parse.
pub fn monthly_expiry(
    underlying: &str,
    exchange: &str,
    year: i32,
    month: Month,
    holidays: &[Date],
) -> Result<Option<Date>, OrderError> {
    Ok(scheduled_monthly(underlying, exchange, year, month)?
        .and_then(|day| previous_trading_day(day, holidays)))
}

/// The first expiry on or after `on` of a contract that expires every week.
///
/// In the week a monthly contract expires, that is the week's contract, on
/// its own day. `None` once the weekly contracts have ended.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the table did not parse.
pub fn next_weekly_expiry(
    underlying: &str,
    exchange: &str,
    on: Date,
    holidays: &[Date],
) -> Result<Option<Date>, OrderError> {
    let rows = rows(underlying, exchange, Cycle::Weekly)?;
    let monday = |day: Date| {
        day.checked_sub(Duration::days(i64::from(
            day.weekday().number_days_from_monday(),
        )))
    };
    let Some(mut week) = monday(on) else {
        return Ok(None);
    };
    // This week, the next, and one more for a week with no expiry where the
    // weekday changed.
    for _ in 0..3 {
        let weekly = rows.iter().find_map(|row| {
            week.checked_add(Duration::days(i64::from(
                row.weekday.number_days_from_monday(),
            )))
            .filter(|day| row.dates.hold(*day))
        });
        if let Some(weekly) = weekly {
            let mut day = weekly;
            for within in [Some(week), week.checked_add(Duration::days(4))]
                .into_iter()
                .flatten()
            {
                if let Some(monthly) =
                    scheduled_monthly(underlying, exchange, within.year(), within.month())?
                    && monday(monthly) == Some(week)
                {
                    day = monthly;
                }
            }
            if let Some(expiry) = previous_trading_day(day, holidays).filter(|day| *day >= on) {
                return Ok(Some(expiry));
            }
        }
        let Some(next) = week.checked_add(Duration::days(7)) else {
            return Ok(None);
        };
        week = next;
    }
    Ok(None)
}

/// How the final price of an index or stock contract expiring on `on` is set.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the table did not parse or leaves
/// the date out.
pub fn final_settlement(on: Date) -> Result<Settlement, OrderError> {
    table()?
        .settlement
        .iter()
        .find(|(_, dates)| dates.hold(on))
        .map(|(method, _)| *method)
        .ok_or_else(|| invalid(format!("no settlement method on {on}")))
}

/// One minute of the cash market's trading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MinuteCandle {
    /// When the minute began, in India.
    pub start: Time,
    /// The highest price.
    pub high: Decimal,
    /// The lowest price.
    pub low: Decimal,
    /// The last price.
    pub close: Decimal,
    /// The shares traded; zero throughout for an index.
    pub volume: Decimal,
}

/// The first day on which an index's daily close, by then the closing
/// auction's, was not also the level its contracts settled at.
const CLOSE_AND_SETTLEMENT_PART: Date = time::macros::date!(2026 - 12 - 07);

/// Whether contracts on an index that expired on `on` settled at the index's
/// official daily close.
///
/// They did until 6 December 2026: the close was the average of the last half
/// hour, and then the closing auction's level. Checked on the exchanges' files
/// for NSE and BSE indices from June to December 2026. A share's daily close
/// was not always its settlement price, and may since have been divided by a
/// split.
#[must_use]
pub fn index_settles_at_its_close(on: Date) -> bool {
    on < CLOSE_AND_SETTLEMENT_PART
}

/// What an index or stock contract expiring on `on` settled at, worked out
/// from the underlying's one-minute `candles` of that day.
///
/// The exchange averages the trades from 15:00 to 15:30; this weights each
/// minute's typical price by its volume, or evenly for an index, which has no
/// volume. So it is an estimate. Use the exchange's own level where it is
/// known (`SttlmPric` in its daily file), and the daily close where
/// [`index_settles_at_its_close`].
///
/// Against 120 share expiries of June and July 2026 it was 0.007% away in the
/// middle case and 0.036% at most. Against five NSE indices it was up to 23
/// points away. Candles must hold the prices of that day, not ones divided by
/// a later split.
///
/// `None` when a minute is missing, doubled or impossible, and for the days
/// on which the closing auction set the price, which candles do not show.
///
/// # Errors
///
/// As [`final_settlement`].
pub fn settlement_estimate(
    on: Date,
    candles: &[MinuteCandle],
) -> Result<Option<Decimal>, OrderError> {
    if final_settlement(on)? != Settlement::LastHalfHour {
        return Ok(None);
    }
    Ok(last_half_hour_average(candles).map(round_paise))
}

fn last_half_hour_average(candles: &[MinuteCandle]) -> Option<Decimal> {
    let mut seen = [false; 30];
    let (mut traded, mut value, mut plain) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
    for candle in candles {
        let minute = usize::from(candle.start.minute());
        if candle.start.hour() != 15 || minute >= seen.len() {
            continue;
        }
        let possible = candle.low > Decimal::ZERO
            && (candle.low..=candle.high).contains(&candle.close)
            && candle.volume >= Decimal::ZERO;
        if !possible || std::mem::replace(&mut seen[minute], true) {
            return None;
        }
        let typical = candle
            .high
            .checked_add(candle.low)?
            .checked_add(candle.close)?
            .checked_div(Decimal::from(3))?;
        plain = plain.checked_add(typical)?;
        traded = traded.checked_add(candle.volume)?;
        value = value.checked_add(typical.checked_mul(candle.volume)?)?;
    }
    if seen.contains(&false) {
        return None;
    }
    if traded.is_zero() {
        plain.checked_div(Decimal::from(30))
    } else {
        value.checked_div(traded)
    }
}
