//! INDmoney's side of the write trait.

use flinttrade_core::brokers::{Broker as BrokerId, OrderStatus};
use flinttrade_core::codes::{Exchange, Side};
use flinttrade_core::safety::emergency::{EmergencyPlan, EmergencyPolicy};
use flinttrade_core::safety::gate::Value as GateValue;
use serde_json::{Value, json};

use super::account::{ORDERS_PATH, POSITIONS_PATH};
use super::client::{Failed, IndMoneyWire};
use super::orders::{Change, MOST_SHARES, Place, Placing};
use super::{flatten, orders};
use crate::broker::{Broker, InstrumentResolver, PlaceAck, WriteSummary};
use crate::emergency::Protections;
use crate::error::WriteError;
use crate::flatten::{Snapshot, cancels_an_exit};
use crate::gated::{GatedCancel, GatedModify, GatedPlace, GatedWrite, is_canonical_order_id};
use crate::request::Exit;
use crate::split::one_by_one;

/// The INDmoney adapter. It sends a write once and never again.
#[derive(Debug)]
pub struct IndMoneyAdapter<R> {
    wire: IndMoneyWire,
    names: R,
    read_only: bool,
}

fn read_error(failed: Failed) -> WriteError {
    orders::write_error(failed, WriteError::ReadInvalid)
}

fn unsent(failed: Failed) -> WriteError {
    orders::write_error(failed, WriteError::AckInvalid)
}

impl<R: InstrumentResolver> IndMoneyAdapter<R> {
    /// An adapter sending through `wire`, a session's calls
    /// ([`IndMoneyAccount::wire`](super::IndMoneyAccount::wire)). `names`
    /// gives INDmoney's scrip codes, `NFO_51011`.
    pub const fn new(wire: IndMoneyWire, names: R, read_only: bool) -> Self {
        Self {
            wire,
            names,
            read_only,
        }
    }

    const fn may_write(&self) -> Result<(), WriteError> {
        if self.read_only {
            Err(WriteError::ReadOnlySession)
        } else {
            Ok(())
        }
    }

    async fn list(&self, path: &str) -> Result<Vec<Value>, WriteError> {
        self.wire.list(path).await.map_err(read_error)
    }

    /// Places one order.
    async fn send(&self, order: Placing) -> Result<String, WriteError> {
        self.may_write()?;
        let answer = self.wire.write(order.path, &order.body).await;
        orders::placed(&answer.map_err(unsent)?)
    }

    /// The units open in one instrument and product, and whether they are a
    /// position to close.
    async fn held(&self, key: &str, product: &str) -> Result<(i64, bool), WriteError> {
        let positions = self.list(POSITIONS_PATH).await?;
        flatten::held_in(&positions, &self.names, key, product)
    }

    /// One emergency exit, after a last look at the position: the account
    /// may have been closed by hand since the plan was made.
    async fn exit(&self, exit: &Exit) -> Result<WriteSummary, WriteError> {
        // Refused for its own faults before anything is read.
        let request = orders::exit(exit)?;
        self.may_write()?;
        let held = self.held(&exit.key, &exit.product).await;
        let (net, open) = held.map_err(|_| WriteError::PositionUnconfirmed)?;
        if !open || (net < 0) != (exit.side == Side::Buy) || net.unsigned_abs() < exit.quantity {
            return Err(WriteError::PositionUnconfirmed);
        }
        Ok(WriteSummary {
            order_ids: vec![self.send(request).await?],
            total: 1,
            success: 1,
            errors: Vec::new(),
        })
    }

    /// Orders before positions: a fill between the two reads then shows in
    /// the positions, never in the orders alone.
    async fn snapshot(&self) -> Result<Snapshot, WriteError> {
        let orders = self.list(ORDERS_PATH).await?;
        let positions = self.list(POSITIONS_PATH).await?;
        flatten::snapshot(&orders, &positions, &self.names)
    }

    /// Where the order `id` is.
    async fn place_of(&self, id: &str) -> Result<Place, WriteError> {
        let row = match self.list(ORDERS_PATH).await {
            Err(error) if error.refused() => return Err(error),
            Err(_) => None,
            Ok(book) => flatten::find(&book, id).and_then(|row| flatten::standing(row).ok()),
        };
        // A plain cancel does no harm where it is the wrong one, so it goes
        // even when the book does not tell.
        row.map(|standing| standing.place)
            .or_else(|| Place::of_id(id))
            .ok_or(WriteError::OrderUnconfirmed)
    }
}

impl<R: InstrumentResolver> Broker for IndMoneyAdapter<R> {
    fn id(&self) -> BrokerId {
        BrokerId::IndMoney
    }

    fn supports_algo_tag(&self) -> bool {
        // INDmoney's `algo_id` is for algos registered with the exchange,
        // which FlintTrade does not register.
        false
    }

    fn read_only(&self) -> bool {
        self.read_only
    }

    async fn place(&self, order: GatedPlace, _tag: &str) -> Result<PlaceAck, WriteError> {
        let fields = order.fields();
        let key = self
            .names
            .instrument_key(&fields.symbol, &fields.exchange)
            .ok_or(WriteError::InstrumentUnresolved)?;
        let most = match Exchange::from_code(&fields.exchange) {
            Ok(Exchange::Nse | Exchange::Bse) => Some(MOST_SHARES),
            _ => self.names.most_per_order(&key),
        };
        let pieces = orders::place(fields, &key, most)?;
        one_by_one(pieces, async |piece| self.send(piece).await).await
    }

    async fn modify(&self, order: GatedModify) -> Result<(), WriteError> {
        // Refused for its own faults before anything is read.
        let change = Change::read(order.changes())?;
        self.may_write()?;
        let book = match self.list(ORDERS_PATH).await {
            Err(error) if error.refused() => return Err(error),
            read => read.map_err(|_| WriteError::OrderUnconfirmed)?,
        };
        let id = order.order_id();
        let row = flatten::find(&book, id).ok_or(WriteError::OrderUnconfirmed)?;
        let request = change.request(id, &flatten::standing(row)?)?;
        let answer = self.wire.write(request.path, &request.body).await;
        orders::done(&answer.map_err(unsent)?)
    }

    async fn cancel(&self, order: GatedCancel) -> Result<(), WriteError> {
        self.may_write()?;
        let id = order.order_id();
        let named = match order.extras().get("variety") {
            Some(GateValue::Text(code)) => Place::from_code(code),
            _ => None,
        };
        let place = match named {
            Some(place) => place,
            None => self.place_of(id).await?,
        };
        let request = json!({"order_id": id, "segment": place.segment});
        let answer = self.wire.write(place.cancel_path(), &request).await;
        orders::done(&answer.map_err(unsent)?)
    }

    async fn execute(&self, order: GatedWrite) -> Result<WriteSummary, WriteError> {
        match order.verb() {
            "place_reducing_order" => self.exit(&Exit::read(order.fields())?).await,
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
            .names
            .instrument_key(symbol, exchange)
            .ok_or(WriteError::InstrumentUnresolved)?;
        let product = if product.is_empty() {
            "MIS".to_owned()
        } else {
            product.to_uppercase()
        };
        self.held(&key, &product).await.map(|(net, _)| net)
    }

    async fn exiting_units(
        &self,
        symbol: &str,
        exchange: &str,
        product: &str,
        side: Side,
    ) -> Result<i64, WriteError> {
        let key = self
            .names
            .instrument_key(symbol, exchange)
            .ok_or(WriteError::InstrumentUnresolved)?;
        let product = if product.is_empty() { "MIS" } else { product };
        flatten::waiting_units(&self.list(ORDERS_PATH).await?, &key, product, side)
    }

    async fn order_status(&self, order_id: &str) -> Result<OrderStatus, WriteError> {
        if !is_canonical_order_id(order_id) {
            return Err(WriteError::BadOrderId);
        }
        let book = self.list(ORDERS_PATH).await?;
        flatten::status(flatten::find(&book, order_id).ok_or(WriteError::ReadInvalid)?)
    }
}
