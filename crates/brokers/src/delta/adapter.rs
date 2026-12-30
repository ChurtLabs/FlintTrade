//! Delta's side of the write trait.

use std::collections::BTreeMap;

use flinttrade_core::brokers::delta::{to_delta_exchange, to_delta_symbol};
use flinttrade_core::brokers::{Broker as BrokerId, OrderStatus};
use flinttrade_core::codes::{Exchange, Product, Side};
use flinttrade_core::safety::emergency::{EmergencyPlan, EmergencyPolicy};
use flinttrade_core::safety::gate::Value as GateValue;
use reqwest::Method;
use serde_json::{Value, json};
use time::Duration;

use super::account::{FILLS_PATH, ORDERS_PATH, POSITIONS_PATH};
use super::client::{DeltaWire, Failed, result, rows};
use super::orders::{Change, Exit};
use super::{flatten, orders};
use crate::broker::{Broker, PlaceAck, WriteSummary};
use crate::emergency::Protections;
use crate::error::WriteError;
use crate::flatten::{Snapshot, cancels_an_exit};
use crate::gated::{GatedCancel, GatedModify, GatedPlace, GatedWrite};

/// One contract's position, as it is now.
const POSITION_PATH: &str = "/v2/positions";
const PRODUCTS_PATH: &str = "/v2/products";
const BY_TAG_PATH: &str = "/v2/orders/client_order_id";
/// The list of every position may be ten seconds behind, so contracts traded
/// this lately are looked at too.
const LATELY: Duration = Duration::minutes(1);

/// The Delta Exchange adapter. It sends a write once and never again.
///
/// Delta's name for a contract is FlintTrade's, so it needs no names.
#[derive(Debug)]
pub struct DeltaAdapter {
    wire: DeltaWire,
    read_only: bool,
}

fn read_error(failed: Failed) -> WriteError {
    orders::write_error(failed, WriteError::ReadInvalid)
}

fn unsent(failed: Failed) -> WriteError {
    orders::write_error(failed, WriteError::AckInvalid)
}

/// The number of the order an answer to a write is about.
fn order_number(answer: &Value) -> Result<u64, WriteError> {
    let id = answer.get("result").and_then(|order| order.get("id"));
    id.and_then(Value::as_u64)
        .filter(|id| *id > 0)
        .ok_or(WriteError::AckInvalid)
}

impl DeltaAdapter {
    /// An adapter sending through `wire`, a session's calls
    /// ([`DeltaAccount::wire`](super::DeltaAccount::wire)).
    #[must_use]
    pub const fn new(wire: DeltaWire, read_only: bool) -> Self {
        Self { wire, read_only }
    }

    const fn may_write(&self) -> Result<(), WriteError> {
        if self.read_only {
            Err(WriteError::ReadOnlySession)
        } else {
            Ok(())
        }
    }

    /// Places one order.
    async fn send(&self, order: &Value) -> Result<String, WriteError> {
        self.may_write()?;
        let answer = self.wire.write(Method::POST, ORDERS_PATH, order).await;
        order_number(&answer.map_err(unsent)?).map(|id| id.to_string())
    }

    /// Changes or cancels order `id`.
    async fn amend(&self, method: Method, id: u64, body: &Value) -> Result<(), WriteError> {
        let answer = self.wire.write(method, ORDERS_PATH, body).await;
        if order_number(&answer.map_err(unsent)?)? == id {
            Ok(())
        } else {
            Err(WriteError::AckInvalid)
        }
    }

    async fn order(&self, id: u64) -> Result<Value, WriteError> {
        let order = self.wire.one(ORDERS_PATH, &id.to_string()).await;
        order.map_err(read_error)
    }

    /// The contracts open in one contract now; `None` when Delta names no
    /// position.
    async fn open_now(&self, product_id: &str) -> Result<Option<i64>, WriteError> {
        let asked = [("product_id", product_id.to_owned())];
        let answer = self.wire.read(POSITION_PATH, &asked).await;
        let answer = answer.map_err(read_error)?;
        flatten::size(result(&answer).map_err(read_error)?)
    }

    /// Delta's number for a contract; `None` when nothing can be held in it.
    async fn contract(
        &self,
        symbol: &str,
        exchange: &str,
        product: &str,
    ) -> Result<Option<String>, WriteError> {
        let exchange =
            Exchange::from_code(exchange).map_err(|_| WriteError::UnsupportedExchange)?;
        to_delta_exchange(exchange).map_err(|_| WriteError::UnsupportedExchange)?;
        let symbol = to_delta_symbol(symbol).map_err(|_| WriteError::InstrumentUnresolved)?;
        if !product.eq_ignore_ascii_case(Product::Nrml.code()) || !flatten::is_contract(symbol) {
            return Ok(None);
        }
        let listed = self.wire.one(PRODUCTS_PATH, symbol).await;
        let listed = listed.map_err(read_error)?;
        let number = listed.get("id").and_then(Value::as_u64);
        number
            .map(|number| Some(number.to_string()))
            .ok_or(WriteError::ReadInvalid)
    }

    /// One emergency exit, after a last look at the position: the account
    /// may have been closed by hand since the plan was made.
    async fn exit(&self, exit: &Exit) -> Result<WriteSummary, WriteError> {
        self.may_write()?;
        let held = self.open_now(&exit.product_id).await;
        let net = held
            .map_err(|_| WriteError::PositionUnconfirmed)?
            .unwrap_or(0);
        if net == 0 || (net < 0) != exit.buys || net.unsigned_abs() < exit.size {
            return Err(WriteError::PositionUnconfirmed);
        }
        Ok(WriteSummary {
            order_ids: vec![self.send(&exit.request()).await?],
            total: 1,
            success: 1,
            errors: Vec::new(),
        })
    }

    /// Adds the exits already sent that are not among the working `orders`.
    /// One Delta does not know stays out.
    async fn add_exits(
        &self,
        orders: &mut Vec<Value>,
        protected: &Protections,
    ) -> Result<(), WriteError> {
        for (tag, asked) in protected.exits.iter().filter(|(_, asked)| !asked.refused) {
            let by_id = asked.order_ids.iter().map(|id| (ORDERS_PATH, id));
            let by_tag = asked.unanswered().then_some((BY_TAG_PATH, tag));
            for (path, name) in by_id.chain(by_tag) {
                match self.wire.one(path, name).await {
                    Ok(order) => {
                        // Asked later than the list, so it is the later word.
                        orders.retain(|row| row.get("id") != order.get("id"));
                        orders.push(order);
                    }
                    // Its answer for an order it does not know is not
                    // documented beyond the status.
                    Err(Failed::Refused { status, code, .. })
                        if status == 404 || code.contains("not_found") => {}
                    Err(failed) => return Err(read_error(failed)),
                }
            }
        }
        Ok(())
    }

    /// Orders before positions: a fill between the reads then shows in the
    /// positions, never in the orders alone.
    async fn working(&self) -> Result<Vec<Value>, WriteError> {
        let working = ("states", "open,pending".to_owned());
        let working = self.wire.pages(ORDERS_PATH, &[working]).await;
        working.map_err(read_error)
    }

    async fn snapshot(&self, protected: &Protections) -> Result<Snapshot, WriteError> {
        let mut orders = self.working().await?;
        self.add_exits(&mut orders, protected).await?;
        let lately = ("start_time", self.wire.micros(LATELY));
        let traded = self.wire.pages(FILLS_PATH, &[lately]).await;
        let mut open: BTreeMap<u64, (String, i64)> = BTreeMap::new();
        for fill in &traded.map_err(read_error)? {
            let (product_id, symbol) = flatten::contract_of(fill)?;
            if flatten::is_contract(&symbol) {
                open.insert(product_id, (symbol, 0));
            }
        }
        let listed = self.wire.read(POSITIONS_PATH, &[]).await;
        for position in rows(&listed.map_err(read_error)?).map_err(read_error)? {
            let (product_id, symbol) = flatten::contract_of(position)?;
            let size = flatten::size(position)?.ok_or(WriteError::ReadInvalid)?;
            open.insert(product_id, (symbol, size));
        }
        for (product_id, (_, size)) in &mut open {
            // Delta may name no position where none is left, and its list is
            // then the only word on it. An exit can only close either way.
            if let Some(now) = self.open_now(&product_id.to_string()).await? {
                *size = now;
            }
        }
        flatten::snapshot(&flatten::Answers { orders, open })
    }
}

impl Broker for DeltaAdapter {
    fn id(&self) -> BrokerId {
        BrokerId::Delta
    }

    fn supports_algo_tag(&self) -> bool {
        // The tag is for orders on India's exchanges.
        false
    }

    fn read_only(&self) -> bool {
        self.read_only
    }

    async fn place(&self, order: GatedPlace, tag: &str) -> Result<PlaceAck, WriteError> {
        let order = orders::place(order.fields(), tag)?;
        Ok(PlaceAck {
            order_ids: vec![self.send(&order).await?],
        })
    }

    async fn modify(&self, order: GatedModify) -> Result<(), WriteError> {
        // Refused for its own faults before anything is read.
        let id = orders::number(order.order_id())?;
        let change = Change::read(order.changes())?;
        self.may_write()?;
        let current = match self.order(id).await {
            Err(error) if error.refused() => return Err(error),
            read => read.map_err(|_| WriteError::OrderUnconfirmed)?,
        };
        let body = change.request(id, &flatten::changed(&current)?)?;
        self.amend(Method::PUT, id, &body).await
    }

    async fn cancel(&self, order: GatedCancel) -> Result<(), WriteError> {
        let id = orders::number(order.order_id())?;
        self.may_write()?;
        let named = match order.extras().get("variety") {
            // Ours, from the emergency plan.
            Some(GateValue::Text(product_id)) => product_id.parse::<u64>().ok(),
            _ => None,
        };
        let product_id = match named {
            Some(product_id) => Some(product_id),
            // The order's number is enough by Delta's documents, so a cancel
            // goes even when the order cannot be read.
            None => match self.order(id).await {
                Err(error) if error.refused() => return Err(error),
                read => read
                    .ok()
                    .and_then(|order| flatten::contract_of(&order).ok())
                    .map(|(product_id, _)| product_id),
            },
        };
        let mut body = json!({ "id": id });
        if let Some(product_id) = product_id {
            body["product_id"] = json!(product_id);
        }
        self.amend(Method::DELETE, id, &body).await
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
        let plan = self.snapshot(protected).await?.plan(policy, protected)?;
        // An exit that no longer fits its position may only have filled
        // between the two reads: look again before it is cancelled.
        if cancels_an_exit(&plan) {
            let again = self.snapshot(protected).await?;
            return again.plan(policy, protected).map(Some);
        }
        Ok(Some(plan))
    }

    async fn net_position(
        &self,
        symbol: &str,
        exchange: &str,
        product: &str,
    ) -> Result<i64, WriteError> {
        let Some(number) = self.contract(symbol, exchange, product).await? else {
            return Ok(0);
        };
        let open = self.open_now(&number).await?;
        open.ok_or(WriteError::ReadInvalid)
    }

    async fn exiting_units(
        &self,
        symbol: &str,
        exchange: &str,
        product: &str,
        side: Side,
    ) -> Result<i64, WriteError> {
        let Some(number) = self.contract(symbol, exchange, product).await? else {
            return Ok(0);
        };
        flatten::waiting_units(&self.working().await?, &number, product, side)
    }

    async fn order_status(&self, order_id: &str) -> Result<OrderStatus, WriteError> {
        let id = orders::number(order_id)?;
        flatten::status(&self.order(id).await?)
    }
}
