//! Dhan's side of the write trait.

use flinttrade_core::brokers::{Broker as BrokerId, OrderStatus};
use flinttrade_core::codes::Side;
use flinttrade_core::safety::emergency::{EmergencyPlan, EmergencyPolicy};
use flinttrade_core::safety::gate::Value as GateValue;
use reqwest::Method;
use rust_decimal::Decimal;
use serde_json::Value;

use super::account::{ORDERS_PATH, POSITIONS_PATH};
use super::client::{DhanWire, Failed};
use super::orders::{Change, Family};
use super::{flatten, orders};
use crate::broker::{Broker, InstrumentResolver, PlaceAck, WriteSummary};
use crate::emergency::Protections;
use crate::error::WriteError;
use crate::flatten::{Snapshot, cancels_an_exit};
use crate::gated::{GatedCancel, GatedModify, GatedPlace, GatedWrite, is_canonical_order_id};
use crate::kept::{CANCEL_VARIETY, KeptExit, entry_of};
use crate::request::Exit;
use crate::split::one_by_one;
use crate::transport::encode;

pub(super) const SUPER_PATH: &str = "/v2/super/orders";
pub(super) const FOREVER_PATH: &str = "/v2/forever/orders";
const ALERTS_PATH: &str = "/v2/alerts/orders";

/// The Dhan adapter. It sends a write once and never again.
#[derive(Debug)]
pub struct DhanAdapter<R> {
    wire: DhanWire,
    names: R,
    read_only: bool,
}

fn read_error(failed: Failed) -> WriteError {
    orders::write_error(failed, WriteError::ReadInvalid)
}

fn unsent(failed: Failed) -> WriteError {
    orders::write_error(failed, WriteError::AckInvalid)
}

impl<R: InstrumentResolver> DhanAdapter<R> {
    /// An adapter sending through `wire`, a session's calls
    /// ([`DhanAccount::wire`](super::DhanAccount::wire)). `names` gives
    /// Dhan's names, `NSE_FNO|43210`.
    pub const fn new(wire: DhanWire, names: R, read_only: bool) -> Self {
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

    async fn holdings(&self) -> Result<Vec<Value>, WriteError> {
        self.wire.holdings().await.map_err(read_error)
    }

    /// Places one order in the book at `path`.
    async fn send(&self, path: &str, order: Value) -> Result<String, WriteError> {
        self.may_write()?;
        let answer = self.wire.call(Method::POST, path, Some(&order));
        let answer = answer.await.map_err(unsent)?;
        let id = match answer.get("orderId") {
            Some(Value::String(id)) => id.clone(),
            Some(Value::Number(id)) => id.to_string(),
            _ => return Err(WriteError::AckInvalid),
        };
        if is_canonical_order_id(&id) {
            Ok(id)
        } else {
            Err(WriteError::AckInvalid)
        }
    }

    /// The units open in one instrument and product, and whether they are a
    /// position to close.
    async fn held(&self, key: &str, product: &str) -> Result<(i64, bool), WriteError> {
        let positions = self.list(POSITIONS_PATH).await?;
        let holdings = if product == "MTF" {
            Some(self.holdings().await?)
        } else {
            None
        };
        flatten::held_in(&positions, holdings.as_deref(), &self.names, key, product)
    }

    /// One emergency exit, after a last look at the position: the account
    /// may have been closed by hand since the plan was made.
    async fn exit(&self, exit: &Exit) -> Result<WriteSummary, WriteError> {
        // Refused for its own faults before anything is read.
        let request = orders::exit(&self.wire.user_id, exit)?;
        self.may_write()?;
        let held = self.held(&exit.key, &exit.product).await;
        let (net, open) = held.map_err(|_| WriteError::PositionUnconfirmed)?;
        if !open || (net < 0) != (exit.side == Side::Buy) || net.unsigned_abs() < exit.quantity {
            return Err(WriteError::PositionUnconfirmed);
        }
        Ok(WriteSummary {
            order_ids: vec![self.send(ORDERS_PATH, request).await?],
            total: 1,
            success: 1,
            errors: Vec::new(),
        })
    }

    /// Orders before positions: a fill between the two reads then shows in
    /// the positions, never in the orders alone.
    async fn snapshot(&self) -> Result<Snapshot, WriteError> {
        let answers = flatten::Answers {
            // The exits of a super order would sell what an exit has sold
            // already, so nothing is closed until they are read.
            supers: self.list(SUPER_PATH).await?,
            forever: self.list(FOREVER_PATH).await.ok(),
            alerts: self.list(ALERTS_PATH).await.ok(),
            orders: self.list(ORDERS_PATH).await?,
            positions: self.list(POSITIONS_PATH).await?,
            holdings: self.holdings().await.ok(),
        };
        flatten::snapshot(&answers, &self.names)
    }
}

impl<R: InstrumentResolver> Broker for DhanAdapter<R> {
    fn id(&self) -> BrokerId {
        BrokerId::Dhan
    }

    fn supports_algo_tag(&self) -> bool {
        // An order has no place for one.
        false
    }

    fn read_only(&self) -> bool {
        self.read_only
    }

    async fn place(&self, order: GatedPlace, tag: &str) -> Result<PlaceAck, WriteError> {
        let fields = order.fields();
        let key = self
            .names
            .instrument_key(&fields.symbol, &fields.exchange)
            .ok_or(WriteError::InstrumentUnresolved)?;
        let most = self.names.most_per_order(&key);
        if orders::is_whole(fields) {
            let entry = orders::with_exits(&self.wire.user_id, fields, &key, most, tag)?;
            return Ok(PlaceAck {
                order_ids: vec![self.send(SUPER_PATH, entry).await?],
            });
        }
        let pieces = orders::place(&self.wire.user_id, fields, &key, most, tag)?;
        one_by_one(pieces, async |piece| self.send(ORDERS_PATH, piece).await).await
    }

    async fn place_kept(&self, order: GatedPlace, last: Decimal) -> Result<PlaceAck, WriteError> {
        let fields = order.fields();
        let exit = KeptExit::read(fields)?;
        let key = self
            .names
            .instrument_key(&fields.symbol, &fields.exchange)
            .ok_or(WriteError::InstrumentUnresolved)?;
        exit.may_go(last, self.names.most_per_order(&key))?;
        let request = orders::kept(&self.wire.user_id, &exit, &key)?;
        Ok(PlaceAck {
            order_ids: vec![self.send(FOREVER_PATH, request).await?],
        })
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
        let request = change.request(&self.wire.user_id, id, &flatten::stands(row)?)?;
        let path = format!("{ORDERS_PATH}/{}", encode(id));
        let done = self.wire.call(Method::PUT, &path, Some(&request)).await;
        done.map(|_| ()).map_err(unsent)
    }

    async fn cancel(&self, order: GatedCancel) -> Result<(), WriteError> {
        self.may_write()?;
        let mut id = order.order_id();
        let named = match order.extras().get("variety") {
            Some(GateValue::Text(family)) if family == CANCEL_VARIETY => {
                Some(entry_of(id).map_or(Family::Forever, |entry| {
                    id = entry;
                    Family::Super
                }))
            }
            Some(GateValue::Text(family)) => Family::from_code(family),
            _ => None,
        };
        let family = match named {
            Some(family) => family,
            // A plain cancel does no harm where it is the wrong one, so it
            // goes even when the super orders cannot be read.
            None => match self.list(SUPER_PATH).await {
                Err(error) if error.refused() => return Err(error),
                Ok(book) if flatten::find(&book, id).is_some() => Family::Super,
                _ => Family::Regular,
            },
        };
        let id = encode(id);
        let path = match family {
            Family::Regular => format!("{ORDERS_PATH}/{id}"),
            // Its target and stop go with the entry.
            Family::Super => format!("{SUPER_PATH}/{id}/ENTRY_LEG"),
            Family::Forever => format!("{FOREVER_PATH}/{id}"),
            Family::Alert => format!("{ALERTS_PATH}/{id}"),
        };
        let done = self.wire.call(Method::DELETE, &path, None).await;
        done.map(|_| ()).map_err(unsent)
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
