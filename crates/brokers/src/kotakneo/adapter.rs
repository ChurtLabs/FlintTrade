//! Kotak Neo's side of the write trait.

use flinttrade_core::brokers::{Broker as BrokerId, OrderStatus};
use flinttrade_core::codes::Side;
use flinttrade_core::safety::emergency::{EmergencyPlan, EmergencyPolicy};
use flinttrade_core::safety::gate::Value as GateValue;
use serde_json::{Value, json};

use super::account::{ORDERS_PATH, POSITIONS_PATH};
use super::client::{Failed, KotakNeoWire};
use super::orders::Change;
use super::{flatten, orders};
use crate::broker::{Broker, InstrumentResolver, PlaceAck, WriteSummary};
use crate::emergency::Protections;
use crate::error::WriteError;
use crate::flatten::{Position, Snapshot, cancels_an_exit};
use crate::gated::{GatedCancel, GatedModify, GatedPlace, GatedWrite, is_canonical_order_id};
use crate::request::Exit;
use crate::split::one_by_one;

const PLACE_PATH: &str = "/quick/order/rule/ms/place";
const MODIFY_PATH: &str = "/quick/order/vr/modify";
const CANCEL_PATH: &str = "/quick/order/cancel";

/// The Kotak Neo adapter. It sends a write once and never again.
#[derive(Debug)]
pub struct KotakNeoAdapter<R> {
    wire: KotakNeoWire,
    names: R,
    read_only: bool,
}

fn read_error(failed: Failed) -> WriteError {
    orders::write_error(failed, WriteError::ReadInvalid)
}

fn unsent(failed: Failed) -> WriteError {
    orders::write_error(failed, WriteError::AckInvalid)
}

impl<R: InstrumentResolver> KotakNeoAdapter<R> {
    /// An adapter sending through `wire`, a session's calls
    /// ([`KotakNeoAccount::wire`](super::KotakNeoAccount::wire)). `names`
    /// gives Kotak's names, `nse_fo|43919` and the trading symbol that goes
    /// with it.
    pub const fn new(wire: KotakNeoWire, names: R, read_only: bool) -> Self {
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
    async fn send(&self, order: Value) -> Result<String, WriteError> {
        self.may_write()?;
        let answer = self.wire.write(PLACE_PATH, &order).await;
        orders::placed(&answer.map_err(unsent)?)
    }

    async fn held(&self, key: &str, product: &str) -> Result<Option<Position>, WriteError> {
        let positions = self.list(POSITIONS_PATH).await?;
        flatten::held_in(&positions, &self.names, key, product)
    }

    /// One emergency exit, after a last look at the position: the account
    /// may have been closed by hand since the plan was made.
    async fn exit(&self, exit: &Exit) -> Result<WriteSummary, WriteError> {
        // Refused for its own faults before anything is read.
        orders::exit(exit, "")?;
        self.may_write()?;
        let held = self.held(&exit.key, &exit.product).await;
        let held = held
            .ok()
            .flatten()
            .filter(|held| {
                held.open()
                    && (held.net < 0) == (exit.side == Side::Buy)
                    && held.net.unsigned_abs() >= exit.quantity
            })
            .ok_or(WriteError::PositionUnconfirmed)?;
        let request = orders::exit(exit, &held.symbol)?;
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
}

impl<R: InstrumentResolver> Broker for KotakNeoAdapter<R> {
    fn id(&self) -> BrokerId {
        BrokerId::KotakNeo
    }

    fn supports_algo_tag(&self) -> bool {
        // Kotak's order has no field for an algo registered with the
        // exchange.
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
        let symbol = self
            .names
            .trading_symbol(&key)
            .ok_or(WriteError::InstrumentUnresolved)?;
        let most = self.names.most_per_order(&key);
        let pieces = orders::place(fields, &key, &symbol, most)?;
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
        let (key, standing) = flatten::standing(row)?;
        orders::traded(&key)?;
        let request = change.request(id, &standing)?;
        let answer = self.wire.write(MODIFY_PATH, &request).await;
        orders::done(&answer.map_err(unsent)?, id)
    }

    async fn cancel(&self, order: GatedCancel) -> Result<(), WriteError> {
        self.may_write()?;
        let id = order.order_id();
        let named = match order.extras().get("variety") {
            Some(GateValue::Text(variety)) => match variety.as_str() {
                "amo" => Some(true),
                "regular" => Some(false),
                _ => None,
            },
            _ => None,
        };
        let amo = match named {
            Some(amo) => amo,
            // A plain cancel does no harm where it is the wrong one, so it
            // goes even when the book cannot be read.
            None => match self.list(ORDERS_PATH).await {
                Err(error) if error.refused() => return Err(error),
                read => read.is_ok_and(|book| {
                    flatten::find(&book, id).is_some_and(flatten::waits_for_market)
                }),
            },
        };
        let request = json!({"am": orders::after_market(amo), "on": id});
        let answer = self.wire.write(CANCEL_PATH, &request).await;
        orders::done(&answer.map_err(unsent)?, id)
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
        let held = self.held(&key, &product).await?;
        Ok(held.map_or(0, |held| held.net))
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
