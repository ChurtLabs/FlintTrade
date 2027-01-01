//! FlintTrade's core.
//!
//! This crate holds the trading model and its rules. It does no input or
//! output: brokers, feeds, storage, the clock and models reach it through
//! traits or arguments that other crates supply. Phase 1 of the migration
//! plan fills it with the market model, indicators, option maths, order
//! maths and data-quality filters, called from Python through `flinttrade-py`
//! until the native app takes over.
//!
//! Three rules hold for everything in here:
//!
//! - **No input or output.** No clock, files, network, threads or OS
//!   randomness, because the web client runs this crate as WebAssembly.
//!   Today's date and time are always arguments.
//! - **Codes, not text.** Sides, products, order types and the rest are
//!   stable codes ([`codes`]). Display text and number formatting (en-IN)
//!   live in the UI crates, never here.
//! - **Decimals, not floats, for money.** Prices and quantities are
//!   [`rust_decimal::Decimal`]; times carry IST explicitly ([`ist`]).
//!   Floats appear only in statistical maths such as option Greeks.
//!
//! [`chart`] and [`link`] hold the JSON contracts a chart and the link bus
//! need; [`contract`] has the rules they share (fault codes, prices as
//! JSON numbers, times as Unix seconds).

#[macro_use]
pub mod contract;

pub mod accounts;
pub mod ai_orders;
pub mod brokers;
pub mod calculator;
pub mod chart;
pub mod codes;
pub mod data;
pub mod history;
pub mod indicators;
pub mod instrument;
pub mod ist;
pub mod journal;
pub mod link;
pub mod options;
pub mod orders;
pub mod practice;
pub mod reconcile;
pub mod repository;
pub mod risk_notice;
pub mod safety;
pub mod scan;
pub mod schedule;
pub mod session;
pub mod study;
pub mod tries;

pub use rust_decimal::Decimal;
