//! FlintTrade's core.
//!
//! This crate holds the trading model and its rules. It does no input or
//! output: brokers, feeds, storage, the clock and models reach it through
//! traits that other crates implement. Phase 1 of the migration plan fills it
//! with the market model, indicators, option maths and data-quality filters.
