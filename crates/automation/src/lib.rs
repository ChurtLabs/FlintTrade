//! FlintTrade's automation: the rules the maintenance scheduler and the
//! post-market job follow, with no clock, threads, files or network.
//!
//! - [`jobs`]: the built-in job table (what each job is for and its trigger
//!   arguments), which trigger arguments the IST cron trigger takes, whether a
//!   job may run, and what one run does to its counters and history;
//! - [`trade_row`]: how the post-market job reads a stored trade row;
//! - [`report`]: the post-market report's figures;
//! - [`message`]: the texts the jobs send to the notification sink;
//! - [`scan_alert`]: scan alerts, saved scans that run during market hours
//!   and notify on new matches: their definition and its checks, when one
//!   is due, which matches are new after the cooldown, and the
//!   notification's text;
//! - [`strategy_schedule`]: a saved strategy that starts and stops on the
//!   Practice account at set times.
//!
//! When each job fires is `flinttrade_core::schedule` (the cron maths and the
//! market calendar); this crate does not duplicate it. The scheduler's timer
//! loop, its threads, the clock, the broker calls and the stores stay with the
//! caller (today the Python cron manager; later the Rust engine).
//!
//! Nothing here places, changes or cancels an order.

pub mod jobs;
pub mod message;
pub mod report;
pub mod scan_alert;
pub mod strategy_schedule;
pub mod trade_row;
