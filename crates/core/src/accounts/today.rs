//! What an account's books add up to, for the checks on an order.
//!
//! A broker's own total for the day is never used: the day's profit or loss
//! is worked out from the fills, what is held, and the last and previous
//! closing prices, as the Python's `compute_local_daily_pnl` does. Anything
//! that does not add up is a [`Fault`], never a zero.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use time::macros::time;
use time::{Date, Time};

use super::book::{Holding, OrderRow, Position, Trade};
use crate::brokers::OrderStatus;
use crate::codes::{Exchange, OptionKind, Product, Side};
use crate::ist::IstDateTime;
use crate::options::black76::Black76;
use crate::options::expiry::years_to_expiry;
use crate::options::implied::NoIv;
use crate::options::{Greeks, RiskFreeRate};

/// An instrument's prices now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Price {
    /// The last traded price.
    pub last: Decimal,
    /// The previous session's close.
    pub previous_close: Option<Decimal>,
}

/// One unit's Greeks, as the broker gives them or as [`greek`] works them
/// out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Greek {
    /// Delta.
    pub delta: f64,
    /// Vega.
    pub vega: f64,
}

/// Why the books do not add up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// Holdings, positions and fills of one share disagree.
    Delivery,
    /// An instrument has no price, or none above zero.
    Price,
    /// An instrument carried in has no previous close.
    PreviousClose,
    /// What a one-rupee move is worth on it is not proven.
    Multiplier,
    /// A figure is out of range.
    Range,
}

impl Fault {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Delivery => "delivery_disagrees",
            Self::Price => "price_missing",
            Self::PreviousClose => "previous_close_missing",
            Self::Multiplier => "multiplier_unproven",
            Self::Range => "out_of_range",
        }
    }
}

/// What the account holds, and held as the day began, in one instrument and
/// product. Delivery holdings are [`Product::Cnc`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Net {
    /// The broker's key for the instrument.
    pub instrument: String,
    /// The broker's trading symbol.
    pub symbol: String,
    /// The exchange.
    pub exchange: Exchange,
    /// The product.
    pub product: Product,
    /// Net units now: negative when short.
    pub now: Decimal,
    /// Net units as the day began: what is held now, less the day's fills.
    pub opening: Decimal,
    /// The average price of [`Self::opening`]; `None` when it is not known,
    /// as when the position has also traded today.
    pub opening_average: Option<Decimal>,
    /// What the day's fills cost, sales taken off.
    paid: Decimal,
    multiplier: Option<Decimal>,
}

/// One instrument's rows, being added up.
#[derive(Default)]
struct Sum<'a> {
    symbol: &'a str,
    exchange: Option<Exchange>,
    held: Decimal,
    held_average: Option<Decimal>,
    holds: bool,
    position: Decimal,
    position_average: Option<Decimal>,
    overnight: Decimal,
    positions: usize,
    filled: Decimal,
    trades: usize,
    paid: Decimal,
    multiplier: Option<Decimal>,
}

fn add(total: &mut Decimal, more: Decimal) -> Result<(), Fault> {
    *total = total.checked_add(more).ok_or(Fault::Range)?;
    Ok(())
}

/// A fill's or an order's units with their sign.
fn signed(side: Side, units: Decimal) -> Decimal {
    match side {
        Side::Buy => units,
        Side::Sell => -units,
    }
}

impl Sum<'_> {
    /// Checks that a delivery row's holdings, position and fills tell one
    /// story: a delivery position is only what was traded today, and the
    /// holdings do not have it yet.
    fn delivery_agrees(&self) -> bool {
        self.positions == 0 || (self.overnight.is_zero() && self.position == self.filled)
    }

    /// Takes what one row says a unit is worth: a position and its fills
    /// cannot say different things.
    fn worth(&mut self, multiplier: Option<Decimal>) -> Result<(), Fault> {
        let said = self.multiplier.or(multiplier);
        if multiplier.is_some() && multiplier != said {
            return Err(Fault::Multiplier);
        }
        self.multiplier = said;
        Ok(())
    }

    fn net(self, instrument: &str, product: Product) -> Result<Net, Fault> {
        let exchange = self.exchange.ok_or(Fault::Range)?;
        if product == Product::Cnc
            && matches!(exchange, Exchange::Nse | Exchange::Bse)
            && !self.delivery_agrees()
        {
            return Err(Fault::Delivery);
        }
        let now = self.held.checked_add(self.position).ok_or(Fault::Range)?;
        let opening = now.checked_sub(self.filled).ok_or(Fault::Range)?;
        let opening_average = if self.holds {
            self.held_average
        } else if self.trades == 0 && self.positions == 1 {
            self.position_average
        } else {
            None
        };
        Ok(Net {
            instrument: instrument.to_owned(),
            symbol: self.symbol.to_owned(),
            exchange,
            product,
            now,
            opening,
            opening_average: opening_average.filter(|average| *average > Decimal::ZERO),
            paid: self.paid,
            multiplier: self.multiplier,
        })
    }
}

/// Adds up the books, one [`Net`] for each instrument and product in them,
/// closed ones included.
///
/// # Errors
///
/// The first [`Fault`].
pub fn nets(
    positions: &[Position],
    holdings: &[Holding],
    trades: &[Trade],
) -> Result<Vec<Net>, Fault> {
    let mut sums: BTreeMap<(&str, &str), (Product, Sum<'_>)> = BTreeMap::new();
    for row in positions {
        let (_, sum) = sums
            .entry((&row.instrument, row.product.code()))
            .or_insert_with(|| (row.product, Sum::default()));
        sum.symbol = &row.symbol;
        sum.exchange = Some(row.exchange);
        add(&mut sum.position, row.quantity)?;
        add(&mut sum.overnight, row.overnight.unwrap_or_default())?;
        sum.position_average = row.average_price;
        sum.worth(row.multiplier)?;
        sum.positions += 1;
    }
    for row in holdings {
        let (_, sum) = sums
            .entry((&row.instrument, Product::Cnc.code()))
            .or_insert_with(|| (Product::Cnc, Sum::default()));
        if sum.holds || row.quantity < Decimal::ZERO {
            return Err(Fault::Delivery);
        }
        sum.symbol = &row.symbol;
        sum.exchange = Some(row.exchange);
        sum.held = row.quantity;
        sum.held_average = row.average_price;
        sum.holds = true;
    }
    for row in trades {
        if row.quantity <= Decimal::ZERO || row.price <= Decimal::ZERO {
            return Err(Fault::Range);
        }
        let (_, sum) = sums
            .entry((&row.instrument, row.product.code()))
            .or_insert_with(|| (row.product, Sum::default()));
        if sum.exchange.is_none() {
            sum.symbol = &row.symbol;
            sum.exchange = Some(row.exchange);
        }
        sum.worth(row.multiplier)?;
        let units = signed(row.side, row.quantity);
        add(&mut sum.filled, units)?;
        add(
            &mut sum.paid,
            units.checked_mul(row.price).ok_or(Fault::Range)?,
        )?;
        sum.trades += 1;
    }
    sums.into_iter()
        .map(|((instrument, _), (product, sum))| sum.net(instrument, product))
        .collect()
}

/// The instruments the day's profit or loss needs a [`Price`] for.
#[must_use]
pub fn priced(nets: &[Net]) -> BTreeSet<&str> {
    nets.iter()
        .filter(|net| !net.now.is_zero() || !net.opening.is_zero())
        .map(|net| net.instrument.as_str())
        .collect()
}

/// What a move of one in the price is worth on one unit.
fn factor(net: &Net) -> Result<Decimal, Fault> {
    let one = net.multiplier.unwrap_or(Decimal::ONE);
    match net.exchange {
        // A contract is a part of a coin or many of one, so the broker has to
        // have said which.
        Exchange::Crypto => net
            .multiplier
            .filter(|worth| *worth > Decimal::ZERO)
            .ok_or(Fault::Multiplier),
        Exchange::Nse | Exchange::Bse | Exchange::Nfo | Exchange::Bfo if one == Decimal::ONE => {
            Ok(one)
        }
        // Lots or units, and a rate for a cross-currency pair: not proven.
        _ => Err(Fault::Multiplier),
    }
}

/// The day's profit or loss, booked and open together, before charges:
/// what is held at its last price, less what was carried in at the previous
/// close, less what the day's fills cost.
///
/// # Errors
///
/// The first [`Fault`].
pub fn profit(nets: &[Net], prices: &BTreeMap<String, Price>) -> Result<Decimal, Fault> {
    let above_zero = |price: Option<Decimal>| price.filter(|price| *price > Decimal::ZERO);
    let mut total = Decimal::ZERO;
    for net in nets {
        let price = prices.get(&net.instrument);
        let now = if net.now.is_zero() {
            Decimal::ZERO
        } else {
            let last = above_zero(price.map(|price| price.last)).ok_or(Fault::Price)?;
            net.now.checked_mul(last).ok_or(Fault::Range)?
        };
        let opening = if net.opening.is_zero() {
            Decimal::ZERO
        } else {
            let close = above_zero(price.and_then(|price| price.previous_close))
                .ok_or(Fault::PreviousClose)?;
            net.opening.checked_mul(close).ok_or(Fault::Range)?
        };
        let made = now
            .checked_sub(opening)
            .and_then(|made| made.checked_sub(net.paid))
            .and_then(|made| made.checked_mul(factor(net).ok()?))
            .ok_or(Fault::Range);
        factor(net)?;
        add(&mut total, made?)?;
    }
    Ok(total)
}

/// Whether an order may still fill. One whose status is not known may.
#[must_use]
pub fn is_working(order: &OrderRow) -> bool {
    !matches!(
        order.status,
        Some(
            OrderStatus::Complete
                | OrderStatus::Cancelled
                | OrderStatus::Closed
                | OrderStatus::DeliveryAwaited
                | OrderStatus::Expired
                | OrderStatus::Rejected
        )
    ) && order.filled < order.quantity
}

/// The units of `order` that may still fill, negative for a sale.
#[must_use]
pub fn working_units(order: &OrderRow) -> Decimal {
    signed(order.side, order.quantity.saturating_sub(order.filled))
}

/// When index and share options stop trading on their last day, in India.
pub const OPTIONS_CLOSE: Time = time!(15:30);

/// One option's Greeks from its own `last` price and its `underlying`'s, for
/// a broker that gives none; `None` when a price cannot be right.
///
/// The underlying's price stands for the forward, with no interest: over the
/// weeks these options live that moves delta by a few hundredths, and the
/// limits these go to are far coarser. An option with no worth beyond what it
/// is in the money by moves one for one.
#[must_use]
pub fn greek(
    kind: OptionKind,
    strike: Decimal,
    expiry: Date,
    now: IstDateTime,
    last: Decimal,
    underlying: Decimal,
) -> Option<Greek> {
    use rust_decimal::prelude::ToPrimitive as _;
    if last <= Decimal::ZERO {
        return None;
    }
    let years = years_to_expiry(now, IstDateTime::new(expiry, OPTIONS_CLOSE));
    let no_interest = RiskFreeRate::new(0.0, now.date()).ok()?;
    let (underlying, strike) = (underlying.to_f64()?, strike.to_f64()?);
    let option = Black76::new(kind, underlying, strike, years, no_interest).ok()?;
    let greeks = match option.implied_volatility(last.to_f64()?) {
        Ok(volatility) => option.greeks(volatility).ok()?,
        Err(NoIv::Expired | NoIv::BelowIntrinsic | NoIv::NoTimeValue) => {
            Greeks::settled(kind, underlying, strike)
        }
        Err(_) => return None,
    };
    Some(Greek {
        delta: greeks.delta,
        vega: greeks.vega,
    })
}

/// The options' net delta and vega: `held` now, any of `resting` filled
/// that makes each larger, and all of `added`. Each is an option's key and
/// its signed units. `None` when an option has no Greeks, or none that are
/// numbers.
#[must_use]
pub fn greeks(
    held: &[(&str, Decimal)],
    resting: &[(&str, Decimal)],
    added: &[(&str, Decimal)],
    each: &BTreeMap<String, Greek>,
) -> Option<(f64, f64)> {
    use rust_decimal::prelude::ToPrimitive as _;
    let of = |(key, units): &(&str, Decimal)| {
        let greek = each.get(*key)?;
        let units = units.to_f64()?;
        let (delta, vega) = (units * greek.delta, units * greek.vega);
        (delta.is_finite() && vega.is_finite()).then_some((delta, vega))
    };
    let mut sure = (0.0, 0.0);
    for option in held.iter().chain(added) {
        let (delta, vega) = of(option)?;
        sure = (sure.0 + delta, sure.1 + vega);
    }
    let (mut low, mut high) = (sure, sure);
    for option in resting {
        let (delta, vega) = of(option)?;
        low = (low.0 + delta.min(0.0), low.1 + vega.min(0.0));
        high = (high.0 + delta.max(0.0), high.1 + vega.max(0.0));
    }
    let larger = |low: f64, high: f64| if low.abs() > high.abs() { low } else { high };
    Some((larger(low.0, high.0), larger(low.1, high.1)))
}
