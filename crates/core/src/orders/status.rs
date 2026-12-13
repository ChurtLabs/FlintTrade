//! The typed order status.
//!
//! Brokers report an order's state in their own words. Every spelling maps
//! onto one of these stable codes, the ones `normalise_order_status` in the
//! gateway's reconciliation returns today: working aliases collapse to
//! `OPEN`, partial fills to `PARTIALLY_FILLED`, a cancellation request stays
//! `CANCEL_PENDING`, and `CLOSED` is not `COMPLETE`. Blank or unrecognised
//! input is always `UNKNOWN`, which a caller must treat as "find out", never
//! as done or not done.

crate::codes::codes! {
    /// Where an order stands.
    OrderStatus, "order status" {
        /// Accepted and working.
        Open => "OPEN",
        /// A stop-loss order waiting for its trigger.
        TriggerPending => "TRIGGER_PENDING",
        /// A stop-loss order whose trigger has been hit.
        Triggered => "TRIGGERED",
        /// Part filled and still working.
        PartiallyFilled => "PARTIALLY_FILLED",
        /// Filled in full.
        Complete => "COMPLETE",
        /// A cancellation has been asked for and not yet confirmed.
        CancelPending => "CANCEL_PENDING",
        /// Cancelled (any unfilled part).
        Cancelled => "CANCELLED",
        /// Closed by the broker; not the same as complete.
        Closed => "CLOSED",
        /// Waiting for delivery.
        DeliveryAwaited => "DELIVERY_AWAITED",
        /// A modification has been asked for and not yet confirmed.
        ModificationPending => "MODIFICATION_PENDING",
        /// Expired unfilled (any unfilled part).
        Expired => "EXPIRED",
        /// Refused by the broker or exchange.
        Rejected => "REJECTED",
        /// The state could not be read.
        Unknown => "UNKNOWN",
    }
}

/// Broker spellings, after upper-casing and joining words with `_`.
const ALIASES: &[(&str, OrderStatus)] = &[
    ("ACKED", OrderStatus::Open),
    ("ACKNOWLEDGED", OrderStatus::Open),
    ("AFTER_MARKET_ORDER_REQ_RECEIVED", OrderStatus::Open),
    ("AMO_REQ_RECEIVED", OrderStatus::Open),
    ("APPROVED", OrderStatus::Open),
    ("CREATED", OrderStatus::Open),
    ("NEW", OrderStatus::Open),
    ("OPEN", OrderStatus::Open),
    ("O_PENDING", OrderStatus::Open),
    ("PENDING", OrderStatus::Open),
    ("PLACED", OrderStatus::Open),
    ("PUT_ORDER_REQ_RECEIVED", OrderStatus::Open),
    ("SUBMITTED", OrderStatus::Open),
    ("TRANSIT", OrderStatus::Open),
    ("VALIDATION_PENDING", OrderStatus::Open),
    ("TRIGGER_PENDING", OrderStatus::TriggerPending),
    ("TRIGGERED", OrderStatus::Triggered),
    ("PARTIAL", OrderStatus::PartiallyFilled),
    ("PARTIAL_FILL", OrderStatus::PartiallyFilled),
    ("PARTIALLY_EXECUTED", OrderStatus::PartiallyFilled),
    ("PARTIALLY_FILLED", OrderStatus::PartiallyFilled),
    ("PARTIALLY_TRADED", OrderStatus::PartiallyFilled),
    ("PARTIALLY_FILLED_CANCELLED", OrderStatus::Cancelled),
    ("PARTIALLY_FILLED_CANCELED", OrderStatus::Cancelled),
    ("PARTIALLY_FILLED_EXPIRED", OrderStatus::Expired),
    ("COMPLETE", OrderStatus::Complete),
    ("COMPLETED", OrderStatus::Complete),
    ("EXECUTED", OrderStatus::Complete),
    ("FILLED", OrderStatus::Complete),
    ("FULLY_EXECUTED", OrderStatus::Complete),
    ("SUCCESS", OrderStatus::Complete),
    ("TRADED", OrderStatus::Complete),
    ("CANCEL_PENDING", OrderStatus::CancelPending),
    ("CANCEL_REQ_RECEIVED", OrderStatus::CancelPending),
    ("CANCEL_REQUESTED", OrderStatus::CancelPending),
    ("CANCELLATION_PENDING", OrderStatus::CancelPending),
    ("CANCELLATION_REQUESTED", OrderStatus::CancelPending),
    ("CANCELED", OrderStatus::Cancelled),
    ("CANCELLED", OrderStatus::Cancelled),
    ("DELETED", OrderStatus::Cancelled),
    ("DISABLED", OrderStatus::Cancelled),
    ("CLOSED", OrderStatus::Closed),
    ("DELIVERY_AWAITED", OrderStatus::DeliveryAwaited),
    ("MODIFICATION_REQUESTED", OrderStatus::ModificationPending),
    ("MODIFY_PENDING", OrderStatus::ModificationPending),
    (
        "MODIFY_VALIDATION_PENDING",
        OrderStatus::ModificationPending,
    ),
    ("EXPIRED", OrderStatus::Expired),
    ("FAILED", OrderStatus::Rejected),
    ("FAILURE", OrderStatus::Rejected),
    ("REJECTED", OrderStatus::Rejected),
    ("NA", OrderStatus::Unknown),
    ("N_A", OrderStatus::Unknown),
    ("UNKNOWN", OrderStatus::Unknown),
];

impl OrderStatus {
    /// Whether the order can no longer fill or change: complete, cancelled,
    /// rejected, expired or closed. `UNKNOWN` is not terminal.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Complete | Self::Cancelled | Self::Rejected | Self::Expired | Self::Closed
        )
    }

    /// The status a broker's spelling names, with fill evidence.
    ///
    /// The spelling is upper-cased, `-`, `/` and spaces become `_`, and runs
    /// of `_` collapse. For a working (`OPEN`) order, `0 < filled < quantity`
    /// promotes it to `PARTIALLY_FILLED`; that never masks a stronger state.
    #[must_use]
    pub fn from_broker(raw: &str, quantity: i64, filled_quantity: i64) -> Self {
        let key = Self::alias_key(raw);
        if key.is_empty() {
            return Self::Unknown;
        }
        let status = ALIASES
            .iter()
            .find(|(alias, _)| *alias == key)
            .map_or(Self::Unknown, |(_, status)| *status);
        if status == Self::Open && 0 < filled_quantity && filled_quantity < quantity {
            return Self::PartiallyFilled;
        }
        status
    }

    /// Every broker spelling the table knows, with its status.
    #[must_use]
    pub const fn aliases() -> &'static [(&'static str, Self)] {
        ALIASES
    }

    fn alias_key(raw: &str) -> String {
        let upper = raw.trim().to_uppercase().replace(['-', '/'], "_");
        let mut key = upper.split_whitespace().collect::<Vec<_>>().join("_");
        while key.contains("__") {
            key = key.replace("__", "_");
        }
        key
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broker_spellings_map_onto_codes() {
        assert_eq!(
            OrderStatus::from_broker(" Partially Filled ", 0, 0),
            OrderStatus::PartiallyFilled
        );
        assert_eq!(
            OrderStatus::from_broker("open", 100, 50),
            OrderStatus::PartiallyFilled
        );
        assert_eq!(
            OrderStatus::from_broker("cancel-pending", 100, 50),
            OrderStatus::CancelPending
        );
        assert_eq!(OrderStatus::from_broker("", 0, 0), OrderStatus::Unknown);
        assert_eq!(
            OrderStatus::from_broker("BOGUS", 0, 0),
            OrderStatus::Unknown
        );
        assert!(OrderStatus::Complete.is_terminal());
        assert!(!OrderStatus::Unknown.is_terminal());
    }

    #[test]
    fn every_alias_is_already_a_normalised_key() {
        for (alias, _) in OrderStatus::aliases() {
            assert_eq!(OrderStatus::alias_key(alias), *alias);
        }
    }
}
