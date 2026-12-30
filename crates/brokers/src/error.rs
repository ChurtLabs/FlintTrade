//! Why a broker write was not made, or what the broker answered.

use flinttrade_core::brokers::BrokerErrorKind;

use crate::transport::TransportError;

/// Why an adapter did not send a write, or what came back.
///
/// The codes are stable. `Display` is a diagnostic for logs: codes only,
/// never a token, an account or the broker's own text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteError {
    /// The gated payload is not the kind of write asked for, or a field it
    /// must carry is missing or not text.
    PayloadInvalid(&'static str),
    /// The exchange is not one this broker serves.
    UnsupportedExchange,
    /// The instrument could not be resolved to one key on the order's
    /// exchange.
    InstrumentUnresolved,
    /// The side is not BUY or SELL.
    UnknownSide,
    /// The order type is not MARKET, LIMIT, SL or SL-M.
    UnknownOrderType,
    /// The product is not one this broker takes (Upstox: MTF).
    UnsupportedProduct,
    /// The validity is not one this broker takes (Upstox: DAY or IOC).
    UnsupportedValidity,
    /// The quantity is not a whole number of at least one.
    BadQuantity,
    /// The disclosed quantity is not a whole number of at least zero.
    BadDisclosedQuantity,
    /// The disclosed quantity is more than the quantity.
    DisclosedOverQuantity,
    /// A price or trigger price is not a finite decimal.
    BadPrice,
    /// A variety the broker does not place (bracket, cover).
    VarietyRefused,
    /// A variety FlintTrade's Rust adapter does not place yet (Upstox GTT).
    VarietyNotPorted,
    /// Market protection was asked for, which this broker's request cannot
    /// carry as asked.
    MarketProtectionRefused,
    /// The order id is not a non-empty run of printable ASCII.
    BadOrderId,
    /// The broker answered success, but its acknowledgement could not be
    /// read: the order may or may not stand.
    AckInvalid,
    /// A read's answer could not be read.
    ReadInvalid,
    /// The position an emergency exit closes could not be read again, or is
    /// no longer the one the exit was planned for. Nothing was sent.
    PositionUnconfirmed,
    /// The order to change or cancel could not be found in the order book, so
    /// the broker's request for it could not be made. Nothing was sent.
    OrderUnconfirmed,
    /// The session may only read.
    ReadOnlySession,
    /// The broker refused the request.
    Broker {
        /// FlintTrade's class for the refusal.
        kind: BrokerErrorKind,
        /// The HTTP status it came with.
        status: u16,
        /// The broker's error code, or the HTTP status when it gave none.
        broker_code: String,
        /// The broker's own message, kept for the audit trail.
        message: String,
    },
    /// The request got no answer.
    Transport(TransportError),
    /// The adapter does not take this extended write verb.
    UnsupportedVerb,
}

impl WriteError {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::PayloadInvalid(_) => "payload_invalid",
            Self::UnsupportedExchange => "unsupported_exchange",
            Self::InstrumentUnresolved => "instrument_unresolved",
            Self::UnknownSide => "unknown_side",
            Self::UnknownOrderType => "unknown_order_type",
            Self::UnsupportedProduct => "unsupported_product",
            Self::UnsupportedValidity => "unsupported_validity",
            Self::BadQuantity => "bad_quantity",
            Self::BadDisclosedQuantity => "bad_disclosed_quantity",
            Self::DisclosedOverQuantity => "disclosed_over_quantity",
            Self::BadPrice => "bad_price",
            Self::VarietyRefused => "variety_refused",
            Self::VarietyNotPorted => "variety_not_ported",
            Self::MarketProtectionRefused => "market_protection_refused",
            Self::BadOrderId => "bad_order_id",
            Self::AckInvalid => "ack_invalid",
            Self::ReadInvalid => "read_invalid",
            Self::PositionUnconfirmed => "position_unconfirmed",
            Self::OrderUnconfirmed => "order_unconfirmed",
            Self::ReadOnlySession => "read_only_session",
            Self::Broker { kind, .. } => kind.code(),
            Self::Transport(error) => error.code(),
            Self::UnsupportedVerb => "unsupported_capability",
        }
    }

    /// Whether the broker answered that it did not take the request: a 4xx,
    /// other than its own timeout. A 5xx says nothing about the request.
    #[must_use]
    pub const fn refused(&self) -> bool {
        matches!(self, Self::Broker { status: 400..=407 | 409..=499, .. })
    }

    /// Whether the broker refused the request for coming too fast.
    #[must_use]
    pub const fn too_fast(&self) -> bool {
        matches!(self, Self::Broker { status: 429, .. })
    }

    /// Whether this error proves nothing reached the broker: the adapter
    /// refused the write while building it, before anything was sent. Every
    /// [`Broker`](crate::Broker) answers these only before it sends. After
    /// any other error but a [`refused`](Self::refused) one, nobody knows
    /// whether the broker took it.
    #[must_use]
    pub const fn sent_nothing(&self) -> bool {
        matches!(
            self,
            Self::PayloadInvalid(_)
                | Self::UnsupportedExchange
                | Self::InstrumentUnresolved
                | Self::UnknownSide
                | Self::UnknownOrderType
                | Self::UnsupportedProduct
                | Self::UnsupportedValidity
                | Self::BadQuantity
                | Self::BadDisclosedQuantity
                | Self::DisclosedOverQuantity
                | Self::BadPrice
                | Self::VarietyRefused
                | Self::VarietyNotPorted
                | Self::MarketProtectionRefused
                | Self::BadOrderId
                | Self::PositionUnconfirmed
                | Self::OrderUnconfirmed
                | Self::ReadOnlySession
                | Self::Transport(TransportError::Refused)
                | Self::UnsupportedVerb
        )
    }
}

impl std::fmt::Display for WriteError {
    // A diagnostic for logs, not UI text: the code and, for a broker
    // refusal, its code. Never the broker's message.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PayloadInvalid(field) => write!(f, "payload_invalid ({field})"),
            Self::Broker { broker_code, .. } => {
                write!(f, "{} (broker code {broker_code})", self.code())
            }
            other => f.write_str(other.code()),
        }
    }
}

impl std::error::Error for WriteError {}
