//! Zerodha field mappings, for its Kite Connect API.
//!
//! Kite names exchanges, sides, products and order types as FlintTrade does.
//! It has no instrument key of its own that is good everywhere: orders take
//! an exchange and a trading symbol, and quotes take the two joined as
//! `NSE:INFY`, which is what FlintTrade keeps as the key.
//!
//! There is no Python side to match, so nothing here is on the [`super::wire`]
//! boundary.

use rust_decimal::Decimal;

use super::{
    Broker, BrokerErrorKind, BrokerMapError, MapErrorKind, MapResult, OrderStatus, Validity,
    lookup_status, reverse,
};
use crate::codes::{Exchange, OrderType, Product, Side};

const BROKER: Broker = Broker::Zerodha;

fn refuse(kind: MapErrorKind, value: &str) -> BrokerMapError {
    BrokerMapError::new(BROKER, kind, value)
}

/// FlintTrade exchange to Kite exchange.
pub const EXCHANGES: &[(Exchange, &str)] = &[
    (Exchange::Nse, "NSE"),
    (Exchange::Bse, "BSE"),
    (Exchange::Nfo, "NFO"),
    (Exchange::Bfo, "BFO"),
    (Exchange::Cds, "CDS"),
    (Exchange::Bcd, "BCD"),
    (Exchange::Mcx, "MCX"),
];

/// Kite order statuses, by [`super::status_key`]. Those before `OPEN` are
/// steps on the way to the exchange.
pub const STATUSES: &[(&str, OrderStatus)] = &[
    ("OPEN", OrderStatus::Open),
    ("PUT_ORDER_REQ_RECEIVED", OrderStatus::Open),
    ("VALIDATION_PENDING", OrderStatus::Open),
    ("OPEN_PENDING", OrderStatus::Open),
    ("AMO_REQ_RECEIVED", OrderStatus::Open),
    ("TRIGGER_PENDING", OrderStatus::TriggerPending),
    (
        "MODIFY_VALIDATION_PENDING",
        OrderStatus::ModificationPending,
    ),
    ("MODIFY_PENDING", OrderStatus::ModificationPending),
    ("CANCEL_PENDING", OrderStatus::CancelPending),
    ("COMPLETE", OrderStatus::Complete),
    ("CANCELLED", OrderStatus::Cancelled),
    ("REJECTED", OrderStatus::Rejected),
];

/// The FlintTrade exchange for a Kite exchange.
///
/// # Errors
///
/// `unknown_exchange` for one FlintTrade has no name for.
pub fn from_zerodha_exchange(value: &str) -> MapResult<Exchange> {
    reverse(EXCHANGES, value).ok_or_else(|| refuse(MapErrorKind::UnknownExchange, value))
}

/// The exchange and trading symbol of a key such as `NFO:NIFTY26DECFUT`.
///
/// # Errors
///
/// `bad_instrument` for a key without a `:` and a symbol after it, and
/// `unknown_exchange`.
pub fn from_zerodha_key(key: &str) -> MapResult<(Exchange, &str)> {
    let (exchange, symbol) = key
        .split_once(':')
        .filter(|(_, symbol)| !symbol.is_empty() && symbol.trim() == *symbol)
        .ok_or_else(|| refuse(MapErrorKind::BadInstrument, key))?;
    Ok((from_zerodha_exchange(exchange)?, symbol))
}

/// The side for a Kite transaction type.
///
/// # Errors
///
/// `unknown_side` for anything but `BUY` or `SELL`.
pub fn from_zerodha_side(value: &str) -> MapResult<Side> {
    Side::from_code(value).map_err(|_| refuse(MapErrorKind::UnknownSide, value))
}

/// The product for a Kite product. Cover (`CO`) and bracket (`BO`) orders
/// are intraday.
///
/// # Errors
///
/// `unknown_product` for one FlintTrade has no name for.
pub fn from_zerodha_product(value: &str) -> MapResult<Product> {
    match value {
        "CO" | "BO" => Ok(Product::Mis),
        _ => Product::from_code(value).map_err(|_| refuse(MapErrorKind::UnknownProduct, value)),
    }
}

/// The order type for a Kite order type.
///
/// # Errors
///
/// `unknown_order_type` for a type Kite does not document.
pub fn from_zerodha_order_type(value: &str) -> MapResult<OrderType> {
    OrderType::from_code(value).map_err(|_| refuse(MapErrorKind::UnknownOrderType, value))
}

/// The validity for a Kite validity.
///
/// # Errors
///
/// `unknown_validity` for anything but `DAY` or `IOC`. Kite's `TTL`, an
/// order good for some minutes, has no name in FlintTrade.
pub fn from_zerodha_validity(value: &str) -> MapResult<Validity> {
    match value {
        "DAY" => Ok(Validity::Day),
        "IOC" => Ok(Validity::Ioc),
        _ => Err(refuse(MapErrorKind::UnknownValidity, value)),
    }
}

/// FlintTrade's status for a Kite order status.
///
/// # Errors
///
/// `unknown_status` for a status Kite does not document.
pub fn from_zerodha_order_status(
    raw: &str,
    quantity: Decimal,
    filled: Decimal,
) -> MapResult<OrderStatus> {
    lookup_status(BROKER, STATUSES, raw, quantity, filled)
}

/// FlintTrade's class for a Kite error, from its HTTP status and
/// `error_type`.
#[must_use]
pub fn zerodha_error_kind(http_status: u16, error_type: &str) -> BrokerErrorKind {
    if http_status == 429 {
        return BrokerErrorKind::RateLimited;
    }
    match error_type {
        "TokenException" => BrokerErrorKind::SessionExpired,
        "UserException" | "TwoFAException" | "PermissionException" => BrokerErrorKind::AuthFailed,
        "MarginException" => BrokerErrorKind::InsufficientFunds,
        "HoldingException" => BrokerErrorKind::InvalidQuantity,
        "OrderException" => BrokerErrorKind::OrderRejected,
        "InputException" => BrokerErrorKind::OrderInvalid,
        "DataException" => BrokerErrorKind::DataError,
        "NetworkException" => BrokerErrorKind::Network,
        "GeneralException" => BrokerErrorKind::BrokerInternal,
        _ => BrokerErrorKind::Unclassified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_names_its_exchange_and_symbol() {
        assert_eq!(
            from_zerodha_key("NSE:NIFTY 50"),
            Ok((Exchange::Nse, "NIFTY 50"))
        );
        for bad in ["NSE", "NSE:", "NSE: INFY", "LSE:VOD", ""] {
            assert!(from_zerodha_key(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_status_on_the_way_to_the_exchange_is_still_working() {
        let status = |raw| from_zerodha_order_status(raw, Decimal::TEN, Decimal::ZERO);
        for raw in [
            "PUT ORDER REQ RECEIVED",
            "VALIDATION PENDING",
            "AMO REQ RECEIVED",
        ] {
            assert_eq!(status(raw), Ok(OrderStatus::Open), "{raw}");
        }
        assert_eq!(status("TRIGGER PENDING"), Ok(OrderStatus::TriggerPending));
        assert!(status("SOMETHING NEW").is_err());
        assert_eq!(
            from_zerodha_order_status("OPEN", Decimal::TEN, Decimal::ONE),
            Ok(OrderStatus::PartiallyFilled)
        );
    }
}
