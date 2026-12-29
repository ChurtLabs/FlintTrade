//! TradeSmart field mappings, for its API V2.
//!
//! TradeSmart names an instrument by an exchange and a token, joined as
//! `NSE|3045`; that is what FlintTrade keeps as the key. Orders take the
//! exchange and the trading symbol instead, such as `SBIN-EQ`.
//!
//! There is no Python side to match, so nothing here is on the [`super::wire`]
//! boundary.

use rust_decimal::Decimal;

use super::{
    Broker, BrokerErrorKind, BrokerMapError, MapErrorKind, MapResult, OrderStatus, Validity,
    lookup_status, reverse,
};
use crate::codes::{Exchange, OrderType, Product, Side};

const BROKER: Broker = Broker::TradeSmart;

fn refuse(kind: MapErrorKind, value: &str) -> BrokerMapError {
    BrokerMapError::new(BROKER, kind, value)
}

/// FlintTrade exchange to TradeSmart exchange.
pub const EXCHANGES: &[(Exchange, &str)] = &[
    (Exchange::Nse, "NSE"),
    (Exchange::Bse, "BSE"),
    (Exchange::Nfo, "NFO"),
    (Exchange::Bfo, "BFO"),
    (Exchange::Cds, "CDS"),
    (Exchange::Bcd, "BCD"),
    (Exchange::Mcx, "MCX"),
];

/// FlintTrade product to TradeSmart product.
pub const PRODUCTS: &[(Product, &str)] = &[
    (Product::Cnc, "C"),
    (Product::Mis, "I"),
    (Product::Nrml, "M"),
    (Product::Mtf, "F"),
];

/// FlintTrade order type to TradeSmart price type.
pub const ORDER_TYPES: &[(OrderType, &str)] = &[
    (OrderType::Limit, "LMT"),
    (OrderType::Market, "MKT"),
    (OrderType::StopLimit, "SL-LMT"),
    (OrderType::StopMarket, "SL-MKT"),
];

/// TradeSmart order statuses, by [`super::status_key`].
pub const STATUSES: &[(&str, OrderStatus)] = &[
    ("PENDING", OrderStatus::Open),
    ("OPEN", OrderStatus::Open),
    ("TRIGGER_PENDING", OrderStatus::TriggerPending),
    ("COMPLETE", OrderStatus::Complete),
    ("CANCELED", OrderStatus::Cancelled),
    ("CANCELLED", OrderStatus::Cancelled),
    ("REJECTED", OrderStatus::Rejected),
];

/// The FlintTrade exchange for a TradeSmart exchange.
///
/// # Errors
///
/// `unknown_exchange` for one FlintTrade has no name for.
pub fn from_tradesmart_exchange(value: &str) -> MapResult<Exchange> {
    reverse(EXCHANGES, value).ok_or_else(|| refuse(MapErrorKind::UnknownExchange, value))
}

/// The exchange and token of a key such as `NFO|43210`.
///
/// # Errors
///
/// `bad_instrument` for a key without a `|` and a token of digits after it,
/// and `unknown_exchange`.
pub fn from_tradesmart_key(key: &str) -> MapResult<(Exchange, &str)> {
    let (exchange, token) = key
        .split_once('|')
        .filter(|(_, token)| !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| refuse(MapErrorKind::BadInstrument, key))?;
    Ok((from_tradesmart_exchange(exchange)?, token))
}

/// FlintTrade's symbol for a trading symbol: NSE shares of the normal series
/// lose their `-EQ`.
#[must_use]
pub fn from_tradesmart_symbol(exchange: Exchange, symbol: &str) -> &str {
    match exchange {
        Exchange::Nse => symbol.strip_suffix("-EQ").unwrap_or(symbol),
        _ => symbol,
    }
}

/// The side for a TradeSmart transaction type.
///
/// # Errors
///
/// `unknown_side` for anything but `B` or `S`.
pub fn from_tradesmart_side(value: &str) -> MapResult<Side> {
    match value {
        "B" => Ok(Side::Buy),
        "S" => Ok(Side::Sell),
        _ => Err(refuse(MapErrorKind::UnknownSide, value)),
    }
}

/// The product for a TradeSmart product. Cover (`H`) and bracket (`B`)
/// orders are intraday.
///
/// # Errors
///
/// `unknown_product` for one FlintTrade has no name for.
pub fn from_tradesmart_product(value: &str) -> MapResult<Product> {
    match value {
        "H" | "B" => Ok(Product::Mis),
        _ => reverse(PRODUCTS, value).ok_or_else(|| refuse(MapErrorKind::UnknownProduct, value)),
    }
}

/// The order type for a TradeSmart price type.
///
/// # Errors
///
/// `unknown_order_type` for a type TradeSmart does not document.
pub fn from_tradesmart_order_type(value: &str) -> MapResult<OrderType> {
    reverse(ORDER_TYPES, value).ok_or_else(|| refuse(MapErrorKind::UnknownOrderType, value))
}

/// The validity for a TradeSmart validity.
///
/// # Errors
///
/// `unknown_validity` for anything but `DAY` or `IOC`. `EOS`, good to the
/// end of the session, has no name in FlintTrade.
pub fn from_tradesmart_validity(value: &str) -> MapResult<Validity> {
    match value {
        "DAY" => Ok(Validity::Day),
        "IOC" => Ok(Validity::Ioc),
        _ => Err(refuse(MapErrorKind::UnknownValidity, value)),
    }
}

/// FlintTrade's status for a TradeSmart order status.
///
/// # Errors
///
/// `unknown_status` for a status TradeSmart does not document.
pub fn from_tradesmart_order_status(
    raw: &str,
    quantity: Decimal,
    filled: Decimal,
) -> MapResult<OrderStatus> {
    lookup_status(BROKER, STATUSES, raw, quantity, filled)
}

/// FlintTrade's class for a TradeSmart error, from its HTTP status.
/// TradeSmart gives its reason only as text, which is not read.
#[must_use]
pub const fn tradesmart_error_kind(http_status: Option<u16>) -> BrokerErrorKind {
    match http_status {
        Some(401) => BrokerErrorKind::SessionExpired,
        Some(403) => BrokerErrorKind::AuthFailed,
        Some(429) => BrokerErrorKind::RateLimited,
        Some(500..) => BrokerErrorKind::BrokerInternal,
        _ => BrokerErrorKind::Unclassified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_names_its_exchange_and_token() {
        assert_eq!(from_tradesmart_key("NSE|3045"), Ok((Exchange::Nse, "3045")));
        for bad in ["NSE", "NSE|", "NSE|SBIN-EQ", "LSE|1", "NSE:3045", ""] {
            assert!(from_tradesmart_key(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_a_normal_share_on_nse_loses_its_series() {
        assert_eq!(from_tradesmart_symbol(Exchange::Nse, "SBIN-EQ"), "SBIN");
        assert_eq!(from_tradesmart_symbol(Exchange::Nse, "ABC-BE"), "ABC-BE");
        assert_eq!(from_tradesmart_symbol(Exchange::Bse, "X-EQ"), "X-EQ");
    }
}
