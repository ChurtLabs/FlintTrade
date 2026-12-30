//! Broker field mappings: pure translations between FlintTrade's codes and
//! each served broker's own field values.
//!
//! One module per broker that FlintTrade serves through a native adapter.
//! Every function here is total and fails closed: a broker value it does not
//! know is a [`BrokerMapError`] with a stable code, never a guess and never a
//! raw value passed through. Translations that need instrument data (a lot
//! size, a token) take it as an argument.
//!
//! Nothing here talks to a broker. Sessions, HTTP, websockets and anything
//! that places, modifies or cancels an order stay in the adapters.
//!
//! Names follow one pattern: `to_<broker>_<field>` turns a FlintTrade code
//! into the broker's value, `from_<broker>_<field>` reads it back.

pub mod delta;
pub mod delta_reads;
pub mod dhan;
pub mod dhan_feed;
pub mod dhan_reads;
pub mod groww;
pub mod groww_reads;
pub mod indmoney;
pub mod indmoney_reads;
pub mod kotakneo;
pub mod kotakneo_reads;
pub mod reads;
pub mod tradesmart;
pub mod upstox;
pub mod upstox_reads;
pub mod wire;
pub mod zerodha;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::instrument::QuantityConvention;
use crate::options::oi::OiUnit;

/// A broker value that could not be translated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerMapError {
    /// The broker whose mapping refused the value.
    pub broker: Broker,
    /// Why it was refused.
    pub kind: MapErrorKind,
    /// The value that was refused, as given.
    pub value: String,
}

impl BrokerMapError {
    pub(crate) fn new(broker: Broker, kind: MapErrorKind, value: impl Into<String>) -> Self {
        Self {
            broker,
            kind,
            value: value.into(),
        }
    }

    /// The stable code for this refusal, such as `unknown_product`.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        self.kind.code()
    }
}

impl std::error::Error for BrokerMapError {}

impl std::fmt::Display for BrokerMapError {
    // A diagnostic for logs and errors, not UI text.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} mapping refused {:?}: {}",
            self.broker.code(),
            self.value,
            self.kind.code()
        )
    }
}

/// The result of a broker mapping.
pub type MapResult<T> = Result<T, BrokerMapError>;

macro_rules! broker_codes {
    (
        $(#[$meta:meta])*
        $name:ident {
            $( $(#[$vmeta:meta])* $variant:ident => $code:literal ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum $name {
            $( $(#[$vmeta])* #[serde(rename = $code)] $variant ),+
        }

        impl $name {
            /// Every variant, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The stable code for this value.
            #[must_use]
            pub const fn code(self) -> &'static str {
                match self { $(Self::$variant => $code),+ }
            }

            /// Parses a code exactly as [`Self::code`] writes it.
            #[must_use]
            pub fn from_code(code: &str) -> Option<Self> {
                match code {
                    $($code => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

broker_codes! {
    /// A broker FlintTrade serves through a native adapter.
    Broker {
        /// Dhan.
        Dhan => "dhan",
        /// Upstox.
        Upstox => "upstox",
        /// Kotak Neo.
        KotakNeo => "kotakneo",
        /// INDmoney (INDstocks API).
        IndMoney => "indmoney",
        /// Delta Exchange.
        Delta => "deltaexchange",
        /// Groww.
        Groww => "groww",
        /// Zerodha (Kite Connect).
        Zerodha => "zerodha",
        /// TradeSmart (its API V2).
        TradeSmart => "tradesmart",
    }
}

/// The unit each broker's market-data feeds (option chain, quotes and the
/// live stream) give open interest in.
///
/// A unit is recorded only where today's adapter or the broker's own API
/// documentation states it. None does yet: the adapters pass the broker's
/// `oi` figure through without saying, and the brokers' documentation
/// describes it only as "open interest". So every feed is
/// [`OiUnit::Unknown`], and gamma exposure and max pain built on it answer
/// nothing rather than a guess until the unit is confirmed.
#[must_use]
pub const fn oi_unit(broker: Broker) -> OiUnit {
    match broker {
        Broker::Dhan
        | Broker::Upstox
        | Broker::KotakNeo
        | Broker::IndMoney
        | Broker::Delta
        | Broker::Groww
        | Broker::Zerodha
        | Broker::TradeSmart => OiUnit::Unknown,
    }
}

broker_codes! {
    /// Why a broker value could not be translated.
    MapErrorKind {
        /// The exchange code is not one this broker knows.
        UnknownExchange => "unknown_exchange",
        /// A FlintTrade exchange this broker does not serve.
        UnsupportedExchange => "unsupported_exchange",
        /// The broker value stands for more than one FlintTrade exchange.
        AmbiguousExchange => "ambiguous_exchange",
        /// The side is not one this broker knows.
        UnknownSide => "unknown_side",
        /// The product is not one this broker knows.
        UnknownProduct => "unknown_product",
        /// A FlintTrade product this broker does not offer.
        UnsupportedProduct => "unsupported_product",
        /// The order type is not one this broker knows.
        UnknownOrderType => "unknown_order_type",
        /// A FlintTrade order type this broker does not take.
        UnsupportedOrderType => "unsupported_order_type",
        /// The validity is not one this broker knows.
        UnknownValidity => "unknown_validity",
        /// A FlintTrade validity this broker does not take here.
        UnsupportedValidity => "unsupported_validity",
        /// The option kind is not one this broker knows.
        UnknownOptionKind => "unknown_option_kind",
        /// The order status is not one this broker documents.
        UnknownStatus => "unknown_status",
        /// The order status does not say how the order ended.
        AmbiguousStatus => "ambiguous_status",
        /// The instrument key, token or symbol is malformed.
        BadInstrument => "bad_instrument",
        /// The quantity is not a whole, positive count.
        BadQuantity => "bad_quantity",
        /// The quantity is not a whole number of lots.
        NotWholeLots => "not_whole_lots",
        /// A derivative quantity needs the instrument's lot size.
        MissingLotSize => "missing_lot_size",
        /// Whether the broker counts this exchange's quantity in lots or in
        /// units is not proven.
        QuantityUnitUnproven => "quantity_unit_unproven",
        /// A position or holding's numbers do not add up.
        InconsistentAccounting => "inconsistent_accounting",
    }
}

broker_codes! {
    /// How long an order stays live.
    Validity {
        /// For the trading day.
        Day => "DAY",
        /// Immediate or cancel.
        Ioc => "IOC",
        /// Good till triggered (a broker's standing-order family).
        Gtt => "GTT",
    }
}

broker_codes! {
    /// FlintTrade's order status, the canonical lifecycle that every broker's
    /// own status strings map into. Reconciliation compares these codes.
    OrderStatus {
        /// Accepted and working.
        Open => "OPEN",
        /// A stop waiting for its trigger.
        TriggerPending => "TRIGGER_PENDING",
        /// A stop that has triggered.
        Triggered => "TRIGGERED",
        /// Working, with part of the quantity filled.
        PartiallyFilled => "PARTIALLY_FILLED",
        /// Fully filled.
        Complete => "COMPLETE",
        /// A cancel is on its way.
        CancelPending => "CANCEL_PENDING",
        /// Cancelled (any fill before the cancel stands).
        Cancelled => "CANCELLED",
        /// Closed by the broker without saying how.
        Closed => "CLOSED",
        /// Filled and waiting for delivery.
        DeliveryAwaited => "DELIVERY_AWAITED",
        /// A modification is on its way.
        ModificationPending => "MODIFICATION_PENDING",
        /// Expired unfilled at the end of its validity.
        Expired => "EXPIRED",
        /// Rejected.
        Rejected => "REJECTED",
    }
}

broker_codes! {
    /// What a broker's order status says about one placement attempt, for
    /// brokers whose adapters classify attempts.
    AttemptState {
        /// Received by the broker, not yet at the exchange.
        Acknowledged => "ACKNOWLEDGED",
        /// On its way to the exchange.
        Submitting => "SUBMITTING",
        /// Working at the exchange.
        Working => "WORKING",
        /// Part of the quantity filled, the rest working.
        PartiallyFilled => "PARTIALLY_FILLED",
        /// Fully filled.
        Filled => "FILLED",
        /// A cancel is on its way.
        CancelPending => "CANCEL_PENDING",
        /// Cancelled.
        Cancelled => "CANCELLED",
        /// Rejected.
        Rejected => "REJECTED",
        /// Expired.
        Expired => "EXPIRED",
    }
}

broker_codes! {
    /// FlintTrade's class for a broker's error answer.
    BrokerErrorKind {
        /// Too many requests.
        RateLimited => "rate_limited",
        /// The session or token has expired.
        SessionExpired => "session_expired",
        /// The user or account was refused.
        AuthFailed => "auth_failed",
        /// The API credentials were refused.
        CredentialsInvalid => "credentials_invalid",
        /// Not enough funds or margin.
        InsufficientFunds => "insufficient_funds",
        /// The order's quantity was refused.
        InvalidQuantity => "invalid_quantity",
        /// The order's price was refused.
        InvalidPrice => "invalid_price",
        /// The order's instrument was refused.
        InvalidSymbol => "invalid_symbol",
        /// The broker rejected the order.
        OrderRejected => "order_rejected",
        /// The market is closed for this order.
        MarketClosed => "market_closed",
        /// The order request itself was invalid.
        OrderInvalid => "order_invalid",
        /// A data request failed.
        DataError => "data_error",
        /// The broker timed out.
        Timeout => "timeout",
        /// The broker could not be reached.
        Network => "network",
        /// The broker failed internally.
        BrokerInternal => "broker_internal",
        /// A broker error FlintTrade has no class for.
        Unclassified => "unclassified",
    }
}

/// The key a broker status string is looked up by: trimmed, upper case, with
/// hyphens, slashes and runs of spaces turned into underscores, and runs of
/// underscores folded into one. So
/// `"put order req received"`, `"PARTIALLY FILLED - CANCELLED"` and
/// `"O-PENDING"` become `PUT_ORDER_REQ_RECEIVED`,
/// `PARTIALLY_FILLED_CANCELLED` and `O_PENDING`.
#[must_use]
pub fn status_key(raw: &str) -> String {
    let upper = raw.trim().to_uppercase().replace(['-', '/'], "_");
    let mut key = upper.split_whitespace().collect::<Vec<_>>().join("_");
    while key.contains("__") {
        key = key.replace("__", "_");
    }
    key
}

/// Looks `raw` up in a broker's status table by [`status_key`], then promotes
/// a working order with `0 < filled < quantity` to
/// [`OrderStatus::PartiallyFilled`]. A status the table lacks is refused.
pub(crate) fn lookup_status(
    broker: Broker,
    table: &[(&str, OrderStatus)],
    raw: &str,
    quantity: Decimal,
    filled: Decimal,
) -> MapResult<OrderStatus> {
    let key = status_key(raw);
    let status = table
        .iter()
        .find(|(name, _)| *name == key)
        .map(|&(_, status)| status)
        .ok_or_else(|| BrokerMapError::new(broker, MapErrorKind::UnknownStatus, raw))?;
    Ok(promote_partial(status, quantity, filled))
}

/// A working order with `0 < filled < quantity` is partially filled. Any
/// other status, and any order without that evidence, stays as it is.
#[must_use]
pub fn promote_partial(status: OrderStatus, quantity: Decimal, filled: Decimal) -> OrderStatus {
    if status == OrderStatus::Open && filled > Decimal::ZERO && filled < quantity {
        OrderStatus::PartiallyFilled
    } else {
        status
    }
}

/// Exchanges whose quantities are derivative contracts traded in whole lots.
#[must_use]
pub const fn is_derivative(exchange: crate::codes::Exchange) -> bool {
    use crate::codes::Exchange;
    matches!(
        exchange,
        Exchange::Nfo
            | Exchange::Bfo
            | Exchange::Cds
            | Exchange::Bcd
            | Exchange::Mcx
            | Exchange::Ncdex
            | Exchange::Nco
    )
}

/// Whether `exchange` lists commodity contracts.
#[must_use]
pub const fn is_commodity(exchange: crate::codes::Exchange) -> bool {
    use crate::codes::Exchange;
    matches!(exchange, Exchange::Mcx | Exchange::Ncdex | Exchange::Nco)
}

/// Whether no broker is proven to count `exchange`'s quantities in units
/// rather than lots: commodities, and currency contracts.
#[must_use]
pub const fn is_uncounted(exchange: crate::codes::Exchange) -> bool {
    use crate::codes::Exchange;
    is_commodity(exchange) || matches!(exchange, Exchange::Cds | Exchange::Bcd)
}

/// How `broker` counts an order's quantity on `exchange`; `None` where it is
/// not proven, and no quantity is then sent.
///
/// Every broker counts shares, and equity and index contracts, in units. For
/// commodities Upstox's order page says lots, INDmoney's says units, and
/// Dhan's and Kotak Neo's do not say. For currency contracts none says it
/// plainly, and one lot is 1,000 units. So neither is proven until one lot has
/// been placed and read back.
#[must_use]
pub const fn quantity_convention(
    _broker: Broker,
    exchange: crate::codes::Exchange,
) -> Option<QuantityConvention> {
    if is_uncounted(exchange) {
        None
    } else {
        Some(QuantityConvention::Units)
    }
}

/// Checks a quantity in units (shares, or underlying units for a derivative)
/// for a broker that takes units: positive, and a whole number of lots on a
/// derivative exchange. The broker receives the same number of units.
///
/// A quantity whose unit at the broker is not proven ([`quantity_convention`])
/// is refused, whatever it is.
pub(crate) fn units_quantity(
    broker: Broker,
    exchange: crate::codes::Exchange,
    units: u64,
    lot_size: Option<u64>,
) -> MapResult<u64> {
    if !matches!(
        quantity_convention(broker, exchange),
        Some(QuantityConvention::Units)
    ) {
        return Err(BrokerMapError::new(
            broker,
            MapErrorKind::QuantityUnitUnproven,
            exchange.code(),
        ));
    }
    if units == 0 {
        return Err(BrokerMapError::new(
            broker,
            MapErrorKind::BadQuantity,
            units.to_string(),
        ));
    }
    if is_derivative(exchange) {
        let lot = match lot_size {
            Some(lot) if lot > 0 => lot,
            Some(lot) => {
                return Err(BrokerMapError::new(
                    broker,
                    MapErrorKind::BadQuantity,
                    lot.to_string(),
                ));
            }
            None => {
                return Err(BrokerMapError::new(
                    broker,
                    MapErrorKind::MissingLotSize,
                    units.to_string(),
                ));
            }
        };
        if !units.is_multiple_of(lot) {
            return Err(BrokerMapError::new(
                broker,
                MapErrorKind::NotWholeLots,
                units.to_string(),
            ));
        }
    }
    Ok(units)
}

/// Finds `value` on the right of a two-column table and returns the left.
pub(crate) fn reverse<T: Copy>(table: &[(T, &'static str)], value: &str) -> Option<T> {
    table
        .iter()
        .find(|(_, wire)| *wire == value)
        .map(|&(code, _)| code)
}

/// Finds `code` on the left of a two-column table and returns the right.
pub(crate) fn forward<T: Copy + PartialEq>(
    table: &[(T, &'static str)],
    code: T,
) -> Option<&'static str> {
    table
        .iter()
        .find(|(left, _)| *left == code)
        .map(|&(_, wire)| wire)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_feed_has_a_documented_oi_unit_yet() {
        for &broker in Broker::ALL {
            assert_eq!(oi_unit(broker), OiUnit::Unknown, "{}", broker.code());
        }
    }

    #[test]
    fn status_keys_fold_separators() {
        assert_eq!(
            status_key(" put order req received "),
            "PUT_ORDER_REQ_RECEIVED"
        );
        assert_eq!(
            status_key("PARTIALLY FILLED - CANCELLED"),
            "PARTIALLY_FILLED_CANCELLED"
        );
        assert_eq!(status_key("O-PENDING"), "O_PENDING");
        assert_eq!(status_key("part__traded"), "PART_TRADED");
        assert_eq!(status_key(""), "");
    }

    #[test]
    fn partial_promotion_needs_evidence() {
        let ten = Decimal::from(10);
        let four = Decimal::from(4);
        assert_eq!(
            promote_partial(OrderStatus::Open, ten, four),
            OrderStatus::PartiallyFilled
        );
        assert_eq!(
            promote_partial(OrderStatus::Open, ten, ten),
            OrderStatus::Open
        );
        assert_eq!(
            promote_partial(OrderStatus::Cancelled, ten, four),
            OrderStatus::Cancelled
        );
    }

    #[test]
    fn codes_are_unique() {
        fn unique(codes: impl Iterator<Item = &'static str>) {
            let mut seen = std::collections::BTreeSet::new();
            for code in codes {
                assert!(seen.insert(code), "duplicate {code}");
            }
        }
        unique(Broker::ALL.iter().map(|b| b.code()));
        unique(MapErrorKind::ALL.iter().map(|b| b.code()));
        unique(OrderStatus::ALL.iter().map(|b| b.code()));
        unique(AttemptState::ALL.iter().map(|b| b.code()));
        unique(BrokerErrorKind::ALL.iter().map(|b| b.code()));
        for status in OrderStatus::ALL {
            assert_eq!(OrderStatus::from_code(status.code()), Some(*status));
        }
    }
}
