//! Order maths and the exchange tables.
//!
//! Everything an order needs checked or worked out before it can be sent,
//! with no input or output:
//!
//! - [`rules`]: the dated order rules table (`order_rules.json`) and its
//!   evaluator, price bands, the stop-loss gap and stop-loss limit prices.
//! - [`charges`]: statutory charges from the dated charges table
//!   (`indian_charges.json`), in rupees as [`Decimal`](crate::Decimal).
//! - [`freeze`]: quantity freeze limits, the largest placeable quantity and
//!   whole-lot freeze chunks.
//! - [`lots`]: FlintTrade's own limit in lots, and the built-in lot-size
//!   table.
//! - [`listing`]: each contract's lot size and freeze from the broker's daily
//!   file.
//! - [`expiry`]: expiry weekdays and contract expiry dates.
//! - [`expiry_history`]: the expiry day and settlement method in force on a date.
//! - [`tick`]: rounding a price to a tick.
//! - [`status`]: the typed order status and the broker spellings that map to it.
//! - [`symbol`]: the contract spellings the tables are keyed by.
//!
//! # Tables
//!
//! The tables are JSON, embedded at build time with `include_str!` and parsed
//! once on first use; nothing is read from disk at runtime. They all live in
//! `crates/core/data/orders/`, so nothing here depends on the Python folders.
//! The Python backend reads `order_rules.json` and `indian_charges.json` from
//! its Rust extension and the React terminal reads the files, so there is one
//! copy of each. The freeze, lot and expiry tables equal today's Python
//! dictionaries.
//!
//! # Failing closed
//!
//! An unknown exchange, order type, product or instrument, a missing table row
//! or an input that could mean two things is an [`OrderError`] or a refusal,
//! never a silent default. Where today's Python falls back instead, the
//! difference is listed in the known-failures register in `docs/RUST.md`.

pub mod brokerage;
pub mod charges;
pub mod cost;
pub mod delta;
pub mod expiry;
pub mod expiry_history;
pub mod freeze;
pub mod listing;
pub mod lots;
pub mod nse_daily;
pub mod rule_files;
pub mod rules;
pub mod status;
pub mod symbol;
pub mod tick;

/// Why an order calculation refused to answer.
///
/// Each variant has a stable [`code`](OrderError::code). The `Display` text is
/// a diagnostic for logs, never shown to the operator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderError {
    /// A table did not parse, so nothing that reads it answers.
    TableInvalid {
        /// The table's file name.
        table: &'static str,
        /// What the parser said.
        detail: String,
    },
    /// The exchange is not one the tables cover.
    UnknownExchange(String),
    /// The order type is not one of MARKET, LIMIT, SL or SL-M or a known
    /// broker spelling of them.
    UnknownOrderType(String),
    /// The product is not MIS, CNC, NRML or MTF.
    UnknownProduct(String),
    /// The symbol on a derivatives exchange spells neither an option nor a
    /// future, so the instrument kind would be a guess.
    UnknownInstrument {
        /// The symbol as given.
        symbol: String,
        /// The exchange as given.
        exchange: String,
    },
    /// The exchange is an index segment, which can be quoted but not traded.
    QuoteOnly(String),
    /// The charges table has no segment of this name, or none for this
    /// exchange and instrument.
    UnknownSegment(String),
    /// The charges table has no rate in force for a component it levies.
    MissingRate {
        /// The charge component, such as `stt`.
        component: &'static str,
        /// The segment.
        segment: String,
    },
    /// The order rules table has no row of this id.
    UnknownRule(String),
    /// A rule's parameter is missing or not a number.
    InvalidParameter {
        /// The rule id.
        rule: String,
        /// The parameter name.
        name: &'static str,
    },
    /// A tick size that is zero or negative.
    InvalidTick,
    /// A lot size of zero.
    InvalidLotSize,
    /// A price, quantity or amount outside what the maths can hold.
    Overflow,
}

impl OrderError {
    /// A stable code for the error, for the API and the Python bindings.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::TableInvalid { .. } => "table_invalid",
            Self::UnknownExchange(_) => "unknown_exchange",
            Self::UnknownOrderType(_) => "unknown_order_type",
            Self::UnknownProduct(_) => "unknown_product",
            Self::UnknownInstrument { .. } => "unknown_instrument",
            Self::QuoteOnly(_) => "quote_only",
            Self::UnknownSegment(_) => "unknown_segment",
            Self::MissingRate { .. } => "missing_rate",
            Self::UnknownRule(_) => "unknown_rule",
            Self::InvalidParameter { .. } => "invalid_parameter",
            Self::InvalidTick => "invalid_tick",
            Self::InvalidLotSize => "invalid_lot_size",
            Self::Overflow => "overflow",
        }
    }
}

impl std::error::Error for OrderError {}

impl std::fmt::Display for OrderError {
    // A diagnostic for logs and errors, not UI text.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TableInvalid { table, detail } => write!(f, "{}: {table}: {detail}", self.code()),
            Self::UnknownExchange(value)
            | Self::UnknownOrderType(value)
            | Self::UnknownProduct(value)
            | Self::QuoteOnly(value)
            | Self::UnknownSegment(value)
            | Self::UnknownRule(value) => write!(f, "{}: {value:?}", self.code()),
            Self::UnknownInstrument { symbol, exchange } => {
                write!(f, "{}: {symbol:?} on {exchange:?}", self.code())
            }
            Self::MissingRate { component, segment } => {
                write!(f, "{}: {component} for {segment:?}", self.code())
            }
            Self::InvalidParameter { rule, name } => write!(f, "{}: {rule}.{name}", self.code()),
            Self::InvalidTick | Self::InvalidLotSize | Self::Overflow => f.write_str(self.code()),
        }
    }
}

/// Parses an ISO `YYYY-MM-DD` date, as the tables and the bindings write it.
#[must_use]
pub fn parse_date(text: &str) -> Option<time::Date> {
    let format = time::macros::format_description!("[year]-[month]-[day]");
    time::Date::parse(text, &format).ok()
}

/// Rounds to whole paise (two places), half away from zero, keeping two
/// places in the result as Python's `quantize(Decimal("0.01"))` does.
pub(crate) fn round_paise(value: crate::Decimal) -> crate::Decimal {
    let mut rounded =
        value.round_dp_with_strategy(2, rust_decimal::RoundingStrategy::MidpointAwayFromZero);
    rounded.rescale(2);
    rounded
}
