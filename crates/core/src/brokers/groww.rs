//! Groww field mappings.
//!
//! Groww's trading API names an order's market by an exchange (`NSE`, `BSE`)
//! and a segment (`CASH`, `FNO`), and keys quotes as `EXCHANGE_SYMBOL`. Its
//! annexure documents products `CNC`, `MIS` and `NRML`, order types `LIMIT`,
//! `MARKET`, `SL` and `SL_M`, and validity `DAY` only; nothing else is read
//! or written here. Quantities are units.

use rust_decimal::Decimal;

use super::{
    Broker, BrokerErrorKind, BrokerMapError, MapErrorKind, MapResult, OrderStatus, Validity,
    forward, lookup_status, reverse, units_quantity,
};
use crate::codes::{Exchange, OrderType, Product, Side};

const BROKER: Broker = Broker::Groww;

fn refuse(kind: MapErrorKind, value: impl Into<String>) -> BrokerMapError {
    BrokerMapError::new(BROKER, kind, value)
}

/// FlintTrade exchange to Groww `(exchange, segment)`. Index quotes ride the
/// cash segment, so the index exchanges read back as NSE and BSE.
pub const EXCHANGES: &[(Exchange, (&str, &str))] = &[
    (Exchange::Nse, ("NSE", "CASH")),
    (Exchange::Bse, ("BSE", "CASH")),
    (Exchange::Nfo, ("NSE", "FNO")),
    (Exchange::Bfo, ("BSE", "FNO")),
    (Exchange::NseIndex, ("NSE", "CASH")),
    (Exchange::BseIndex, ("BSE", "CASH")),
];

/// FlintTrade product to Groww product. MTF is not offered.
pub const PRODUCTS: &[(Product, &str)] = &[
    (Product::Mis, "MIS"),
    (Product::Cnc, "CNC"),
    (Product::Nrml, "NRML"),
];

/// FlintTrade order type to Groww order type.
pub const ORDER_TYPES: &[(OrderType, &str)] = &[
    (OrderType::Market, "MARKET"),
    (OrderType::Limit, "LIMIT"),
    (OrderType::StopLimit, "SL"),
    (OrderType::StopMarket, "SL_M"),
];

/// FlintTrade side to Groww transaction type.
pub const SIDES: &[(Side, &str)] = &[(Side::Buy, "BUY"), (Side::Sell, "SELL")];

/// Groww order statuses, by [`super::status_key`]: the twelve of Groww's
/// annexure, and `OPEN`, which its order responses carry.
pub const STATUSES: &[(&str, OrderStatus)] = &[
    ("NEW", OrderStatus::Open),
    ("ACKED", OrderStatus::Open),
    ("APPROVED", OrderStatus::Open),
    ("OPEN", OrderStatus::Open),
    ("TRIGGER_PENDING", OrderStatus::TriggerPending),
    ("MODIFICATION_REQUESTED", OrderStatus::ModificationPending),
    ("CANCELLATION_REQUESTED", OrderStatus::CancelPending),
    ("EXECUTED", OrderStatus::Complete),
    ("COMPLETED", OrderStatus::Complete),
    ("DELIVERY_AWAITED", OrderStatus::DeliveryAwaited),
    ("CANCELLED", OrderStatus::Cancelled),
    ("REJECTED", OrderStatus::Rejected),
    ("FAILED", OrderStatus::Rejected),
];

/// Path markers of Groww's market-data endpoints. A refused session there
/// means the API key lacks market-data access, not that it expired.
pub const MARKET_DATA_ENDPOINTS: &[&str] = &[
    "/live-data/",
    "/historical/",
    "/option-chain/",
    "/instruments/",
    "instrument.csv",
];

/// The Groww `(exchange, segment)` for a FlintTrade exchange.
///
/// # Errors
///
/// `unsupported_exchange` for an exchange Groww's API does not document
/// (MCX and the currency and commodity exchanges included).
pub fn to_groww_exchange(exchange: Exchange) -> MapResult<(&'static str, &'static str)> {
    EXCHANGES
        .iter()
        .find(|(code, _)| *code == exchange)
        .map(|&(_, pair)| pair)
        .ok_or_else(|| refuse(MapErrorKind::UnsupportedExchange, exchange.code()))
}

/// The FlintTrade exchange for a row's `exchange` and `segment`, in any case.
///
/// # Errors
///
/// `unknown_exchange` for a pair Groww does not document.
pub fn from_groww_exchange(exchange: &str, segment: &str) -> MapResult<Exchange> {
    let (ex, seg) = (exchange.to_uppercase(), segment.to_uppercase());
    match (ex.as_str(), seg.as_str()) {
        ("NSE", "CASH") => Ok(Exchange::Nse),
        ("BSE", "CASH") => Ok(Exchange::Bse),
        ("NSE", "FNO") => Ok(Exchange::Nfo),
        ("BSE", "FNO") => Ok(Exchange::Bfo),
        _ => Err(refuse(
            MapErrorKind::UnknownExchange,
            format!("{exchange}/{segment}"),
        )),
    }
}

/// The quote key `EXCHANGE_SYMBOL` (such as `NSE_RELIANCE`) for a trading
/// symbol.
///
/// # Errors
///
/// `unsupported_exchange` as [`to_groww_exchange`], and `bad_instrument` for
/// a blank symbol, one with space at either end, or one with a control
/// character.
pub fn to_groww_exchange_symbol(exchange: Exchange, symbol: &str) -> MapResult<String> {
    let (ex, _) = to_groww_exchange(exchange)?;
    if symbol.is_empty() || symbol.trim() != symbol || symbol.chars().any(char::is_control) {
        return Err(refuse(MapErrorKind::BadInstrument, symbol));
    }
    Ok(format!("{ex}_{symbol}"))
}

/// The Groww transaction type for a side.
#[must_use]
pub const fn to_groww_side(side: Side) -> &'static str {
    match side {
        Side::Buy => "BUY",
        Side::Sell => "SELL",
    }
}

/// The side for a Groww transaction type, in any case.
///
/// # Errors
///
/// `unknown_side` for anything but `BUY` or `SELL`.
pub fn from_groww_side(value: &str) -> MapResult<Side> {
    reverse(SIDES, &value.to_uppercase()).ok_or_else(|| refuse(MapErrorKind::UnknownSide, value))
}

/// The Groww product for a product.
///
/// # Errors
///
/// `unsupported_product` for MTF, which Groww's API does not offer.
pub fn to_groww_product(product: Product) -> MapResult<&'static str> {
    forward(PRODUCTS, product)
        .ok_or_else(|| refuse(MapErrorKind::UnsupportedProduct, product.code()))
}

/// The product for a Groww product, in any case.
///
/// # Errors
///
/// `unknown_product` for anything but `CNC`, `MIS` or `NRML`.
pub fn from_groww_product(value: &str) -> MapResult<Product> {
    reverse(PRODUCTS, &value.to_uppercase())
        .ok_or_else(|| refuse(MapErrorKind::UnknownProduct, value))
}

/// The Groww order type for an order type.
#[must_use]
pub const fn to_groww_order_type(order_type: OrderType) -> &'static str {
    match order_type {
        OrderType::Market => "MARKET",
        OrderType::Limit => "LIMIT",
        OrderType::StopLimit => "SL",
        OrderType::StopMarket => "SL_M",
    }
}

/// The order type for a Groww order type, in any case.
///
/// # Errors
///
/// `unknown_order_type` for anything but `MARKET`, `LIMIT`, `SL` or `SL_M`.
pub fn from_groww_order_type(value: &str) -> MapResult<OrderType> {
    reverse(ORDER_TYPES, &value.to_uppercase())
        .ok_or_else(|| refuse(MapErrorKind::UnknownOrderType, value))
}

/// The Groww validity: `DAY`.
///
/// # Errors
///
/// `unsupported_validity` for IOC and GTT, which Groww's annexure does not
/// list for orders.
pub fn to_groww_validity(validity: Validity) -> MapResult<&'static str> {
    match validity {
        Validity::Day => Ok("DAY"),
        Validity::Ioc | Validity::Gtt => {
            Err(refuse(MapErrorKind::UnsupportedValidity, validity.code()))
        }
    }
}

/// The validity for a Groww validity.
///
/// # Errors
///
/// `unknown_validity` for anything but `DAY`.
pub fn from_groww_validity(value: &str) -> MapResult<Validity> {
    match value {
        "DAY" => Ok(Validity::Day),
        _ => Err(refuse(MapErrorKind::UnknownValidity, value)),
    }
}

/// FlintTrade's status for a Groww order status.
///
/// # Errors
///
/// `unknown_status` for a status Groww does not document.
pub fn from_groww_order_status(
    raw: &str,
    quantity: Decimal,
    filled: Decimal,
) -> MapResult<OrderStatus> {
    lookup_status(BROKER, STATUSES, raw, quantity, filled)
}

/// The quantity Groww takes for `units`: the same units, positive, and a
/// whole number of `lot_size` lots on a derivative exchange.
///
/// # Errors
///
/// `unsupported_exchange` as [`to_groww_exchange`], then `bad_quantity`,
/// `missing_lot_size` or `not_whole_lots`.
pub fn to_groww_quantity(exchange: Exchange, units: u64, lot_size: Option<u64>) -> MapResult<u64> {
    to_groww_exchange(exchange)?;
    units_quantity(BROKER, exchange, units, lot_size)
}

/// Whether a request path is one of Groww's market-data endpoints.
#[must_use]
pub fn is_groww_market_data_endpoint(endpoint: &str) -> bool {
    let path = endpoint.trim().to_lowercase();
    MARKET_DATA_ENDPOINTS
        .iter()
        .any(|marker| path.contains(marker))
}

/// FlintTrade's class for a Groww error answer, from its HTTP status (200
/// for a `FAILURE` envelope), its message and the request path. The checks
/// run in this order: a refused session on a market-data endpoint (no
/// market-data access), an expired session, any other 403, rate limiting,
/// funds, quantity, price, instrument, a closed market, then a rejected
/// order below 500 and a broker failure from 500 up.
#[must_use]
pub fn groww_error_kind(http_status: u16, message: &str, endpoint: &str) -> BrokerErrorKind {
    let msg = message.trim().to_lowercase();
    let has = |word: &str| msg.contains(word);
    if matches!(http_status, 401 | 403)
        && is_groww_market_data_endpoint(endpoint)
        && (has("forbidden") || has("authentication required") || has("access denied"))
    {
        BrokerErrorKind::DataError
    } else if http_status == 401 || has("unauthor") || has("expired") || has("invalid token") {
        BrokerErrorKind::SessionExpired
    } else if http_status == 403 {
        BrokerErrorKind::Unclassified
    } else if http_status == 429 || has("rate limit") {
        BrokerErrorKind::RateLimited
    } else if has("margin") || has("fund") || has("balance") {
        BrokerErrorKind::InsufficientFunds
    } else if has("quantity") || has("lot") {
        BrokerErrorKind::InvalidQuantity
    } else if has("price") || has("circuit") {
        BrokerErrorKind::InvalidPrice
    } else if has("symbol") || has("instrument") || has("scrip") {
        BrokerErrorKind::InvalidSymbol
    } else if has("market") && (has("closed") || has("hour")) {
        BrokerErrorKind::MarketClosed
    } else if http_status >= 500 {
        BrokerErrorKind::BrokerInternal
    } else {
        BrokerErrorKind::OrderRejected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exchange_pairs() {
        assert_eq!(to_groww_exchange(Exchange::Nfo), Ok(("NSE", "FNO")));
        assert_eq!(from_groww_exchange("bse", "fno"), Ok(Exchange::Bfo));
        assert!(to_groww_exchange(Exchange::Mcx).is_err());
        assert!(from_groww_exchange("MCX", "COMMODITY").is_err());
        assert!(from_groww_exchange("NSE", "").is_err());
    }

    #[test]
    fn exchange_symbols() {
        assert_eq!(
            to_groww_exchange_symbol(Exchange::Nse, "RELIANCE").unwrap(),
            "NSE_RELIANCE"
        );
        assert!(to_groww_exchange_symbol(Exchange::Nse, "").is_err());
        assert!(to_groww_exchange_symbol(Exchange::Nse, " X").is_err());
        assert!(to_groww_exchange_symbol(Exchange::Mcx, "GOLD").is_err());
    }

    #[test]
    fn server_errors_are_not_rejections() {
        assert_eq!(
            groww_error_kind(500, "Internal server error", "/v1/order/create"),
            BrokerErrorKind::BrokerInternal
        );
        assert_eq!(
            groww_error_kind(403, "Forbidden", "/v1/live-data/quote"),
            BrokerErrorKind::DataError
        );
        assert_eq!(
            groww_error_kind(400, "Market is closed", "/v1/order/create"),
            BrokerErrorKind::MarketClosed
        );
    }
}
