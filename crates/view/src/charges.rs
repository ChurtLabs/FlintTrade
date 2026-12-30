//! What an order costs before it is sent, and the brokerage of an account,
//! as the engine says it.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use serde::{Deserialize, Serialize};

/// The account that stands for Practice.
pub const PRACTICE: &str = "practice";
/// The most orders one question holds.
pub const MOST_LEGS: usize = 50;

/// What [`crate::engine::route::CHARGES_ESTIMATE`] is asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChargeQuestion {
    /// [`PRACTICE`], or an account's selector such as `upstox:main`.
    pub account: String,
    /// The orders, at most [`MOST_LEGS`].
    pub legs: Vec<ChargeLeg>,
}

/// One order that is not sent yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChargeLeg {
    /// FlintTrade's name of the contract.
    pub symbol: String,
    /// Its exchange code.
    pub exchange: String,
    /// The product code.
    pub product: String,
    /// Buy or sell.
    pub side: Side,
    /// Units, not lots.
    pub quantity: u64,
    /// The price a unit: the limit, or the last price for a market order.
    pub price: Decimal,
    /// Units in a lot, where it is known. A brokerage by the lot needs it.
    pub lot_size: Option<u64>,
}

/// The answer, one row for each order asked, in order.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChargeAnswer {
    /// Each order.
    pub legs: Vec<LegCharges>,
    /// All of them together; `None` when one could not be estimated.
    pub total: Option<Decimal>,
}

/// One order's estimate, or why there is none.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LegCharges {
    /// The estimate.
    pub estimate: Option<ChargeEstimate>,
    /// Why there is none, ready to show.
    pub reason: Option<String>,
}

/// What one order costs if it fills whole at its price.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChargeEstimate {
    /// Each charge that is taken.
    pub charges: Vec<Charge>,
    /// Their sum.
    pub total: Decimal,
    /// Whose brokerage it is; `None` when it is not known.
    pub brokerage_from: Option<BrokerageFrom>,
    /// What the total leaves out.
    pub left_out: Vec<LeftOutCharge>,
    /// The price at which closing the order gives back what both orders
    /// cost, to the paisa and not to the contract's price step. `None` for a
    /// sale of shares held, for an unknown brokerage, and where no price is
    /// low enough.
    pub break_even: Option<Decimal>,
    /// What the break-even price leaves out.
    pub break_even_left_out: Vec<LeftOutCharge>,
}

/// One charge.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Charge {
    /// Its key.
    pub code: String,
    /// Its name, ready to show.
    pub name: String,
    /// Rupees.
    pub amount: Decimal,
}

/// A charge an estimate leaves out.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LeftOutCharge {
    /// Its key.
    pub code: String,
    /// Why, ready to show.
    pub message: String,
}

/// Whose brokerage an estimate uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrokerageFrom {
    /// The user's own.
    Own,
    /// The broker's published one.
    Broker,
    /// Practice, which takes none.
    Practice,
}

/// The brokerage in use at one account
/// ([`crate::engine::route::CHARGES_ACCOUNT`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AccountBrokerage {
    /// Its selector.
    pub account: String,
    /// The broker's name.
    pub broker: String,
    /// Each kind of trade.
    pub segments: Vec<SegmentBrokerage>,
}

/// The brokerage on one kind of trade.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SegmentBrokerage {
    /// Its key, for a change.
    pub segment: String,
    /// Its name, ready to show.
    pub name: String,
    /// Which of the two is in use.
    pub in_use: BrokerageInUse,
    /// The user's own.
    pub own: Option<BrokeragePrice>,
    /// The broker's; `None` when it does not publish one.
    pub broker: Option<PublishedBrokerage>,
}

/// Which brokerage an account's estimates use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrokerageInUse {
    /// The user's own.
    Own,
    /// The broker's published one.
    Broker,
    /// Neither is known.
    Unknown,
}

/// A price for one order: the lower of `flat` and `pct`, never under
/// `minimum`, plus `per_lot` for each lot.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BrokeragePrice {
    /// Rupees an order.
    pub flat: Option<Decimal>,
    /// A percentage of the order's value.
    pub pct: Option<Decimal>,
    /// The least charged.
    pub minimum: Option<Decimal>,
    /// Rupees a lot.
    pub per_lot: Option<Decimal>,
}

/// A price a broker publishes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PublishedBrokerage {
    /// The price.
    #[serde(flatten)]
    pub price: BrokeragePrice,
    /// The page it is from.
    pub source: String,
    /// The day the page was read.
    pub read_on: String,
    /// What the user should know about it, or empty.
    pub note: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the engine's own tests see it.
    #[test]
    fn an_estimate_reads_with_and_without_an_answer() {
        let answer: ChargeAnswer = serde_json::from_str(
            r#"{"legs":[{"estimate":{"charges":[{"code":"gst","name":"GST","amount":"3.61"}],
            "total":"26.10","brokerage_from":"own","left_out":[],"break_even":"100.98",
            "break_even_left_out":[{"code":"demat_sale","message":"Left out."}]},"reason":null},
            {"estimate":null,"reason":"FlintTrade has no charges for DELTA yet."}],"total":null}"#,
        )
        .expect("reads");
        let first = answer.legs[0].estimate.as_ref().expect("estimate");
        assert_eq!(first.brokerage_from, Some(BrokerageFrom::Own));
        assert_eq!(first.break_even, Some(Decimal::new(10_098, 2)));
        assert!(answer.legs[1].estimate.is_none() && answer.total.is_none());
    }

    #[test]
    fn an_accounts_brokerage_reads() {
        let read: AccountBrokerage = serde_json::from_str(
            r#"{"account":"upstox:main","broker":"Upstox","segments":[{"segment":"equity_options",
            "name":"Index and stock options","in_use":"own",
            "own":{"flat":"10","pct":null,"minimum":null,"per_lot":null},
            "broker":{"flat":"20","pct":null,"minimum":null,"per_lot":null,
            "source":"https://upstox.com/","read_on":"2026-12-29","note":""}}]}"#,
        )
        .expect("reads");
        let row = &read.segments[0];
        assert_eq!(row.in_use, BrokerageInUse::Own);
        let published = row.broker.as_ref().expect("published");
        assert_eq!(published.price.flat, Some(Decimal::from(20)));
    }
}
