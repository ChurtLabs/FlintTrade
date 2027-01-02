//! Scans: which symbols match a set of conditions, and the live lists.
//!
//! - [`condition`]: the indicator and operator codes, and the check a
//!   condition gets when it is made;
//! - [`figures`]: the scan's own indicator figures. They are not the chart's
//!   ([`crate::indicators`]): the RSI and the ATR are simple averages here,
//!   and Wilder's there;
//! - [`evaluate`]: how a condition reads the bars, and what is shown of a
//!   symbol that matched;
//! - [`list`]: the live scanner's ranked lists;
//! - [`carry`]: what a share bought and its future sold together would leave.
//!
//! Reading bars, the lists of symbols, the clock and every word shown stay
//! with the caller.

pub mod carry;
pub mod condition;
pub mod evaluate;
pub mod figures;
pub mod list;
