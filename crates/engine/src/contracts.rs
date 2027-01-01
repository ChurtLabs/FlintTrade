//! Each contract's lot size, freeze and price step for the routes, from the broker's
//! daily contract file, the stocks in the day's F&O ban, from NSE's list, and
//! the shares Upstox takes intraday, from its own daily list.
//!
//! An order's own `lot_size` and `freeze_qty` are never read. A contract is
//! known only while its exchange's file is the one for the day
//! ([`file_day`]); with no file, or yesterday's, it is unknown and a new
//! order on it is refused. With no ban list for the day no stock counts
//! as banned: the exchange still refuses the order. With no intraday list
//! for the day every share counts as allowed: Upstox still refuses it.

use std::collections::BTreeSet;
use std::sync::{Arc, PoisonError, RwLock};

use flinttrade_core::Decimal;
use flinttrade_core::brokers::upstox::from_upstox_instrument_key;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::{ContractListing, ContractTerms};
use serde_json::Value;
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

    /// The broker's key for the contract or share `symbol` on `exchange` at
    /// `at`; `None` when not known.
    fn key(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<String> {
        let _ = (exchange, symbol, at);
        None
    }

    /// The contracts like `symbol` on `exchange` that expire after it, with
    /// their expiries, the soonest first; empty when not known.
    fn later(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Vec<(Date, String)> {
        let _ = (exchange, symbol, at);
        Vec::new()
    }

    /// The step in rupees that prices of the contract or share `symbol` on
    /// `exchange` move in at `at`; `None` when not known.
    fn price_step(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<Decimal> {
        let _ = (exchange, symbol, at);
        None
    }

    /// The broker's key for the price `underlying`'s contracts on `exchange`
    /// settle at; `None` when not known.
    fn underlying_key(&self, exchange: &str, underlying: &str) -> Option<String> {
        let _ = (exchange, underlying);
        None
    }

    /// Whether the futures and options on the stock `underlying` are in the
    /// exchanges' ban at `at`: only orders that reduce a position are taken.
    /// False when the day's list is not held.
    fn banned(&self, underlying: &str, at: IstDateTime) -> bool {
        let _ = (underlying, at);
        false
    }

    /// Whether Upstox's list for `at`'s day leaves out the share `symbol` on
    /// `exchange`, so it takes no intraday order in it. False when the day's
    /// list is not held.
    fn no_intraday(&self, exchange: &str, symbol: &str, at: IstDateTime) -> bool {
        let _ = (exchange, symbol, at);
        false
    }
}

impl<T: ContractListings + ?Sized> ContractListings for Arc<T> {
    fn terms(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<ContractTerms> {
        (**self).terms(exchange, symbol, at)
    }

    fn key(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<String> {
        (**self).key(exchange, symbol, at)
    }

    fn later(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Vec<(Date, String)> {
        (**self).later(exchange, symbol, at)
    }

    fn price_step(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<Decimal> {
        (**self).price_step(exchange, symbol, at)
    }

    fn underlying_key(&self, exchange: &str, underlying: &str) -> Option<String> {
        (**self).underlying_key(exchange, underlying)
    }

    fn banned(&self, underlying: &str, at: IstDateTime) -> bool {
        (**self).banned(underlying, at)
    }

    fn no_intraday(&self, exchange: &str, symbol: &str, at: IstDateTime) -> bool {
        (**self).no_intraday(exchange, symbol, at)
    }
}

/// FlintTrade's id for the prices the broker names `key` (`NFO:50110`).
pub(crate) fn instrument_of(key: &str) -> Option<String> {
    let (exchange, token) = from_upstox_instrument_key(key).ok()?;
    Some(format!("{}:{token}", exchange.code()))
}

/// The id `symbol`'s prices are asked for by, from the day's file, or `given`
/// where the file does not name it. An order's own id never beats the file:
/// one of another contract would fill it at that contract's price.
pub(crate) fn priced_by(
    listings: &dyn ContractListings,
    exchange: &str,
    symbol: &str,
    given: Option<String>,
    at: IstDateTime,
) -> Option<String> {
    listings
        .key(exchange, symbol, at)
        .and_then(|key| instrument_of(&key))
        .or(given)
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

/// The shares Upstox takes intraday orders in on one exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntradayShares(BTreeSet<String>);

impl IntradayShares {
    /// Reads `exchange`'s shares from Upstox's unpacked intraday file
    /// (`NSE_MIS.json`), which lists every instrument it takes intraday.
    /// `None` when it does not read as one or names no share: a file that
    /// says nothing must not stop every share.
    #[must_use]
    pub fn from_upstox(exchange: Exchange, json: &[u8]) -> Option<Self> {
        let segment = format!("{}_EQ", exchange.code());
        let rows: Vec<Value> = serde_json::from_slice(json).ok()?;
        let shares: BTreeSet<String> = rows
            .iter()
            .filter(|row| row["segment"] == segment)
            .filter_map(|row| row["trading_symbol"].as_str())
            .map(plain)
            .filter(|symbol| !symbol.is_empty())
            .collect();
        (!shares.is_empty()).then_some(Self(shares))
    }
}

/// The shares Upstox lends money to buy (MTF), on both exchanges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FundedShares(BTreeSet<(Exchange, String)>);

impl FundedShares {
    /// Reads Upstox's unpacked list (`MTF.json`). `None` when it does not
    /// read as one or names no share.
    #[must_use]
    pub fn from_upstox(json: &[u8]) -> Option<Self> {
        let rows: Vec<Value> = serde_json::from_slice(json).ok()?;
        let shares: BTreeSet<(Exchange, String)> = rows
            .iter()
            .filter(|row| row["mtf_enabled"] != false)
            .filter_map(|row| {
                let exchange = match row["segment"].as_str()? {
                    "NSE_EQ" => Exchange::Nse,
                    "BSE_EQ" => Exchange::Bse,
                    _ => return None,
                };
                let symbol = row["trading_symbol"].as_str()?.trim();
                (!symbol.is_empty()).then(|| (exchange, symbol.to_owned()))
            })
            .collect();
        (!shares.is_empty()).then_some(Self(shares))
    }

    /// Each share's exchange and symbol.
    pub fn iter(&self) -> impl Iterator<Item = (Exchange, &str)> {
        self.0
            .iter()
            .map(|(exchange, symbol)| (*exchange, symbol.as_str()))
    }
}

#[derive(Debug, Default)]
struct Held {
    funded: Option<(Date, Arc<FundedShares>)>,
    nse_intraday: Option<(Date, IntradayShares)>,
    bse_intraday: Option<(Date, IntradayShares)>,
    ban: Option<BanList>,
    nse: Option<(Date, ContractListing)>,
    bse: Option<(Date, ContractListing)>,
    mcx: Option<(Date, ContractListing)>,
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
            Exchange::Mcx => &mut held.mcx,
            // Its contracts are in NSE's file.
            Exchange::Cds => return,
        };
        *slot = Some((day, listing));
    }

    /// Takes `shares` as `exchange`'s intraday list for `day`, replacing
    /// what was held.
    pub fn load_intraday(&self, exchange: Exchange, day: Date, shares: IntradayShares) {
        let mut held = self.held.write().unwrap_or_else(PoisonError::into_inner);
        let slot = match exchange {
            Exchange::Nse => &mut held.nse_intraday,
            Exchange::Bse => &mut held.bse_intraday,
            // They list no shares.
            Exchange::Mcx | Exchange::Cds => return,
        };
        *slot = Some((day, shares));
    }

    /// Takes `shares` as the ones the broker funds from `day` on, replacing
    /// what was held.
    pub fn load_funded(&self, day: Date, shares: FundedShares) {
        self.held
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .funded = Some((day, Arc::new(shares)));
    }

    /// The shares the broker funds and the day its list is from, which need
    /// not be today; `None` when no list was read.
    #[must_use]
    pub fn funded(&self) -> Option<(Date, Arc<FundedShares>)> {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        held.funded.clone()
    }

    /// Takes `list` as the ban list, replacing what was held.
    pub fn load_ban(&self, list: BanList) {
        self.held
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .ban = Some(list);
    }
}

/// The listing that covers `code`, when it is the day's.
fn current<'a>(held: &'a Held, code: &str, at: IstDateTime) -> Option<&'a ContractListing> {
    let (day, listing) = match code {
        "NSE" | "NFO" | "CDS" => held.nse.as_ref(),
        "BSE" | "BFO" => held.bse.as_ref(),
        "MCX" => held.mcx.as_ref(),
        _ => None,
    }?;
    (*day == file_day(at)).then_some(listing)
}

impl LoadedListings {
    /// The broker's key for `symbol` on `exchange`, by FlintTrade's names;
    /// `None` when it is not in the day's file or there is none.
    #[must_use]
    pub fn key(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<String> {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        current(&held, exchange, at)?
            .key(exchange, symbol)
            .map(ToOwned::to_owned)
    }

    /// FlintTrade's symbol for the broker's `key` on `exchange`; `None` when
    /// it is not in the day's file or there is none.
    #[must_use]
    pub fn symbol(&self, exchange: &str, key: &str, at: IstDateTime) -> Option<String> {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        let (listed, symbol) = current(&held, exchange, at)?.named(key)?;
        (listed.code() == exchange).then_some(symbol)
    }

    /// What an order at the broker calls the instrument under its `key` on
    /// `exchange`; `None` when the day's file does not say, or orders take
    /// the key itself.
    #[must_use]
    pub fn trading_symbol(&self, exchange: &str, key: &str, at: IstDateTime) -> Option<String> {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        current(&held, exchange, at)?
            .trading_symbol(key)
            .map(ToOwned::to_owned)
    }

    /// What the broker's price feed calls the instrument under its `key` on
    /// `exchange`; `None` when the day's file does not say, or the feed takes
    /// the key itself.
    #[must_use]
    pub fn feed_name(&self, exchange: &str, key: &str, at: IstDateTime) -> Option<String> {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        current(&held, exchange, at)?
            .feed_name(key)
            .map(ToOwned::to_owned)
    }
}

impl ContractListings for LoadedListings {
    fn terms(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<ContractTerms> {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        let (day, listing) = match exchange {
            "NFO" | "CDS" => held.nse.as_ref(),
            "BFO" => held.bse.as_ref(),
            "MCX" => held.mcx.as_ref(),
            _ => None,
        }?;
        (*day == file_day(at)).then(|| listing.terms(exchange, symbol))?
    }

    fn key(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<String> {
        Self::key(self, exchange, symbol, at)
    }

    fn later(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Vec<(Date, String)> {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        current(&held, exchange, at)
            .map(|listing| listing.later(exchange, symbol))
            .unwrap_or_default()
    }

    fn price_step(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<Decimal> {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        current(&held, exchange, at)?.price_step(exchange, symbol)
    }

    // From any day's file: an underlying keeps its key.
    fn underlying_key(&self, exchange: &str, underlying: &str) -> Option<String> {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        let (_, listing) = match exchange {
            "NFO" | "CDS" => held.nse.as_ref(),
            "BFO" => held.bse.as_ref(),
            _ => None,
        }?;
        listing
            .underlying_key(exchange, underlying)
            .map(str::to_owned)
    }

    fn banned(&self, underlying: &str, at: IstDateTime) -> bool {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        held.ban
            .as_ref()
            .is_some_and(|list| list.day == at.date() && list.stocks.contains(&plain(underlying)))
    }

    fn no_intraday(&self, exchange: &str, symbol: &str, at: IstDateTime) -> bool {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        match exchange {
            "NSE" => &held.nse_intraday,
            "BSE" => &held.bse_intraday,
            _ => return false,
        }
        .as_ref()
        .is_some_and(|(day, shares)| *day == file_day(at) && !shares.0.contains(&plain(symbol)))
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
    fn a_share_left_out_of_the_days_intraday_list_is_not_taken() {
        let held = LoadedListings::new();
        let at = |when: time::PrimitiveDateTime| IstDateTime::new(when.date(), when.time());
        let monday = at(datetime!(2026-12-28 9:15));
        let file = br#"[{"segment":"NSE_EQ","trading_symbol":"BAJAJ-AUTO","intraday_leverage":5},
            {"segment":"NSE_FO","trading_symbol":"SAIL FUT 29 DEC 26"},{"name":"other"}]"#;
        let shares = IntradayShares::from_upstox(Exchange::Nse, file).expect("a list");
        assert!(!held.no_intraday("NSE", "SAIL", monday), "no list yet");
        held.load_intraday(Exchange::Nse, monday.date(), shares);
        assert!(held.no_intraday("NSE", "SAIL", monday));
        assert!(!held.no_intraday("NSE", "BAJAJ-AUTO", monday));
        assert!(!held.no_intraday("BSE", "SAIL", monday), "BSE has its own");
        assert!(!held.no_intraday("NFO", "SAIL29DEC26FUT", monday));
        assert!(!held.no_intraday("NSE", "SAIL", at(datetime!(2026-12-29 9:15))));
        // A file with no share of the exchange says nothing.
        assert_eq!(IntradayShares::from_upstox(Exchange::Bse, file), None);
        for other in [&b"[]"[..], b"{}", b"<html>", b""] {
            assert_eq!(IntradayShares::from_upstox(Exchange::Nse, other), None);
        }
    }

    #[test]
    fn the_shares_upstox_funds_are_read_whole_or_not_at_all() {
        let held = LoadedListings::new();
        assert_eq!(held.funded(), None);
        let file = br#"[{"segment":"NSE_EQ","trading_symbol":"RELIANCE","mtf_enabled":true},
            {"segment":"BSE_EQ","trading_symbol":"BAJAJ-AUTO","mtf_bracket":26.5},
            {"segment":"NSE_EQ","trading_symbol":"SAIL","mtf_enabled":false},
            {"segment":"NSE_FO","trading_symbol":"SAIL FUT 29 DEC 26"}]"#;
        let shares = FundedShares::from_upstox(file).expect("a list");
        held.load_funded(date!(2026 - 12 - 24), shares);
        let (day, shares) = held.funded().expect("held");
        assert_eq!(day, date!(2026 - 12 - 24));
        assert_eq!(
            shares.iter().collect::<Vec<_>>(),
            [(Exchange::Nse, "RELIANCE"), (Exchange::Bse, "BAJAJ-AUTO")]
        );
        for other in [&b"[]"[..], b"{}", b"<html>", b""] {
            assert_eq!(FundedShares::from_upstox(other), None);
        }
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
