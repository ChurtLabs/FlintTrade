//! TradeSmart's side of the write trait.

use flinttrade_core::brokers::tradesmart::from_tradesmart_key;
use flinttrade_core::brokers::{Broker as BrokerId, OrderStatus};
use flinttrade_core::codes::{Exchange, Side};
use flinttrade_core::safety::emergency::{EmergencyPlan, EmergencyPolicy};
use flinttrade_core::safety::gate::Value as GateValue;
use rust_decimal::Decimal;
use serde_json::Value;
use tradesmart::{AsyncTradeSmart, Error, HoldingsOptions, PlaceOrderParams, Product};

use super::account::exchange_of;
use super::orders::{Change, Exit, KeptRequest, Variety};
use super::{flatten, orders, reads};
use crate::broker::{Broker, InstrumentResolver, PlaceAck, WriteSummary};
use crate::emergency::Protections;
use crate::error::WriteError;
use crate::flatten::{Snapshot, cancels_an_exit};
use crate::gated::{GatedCancel, GatedModify, GatedPlace, GatedWrite, is_canonical_order_id};
use crate::kept::{CANCEL_VARIETY, KeptExit};
use crate::split::one_by_one;

/// The TradeSmart adapter. The official SDK's client sends a write once and
/// never again.
#[derive(Debug)]
pub struct TradeSmartAdapter<R> {
    client: AsyncTradeSmart,
    names: R,
    read_only: bool,
}

/// The rows of a list answer, as TradeSmart sent them.
macro_rules! rows {
    ($answer:expr) => {
        $answer
            .map(|rows| rows.iter().map(|row| reads::value(row.raw())).collect())
            .map_err(|error| read_error(&error))
    };
}

fn read_error(error: &Error) -> WriteError {
    orders::write_error(error, WriteError::ReadInvalid)
}

fn unsent(error: &Error) -> WriteError {
    orders::write_error(error, WriteError::AckInvalid)
}

impl<R: InstrumentResolver> TradeSmartAdapter<R> {
    /// An adapter sending through `client`, which carries the session
    /// ([`TradeSmartAccount::wire`](super::TradeSmartAccount::wire)).
    /// `names` gives TradeSmart's names, `NFO|43210` and the trading symbol
    /// that goes with it.
    pub const fn new(client: AsyncTradeSmart, names: R, read_only: bool) -> Self {
        Self {
            client,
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

    async fn orders(&self) -> Result<Vec<Value>, WriteError> {
        rows!(self.client.orders().await)
    }

    async fn positions(&self) -> Result<Vec<Value>, WriteError> {
        rows!(self.client.positions().await)
    }

    async fn alerts(&self) -> Result<Vec<Value>, WriteError> {
        rows!(self.client.pending_gtts().await)
    }

    async fn funded(&self) -> Result<Vec<Value>, WriteError> {
        let mtf = HoldingsOptions::default().product(Product::Mtf);
        rows!(self.client.holdings(mtf).await)
    }

    /// Places one order.
    async fn send(&self, order: PlaceOrderParams) -> Result<String, WriteError> {
        self.may_write()?;
        let id = self.client.place_order(order).await;
        let id = id.map_err(|error| unsent(&error))?;
        if is_canonical_order_id(&id) {
            Ok(id)
        } else {
            Err(WriteError::AckInvalid)
        }
    }

    /// The units open in one instrument and product, and whether they are a
    /// position to close.
    async fn held(&self, key: &str, product: &str) -> Result<(i64, bool), WriteError> {
        let positions = self.positions().await?;
        let funded = if product == "MTF" {
            Some(self.funded().await?)
        } else {
            None
        };
        flatten::held_in(&positions, funded.as_deref(), &self.names, key, product)
    }

    /// The most units of one order of a contract: from the exchange's file,
    /// or as TradeSmart says when it is not in there. `None` for a share,
    /// and when it is not known.
    async fn most(&self, key: &str) -> Option<u64> {
        if let Some(most) = self.names.most_per_order(key) {
            return Some(most);
        }
        let (exchange, token) = from_tradesmart_key(key).ok()?;
        if matches!(exchange, Exchange::Nse | Exchange::Bse) {
            return None;
        }
        let exchange = exchange_of(exchange).ok()?;
        let said = self.client.security_info(exchange, token).await.ok()?;
        flatten::most(&reads::value(said.raw()))
    }

    /// One emergency exit, after a last look at the position: the account
    /// may have been closed by hand since the plan was made. What is over
    /// the freeze quantity is asked for again once this order shows.
    async fn exit(&self, exit: &Exit) -> Result<WriteSummary, WriteError> {
        // Refused for its own faults before anything is read.
        let _ = exit.request(exit.quantity)?;
        let most = self.most(&exit.key).await.unwrap_or(exit.quantity);
        let request = exit.request(exit.quantity.min(most))?;
        let held = self.held(&exit.key, &exit.product).await;
        let (net, open) = held.map_err(|_| WriteError::PositionUnconfirmed)?;
        if !open || (net < 0) != exit.buys || net.unsigned_abs() < exit.quantity {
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
        let orders = self.orders().await?;
        // Asked twice, as the alerts are best cancelled first. An account
        // whose alerts cannot be read is still closed.
        let mut alerts = self.alerts().await.ok();
        if alerts.is_none() {
            alerts = self.alerts().await.ok();
        }
        let answers = flatten::Answers {
            orders,
            alerts,
            positions: self.positions().await?,
            // An account whose margin-funded shares cannot be read still
            // closes the others.
            funded: self.funded().await.ok(),
        };
        flatten::snapshot(&answers, &self.names)
    }
}

impl<R: InstrumentResolver> Broker for TradeSmartAdapter<R> {
    fn id(&self) -> BrokerId {
        BrokerId::TradeSmart
    }

    fn supports_algo_tag(&self) -> bool {
        // TradeSmart's `algo_id` is for algos registered with the exchange,
        // which FlintTrade does not register.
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
        let symbol = self
            .names
            .trading_symbol(&key)
            .ok_or(WriteError::InstrumentUnresolved)?;
        let most = if fields.exit_only {
            self.most(&key).await
        } else {
            None
        };
        let pieces = orders::place(fields, &key, &symbol, most, tag)?;
        one_by_one(pieces, async |piece| self.send(piece).await).await
    }

    async fn place_kept(&self, order: GatedPlace, last: Decimal) -> Result<PlaceAck, WriteError> {
        let fields = order.fields();
        let exit = KeptExit::read(fields)?;
        let key = self
            .names
            .instrument_key(&fields.symbol, &fields.exchange)
            .ok_or(WriteError::InstrumentUnresolved)?;
        let symbol = self
            .names
            .trading_symbol(&key)
            .ok_or(WriteError::InstrumentUnresolved)?;
        let request = orders::kept(&exit, &key, &symbol)?;
        exit.may_go(last, self.most(&key).await)?;
        self.may_write()?;
        let id = match request {
            KeptRequest::One(one) => self.client.place_gtt(one).await,
            KeptRequest::Pair(pair) => self.client.place_oco(pair).await,
        };
        let id = id.map_err(|error| unsent(&error))?;
        if !is_canonical_order_id(&id) {
            return Err(WriteError::AckInvalid);
        }
        Ok(PlaceAck {
            order_ids: vec![id],
        })
    }

    async fn modify(&self, order: GatedModify) -> Result<(), WriteError> {
        // Refused for its own faults before anything is read.
        let change = Change::read(order.changes())?;
        self.may_write()?;
        let book = match self.orders().await {
            Err(error) if error.refused() => return Err(error),
            read => read.map_err(|_| WriteError::OrderUnconfirmed)?,
        };
        let row = flatten::find(&book, order.order_id()).ok_or(WriteError::OrderUnconfirmed)?;
        let request = change.request(flatten::changed(row)?)?;
        let done = self.client.modify_order(order.order_id(), request).await;
        done.map(|_| ()).map_err(|error| unsent(&error))
    }

    async fn cancel(&self, order: GatedCancel) -> Result<(), WriteError> {
        self.may_write()?;
        let id = order.order_id();
        let named = match order.extras().get("variety") {
            // One and a pair are cancelled each in its own way.
            Some(GateValue::Text(variety)) if variety == CANCEL_VARIETY => {
                let kind = flatten::alert_kind(&self.alerts().await?, id);
                Some(kind.ok_or(WriteError::OrderUnconfirmed)?)
            }
            Some(GateValue::Text(variety)) => Variety::from_code(variety),
            _ => None,
        };
        let variety = match named {
            Some(variety) => variety,
            // A plain cancel ends no exit leg, and does no harm where it is
            // the wrong one, so it goes even when the book cannot be read.
            None => match self.orders().await {
                Err(error) if error.refused() => return Err(error),
                read => read
                    .ok()
                    .and_then(|book| flatten::find(&book, id).map(flatten::variety))
                    .unwrap_or(Variety::Regular),
            },
        };
        let done = match variety {
            Variety::Regular => self.client.cancel_order(id).await,
            Variety::Cover => self.client.exit_order(id, Product::Co).await,
            Variety::Bracket => self.client.exit_order(id, Product::Bo).await,
            Variety::Gtt => self.client.cancel_gtt(id).await,
            Variety::Oco => self.client.cancel_oco(id).await,
        };
        done.map(|_| ()).map_err(|error| unsent(&error))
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
