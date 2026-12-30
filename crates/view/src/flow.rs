//! The Order flow widget's view model: what was bought and sold at each
//! price, trade by trade, and the five best prices over time.
//!
//! The figures are the engine's count of the live prices
//! ([`crate::engine::route::PRICE_FLOW`]) since the instrument's five levels
//! began to stream today. The broker sends prices and the day's volume, not
//! each trade, so who bought and who sold is an estimate, and a client says
//! so.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use serde::Deserialize;

/// The part of the flow asked for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Part {
    /// What traded by price and time.
    #[default]
    Prices,
    /// Trade by trade.
    Trades,
    /// The five levels over time.
    Levels,
}

impl Part {
    /// Its word in the route.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Prices => "prices",
            Self::Trades => "trades",
            Self::Levels => "levels",
        }
    }
}

/// The engine's answer, inside an [`Answer`](crate::engine::Answer): the
/// lists of the parts not asked for are empty.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FlowRead {
    /// The instrument's id.
    pub instrument: String,
    /// When the count began.
    pub since: IstDateTime,
    /// The last price counted.
    pub seen: IstDateTime,
    /// Units that traded since then while nothing streamed.
    pub missed: u64,
    /// The prices of [`Self::stretches`] or [`Self::moments`], highest
    /// first; each is the lowest of its step.
    #[serde(default)]
    pub prices: Vec<Decimal>,
    /// How far each price reaches up.
    #[serde(default)]
    pub step: Decimal,
    /// What traded in each stretch of time, oldest first.
    #[serde(default)]
    pub stretches: Vec<Stretch>,
    /// The trades, newest first.
    #[serde(default)]
    pub trades: Vec<Trade>,
    /// The five levels, oldest first.
    #[serde(default)]
    pub moments: Vec<Moment>,
}

/// What traded, in units.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct Traded {
    /// Bought at the offer.
    pub bought: u64,
    /// Sold at the bid.
    pub sold: u64,
    /// Nothing tells which.
    pub unsure: u64,
}

impl Traded {
    /// All of it.
    #[must_use]
    pub const fn total(self) -> u64 {
        self.bought
            .saturating_add(self.sold)
            .saturating_add(self.unsure)
    }

    /// How many more were bought than sold.
    #[must_use]
    pub fn difference(self) -> i64 {
        let units = |count| i64::try_from(count).unwrap_or(i64::MAX);
        units(self.bought).saturating_sub(units(self.sold))
    }

    /// Both together.
    #[must_use]
    pub const fn with(self, other: Self) -> Self {
        Self {
            bought: self.bought.saturating_add(other.bought),
            sold: self.sold.saturating_add(other.sold),
            unsure: self.unsure.saturating_add(other.unsure),
        }
    }
}

/// One stretch of time.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Stretch {
    /// Its start, `10:35:00`.
    pub from: String,
    /// All that traded in it.
    pub traded: Traded,
    /// How many more were bought than sold since the count began, at its
    /// end.
    pub running: i64,
    /// What traded at each of [`FlowRead::prices`]; empty for the older
    /// stretches.
    pub at_prices: Vec<Traded>,
}

/// Who was in the hurry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Hurried {
    /// Bought at the offer.
    Buyer,
    /// Sold at the bid.
    Seller,
}

/// What traded between two prices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Trade {
    /// When.
    pub at: IstDateTime,
    /// The price.
    pub price: Decimal,
    /// Units.
    pub units: u64,
    /// Who was in the hurry, where it can be told.
    pub hurried: Option<Hurried>,
}

/// The five levels as they last stood in one stretch.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Moment {
    /// Its start, `10:35:20`.
    pub from: String,
    /// Units bid at each of [`FlowRead::prices`].
    pub bids: Vec<u64>,
    /// Units offered there.
    pub offers: Vec<u64>,
}
