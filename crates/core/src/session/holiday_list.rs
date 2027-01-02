//! Upstox's list of the year's holidays and special sessions.
//!
//! The answer is `{"status": "success", "data": [...]}`, one row per date:
//! its `holiday_type`, the exchanges closed, and the sessions open with their
//! start and end in Unix milliseconds. A list that does not read whole is not
//! taken at all, as a holiday missed would open the market.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::Value;
use time::format_description::well_known::Iso8601;
use time::{Date, Duration, Time};

use crate::ist::IstDateTime;

/// A session longer than this past midnight is a mistake in the list.
const LONGEST_OVERNIGHT: Duration = Duration::hours(12);

/// A session an exchange holds on a date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenSession {
    /// Exchange code, the index segments under their exchange.
    pub exchange: String,
    /// Opening time, IST.
    pub start: Time,
    /// Closing time, IST; earlier than `start` is the next morning.
    pub end: Time,
    /// Whether it is limited to some symbols.
    pub limited: bool,
}

/// One date of the list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListedDay {
    /// Exchanges closed, unless one holds a session of its own.
    closed: BTreeSet<String>,
    /// Whether every exchange is closed but those with a session.
    all_closed: bool,
    /// Sessions held.
    pub sessions: Vec<OpenSession>,
}

/// The year's list, by date.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HolidayList {
    /// The dates listed.
    pub days: BTreeMap<Date, ListedDay>,
}

#[derive(Deserialize)]
struct Answer {
    status: String,
    data: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    date: String,
    #[serde(default)]
    holiday_type: String,
    #[serde(default)]
    closed_exchanges: Vec<String>,
    #[serde(default)]
    open_exchanges: Vec<Opening>,
}

#[derive(Deserialize)]
struct Opening {
    exchange: String,
    start_time: i64,
    end_time: i64,
    #[serde(default)]
    symbol: Value,
    #[serde(default)]
    symbols: Value,
}

/// An exchange code as the list files it: trimmed, upper-cased, and the
/// index segments under their exchange.
fn exchange_code(exchange: &str) -> Option<String> {
    let code = exchange.trim().to_uppercase();
    let code = code.strip_suffix("_INDEX").unwrap_or(&code);
    (!code.is_empty()).then(|| code.to_owned())
}

/// The IST clock time of a Unix time in milliseconds.
fn clock(milliseconds: i64) -> Option<Time> {
    IstDateTime::from_unix_millis(milliseconds).map(IstDateTime::time)
}

impl Opening {
    fn read(&self) -> Option<OpenSession> {
        if self.end_time <= self.start_time {
            return None;
        }
        let named = |value: &Value| {
            !matches!(value, Value::Null) && value != "" && value != &Value::Array(Vec::new())
        };
        Some(OpenSession {
            exchange: exchange_code(&self.exchange)?,
            start: clock(self.start_time)?,
            end: clock(self.end_time)?,
            limited: named(&self.symbol) || named(&self.symbols),
        })
    }
}

impl OpenSession {
    fn is_possible(&self) -> bool {
        self.end > self.start
            || (self.end < self.start
                && Duration::DAY - (self.start - self.end) <= LONGEST_OVERNIGHT)
    }
}

impl HolidayList {
    /// Reads the list of `year`. It may run into the year after (Upstox's
    /// ends with the next New Year's Day) and must hold a date of `year`.
    ///
    /// A row that closes nothing closes every exchange without a session,
    /// unless it is a settlement holiday. A session of an impossible length
    /// closes its exchange.
    ///
    /// `None` when any part does not read, or the list is another year's.
    #[must_use]
    pub fn read(answer: &[u8], year: i32) -> Option<Self> {
        let answer: Answer = serde_json::from_slice(answer).ok()?;
        if answer.status != "success" {
            return None;
        }
        let mut days: BTreeMap<Date, ListedDay> = BTreeMap::new();
        for row in &answer.data {
            let date = Date::parse(&row.date, &Iso8601::DATE).ok()?;
            if date.year() != year && Some(date.year()) != year.checked_add(1) {
                return None;
            }
            let day = days.entry(date).or_default();
            let mut closed = row
                .closed_exchanges
                .iter()
                .filter_map(|exchange| exchange_code(exchange))
                .collect::<BTreeSet<_>>();
            day.all_closed |= closed.is_empty() && row.holiday_type != "SETTLEMENT_HOLIDAY";
            for opening in &row.open_exchanges {
                let session = opening.read()?;
                if !session.is_possible() {
                    closed.insert(session.exchange);
                } else if !day.sessions.contains(&session) {
                    day.sessions.push(session);
                }
            }
            day.closed.append(&mut closed);
        }
        days.keys()
            .any(|day| day.year() == year)
            .then_some(Self { days })
    }

    /// The dates of `year` that `exchange` does not trade at all.
    #[must_use]
    pub fn holidays(&self, exchange: &str, year: i32) -> BTreeSet<Date> {
        let Some(exchange) = exchange_code(exchange) else {
            return BTreeSet::new();
        };
        self.days
            .iter()
            .filter(|(date, day)| {
                date.year() == year
                    && (day.all_closed || day.closed.contains(&exchange))
                    && !day.sessions.iter().any(|held| held.exchange == exchange)
            })
            .map(|(date, _)| *date)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use time::macros::date;

    use super::*;

    fn read(rows: &Value) -> Option<HolidayList> {
        let answer = json!({"status": "success", "data": rows}).to_string();
        HolidayList::read(answer.as_bytes(), 2026)
    }

    fn closed(rows: &Value, exchange: &str) -> Vec<Date> {
        let list = read(rows).expect("list");
        list.holidays(exchange, 2026).into_iter().collect()
    }

    #[test]
    fn a_holiday_closes_the_exchanges_it_names() {
        let rows = json!([
            {"date": "2026-01-26", "holiday_type": "TRADING_HOLIDAY",
             "closed_exchanges": ["NSE", " bse "], "open_exchanges": []},
            {"date": "2027-01-01", "holiday_type": "TRADING_HOLIDAY",
             "closed_exchanges": ["NSE"]},
        ]);
        let day = date!(2026 - 01 - 26);
        assert_eq!(closed(&rows, "NSE"), [day]);
        assert_eq!(closed(&rows, "BSE_INDEX"), [day]);
        assert_eq!(closed(&rows, "MCX"), []);
    }

    #[test]
    fn a_row_that_names_none_closes_every_exchange_without_a_session() {
        // 17:00 to 23:30 on 3 April 2026, in India.
        let evening = json!({"exchange": "MCX", "start_time": 1_775_215_800_000_i64,
                             "end_time": 1_775_239_200_000_i64});
        let row = |kind: &str| {
            json!([{"date": "2026-04-03", "holiday_type": kind,
                    "closed_exchanges": [], "open_exchanges": [evening]}])
        };
        assert_eq!(
            closed(&row("SPECIAL_TIMING"), "NSE"),
            [date!(2026 - 04 - 03)]
        );
        assert_eq!(closed(&row("SPECIAL_TIMING"), "MCX"), []);
        assert_eq!(closed(&row("SETTLEMENT_HOLIDAY"), "NSE"), []);
    }

    #[test]
    fn a_session_of_impossible_length_closes_its_exchange() {
        // From 17:00 to 16:00 the next day.
        let rows = json!([{"date": "2026-04-03", "holiday_type": "SETTLEMENT_HOLIDAY",
            "open_exchanges": [{"exchange": "MCX", "start_time": 1_775_215_800_000_i64,
                                "end_time": 1_775_298_600_000_i64}]}]);
        assert_eq!(closed(&rows, "MCX"), [date!(2026 - 04 - 03)]);
    }

    #[test]
    fn a_list_that_does_not_read_whole_is_not_taken() {
        let good = json!({"date": "2026-01-26", "closed_exchanges": ["NSE"]});
        let open = |start: Value, end: Value| {
            json!({"date": "2026-04-03",
                   "open_exchanges": [{"exchange": "MCX", "start_time": start, "end_time": end}]})
        };
        assert!(read(&json!([good])).is_some());
        for bad in [
            json!([]),
            json!("2026-01-26"),
            json!([good, {"closed_exchanges": ["NSE"]}]),
            json!([good, {"date": "26-01-2026"}]),
            json!([good, {"date": "2025-12-25"}]),
            json!([good, {"date": "2028-01-26"}]),
            json!([{"date": "2027-01-01"}]),
            json!([good, {"date": "2026-04-03", "closed_exchanges": "NSE"}]),
            json!([good, open(json!("soon"), json!(1_775_239_200_000_i64))]),
            json!([
                good,
                open(json!(1_775_239_200_000_i64), json!(1_775_215_800_000_i64))
            ]),
        ] {
            assert_eq!(read(&bad), None, "{bad}");
        }
        assert_eq!(
            HolidayList::read(br#"{"status":"error","data":[]}"#, 2026),
            None
        );
        assert_eq!(HolidayList::read(b"<html>", 2026), None);
    }
}
