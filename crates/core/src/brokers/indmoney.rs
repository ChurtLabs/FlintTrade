//! INDmoney (INDstocks API) field mappings.
//!
//! INDstocks trades NSE and BSE equity and derivatives only. Orders name an
//! exchange and a segment (`EQUITY`/`DERIVATIVE`); reads also use
//! `NSE_EQ`-style segments; quotes key instruments as `PREFIX_TOKEN` scrip
//! codes. Normal orders are `MARKET` or `LIMIT` only. Quantities are units.

use rust_decimal::Decimal;

use super::{
    AttemptState, Broker, BrokerErrorKind, BrokerMapError, MapErrorKind, MapResult, OrderStatus,
    Validity, forward, lookup_status, reverse, units_quantity,
};
use crate::codes::{Exchange, OrderType, Product, Side};

const BROKER: Broker = Broker::IndMoney;

fn refuse(kind: MapErrorKind, value: impl Into<String>) -> BrokerMapError {
    BrokerMapError::new(BROKER, kind, value)
}

/// FlintTrade exchange to the order API's `(exchange, segment)`.
pub const ORDER_EXCHANGES: &[(Exchange, (&str, &str))] = &[
    (Exchange::Nse, ("NSE", "EQUITY")),
    (Exchange::Bse, ("BSE", "EQUITY")),
    (Exchange::Nfo, ("NSE", "DERIVATIVE")),
    (Exchange::Bfo, ("BSE", "DERIVATIVE")),
];

/// FlintTrade exchange to the `exchange_segment` that trade and holding rows
/// carry.
pub const EXCHANGE_SEGMENTS: &[(Exchange, &str)] = &[
    (Exchange::Nse, "NSE_EQ"),
    (Exchange::Bse, "BSE_EQ"),
    (Exchange::Nfo, "NSE_FNO"),
    (Exchange::Bfo, "BSE_FNO"),
];

/// FlintTrade exchange to the scrip-code prefix of the quote and history APIs.
pub const SCRIP_PREFIXES: &[(Exchange, &str)] = &[
    (Exchange::Nse, "NSE"),
    (Exchange::Bse, "BSE"),
    (Exchange::Nfo, "NFO"),
    (Exchange::Bfo, "BFO"),
    (Exchange::NseIndex, "NIDX"),
    (Exchange::BseIndex, "BIDX"),
];

/// FlintTrade product to INDstocks product. MTF is not offered.
pub const PRODUCTS: &[(Product, &str)] = &[
    (Product::Mis, "INTRADAY"),
    (Product::Cnc, "CNC"),
    (Product::Nrml, "MARGIN"),
];

/// FlintTrade order type to INDstocks order type, for normal orders.
pub const ORDER_TYPES: &[(OrderType, &str)] =
    &[(OrderType::Market, "MARKET"), (OrderType::Limit, "LIMIT")];

/// FlintTrade side to INDstocks `txn_type`.
pub const SIDES: &[(Side, &str)] = &[(Side::Buy, "BUY"), (Side::Sell, "SELL")];

/// INDstocks order statuses, by [`super::status_key`]: the REST order book's
/// and the smart-order rows'.
pub const STATUSES: &[(&str, OrderStatus)] = &[
    ("CREATED", OrderStatus::Open),
    ("INITIATED", OrderStatus::Open),
    ("QUEUED", OrderStatus::Open),
    ("PROCESSING", OrderStatus::Open),
    ("PENDING", OrderStatus::Open),
    ("O_PENDING", OrderStatus::Open),
    ("OPEN", OrderStatus::Open),
    ("MODIFIED", OrderStatus::Open),
    ("SL_PENDING", OrderStatus::TriggerPending),
    ("TRIGGER_PENDING", OrderStatus::TriggerPending),
    ("PARTIALLY_FILLED", OrderStatus::PartiallyFilled),
    ("PARTIALLY_EXECUTED", OrderStatus::PartiallyFilled),
    ("SUCCESS", OrderStatus::Complete),
    ("EXECUTED", OrderStatus::Complete),
    ("CANCEL_PENDING", OrderStatus::CancelPending),
    ("CANCEL_REQUESTED", OrderStatus::CancelPending),
    ("CANCELLATION_PENDING", OrderStatus::CancelPending),
    ("CANCELLATION_REQUESTED", OrderStatus::CancelPending),
    ("CANCELLED", OrderStatus::Cancelled),
    ("PARTIALLY_FILLED_CANCELLED", OrderStatus::Cancelled),
    ("EXPIRED", OrderStatus::Expired),
    ("PARTIALLY_FILLED_EXPIRED", OrderStatus::Expired),
    ("FAILED", OrderStatus::Rejected),
    ("REJECTED", OrderStatus::Rejected),
];

/// INDstocks REST statuses that classify a placement attempt, matched
/// exactly as the broker writes them.
pub const ATTEMPT_STATES: &[(&str, AttemptState)] = &[
    ("SUCCESS", AttemptState::Filled),
    ("CANCELLED", AttemptState::Cancelled),
    ("PARTIALLY FILLED - CANCELLED", AttemptState::Cancelled),
    ("EXPIRED", AttemptState::Expired),
    ("PARTIALLY FILLED - EXPIRED", AttemptState::Expired),
    ("PARTIALLY FILLED", AttemptState::PartiallyFilled),
    ("INITIATED", AttemptState::Acknowledged),
    ("QUEUED", AttemptState::Submitting),
    ("PROCESSING", AttemptState::Submitting),
    ("O-PENDING", AttemptState::Working),
    ("SL-PENDING", AttemptState::Working),
    ("PENDING", AttemptState::Working),
    ("MODIFIED", AttemptState::Working),
    ("CANCEL_PENDING", AttemptState::CancelPending),
    ("CANCEL_REQUESTED", AttemptState::CancelPending),
    ("CANCEL PENDING", AttemptState::CancelPending),
    ("CANCEL REQUESTED", AttemptState::CancelPending),
    ("CANCEL-PENDING", AttemptState::CancelPending),
    ("CANCEL-REQUESTED", AttemptState::CancelPending),
    ("CANCELLATION_PENDING", AttemptState::CancelPending),
    ("CANCELLATION_REQUESTED", AttemptState::CancelPending),
    ("CANCELLATION PENDING", AttemptState::CancelPending),
    ("CANCELLATION REQUESTED", AttemptState::CancelPending),
];

/// The order API's `(exchange, segment)` for a FlintTrade exchange.
///
/// # Errors
///
/// `unsupported_exchange` for anything but NSE, BSE, NFO or BFO.
pub fn to_indmoney_exchange(exchange: Exchange) -> MapResult<(&'static str, &'static str)> {
    ORDER_EXCHANGES
        .iter()
        .find(|(code, _)| *code == exchange)
        .map(|&(_, pair)| pair)
        .ok_or_else(|| refuse(MapErrorKind::UnsupportedExchange, exchange.code()))
}

/// The FlintTrade exchange for an order row's `exchange` and `segment`, in
/// any case.
///
/// # Errors
///
/// `unknown_exchange` for a pair INDstocks does not document.
pub fn from_indmoney_exchange(exchange: &str, segment: &str) -> MapResult<Exchange> {
    let (exchange_upper, segment_upper) = (exchange.to_uppercase(), segment.to_uppercase());
    ORDER_EXCHANGES
        .iter()
        .find(|(_, (ex, seg))| *ex == exchange_upper && *seg == segment_upper)
        .map(|&(code, _)| code)
        .ok_or_else(|| {
            refuse(
                MapErrorKind::UnknownExchange,
                format!("{exchange}/{segment}"),
            )
        })
}

/// The FlintTrade exchange for a trade or holding row's `exchange_segment`,
/// in any case.
///
/// # Errors
///
/// `unknown_exchange` for a segment INDstocks does not document.
pub fn from_indmoney_exchange_segment(segment: &str) -> MapResult<Exchange> {
    reverse(EXCHANGE_SEGMENTS, &segment.to_uppercase())
        .ok_or_else(|| refuse(MapErrorKind::UnknownExchange, segment))
}

/// The quote API's scrip code, `PREFIX_TOKEN`, for an instrument.
///
/// # Errors
///
/// `unsupported_exchange` for an exchange without a scrip prefix, and
/// `bad_instrument` for an empty token or one holding `_` or whitespace.
pub fn to_indmoney_scrip_code(exchange: Exchange, token: &str) -> MapResult<String> {
    let prefix = forward(SCRIP_PREFIXES, exchange)
        .ok_or_else(|| refuse(MapErrorKind::UnsupportedExchange, exchange.code()))?;
    if token.is_empty() || token.contains('_') || token.chars().any(char::is_whitespace) {
        return Err(refuse(MapErrorKind::BadInstrument, token));
    }
    Ok(format!("{prefix}_{token}"))
}

/// The exchange and token of a scrip code.
///
/// # Errors
///
/// `bad_instrument` for a code without `_` and a token after it, and
/// `unknown_exchange` for an unknown prefix.
pub fn from_indmoney_scrip_code(scrip: &str) -> MapResult<(Exchange, &str)> {
    let (prefix, token) = scrip
        .split_once('_')
        .filter(|(_, token)| !token.is_empty())
        .ok_or_else(|| refuse(MapErrorKind::BadInstrument, scrip))?;
    let exchange = reverse(SCRIP_PREFIXES, &prefix.to_uppercase())
        .ok_or_else(|| refuse(MapErrorKind::UnknownExchange, prefix))?;
    Ok((exchange, token))
}

/// The segment an INDstocks order id names: `DRV-` derivative parents and
/// `EQ-` equity parents. Smart-order (`GTT-`) and other ids name none.
#[must_use]
pub fn indmoney_order_id_segment(order_id: &str) -> Option<&'static str> {
    if order_id.starts_with("DRV-") {
        Some("DERIVATIVE")
    } else if order_id.starts_with("EQ-") {
        Some("EQUITY")
    } else {
        None
    }
}

/// The INDstocks `txn_type` for a side.
#[must_use]
pub const fn to_indmoney_side(side: Side) -> &'static str {
    match side {
        Side::Buy => "BUY",
        Side::Sell => "SELL",
    }
}

/// The side for an INDstocks `txn_type`.
///
/// # Errors
///
/// `unknown_side` for anything but `BUY` or `SELL`.
pub fn from_indmoney_side(value: &str) -> MapResult<Side> {
    reverse(SIDES, value).ok_or_else(|| refuse(MapErrorKind::UnknownSide, value))
}

/// The INDstocks product for a product.
///
/// # Errors
///
/// `unsupported_product` for MTF.
pub fn to_indmoney_product(product: Product) -> MapResult<&'static str> {
    forward(PRODUCTS, product)
        .ok_or_else(|| refuse(MapErrorKind::UnsupportedProduct, product.code()))
}

/// The product for an INDstocks product, in any case.
///
/// # Errors
///
/// `unknown_product` for a product INDstocks does not document.
pub fn from_indmoney_product(value: &str) -> MapResult<Product> {
    reverse(PRODUCTS, &value.to_uppercase())
        .ok_or_else(|| refuse(MapErrorKind::UnknownProduct, value))
}

/// The INDstocks order type for a normal order.
///
/// # Errors
///
/// `unsupported_order_type` for SL and SL-M, which normal orders do not take.
pub fn to_indmoney_order_type(order_type: OrderType) -> MapResult<&'static str> {
    forward(ORDER_TYPES, order_type)
        .ok_or_else(|| refuse(MapErrorKind::UnsupportedOrderType, order_type.code()))
}

/// The order type for an INDstocks order type.
///
/// # Errors
///
/// `unknown_order_type` for anything but `MARKET` or `LIMIT`.
pub fn from_indmoney_order_type(value: &str) -> MapResult<OrderType> {
    reverse(ORDER_TYPES, value).ok_or_else(|| refuse(MapErrorKind::UnknownOrderType, value))
}

/// The INDstocks validity for a normal order: `DAY` or `IOC`.
///
/// # Errors
///
/// `unsupported_validity` for GTT.
pub fn to_indmoney_validity(validity: Validity) -> MapResult<&'static str> {
    match validity {
        Validity::Day => Ok("DAY"),
        Validity::Ioc => Ok("IOC"),
        Validity::Gtt => Err(refuse(MapErrorKind::UnsupportedValidity, validity.code())),
    }
}

/// FlintTrade's status for an INDstocks order status.
///
/// # Errors
///
/// `unknown_status` for a status INDstocks does not document.
pub fn from_indmoney_order_status(
    raw: &str,
    quantity: Decimal,
    filled: Decimal,
) -> MapResult<OrderStatus> {
    lookup_status(BROKER, STATUSES, raw, quantity, filled)
}

/// What an INDstocks REST status says about a placement attempt. Only the
/// exact strings in [`ATTEMPT_STATES`] classify one.
///
/// # Errors
///
/// `unknown_status` for any other status.
pub fn indmoney_attempt_state(raw: &str) -> MapResult<AttemptState> {
    ATTEMPT_STATES
        .iter()
        .find(|(name, _)| *name == raw)
        .map(|&(_, state)| state)
        .ok_or_else(|| refuse(MapErrorKind::UnknownStatus, raw))
}

/// The quantity INDstocks takes for `units`: the same units, positive, and a
/// whole number of `lot_size` lots on a derivative exchange.
///
/// # Errors
///
/// `unsupported_exchange` off NSE, BSE, NFO and BFO, and `bad_quantity`,
/// `missing_lot_size` or `not_whole_lots`.
pub fn to_indmoney_quantity(
    exchange: Exchange,
    units: u64,
    lot_size: Option<u64>,
) -> MapResult<u64> {
    to_indmoney_exchange(exchange)?;
    units_quantity(BROKER, exchange, units, lot_size)
}

/// FlintTrade's class for an INDstocks error answer, from its HTTP status,
/// `error_type` (or `error_code`) and message.
#[must_use]
pub fn indmoney_error_kind(http_status: u16, error_type: &str, message: &str) -> BrokerErrorKind {
    if http_status == 429 {
        return BrokerErrorKind::RateLimited;
    }
    match error_type {
        "TokenException" => BrokerErrorKind::SessionExpired,
        "UserException" => BrokerErrorKind::AuthFailed,
        "OrderException" => {
            let lower = message.to_lowercase();
            if lower.contains("margin") && lower.contains("exceed") {
                BrokerErrorKind::InsufficientFunds
            } else {
                BrokerErrorKind::OrderRejected
            }
        }
        "InputException" | "RequestValidationException" => BrokerErrorKind::OrderInvalid,
        "DataException" => BrokerErrorKind::DataError,
        "GatewayTimeoutException" => BrokerErrorKind::Timeout,
        "NetworkException" | "ServiceUnavailableException" => BrokerErrorKind::Network,
        _ if error_type == "GeneralException" || http_status >= 500 => {
            BrokerErrorKind::BrokerInternal
        }
        _ => BrokerErrorKind::Unclassified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrip_codes_round_trip() {
        let code = to_indmoney_scrip_code(Exchange::NseIndex, "26000").unwrap();
        assert_eq!(code, "NIDX_26000");
        assert_eq!(
            from_indmoney_scrip_code(&code),
            Ok((Exchange::NseIndex, "26000"))
        );
        assert!(from_indmoney_scrip_code("MCX_1").is_err());
    }

    #[test]
    fn attempt_states_are_exact() {
        assert_eq!(
            indmoney_attempt_state("PARTIALLY FILLED - CANCELLED"),
            Ok(AttemptState::Cancelled)
        );
        assert!(indmoney_attempt_state("success").is_err());
    }
}
