//! The Crypto widget's view model: Delta Exchange India's perpetual futures,
//! and what an order in one would block, cost and risk.
//!
//! The prices are the engine's answer
//! ([`crate::engine::route::PRICE_CRYPTO`]). What a contract is worth, when it
//! is liquidated and what it pays are worked out by the same code the Practice
//! account uses ([`flinttrade_core::practice::crypto`]).

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::brokerage::{Liquidity, delta_fee};
use flinttrade_core::practice::crypto::{
    Perpetual, RUPEES_PER_DOLLAR, liquidation_price, unit_margin,
};
use serde::Deserialize;

/// The leverages offered, up to what a contract takes.
pub const LEVERAGES: [u32; 8] = [1, 2, 3, 5, 10, 25, 50, 100];
/// The leverage from which the widget warns: a move of a few percent then
/// takes the whole margin.
pub const HIGH_LEVERAGE: u32 = 10;

/// The engine's answer, inside an [`Answer`](crate::engine::Answer).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CryptoTable {
    /// When the prices were read.
    pub as_of: IstDateTime,
    /// The contracts that trade, the most traded first.
    pub contracts: Vec<Contract>,
}

/// One perpetual future.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Contract {
    /// `BTCUSD`.
    pub symbol: String,
    /// `BTC`.
    pub coin: String,
    /// `Bitcoin`.
    pub name: String,
    /// The coins in one contract.
    pub coins: Decimal,
    /// The mark price in dollars, which profit and liquidation go by.
    pub mark: Decimal,
    /// The change in 24 hours, percent.
    pub change_percent: Option<Decimal>,
    /// The highest price in 24 hours.
    pub high: Option<Decimal>,
    /// The lowest.
    pub low: Option<Decimal>,
    /// What was traded in 24 hours, in dollars.
    pub turnover: Option<Decimal>,
    /// The least margin to open with, percent of its worth.
    pub initial_pct: Decimal,
    /// The margin below which it is liquidated, percent of its worth.
    pub maintenance_pct: Decimal,
    /// The position worth, in dollars, above which more margin is asked for.
    pub margin_grows_above: Option<Decimal>,
    /// What longs pay shorts at the next funding time, percent of the worth.
    pub funding_pct: Option<Decimal>,
    /// Seconds between two funding times.
    pub funding_every: i64,
    /// The next one.
    pub next_funding: Option<IstDateTime>,
}

/// What an order would come to, in rupees but for the two dollar prices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// What the contracts are worth.
    pub worth: Decimal,
    /// What is blocked, and at stake.
    pub margin: Decimal,
    /// The mark price that liquidates it when bought, in dollars; `None` when
    /// none does.
    pub ends_long: Option<Decimal>,
    /// The same when sold.
    pub ends_short: Option<Decimal>,
    /// The exchange's fees to open and to close, GST included.
    pub fees: Decimal,
    /// What it pays at one funding time when bought, below zero when it is
    /// paid; sold is the other way round.
    pub funding: Option<Decimal>,
}

impl Contract {
    /// The contract as the Practice account sees it.
    #[must_use]
    pub fn terms(&self) -> Perpetual {
        Perpetual {
            symbol: self.symbol.clone(),
            coins: self.coins,
            mark: self.mark,
            initial_pct: self.initial_pct,
            maintenance_pct: self.maintenance_pct,
            funding_pct: self.funding_pct,
            funding_every: self.funding_every,
        }
    }

    /// The leverages that can be chosen.
    pub fn leverages(&self) -> impl Iterator<Item = u32> + use<> {
        let most = self.terms().most_leverage();
        LEVERAGES.into_iter().filter(move |times| *times <= most)
    }

    /// `rupees` a contract as dollars a coin.
    #[must_use]
    pub fn dollars(&self, rupees: Decimal) -> Option<Decimal> {
        rupees.checked_div(self.coins.checked_mul(RUPEES_PER_DOLLAR)?)
    }

    /// The mark price in dollars that liquidates contracts opened on `side`
    /// at `entry` rupees each with `margin` rupees each.
    #[must_use]
    pub fn ends_at(&self, side: Side, entry: Decimal, margin: Decimal) -> Option<Decimal> {
        self.dollars(liquidation_price(
            side,
            entry,
            margin,
            self.maintenance_pct,
        )?)
    }

    /// How far `price` is from the mark, percent of the mark.
    #[must_use]
    pub fn away(&self, price: Decimal) -> Option<Decimal> {
        let gap = (price - self.mark).abs();
        gap.checked_mul(Decimal::ONE_HUNDRED)?
            .checked_div(self.mark)
    }

    /// What `contracts` of it opened now at `leverage` times come to.
    #[must_use]
    pub fn plan(&self, contracts: u32, leverage: u32) -> Option<Plan> {
        let count = Decimal::from(contracts);
        let each = self.terms().worth()?;
        let blocked = unit_margin(each, leverage);
        let worth = each.checked_mul(count)?;
        let fee = delta_fee(None, Liquidity::Taker, worth).ok()?;
        let funding = self
            .funding_pct
            .and_then(|rate| worth.checked_mul(rate)?.checked_div(Decimal::ONE_HUNDRED));
        Some(Plan {
            worth,
            margin: blocked.checked_mul(count)?,
            ends_long: self.ends_at(Side::Buy, each, blocked),
            ends_short: self.ends_at(Side::Sell, each, blocked),
            fees: fee + fee,
            funding,
        })
    }

    /// Whether `worth` rupees of it is more than the exchange takes at its
    /// least margin.
    #[must_use]
    pub fn needs_more(&self, worth: Decimal) -> bool {
        self.margin_grows_above
            .and_then(|most| most.checked_mul(RUPEES_PER_DOLLAR))
            .is_some_and(|most| worth > most)
    }

    /// The fundings in a day.
    #[must_use]
    pub fn fundings_a_day(&self) -> Decimal {
        Decimal::from(86_400) / Decimal::from(self.funding_every.max(1))
    }
}

/// `value` dollars: `$91,750.25`, `$0.00001234`. Grouped in thousands, as the
/// exchange writes them; a small one keeps four figures.
#[must_use]
pub fn dollars(value: Decimal) -> String {
    let size = value.abs();
    let shown = if size >= Decimal::ONE || size.is_zero() {
        format!("{:.2}", size.round_dp(2))
    } else {
        size.round_sf(4).unwrap_or(size).normalize().to_string()
    };
    let (whole, part) = shown.split_once('.').unwrap_or((&shown, "0"));
    let mut grouped = String::new();
    for (at, digit) in whole.chars().enumerate() {
        if at > 0 && (whole.len() - at).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let sign = if value < Decimal::ZERO { "-" } else { "" };
    format!("{sign}${grouped}.{part}")
}

/// `value` dollars in short: `$1.2B`, `$345M`, `$12K`.
#[must_use]
pub fn dollars_short(value: Decimal) -> String {
    for (size, name) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "K")] {
        let size = Decimal::from(size);
        if value >= size {
            return format!("${}{name}", (value / size).round_dp(1).normalize());
        }
    }
    format!("${}", value.round_dp(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("number")
    }

    fn bitcoin() -> Contract {
        serde_json::from_str(
            r#"{"symbol":"BTCUSD","coin":"BTC","name":"Bitcoin","coins":"0.001",
            "mark":"100000","last":"100010","change_percent":"-1.2","high":null,"low":null,
            "turnover":"123456789.5","open_interest":null,"initial_pct":"1","maintenance_pct":"0.5",
            "margin_grows_above":"200000","funding_pct":"0.01","funding_every":28800,
            "next_funding":"2026-12-31T05:30:00+05:30"}"#,
        )
        .expect("contract")
    }

    #[test]
    fn an_order_is_worked_out_before_it_is_placed() {
        let plan = bitcoin().plan(20, 10).expect("plan");
        assert_eq!(plan.worth, d("170000"));
        assert_eq!(plan.margin, d("17000"));
        assert_eq!(plan.ends_long, Some(d("90500")));
        assert_eq!(plan.ends_short, Some(d("109500")));
        // 0.05% each way, and GST of 18% on it.
        assert_eq!(plan.fees, d("200.6"));
        assert_eq!(plan.funding, Some(d("17")));
        assert_eq!(bitcoin().fundings_a_day(), d("3"));
        assert_eq!(bitcoin().away(d("90500")), Some(d("9.5")));
        assert!(!bitcoin().needs_more(plan.worth));
        assert!(bitcoin().needs_more(d("17000001")));
    }

    #[test]
    fn only_what_the_contract_takes_can_be_chosen() {
        let mut coin = bitcoin();
        assert_eq!(coin.leverages().last(), Some(100));
        coin.initial_pct = d("5");
        assert_eq!(coin.leverages().last(), Some(10));
    }

    #[test]
    fn dollars_read_as_the_exchange_writes_them() {
        assert_eq!(dollars(d("1091750.256")), "$1,091,750.26");
        assert_eq!(dollars(d("91750")), "$91,750.00");
        assert_eq!(dollars(d("0.000012341")), "$0.00001234");
        assert_eq!(dollars(d("-3.5")), "-$3.50");
        assert_eq!(dollars_short(d("1234567890")), "$1.2B");
        assert_eq!(dollars_short(d("345000000")), "$345M");
        assert_eq!(dollars_short(d("999")), "$999");
    }
}
