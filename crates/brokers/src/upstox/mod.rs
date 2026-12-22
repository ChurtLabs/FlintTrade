//! The Upstox adapter: place, modify and cancel over a [`Transport`].
//!
//! Ported from the gateway's `UpstoxAdapter` (`upstox.py`) and
//! `upstox_mapping.py`. A place resolves the instrument first (Upstox trades
//! by `SEGMENT|TOKEN` key), then dispatches on the order's variety; see
//! [`mapping::place_request`]. Upstox's GTT orders, multi-orders, the
//! emergency writes and position conversion are not ported yet and are
//! refused.

pub mod mapping;
mod sdk;

pub use sdk::SdkTransport;

use flinttrade_core::brokers::{Broker as BrokerId, OrderStatus};

use crate::broker::{Broker, PlaceAck};
use crate::error::WriteError;
use crate::gated::{GatedCancel, GatedModify, GatedPlace};
use crate::secret::AccessToken;
use crate::transport::{Request, Response, Transport};

/// Resolves a FlintTrade contract to its Upstox instrument key, such as
/// `NSE_FO|43919`, from the instruments master the caller holds.
pub trait InstrumentResolver {
    /// The key for `symbol` on `exchange` (FlintTrade's codes), or `None`
    /// when the master has no single answer.
    fn instrument_key(&self, symbol: &str, exchange: &str) -> Option<String>;
}

/// An Upstox session: the day's access token and whether it may only read.
#[derive(Debug)]
pub struct UpstoxSession {
    token: AccessToken,
    read_only: bool,
}

impl UpstoxSession {
    /// A session with `token`. `read_only` is set for an analytics token,
    /// which Upstox lets read but not trade.
    #[must_use]
    pub const fn new(token: AccessToken, read_only: bool) -> Self {
        Self { token, read_only }
    }
}

/// The Upstox adapter.
#[derive(Debug)]
pub struct UpstoxAdapter<T, R> {
    transport: T,
    resolver: R,
    session: UpstoxSession,
}

impl<T: Transport, R: InstrumentResolver> UpstoxAdapter<T, R> {
    /// An adapter sending through `transport` for `session`.
    pub const fn new(transport: T, resolver: R, session: UpstoxSession) -> Self {
        Self {
            transport,
            resolver,
            session,
        }
    }

    async fn send(&self, request: &Request) -> Result<Response, WriteError> {
        if self.session.token.is_empty() {
            return Err(WriteError::Transport(
                crate::transport::TransportError::Refused,
            ));
        }
        self.transport
            .send(&self.session.token, request)
            .await
            .map_err(WriteError::Transport)
    }

    async fn write(&self, request: &Request) -> Result<Response, WriteError> {
        if self.session.read_only {
            return Err(WriteError::ReadOnlySession);
        }
        self.send(request).await
    }
}

/// The place request for `order` with the key `resolve` gives, checked as
/// the gateway checks its resolver's answer. The resolver is asked first,
/// as in the gateway.
///
/// # Errors
///
/// [`WriteError::UnsupportedExchange`], [`WriteError::InstrumentUnresolved`]
/// or a mapping refusal ([`mapping::place_request`]).
pub fn build_place<R: InstrumentResolver>(
    resolver: &R,
    order: &crate::gated::PlaceFields,
    tag: &str,
) -> Result<Request, WriteError> {
    let key = resolver
        .instrument_key(&order.symbol, &order.exchange)
        .ok_or(WriteError::InstrumentUnresolved)?;
    let key = key.trim();
    mapping::check_instrument_key(&order.exchange, key)?;
    mapping::place_request(order, key, tag)
}

impl<T: Transport, R: InstrumentResolver> Broker for UpstoxAdapter<T, R> {
    fn id(&self) -> BrokerId {
        BrokerId::Upstox
    }

    fn supports_algo_tag(&self) -> bool {
        // Upstox's order surface advertises no algo tag, so the gateway sends
        // every Upstox order with an empty tag.
        false
    }

    fn read_only(&self) -> bool {
        self.session.read_only
    }

    async fn place(&self, order: GatedPlace, tag: &str) -> Result<PlaceAck, WriteError> {
        let request = build_place(&self.resolver, order.fields(), tag)?;
        let response = self.write(&request).await?;
        let answer = mapping::answer(&response, WriteError::AckInvalid)?;
        Ok(PlaceAck {
            order_ids: mapping::order_ids(&answer)?,
        })
    }

    async fn modify(&self, order: GatedModify) -> Result<(), WriteError> {
        let request = mapping::modify_request(order.order_id(), order.changes())?;
        let response = self.write(&request).await?;
        // The gateway reads nothing from a modify's success.
        if (200..300).contains(&response.status) {
            Ok(())
        } else {
            Err(mapping::broker_error(&response))
        }
    }

    async fn cancel(&self, order: GatedCancel) -> Result<(), WriteError> {
        // Upstox's cancel takes the order id alone; the gateway's adapter
        // fails on any extra.
        if !order.extras().is_empty() {
            return Err(WriteError::PayloadInvalid("cancel extras"));
        }
        let request = mapping::cancel_request(order.order_id())?;
        let response = self.write(&request).await?;
        if (200..300).contains(&response.status) {
            Ok(())
        } else {
            Err(mapping::broker_error(&response))
        }
    }

    async fn net_position(
        &self,
        symbol: &str,
        exchange: &str,
        product: &str,
    ) -> Result<i64, WriteError> {
        let response = self.send(&mapping::positions_request()).await?;
        let answer = mapping::answer(&response, WriteError::ReadInvalid)?;
        mapping::net_position(&answer, symbol, exchange, product)
    }

    async fn order_status(&self, order_id: &str) -> Result<OrderStatus, WriteError> {
        if !crate::gated::is_canonical_order_id(order_id) {
            return Err(WriteError::BadOrderId);
        }
        let response = self.send(&mapping::order_details_request(order_id)).await?;
        let answer = mapping::answer(&response, WriteError::ReadInvalid)?;
        mapping::order_status(&answer)
    }
}
