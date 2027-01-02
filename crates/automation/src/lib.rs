//! FlintTrade's automation: its rules, with no clock, threads, files or
//! network.
//!
//! - [`report`]: the day's report's figures;
//! - [`scan_alert`]: scan alerts, saved scans that run during market hours
//!   and notify on new matches: their definition and its checks, when one
//!   is due, which matches are new after the cooldown, and the
//!   notification's text;
//! - [`strategy_schedule`]: a saved strategy that starts and stops on the
//!   Practice account at set times.
//!
//! The clock, the broker calls and the stores stay with the caller, the
//! engine. Nothing here places, changes or cancels an order.

pub mod report;
pub mod scan_alert;
pub mod strategy_schedule;
