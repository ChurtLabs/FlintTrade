//! Opening and closing times by venue, date and contract.

use serde::{Deserialize, Serialize};
use time::macros::date;
use time::{Date, Time};

use super::special::{SpecialSession, special_session};
use super::venue::{Venue, hm};
use super::{CAS_REVISION, FNO_AUCTION_START};
use crate::instrument::expiry::{ExpiryFormat, parse_expiry};
use crate::instrument::symbol::{
    CommodityClass, SymbolClass, classify_symbol, commodity_class, parse_canonical_future,
    parse_canonical_option,
};

/// What the session rules need to know about an underlying.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Underlying {
    /// A single stock.
    Equity,
    /// An index.
    Index,
    /// A commodity whose class the instrument module knows
    /// ([`crate::instrument::symbol::commodity_class`]).
    Commodity(CommodityClass),
    /// Anything else, such as a currency pair or a commodity of unknown
    /// class.
    Other,
}

/// What the session rules read from a contract symbol.
///
/// Reading the symbol itself is the instrument module's job; the rules only
/// need its underlying and the expiry written on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Contract {
    /// No symbol: the segment as a whole.
    Segment,
    /// A symbol that is neither a readable contract nor a plain stock name.
    Unreadable,
    /// A contract, or a plain stock name with no expiry.
    Listed {
        /// The underlying's kind.
        underlying: Underlying,
        /// The expiry written on the symbol, when it can be read.
        expiry: Option<Date>,
    },
}

impl Contract {
    /// What a symbol in the canonical spelling reads as, for the session
    /// rules.
    ///
    /// No symbol (or a blank one) is the segment. A canonical option or
    /// future is listed with its underlying's kind (a commodity by its class
    /// when the instrument module knows it, otherwise other) and the expiry
    /// written on it, when that reads as a date. A bare name of letters (and
    /// `&`) that reads as a stock is a plain stock with no expiry. Anything
    /// else is unreadable.
    #[must_use]
    pub fn from_canonical_symbol(symbol: Option<&str>) -> Self {
        let Some(symbol) = symbol.filter(|text| !text.trim().is_empty()) else {
            return Self::Segment;
        };
        let parsed = parse_canonical_option(symbol)
            .or_else(|| parse_canonical_future(symbol))
            .filter(|parsed| !parsed.expiry_token.is_empty());
        let Some(parsed) = parsed else {
            let token = symbol.trim().to_uppercase();
            let letters: String = token.chars().filter(|c| *c != '&').collect();
            let plain = !token.contains(' ')
                && !letters.is_empty()
                && letters.chars().all(char::is_alphabetic);
            return if plain && classify_symbol(&token) == SymbolClass::Equity {
                Self::Listed {
                    underlying: Underlying::Equity,
                    expiry: None,
                }
            } else {
                Self::Unreadable
            };
        };
        let underlying = match classify_symbol(&parsed.underlying) {
            SymbolClass::Equity => Underlying::Equity,
            SymbolClass::Index => Underlying::Index,
            SymbolClass::Commodity => {
                commodity_class(&parsed.underlying).map_or(Underlying::Other, Underlying::Commodity)
            }
            SymbolClass::Option | SymbolClass::Future | SymbolClass::Currency => Underlying::Other,
        };
        let formats = [
            ExpiryFormat::DayMonthYear,
            ExpiryFormat::YearMonthDay,
            ExpiryFormat::Iso,
        ];
        Self::Listed {
            underlying,
            expiry: parse_expiry(&parsed.expiry_token, &formats).ok(),
        }
    }

    /// The expiry written on the symbol.
    #[must_use]
    pub const fn symbol_expiry(self) -> Option<Date> {
        match self {
            Self::Listed { expiry, .. } => expiry,
            Self::Segment | Self::Unreadable => None,
        }
    }
}

/// Who is asking about a venue's session: the symbol (for calendar rows that
/// name symbols), what it reads as, and the order's intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Instrument<'a> {
    /// The symbol as given, if any.
    pub symbol: Option<&'a str>,
    /// What the symbol reads as.
    pub contract: Contract,
    /// Expiry dates the exchange lists, when the caller has them.
    pub expiry_calendar: Option<&'a [Date]>,
    /// A new order that adds risk, rather than an exit.
    pub risk_increasing: bool,
    /// On NFO and BFO, whether the exchange takes this contract in its
    /// pre-open: only futures are, the near-month one, and the next month's
    /// too in the last five trading days before the near-month expiry
    /// (NSE's FAQ on the F&O pre-open, Q1, Q3 and Q5). The caller, who has
    /// the futures expiry calendar, decides. Ignored for cash, where every
    /// security is in the pre-open.
    pub pre_open: bool,
}

impl Instrument<'_> {
    /// The segment as a whole, for a new risk-increasing order.
    pub const SEGMENT: Instrument<'static> = Instrument {
        symbol: None,
        contract: Contract::Segment,
        expiry_calendar: None,
        risk_increasing: true,
        pre_open: false,
    };
}

/// F&O close before 3 Aug 2026.
pub const FNO_CLOSE_BEFORE_AUCTION: Time = hm(15, 30);
/// F&O close from 3 Aug to 6 Dec 2026.
pub const FNO_CLOSE_BEFORE_REVISION: Time = hm(15, 40);
/// F&O close from 7 Dec 2026 (NSE/FAOP/77356).
pub const FNO_CLOSE_REVISED: Time = hm(15, 45);
/// From 7 Dec 2026, an index contract's close on its own expiry day.
pub const FNO_EXPIRING_INDEX_CLOSE: Time = hm(15, 30);
/// F&O open.
pub const FNO_OPEN: Time = hm(9, 15);

/// First and last session dates of NSE's 2026–27 winter hours for its
/// commodity segment (NSE/COM/76446, circular 58/2026, 21 Sep 2026).
pub const NCO_WINTER_2026: (Date, Date) = (date!(2026 - 11 - 02), date!(2027 - 03 - 12));

/// NCO's close for internationally reference-able non-agri commodities in
/// [`NCO_WINTER_2026`].
pub const NCO_NON_AGRI_WINTER_CLOSE: Time = hm(23, 55);

/// First and last session dates of MCX's 2026–27 winter hours (MCX circular
/// 550/2026, read in three brokers' notices: MCX's own site refuses
/// automated reading).
pub const MCX_WINTER_2026: (Date, Date) = (date!(2026 - 11 - 02), date!(2027 - 03 - 12));

/// MCX's close in [`MCX_WINTER_2026`], for all but its agri contracts.
pub const MCX_WINTER_CLOSE: Time = hm(23, 55);

/// MCX's close for cotton, the one agri contract of MCX's that FlintTrade
/// can name. It does not move with the US clock.
pub const MCX_AGRI_CLOSE: Time = hm(21, 0);

/// The close a commodity contract's class sets on `on`, when it differs from
/// the venue's own.
///
/// NCO non-agri contracts trade 09:00–23:55 from 2 Nov 2026 to 12 Mar 2027
/// (NSE/COM/76446). Every other NCO contract, an NCO contract whose class is
/// unknown, the NCO segment as a whole, and every other date keep the
/// venue's 17:00 close.
///
/// MCX trades to 23:55 in [`MCX_WINTER_2026`], its segment as a whole and a
/// contract whose class is unknown included (nearly all of MCX is non-agri,
/// and MCX refuses the rest itself). Agri contracts close at
/// [`MCX_AGRI_CLOSE`] from the same date on.
#[must_use]
pub fn commodity_close(venue: Venue, on: Date, contract: Contract) -> Option<Time> {
    let non_agri = matches!(
        contract,
        Contract::Listed {
            underlying: Underlying::Commodity(CommodityClass::NonAgri),
            ..
        }
    );
    if matches!(venue, Venue::Mcx | Venue::McxIndex) {
        let agri = matches!(
            contract,
            Contract::Listed {
                underlying: Underlying::Commodity(CommodityClass::Agri),
                ..
            }
        );
        let (first, last) = MCX_WINTER_2026;
        return if agri {
            (on >= first).then_some(MCX_AGRI_CLOSE)
        } else {
            (first..=last).contains(&on).then_some(MCX_WINTER_CLOSE)
        };
    }
    let (first, last) = NCO_WINTER_2026;
    (venue == Venue::Nco && non_agri && (first..=last).contains(&on))
        .then_some(NCO_NON_AGRI_WINTER_CLOSE)
}

/// The NFO and BFO segment close for a session date.
#[must_use]
pub fn fno_segment_close(on: Date) -> Time {
    if on >= CAS_REVISION {
        FNO_CLOSE_REVISED
    } else if on >= FNO_AUCTION_START {
        FNO_CLOSE_BEFORE_REVISION
    } else {
        FNO_CLOSE_BEFORE_AUCTION
    }
}

/// A venue's ordinary (open, close) on `on`, with no special session.
///
/// NFO, BFO and MCX close by session date; every other venue has fixed hours.
/// `None` for a venue with no listed hours (Delta).
#[must_use]
pub fn standard_hours(venue: Venue, on: Date) -> Option<(Time, Time)> {
    let hours = venue.listed_hours()?;
    if venue.is_equity_derivatives() {
        return Some((FNO_OPEN, fno_segment_close(on)));
    }
    let (open, close) = hours;
    let close = commodity_close(venue, on, Contract::Segment).unwrap_or(close);
    Some((open, close))
}

/// A venue's (open, close) on `on`: a special session's hours when one
/// applies, otherwise [`standard_hours`].
#[must_use]
pub fn market_hours(specials: &[SpecialSession], venue: Venue, on: Date) -> Option<(Time, Time)> {
    if let Some(special) = special_session(specials, on, Some(venue)) {
        return Some((special.open, special.close));
    }
    standard_hours(venue, on)
}

/// The expiry that decides an index contract's close.
///
/// The date on the symbol is the contract's own expiry, and a supplied
/// calendar confirms it. A new risk-increasing order gets `None` when the
/// symbol has no expiry, or when a supplied calendar does not list it; an
/// exit may still use the symbol's date.
#[must_use]
pub fn authoritative_expiry(
    contract: Contract,
    expiry_calendar: Option<&[Date]>,
    risk_increasing: bool,
) -> Option<Date> {
    let symbol_expiry = contract.symbol_expiry();
    let Some(calendar) = expiry_calendar else {
        return symbol_expiry;
    };
    let expiry = symbol_expiry?;
    if calendar.contains(&expiry) || !risk_increasing {
        Some(expiry)
    } else {
        None
    }
}

/// The close for one contract on `on`, or `None` when it must stay shut.
///
/// - A new risk-increasing order on a contract past the expiry written on
///   its symbol stays shut.
/// - A special session (Muhurat included) wins over the ordinary close,
///   unless `apply_special` is false.
/// - Any venue other than NFO and BFO takes its [`standard_hours`] close, or
///   the [`commodity_close`] for its class.
/// - Before 7 Dec 2026 every NFO and BFO contract takes the segment close.
/// - From 7 Dec 2026 (SEBI HO/47/11/11(3)2025-MRD-POD2/I/23843/2026
///   sections 4.2.4 and 4.2.5; NSE/FAOP/77356): stock derivatives close at
///   15:45 every day, expiry day included; an index contract closes at
///   15:30 on its expiry day and 15:45 otherwise. A new risk-increasing
///   order stays shut when the index expiry is unknown or a supplied
///   calendar does not confirm it.
#[must_use]
pub fn derivative_contract_close(
    specials: &[SpecialSession],
    venue: Venue,
    on: Date,
    instrument: &Instrument<'_>,
    apply_special: bool,
) -> Option<Time> {
    let contract = instrument.contract;
    if instrument.risk_increasing
        && let Some(expiry) = contract.symbol_expiry()
        && on > expiry
    {
        return None;
    }
    if apply_special && let Some(special) = special_session(specials, on, Some(venue)) {
        return Some(special.close);
    }
    if !venue.is_equity_derivatives() {
        if let Some(close) = commodity_close(venue, on, contract) {
            return Some(close);
        }
        return standard_hours(venue, on).map(|(_, close)| close);
    }
    if on < CAS_REVISION {
        return Some(fno_segment_close(on));
    }
    match contract {
        Contract::Segment => Some(FNO_CLOSE_REVISED),
        Contract::Unreadable => None,
        Contract::Listed {
            underlying: Underlying::Equity,
            ..
        } => Some(FNO_CLOSE_REVISED),
        Contract::Listed {
            underlying: Underlying::Other | Underlying::Commodity(_),
            ..
        } => None,
        Contract::Listed {
            underlying: Underlying::Index,
            ..
        } => match authoritative_expiry(
            contract,
            instrument.expiry_calendar,
            instrument.risk_increasing,
        ) {
            None if instrument.risk_increasing => None,
            Some(expiry) if expiry == on => Some(FNO_EXPIRING_INDEX_CLOSE),
            _ => Some(FNO_CLOSE_REVISED),
        },
    }
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::{CommodityClass, Contract, Underlying};

    fn listed(underlying: Underlying, expiry: Option<time::Date>) -> Contract {
        Contract::Listed { underlying, expiry }
    }

    #[test]
    fn reads_canonical_symbols_for_the_session_rules() {
        assert_eq!(Contract::from_canonical_symbol(None), Contract::Segment);
        assert_eq!(
            Contract::from_canonical_symbol(Some("  ")),
            Contract::Segment
        );
        assert_eq!(
            Contract::from_canonical_symbol(Some("NIFTY29DEC2624000CE")),
            listed(Underlying::Index, Some(date!(2026 - 12 - 29)))
        );
        assert_eq!(
            Contract::from_canonical_symbol(Some("RELIANCE10DEC26FUT")),
            listed(Underlying::Equity, Some(date!(2026 - 12 - 10)))
        );
        assert_eq!(
            Contract::from_canonical_symbol(Some("CRUDEOIL19MAR27FUT")),
            listed(
                Underlying::Commodity(CommodityClass::NonAgri),
                Some(date!(2027 - 03 - 19))
            )
        );
        assert_eq!(
            Contract::from_canonical_symbol(Some("COTTON30APR27FUT")),
            listed(
                Underlying::Commodity(CommodityClass::Agri),
                Some(date!(2027 - 04 - 30))
            )
        );
        assert_eq!(
            Contract::from_canonical_symbol(Some("USDINR29JUL26FUT")),
            listed(Underlying::Other, Some(date!(2026 - 07 - 29)))
        );
        assert_eq!(
            Contract::from_canonical_symbol(Some("M&M")),
            listed(Underlying::Equity, None)
        );
        assert_eq!(
            Contract::from_canonical_symbol(Some("NIFTY")),
            Contract::Unreadable
        );
        assert_eq!(
            Contract::from_canonical_symbol(Some("BAJAJ-AUTO")),
            Contract::Unreadable
        );
    }
}
