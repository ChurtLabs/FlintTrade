//! The three gated writes, made only from a verified [`GatedOrder`].
//!
//! The engine signs a place as the `Order` model's fields; a modify as
//! `{"_op": "modify", "order_id", "_requested_change_fields", ...changes}`;
//! a cancel as `{"_op": "cancel", "order_id", ...}`. Each type here reads
//! one of those payloads and keeps the [`GatedOrder`] it came from, so the
//! value a broker write takes is always the one the gate let through.

use std::collections::BTreeMap;

use flinttrade_core::safety::gate::{GATED_WRITE_VERBS, GatedOrder, Value};

use crate::error::WriteError;

/// Keys a cancel may carry for an adapter; the gateway forwards only these.
pub const CANCEL_EXTRA_KEYS: [&str; 4] = ["variety", "amo", "trading_symbol", "segment"];

/// A place order's fields, as the gate signed them. Codes and numbers are
/// the engine's text; the adapter reads them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceFields {
    /// FlintTrade symbol.
    pub symbol: String,
    /// BUY or SELL.
    pub action: String,
    /// FlintTrade exchange code.
    pub exchange: String,
    /// Product code.
    pub product: String,
    /// Order type code.
    pub pricetype: String,
    /// Units.
    pub quantity: String,
    /// Limit price.
    pub price: String,
    /// Stop trigger.
    pub trigger_price: String,
    /// Disclosed units.
    pub disclosed_quantity: String,
    /// `regular`, `amo`, `iceberg`, `gtt`, ...
    pub variety: String,
    /// DAY, IOC, ... or none.
    pub validity: Option<String>,
    /// The generic market-protection switch, when set.
    pub market_protection: Option<bool>,
    /// A stop-loss price riding with the order.
    pub stop_loss_price: String,
    /// A target price riding with the order.
    pub target_price: String,
    /// The steps in which that stop follows the price.
    pub trailing_jump: String,
    /// An exit ticket, which only reduces a position.
    pub exit_only: bool,
}

/// A verified place order.
#[derive(Debug)]
#[must_use = "a gated place authorises exactly one broker write"]
pub struct GatedPlace {
    gated: GatedOrder,
    fields: PlaceFields,
}

fn text(fields: &BTreeMap<String, Value>, key: &'static str) -> Result<String, WriteError> {
    match fields.get(key) {
        Some(Value::Text(text)) => Ok(text.clone()),
        _ => Err(WriteError::PayloadInvalid(key)),
    }
}

fn optional_text(
    fields: &BTreeMap<String, Value>,
    key: &'static str,
) -> Result<Option<String>, WriteError> {
    match fields.get(key) {
        Some(Value::Text(text)) => Ok(Some(text.clone())),
        Some(Value::Null) => Ok(None),
        _ => Err(WriteError::PayloadInvalid(key)),
    }
}

/// An order id the gateway takes: non-empty printable ASCII, no spaces.
#[must_use]
pub fn is_canonical_order_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_graphic())
}

fn order_id(fields: &BTreeMap<String, Value>) -> Result<String, WriteError> {
    match fields.get("order_id") {
        Some(Value::Text(id)) if is_canonical_order_id(id) => Ok(id.clone()),
        _ => Err(WriteError::BadOrderId),
    }
}

impl GatedPlace {
    /// Reads a verified place payload: every field of the `Order` model, no
    /// `_op`.
    ///
    /// # Errors
    ///
    /// [`WriteError::PayloadInvalid`] naming the field that is missing or
    /// of the wrong shape, or `_op` when the payload is another verb's.
    pub fn new(gated: GatedOrder) -> Result<Self, WriteError> {
        let payload = gated.payload().fields();
        if payload.contains_key("_op") {
            return Err(WriteError::PayloadInvalid("_op"));
        }
        let market_protection = match payload.get("market_protection") {
            Some(Value::Null) => None,
            Some(Value::Bool(flag)) => Some(*flag),
            _ => return Err(WriteError::PayloadInvalid("market_protection")),
        };
        let exit_only = match payload.get("exit_only") {
            Some(Value::Bool(flag)) => *flag,
            _ => return Err(WriteError::PayloadInvalid("exit_only")),
        };
        let fields = PlaceFields {
            symbol: text(payload, "symbol")?,
            action: text(payload, "action")?,
            exchange: text(payload, "exchange")?,
            product: text(payload, "product")?,
            pricetype: text(payload, "pricetype")?,
            quantity: text(payload, "quantity")?,
            price: text(payload, "price")?,
            trigger_price: text(payload, "trigger_price")?,
            disclosed_quantity: text(payload, "disclosed_quantity")?,
            variety: text(payload, "variety")?,
            validity: optional_text(payload, "validity")?,
            market_protection,
            stop_loss_price: text(payload, "stop_loss_price")?,
            target_price: text(payload, "target_price")?,
            trailing_jump: text(payload, "trailing_jump")?,
            exit_only,
        };
        Ok(Self { gated, fields })
    }

    /// The order's fields.
    #[must_use]
    pub const fn fields(&self) -> &PlaceFields {
        &self.fields
    }

    /// The gate id the order consumed.
    #[must_use]
    pub fn gate_id(&self) -> &str {
        self.gated.gate_id()
    }

    /// The adapter the context was minted for.
    #[must_use]
    pub fn adapter_id(&self) -> &str {
        self.gated.adapter_id()
    }

    /// The same order for fewer units: the exit cap's cut. A cut can only
    /// lower the quantity.
    pub(crate) fn cut_to(mut self, quantity: u64) -> Self {
        self.fields.quantity = quantity.to_string();
        self
    }
}

/// A verified modify.
#[derive(Debug)]
#[must_use = "a gated modify authorises exactly one broker write"]
pub struct GatedModify {
    gated: GatedOrder,
    order_id: String,
    changes: BTreeMap<String, Value>,
}

impl GatedModify {
    /// Reads a verified modify payload: `_op` is `modify`, `order_id` is a
    /// canonical id, and every other key but `_requested_change_fields` is a
    /// change.
    ///
    /// # Errors
    ///
    /// [`WriteError::PayloadInvalid`] for another verb's payload and
    /// [`WriteError::BadOrderId`] for a missing or malformed id.
    pub fn new(gated: GatedOrder) -> Result<Self, WriteError> {
        let payload = gated.payload().fields();
        if !matches!(payload.get("_op"), Some(Value::Text(op)) if op == "modify") {
            return Err(WriteError::PayloadInvalid("_op"));
        }
        let order_id = order_id(payload)?;
        let changes = payload
            .iter()
            .filter(|(key, _)| {
                !matches!(
                    key.as_str(),
                    "_op" | "order_id" | "_requested_change_fields"
                )
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        Ok(Self {
            gated,
            order_id,
            changes,
        })
    }

    /// The order it changes.
    #[must_use]
    pub fn order_id(&self) -> &str {
        &self.order_id
    }

    /// The changes, by field.
    #[must_use]
    pub const fn changes(&self) -> &BTreeMap<String, Value> {
        &self.changes
    }

    /// The gate id it consumed.
    #[must_use]
    pub fn gate_id(&self) -> &str {
        self.gated.gate_id()
    }
}

/// A verified cancel.
#[derive(Debug)]
#[must_use = "a gated cancel authorises exactly one broker write"]
pub struct GatedCancel {
    gated: GatedOrder,
    order_id: String,
    extras: BTreeMap<String, Value>,
}

impl GatedCancel {
    /// Reads a verified emergency cancel: `_op` is `cancel_order`, as the
    /// engine's emergency dispatcher signs one, and `order_id` a canonical
    /// id. Only the router's emergency path makes one.
    ///
    /// # Errors
    ///
    /// As [`Self::new`].
    pub(crate) fn emergency(gated: GatedOrder) -> Result<Self, WriteError> {
        let payload = gated.payload().fields();
        if !matches!(payload.get("_op"), Some(Value::Text(op)) if op == "cancel_order") {
            return Err(WriteError::PayloadInvalid("_op"));
        }
        Self::read(gated)
    }

    /// Reads a verified cancel payload: `_op` is `cancel` and `order_id` is
    /// a canonical id. Of the other keys only [`CANCEL_EXTRA_KEYS`] reach the
    /// adapter, as in the gateway.
    ///
    /// # Errors
    ///
    /// [`WriteError::PayloadInvalid`] for another verb's payload (the
    /// emergency `cancel_order` included) and [`WriteError::BadOrderId`] for
    /// a missing or malformed id.
    pub fn new(gated: GatedOrder) -> Result<Self, WriteError> {
        let payload = gated.payload().fields();
        if !matches!(payload.get("_op"), Some(Value::Text(op)) if op == "cancel") {
            return Err(WriteError::PayloadInvalid("_op"));
        }
        Self::read(gated)
    }

    fn read(gated: GatedOrder) -> Result<Self, WriteError> {
        let payload = gated.payload().fields();
        let order_id = order_id(payload)?;
        let extras = CANCEL_EXTRA_KEYS
            .iter()
            .filter_map(|key| {
                payload
                    .get(*key)
                    .map(|value| ((*key).to_owned(), value.clone()))
            })
            .collect();
        Ok(Self {
            gated,
            order_id,
            extras,
        })
    }

    /// The order it cancels.
    #[must_use]
    pub fn order_id(&self) -> &str {
        &self.order_id
    }

    /// The adapter-level cancel fields it carries.
    #[must_use]
    pub const fn extras(&self) -> &BTreeMap<String, Value> {
        &self.extras
    }

    /// The gate id it consumed.
    #[must_use]
    pub fn gate_id(&self) -> &str {
        self.gated.gate_id()
    }
}

/// A verified extended write: one of the gate's [`GATED_WRITE_VERBS`], its
/// payload carrying the verb as `_op`. The payload is both what the gate
/// signed and what the adapter reads.
#[derive(Debug)]
#[must_use = "a gated write authorises exactly one broker write"]
pub struct GatedWrite {
    gated: GatedOrder,
    verb: String,
}

impl GatedWrite {
    /// Reads a verified extended write for `verb`.
    ///
    /// # Errors
    ///
    /// [`WriteError::UnsupportedVerb`] for a verb that is not an extended
    /// write verb, [`WriteError::PayloadInvalid`] when `_op` is not `verb`.
    pub fn new(gated: GatedOrder, verb: &str) -> Result<Self, WriteError> {
        if !GATED_WRITE_VERBS.contains(&verb) {
            return Err(WriteError::UnsupportedVerb);
        }
        if !matches!(gated.payload().get("_op"), Some(Value::Text(op)) if op == verb) {
            return Err(WriteError::PayloadInvalid("_op"));
        }
        Ok(Self {
            gated,
            verb: verb.to_owned(),
        })
    }

    /// The verb.
    #[must_use]
    pub fn verb(&self) -> &str {
        &self.verb
    }

    /// The signed payload, by field.
    #[must_use]
    pub fn fields(&self) -> &BTreeMap<String, Value> {
        self.gated.payload().fields()
    }

    /// The gate id it consumed.
    #[must_use]
    pub fn gate_id(&self) -> &str {
        self.gated.gate_id()
    }
}
