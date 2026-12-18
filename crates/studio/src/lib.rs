//! The managed Unsloth Studio engine, as FlintTrade runs it.
//!
//! Unsloth Studio is FlintTrade's local AI engine: chat, model loading and
//! training run in it, as a separate process on this computer. This crate
//! holds what FlintTrade needs to manage it and talk to it, with no input or
//! output of its own:
//!
//! - [`pin`]: the exact Unsloth and unsloth-zoo commits FlintTrade installs.
//! - [`install`]: the steps that install that commit into the workspace, as
//!   data. Whoever runs them passes a [`install::Runner`].
//! - [`lock`]: FlintTrade's own hashed lock for Studio's Python packages,
//!   and the check of the installed environment against it.
//! - [`launch`]: the command that starts Studio, which can only bind a
//!   loopback address.
//! - [`watchdog`]: a pure state machine that decides when to probe, restart
//!   or give up, fed with the time and what each probe saw.
//! - [`key`]: Studio's API keys, which never print and say which routes they
//!   may reach.
//! - [`api`] and [`client`]: the wire types of the pinned routes and a typed
//!   client that builds each request and reads each answer, without sending
//!   anything itself.
//! - [`sse`]: the reader for Studio's streamed chat answers.
//! - [`progress`]: the reader for a training run's progress stream.
//! - [`owner`]: the desktop secret, the session it buys and minting
//!   FlintTrade's two keys, which only the desk's runner does.
//!
//! The desk and the host bring the process handling and the HTTP transport.
//! Nothing here places, changes or cancels an order.

pub mod api;
pub mod client;
pub mod install;
pub mod key;
pub mod launch;
pub mod lock;
pub mod owner;
pub mod pin;
pub mod progress;
pub mod sse;
pub mod watchdog;
