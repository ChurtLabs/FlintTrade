//! `flinttrade-remote`: remote access to FlintTrade, Tailscale first.
//!
//! Phones, the web client and other devices reach the user's own computer
//! (or, later, a headless server) through one gateway:
//!
//! - [`listen`]: nothing is reachable from another device until the user
//!   turns remote access on, and then only on the computer's Tailscale
//!   addresses, never `0.0.0.0`; Tailscale's WireGuard tunnel encrypts the
//!   traffic and no public tunnel is opened.
//! - [`pairing`] and [`devices`]: a one-time code shown on the computer
//!   pairs a device, which gets a credential stored only as a hash; devices
//!   can be listed and revoked, and an unknown or revoked one gets 401.
//!   Pairing opens nothing by itself: a device still signs in.
//! - [`policy`]: every request is remote; Live writes are refused whatever
//!   the request says, reads, Practice and the kill switch work, and the
//!   routes the engine keeps to this computer are refused.
//! - [`limits`]: rate limits per peer and per device, and a body limit.
//! - [`gateway`]: the server that puts these together and passes what is
//!   allowed to the host on loopback, marked remote, with strict headers.
//!
//! Broker tokens and the vault never pass through: the host's private link
//! is refused, and the engine never sends a token to any client.

pub mod devices;
pub mod gateway;
pub mod limits;
pub mod listen;
pub mod pairing;
pub mod policy;
pub mod secret;
pub mod store;

pub use gateway::{Gateway, GatewayConfig};
pub use listen::{PeerRule, RemoteAccess};
pub use store::RemoteDir;
