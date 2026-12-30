//! Zerodha's side of the write trait.

use std::future::Future;

use flinttrade_core::brokers::zerodha::from_zerodha_order_status;
use flinttrade_core::brokers::{Broker as BrokerId, OrderStatus};
use flinttrade_core::codes::Side;
use flinttrade_core::safety::emergency::{EmergencyPlan, EmergencyPolicy};
use flinttrade_core::safety::gate::Value as GateValue;
use kiteconnect::{Error, KiteConnect, Request};
use rust_decimal::Decimal;
use serde_json::Value;

use super::{flatten, orders};
use crate::broker::{Broker, InstrumentResolver, PlaceAck, WriteSummary};
use crate::emergency::Protections;
use crate::error::WriteError;
use crate::flatten::{Snapshot, cancels_an_exit};
use crate::gated::{GatedCancel, GatedModify, GatedPlace, GatedWrite};
use crate::kept::{CANCEL_VARIETY, KeptExit};
use crate::row::Row;

const ORDERS_PATH: &str = "/orders";
pub(super) const TRIGGERS_PATH: &str = "/gtt/triggers";
const POSITIONS_PATH: &str = "/portfolio/positions";
const HOLDINGS_PATH: &str = "/portfolio/holdings";

/// Sends a request to Kite and reads its `data`. The official SDK's client
/// is the real one; it sends a request once and follows no redirect.
pub trait KiteWire {
    /// Sends `request` once.
    fn send(&self, request: Request) -> impl Future<Output = Result<Value, Error>>;
}

impl KiteWire for KiteConnect {
    async fn send(&self, request: Request) -> Result<Value, Error> {
        self.call(request).raw().await
    }
}

/// The Zerodha adapter.
#[derive(Debug)]
pub struct ZerodhaAdapter<W, R> {
    wire: W,
    names: R,
    read_only: bool,
}

impl<W: KiteWire, R: InstrumentResolver> ZerodhaAdapter<W, R> {
    /// An adapter sending through `wire`, which carries the session
    /// ([`ZerodhaAccount::wire`](super::ZerodhaAccount::wire)). `names` gives
    /// Kite's names, such as `NFO:NIFTY26DECFUT`.
    pub const fn new(wire: W, names: R, read_only: bool) -> Self {
        Self {
            wire,
            names,
            read_only,
        }
    }

    async fn read(&self, path: &str) -> Result<Value, WriteError> {
        self.wire
            .send(Request::get(path))
            .await
            .map_err(|error| orders::write_error(&error, WriteError::ReadInvalid))
    }

    async fn write(&self, request: Request) -> Result<Value, WriteError> {
        if self.read_only {
            return Err(WriteError::ReadOnlySession);
        }
        self.wire
            .send(request)
            .await
            .map_err(|error| orders::write_error(&error, WriteError::AckInvalid))
    }

    /// The order as the day's book shows it.
    async fn in_book(&self, order_id: &str) -> Result<Value, WriteError> {
        let book = self.read(ORDERS_PATH).await?;
        let rows = book.as_array().ok_or(WriteError::ReadInvalid)?;
        rows.iter()
            .find(|row| row.get("order_id").and_then(Value::as_str) == Some(order_id))
            .cloned()
            .ok_or(WriteError::ReadInvalid)
    }

    /// The variety and the parent of an order that is to change. The person
    /// is told to sign in again when that is why it could not be read.
    async fn variety(&self, order_id: &str) -> Result<(String, Option<String>), WriteError> {
        let row = match self.in_book(order_id).await {
            Err(error) if error.refused() => return Err(error),
            read => read.map_err(|_| WriteError::OrderUnconfirmed)?,
        };
        let row = Row::new(row.as_object().ok_or(WriteError::OrderUnconfirmed)?);
        let variety = row.maybe("variety").ok_or(WriteError::OrderUnconfirmed)?;
        Ok((variety, row.maybe("parent_order_id")))
    }

    /// The units open in one instrument and product, and whether they are a
    /// position to close.
    async fn held(&self, key: &str, product: &str) -> Result<(i64, bool), WriteError> {
        let positions = self.read(POSITIONS_PATH).await?;
        let holdings = if product == "MTF" {
            Some(self.read(HOLDINGS_PATH).await?)
        } else {
            None
        };
        flatten::held_in(&positions, holdings.as_ref(), &self.names, key, product)
    }

    /// One emergency exit, after a last look at the position: the account
    /// may have been closed by hand since the plan was made.
    async fn exit(&self, exit: &orders::Exit) -> Result<WriteSummary, WriteError> {
        let request = exit.request()?;
        let held = self.held(&exit.key, &exit.product).await;
        let (net, open) = held.map_err(|_| WriteError::PositionUnconfirmed)?;
        if !open || (net < 0) != exit.buys || net.unsigned_abs() < exit.quantity {
            return Err(WriteError::PositionUnconfirmed);
        }
        orders::placed(&self.write(request).await?)
    }

    /// Orders before positions: a fill between the two reads then shows in
    /// the positions, never in the orders alone.
    async fn snapshot(&self) -> Result<Snapshot, WriteError> {
        let orders = self.read(ORDERS_PATH).await?;
        // Asked twice, as the triggers are best cancelled first. An account
        // whose triggers cannot be read is still closed.
        let mut triggers = self.read(TRIGGERS_PATH).await.ok();
        if triggers.is_none() {
            triggers = self.read(TRIGGERS_PATH).await.ok();
        }
        let positions = self.read(POSITIONS_PATH).await?;
        // An account whose margin-funded shares cannot be read still closes
        // the others.
        let holdings = self.read(HOLDINGS_PATH).await.ok();
        flatten::snapshot(
            &orders,
            triggers.as_ref(),
            &positions,
            holdings.as_ref(),
            &self.names,
        )
    }
}

impl<W: KiteWire, R: InstrumentResolver> Broker for ZerodhaAdapter<W, R> {
    fn id(&self) -> BrokerId {
        BrokerId::Zerodha
    }

    fn supports_algo_tag(&self) -> bool {
        // Kite's `algo_id` is for algos registered with the exchange, which
        // FlintTrade does not register.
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
        let request = orders::place_request(fields, key.trim(), tag)?;
        let placed = orders::placed(&self.write(request).await?)?;
        if placed.errors.is_empty() {
            Ok(PlaceAck {
                order_ids: placed.order_ids,
            })
        } else {
            // Some slices stand and some do not: only the book tells.
            Err(WriteError::AckInvalid)
        }
    }

    async fn place_kept(&self, order: GatedPlace, last: Decimal) -> Result<PlaceAck, WriteError> {
        let fields = order.fields();
        let exit = KeptExit::read(fields)?;
        let key = self
            .names
            .instrument_key(&fields.symbol, &fields.exchange)
            .ok_or(WriteError::InstrumentUnresolved)?;
        exit.may_go(last, self.names.most_per_order(key.trim()))?;
        let request = orders::kept_request(&exit, key.trim(), last)?;
        Ok(PlaceAck {
            order_ids: vec![orders::kept_id(&self.write(request).await?)?],
        })
    }

    async fn modify(&self, order: GatedModify) -> Result<(), WriteError> {
        // Refused for its own faults before anything is read.
        let _ = orders::modify_request(order.order_id(), "regular", order.changes())?;
        let (variety, _) = self.variety(order.order_id()).await?;
        let request = orders::modify_request(order.order_id(), &variety, order.changes())?;
        self.write(request).await.map(|_| ())
    }

    async fn cancel(&self, order: GatedCancel) -> Result<(), WriteError> {
        let (variety, parent) = match order.extras().get("variety") {
            Some(GateValue::Text(variety)) if variety == CANCEL_VARIETY => ("gtt".to_owned(), None),
            // A cover order's second leg may need its parent named.
            Some(GateValue::Text(variety)) if variety != "co" => (variety.clone(), None),
            _ => self.variety(order.order_id()).await?,
        };
        let request = orders::cancel_request(order.order_id(), &variety, parent.as_deref())?;
        self.write(request).await.map(|_| ())
    }

    async fn execute(&self, order: GatedWrite) -> Result<WriteSummary, WriteError> {
        match order.verb() {
            "place_reducing_order" => self.exit(&orders::Exit::read(order.fields())?).await,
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
        self.held(key.trim(), &product).await.map(|(net, _)| net)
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
        let orders = self.read(ORDERS_PATH).await?;
        flatten::waiting_units(&orders, key.trim(), product, side)
    }

    async fn order_status(&self, order_id: &str) -> Result<OrderStatus, WriteError> {
        if !crate::gated::is_canonical_order_id(order_id) {
            return Err(WriteError::BadOrderId);
        }
        let row = self.in_book(order_id).await?;
        let read = || {
            let row = Row::new(row.as_object().ok_or("row")?);
            let (quantity, filled) = (row.or_zero("quantity")?, row.or_zero("filled_quantity")?);
            from_zerodha_order_status(&row.text("status")?, quantity, filled).map_err(|_| "status")
        };
        read().map_err(|_| WriteError::ReadInvalid)
    }
}
