//! The Arbitrage widget's view model: what each share's future stands above
//! the share, and what is left of it after costs.
//!
//! The figures are the engine's answer
//! ([`crate::engine::route::PRICE_ARBITRAGE`]); a client only shows them.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use serde::Deserialize;

use crate::engine::ListedDay;

/// The engine's answer, inside an [`Answer`](crate::engine::Answer).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ArbitrageTable {
    /// The day the prices are of: the last one any of them traded on.
    pub day: ListedDay,
    /// When they were read.
    pub as_of: IstDateTime,
    /// Whose charges are counted: `practice`, or a broker account.
    pub account: String,
    /// The day these futures expire.
    pub expiry: ListedDay,
    /// Days until then.
    pub days: u32,
    /// Every expiry there is, nearest first.
    pub expiries: Vec<ListedDay>,
    /// What the money would earn elsewhere.
    pub money_rate: MoneyRate,
    /// Costs that are not counted because the broker does not publish them,
    /// by their codes.
    #[serde(default)]
    pub charges_left_out: Vec<String>,
    /// The shares, the most a year first.
    pub rows: Vec<Gap>,
    /// The shares not shown, by why.
    pub left_out: LeftOut,
}

/// A yearly rate and its day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct MoneyRate {
    /// Percent a year.
    pub percent: Decimal,
    /// The day it is from.
    pub from: ListedDay,
}

/// How many shares are not shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct LeftOut {
    /// The share or its future did not trade that day.
    pub untraded: u64,
    /// The charges are not known.
    pub uncosted: u64,
}

/// One lot of a share bought and its future sold.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Gap {
    /// The share's code.
    pub symbol: String,
    /// The company.
    pub company: String,
    /// The share's id for live prices.
    pub share: String,
    /// The future's.
    pub future: String,
    /// Shares in one lot.
    pub lot_size: u32,
    /// What the share can be bought at.
    pub share_price: Decimal,
    /// What the future can be sold at.
    pub future_price: Decimal,
    /// Whether both prices are standing offers; else they are the last ones
    /// traded at.
    pub at_offers: bool,
    /// What one lot of the shares costs.
    pub money: Decimal,
    /// What the future stands above them.
    pub gap: Decimal,
    /// The charges of all four trades.
    pub charges: Decimal,
    /// What the money would have earned elsewhere.
    pub interest: Decimal,
    /// The gap less both.
    pub left: Decimal,
    /// The gap less the charges, in percent of the money a year.
    pub yearly_percent: Decimal,
}
