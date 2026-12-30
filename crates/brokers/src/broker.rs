//! The broker write trait.

use std::future::Future;

use flinttrade_core::brokers::{Broker as BrokerId, OrderStatus};
use flinttrade_core::codes::Side;
use flinttrade_core::safety::emergency::{EmergencyPlan, EmergencyPolicy};
use rust_decimal::Decimal;

use crate::emergency::Protections;
use crate::error::WriteError;
use crate::gated::{GatedCancel, GatedModify, GatedPlace, GatedWrite};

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

/// What a broker answered for an extended write: the order ids it gave,
/// and for a bulk verb how many it tried, how many took and each error's
/// code.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WriteSummary {
    /// Order ids, none repeated.
    pub order_ids: Vec<String>,
    /// Writes the verb tried.
    pub total: u64,
    /// Writes the broker took.
    pub success: u64,
    /// The codes of the writes it refused.
    pub errors: Vec<String>,
}

/// Resolves a FlintTrade contract to the broker's own name for it, from the
/// instruments file the caller holds: Upstox's `NSE_FO|43919`, Zerodha's
/// `NFO:NIFTY26DECFUT`, TradeSmart's `NFO|43210`.
pub trait InstrumentResolver {
    /// The broker's name for `symbol` on `exchange` (FlintTrade's codes), or
    /// `None` when the file has no single answer.
    fn instrument_key(&self, symbol: &str, exchange: &str) -> Option<String>;

    /// What an order calls the instrument the broker names `key`, for a
    /// broker whose orders take another name than its books; `None` when it
    /// is not known.
    fn trading_symbol(&self, key: &str) -> Option<String> {
        let _ = key;
        None
    }

    /// The most units the exchange takes in one order of the instrument the
    /// broker names `key`, in whole lots; `None` when it is not known.
    fn most_per_order(&self, key: &str) -> Option<u64> {
        let _ = key;
        None
    }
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

    /// Leaves an exit with the broker for days
    /// ([`KeptExit`](crate::kept::KeptExit)). `last` is the instrument's
    /// price now. A broker FlintTrade cannot leave one with answers
    /// [`WriteError::VarietyNotPorted`], as the default does.
    fn place_kept(
        &self,
        order: GatedPlace,
        last: Decimal,
    ) -> impl Future<Output = Result<PlaceAck, WriteError>> {
        let _ = (order, last);
        async { Err(WriteError::VarietyNotPorted) }
    }

    /// Modifies an order.
    fn modify(&self, order: GatedModify) -> impl Future<Output = Result<(), WriteError>>;

    /// Cancels an order.
    fn cancel(&self, order: GatedCancel) -> impl Future<Output = Result<(), WriteError>>;

    /// An extended write ([`GatedWrite`]). A broker that does not take the
    /// verb answers [`WriteError::UnsupportedVerb`], as the default does.
    fn execute(&self, order: GatedWrite) -> impl Future<Output = Result<WriteSummary, WriteError>> {
        let _ = order;
        async { Err(WriteError::UnsupportedVerb) }
    }

    /// Reads the account once and plans the emergency reducing writes
    /// `policy` still needs, leaving out what `protected` already covers.
    /// It never writes. `Ok(None)` means the adapter has no authoritative
    /// read-back for an emergency, so the dispatch fails closed, as the
    /// default does.
    ///
    /// # Errors
    ///
    /// [`WriteError`] when the account cannot be read.
    fn plan_emergency_reduction(
        &self,
        policy: EmergencyPolicy,
        protected: &Protections,
    ) -> impl Future<Output = Result<Option<EmergencyPlan>, WriteError>> {
        let _ = (policy, protected);
        async { Ok(None) }
    }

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

    /// A read the exit cap needs, made before [`net_position`](Self::net_position):
    /// the units that orders still waiting on `side` of the contract and
    /// product would close.
    ///
    /// # Errors
    ///
    /// [`WriteError::ReadInvalid`] when the day's orders cannot be read.
    fn exiting_units(
        &self,
        symbol: &str,
        exchange: &str,
        product: &str,
        side: Side,
    ) -> impl Future<Output = Result<i64, WriteError>>;

    /// A read after a write: one order's status.
    fn order_status(&self, order_id: &str)
    -> impl Future<Output = Result<OrderStatus, WriteError>>;
}
