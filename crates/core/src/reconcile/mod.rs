//! Broker reconciliation: what FlintTrade believes against what the broker
//! reports, as pure rules.
//!
//! Reconciliation only reports. It never repairs a position, places, marks
//! or cancels an order, or pauses trading; the caller decides what a finding
//! means. The Python it ports, and what each module keeps:
//!
//! - [`report`]: the gateway's report (`flinttrade_gateway.reconciliation`):
//!   the broker's order book, positions and holdings against FlintTrade's
//!   mirror, each discrepancy with its fixed severity, or an error report
//!   when a fetch failed or a snapshot is malformed.
//! - [`runner`]: the engine runner's rules (`reconciliation_runner`): who is
//!   due on the broker's cadence, the check of a persisted payload, the path
//!   it is kept under, and when a mismatch is audited once.
//! - [`positions`]: the engine's older snapshot comparison
//!   (`flinttrade_engine.reconciliation`), with its report of positions
//!   closed outside FlintTrade.
//! - [`reduce_only`]: whether an order only reduces an open position, read
//!   from raw broker rows under every field name the brokers use, and the
//!   process's holds on exits not yet visible on a book.
//! - [`session`]: when a broker session ends (the daily resets and the
//!   renewal leeway); FlintTrade has no logout job of its own.
//!
//! Rows arrive as the JSON the adapters' normalised reads give. No clock,
//! file, lock or broker call is made here: the caller passes the time and
//! does the input and output.

mod py;

pub mod positions;
pub mod reduce_only;
pub mod report;
pub mod runner;
pub mod session;
