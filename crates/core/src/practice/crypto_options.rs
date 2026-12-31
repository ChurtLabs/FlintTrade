//! Crypto options in the Practice account, as Delta Exchange India runs them.
//!
//! They are European and settle in cash: at 17:30 IST on the day it expires,
//! a call pays what the coin's index is above its strike, a put what it is
//! below. The account counts one contract as one unit, priced in rupees as a
//! perpetual's is ([`super::crypto`]).
//!
//! A buyer pays the whole price and can lose no more, so nothing is ever
//! liquidated. A seller blocks a share of what the coins are worth, over the
//! leverage chosen, and is liquidated when the loss leaves no more than the
//! exchange's maintenance margin ([`PracticeBook::liquidate_option`]).

use rust_decimal::Decimal;
use time::{Date, Month, Time};

use super::crypto::{EXCHANGE, rupees, unit_margin};
use super::{PracticeBook, PracticeStatus};
use crate::codes::{Product, Side};
use crate::ist::IstDateTime;

/// When every one of them settles, on the day it expires.
const SETTLES: Time = match Time::from_hms(17, 30, 0) {
    Ok(time) => time,
    Err(_) => Time::MIDNIGHT,
};

/// When the options that expire on `expiry` settle.
#[must_use]
pub const fn settles_on(expiry: Date) -> IstDateTime {
    IstDateTime::new(expiry, SETTLES)
}

/// What an option's symbol says: `C-BTC-90000-310127`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionName {
    /// Whether it is a call.
    pub call: bool,
    /// `BTC`.
    pub coin: String,
    /// In dollars a coin.
    pub strike: Decimal,
    /// The day it expires.
    pub expiry: Date,
}

impl OptionName {
    /// Reads `symbol`; `None` when it is not an option of the exchange's.
    #[must_use]
    pub fn read(symbol: &str) -> Option<Self> {
        let mut parts = symbol.trim().split('-');
        let call = match parts.next()? {
            "C" => true,
            "P" => false,
            _ => return None,
        };
        let coin = parts.next()?;
        let strike: Decimal = parts.next()?.parse().ok()?;
        let day = parts.next()?;
        let plain = !coin.is_empty()
            && coin.bytes().all(|b| b.is_ascii_alphanumeric())
            && day.len() == 6
            && day.bytes().all(|b| b.is_ascii_digit())
            && parts.next().is_none();
        if !plain || strike <= Decimal::ZERO {
            return None;
        }
        let two = |at: usize| day.get(at..at + 2)?.parse::<u8>().ok();
        let month = Month::try_from(two(2)?).ok()?;
        let expiry = Date::from_calendar_date(2000 + i32::from(two(4)?), month, two(0)?).ok()?;
        Some(Self {
            call,
            coin: coin.to_owned(),
            strike,
            expiry,
        })
    }

    /// When it settles.
    #[must_use]
    pub const fn settles_at(&self) -> IstDateTime {
        settles_on(self.expiry)
    }

    /// What it pays at `index` dollars a coin, in dollars a coin.
    #[must_use]
    pub fn pays(&self, index: Decimal) -> Decimal {
        let gain = if self.call {
            index - self.strike
        } else {
            self.strike - index
        };
        gain.max(Decimal::ZERO)
    }

    /// What it paid, from the `settlement` price the exchange gives for it,
    /// with the coin now at about `index`. The exchange does not say in
    /// writing whether that is the option's own price or the index it settled
    /// at, so it is read as the one that puts the index nearer to `index`:
    /// the two are a whole strike apart.
    #[must_use]
    pub fn paid(&self, settlement: Decimal, index: Decimal) -> Option<Decimal> {
        if settlement < Decimal::ZERO || index <= Decimal::ZERO {
            return None;
        }
        let implied = if self.call {
            self.strike.checked_add(settlement)?
        } else {
            self.strike - settlement
        };
        let its_price =
            settlement.is_zero() || (implied - index).abs() <= (settlement - index).abs();
        Some(if its_price {
            settlement
        } else {
            self.pays(settlement)
        })
    }
}

/// An option and where it stands now. Prices are in dollars a coin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoinOption {
    /// `C-BTC-90000-310127`.
    pub symbol: String,
    /// The coins one contract holds.
    pub coins: Decimal,
    /// The mark price.
    pub mark: Decimal,
    /// The coin's own price, by the exchange's index.
    pub index: Decimal,
    /// The best price someone buys at.
    pub bid: Option<Decimal>,
    /// The best price someone sells at.
    pub ask: Option<Decimal>,
    /// The step its prices move in, when the exchange names one.
    pub price_step: Option<Decimal>,
    /// The least margin to sell with, percent of what the coins are worth.
    pub initial_pct: Decimal,
    /// The margin below which a seller is liquidated, in the same percent.
    pub maintenance_pct: Decimal,
}

impl CoinOption {
    /// What one contract is worth in rupees; `None` when nothing.
    #[must_use]
    pub fn worth(&self) -> Option<Decimal> {
        rupees(self.mark, self.coins)
    }

    /// What the coins in one contract are worth in rupees.
    #[must_use]
    pub fn coins_worth(&self) -> Option<Decimal> {
        rupees(self.index, self.coins)
    }

    /// The most times its margin what is sold may be worth.
    #[must_use]
    pub fn most_leverage(&self) -> u32 {
        super::crypto::most_leverage(self.initial_pct)
    }

    /// The price a market order on `side` meets, in rupees a contract.
    #[must_use]
    pub fn quoted(&self, side: Side) -> Option<Decimal> {
        let price = match side {
            Side::Buy => self.ask,
            Side::Sell => self.bid,
        };
        rupees(price?, self.coins)
    }

    /// What one contract blocks at `price` rupees: the whole price when
    /// bought, a share of the coins' worth when sold.
    #[must_use]
    pub fn margin(&self, side: Side, price: Decimal, leverage: u32) -> Option<Decimal> {
        match side {
            Side::Buy => Some(price),
            Side::Sell => Some(unit_margin(self.coins_worth()?, leverage)),
        }
    }

    /// The option's price in rupees a contract at which one sold at `entry`
    /// with `margin` is liquidated, while the coin stays where it is.
    #[must_use]
    pub fn liquidated_at(&self, entry: Decimal, margin: Decimal) -> Option<Decimal> {
        let kept = self.coins_worth()? * self.maintenance_pct / Decimal::ONE_HUNDRED;
        Some((entry + margin - kept).max(Decimal::ZERO))
    }
}

/// A `price` in dollars a coin of `coins` coins, in rupees; nothing is worth
/// zero.
#[must_use]
pub fn worth_at(price: Decimal, coins: Decimal) -> Option<Decimal> {
    if price.is_zero() {
        return Some(Decimal::ZERO);
    }
    rupees(price, coins)
}

impl PracticeBook {
    /// The options held, or with an order resting.
    #[must_use]
    pub fn coin_options(&self) -> Vec<String> {
        self.crypto_symbols(true)
    }

    /// Keeps what the coins of one contract of `of` are worth: the fee on a
    /// fill is a part of it.
    pub fn know_coins(&mut self, of: &CoinOption) {
        if let Some(worth) = of.coins_worth() {
            self.coins_worth.insert(of.symbol.clone(), worth);
        }
    }

    /// Ends what is sold of `of` when its price now liquidates it, at the
    /// price where the whole margin is gone. Answers how many positions.
    pub fn liquidate_option(&mut self, of: &CoinOption, now: IstDateTime) -> usize {
        let Some(worth) = of.worth() else {
            return 0;
        };
        let ended: Vec<(Product, i64, Decimal)> = self
            .positions
            .iter()
            .filter(|held| {
                held.exchange == EXCHANGE && held.symbol == of.symbol && held.net_qty < 0
            })
            .filter_map(|held| {
                let margin = held.unit_margin?;
                let at = of.liquidated_at(held.avg_price, margin)?;
                (worth >= at).then_some((held.product, held.net_qty, held.avg_price + margin))
            })
            .collect();
        for (product, net, gone) in &ended {
            self.end_liquidated(&of.symbol, *product, *net, *gone, now);
        }
        ended.len()
    }

    /// Cancels what rests on options that have expired by `now`. Answers how
    /// many orders.
    pub fn cancel_expired_options(&mut self, now: IstDateTime) -> usize {
        let mut cancelled = 0;
        for order in &mut self.orders {
            if order.exchange == EXCHANGE
                && order.status == PracticeStatus::Pending
                && OptionName::read(&order.symbol).is_some_and(|name| name.settles_at() <= now)
            {
                order.status = PracticeStatus::Cancelled;
                order.updated_at = now;
                cancelled += 1;
            }
        }
        if cancelled > 0 {
            self.refresh_used_margin();
        }
        cancelled
    }
}
