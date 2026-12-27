//! Each contract's lot size and freeze for the routes, from the broker's
//! daily contract file, and the stocks in the day's F&O ban, from NSE's list.
//!
//! An order's own `lot_size` and `freeze_qty` are never read. A contract is
//! known only while its exchange's file is the one for the day
//! ([`file_day`]); with no file, or yesterday's, it is unknown and a new
//! order on it is refused. With no ban list for the day no stock counts
//! as banned: the exchange still refuses the order.

use std::collections::BTreeSet;
use std::sync::{Arc, PoisonError, RwLock};

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::{ContractListing, ContractTerms};
use time::macros::time;
use time::{Date, Month, Time};

use crate::market::Exchange;

/// When the day's file replaces the day before's, in IST. Upstox publishes
/// around 6 AM.
pub const FILE_FROM: Time = time!(6:30);

/// The day whose file is current at `at`.
#[must_use]
pub fn file_day(at: IstDateTime) -> Date {
    let today = at.date();
    if at.time() >= FILE_FROM {
        today
    } else {
        today.previous_day().unwrap_or(today)
    }
}

/// The lot size and freeze of a contract.
pub trait ContractListings: Send + Sync {
    /// The terms of `symbol` on `exchange` at `at`; `None` when not known.
    fn terms(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<ContractTerms>;

    /// Whether the futures and options on the stock `underlying` are in the
    /// exchanges' ban at `at`: only orders that reduce a position are taken.
    /// False when the day's list is not held.
    fn banned(&self, underlying: &str, at: IstDateTime) -> bool {
        let _ = (underlying, at);
        false
    }
}

impl<T: ContractListings + ?Sized> ContractListings for Arc<T> {
    fn terms(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<ContractTerms> {
        (**self).terms(exchange, symbol, at)
    }

    fn banned(&self, underlying: &str, at: IstDateTime) -> bool {
        (**self).banned(underlying, at)
    }
}

/// No file bound: no contract is known.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoListings;

impl ContractListings for NoListings {
    fn terms(&self, _exchange: &str, _symbol: &str, _at: IstDateTime) -> Option<ContractTerms> {
        None
    }
}

/// The stocks whose futures and options are in the ban on one day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BanList {
    /// The trade date the list is for.
    pub day: Date,
    stocks: BTreeSet<String>,
}

/// A symbol's letters and digits, so `BAJAJ-AUTO` reads the same however it
/// is written.
fn plain(symbol: &str) -> String {
    symbol
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn trade_date(heading: &str) -> Option<Date> {
    let heading = heading.to_ascii_uppercase();
    let (_, date) = heading.split_once("TRADE DATE")?;
    let mut parts = date.trim().trim_end_matches(':').trim().split('-');
    let (day, month, year) = (parts.next()?, parts.next()?, parts.next()?);
    let month = [
        "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
    ]
    .iter()
    .position(|name| *name == month)?;
    let month = Month::try_from(u8::try_from(month + 1).ok()?).ok()?;
    (parts.next().is_none())
        .then(|| Date::from_calendar_date(year.parse().ok()?, month, day.parse().ok()?).ok())?
}

impl BanList {
    /// Reads NSE's `fo_secban.csv`: a heading with the trade date, then one
    /// numbered stock a line. `None` when it does not read as one.
    #[must_use]
    pub fn from_nse(file: &str) -> Option<Self> {
        let mut lines = file.lines().map(str::trim).filter(|line| !line.is_empty());
        let day = trade_date(lines.next()?)?;
        let stocks = lines
            .filter(|line| !line.trim_matches(',').trim().eq_ignore_ascii_case("NIL"))
            .map(|line| {
                let (number, stock) = line.split_once(',')?;
                number.trim().parse::<u32>().ok()?;
                Some(plain(stock)).filter(|stock| !stock.is_empty())
            })
            .collect::<Option<_>>()?;
        Some(Self { day, stocks })
    }
}

#[derive(Debug, Default)]
struct Held {
    ban: Option<BanList>,
    nse: Option<(Date, ContractListing)>,
    bse: Option<(Date, ContractListing)>,
}

/// The files read so far, one per exchange, each with the day it is for.
#[derive(Debug, Default)]
pub struct LoadedListings {
    held: RwLock<Held>,
}

impl LoadedListings {
    /// No file: every contract is unknown.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes `listing` as `exchange`'s for `day`, replacing what was held.
    pub fn load(&self, exchange: Exchange, day: Date, listing: ContractListing) {
        let mut held = self.held.write().unwrap_or_else(PoisonError::into_inner);
        let slot = match exchange {
            Exchange::Nse => &mut held.nse,
            Exchange::Bse => &mut held.bse,
        };
        *slot = Some((day, listing));
    }

    /// Takes `list` as the ban list, replacing what was held.
    pub fn load_ban(&self, list: BanList) {
        self.held
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .ban = Some(list);
    }
}

impl ContractListings for LoadedListings {
    fn terms(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<ContractTerms> {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        let (day, listing) = match exchange {
            "NFO" => held.nse.as_ref(),
            "BFO" => held.bse.as_ref(),
            _ => None,
        }?;
        (*day == file_day(at)).then(|| listing.terms(exchange, symbol))?
    }

    fn banned(&self, underlying: &str, at: IstDateTime) -> bool {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        held.ban
            .as_ref()
            .is_some_and(|list| list.day == at.date() && list.stocks.contains(&plain(underlying)))
    }
}

#[cfg(test)]
mod tests {
    use time::macros::{date, datetime};

    use super::*;

    const LIST: &str =
        "Securities in Ban For Trade Date 28-DEC-2026: \r\n1,BAJAJ-AUTO\r\n2,SAIL\r\n";

    #[test]
    fn the_ban_list_is_for_its_trade_date_only() {
        let held = LoadedListings::new();
        let at = |when: time::PrimitiveDateTime| IstDateTime::new(when.date(), when.time());
        let monday = at(datetime!(2026-12-28 9:15));
        assert!(!held.banned("SAIL", monday), "no list yet");
        held.load_ban(BanList::from_nse(LIST).expect("a list"));
        assert!(held.banned("SAIL", monday));
        assert!(held.banned("BAJAJAUTO", monday));
        assert!(!held.banned("RELIANCE", monday));
        assert!(!held.banned("SAIL", at(datetime!(2026-12-29 9:15))));
    }

    #[test]
    fn only_a_ban_list_reads_as_one() {
        for nil in ["NIL", "", "\r\n"] {
            let list = BanList::from_nse(&format!(
                "Securities in Ban For Trade Date 01-JAN-2027:\n{nil}"
            ));
            let list = list.expect("an empty list");
            assert_eq!(list.day, date!(2027 - 01 - 01));
            assert!(list.stocks.is_empty());
        }
        for other in [
            "",
            "<html>",
            "1,SAIL",
            "Trade Date 32-DEC-2026:\n1,SAIL",
            &LIST.replace("2,", ""),
        ] {
            assert_eq!(BanList::from_nse(other), None, "{other}");
        }
    }
}
