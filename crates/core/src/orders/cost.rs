//! What an order costs and where it breaks even, before it is sent.
//!
//! [`super::brokerage::estimate`] with what a broker takes for selling a
//! share out of the demat account, and the price at which closing the order
//! again gives back what both orders cost. What is not known is named in
//! [`Cost::left_out`], never counted as zero in silence.

use time::Date;

use super::OrderError;
use super::brokerage::{Channel, Estimate, Extra, Fee, estimate, extra_charge};
use super::charges::{ChargeBreakdown, Segment, classify_fill};
use crate::Decimal;
use crate::codes::{Product, Side};

crate::codes::codes! {
    /// A cost an estimate leaves out, because nobody publishes it or it
    /// depends on what happens later.
    LeftOut, "cost left out" {
        /// The broker does not publish its brokerage for this.
        Brokerage => "brokerage",
        /// The broker does not publish what it takes for selling a share out
        /// of the demat account.
        DematSale => "demat_sale",
        /// Interest on shares bought with the broker's money, by the day.
        MtfInterest => "mtf_interest",
    }
}

/// One order, filled whole at [`Self::price`].
#[derive(Debug, Clone, Copy)]
pub struct Leg<'a> {
    /// FlintTrade's name of the contract.
    pub symbol: &'a str,
    /// Its exchange code.
    pub exchange: &'a str,
    /// The product code.
    pub product: &'a str,
    /// Buy or sell.
    pub side: Side,
    /// Units, not lots.
    pub quantity: u64,
    /// The price a unit.
    pub price: Decimal,
    /// Units in one lot.
    pub lot_size: u64,
}

/// Who charges for it.
#[derive(Debug, Clone, Copy)]
pub enum Charger<'a> {
    /// Practice, which takes the state's and exchange's charges alone.
    Practice,
    /// A broker by its key, with the user's own price if they set one.
    Broker(&'a str, Option<Fee>),
}

/// What one order costs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cost {
    /// The state's, exchange's and broker's charges.
    pub charges: ChargeBreakdown,
    /// For selling shares out of the demat account, with GST; `None` when it
    /// is not taken, or not known.
    pub demat_sale: Option<Decimal>,
    /// All of the above that is known.
    pub total: Decimal,
    /// What [`Self::total`] leaves out.
    pub left_out: Vec<LeftOut>,
    /// The price, to the paisa, at which closing the order gives back what
    /// it and the closing order cost. `None` for a sale of shares held, when
    /// the brokerage is not known, and when even a price of zero is not
    /// enough.
    pub break_even: Option<Decimal>,
    /// What [`Self::break_even`] leaves out.
    pub break_even_left_out: Vec<LeftOut>,
}

/// What `leg` costs on `on`.
///
/// # Errors
///
/// As [`estimate`], and [`OrderError::Overflow`].
pub fn cost(leg: &Leg<'_>, charger: Charger<'_>, on: Date) -> Result<Cost, OrderError> {
    let entry = one(leg, charger, on)?;
    let (_, segment) = classify_fill(leg.symbol, leg.exchange, leg.product)?;
    let sells_held = delivered(segment) && leg.side == Side::Sell;
    let mut break_even = None;
    let mut break_even_left_out = Vec::new();
    if !sells_held && !entry.left_out.contains(&LeftOut::Brokerage) {
        let exit = one(&closing(leg, leg.price), charger, on)?;
        break_even_left_out.clone_from(&entry.left_out);
        for left in exit.left_out {
            if !break_even_left_out.contains(&left) {
                break_even_left_out.push(left);
            }
        }
        break_even = search(leg, charger, on, entry.total)?;
    }
    Ok(Cost {
        charges: entry.charges,
        demat_sale: entry.demat_sale,
        total: entry.total,
        left_out: entry.left_out,
        break_even,
        break_even_left_out,
    })
}

struct One {
    charges: ChargeBreakdown,
    demat_sale: Option<Decimal>,
    total: Decimal,
    left_out: Vec<LeftOut>,
}

fn one(leg: &Leg<'_>, charger: Charger<'_>, on: Date) -> Result<One, OrderError> {
    let (broker, own) = match charger {
        Charger::Practice => ("", Some(Fee::flat(Decimal::ZERO))),
        Charger::Broker(broker, own) => (broker, own),
    };
    let Estimate {
        charges,
        brokerage_known,
        ..
    } = estimate(
        leg.symbol,
        leg.exchange,
        leg.product,
        leg.side,
        leg.quantity,
        leg.price,
        leg.lot_size,
        broker,
        None,
        own,
        Channel::Api,
        on,
    )?;
    let mut left_out = Vec::new();
    if !brokerage_known {
        left_out.push(LeftOut::Brokerage);
    }
    let mut demat_sale = None;
    let real = matches!(charger, Charger::Broker(..));
    let (_, segment) = classify_fill(leg.symbol, leg.exchange, leg.product)?;
    if real && delivered(segment) {
        if leg.side == Side::Sell {
            demat_sale = extra_charge(broker, None, Extra::DematSale, on)?;
            if demat_sale.is_none() {
                left_out.push(LeftOut::DematSale);
            }
        }
        if leg.product.trim().eq_ignore_ascii_case(Product::Mtf.code()) {
            left_out.push(LeftOut::MtfInterest);
        }
    }
    let total = charges
        .total
        .checked_add(demat_sale.unwrap_or(Decimal::ZERO))
        .ok_or(OrderError::Overflow)?;
    Ok(One {
        charges,
        demat_sale,
        total,
        left_out,
    })
}

const fn delivered(segment: Segment) -> bool {
    matches!(
        segment,
        Segment::EquityDelivery | Segment::EquityFundDelivery | Segment::OtherFundDelivery
    )
}

const fn closing<'a>(leg: &Leg<'a>, price: Decimal) -> Leg<'a> {
    Leg {
        side: match leg.side {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        },
        price,
        ..*leg
    }
}

/// The nearest price to the order's own that covers `entry` and what the
/// closing order costs at that price.
fn search(
    leg: &Leg<'_>,
    charger: Charger<'_>,
    on: Date,
    entry: Decimal,
) -> Result<Option<Decimal>, OrderError> {
    let over = || OrderError::Overflow;
    let units = Decimal::from(leg.quantity);
    let away = |by: Decimal| match leg.side {
        Side::Buy => leg.price.checked_add(by),
        Side::Sell => leg.price.checked_sub(by),
    };
    // Currency trades in quarters of a paisa.
    let step = Decimal::new(1, if leg.exchange.trim() == "CDS" { 4 } else { 2 });
    // How far the price must move grows with the closing order's own
    // charges, a small part of its value, so this settles in a few rounds.
    let mut by = Decimal::ZERO;
    for _ in 0..64 {
        let price = away(by).ok_or_else(over)?;
        if price < Decimal::ZERO {
            return Ok(None);
        }
        let exit = one(&closing(leg, price), charger, on)?.total;
        let needed = entry
            .checked_add(exit)
            .and_then(|both| both.checked_div(units))
            .ok_or_else(over)?;
        if needed <= by {
            return Ok(Some(price));
        }
        // Whole steps from the order's price, so it always moves on.
        by = needed.checked_div(step).ok_or_else(over)?.ceil() * step;
    }
    Err(OrderError::Overflow)
}
