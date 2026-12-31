//! Crypto perpetual futures in the Practice account, as Delta Exchange India
//! runs them.
//!
//! The account is in rupees and counts whole units, so a unit is one contract
//! and its price what the contract is worth in rupees: the mark price in
//! dollars, times the coins in it, at the exchange's own fixed rate
//! ([`RUPEES_PER_DOLLAR`]). Profit and loss come out as they would there.
//!
//! A position blocks its worth over the leverage it was opened with, and only
//! that is at stake. When the loss leaves no more than the maintenance margin
//! the exchange takes the position over at the price where the whole margin is
//! gone, and so does [`PracticeBook::liquidate`]. Longs and shorts pay each
//! other every few hours ([`PracticeBook::pay_funding`]).

use rust_decimal::Decimal;

use super::crypto_options::OptionName;
use super::{PracticeBook, PracticeStatus};
use crate::codes::{Product, Side};
use crate::ist::IstDateTime;

/// The exchange code of its orders and positions.
pub const EXCHANGE: &str = "CRYPTO";
/// What Delta Exchange India counts a dollar as, whatever the market's rate
/// (its user guide, read on 30 December 2026).
pub const RUPEES_PER_DOLLAR: Decimal = Decimal::from_parts(85, 0, 0, false, 0);
/// The strategy label of the order that ends a liquidated position.
pub const LIQUIDATION_STRATEGY: &str = "LIQUIDATED";
/// How long after a funding time it is still paid. FlintTrade does not know
/// the rates of the hours it was not running.
const FUNDING_GRACE_SECONDS: i64 = 600;

/// A perpetual contract and where it stands now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Perpetual {
    /// The exchange's symbol: `BTCUSD`.
    pub symbol: String,
    /// The coins one contract holds.
    pub coins: Decimal,
    /// The mark price in dollars.
    pub mark: Decimal,
    /// The step its prices move in, in dollars, when the exchange names one.
    pub price_step: Option<Decimal>,
    /// The least margin to open with, percent of its worth.
    pub initial_pct: Decimal,
    /// The margin below which it is liquidated, percent of its worth.
    pub maintenance_pct: Decimal,
    /// What longs pay shorts at the next funding time, percent of the
    /// position's worth; below zero shorts pay. `None` when not known.
    pub funding_pct: Option<Decimal>,
    /// The seconds between two funding times.
    pub funding_every: i64,
}

impl Perpetual {
    /// What one contract is worth in rupees; `None` if it overflows or is not
    /// above zero.
    #[must_use]
    pub fn worth(&self) -> Option<Decimal> {
        rupees(self.mark, self.coins)
    }

    /// The most times its margin a position may be worth.
    #[must_use]
    pub fn most_leverage(&self) -> u32 {
        most_leverage(self.initial_pct)
    }
}

/// How many times a margin of `initial_pct` percent goes into the whole.
pub(super) fn most_leverage(initial_pct: Decimal) -> u32 {
    Decimal::ONE_HUNDRED
        .checked_div(initial_pct)
        .and_then(|most| u32::try_from(most.trunc()).ok())
        .unwrap_or(1)
        .max(1)
}

/// `price` dollars a coin for `coins` of them, in rupees.
#[must_use]
pub fn rupees(price: Decimal, coins: Decimal) -> Option<Decimal> {
    price
        .checked_mul(coins)?
        .checked_mul(RUPEES_PER_DOLLAR)
        .map(|worth| worth.round_dp(6).normalize())
        .filter(|worth| *worth > Decimal::ZERO)
}

/// The price at which a position opened on `side` at `entry` with `margin` a
/// unit is liquidated: what its loss leaves is then the maintenance margin.
/// `None` when no price does.
#[must_use]
pub fn liquidation_price(
    side: Side,
    entry: Decimal,
    margin: Decimal,
    maintenance_pct: Decimal,
) -> Option<Decimal> {
    let room = margin - entry * maintenance_pct / Decimal::ONE_HUNDRED;
    let at = match side {
        Side::Buy => entry - room,
        Side::Sell => entry + room,
    };
    (at > Decimal::ZERO).then_some(at)
}

/// The latest funding time at or before `at`, by its count of `every` seconds:
/// they fall on whole multiples since midnight UTC.
fn funding_slot(at: IstDateTime, every: i64) -> i64 {
    at.as_offset().unix_timestamp().div_euclid(every.max(1))
}

/// The next funding time after `now`, in seconds since 1970.
#[must_use]
pub fn next_funding(now: IstDateTime, every: i64) -> i64 {
    (funding_slot(now, every) + 1) * every.max(1)
}

/// Whether a funding time came after `since`, and no longer than a few
/// minutes before `now`.
#[must_use]
pub fn funding_due(since: IstDateTime, now: IstDateTime, every: i64) -> bool {
    let slot = funding_slot(now, every);
    let late = now.as_offset().unix_timestamp() - slot * every.max(1);
    slot > funding_slot(since, every) && late <= FUNDING_GRACE_SECONDS
}

impl PracticeBook {
    /// The perpetuals held, or with an order resting.
    #[must_use]
    pub fn perpetuals(&self) -> Vec<String> {
        self.crypto_symbols(false)
    }

    /// The crypto options, or the rest, that are held or have an order
    /// resting.
    pub(super) fn crypto_symbols(&self, options: bool) -> Vec<String> {
        let held = self
            .positions
            .iter()
            .filter(|held| held.exchange == EXCHANGE && held.net_qty != 0)
            .map(|held| held.symbol.clone());
        let resting = self
            .orders
            .iter()
            .filter(|order| order.exchange == EXCHANGE && order.status == PracticeStatus::Pending)
            .map(|order| order.symbol.clone());
        let mut all: Vec<String> = held
            .chain(resting)
            .filter(|symbol| OptionName::read(symbol).is_some() == options)
            .collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Ends the positions in `of` that its price now liquidates, at the price
    /// where their whole margin is gone. Answers how many.
    pub fn liquidate(&mut self, of: &Perpetual, now: IstDateTime) -> usize {
        let Some(worth) = of.worth() else {
            return 0;
        };
        let ended: Vec<(Product, i64, Decimal)> = self
            .positions
            .iter()
            .filter(|held| held.exchange == EXCHANGE && held.symbol == of.symbol)
            .filter_map(|held| {
                let margin = held.unit_margin?;
                let (side, gone) = if held.net_qty > 0 {
                    (Side::Buy, held.avg_price - margin)
                } else {
                    (Side::Sell, held.avg_price + margin)
                };
                let at = liquidation_price(side, held.avg_price, margin, of.maintenance_pct)?;
                let reached = match side {
                    Side::Buy => worth <= at,
                    Side::Sell => worth >= at,
                };
                (held.net_qty != 0 && reached).then_some((held.product, held.net_qty, gone))
            })
            .collect();
        for (product, net, gone) in &ended {
            self.end_liquidated(&of.symbol, *product, *net, *gone, now);
        }
        ended.len()
    }

    /// Takes one funding payment for `of` from its positions, or gives it:
    /// longs pay when the rate is above zero. Answers what the account paid in
    /// all, below zero for what it received; `None` when nothing is held or
    /// the rate is not known.
    pub fn pay_funding(&mut self, of: &Perpetual, now: IstDateTime) -> Option<Decimal> {
        let rate = of.funding_pct? / Decimal::ONE_HUNDRED;
        let worth = of.worth()?;
        let mut paid = None;
        for held in &mut self.positions {
            if held.exchange != EXCHANGE || held.symbol != of.symbol || held.net_qty == 0 {
                continue;
            }
            let payment = (worth * Decimal::from(held.net_qty) * rate).round_dp(4);
            held.realised_pnl -= payment;
            held.updated_at = now;
            self.capital.current -= payment;
            *paid.get_or_insert(Decimal::ZERO) += payment;
        }
        if paid.is_some() {
            self.record_daily_pnl(now);
        }
        paid
    }
}

/// The margin one contract of an order blocks at `leverage` times.
#[must_use]
pub fn unit_margin(price: Decimal, leverage: u32) -> Decimal {
    (price / Decimal::from(leverage.max(1))).round_dp(6)
}
