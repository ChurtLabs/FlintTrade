//! FlintTrade's broker writes: place, modify and cancel.
//!
//! Every write takes a gated order by value: a [`GatedPlace`],
//! [`GatedModify`] or [`GatedCancel`], each made only from the
//! [`GatedOrder`](flinttrade_core::safety::gate::GatedOrder) that
//! [`verify_at_broker`](flinttrade_core::safety::gate::verify_at_broker)
//! hands back once a `SafetyContext` has verified and its gate id has been
//! consumed. So no write can be built without a verified context, and none
//! can be sent twice.
//!
//! - [`router`] runs the gateway's sequence after the gate, with the core's
//!   guards: verify the context, then the Live LIMIT-with-band rule
//!   ([`live`]), the order rules and the broker's order budget, the exit
//!   cap, the algo tag and the per-second rate limit, then the write. Every
//!   broker but Upstox and Zerodha is refused there as locked.
//! - [`upstox`] is the Upstox adapter: the place, modify and cancel requests
//!   and the answers, ported from the gateway's `upstox.py` and
//!   `upstox_mapping.py`, over a [`Transport`] so tests never reach a
//!   network. [`upstox::SdkTransport`] carries live requests on the official
//!   SDK's client.
//! - [`zerodha`] is the Zerodha adapter, on its official SDK.
//!
//! - [`emergency`] is the emergency path: the kill switch's cancel and
//!   flatten and the MTM breaker's flatten of one account, each write minted
//!   with the intent source `emergency_reduction` and sent through the
//!   router, with an intent journal so a lost answer is never replayed.
//!
//! - [`ai_tools`] are the order tools an AI agent calls: the AI policy
//!   (`flinttrade_core::ai_orders`), then the five layers and the gate, then
//!   the router, each step taking only the previous step's output.
//!
//! Before any of that an account signs in and is read, and every broker does
//! both through the same two traits:
//!
//! - [`signin`] is [`BrokerSignIn`]: the ways a broker lets a person sign in,
//!   and the [`BrokerSession`] each gives.
//! - [`account`] is [`AccountReads`]: funds, holdings, positions, orders and
//!   trades as [`flinttrade_core::accounts::book`] shapes them.
//!   [`upstox::UpstoxAccount`] is the first broker with both.
//! - [`approval`] is how a person approves selling the shares they hold.
//! - [`kept`] is the stops and targets a broker keeps for days.
//!
//! Money stays exact: request bodies are written from decimals, never through
//! a float. The access token is an [`AccessToken`], which never prints.
//!
//! The host serves sign-in and the reads. No Live write is wired in yet.

pub mod account;
pub mod ai_tools;
pub mod approval;
pub mod broker;
pub mod delta;
pub mod dhan;
pub mod emergency;
pub mod error;
mod flatten;
pub mod gated;
pub mod groww;
pub mod indmoney;
pub mod kept;
pub mod kotakneo;
pub mod live;
pub mod loss_exit;
pub mod news;
mod request;
pub mod router;
mod row;
pub mod secret;
pub mod signin;
mod split;
pub mod tradesmart;
pub mod transport;
pub mod upstox;
pub mod zerodha;

mod number;

pub use account::{AccountReads, BrokerAccount, MarketReads, ReadError};
pub use broker::{Broker, PlaceAck, WriteSummary};
pub use error::WriteError;
pub use gated::{GatedCancel, GatedModify, GatedPlace, GatedWrite, PlaceFields};
pub use secret::AccessToken;
pub use signin::{BrokerSession, BrokerSignIn, Secret, SignInError};
pub use transport::{Method, Request, Response, Transport, TransportError};
