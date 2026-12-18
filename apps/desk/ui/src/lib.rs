//! FlintTrade desk widgets.
//!
//! The parts of the native desk that hold no app state and no feed, so any
//! panel can use them:
//!
//! - [`colour`]: turns the view crate's theme data into GPUI colours and
//!   backgrounds. Every colour a widget paints comes through here.
//! - [`chart`]: the candlestick chart with volume, a crosshair, pan, zoom,
//!   and trend-line and horizontal-line drawings.
//! - [`chain`]: the option-chain table.
//! - [`plot`]: small line and bar plots with marker lines, for the
//!   options widgets.
//! - [`widgets`]: small shared pieces such as the chip.
//!
//! Every word comes from `flinttrade_view::words` and every number, date and
//! time from `flinttrade_view::en_in`.

pub mod chain;
pub mod chart;
pub mod colour;
pub mod plot;
pub mod widgets;
