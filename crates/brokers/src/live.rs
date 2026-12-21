//! The Live LIMIT-with-band rule: every Live order goes out as a limit order
//! priced inside a band around the last traded price, AI orders included
//! (the owner's rule).
//!
//! The gateway has no such guard. Its order rules already refuse a market
//! order on an option (`options-market-order-not-sent`) and an NSE future
//! (`algo-market-orders-fo-rejected`) rather than turning it into a limit,
//! so this rule follows that design and refuses: a MARKET or SL-M order on
//! Live is refused whatever the instrument, never priced for the caller.
//! A LIMIT or SL order needs a positive price inside the band, and a band
//! needs a positive last price; with none known the order is refused.
//! Practice orders never reach a broker write, so the rule has nothing to
//! say about them.

use std::str::FromStr;

use flinttrade_core::codes::OrderType;
use flinttrade_core::safety::order::DEFAULT_PRICE_DEVIATION_PCT;
use rust_decimal::Decimal;

/// The band around the last traded price a Live limit must lie in, as a
/// percentage either side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveBand {
    pct: Decimal,
}

/// A band that is not above 0 % or is past 100 %.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadBand;

impl LiveBand {
    /// A band of `pct` percent either side of the last price.
    ///
    /// # Errors
    ///
    /// [`BadBand`] unless `0 < pct <= 100`.
    pub fn new(pct: Decimal) -> Result<Self, BadBand> {
        if pct > Decimal::ZERO && pct <= Decimal::ONE_HUNDRED {
            Ok(Self { pct })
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
        })
    }

    /// The percentage.
    #[must_use]
    pub const fn pct(self) -> Decimal {
        self.pct
    }

    /// The lowest and highest price the band allows around `reference`.
    #[must_use]
    pub fn bounds(self, reference: Decimal) -> Option<(Decimal, Decimal)> {
        let width = reference
            .checked_mul(self.pct)?
            .checked_div(Decimal::ONE_HUNDRED)?;
        Some((reference.checked_sub(width)?, reference.checked_add(width)?))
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
    /// No positive last price to measure the band from.
    NoReference,
    /// The limit price lies outside the band.
    OutsideBand {
        /// The limit price.
        price: Decimal,
        /// The last price.
        reference: Decimal,
        /// The band's low end.
        low: Decimal,
        /// The band's high end.
        high: Decimal,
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

/// Checks one Live order: `order_type` and `price` as the order carries
/// them, `reference` the last traded price.
///
/// # Errors
///
/// The [`LiveRefusal`] that stops the order.
pub fn check(
    order_type: &str,
    price: Option<Decimal>,
    reference: Option<Decimal>,
    band: LiveBand,
) -> Result<(), LiveRefusal> {
    let order_type = OrderType::from_code(&order_type.trim().to_uppercase())
        .map_err(|_| LiveRefusal::UnknownOrderType)?;
    if matches!(order_type, OrderType::Market | OrderType::StopMarket) {
        return Err(LiveRefusal::MarketOrder { order_type });
    }
    let price = price
        .filter(|price| *price > Decimal::ZERO)
        .ok_or(LiveRefusal::NoLimitPrice)?;
    let reference = reference
        .filter(|reference| *reference > Decimal::ZERO)
        .ok_or(LiveRefusal::NoReference)?;
    let (low, high) = band.bounds(reference).ok_or(LiveRefusal::NoReference)?;
    if price < low || price > high {
        return Err(LiveRefusal::OutsideBand {
            price,
            reference,
            low,
            high,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).unwrap()
    }

    #[test]
    fn default_is_l1s_band() {
        assert_eq!(LiveBand::l1_default().pct(), Decimal::from(5));
        assert_eq!(LiveBand::new(Decimal::ZERO), Err(BadBand));
        assert_eq!(LiveBand::new(d("100.01")), Err(BadBand));
    }

    #[test]
    fn market_orders_are_refused() {
        let band = LiveBand::l1_default();
        for kind in ["MARKET", "market", "SL-M"] {
            assert!(matches!(
                check(kind, Some(d("100")), Some(d("100")), band),
                Err(LiveRefusal::MarketOrder { .. })
            ));
        }
        assert_eq!(
            check("BRACKET", Some(d("100")), Some(d("100")), band),
            Err(LiveRefusal::UnknownOrderType)
        );
    }

    #[test]
    fn limits_inside_the_band_pass_at_its_edges() {
        let band = LiveBand::l1_default();
        assert_eq!(check("LIMIT", Some(d("105")), Some(d("100")), band), Ok(()));
        assert_eq!(check("SL", Some(d("95")), Some(d("100")), band), Ok(()));
        assert_eq!(
            check("LIMIT", Some(d("105.05")), Some(d("100")), band).map_err(|r| r.code()),
            Err("live_price_outside_band")
        );
        assert_eq!(
            check("LIMIT", Some(d("94.95")), Some(d("100")), band).map_err(|r| r.code()),
            Err("live_price_outside_band")
        );
    }

    #[test]
    fn no_price_or_reference_is_refused() {
        let band = LiveBand::l1_default();
        assert_eq!(
            check("LIMIT", None, Some(d("100")), band),
            Err(LiveRefusal::NoLimitPrice)
        );
        assert_eq!(
            check("LIMIT", Some(d("0")), Some(d("100")), band),
            Err(LiveRefusal::NoLimitPrice)
        );
        assert_eq!(
            check("LIMIT", Some(d("100")), None, band),
            Err(LiveRefusal::NoReference)
        );
        assert_eq!(
            check("LIMIT", Some(d("100")), Some(d("-1")), band),
            Err(LiveRefusal::NoReference)
        );
    }
}
