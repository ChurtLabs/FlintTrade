//! Groww's side of the write trait.

use std::sync::{Mutex, PoisonError};

use flinttrade_core::brokers::{Broker as BrokerId, OrderStatus};
use flinttrade_core::codes::Side;
use flinttrade_core::safety::emergency::{EmergencyPlan, EmergencyPolicy};
use flinttrade_core::safety::gate::Value as GateValue;
use serde_json::{Value, json};
use time::Date;

use super::client::{Failed, GrowwWire, SEGMENTS};
use super::orders::Change;
use super::smart::{self, Older};
use super::{flatten, orders};
use crate::broker::{Broker, InstrumentResolver, PlaceAck, WriteSummary};
use crate::emergency::Protections;
use crate::error::WriteError;
use crate::flatten::{Snapshot, cancels_an_exit};
use crate::gated::{GatedCancel, GatedModify, GatedPlace, GatedWrite, is_canonical_order_id};
use crate::request::Exit;
use crate::split::one_by_one;
use crate::transport::encode;

const PLACE_PATH: &str = "/v1/order/create";
const MODIFY_PATH: &str = "/v1/order/modify";
const CANCEL_PATH: &str = "/v1/order/cancel";
const TRIGGERS_PATH: &str = "/v1/order-advance/list";
const CANCEL_TRIGGER_PATH: &str = "/v1/order-advance/cancel";
/// The most triggers Groww gives at once.
const TRIGGERS_A_PAGE: usize = 50;

/// The Groww adapter. It sends a write once and never again.
#[derive(Debug)]
pub struct GrowwAdapter<R> {
    wire: GrowwWire,
    names: R,
    today: Date,
    read_only: bool,
    older: Mutex<Older>,
}

fn read_error(failed: Failed) -> WriteError {
    orders::write_error(failed, WriteError::ReadInvalid)
}

fn unsent(failed: Failed) -> WriteError {
    orders::write_error(failed, WriteError::AckInvalid)
}

impl<R: InstrumentResolver> GrowwAdapter<R> {
    /// An adapter sending through `wire`, a session's calls
    /// ([`GrowwAccount::wire`](super::GrowwAccount::wire)). `names` gives
    /// Groww's names, `NSE_FNO|NIFTY29DEC2626000CE`; `today` is the day in
    /// India.
    pub fn new(wire: GrowwWire, names: R, today: Date, read_only: bool) -> Self {
        Self {
            wire,
            names,
            today,
            read_only,
            older: Mutex::new(Older::new(today)),
        }
    }

    const fn may_write(&self) -> Result<(), WriteError> {
        if self.read_only {
            Err(WriteError::ReadOnlySession)
        } else {
            Ok(())
        }
    }

    async fn positions(&self) -> Result<Vec<Value>, WriteError> {
        let mut rows = Vec::new();
        for segment in SEGMENTS {
            rows.extend(self.wire.positions(segment).await.map_err(read_error)?);
        }
        Ok(rows)
    }

    async fn orders(&self) -> Result<Vec<Value>, WriteError> {
        let mut rows = Vec::new();
        for segment in SEGMENTS {
            rows.extend(self.wire.orders(segment).await.map_err(read_error)?);
        }
        Ok(rows)
    }

    /// The segments `order_id` may be in: the one whose book shows it, or
    /// every one whose book could not be read.
    async fn segments_of(&self, order_id: &str) -> Result<Vec<&'static str>, WriteError> {
        let mut unread = Vec::new();
        for segment in SEGMENTS {
            match self.wire.orders(segment).await.map_err(read_error) {
                Ok(book) if flatten::find(&book, order_id).is_some() => return Ok(vec![segment]),
                Ok(_) => {}
                Err(error) if error.refused() => return Err(error),
                Err(_) => unread.push(segment),
            }
        }
        Ok(unread)
    }

    /// Places one order.
    async fn send(&self, order: Value) -> Result<String, WriteError> {
        self.may_write()?;
        let answer = self.wire.call(PLACE_PATH, &[], Some(&order)).await;
        let answer = answer.map_err(unsent)?;
        answer
            .get("groww_order_id")
            .and_then(Value::as_str)
            .filter(|id| is_canonical_order_id(id))
            .map(ToOwned::to_owned)
            .ok_or(WriteError::AckInvalid)
    }

    async fn cancel_in(&self, segment: &str, id: &str) -> Result<(), WriteError> {
        let order = json!({"segment": segment, "groww_order_id": id});
        let done = self.wire.call(CANCEL_PATH, &[], Some(&order)).await;
        done.map(|_| ()).map_err(unsent)
    }

    /// The units open in one instrument and product, and whether they are a
    /// position to close.
    async fn held(&self, key: &str, product: &str) -> Result<(i64, bool), WriteError> {
        flatten::held_in(&self.positions().await?, &self.names, key, product)
    }

    /// One emergency exit, after a last look at the position: the account
    /// may have been closed by hand since the plan was made.
    async fn exit(&self, exit: &Exit) -> Result<WriteSummary, WriteError> {
        // Refused for its own faults before anything is read.
        let request = orders::exit(exit)?;
        self.may_write()?;
        let held = self.held(&exit.key, &exit.product).await;
        let (net, open) = held.map_err(|_| WriteError::PositionUnconfirmed)?;
        let buys = exit.side == Side::Buy;
        if !open || (net < 0) != buys || net.unsigned_abs() < exit.quantity {
            return Err(WriteError::PositionUnconfirmed);
        }
        Ok(WriteSummary {
            order_ids: vec![self.send(request).await?],
            total: 1,
            success: 1,
            errors: Vec::new(),
        })
    }

    /// The triggers that rest, by id and book, and whether every one was
    /// read.
    async fn triggers(&self) -> (Vec<(String, &'static str)>, bool) {
        let mut older = self
            .older
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let (mut resting, mut read_all) = (Vec::new(), true);
        for month in older.next(self.today) {
            let names = ("orders", "smart_order_id");
            let (segment, size) = (month.segment, TRIGGERS_A_PAGE);
            let read = self
                .wire
                .pages(TRIGGERS_PATH, names, segment, size, &month.query())
                .await;
            // The rest is closed all the same, and the account never reads
            // quiet.
            let Some(ids) = read.ok().and_then(|rows| flatten::resting(&rows).ok()) else {
                read_all = false;
                continue;
            };
            older.read(month, !ids.is_empty(), self.today);
            resting.extend(ids.into_iter().map(|id| (id, month.code)));
        }
        read_all &= older.done();
        *self.older.lock().unwrap_or_else(PoisonError::into_inner) = older;
        (resting, read_all)
    }

    /// Triggers before orders and orders before positions: one that fires or
    /// fills between two reads then shows in the later one.
    async fn snapshot(&self) -> Result<Snapshot, WriteError> {
        let (triggers, read_whole) = self.triggers().await;
        let answers = flatten::Answers {
            triggers,
            read_whole,
            orders: self.orders().await?,
            positions: self.positions().await?,
        };
        flatten::snapshot(answers, &self.names)
    }
}

impl<R: InstrumentResolver> Broker for GrowwAdapter<R> {
    fn id(&self) -> BrokerId {
        BrokerId::Groww
    }

    fn supports_algo_tag(&self) -> bool {
        // An order has no place for one.
        false
    }

    fn read_only(&self) -> bool {
        self.read_only
    }

    async fn place(&self, order: GatedPlace, _: &str) -> Result<PlaceAck, WriteError> {
        let fields = order.fields();
        let key = self
            .names
            .instrument_key(&fields.symbol, &fields.exchange)
            .ok_or(WriteError::InstrumentUnresolved)?;
        let most = self.names.most_per_order(&key);
        let pieces = orders::place(fields, order.gate_id(), &key, most)?;
        one_by_one(pieces, async |piece| self.send(piece).await).await
    }

    async fn modify(&self, order: GatedModify) -> Result<(), WriteError> {
        // Refused for its own faults before anything is read.
        let change = Change::read(order.changes())?;
        self.may_write()?;
        let id = order.order_id();
        let segments = self.segments_of(id).await?;
        let [segment] = segments.as_slice() else {
            return Err(WriteError::OrderUnconfirmed);
        };
        let request = change.request(id, segment);
        let done = self.wire.call(MODIFY_PATH, &[], Some(&request)).await;
        done.map(|_| ()).map_err(unsent)
    }

    async fn cancel(&self, order: GatedCancel) -> Result<(), WriteError> {
        self.may_write()?;
        let id = order.order_id();
        let named = match order.extras().get("variety") {
            Some(GateValue::Text(book)) => book.as_str(),
            _ => "",
        };
        if let Some(book) = smart::book(named) {
            let path = format!("{CANCEL_TRIGGER_PATH}/{book}/{}", encode(id));
            let done = self.wire.call(&path, &[], Some(&Value::Null)).await;
            return done.map(|_| ()).map_err(unsent);
        }
        let segments = match SEGMENTS.into_iter().find(|segment| *segment == named) {
            Some(segment) => vec![segment],
            None => self.segments_of(id).await?,
        };
        // Where the books cannot be read each segment is tried: a cancel
        // does no harm where it is the wrong one.
        let mut failed = WriteError::OrderUnconfirmed;
        for segment in segments {
            match self.cancel_in(segment, id).await {
                Ok(()) => return Ok(()),
                // What may have worked is told before what did not.
                Err(error) if failed.refused() || failed.sent_nothing() => failed = error,
                Err(_) => {}
            }
        }
        Err(failed)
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
        flatten::waiting_units(&self.orders().await?, &key, product, side)
    }

    async fn order_status(&self, order_id: &str) -> Result<OrderStatus, WriteError> {
        if !is_canonical_order_id(order_id) {
            return Err(WriteError::BadOrderId);
        }
        let book = self.orders().await?;
        flatten::status(flatten::find(&book, order_id).ok_or(WriteError::ReadInvalid)?)
    }
}
