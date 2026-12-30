//! Upstox field mappings.
//!
//! Upstox names exchanges by segment (`NSE_EQ`, `NSE_FO`, `MCX_FO`) and keys
//! instruments as `SEGMENT|TOKEN`. It folds both delivery (CNC) and
//! carry-forward derivatives (NRML) into product `D`, so reading `D` back needs
//! the instrument's exchange. Quantities are units.

use rust_decimal::Decimal;

use super::{
    Broker, BrokerErrorKind, BrokerMapError, MapErrorKind, MapResult, OrderStatus, Validity,
    forward, is_derivative, lookup_status, reverse, units_quantity,
};
use crate::codes::{Exchange, OrderType, Product, Side};

const BROKER: Broker = Broker::Upstox;

fn refuse(kind: MapErrorKind, value: impl Into<String>) -> BrokerMapError {
    BrokerMapError::new(BROKER, kind, value)
}

/// FlintTrade exchange to Upstox segment.
pub const EXCHANGES: &[(Exchange, &str)] = &[
    (Exchange::Nse, "NSE_EQ"),
    (Exchange::Bse, "BSE_EQ"),
    (Exchange::Nfo, "NSE_FO"),
    (Exchange::Bfo, "BSE_FO"),
    (Exchange::Cds, "NCD_FO"),
    (Exchange::Bcd, "BCD_FO"),
    (Exchange::Mcx, "MCX_FO"),
    (Exchange::NseIndex, "NSE_INDEX"),
    (Exchange::BseIndex, "BSE_INDEX"),
];

/// FlintTrade order type to Upstox order type.
pub const ORDER_TYPES: &[(OrderType, &str)] = &[
    (OrderType::Market, "MARKET"),
    (OrderType::Limit, "LIMIT"),
    (OrderType::StopLimit, "SL"),
    (OrderType::StopMarket, "SL-M"),
];

/// FlintTrade side to Upstox transaction type.
pub const SIDES: &[(Side, &str)] = &[(Side::Buy, "BUY"), (Side::Sell, "SELL")];

/// Upstox order statuses, by [`super::status_key`].
pub const STATUSES: &[(&str, OrderStatus)] = &[
    ("OPEN", OrderStatus::Open),
    ("OPEN_PENDING", OrderStatus::Open),
    ("PUT_ORDER_REQ_RECEIVED", OrderStatus::Open),
    ("VALIDATION_PENDING", OrderStatus::Open),
    ("AFTER_MARKET_ORDER_REQ_RECEIVED", OrderStatus::Open),
    ("TRIGGER_PENDING", OrderStatus::TriggerPending),
    ("MODIFY_PENDING", OrderStatus::ModificationPending),
    (
        "MODIFY_VALIDATION_PENDING",
        OrderStatus::ModificationPending,
    ),
    ("CANCEL_PENDING", OrderStatus::CancelPending),
    ("COMPLETE", OrderStatus::Complete),
    ("COMPLETED", OrderStatus::Complete),
    ("FILLED", OrderStatus::Complete),
    ("CANCELLED", OrderStatus::Cancelled),
    ("CANCELED", OrderStatus::Cancelled),
    ("REJECTED", OrderStatus::Rejected),
];

/// The Upstox segment for a FlintTrade exchange.
///
/// # Errors
///
/// `unsupported_exchange` for an exchange Upstox does not serve.
pub fn to_upstox_exchange(exchange: Exchange) -> MapResult<&'static str> {
    forward(EXCHANGES, exchange)
        .ok_or_else(|| refuse(MapErrorKind::UnsupportedExchange, exchange.code()))
}

/// The FlintTrade exchange for an Upstox segment.
///
/// # Errors
///
/// `unknown_exchange` for a segment Upstox does not document.
pub fn from_upstox_exchange(segment: &str) -> MapResult<Exchange> {
    reverse(EXCHANGES, segment).ok_or_else(|| refuse(MapErrorKind::UnknownExchange, segment))
}

fn valid_token(token: &str) -> bool {
    !token.is_empty() && !token.contains('|') && token.trim() == token
}

/// The Upstox instrument key `SEGMENT|TOKEN` for an instrument.
///
/// # Errors
///
/// `unsupported_exchange` as [`to_upstox_exchange`], and `bad_instrument` for
/// an empty token, one holding `|`, or one with space at either end. Index
/// keys hold inner spaces (`NSE_INDEX|Nifty 50`).
pub fn to_upstox_instrument_key(exchange: Exchange, token: &str) -> MapResult<String> {
    let segment = to_upstox_exchange(exchange)?;
    if !valid_token(token) {
        return Err(refuse(MapErrorKind::BadInstrument, token));
    }
    Ok(format!("{segment}|{token}"))
}

/// The exchange and token of an Upstox instrument key.
///
/// # Errors
///
/// `bad_instrument` for a key without one `|` and a token after it, and
/// `unknown_exchange` for an unknown segment.
pub fn from_upstox_instrument_key(key: &str) -> MapResult<(Exchange, &str)> {
    let (segment, token) = key
        .split_once('|')
        .filter(|(_, token)| valid_token(token))
        .ok_or_else(|| refuse(MapErrorKind::BadInstrument, key))?;
    Ok((from_upstox_exchange(segment)?, token))
}

/// The Upstox transaction type for a side.
#[must_use]
pub const fn to_upstox_side(side: Side) -> &'static str {
    match side {
        Side::Buy => "BUY",
        Side::Sell => "SELL",
    }
}

/// The side for an Upstox transaction type.
///
/// # Errors
///
/// `unknown_side` for anything but `BUY` or `SELL`.
pub fn from_upstox_side(value: &str) -> MapResult<Side> {
    reverse(SIDES, value).ok_or_else(|| refuse(MapErrorKind::UnknownSide, value))
}

/// The Upstox product for a product: `I` intraday, `D` for both delivery and
/// carry-forward derivatives.
///
/// # Errors
///
/// `unsupported_product` for MTF, which Upstox takes for shares only: the
/// caller knows the instrument.
pub fn to_upstox_product(product: Product) -> MapResult<&'static str> {
    match product {
        Product::Mis => Ok("I"),
        Product::Cnc | Product::Nrml => Ok("D"),
        Product::Mtf => Err(refuse(MapErrorKind::UnsupportedProduct, product.code())),
    }
}

/// The product for an Upstox product code on an instrument of `exchange`.
/// `D` is NRML on a derivative exchange and CNC otherwise; cover (`CO`) and
/// one-cancels-other (`OCO`) orders are intraday.
///
/// # Errors
///
/// `unknown_product` for a code Upstox does not document.
pub fn from_upstox_product(value: &str, exchange: Exchange) -> MapResult<Product> {
    match value.to_uppercase().as_str() {
        "I" | "CO" | "OCO" => Ok(Product::Mis),
        "D" if is_derivative(exchange) => Ok(Product::Nrml),
        "D" => Ok(Product::Cnc),
        "MTF" => Ok(Product::Mtf),
        _ => Err(refuse(MapErrorKind::UnknownProduct, value)),
    }
}

/// The Upstox order type for an order type.
#[must_use]
pub const fn to_upstox_order_type(order_type: OrderType) -> &'static str {
    match order_type {
        OrderType::Market => "MARKET",
        OrderType::Limit => "LIMIT",
        OrderType::StopLimit => "SL",
        OrderType::StopMarket => "SL-M",
    }
}

/// The order type for an Upstox order type.
///
/// # Errors
///
/// `unknown_order_type` for a type Upstox does not document.
pub fn from_upstox_order_type(value: &str) -> MapResult<OrderType> {
    reverse(ORDER_TYPES, value).ok_or_else(|| refuse(MapErrorKind::UnknownOrderType, value))
}

/// The Upstox validity: `DAY` or `IOC`.
///
/// # Errors
///
/// `unsupported_validity` for GTT, which Upstox orders do not take.
pub fn to_upstox_validity(validity: Validity) -> MapResult<&'static str> {
    match validity {
        Validity::Day => Ok("DAY"),
        Validity::Ioc => Ok("IOC"),
        Validity::Gtt => Err(refuse(MapErrorKind::UnsupportedValidity, validity.code())),
    }
}

/// The validity for an Upstox validity.
///
/// # Errors
///
/// `unknown_validity` for anything but `DAY` or `IOC`.
pub fn from_upstox_validity(value: &str) -> MapResult<Validity> {
    match value {
        "DAY" => Ok(Validity::Day),
        "IOC" => Ok(Validity::Ioc),
        _ => Err(refuse(MapErrorKind::UnknownValidity, value)),
    }
}

/// FlintTrade's status for an Upstox order status.
///
/// # Errors
///
/// `unknown_status` for a status Upstox does not document.
pub fn from_upstox_order_status(
    raw: &str,
    quantity: Decimal,
    filled: Decimal,
) -> MapResult<OrderStatus> {
    lookup_status(BROKER, STATUSES, raw, quantity, filled)
}

/// The quantity Upstox takes for `units`: the same units, positive, and a
/// whole number of `lot_size` lots on a derivative exchange.
///
/// # Errors
///
/// `bad_quantity`, `missing_lot_size` or `not_whole_lots`.
pub fn to_upstox_quantity(exchange: Exchange, units: u64, lot_size: Option<u64>) -> MapResult<u64> {
    units_quantity(BROKER, exchange, units, lot_size)
}

/// FlintTrade's class for an Upstox error answer, from its HTTP status, its
/// first `errorCode` and its message. The checks run in this order: an
/// expired or refused session, rate limiting, funds, quantity, price, then
/// any other 4xx as a rejected order.
#[must_use]
pub fn upstox_error_kind(http_status: u16, error_code: &str, message: &str) -> BrokerErrorKind {
    let code = error_code.to_lowercase();
    let msg = message.to_lowercase();
    let has = |word: &str| msg.contains(word);
    if matches!(http_status, 401 | 403) || code.contains("token") || has("unauthor") {
        BrokerErrorKind::SessionExpired
    } else if http_status == 429 || (has("rate") && has("limit")) {
        BrokerErrorKind::RateLimited
    } else if has("margin") || has("insufficient") || has("funds") {
        BrokerErrorKind::InsufficientFunds
    } else if has("quantity") || has("lot size") || has("freeze") {
        BrokerErrorKind::InvalidQuantity
    } else if has("price") || has("circuit") || has("tick size") {
        BrokerErrorKind::InvalidPrice
    } else if (400..500).contains(&http_status) {
        BrokerErrorKind::OrderRejected
    } else {
        BrokerErrorKind::Unclassified
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivery_product_reads_back_by_exchange() {
        assert_eq!(from_upstox_product("D", Exchange::Nfo), Ok(Product::Nrml));
        assert_eq!(from_upstox_product("D", Exchange::Nse), Ok(Product::Cnc));
        assert_eq!(from_upstox_product("MTF", Exchange::Nse), Ok(Product::Mtf));
    }

    #[test]
    fn instrument_keys() {
        assert_eq!(
            to_upstox_instrument_key(Exchange::Nse, "INE848E01016").unwrap(),
            "NSE_EQ|INE848E01016"
        );
        assert_eq!(
            from_upstox_instrument_key("NSE_FO|43919"),
            Ok((Exchange::Nfo, "43919"))
        );
        assert!(from_upstox_instrument_key("NSE_FO").is_err());
        assert!(from_upstox_instrument_key("XX|1").is_err());
    }
}
