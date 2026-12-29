//! FlintTrade's screens on NSH.
//!
//! Each screen is written once here, in Rust on NSH, and shown wherever
//! FlintTrade runs: inside the GPUI Kit desk now (through NSH's GPUI
//! backend), and on the phone, web and terminal builds later. A screen
//! draws what its host sends it and tells the host what the user picked;
//! the sums, the words and the market stay with the host, so every
//! platform shows the same figures.
//!
//! The host and a screen talk over NSH's host channel, in JSON:
//!
//! - the host sends an event ([`tracking::SCREEN_EVENT`]) with what to
//!   draw;
//! - the screen posts a message ([`tracking::ACT_POST`]) when the user
//!   presses something the host acts on.
//!
//! A root that runs in the same process as the screens (a phone, the web,
//! a terminal) needs no channel: it calls the functions the events stand
//! for and is told the posts through [`link::answer_here`].
//!
//! The screen keeps nothing between surfaces: each surface has its own
//! copy of what the host sent last.

pub mod chrome;
pub mod icons;
pub mod link;
pub mod look;
pub mod parts;
pub mod shell;
pub mod theme;
pub mod tracking;

pub use shell::DeskShell;
