//! The Dates widget's view model: what is coming for every company, with
//! the last day to buy, and the companies going public.
//!
//! The figures are the engine's answers ([`crate::engine::route`]). One
//! that was not given is `None`, which a client says and never shows as
//! zero.

use flinttrade_core::Decimal;
use serde::Deserialize;
use time::Date;

use crate::company::{CompanyEvent, day};

/// [`crate::engine::route::PRICE_CALENDAR`]'s answer, inside an
/// [`Answer`](crate::engine::Answer).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Calendar {
    /// Every company's events, by the day each happens.
    pub events: Vec<DatedEvent>,
    /// The days whose file is not in, `2026-12-29`.
    #[serde(default)]
    pub missing: Vec<String>,
}

/// One company's event.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct DatedEvent {
    /// The company's code on NSE.
    pub symbol: String,
    /// The last day to buy the share and still get what an action gives.
    /// `None` when the engine does not know that year's holidays.
    #[serde(default)]
    pub buy_by: Option<String>,
    /// What happens.
    #[serde(flatten)]
    pub event: CompanyEvent,
}

impl DatedEvent {
    /// The last day to buy.
    #[must_use]
    pub fn last_day(&self) -> Option<Date> {
        self.buy_by.as_deref().and_then(day)
    }
}

/// Where an IPO stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// Bids are taken now.
    Open,
    /// Told, and not open yet.
    Upcoming,
    /// Bids are over and the shares do not trade yet.
    Closed,
    /// The shares trade.
    Listed,
}

impl Stage {
    /// Every one, as they are shown.
    pub const ALL: [Self; 4] = [Self::Open, Self::Upcoming, Self::Closed, Self::Listed];

    /// The engine's code for it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Upcoming => "upcoming",
            Self::Closed => "closed",
            Self::Listed => "listed",
        }
    }
}

/// [`crate::engine::route::PRICE_IPOS`]'s answer, inside an
/// [`Answer`](crate::engine::Answer).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct IpoList {
    /// The IPOs.
    pub ipos: Vec<Ipo>,
    /// Upstox has more than these.
    #[serde(default)]
    pub more: bool,
}

/// One IPO. The last fields come only when it is asked for by itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Ipo {
    /// What to ask for it by.
    pub id: String,
    /// The company.
    pub name: String,
    /// Its code, once it has one.
    pub symbol: Option<String>,
    /// `main` or `sme`.
    pub board: Option<String>,
    /// What it does.
    pub industry: Option<String>,
    /// The issue's size in crore rupees.
    pub crore: Option<Decimal>,
    /// The lowest price to bid.
    pub lowest: Option<Decimal>,
    /// The highest.
    pub highest: Option<Decimal>,
    /// The first day of bids.
    pub opens: Option<String>,
    /// The last one.
    pub closes: Option<String>,
    /// How many times over its shares were asked for.
    pub times_asked: Option<Decimal>,
    /// Shares in one lot.
    pub lot: Option<u64>,
    /// The fewest shares to bid for.
    pub least: Option<u64>,
    /// A share's face value.
    pub face_value: Option<Decimal>,
    /// What it listed at.
    pub listing_price: Option<Decimal>,
    /// Where it lists, `NSE,BSE`.
    pub exchanges: Option<String>,
    /// The day shares are given out.
    pub allotted: Option<String>,
    /// The day money goes back.
    pub refunds: Option<String>,
    /// The first day of trading.
    pub lists: Option<String>,
    /// Who to ask about an allotment.
    pub registrar: Option<String>,
}

impl Ipo {
    /// The least a bid costs at the highest price.
    #[must_use]
    pub fn least_cost(&self) -> Option<Decimal> {
        Some(self.highest? * Decimal::from(self.least?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_calendar_reads_with_the_last_day_to_buy() {
        let read: Calendar = serde_json::from_str(
            r#"{"events":[{"symbol":"IOC","kind":"action","day":"2026-12-31",
            "purpose":"INT DIV - RS 3 PER SH","does":["dividend"],"pays":"3","shares":null,
            "record_day":"2026-12-31","buy_by":"2026-12-30","told_first":"2026-12-28",
            "told_last":"2026-12-28"},{"symbol":"BEL","kind":"meeting","day":"2027-01-20",
            "purpose":"Financial Results","for_results":true,"moved_from":null}],"missing":[]}"#,
        )
        .expect("reads");
        assert_eq!(read.events[0].last_day(), day("2026-12-30"));
        assert_eq!(read.events[0].event.pays, Some(Decimal::from(3)));
        assert_eq!(read.events[1].last_day(), None);
        assert!(read.events[1].event.for_results);
    }

    #[test]
    fn an_ipo_with_no_price_has_no_cost() {
        let mut ipo: Ipo = serde_json::from_str(
            r#"{"id":"a","name":"A","highest":"100","least":150,"crore":null}"#,
        )
        .expect("reads");
        assert_eq!(ipo.least_cost(), Some(Decimal::from(15_000)));
        ipo.highest = None;
        assert_eq!(ipo.least_cost(), None);
    }
}
