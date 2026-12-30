//! The Live LIMIT-with-guard rule: every Live order goes out as a limit order
//! that can't fill far past its reference price, AI orders included (the
//! owner's rule).
//!
//! The gateway has no such guard. Its order rules already refuse a market
//! order on an option (`options-market-order-not-sent`) and an NSE future
//! (`algo-market-orders-fo-rejected`) rather than turning it into a limit,
//! so this rule follows that design and refuses: a MARKET or SL-M order on
//! Live is refused whatever the instrument, never priced for the caller.
//! A LIMIT needs a positive price and a positive last price, and an SL a
//! positive price and trigger. The price may not be worse than its reference
//! by more than the guard: a buy above it, a sell below it. The better side
//! waits in the book and is let through. Practice orders never reach a broker
//! write, so the rule has nothing to say about them.

use std::str::FromStr;

use flinttrade_core::codes::{OrderType, Side};
use flinttrade_core::safety::order::{DEFAULT_PRICE_DEVIATION_PCT, worst_price};
use rust_decimal::Decimal;

/// How far past its reference price a Live limit may lie, as a percentage of
/// that price. Never narrower than L1's rupee floor, where prices are rupees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveBand {
    pct: Decimal,
    /// Whether L1's rupee floor applies.
    rupees: bool,
}

/// A band that is not above 0 % or is past 100 %.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadBand;

impl LiveBand {
    /// A guard `pct` percent past the reference price.
    ///
    /// # Errors
    ///
    /// [`BadBand`] unless `0 < pct <= 100`.
    pub fn new(pct: Decimal) -> Result<Self, BadBand> {
        if pct > Decimal::ZERO && pct <= Decimal::ONE_HUNDRED {
            Ok(Self { pct, rupees: true })
        } else {
            Err(BadBand)
        }
    }

    /// The safety system's L1 band (5 %), the default for Live orders.
    ///
    /// # Panics
    ///
    /// Never: L1's default is a fixed, valid percentage.
    #[must_use]
    pub fn l1_default() -> Self {
        let pct = Decimal::from_str(&DEFAULT_PRICE_DEVIATION_PCT.to_string())
            .ok()
            .and_then(|pct| Self::new(pct).ok());
        pct.unwrap_or(Self {
            pct: Decimal::from(5),
            rupees: true,
        })
    }

    /// The same band for a broker whose prices are not in rupees: the
    /// percentage alone, as two dollars is many times a cheap coin's price.
    #[must_use]
    pub const fn not_in_rupees(self) -> Self {
        Self {
            rupees: false,
            ..self
        }
    }

    /// The percentage.
    #[must_use]
    pub const fn pct(self) -> Decimal {
        self.pct
    }

    /// The worst price the guard allows on `side` of `reference`.
    #[must_use]
    pub fn worst(self, side: Side, reference: Decimal) -> Option<Decimal> {
        if self.rupees {
            return worst_price(side, reference, self.pct);
        }
        let width = reference
            .checked_mul(self.pct)?
            .checked_div(Decimal::ONE_HUNDRED)?;
        match side {
            Side::Buy => reference.checked_add(width),
            Side::Sell => reference.checked_sub(width),
        }
    }
}

/// Why a Live order was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveRefusal {
    /// A MARKET or SL-M order: Live orders are limits.
    MarketOrder {
        /// The order type.
        order_type: OrderType,
    },
    /// The order type is not one FlintTrade knows.
    UnknownOrderType,
    /// The limit price is missing, not a number, or not above zero.
    NoLimitPrice,
    /// No positive last price, or trigger for an SL, to measure from.
    NoReference,
    /// The limit price is worse than the guard allows.
    OutsideBand {
        /// The limit price.
        price: Decimal,
        /// The last price, or an SL's trigger.
        reference: Decimal,
        /// The worst price the guard allows.
        worst: Decimal,
    },
}

impl LiveRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::MarketOrder { .. } => "live_market_order",
            Self::UnknownOrderType => "live_unknown_order_type",
            Self::NoLimitPrice => "live_no_limit_price",
            Self::NoReference => "live_no_reference_price",
            Self::OutsideBand { .. } => "live_price_outside_band",
        }
    }
}

/// One Live order as the guard reads it, its prices as the order carries
/// them.
#[derive(Debug, Clone, Copy)]
pub struct LiveOrder<'a> {
    /// The order type's code.
    pub order_type: &'a str,
    /// Buy or sell; `None` when a change names no side, and then both sides
    /// are held to the guard.
    pub side: Option<Side>,
    /// The limit price.
    pub price: Option<Decimal>,
    /// The trigger price.
    pub trigger: Option<Decimal>,
    /// Whether it is an exit ticket, which only reduces a position. An exit's
    /// SL is not guarded: the exchange's own gap between trigger and limit
    /// still holds it, and a protective stop needs that room to fill.
    pub exit_only: bool,
}

/// Checks one Live order against `band`, `last_price` the last traded price.
///
/// # Errors
///
/// The [`LiveRefusal`] that stops the order.
pub fn check(
    order: &LiveOrder<'_>,
    last_price: Option<Decimal>,
    band: LiveBand,
) -> Result<(), LiveRefusal> {
    let order_type = OrderType::from_code(&order.order_type.trim().to_uppercase())
        .map_err(|_| LiveRefusal::UnknownOrderType)?;
    if matches!(order_type, OrderType::Market | OrderType::StopMarket) {
        return Err(LiveRefusal::MarketOrder { order_type });
    }
    let positive = |price: Option<Decimal>| price.filter(|price| *price > Decimal::ZERO);
    let price = positive(order.price).ok_or(LiveRefusal::NoLimitPrice)?;
    let reference = match order_type {
        OrderType::StopLimit => positive(order.trigger),
        _ => positive(last_price),
    }
    .ok_or(LiveRefusal::NoReference)?;
    if order.exit_only && order_type == OrderType::StopLimit {
        return Ok(());
    }
    for side in [Side::Buy, Side::Sell] {
        if order.side.is_some_and(|named| named != side) {
            continue;
        }
        let worst = band
            .worst(side, reference)
            .ok_or(LiveRefusal::NoReference)?;
        let outside = match side {
            Side::Buy => price > worst,
            Side::Sell => price < worst,
        };
        if outside {
            return Err(LiveRefusal::OutsideBand {
                price,
                reference,
                worst,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).unwrap()
    }

    fn order(order_type: &'static str, side: Side, price: &str) -> LiveOrder<'static> {
        LiveOrder {
            order_type,
            side: Some(side),
            price: Some(d(price)),
            trigger: None,
            exit_only: false,
        }
    }

    fn code(order: &LiveOrder<'_>, last_price: Option<Decimal>) -> Option<&'static str> {
        check(order, last_price, LiveBand::l1_default())
            .err()
            .map(|refusal| refusal.code())
    }

    #[test]
    fn default_is_l1s_band() {
        assert_eq!(LiveBand::l1_default().pct(), Decimal::from(5));
        assert_eq!(LiveBand::new(Decimal::ZERO), Err(BadBand));
        assert_eq!(LiveBand::new(d("100.01")), Err(BadBand));
    }

    #[test]
    fn market_orders_are_refused() {
        let last = Some(d("100"));
        for kind in ["MARKET", "market", "SL-M"] {
            assert_eq!(
                code(&order(kind, Side::Buy, "100"), last),
                Some("live_market_order")
            );
        }
        assert_eq!(
            code(&order("BRACKET", Side::Buy, "100"), last),
            Some("live_unknown_order_type")
        );
    }

    #[test]
    fn a_limit_is_guarded_only_on_the_side_that_fills_badly() {
        let last = Some(d("100"));
        let outside = Some("live_price_outside_band");
        assert_eq!(code(&order("LIMIT", Side::Buy, "105"), last), None);
        assert_eq!(code(&order("LIMIT", Side::Buy, "105.05"), last), outside);
        assert_eq!(code(&order("LIMIT", Side::Buy, "50"), last), None);
        assert_eq!(code(&order("LIMIT", Side::Sell, "95"), last), None);
        assert_eq!(code(&order("LIMIT", Side::Sell, "94.95"), last), outside);
        assert_eq!(code(&order("LIMIT", Side::Sell, "200"), last), None);
        // Never narrower than 2 rupees.
        assert_eq!(code(&order("LIMIT", Side::Buy, "12"), Some(d("10"))), None);
        assert_eq!(
            code(&order("LIMIT", Side::Buy, "12.05"), Some(d("10"))),
            outside
        );
    }

    #[test]
    fn a_change_that_names_no_side_is_held_to_both() {
        let mut change = order("LIMIT", Side::Buy, "94.95");
        change.side = None;
        let outside = Some("live_price_outside_band");
        assert_eq!(code(&change, Some(d("100"))), outside);
        change.price = Some(d("105.05"));
        assert_eq!(code(&change, Some(d("100"))), outside);
        change.price = Some(d("100"));
        assert_eq!(code(&change, Some(d("100"))), None);
    }

    #[test]
    fn a_stop_is_guarded_from_its_trigger_and_an_exits_stop_is_not() {
        let mut stop = order("SL", Side::Sell, "76");
        stop.trigger = Some(d("80"));
        // 20 % below the market, and no last price is needed.
        assert_eq!(code(&stop, Some(d("100"))), None);
        assert_eq!(code(&stop, None), None);
        stop.price = Some(d("70"));
        assert_eq!(code(&stop, None), Some("live_price_outside_band"));
        stop.exit_only = true;
        assert_eq!(code(&stop, None), None);
        stop.trigger = None;
        assert_eq!(code(&stop, Some(d("100"))), Some("live_no_reference_price"));
    }

    #[test]
    fn no_price_or_reference_is_refused() {
        let last = Some(d("100"));
        let mut limit = order("LIMIT", Side::Buy, "0");
        assert_eq!(code(&limit, last), Some("live_no_limit_price"));
        limit.price = None;
        assert_eq!(code(&limit, last), Some("live_no_limit_price"));
        let limit = order("LIMIT", Side::Buy, "100");
        assert_eq!(code(&limit, None), Some("live_no_reference_price"));
        assert_eq!(code(&limit, Some(d("-1"))), Some("live_no_reference_price"));
    }
}
