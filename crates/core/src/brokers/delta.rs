//! Delta Exchange field mappings.
//!
//! Delta lists crypto derivatives, which FlintTrade files under the `CRYPTO`
//! exchange. Sides and order types are lower case (`buy`, `limit_order`); a
//! stop is a plain order type plus `stop_order_type`. Contracts trade around
//! the clock, so a day order becomes good-till-cancelled. Quantities are whole
//! contracts, never coins. Delta has no product codes: margin mode is not a
//! FlintTrade product, so no product mapping exists here.

use rust_decimal::Decimal;
use time::Date;

use super::{
    AttemptState, Broker, BrokerErrorKind, BrokerMapError, MapErrorKind, MapResult, OrderStatus,
    Validity, promote_partial,
};
use crate::codes::{Exchange, OrderType, Side};

const BROKER: Broker = Broker::Delta;

fn refuse(kind: MapErrorKind, value: impl Into<String>) -> BrokerMapError {
    BrokerMapError::new(BROKER, kind, value)
}

/// The stop kind Delta's stop-loss orders carry in `stop_order_type`.
pub const STOP_LOSS: &str = "stop_loss_order";

/// Delta's order states and FlintTrade's status for each. `closed` is
/// missing: it needs the fill counts (see [`from_delta_order_status`]).
pub const STATUSES: &[(&str, OrderStatus)] = &[
    ("open", OrderStatus::Open),
    ("pending", OrderStatus::Open),
    ("cancelled", OrderStatus::Cancelled),
    ("canceled", OrderStatus::Cancelled),
];

/// The exchange for every Delta instrument.
///
/// # Errors
///
/// `unsupported_exchange` for anything but `CRYPTO`.
pub fn to_delta_exchange(exchange: Exchange) -> MapResult<()> {
    if exchange == Exchange::Crypto {
        Ok(())
    } else {
        Err(refuse(MapErrorKind::UnsupportedExchange, exchange.code()))
    }
}

/// Delta's `side` for a side.
#[must_use]
pub const fn to_delta_side(side: Side) -> &'static str {
    match side {
        Side::Buy => "buy",
        Side::Sell => "sell",
    }
}

/// The side for Delta's `side`.
///
/// # Errors
///
/// `unknown_side` for anything but `buy` or `sell`.
pub fn from_delta_side(value: &str) -> MapResult<Side> {
    match value {
        "buy" => Ok(Side::Buy),
        "sell" => Ok(Side::Sell),
        _ => Err(refuse(MapErrorKind::UnknownSide, value)),
    }
}

/// Delta's `order_type` and `stop_order_type` for an order type.
#[must_use]
pub const fn to_delta_order_type(order_type: OrderType) -> (&'static str, Option<&'static str>) {
    match order_type {
        OrderType::Market => ("market_order", None),
        OrderType::Limit => ("limit_order", None),
        OrderType::StopLimit => ("limit_order", Some(STOP_LOSS)),
        OrderType::StopMarket => ("market_order", Some(STOP_LOSS)),
    }
}

/// The order type for Delta's `order_type` and `stop_order_type` (blank when
/// the row has none).
///
/// # Errors
///
/// `unknown_order_type` for an order type other than `limit_order` or
/// `market_order`, and `unsupported_order_type` for a stop kind other than
/// `stop_loss_order` (a take-profit is not a FlintTrade stop-loss).
pub fn from_delta_order_type(order_type: &str, stop_order_type: &str) -> MapResult<OrderType> {
    let market = match order_type {
        "market_order" => true,
        "limit_order" => false,
        _ => return Err(refuse(MapErrorKind::UnknownOrderType, order_type)),
    };
    match (stop_order_type, market) {
        ("", true) => Ok(OrderType::Market),
        ("", false) => Ok(OrderType::Limit),
        (STOP_LOSS, true) => Ok(OrderType::StopMarket),
        (STOP_LOSS, false) => Ok(OrderType::StopLimit),
        _ => Err(refuse(MapErrorKind::UnsupportedOrderType, stop_order_type)),
    }
}

/// Delta's `time_in_force`. Contracts trade around the clock with no Indian
/// trading day, so DAY becomes `gtc`.
///
/// # Errors
///
/// `unsupported_validity` for GTT.
pub fn to_delta_validity(validity: Validity) -> MapResult<&'static str> {
    match validity {
        Validity::Day => Ok("gtc"),
        Validity::Ioc => Ok("ioc"),
        Validity::Gtt => Err(refuse(MapErrorKind::UnsupportedValidity, validity.code())),
    }
}

/// FlintTrade's status for a Delta order `state`, given its `size` and
/// `unfilled_size` in contracts. A `closed` order with nothing unfilled is
/// complete; a `closed` order with contracts unfilled does not say whether it
/// was cancelled or expired, so it is refused. A working order with some
/// contracts filled is partially filled.
///
/// # Errors
///
/// `unknown_status` for a state Delta does not document, `ambiguous_status`
/// for a partly unfilled `closed` order, and `bad_quantity` when the unfilled
/// size is more than the size.
pub fn from_delta_order_status(
    state: &str,
    size: Decimal,
    unfilled: Decimal,
) -> MapResult<OrderStatus> {
    if unfilled > size || unfilled < Decimal::ZERO {
        return Err(refuse(MapErrorKind::BadQuantity, unfilled.to_string()));
    }
    if state == "closed" {
        return if unfilled.is_zero() {
            Ok(OrderStatus::Complete)
        } else {
            Err(refuse(MapErrorKind::AmbiguousStatus, state))
        };
    }
    let status = STATUSES
        .iter()
        .find(|(name, _)| *name == state)
        .map(|&(_, status)| status)
        .ok_or_else(|| refuse(MapErrorKind::UnknownStatus, state))?;
    Ok(promote_partial(status, size, size - unfilled))
}

/// What a Delta order `state` says about its placement attempt: `open` is
/// working, `cancelled` cancelled, and a `closed` order with nothing unfilled
/// filled. A `pending` stop has no attempt class yet.
///
/// # Errors
///
/// `unknown_status` for any other state, and the errors of
/// [`from_delta_order_status`].
pub fn delta_attempt_state(
    state: &str,
    size: Decimal,
    unfilled: Decimal,
) -> MapResult<AttemptState> {
    match from_delta_order_status(state, size, unfilled)? {
        OrderStatus::Open if state == "open" => Ok(AttemptState::Working),
        OrderStatus::Cancelled => Ok(AttemptState::Cancelled),
        OrderStatus::Complete => Ok(AttemptState::Filled),
        _ => Err(refuse(MapErrorKind::UnknownStatus, state)),
    }
}

/// Delta's `product_symbol` from a FlintTrade symbol, which may carry a
/// `CRYPTO:` prefix.
///
/// # Errors
///
/// `bad_instrument` for an empty symbol or another exchange's prefix.
pub fn to_delta_symbol(symbol: &str) -> MapResult<&str> {
    let text = match symbol.split_once(':') {
        Some((prefix, rest)) if prefix.trim() == Exchange::Crypto.code() => rest.trim(),
        Some(_) => return Err(refuse(MapErrorKind::BadInstrument, symbol)),
        None => symbol.trim(),
    };
    if text.is_empty() {
        Err(refuse(MapErrorKind::BadInstrument, symbol))
    } else {
        Ok(text)
    }
}

/// Delta's order `size` for a quantity in contracts.
///
/// # Errors
///
/// `bad_quantity` for zero.
pub fn to_delta_quantity(contracts: u64) -> MapResult<u64> {
    if contracts == 0 {
        Err(refuse(MapErrorKind::BadQuantity, "0"))
    } else {
        Ok(contracts)
    }
}

/// A Delta contract count as Delta writes it: ASCII digits, with a leading
/// `-` allowed only for a signed position size.
///
/// # Errors
///
/// `bad_quantity` for anything else, or zero where a positive count is needed.
pub fn from_delta_contracts(text: &str, signed: bool, positive: bool) -> MapResult<i64> {
    let digits = if signed {
        text.strip_prefix('-').unwrap_or(text)
    } else {
        text
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(refuse(MapErrorKind::BadQuantity, text));
    }
    let value: i64 = text
        .parse()
        .map_err(|_| refuse(MapErrorKind::BadQuantity, text))?;
    if (positive && value <= 0) || (!signed && value < 0) {
        return Err(refuse(MapErrorKind::BadQuantity, text));
    }
    Ok(value)
}

/// Delta's option-chain expiry, `DD-MM-YYYY`.
#[must_use]
pub fn to_delta_option_expiry(expiry: Date) -> String {
    format!(
        "{:02}-{:02}-{:04}",
        expiry.day(),
        u8::from(expiry.month()),
        expiry.year()
    )
}

/// FlintTrade's class for a Delta error answer, from its HTTP status, error
/// code and message. Delta gives no fine-grained codes, so after the session,
/// key and rate checks the message's words decide.
#[must_use]
pub fn delta_error_kind(http_status: u16, code: &str, message: &str) -> BrokerErrorKind {
    let message = if message.is_empty() {
        "Delta Exchange API error"
    } else {
        message
    };
    let lower = format!("{code} {message}").to_lowercase();
    let has = |word: &str| lower.contains(word);
    if has("signatureexpired") || has("signature has expired") {
        BrokerErrorKind::SessionExpired
    } else if matches!(http_status, 401 | 403) || has("invalid_api_key") || has("unauthorized") {
        BrokerErrorKind::CredentialsInvalid
    } else if http_status == 429 || has("rate_limit") || has("too many requests") {
        BrokerErrorKind::RateLimited
    } else if http_status >= 500 {
        BrokerErrorKind::BrokerInternal
    } else if has("insufficient") && has("margin") {
        BrokerErrorKind::InsufficientFunds
    } else if has("size") || has("quantity") {
        BrokerErrorKind::InvalidQuantity
    } else if has("price") || has("tick") {
        BrokerErrorKind::InvalidPrice
    } else if has("product") || has("symbol") {
        BrokerErrorKind::InvalidSymbol
    } else if http_status >= 400 {
        BrokerErrorKind::OrderRejected
    } else {
        BrokerErrorKind::Unclassified
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_needs_fill_evidence() {
        let ten = Decimal::from(10);
        assert_eq!(
            from_delta_order_status("closed", ten, Decimal::ZERO),
            Ok(OrderStatus::Complete)
        );
        assert_eq!(
            from_delta_order_status("closed", ten, Decimal::ONE)
                .unwrap_err()
                .kind,
            MapErrorKind::AmbiguousStatus
        );
    }

    #[test]
    fn symbols_and_expiries() {
        assert_eq!(to_delta_symbol("CRYPTO:BTCUSD"), Ok("BTCUSD"));
        assert!(to_delta_symbol("NSE:BTCUSD").is_err());
        let date = Date::from_calendar_date(2026, time::Month::March, 7).unwrap();
        assert_eq!(to_delta_option_expiry(date), "07-03-2026");
    }
}
