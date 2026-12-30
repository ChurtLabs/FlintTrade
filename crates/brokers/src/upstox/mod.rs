//! The Upstox adapter: place, modify and cancel over a [`Transport`].
//!
//! Ported from the gateway's `UpstoxAdapter` (`upstox.py`) and
//! `upstox_mapping.py`. A place resolves the instrument first (Upstox trades
//! by `SEGMENT|TOKEN` key), then dispatches on the order's variety; see
//! [`mapping::place_request`]. The emergency writes come from one read of
//! the account (`flatten`). Upstox's GTT orders, but for their cancel,
//! multi-orders and position conversion are not ported yet and are refused.
//!
//! [`UpstoxAccount`] signs an account in and reads it; it cannot write.

mod account;
mod contracts;
mod flatten;
pub mod mapping;
mod news;
mod order_reads;
mod reads;
mod sdk;

pub use account::{UpstoxAccount, live_configuration};
pub use sdk::SdkTransport;

pub use crate::broker::InstrumentResolver;

use flinttrade_core::brokers::{Broker as BrokerId, OrderStatus};
use flinttrade_core::codes::Side;
use flinttrade_core::safety::emergency::{EmergencyPlan, EmergencyPolicy};
use flinttrade_core::safety::gate::Value as GateValue;
use rust_decimal::Decimal;

use crate::broker::{Broker, PlaceAck, WriteSummary};
use crate::emergency::Protections;
use crate::error::WriteError;
use crate::flatten::{Snapshot, cancels_an_exit};
use crate::gated::{GatedCancel, GatedModify, GatedPlace, GatedWrite};
use crate::kept::{CANCEL_VARIETY, KeptExit};
use crate::secret::AccessToken;
use crate::transport::{Request, Response, Transport};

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

/// The request for the positions of `product`: Upstox lists the
/// margin-trading ones apart.
fn positions_request(product: &str) -> Request {
    if product.eq_ignore_ascii_case("MTF") {
        mapping::mtf_positions_request()
    } else {
        mapping::positions_request()
    }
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

    async fn read(&self, request: &Request) -> Result<serde_json::Value, WriteError> {
        mapping::answer(&self.send(request).await?, WriteError::ReadInvalid)
    }

    /// One emergency exit, after a last look at the position: the account
    /// may have been closed by hand since the plan was made.
    async fn reduce(&self, order: &mapping::ReducingOrder) -> Result<WriteSummary, WriteError> {
        let request = mapping::reducing_request(order)?;
        let positions = self
            .read(&positions_request(&order.product))
            .await
            .map_err(|_| WriteError::PositionUnconfirmed)?;
        let open = flatten::open_units(&positions, &order.token, &order.product)
            .map_err(|_| WriteError::PositionUnconfirmed)?;
        if (open < 0) != order.buys || open.unsigned_abs() < order.quantity {
            return Err(WriteError::PositionUnconfirmed);
        }
        let response = self.write(&request).await?;
        let order_ids = mapping::order_ids(&mapping::answer(&response, WriteError::AckInvalid)?)?;
        let orders = order_ids.len() as u64;
        Ok(WriteSummary {
            order_ids,
            total: orders,
            success: orders,
            errors: Vec::new(),
        })
    }

    /// Orders before positions: a fill between the two reads then shows in
    /// the positions, never in the orders alone.
    async fn snapshot(&self) -> Result<Snapshot, WriteError> {
        let orders = self.read(&mapping::order_book_request()).await?;
        // Asked twice, as its triggers are best cancelled first. An account
        // whose triggers cannot be read is still closed.
        let mut gtt = self.read(&mapping::gtt_book_request()).await.ok();
        if gtt.is_none() {
            gtt = self.read(&mapping::gtt_book_request()).await.ok();
        }
        let positions = self.read(&mapping::positions_request()).await?;
        // An account whose margin-trading positions cannot be read still
        // closes the others.
        let mtf = self.read(&mapping::mtf_positions_request()).await.ok();
        flatten::snapshot(&orders, gtt.as_ref(), &positions, mtf.as_ref())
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

    async fn place_kept(&self, order: GatedPlace, last: Decimal) -> Result<PlaceAck, WriteError> {
        let fields = order.fields();
        let exit = KeptExit::read(fields)?;
        let key = self
            .resolver
            .instrument_key(&fields.symbol, &fields.exchange)
            .ok_or(WriteError::InstrumentUnresolved)?;
        let key = key.trim();
        mapping::check_instrument_key(&fields.exchange, key)?;
        exit.may_go(last, self.resolver.most_per_order(key))?;
        let response = self.write(&mapping::kept_request(&exit, key)?).await?;
        let answer = mapping::answer(&response, WriteError::AckInvalid)?;
        Ok(PlaceAck {
            order_ids: vec![mapping::kept_id(&answer)?],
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
        // fails on any extra. An exit it keeps is known by its id, which
        // must then be one of those.
        let kept = matches!(order.extras().get("variety"),
            Some(GateValue::Text(variety)) if variety == CANCEL_VARIETY);
        if kept && !mapping::is_gtt_order_id(order.order_id()) {
            return Err(WriteError::BadOrderId);
        }
        if order.extras().len() > usize::from(kept) {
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

    async fn execute(&self, order: GatedWrite) -> Result<WriteSummary, WriteError> {
        match order.verb() {
            "place_reducing_order" => self.reduce(&mapping::reducing_order(order.fields())?).await,
            "exit_all_positions" => {
                // Only a segment is ever swept: a sweep of the whole account
                // could close a position an exit is already closing.
                let Some(GateValue::Text(segment)) = order.fields().get("segment") else {
                    return Err(WriteError::UnsupportedVerb);
                };
                let response = self.write(&mapping::exit_segment_request(segment)).await?;
                mapping::exit_summary(&mapping::answer(&response, WriteError::AckInvalid)?)
            }
            _ => Err(WriteError::UnsupportedVerb),
        }
    }

    async fn plan_emergency_reduction(
        &self,
        policy: EmergencyPolicy,
        protected: &Protections,
    ) -> Result<Option<EmergencyPlan>, WriteError> {
        let plan = self.snapshot().await?.plan(policy, protected)?;
        // An exit that no longer fits its position may only have filled
        // between the two reads: look again before it is cancelled.
        if cancels_an_exit(&plan) {
            return self.snapshot().await?.plan(policy, protected).map(Some);
        }
        Ok(Some(plan))
    }

    async fn net_position(
        &self,
        symbol: &str,
        exchange: &str,
        product: &str,
    ) -> Result<i64, WriteError> {
        let key = self
            .resolver
            .instrument_key(symbol, exchange)
            .ok_or(WriteError::InstrumentUnresolved)?;
        let request = positions_request(product);
        let response = self.send(&request).await?;
        let answer = mapping::answer(&response, WriteError::ReadInvalid)?;
        mapping::net_position(&answer, key.trim(), product)
    }

    async fn exiting_units(
        &self,
        symbol: &str,
        exchange: &str,
        product: &str,
        side: Side,
    ) -> Result<i64, WriteError> {
        let key = self
            .resolver
            .instrument_key(symbol, exchange)
            .ok_or(WriteError::InstrumentUnresolved)?;
        let orders = self.read(&mapping::order_book_request()).await?;
        flatten::waiting_units(&orders, key.trim(), product, side)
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
