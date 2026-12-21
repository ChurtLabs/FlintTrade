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
//! - the host sends an event ([`chain::CHAIN_EVENT`],
//!   [`ticket::TICKET_EVENT`]) with what to draw;
//! - the screen posts a message ([`chain::PICK_POST`],
//!   [`ticket::TICKET_POST`]) when the user presses something the host
//!   acts on.
//!
//! The screen keeps nothing between surfaces: each surface has its own
//! copy of what the host sent last.

pub mod chain;
pub mod theme;
pub mod ticket;

pub use chain::OptionChain;
pub use ticket::OrderTicket;
