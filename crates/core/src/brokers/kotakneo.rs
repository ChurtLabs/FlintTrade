//! Kotak Neo field mappings.
//!
//! Neo names exchanges by lower-case segment (`nse_cm`, `nse_fo`, `mcx_fo`),
//! uses one-letter sides (`B`/`S`) and short order types (`MKT`, `L`). Index
//! quotes ride the cash segments. Positions arrive as carry-forward and day
//! legs, from which the net line is worked out here. Quantities are units.

use rust_decimal::prelude::ToPrimitive;
use rust_decimal::{Decimal, RoundingStrategy};

use super::{
    AttemptState, Broker, BrokerMapError, MapErrorKind, MapResult, OrderStatus, Validity, forward,
    lookup_status, reverse, units_quantity,
};
use crate::codes::{Exchange, OrderType, Product, Side};

const BROKER: Broker = Broker::KotakNeo;

fn refuse(kind: MapErrorKind, value: impl Into<String>) -> BrokerMapError {
    BrokerMapError::new(BROKER, kind, value)
}

/// FlintTrade exchange to Neo exchange segment. The index exchanges ride the
/// cash segments, so they come back as `NSE` and `BSE`.
pub const EXCHANGES: &[(Exchange, &str)] = &[
    (Exchange::Nse, "nse_cm"),
    (Exchange::Bse, "bse_cm"),
    (Exchange::Nfo, "nse_fo"),
    (Exchange::Bfo, "bse_fo"),
    (Exchange::Cds, "cde_fo"),
    (Exchange::Bcd, "bcs-fo"),
    (Exchange::Mcx, "mcx_fo"),
    (Exchange::NseIndex, "nse_cm"),
    (Exchange::BseIndex, "bse_cm"),
];

/// Exchanges Neo takes new orders on. The currency segments are read only.
pub const ORDER_EXCHANGES: &[Exchange] = &[
    Exchange::Nse,
    Exchange::Bse,
    Exchange::Nfo,
    Exchange::Bfo,
    Exchange::Mcx,
];

/// Neo product codes and their FlintTrade product. Cover (`CO`) and bracket
/// (`BO`) orders are intraday; `INTRADAY` is an older spelling of `MIS`.
pub const PRODUCTS: &[(Product, &str)] = &[
    (Product::Mis, "MIS"),
    (Product::Cnc, "CNC"),
    (Product::Nrml, "NRML"),
    (Product::Mtf, "MTF"),
    (Product::Mis, "INTRADAY"),
    (Product::Mis, "CO"),
    (Product::Mis, "BO"),
];

/// FlintTrade order type to Neo order type.
pub const ORDER_TYPES: &[(OrderType, &str)] = &[
    (OrderType::Market, "MKT"),
    (OrderType::Limit, "L"),
    (OrderType::StopLimit, "SL"),
    (OrderType::StopMarket, "SL-M"),
];

/// FlintTrade side to Neo transaction type.
pub const SIDES: &[(Side, &str)] = &[(Side::Buy, "B"), (Side::Sell, "S")];

/// Neo's order statuses (`ordSt`), by [`super::status_key`].
pub const STATUSES: &[(&str, OrderStatus)] = &[
    ("OPEN", OrderStatus::Open),
    ("PENDING", OrderStatus::Open),
    ("OPEN_PENDING", OrderStatus::Open),
    ("PUT_ORDER_REQ_RECEIVED", OrderStatus::Open),
    ("VALIDATION_PENDING", OrderStatus::Open),
    ("AFTER_MARKET_ORDER_REQ_RECEIVED", OrderStatus::Open),
    ("AMO_REQ_RECEIVED", OrderStatus::Open),
    ("TRIGGER_PENDING", OrderStatus::TriggerPending),
    ("MODIFY_PENDING", OrderStatus::ModificationPending),
    (
        "MODIFY_VALIDATION_PENDING",
        OrderStatus::ModificationPending,
    ),
    ("CANCEL_PENDING", OrderStatus::CancelPending),
    ("CANCEL_REQUESTED", OrderStatus::CancelPending),
    ("COMPLETE", OrderStatus::Complete),
    ("TRADED", OrderStatus::Complete),
    ("CANCELLED", OrderStatus::Cancelled),
    ("REJECTED", OrderStatus::Rejected),
];

/// Neo statuses that classify a placement attempt, matched exactly after
/// trimming and upper-casing.
pub const ATTEMPT_STATES: &[(&str, AttemptState)] = &[
    ("COMPLETE", AttemptState::Filled),
    ("TRADED", AttemptState::Filled),
    ("CANCELLED", AttemptState::Cancelled),
    ("REJECTED", AttemptState::Rejected),
    ("OPEN", AttemptState::Working),
    ("CANCEL_PENDING", AttemptState::CancelPending),
    ("CANCEL_REQUESTED", AttemptState::CancelPending),
];

/// Index names Neo keys index quotes by, in place of a numeric token.
pub const INDEX_NAMES: &[&str] = &[
    "NIFTY 50",
    "NIFTY BANK",
    "NIFTY FIN SERVICE",
    "SENSEX",
    "BANKEX",
    "INDIA VIX",
    "NIFTY MIDCAP 100",
    "NIFTY 100",
    "NIFTY PSU BANK",
    "NIFTY PHARMA",
    "NIFTY IT",
    "NIFTY PSE",
    "NIFTY FMCG",
    "NIFTY 500",
    "NIFTY AUTO",
    "NIFTY CPSE",
    "NIFTY 200",
    "NIFTY NEXT 50",
    "NIFTY MID SELECT",
];

/// Index names whose case Neo documents.
const INDEX_NAME_CASE: &[(&str, &str)] = &[
    ("NIFTY 50", "Nifty 50"),
    ("NIFTY BANK", "Nifty Bank"),
    ("SENSEX", "SENSEX"),
    ("BANKEX", "BANKEX"),
];

/// The Neo segment for a FlintTrade exchange, for reads and quotes.
///
/// # Errors
///
/// `unsupported_exchange` for an exchange Neo does not serve.
pub fn to_kotakneo_exchange(exchange: Exchange) -> MapResult<&'static str> {
    forward(EXCHANGES, exchange)
        .ok_or_else(|| refuse(MapErrorKind::UnsupportedExchange, exchange.code()))
}

/// The Neo segment for a new order on a FlintTrade exchange.
///
/// # Errors
///
/// `unsupported_exchange` for an exchange Neo takes no orders on.
pub fn to_kotakneo_order_exchange(exchange: Exchange) -> MapResult<&'static str> {
    if !ORDER_EXCHANGES.contains(&exchange) {
        return Err(refuse(MapErrorKind::UnsupportedExchange, exchange.code()));
    }
    to_kotakneo_exchange(exchange)
}

/// The FlintTrade exchange for a Neo segment, in any case. The cash segments
/// read back as `NSE` and `BSE`.
///
/// # Errors
///
/// `unknown_exchange` for a segment Neo does not document.
pub fn from_kotakneo_exchange(segment: &str) -> MapResult<Exchange> {
    reverse(EXCHANGES, &segment.to_lowercase())
        .ok_or_else(|| refuse(MapErrorKind::UnknownExchange, segment))
}

/// The Neo transaction type for a side.
#[must_use]
pub const fn to_kotakneo_side(side: Side) -> &'static str {
    match side {
        Side::Buy => "B",
        Side::Sell => "S",
    }
}

/// The side for a Neo transaction type, in any case.
///
/// # Errors
///
/// `unknown_side` for anything but `B` or `S`.
pub fn from_kotakneo_side(value: &str) -> MapResult<Side> {
    reverse(SIDES, &value.to_uppercase()).ok_or_else(|| refuse(MapErrorKind::UnknownSide, value))
}

/// The Neo product code for a product.
#[must_use]
pub const fn to_kotakneo_product(product: Product) -> &'static str {
    match product {
        Product::Mis => "MIS",
        Product::Cnc => "CNC",
        Product::Nrml => "NRML",
        Product::Mtf => "MTF",
    }
}

/// The product for a Neo product code, in any case.
///
/// # Errors
///
/// `unknown_product` for a code Neo does not document.
pub fn from_kotakneo_product(value: &str) -> MapResult<Product> {
    reverse(PRODUCTS, &value.to_uppercase())
        .ok_or_else(|| refuse(MapErrorKind::UnknownProduct, value))
}

/// The Neo order type for an order type.
#[must_use]
pub const fn to_kotakneo_order_type(order_type: OrderType) -> &'static str {
    match order_type {
        OrderType::Market => "MKT",
        OrderType::Limit => "L",
        OrderType::StopLimit => "SL",
        OrderType::StopMarket => "SL-M",
    }
}

/// The order type for a Neo order type, in any case.
///
/// # Errors
///
/// `unknown_order_type` for a code Neo does not document.
pub fn from_kotakneo_order_type(value: &str) -> MapResult<OrderType> {
    reverse(ORDER_TYPES, &value.to_uppercase())
        .ok_or_else(|| refuse(MapErrorKind::UnknownOrderType, value))
}

/// The Neo validity for an order on `exchange`: `DAY` or `IOC`, and `DAY`
/// only on MCX.
///
/// # Errors
///
/// `unsupported_validity` for GTT, and for IOC on MCX.
pub fn to_kotakneo_validity(validity: Validity, exchange: Exchange) -> MapResult<&'static str> {
    match (validity, exchange) {
        (Validity::Day, _) => Ok("DAY"),
        (Validity::Ioc, Exchange::Mcx) | (Validity::Gtt, _) => {
            Err(refuse(MapErrorKind::UnsupportedValidity, validity.code()))
        }
        (Validity::Ioc, _) => Ok("IOC"),
    }
}

/// The validity for a Neo validity (`vldt`), in any case.
///
/// # Errors
///
/// `unknown_validity` for anything but `DAY` or `IOC`.
pub fn from_kotakneo_validity(value: &str) -> MapResult<Validity> {
    match value.to_uppercase().as_str() {
        "DAY" => Ok(Validity::Day),
        "IOC" => Ok(Validity::Ioc),
        _ => Err(refuse(MapErrorKind::UnknownValidity, value)),
    }
}

/// FlintTrade's status for a Neo `ordSt`.
///
/// # Errors
///
/// `unknown_status` for a status Neo does not document.
pub fn from_kotakneo_order_status(
    raw: &str,
    quantity: Decimal,
    filled: Decimal,
) -> MapResult<OrderStatus> {
    lookup_status(BROKER, STATUSES, raw, quantity, filled)
}

/// What a Neo `ordSt` says about a placement attempt. Only the exact tokens
/// in [`ATTEMPT_STATES`] classify one.
///
/// # Errors
///
/// `unknown_status` for any other status.
pub fn kotakneo_attempt_state(raw: &str) -> MapResult<AttemptState> {
    let key = raw.trim().to_uppercase();
    ATTEMPT_STATES
        .iter()
        .find(|(name, _)| *name == key)
        .map(|&(_, state)| state)
        .ok_or_else(|| refuse(MapErrorKind::UnknownStatus, raw))
}

/// A Neo instrument token as Neo takes it: one to 64 ASCII digits, not all
/// zeros.
///
/// # Errors
///
/// `bad_instrument` for anything else.
pub fn to_kotakneo_token(token: &str) -> MapResult<&str> {
    let ok = !token.is_empty()
        && token.len() <= 64
        && token.bytes().all(|b| b.is_ascii_digit())
        && token.bytes().any(|b| b != b'0');
    if ok {
        Ok(token)
    } else {
        Err(refuse(MapErrorKind::BadInstrument, token))
    }
}

/// Whether `name` is an index Neo keys by name rather than by token.
#[must_use]
pub fn is_kotakneo_index_name(name: &str) -> bool {
    INDEX_NAMES.contains(&name.trim().to_uppercase().as_str())
}

/// An index name in the case Neo documents, where it documents one; the name
/// trimmed otherwise.
#[must_use]
pub fn kotakneo_index_name(name: &str) -> String {
    let trimmed = name.trim();
    let upper = trimmed.to_uppercase();
    INDEX_NAME_CASE
        .iter()
        .find(|(key, _)| *key == upper)
        .map_or_else(|| trimmed.to_owned(), |&(_, named)| named.to_owned())
}

/// The quantity Neo takes for `units`: the same units, positive, and a whole
/// number of `lot_size` lots on a derivative exchange.
///
/// # Errors
///
/// `bad_quantity`, `missing_lot_size` or `not_whole_lots`.
pub fn to_kotakneo_quantity(
    exchange: Exchange,
    units: u64,
    lot_size: Option<u64>,
) -> MapResult<u64> {
    units_quantity(BROKER, exchange, units, lot_size)
}

/// A Neo position row's four quantity legs (`cfBuyQty`, `flBuyQty`,
/// `cfSellQty`, `flSellQty`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KotakNeoPositionLegs {
    /// Carry-forward buy quantity.
    pub carry_buy: Decimal,
    /// Day buy quantity.
    pub day_buy: Decimal,
    /// Carry-forward sell quantity.
    pub carry_sell: Decimal,
    /// Day sell quantity.
    pub day_sell: Decimal,
}

/// A Neo position's quantities in FlintTrade's model, in units (never lots).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KotakNeoPositionQuantities {
    /// Buy minus sell: positive long, negative short.
    pub net: Decimal,
    /// Carry-forward plus day buys.
    pub buy: Decimal,
    /// Carry-forward plus day sells.
    pub sell: Decimal,
}

/// The net, buy and sell quantities of a Neo position.
///
/// # Errors
///
/// `inconsistent_accounting` when a leg is negative or fractional.
pub fn from_kotakneo_position_quantities(
    legs: KotakNeoPositionLegs,
) -> MapResult<KotakNeoPositionQuantities> {
    for leg in [legs.carry_buy, legs.day_buy, legs.carry_sell, legs.day_sell] {
        if leg < Decimal::ZERO || !leg.fract().is_zero() {
            return Err(refuse(
                MapErrorKind::InconsistentAccounting,
                leg.to_string(),
            ));
        }
    }
    let overflow = || refuse(MapErrorKind::InconsistentAccounting, "quantity overflow");
    let buy = legs
        .carry_buy
        .checked_add(legs.day_buy)
        .ok_or_else(overflow)?;
    let sell = legs
        .carry_sell
        .checked_add(legs.day_sell)
        .ok_or_else(overflow)?;
    let net = buy.checked_sub(sell).ok_or_else(overflow)?;
    Ok(KotakNeoPositionQuantities {
        net: net.normalize(),
        buy: buy.normalize(),
        sell: sell.normalize(),
    })
}

/// A Neo position row's traded amounts (`cfBuyAmt`, `buyAmt`, `cfSellAmt`,
/// `sellAmt`), each matching the quantity leg of the same name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KotakNeoPositionAmounts {
    /// Carry-forward buy amount.
    pub carry_buy: Decimal,
    /// Day buy amount.
    pub day_buy: Decimal,
    /// Carry-forward sell amount.
    pub carry_sell: Decimal,
    /// Day sell amount.
    pub day_sell: Decimal,
}

/// A Neo scrip's price-denomination factors and display precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KotakNeoPriceFactors {
    /// `genNum`.
    pub gen_num: Decimal,
    /// `genDen`.
    pub gen_den: Decimal,
    /// `prcNum`.
    pub prc_num: Decimal,
    /// `prcDen`.
    pub prc_den: Decimal,
    /// `multiplier`, 1 for equity, other values on some commodity and
    /// currency contracts.
    pub multiplier: Decimal,
    /// `precision`: decimal places, 0 to 8.
    pub precision: Decimal,
}

/// A Neo position's per-unit prices and realised P&L.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KotakNeoPositionPrices {
    /// The open leg's average: the buy average when long, the sell average
    /// when short, zero when flat. At the scrip's precision.
    pub average_price: Decimal,
    /// Buy average, at the scrip's precision.
    pub buy_average: Decimal,
    /// Sell average, at the scrip's precision.
    pub sell_average: Decimal,
    /// Realised P&L on the matched quantity, to the paisa.
    pub realised_pnl: Decimal,
}

fn at_places(value: Decimal, places: u32) -> Decimal {
    let mut rounded = value.round_dp_with_strategy(places, RoundingStrategy::MidpointNearestEven);
    rounded.rescale(places);
    rounded
}

/// A Neo position's averages and realised P&L. Each average is
/// `amount / (quantity * unit factor)`, where the unit factor is
/// `multiplier * genNum/genDen * prcNum/prcDen`; realised P&L is
/// `min(buy, sell) * (sell average - buy average) * unit factor`. The open
/// leg's unrealised P&L needs a live price and is not worked out here.
///
/// # Errors
///
/// `inconsistent_accounting` when the quantities, amounts or factors do not
/// describe a real position: a negative or fractional leg, a negative
/// amount, an amount on a zero leg, a factor that is not positive, or a
/// precision outside 0 to 8.
pub fn from_kotakneo_position_prices(
    legs: KotakNeoPositionLegs,
    amounts: KotakNeoPositionAmounts,
    factors: KotakNeoPriceFactors,
) -> MapResult<KotakNeoPositionPrices> {
    let bad = |what: &str| refuse(MapErrorKind::InconsistentAccounting, what);
    let quantities = from_kotakneo_position_quantities(legs)?;
    for (quantity, amount) in [
        (legs.carry_buy, amounts.carry_buy),
        (legs.day_buy, amounts.day_buy),
        (legs.carry_sell, amounts.carry_sell),
        (legs.day_sell, amounts.day_sell),
    ] {
        if amount < Decimal::ZERO || (quantity.is_zero() && !amount.is_zero()) {
            return Err(bad("amount"));
        }
    }
    for factor in [
        factors.gen_num,
        factors.gen_den,
        factors.prc_num,
        factors.prc_den,
        factors.multiplier,
    ] {
        if factor <= Decimal::ZERO {
            return Err(bad("factor"));
        }
    }
    if !factors.precision.fract().is_zero()
        || factors.precision < Decimal::ZERO
        || factors.precision > Decimal::from(8)
    {
        return Err(bad("precision"));
    }
    let places = factors.precision.to_u32().ok_or_else(|| bad("precision"))?;
    let unit = factors
        .multiplier
        .checked_mul(factors.gen_num)
        .and_then(|v| v.checked_div(factors.gen_den))
        .and_then(|v| v.checked_mul(factors.prc_num))
        .and_then(|v| v.checked_div(factors.prc_den))
        .filter(|v| !v.is_zero())
        .ok_or_else(|| bad("unit factor"))?;
    let buy_amount = amounts
        .carry_buy
        .checked_add(amounts.day_buy)
        .ok_or_else(|| bad("amount"))?;
    let sell_amount = amounts
        .carry_sell
        .checked_add(amounts.day_sell)
        .ok_or_else(|| bad("amount"))?;
    let average = |amount: Decimal, quantity: Decimal| -> MapResult<Decimal> {
        if quantity.is_zero() {
            return Ok(Decimal::ZERO);
        }
        quantity
            .checked_mul(unit)
            .and_then(|denominator| amount.checked_div(denominator))
            .ok_or_else(|| bad("average"))
    };
    let buy_average = average(buy_amount, quantities.buy)?;
    let sell_average = average(sell_amount, quantities.sell)?;
    let open_average = match quantities.buy.cmp(&quantities.sell) {
        std::cmp::Ordering::Greater => buy_average,
        std::cmp::Ordering::Less => sell_average,
        std::cmp::Ordering::Equal => Decimal::ZERO,
    };
    let matched = quantities.buy.min(quantities.sell);
    let realised = sell_average
        .checked_sub(buy_average)
        .and_then(|spread| matched.checked_mul(spread))
        .and_then(|value| value.checked_mul(unit))
        .ok_or_else(|| bad("realised"))?;
    let realised = if realised.is_zero() {
        Decimal::ZERO
    } else {
        realised
    };
    Ok(KotakNeoPositionPrices {
        average_price: at_places(open_average, places),
        buy_average: at_places(buy_average, places),
        sell_average: at_places(sell_average, places),
        realised_pnl: at_places(realised, 2),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().unwrap()
    }

    #[test]
    fn mcx_takes_day_only() {
        assert_eq!(
            to_kotakneo_validity(Validity::Ioc, Exchange::Nfo),
            Ok("IOC")
        );
        assert!(to_kotakneo_validity(Validity::Ioc, Exchange::Mcx).is_err());
    }

    #[test]
    fn a_closed_round_trip_position() {
        let legs = KotakNeoPositionLegs {
            carry_buy: d("0"),
            day_buy: d("75"),
            carry_sell: d("0"),
            day_sell: d("75"),
        };
        let amounts = KotakNeoPositionAmounts {
            carry_buy: d("0"),
            day_buy: d("7500"),
            carry_sell: d("0"),
            day_sell: d("7875"),
        };
        let factors = KotakNeoPriceFactors {
            gen_num: d("1"),
            gen_den: d("1"),
            prc_num: d("1"),
            prc_den: d("1"),
            multiplier: d("1"),
            precision: d("2"),
        };
        let prices = from_kotakneo_position_prices(legs, amounts, factors).unwrap();
        assert_eq!(prices.average_price.to_string(), "0.00");
        assert_eq!(prices.buy_average.to_string(), "100.00");
        assert_eq!(prices.sell_average.to_string(), "105.00");
        assert_eq!(prices.realised_pnl.to_string(), "375.00");
    }
}
