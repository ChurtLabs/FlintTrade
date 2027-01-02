//! What a broker says one account holds.
//!
//! - [`book`]: funds, holdings, positions, orders and trades, in one shape
//!   for every broker;
//! - [`today`]: what those add up to for the checks on an order: what is
//!   open, the day's profit or loss, and the options' Greeks;
//! - [`loan`]: what a broker lends on margin-funded shares and what a day of
//!   it costs, both estimates.

pub mod book;
pub mod loan;
pub mod today;
