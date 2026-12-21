//! The broker write trait.

use std::future::Future;

use flinttrade_core::brokers::{Broker as BrokerId, OrderStatus};

use crate::error::WriteError;
use crate::gated::{GatedCancel, GatedModify, GatedPlace};

/// What a broker acknowledged for a place: every order id it gave (a sliced
/// order gives one per slice), first id first.
///
/// An acknowledgement says the broker took the request, not that anything
/// filled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceAck {
    /// The order ids, at least one, none repeated.
    pub order_ids: Vec<String>,
}

/// A broker's write surface. Each write takes its gated order by value, so
/// it cannot happen without a verified context, and not twice.
///
/// Only [`router`](crate::router) should call these: it runs the guards in
/// front of them.
pub trait Broker {
    /// Which broker this is.
    fn id(&self) -> BrokerId;

    /// Whether the broker's order surface takes an algo tag; the router asks
    /// its algo-tag guard only for such a broker.
    fn supports_algo_tag(&self) -> bool;

    /// Whether the session may only read.
    fn read_only(&self) -> bool;

    /// Places an order, tagged with `tag` (empty for none).
    fn place(
        &self,
        order: GatedPlace,
        tag: &str,
    ) -> impl Future<Output = Result<PlaceAck, WriteError>>;

    /// Modifies an order.
    fn modify(&self, order: GatedModify) -> impl Future<Output = Result<(), WriteError>>;

    /// Cancels an order.
    fn cancel(&self, order: GatedCancel) -> impl Future<Output = Result<(), WriteError>>;

    /// A read the exit cap needs: the net open units of one contract and
    /// product (long positive, short negative, 0 when there is none).
    ///
    /// # Errors
    ///
    /// [`WriteError::ReadInvalid`] when the positions cannot be read, or two
    /// rows answer for the contract.
    fn net_position(
        &self,
        symbol: &str,
        exchange: &str,
        product: &str,
    ) -> impl Future<Output = Result<i64, WriteError>>;

    /// A read after a write: one order's status.
    fn order_status(&self, order_id: &str)
    -> impl Future<Output = Result<OrderStatus, WriteError>>;
}
