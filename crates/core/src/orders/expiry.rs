//! Expiry weekdays and contract expiry dates.
//!
//! NSE derivatives expire on Tuesday and BSE derivatives on Thursday
//! (`crates/core/data/orders/expiry_weekdays.json`). A monthly contract
//! expires on the last such weekday of its month, and a trading holiday moves
//! expiry to the previous trading day. This is a port of
//! `flinttrade_core.index_expiry`; the holidays are an argument because the
//! market calendar lives with the sessions module.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;
use time::{Date, Month, Weekday};

use super::freeze::{ContractUnderlying, contract_underlying};
use super::symbol::{month_number, parse_future_symbol, parse_option_symbol};
use super::{OrderError, rule_files};

const TABLE_NAME: &str = "expiry_weekdays.json";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTable {
    version: u32,
    #[allow(dead_code)]
    notes: String,
    weekdays: BTreeMap<String, u8>,
}

pub(super) fn parse_table(json: &str) -> Result<BTreeMap<String, Weekday>, OrderError> {
    let invalid = |detail: String| OrderError::TableInvalid {
        table: TABLE_NAME,
        detail,
    };
    let raw: RawTable = serde_json::from_str(json).map_err(|error| invalid(error.to_string()))?;
    if raw.version != 1 {
        return Err(invalid(format!("version {}", raw.version)));
    }
    raw.weekdays
        .into_iter()
        .map(|(exchange, day)| {
            weekday_from_monday(day)
                .map(|weekday| (exchange, weekday))
                .ok_or_else(|| invalid(format!("weekday {day}")))
        })
        .collect()
}

static TABLE: OnceLock<Result<BTreeMap<String, Weekday>, OrderError>> = OnceLock::new();

/// The expiry weekday of each derivatives segment.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the table did not parse.
pub fn expiry_weekdays() -> Result<&'static BTreeMap<String, Weekday>, OrderError> {
    TABLE
        .get_or_init(|| parse_table(rule_files::text(TABLE_NAME)))
        .as_ref()
        .map_err(Clone::clone)
}

/// The weekday numbered from Monday = 0, as the table and Python count.
#[must_use]
pub fn weekday_from_monday(day: u8) -> Option<Weekday> {
    let weekday = match day {
        0 => Weekday::Monday,
        1 => Weekday::Tuesday,
        2 => Weekday::Wednesday,
        3 => Weekday::Thursday,
        4 => Weekday::Friday,
        5 => Weekday::Saturday,
        6 => Weekday::Sunday,
        _ => return None,
    };
    Some(weekday)
}

/// `day`, or the weekday before it that is not a holiday. `None` only at the
/// start of the calendar.
#[must_use]
pub fn previous_trading_day(day: Date, holidays: &[Date]) -> Option<Date> {
    let mut cursor = day;
    while matches!(cursor.weekday(), Weekday::Saturday | Weekday::Sunday)
        || holidays.contains(&cursor)
    {
        cursor = cursor.previous_day()?;
    }
    Some(cursor)
}

/// The last `weekday` of a calendar month.
#[must_use]
pub fn last_weekday_of_month(year: i32, month: Month, weekday: Weekday) -> Option<Date> {
    let last = Date::from_calendar_date(year, month, month.length(year)).ok()?;
    let back =
        (7 + last.weekday().number_days_from_monday() - weekday.number_days_from_monday()) % 7;
    last.checked_sub(time::Duration::days(i64::from(back)))
}

fn ddmmmyy(text: &[char]) -> Option<Date> {
    let split = text.len().checked_sub(5)?;
    let (day, rest) = text.split_at(split);
    let (month, year) = rest.split_at(3);
    let digits = |part: &[char]| !part.is_empty() && part.iter().all(char::is_ascii_digit);
    if !digits(day) || !digits(year) {
        return None;
    }
    let month = Month::try_from(month_number(&month.iter().collect::<String>())?).ok()?;
    let day: u8 = day.iter().collect::<String>().parse().ok()?;
    let year: i32 = year.iter().collect::<String>().parse().ok()?;
    Date::from_calendar_date(2000 + year, month, day).ok()
}

/// The expiry date of an option or future contract code.
///
/// `expiry` is `DDMMMYY` (a dated weekly or monthly contract) or `MMMYY` (a
/// monthly contract). A monthly code is the last expiry weekday of that month
/// on its exchange, before any holiday move: a holiday only moves expiry
/// earlier, so the date returned is never before the real one. `None` when
/// the code or the exchange is not one of these, which a caller must treat
/// as unknown, never as "not expiring".
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the table did not parse.
pub fn contract_expiry_date(expiry: &str, exchange: &str) -> Result<Option<Date>, OrderError> {
    let text: Vec<char> = expiry.trim().to_uppercase().chars().collect();
    if (text.len() == 6 || text.len() == 7) && text[0].is_ascii_digit() {
        return Ok(ddmmmyy(&text));
    }
    let Some(weekday) = expiry_weekdays()?.get(exchange.trim().to_uppercase().as_str()) else {
        return Ok(None);
    };
    if text.len() != 5 || !text[3..].iter().all(char::is_ascii_digit) {
        return Ok(None);
    }
    let mut dated = vec!['0', '1'];
    dated.extend(&text);
    let Some(first) = ddmmmyy(&dated) else {
        return Ok(None);
    };
    Ok(last_weekday_of_month(first.year(), first.month(), *weekday))
}

/// A stock's future or option on NSE or BSE: at its expiry the shares
/// themselves are given or taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveredContract {
    /// The share.
    pub underlying: String,
    /// The expiry its symbol gives; a holiday can only make it earlier.
    pub expiry: Date,
    /// `CE` or `PE`; `None` for a future.
    pub option_type: Option<String>,
}

impl DeliveredContract {
    /// The contract `symbol` on `exchange` names; `None` for one that settles
    /// in cash, and for anything that does not read as a contract.
    #[must_use]
    pub fn read(symbol: &str, exchange: &str) -> Option<Self> {
        if !matches!(exchange, "NFO" | "BFO")
            || contract_underlying(symbol).ok()? != ContractUnderlying::Stock
        {
            return None;
        }
        let (underlying, code, option_type) = if let Some(option) = parse_option_symbol(symbol) {
            (option.underlying, option.expiry, Some(option.option_type))
        } else {
            let future = parse_future_symbol(symbol)?;
            (future.underlying, future.expiry, None)
        };
        Some(Self {
            underlying,
            expiry: contract_expiry_date(&code, exchange).ok()??,
            option_type,
        })
    }

    /// Whether the buyer (or, for `bought` false, the seller) takes the
    /// shares and pays for them, rather than hands them over.
    #[must_use]
    pub fn takes_shares(&self, bought: bool) -> bool {
        bought != (self.option_type.as_deref() == Some("PE"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn monthly_codes_take_the_last_expiry_weekday() {
        assert_eq!(
            contract_expiry_date("DEC26", "NFO"),
            Ok(Some(date!(2026 - 12 - 29)))
        );
        assert_eq!(
            contract_expiry_date("DEC26", "BFO"),
            Ok(Some(date!(2026 - 12 - 31)))
        );
        assert_eq!(contract_expiry_date("DEC26", "MCX"), Ok(None));
        assert_eq!(
            contract_expiry_date("25NOV26", ""),
            Ok(Some(date!(2026 - 11 - 25)))
        );
    }

    #[test]
    fn a_stocks_contracts_settle_in_shares_and_an_indexs_do_not() {
        let read = DeliveredContract::read;
        let call = read("RELIANCE29DEC262500CE", "NFO").expect("a stock's option");
        assert_eq!(call.underlying, "RELIANCE");
        assert_eq!(call.expiry, date!(2026 - 12 - 29));
        assert!(call.takes_shares(true) && !call.takes_shares(false));
        let put = read("RELIANCE29DEC262500PE", "NFO").expect("a stock's option");
        assert!(!put.takes_shares(true) && put.takes_shares(false));
        let future = read("RELIANCEDEC26FUT", "NFO").expect("a stock's future");
        assert_eq!(
            (future.expiry, future.option_type.clone()),
            (call.expiry, None)
        );
        assert!(future.takes_shares(true) && !future.takes_shares(false));
        for (symbol, exchange) in [
            ("NIFTY29DEC2624500CE", "NFO"),
            ("NIFTYDEC26FUT", "NFO"),
            ("RELIANCE", "NSE"),
            ("RELIANCE", "NFO"),
            ("GOLD05FEB27FUT", "MCX"),
        ] {
            assert_eq!(read(symbol, exchange), None, "{symbol}");
        }
    }

    #[test]
    fn holidays_move_expiry_earlier() {
        let holidays = [date!(2026 - 12 - 25)];
        assert_eq!(
            previous_trading_day(date!(2026 - 12 - 27), &holidays),
            Some(date!(2026 - 12 - 24))
        );
    }
}
