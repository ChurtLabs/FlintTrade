//! Delta Exchange India's options, as the Crypto widget shows them: the
//! prices of one coin's that expire on one day, and what an order in one
//! would block, cost and risk.
//!
//! The prices are the engine's answer
//! ([`crate::engine::route::PRICE_CRYPTO_OPTIONS`]). What a contract blocks
//! and when it is liquidated are worked out by the code the Practice account
//! uses ([`flinttrade_core::practice::crypto_options`]).

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::OptionKind;
use flinttrade_core::options::black76::Black76;
use flinttrade_core::options::rate::RiskFreeRate;
use flinttrade_core::orders::delta::{DeltaOrder, delta_cost};
use flinttrade_core::practice::crypto::rupees;
use flinttrade_core::practice::crypto_options::{CoinOption, OptionName};
use rust_decimal::prelude::ToPrimitive;
use serde::Deserialize;

use crate::crypto::{LEVERAGES, a_coin, on_step, order_price};
use crate::en_in;
use crate::engine::ListedDay;
use crate::words::crypto_options as w;

/// The year an option's volatility is counted in, in seconds: coins trade
/// every day of it.
const YEAR: f64 = 365.0 * 86_400.0;

/// The engine's answer, inside an [`Answer`](crate::engine::Answer).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OptionTable {
    /// When the prices were read.
    pub as_of: IstDateTime,
    /// The coins that have options, bitcoin and ether first.
    pub coins: Vec<String>,
    /// The coin these are on; `None` when it has none.
    pub coin: Option<String>,
    /// The days its options expire, the nearest first.
    pub expiries: Vec<ListedDay>,
    /// The day these do.
    pub expiry: Option<ListedDay>,
    /// When these settle.
    pub settles_at: Option<IstDateTime>,
    /// The coin's own price, in dollars.
    pub index: Option<Decimal>,
    /// The options that have a price, by strike.
    pub contracts: Vec<OptionRow>,
}

/// One option. Prices are in dollars a coin.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OptionRow {
    /// `C-BTC-90000-310127`.
    pub symbol: String,
    /// Whether it is a call.
    pub call: bool,
    /// The strike.
    pub strike: Decimal,
    /// The coins in one contract.
    pub coins: Decimal,
    /// The mark price.
    pub mark: Decimal,
    /// The best price someone buys at.
    pub bid: Option<Decimal>,
    /// The best price someone sells at.
    pub ask: Option<Decimal>,
    /// The step its prices move in.
    pub price_step: Option<Decimal>,
    /// The least margin to sell with, percent of what the coins are worth.
    pub initial_pct: Decimal,
    /// The margin below which a seller is liquidated, in the same percent.
    pub maintenance_pct: Decimal,
    /// What its price moves for a dollar's move of the coin.
    pub delta: Option<Decimal>,
    /// What was traded in 24 hours, in dollars.
    pub turnover: Option<Decimal>,
    /// What is held open, in dollars.
    pub open_interest: Option<Decimal>,
}

/// The call and the put at one strike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Strike<'a> {
    /// In dollars.
    pub strike: Decimal,
    /// The call, when it has a price.
    pub call: Option<&'a OptionRow>,
    /// The put.
    pub put: Option<&'a OptionRow>,
}

/// What an order would come to on one side, in rupees but for the two dollar
/// prices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// What is paid for the options, or taken in for them.
    pub premium: Decimal,
    /// What is blocked.
    pub blocks: Decimal,
    /// The coin's price at expiry from which it makes money, before fees.
    pub even: Decimal,
    /// The option's own price that liquidates what is sold, while the coin
    /// stays where it is; `None` for what is bought.
    pub ends_at: Option<Decimal>,
    /// The exchange's fee to open it, GST included.
    pub fee: Decimal,
    /// The option's own price, in dollars, at which closing it gives back
    /// both fees while the coin stays where it is; `None` when none does.
    pub even_closed: Option<Decimal>,
}

impl OptionTable {
    /// The strikes, lowest first.
    #[must_use]
    pub fn strikes(&self) -> Vec<Strike<'_>> {
        let mut found: Vec<Strike<'_>> = Vec::new();
        for row in &self.contracts {
            if found.last().is_none_or(|last| last.strike != row.strike) {
                found.push(Strike {
                    strike: row.strike,
                    call: None,
                    put: None,
                });
            }
            if let Some(last) = found.last_mut() {
                *(if row.call {
                    &mut last.call
                } else {
                    &mut last.put
                }) = Some(row);
            }
        }
        found
    }

    /// Where among `strikes` the one nearest to the coin's price is.
    #[must_use]
    pub fn at_the_money(&self, strikes: &[Strike<'_>]) -> Option<usize> {
        let index = self.index?;
        let away = |at: &usize| strikes.get(*at).map(|one| (one.strike - index).abs());
        (0..strikes.len()).min_by_key(away)
    }

    /// The option `symbol`.
    #[must_use]
    pub fn find(&self, symbol: &str) -> Option<&OptionRow> {
        self.contracts.iter().find(|one| one.symbol == symbol)
    }

    /// The price of the coin for the day these expire, which a call and a put
    /// at one strike give between them; the coin's price now where no strike
    /// has both.
    #[must_use]
    pub fn forward(&self) -> Option<Decimal> {
        let index = self.index?;
        let strikes = self.strikes();
        let both = strikes.iter().filter_map(|one| {
            let gap = one.call?.mark - one.put?.mark;
            Some(((one.strike - index).abs(), one.strike + gap))
        });
        let nearest = both.min_by_key(|(away, _)| *away);
        Some(nearest.map_or(index, |(_, forward)| forward)).filter(|price| *price > Decimal::ZERO)
    }

    /// The volatility `row`'s mark price stands for, in percent a year, with
    /// the coin at `forward` on the day; `None` when no volatility gives it.
    #[must_use]
    pub fn volatility(&self, row: &OptionRow, forward: Decimal) -> Option<f64> {
        let left = self.settles_at?.unix_millis() - self.as_of.unix_millis();
        // Dollars are not lent at interest here: the forward has it all.
        let none = RiskFreeRate::new(0.0, self.as_of.date()).ok()?;
        #[allow(clippy::cast_precision_loss)]
        let years = left as f64 / 1_000.0 / YEAR;
        let kind = if row.call {
            OptionKind::Call
        } else {
            OptionKind::Put
        };
        let option = Black76::new(kind, forward.to_f64()?, row.strike.to_f64()?, years, none);
        let found = option.ok()?.implied_volatility(row.mark.to_f64()?).ok()?;
        Some(found * 100.0)
    }
}

impl OptionRow {
    /// The option as the Practice account sees it, with the coin at `index`.
    #[must_use]
    pub fn terms(&self, index: Decimal) -> CoinOption {
        CoinOption {
            symbol: self.symbol.clone(),
            coins: self.coins,
            mark: self.mark,
            index,
            bid: self.bid,
            ask: self.ask,
            price_step: self.price_step,
            initial_pct: self.initial_pct,
            maintenance_pct: self.maintenance_pct,
        }
    }

    /// The leverages that can be chosen to sell it.
    pub fn leverages(&self) -> impl Iterator<Item = u32> + use<> {
        let most = self.terms(self.mark).most_leverage();
        LEVERAGES.into_iter().filter(move |times| *times <= most)
    }

    /// The price a market order on `side` meets; `None` while nobody is on
    /// the other side.
    #[must_use]
    pub const fn quoted(&self, side: Side) -> Option<Decimal> {
        match side {
            Side::Buy => self.ask,
            Side::Sell => self.bid,
        }
    }

    /// As [`crate::crypto::Contract::on_step`].
    #[must_use]
    pub fn on_step(&self, side: Side, price: Decimal) -> Decimal {
        on_step(self.price_step, side, price)
    }

    /// As [`crate::crypto::Contract::order_price`].
    #[must_use]
    pub fn order_price(&self, rupees: Decimal) -> Option<Decimal> {
        order_price(self.price_step, self.coins, rupees)
    }

    /// `rupees` a contract as dollars a coin.
    #[must_use]
    pub fn dollars(&self, rupees: Decimal) -> Option<Decimal> {
        a_coin(rupees, self.coins)
    }

    /// What `contracts` of it come to on `side` at `price` dollars a coin,
    /// sold at `leverage` times, with the coin at `index`.
    #[must_use]
    pub fn plan(
        &self,
        side: Side,
        contracts: u32,
        leverage: u32,
        price: Decimal,
        index: Decimal,
    ) -> Option<Plan> {
        let count = Decimal::from(contracts);
        let of = self.terms(index);
        let each = rupees(price, self.coins)?;
        let blocked = of.margin(side, each, leverage)?;
        let premium = each.checked_mul(count)?;
        let cost = delta_cost(&DeltaOrder {
            side,
            contracts: contracts.into(),
            price: each,
            coins_worth: Some(of.coins_worth()?),
        })
        .ok()?;
        let ends = match side {
            Side::Buy => None,
            Side::Sell => Some(self.dollars(of.liquidated_at(each, blocked)?)?),
        };
        Some(Plan {
            premium,
            blocks: blocked.checked_mul(count)?,
            even: if self.call {
                self.strike + price
            } else {
                self.strike - price
            },
            ends_at: ends,
            fee: cost.total,
            even_closed: cost.break_even.and_then(|price| self.dollars(price)),
        })
    }
}

/// An option's symbol in words, `BTC 90,000 call, 31 Jan`; any other as it is.
#[must_use]
pub fn title(symbol: &str) -> String {
    OptionName::read(symbol).map_or_else(
        || symbol.to_owned(),
        |name| {
            w::named(
                &name.coin,
                &strike(name.strike),
                name.call,
                &en_in::day_month(name.expiry),
            )
        },
    )
}

/// A strike, grouped in thousands: `90,000`, `0.55`.
#[must_use]
pub fn strike(price: Decimal) -> String {
    let shown = crate::crypto::dollars_exact(price);
    let shown = shown.trim_start_matches('$');
    shown.strip_suffix(".00").unwrap_or(shown).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("number")
    }

    fn table() -> OptionTable {
        let row = |symbol: &str, call: bool, strike: &str, mark: &str| {
            serde_json::json!({
                "symbol": symbol, "call": call, "strike": strike, "coins": "0.001",
                "mark": mark, "bid": "990", "ask": null, "price_step": "0.1",
                "initial_pct": "5", "maintenance_pct": "2.5", "delta": "0.5",
                "turnover": null, "open_interest": null,
            })
        };
        serde_json::from_value(serde_json::json!({
            "as_of": "2026-12-31T17:30:00+05:30", "rupees_per_dollar": "85",
            "coins": ["BTC", "ETH"], "coin": "BTC",
            "expiries": ["2027-01-31"], "expiry": "2027-01-31",
            "settles_at": "2027-01-31T17:30:00+05:30", "index": "90000",
            "contracts": [
                row("C-BTC-88000-310127", true, "88000", "6500"),
                row("C-BTC-90000-310127", true, "90000", "5400"),
                row("P-BTC-90000-310127", false, "90000", "4900"),
            ],
        }))
        .expect("table")
    }

    #[test]
    fn a_call_and_a_put_share_their_strike() {
        let table = table();
        let strikes = table.strikes();
        assert_eq!(strikes.len(), 2);
        assert!(strikes[0].put.is_none() && strikes[1].put.is_some());
        assert_eq!(table.at_the_money(&strikes), Some(1));
    }

    #[test]
    fn a_price_is_read_as_a_volatility() {
        let table = table();
        let forward = table.forward().expect("forward");
        assert_eq!(forward, d("90500"));
        let [call, put] = ["C-BTC-90000-310127", "P-BTC-90000-310127"]
            .map(|symbol| table.volatility(table.find(symbol)?, forward));
        let (call, put) = (call.expect("call"), put.expect("put"));
        assert!((call - put).abs() < 1e-6, "{call} {put}");
        assert!((45.0..52.0).contains(&call), "{call}");
        let mut under = table.contracts[0].clone();
        under.mark = d("2000");
        assert_eq!(table.volatility(&under, forward), None);
    }

    #[test]
    fn an_order_is_worked_out_on_either_side() {
        let table = table();
        let row = table.find("C-BTC-90000-310127").expect("row");
        let buy = row.plan(Side::Buy, 10, 10, d("5400"), d("90000"));
        let buy = buy.expect("plan");
        assert_eq!((buy.premium, buy.blocks), (d("4590"), d("4590")));
        assert_eq!((buy.even, buy.ends_at), (d("95400"), None));
        assert_eq!(buy.fee, d("27.08"));
        // ₹2.71 a contract each way, $31.86 a coin.
        let closed = buy.even_closed.expect("price");
        assert!((closed - d("5463.72")).abs() < d("0.02"), "{closed}");
        let sell = row.plan(Side::Sell, 10, 10, d("5400"), d("90000"));
        let sell = sell.expect("plan");
        assert_eq!((sell.premium, sell.blocks), (d("4590"), d("7650")));
        // $9,000 blocked a coin, of which $2,250 has to stay.
        assert_eq!(sell.ends_at, Some(d("12150")));
        assert_eq!(row.leverages().last(), Some(10));
        assert_eq!(row.quoted(Side::Buy), None);
    }

    #[test]
    fn a_symbol_reads_as_words() {
        assert_eq!(title("C-BTC-90000-310127"), "BTC 90,000 call, 31 Jan");
        assert_eq!(title("P-XRP-0.55-010227"), "XRP 0.55 put, 1 Feb");
        assert_eq!(title("BTCUSD"), "BTCUSD");
    }
}
