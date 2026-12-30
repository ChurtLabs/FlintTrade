//! What the JSON order requests of brokers without an SDK have in common.

use std::collections::BTreeMap;

use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::safety::gate::Value as GateValue;
use rust_decimal::Decimal;
use serde_json::{Number, Value};

use crate::error::WriteError;
use crate::number::{json_number, parse_decimal, whole};

pub(crate) fn order_type(code: &str) -> Result<OrderType, WriteError> {
    OrderType::from_code(&code.trim().to_uppercase()).map_err(|_| WriteError::UnknownOrderType)
}

/// A price as the JSON number that spells it.
fn number(price: Decimal) -> Result<Value, WriteError> {
    let number: Number = json_number(price)
        .parse()
        .map_err(|_| WriteError::BadPrice)?;
    Ok(Value::Number(number))
}

/// The price and trigger an order type takes. One it needs must be above
/// zero.
pub(crate) fn priced(
    kind: OrderType,
    price: &str,
    trigger: &str,
) -> Result<(Option<Value>, Option<Value>), WriteError> {
    let read = |text: &str| parse_decimal(text).ok_or(WriteError::BadPrice);
    let (price, trigger) = (read(price)?, read(trigger)?);
    let needed = |takes: bool, value: Decimal| match takes {
        false => Ok(None),
        true if value > Decimal::ZERO => number(value).map(Some),
        true => Err(WriteError::BadPrice),
    };
    Ok((
        needed(
            matches!(kind, OrderType::Limit | OrderType::StopLimit),
            price,
        )?,
        needed(
            matches!(kind, OrderType::StopLimit | OrderType::StopMarket),
            trigger,
        )?,
    ))
}

/// What an emergency exit asks for, read from its signed payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Exit {
    pub key: String,
    pub product: String,
    pub side: Side,
    pub quantity: u64,
    pub tag: String,
}

impl Exit {
    pub fn read(fields: &BTreeMap<String, GateValue>) -> Result<Self, WriteError> {
        let text = |name: &'static str| match fields.get(name) {
            Some(GateValue::Text(text)) if !text.trim().is_empty() => Ok(text.clone()),
            _ => Err(WriteError::PayloadInvalid(name)),
        };
        Ok(Self {
            key: text("instrument_token")?,
            product: text("product")?,
            side: Side::from_code(&text("action")?).map_err(|_| WriteError::UnknownSide)?,
            quantity: whole(&text("quantity")?, 1).ok_or(WriteError::BadQuantity)?,
            tag: text("emergency_tag")?,
        })
    }

    pub fn product(&self) -> Result<Product, WriteError> {
        Product::from_code(&self.product).map_err(|_| WriteError::UnsupportedProduct)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_order_type_takes_only_its_own_prices() {
        let taken = |kind| priced(kind, "801.0500", "800");
        let (price, trigger) = (Some(json!(801.05)), Some(json!(800)));
        assert_eq!(taken(OrderType::Market), Ok((None, None)));
        assert_eq!(taken(OrderType::Limit), Ok((price.clone(), None)));
        assert_eq!(taken(OrderType::StopLimit), Ok((price, trigger.clone())));
        assert_eq!(taken(OrderType::StopMarket), Ok((None, trigger)));
        for (kind, price, trigger) in [
            (OrderType::Limit, "0", "0"),
            (OrderType::StopLimit, "801", "0"),
            (OrderType::StopMarket, "0", "-1"),
            (OrderType::Limit, "x", "0"),
        ] {
            assert_eq!(priced(kind, price, trigger), Err(WriteError::BadPrice));
        }
    }
}
