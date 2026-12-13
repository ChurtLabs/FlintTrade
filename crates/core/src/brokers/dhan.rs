//! Dhan (DhanHQ v2) field mappings.
//!
//! Dhan names exchanges by segment (`NSE_EQ`, `NSE_FNO`, `MCX_COMM`, `IDX_I`),
//! calls intraday `INTRADAY` and carry-forward `MARGIN`, and spells stop-loss
//! order types out. Quantities are units; a derivative quantity must be a
//! whole number of lots.

use rust_decimal::Decimal;

use super::{
    Broker, BrokerMapError, MapErrorKind, MapResult, OrderStatus, Validity, forward, lookup_status,
    reverse, units_quantity,
};
use crate::codes::{Exchange, OptionKind, OrderType, Product, Side};

const BROKER: Broker = Broker::Dhan;

fn refuse(kind: MapErrorKind, value: impl Into<String>) -> BrokerMapError {
    BrokerMapError::new(BROKER, kind, value)
}

/// FlintTrade exchange to Dhan `exchange_segment`. Both index exchanges share
/// Dhan's one index segment, `IDX_I`.
pub const EXCHANGES: &[(Exchange, &str)] = &[
    (Exchange::Nse, "NSE_EQ"),
    (Exchange::Bse, "BSE_EQ"),
    (Exchange::Nfo, "NSE_FNO"),
    (Exchange::Bfo, "BSE_FNO"),
    (Exchange::Cds, "NSE_CURRENCY"),
    (Exchange::Bcd, "BSE_CURRENCY"),
    (Exchange::Mcx, "MCX_COMM"),
    (Exchange::NseIndex, "IDX_I"),
    (Exchange::BseIndex, "IDX_I"),
];

/// FlintTrade product to Dhan `productType`.
pub const PRODUCTS: &[(Product, &str)] = &[
    (Product::Mis, "INTRADAY"),
    (Product::Cnc, "CNC"),
    (Product::Nrml, "MARGIN"),
    (Product::Mtf, "MTF"),
];

/// Dhan products that only come back on reads: cover and bracket orders are
/// intraday.
const READ_ONLY_PRODUCTS: &[(Product, &str)] = &[(Product::Mis, "CO"), (Product::Mis, "BO")];

/// FlintTrade order type to Dhan `orderType`.
pub const ORDER_TYPES: &[(OrderType, &str)] = &[
    (OrderType::Market, "MARKET"),
    (OrderType::Limit, "LIMIT"),
    (OrderType::StopLimit, "STOP_LOSS"),
    (OrderType::StopMarket, "STOP_LOSS_MARKET"),
];

/// FlintTrade side to Dhan `transactionType`.
pub const SIDES: &[(Side, &str)] = &[(Side::Buy, "BUY"), (Side::Sell, "SELL")];

/// FlintTrade validity to Dhan `validity`. GTT is Dhan's forever-order family.
pub const VALIDITIES: &[(Validity, &str)] = &[
    (Validity::Day, "DAY"),
    (Validity::Ioc, "IOC"),
    (Validity::Gtt, "FOREVER"),
];

/// Dhan's order statuses (`orderStatus`), and the forever-order `CONFIRM`.
pub const STATUSES: &[(&str, OrderStatus)] = &[
    ("TRANSIT", OrderStatus::Open),
    ("PENDING", OrderStatus::Open),
    ("CONFIRM", OrderStatus::TriggerPending),
    ("TRIGGERED", OrderStatus::Triggered),
    ("PART_TRADED", OrderStatus::PartiallyFilled),
    ("TRADED", OrderStatus::Complete),
    ("CANCEL_PENDING", OrderStatus::CancelPending),
    ("CANCELLED", OrderStatus::Cancelled),
    ("REJECTED", OrderStatus::Rejected),
    ("EXPIRED", OrderStatus::Expired),
    ("CLOSED", OrderStatus::Closed),
];

/// Scrip-master `(EXCH_ID, SEGMENT)` to FlintTrade exchange. Segment letters:
/// E equity, D derivatives, C currency, M commodity, I index.
pub const MASTER_EXCHANGES: &[((&str, &str), Exchange)] = &[
    (("NSE", "E"), Exchange::Nse),
    (("NSE", "D"), Exchange::Nfo),
    (("NSE", "C"), Exchange::Cds),
    (("NSE", "I"), Exchange::NseIndex),
    (("BSE", "E"), Exchange::Bse),
    (("BSE", "D"), Exchange::Bfo),
    (("BSE", "C"), Exchange::Bcd),
    (("BSE", "I"), Exchange::BseIndex),
    (("MCX", "M"), Exchange::Mcx),
];

/// Dhan's security ids for the common index underlyings. The security master
/// stays the source of truth; this is its well-known subset.
pub const INDEX_SECURITY_IDS: &[(&str, &str)] = &[
    ("NIFTY", "13"),
    ("NIFTY 50", "13"),
    ("BANKNIFTY", "25"),
    ("BANK NIFTY", "25"),
    ("FINNIFTY", "27"),
    ("MIDCPNIFTY", "442"),
    ("SENSEX", "51"),
];

/// The Dhan segment for a FlintTrade exchange.
///
/// # Errors
///
/// `unsupported_exchange` for an exchange Dhan does not serve.
pub fn to_dhan_exchange(exchange: Exchange) -> MapResult<&'static str> {
    forward(EXCHANGES, exchange)
        .ok_or_else(|| refuse(MapErrorKind::UnsupportedExchange, exchange.code()))
}

/// The FlintTrade exchange for a Dhan segment.
///
/// # Errors
///
/// `ambiguous_exchange` for `IDX_I`, which holds both NSE and BSE indices (read
/// a master row with [`from_dhan_master_exchange`] instead), and
/// `unknown_exchange` for anything else Dhan does not document.
pub fn from_dhan_exchange(segment: &str) -> MapResult<Exchange> {
    if segment == "IDX_I" {
        return Err(refuse(MapErrorKind::AmbiguousExchange, segment));
    }
    reverse(EXCHANGES, segment).ok_or_else(|| refuse(MapErrorKind::UnknownExchange, segment))
}

/// The FlintTrade exchange for a scrip-master row's `EXCH_ID` and `SEGMENT`.
///
/// # Errors
///
/// `unknown_exchange` for a pair the master does not use.
pub fn from_dhan_master_exchange(exch_id: &str, segment: &str) -> MapResult<Exchange> {
    MASTER_EXCHANGES
        .iter()
        .find(|((id, seg), _)| *id == exch_id && *seg == segment)
        .map(|&(_, exchange)| exchange)
        .ok_or_else(|| {
            refuse(
                MapErrorKind::UnknownExchange,
                format!("{exch_id}/{segment}"),
            )
        })
}

/// The Dhan `transactionType` for a side.
#[must_use]
pub const fn to_dhan_side(side: Side) -> &'static str {
    match side {
        Side::Buy => "BUY",
        Side::Sell => "SELL",
    }
}

/// The side for a Dhan `transactionType`.
///
/// # Errors
///
/// `unknown_side` for anything but `BUY` or `SELL`.
pub fn from_dhan_side(value: &str) -> MapResult<Side> {
    reverse(SIDES, value).ok_or_else(|| refuse(MapErrorKind::UnknownSide, value))
}

/// The Dhan `productType` for a product.
#[must_use]
pub const fn to_dhan_product(product: Product) -> &'static str {
    match product {
        Product::Mis => "INTRADAY",
        Product::Cnc => "CNC",
        Product::Nrml => "MARGIN",
        Product::Mtf => "MTF",
    }
}

/// The product for a Dhan `productType`. Cover (`CO`) and bracket (`BO`)
/// orders are intraday.
///
/// # Errors
///
/// `unknown_product` for anything Dhan does not document.
pub fn from_dhan_product(value: &str) -> MapResult<Product> {
    reverse(PRODUCTS, value)
        .or_else(|| reverse(READ_ONLY_PRODUCTS, value))
        .ok_or_else(|| refuse(MapErrorKind::UnknownProduct, value))
}

/// The Dhan `orderType` for an order type.
#[must_use]
pub const fn to_dhan_order_type(order_type: OrderType) -> &'static str {
    match order_type {
        OrderType::Market => "MARKET",
        OrderType::Limit => "LIMIT",
        OrderType::StopLimit => "STOP_LOSS",
        OrderType::StopMarket => "STOP_LOSS_MARKET",
    }
}

/// The order type for a Dhan `orderType`.
///
/// # Errors
///
/// `unknown_order_type` for anything Dhan does not document.
pub fn from_dhan_order_type(value: &str) -> MapResult<OrderType> {
    reverse(ORDER_TYPES, value).ok_or_else(|| refuse(MapErrorKind::UnknownOrderType, value))
}

/// The Dhan `validity` for a validity.
#[must_use]
pub const fn to_dhan_validity(validity: Validity) -> &'static str {
    match validity {
        Validity::Day => "DAY",
        Validity::Ioc => "IOC",
        Validity::Gtt => "FOREVER",
    }
}

/// The validity for a Dhan `validity`.
///
/// # Errors
///
/// `unknown_validity` for anything Dhan does not document.
pub fn from_dhan_validity(value: &str) -> MapResult<Validity> {
    reverse(VALIDITIES, value).ok_or_else(|| refuse(MapErrorKind::UnknownValidity, value))
}

/// The option kind for Dhan's `drvOptionType` or a master's option column,
/// which use `CALL`/`PUT` or `CE`/`PE`. Blank means "not an option".
///
/// # Errors
///
/// `unknown_option_kind` for any other value.
pub fn from_dhan_option_kind(value: &str) -> MapResult<Option<OptionKind>> {
    match value.trim().to_ascii_uppercase().as_str() {
        "" => Ok(None),
        "CALL" | "CE" => Ok(Some(OptionKind::Call)),
        "PUT" | "PE" => Ok(Some(OptionKind::Put)),
        _ => Err(refuse(MapErrorKind::UnknownOptionKind, value)),
    }
}

/// FlintTrade's status for a Dhan `orderStatus`. `quantity` and `filled` are
/// the order's own counts; pass zeros when the row has none.
///
/// # Errors
///
/// `unknown_status` for a status Dhan does not document.
pub fn from_dhan_order_status(
    raw: &str,
    quantity: Decimal,
    filled: Decimal,
) -> MapResult<OrderStatus> {
    lookup_status(BROKER, STATUSES, raw, quantity, filled)
}

/// Dhan's `(exchange_segment, security_id)` for an instrument. Dhan security
/// ids are the scrip master's decimal ids.
///
/// # Errors
///
/// `unsupported_exchange` as [`to_dhan_exchange`], and `bad_instrument` when
/// `security_id` is not a run of ASCII digits.
pub fn to_dhan_instrument(
    exchange: Exchange,
    security_id: &str,
) -> MapResult<(&'static str, String)> {
    let segment = to_dhan_exchange(exchange)?;
    if security_id.is_empty() || !security_id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(refuse(MapErrorKind::BadInstrument, security_id));
    }
    Ok((segment, security_id.to_owned()))
}

/// The security id Dhan uses for a well-known index underlying, by its exact
/// name.
#[must_use]
pub fn dhan_index_security_id(name: &str) -> Option<&'static str> {
    INDEX_SECURITY_IDS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|&(_, id)| id)
}

/// The quantity Dhan takes for `units`: the same units, positive, and a whole
/// number of `lot_size` lots on a derivative exchange.
///
/// # Errors
///
/// `bad_quantity`, `missing_lot_size` or `not_whole_lots`.
pub fn to_dhan_quantity(exchange: Exchange, units: u64, lot_size: Option<u64>) -> MapResult<u64> {
    units_quantity(BROKER, exchange, units, lot_size)
}

/// What a Dhan API rejection points at, from its `DH-9xx` code and message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DhanRejection {
    /// The order did not come from the registered static IP.
    StaticIp,
    /// Static IP or segment activation (a bare `DH-903`).
    StaticIpOrSegment,
}

impl DhanRejection {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::StaticIp => "static_ip",
            Self::StaticIpOrSegment => "static_ip_or_segment",
        }
    }
}

/// Whether a word of `message` names an IP: `IP`, `IPs`, `IPv4` or `IPv6`, in
/// any case, standing alone.
fn names_ip(message: &str) -> bool {
    message
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .any(|word| {
            matches!(
                word.to_ascii_uppercase().as_str(),
                "IP" | "IPS" | "IPV4" | "IPV6" | "IPV4S" | "IPV6S"
            )
        })
}

/// What a Dhan rejection points at. Any `DH-9xx` whose message names an IP is
/// a static-IP rejection; a bare `DH-903` points at static IP or segment
/// activation. Anything else has no extra reason: show Dhan's own message.
#[must_use]
pub fn dhan_rejection(code: &str, message: &str) -> Option<DhanRejection> {
    let code = code.trim().to_ascii_uppercase();
    let bytes = code.as_bytes();
    let dh9 = bytes.len() == 6
        && code.starts_with("DH-9")
        && bytes[4].is_ascii_digit()
        && bytes[5].is_ascii_digit();
    if !dh9 {
        return None;
    }
    if names_ip(message) {
        return Some(DhanRejection::StaticIp);
    }
    (code == "DH-903").then_some(DhanRejection::StaticIpOrSegment)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_segment_is_refused_not_guessed() {
        assert_eq!(
            from_dhan_exchange("IDX_I").unwrap_err().kind,
            MapErrorKind::AmbiguousExchange
        );
        assert_eq!(
            from_dhan_master_exchange("BSE", "I"),
            Ok(Exchange::BseIndex)
        );
    }

    #[test]
    fn rejection_reasons() {
        assert_eq!(
            dhan_rejection("DH-905", "Invalid IP"),
            Some(DhanRejection::StaticIp)
        );
        assert_eq!(
            dhan_rejection("dh-903", ""),
            Some(DhanRejection::StaticIpOrSegment)
        );
        assert_eq!(dhan_rejection("DH-905", "bad input"), None);
        assert_eq!(dhan_rejection("DH-905", "SHIP it"), None);
        assert_eq!(dhan_rejection("DH-1001", "IP"), None);
    }
}
