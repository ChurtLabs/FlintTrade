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
use flinttrade_core::orders::delta::{DeltaOrder, delta_cost};
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};
use flinttrade_core::practice::crypto::{
    Perpetual, RUPEES_PER_DOLLAR, liquidation_price, rupees, unit_margin,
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
    /// The step its prices move in, in dollars; an older engine gives none.
    #[serde(default)]
    pub price_step: Option<Decimal>,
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
    /// The price from which it makes money when bought, both fees paid, in
    /// dollars.
    pub even_long: Option<Decimal>,
    /// The same when sold.
    pub even_short: Option<Decimal>,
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
            price_step: self.price_step,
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
        a_coin(rupees, self.coins)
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

    /// `price` dollars on the step its prices move in: down for a buy, up for
    /// a sale, so a limit never goes past what was asked for. As it came
    /// while no step is known.
    #[must_use]
    pub fn on_step(&self, side: Side, price: Decimal) -> Decimal {
        on_step(self.price_step, side, price)
    }

    /// The dollars a coin of an order at `rupees` a contract. The rupees are
    /// rounded far down, so it is the step nearest to them.
    #[must_use]
    pub fn order_price(&self, rupees: Decimal) -> Option<Decimal> {
        order_price(self.price_step, self.coins, rupees)
    }

    /// What `contracts` of it opened at `leverage` times come to: at `price`
    /// dollars a coin, or now.
    #[must_use]
    pub fn plan(&self, contracts: u32, leverage: u32, price: Option<Decimal>) -> Option<Plan> {
        let count = Decimal::from(contracts);
        let each = rupees(price.unwrap_or(self.mark), self.coins)?;
        let blocked = unit_margin(each, leverage);
        let worth = each.checked_mul(count)?;
        let fee = delta_fee(None, Liquidity::Taker, worth).ok()?;
        let funding = self
            .funding_pct
            .and_then(|rate| worth.checked_mul(rate)?.checked_div(Decimal::ONE_HUNDRED));
        let even = |side| {
            let order = DeltaOrder {
                side,
                contracts: contracts.into(),
                price: each,
                coins_worth: None,
            };
            a_coin(delta_cost(&order).ok()?.break_even?, self.coins)
        };
        Some(Plan {
            worth,
            margin: blocked.checked_mul(count)?,
            ends_long: self.ends_at(Side::Buy, each, blocked),
            ends_short: self.ends_at(Side::Sell, each, blocked),
            fees: fee + fee,
            even_long: even(Side::Buy),
            even_short: even(Side::Sell),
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

/// `rupees` a contract of `coins` coins as dollars a coin.
#[must_use]
pub fn a_coin(rupees: Decimal, coins: Decimal) -> Option<Decimal> {
    rupees.checked_div(coins.checked_mul(RUPEES_PER_DOLLAR)?)
}

/// `price` on the `step`: [`Contract::on_step`].
pub(crate) fn on_step(step: Option<Decimal>, side: Side, price: Decimal) -> Decimal {
    let way = match side {
        Side::Buy => TickRounding::Down,
        Side::Sell => TickRounding::Up,
    };
    step.and_then(|step| Some(round_to_tick(price, step, way).ok()?.max(step)))
        .unwrap_or(price)
}

/// The price in dollars of an order at `rupees`: [`Contract::order_price`].
pub(crate) fn order_price(
    step: Option<Decimal>,
    coins: Decimal,
    rupees: Decimal,
) -> Option<Decimal> {
    let price = a_coin(rupees, coins)?;
    let near = price
        .checked_div(step.unwrap_or(Decimal::ZERO))
        .map(|steps| steps.round() * step.unwrap_or(Decimal::ZERO));
    Some(near.unwrap_or(price).normalize())
}

/// `value` dollars: `$91,750.25`, `$0.00001234`. Grouped in thousands, as the
/// exchange writes them; a small one keeps four figures.
#[must_use]
pub fn dollars(value: Decimal) -> String {
    let size = value.abs();
    let shown = if size >= Decimal::ONE || size.is_zero() {
        size.round_dp(2)
    } else {
        size.round_sf(4).unwrap_or(size)
    };
    grouped(value, shown)
}

/// `value` dollars with every figure it has: `$151.2375`. For the price of an
/// order, which is what was typed.
#[must_use]
pub fn dollars_exact(value: Decimal) -> String {
    grouped(value, value.abs())
}

/// `shown` dollars with the sign of `value`, and two places at least.
fn grouped(value: Decimal, shown: Decimal) -> String {
    let shown = shown.normalize();
    let shown = if shown.scale() < 2 {
        format!("{shown:.2}")
    } else {
        shown.to_string()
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
            "mark":"100000","price_step":"0.5","last":"100010","change_percent":"-1.2","high":null,"low":null,
            "turnover":"123456789.5","open_interest":null,"initial_pct":"1","maintenance_pct":"0.5",
            "margin_grows_above":"200000","funding_pct":"0.01","funding_every":28800,
            "next_funding":"2026-12-31T05:30:00+05:30"}"#,
        )
        .expect("contract")
    }

    #[test]
    fn an_order_is_worked_out_before_it_is_placed() {
        let plan = bitcoin().plan(20, 10, None).expect("plan");
        assert_eq!(plan.worth, d("170000"));
        assert_eq!(plan.margin, d("17000"));
        assert_eq!(plan.ends_long, Some(d("90500")));
        assert_eq!(plan.ends_short, Some(d("109500")));
        // 0.05% each way, and GST of 18% on it.
        assert_eq!(plan.fees, d("200.6"));
        // 0.118% either way, a little more on the dearer closing order.
        let mark = bitcoin().mark;
        let part = |price: Option<Decimal>| (price.expect("even") - mark) / mark;
        let (long, short) = (part(plan.even_long), part(plan.even_short));
        assert!(long > d("0.00118") && long < d("0.0012"), "{long}");
        assert!(short < d("-0.00117") && short > d("-0.0012"), "{short}");
        assert_eq!(plan.funding, Some(d("17")));
        assert_eq!(bitcoin().fundings_a_day(), d("3"));
        assert_eq!(bitcoin().away(d("90500")), Some(d("9.5")));
        assert!(!bitcoin().needs_more(plan.worth));
        assert!(bitcoin().needs_more(d("17000001")));
    }

    #[test]
    fn an_order_at_a_price_is_worked_out_at_that_price() {
        let plan = bitcoin().plan(20, 10, Some(d("90000"))).expect("plan");
        assert_eq!((plan.worth, plan.margin), (d("153000"), d("15300")));
        assert_eq!(plan.ends_long, Some(d("81450")));
    }

    #[test]
    fn an_order_price_keeps_to_the_step_and_never_past_what_was_typed() {
        let coin = bitcoin();
        assert_eq!(coin.on_step(Side::Buy, d("90000.7")), d("90000.5"));
        assert_eq!(coin.on_step(Side::Sell, d("90000.7")), d("90001"));
        assert_eq!(coin.on_step(Side::Buy, d("0.2")), d("0.5"));
        let mut small = bitcoin();
        (small.coins, small.price_step) = (d("0.07"), Some(d("0.0000001")));
        let price = d("0.0123457");
        let worth = rupees(price, small.coins).expect("worth");
        assert_eq!(small.order_price(worth), Some(price));
        small.price_step = None;
        assert_eq!(small.on_step(Side::Buy, price), price);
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
        assert_eq!(dollars_exact(d("1151.23750")), "$1,151.2375");
        assert_eq!(dollars_exact(d("99000.5")), "$99,000.50");
        assert_eq!(dollars_exact(d("0.0123457")), "$0.0123457");
        assert_eq!(dollars(d("-3.5")), "-$3.50");
        assert_eq!(dollars_short(d("1234567890")), "$1.2B");
        assert_eq!(dollars_short(d("345000000")), "$345M");
        assert_eq!(dollars_short(d("999")), "$999");
    }
}
