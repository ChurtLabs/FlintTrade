//! One row of Upstox's order book or positions, read strictly: closing in an
//! emergency and exiting a position are planned from these, so a row that
//! contradicts itself or uses a code Upstox does not document is refused.

use flinttrade_core::brokers::upstox::{
    from_upstox_exchange, from_upstox_order_type, from_upstox_product,
};
use flinttrade_core::codes::{Exchange, Product};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde_json::{Map, Value};

use crate::error::WriteError;
use crate::number::parse_decimal;

const INVALID: WriteError = WriteError::ReadInvalid;

/// Exchanges on which Upstox's `D` product is a carried-forward contract.
const DERIVATIVE_EXCHANGES: [&str; 5] = ["NFO", "BFO", "CDS", "BCD", "MCX"];

/// A row of the order book.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OrderRow {
    pub id: String,
    pub status: String,
    pub token: String,
    pub tag: String,
    /// Upstox's `transaction_type`.
    pub side: String,
    /// `None` when Upstox leaves it blank.
    pub product: Option<Product>,
    /// Zero when Upstox leaves it out.
    pub quantity: i64,
    /// Zero when Upstox leaves it out.
    pub filled: i64,
}

/// A row of the positions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PositionRow {
    pub symbol: String,
    pub exchange: String,
    pub token: String,
    /// `None` when Upstox leaves it blank.
    pub product: Option<Product>,
    /// Net units: positive long, negative short.
    pub quantity: i64,
    /// Units bought and sold today, when Upstox gives both.
    pub day: Option<(i64, i64)>,
}

/// The first of `keys` that is there, not null and not blank text.
fn given<'a>(row: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    keys.iter()
        .filter_map(|key| row.get(*key))
        .find(|value| !value.is_null() && value.as_str().is_none_or(|text| !text.trim().is_empty()))
}

/// Text, or empty when it is left out.
fn text(row: &Map<String, Value>, keys: &[&str]) -> Result<String, WriteError> {
    given(row, keys).map_or(Ok(String::new()), |value| {
        value.as_str().map(str::to_owned).ok_or(INVALID)
    })
}

/// A JSON number, or text that spells one.
fn number(row: &Map<String, Value>, key: &str) -> Result<Option<Decimal>, WriteError> {
    given(row, &[key])
        .map(|value| {
            let text = match value {
                Value::Number(number) => number.to_string(),
                Value::String(text) => text.clone(),
                _ => return Err(INVALID),
            };
            parse_decimal(&text).ok_or(INVALID)
        })
        .transpose()
}

/// A whole number of units.
fn units(row: &Map<String, Value>, key: &str) -> Result<Option<i64>, WriteError> {
    number(row, key)?
        .map(|units| {
            Some(units)
                .filter(|units| units.fract() == Decimal::ZERO)
                .and_then(|units| units.to_i64())
                .ok_or(INVALID)
        })
        .transpose()
}

/// A whole number of units that is not negative.
fn count(row: &Map<String, Value>, key: &str) -> Result<Option<i64>, WriteError> {
    let units = units(row, key)?;
    if units.is_some_and(|units| units < 0) {
        return Err(INVALID);
    }
    Ok(units)
}

/// The row's exchange, or its instrument key's when it names none.
fn exchange(row: &Map<String, Value>, token: &str) -> Result<String, WriteError> {
    let exchange = text(row, &["exchange"])?;
    let segment = token.split('|').next().unwrap_or_default();
    if !exchange.is_empty() || segment.trim().is_empty() {
        return Ok(exchange);
    }
    from_upstox_exchange(segment)
        .map(|exchange| exchange.code().to_owned())
        .map_err(|_| INVALID)
}

/// The row's product. `D` is NRML for a derivative and CNC for shares.
fn product(row: &Map<String, Value>, exchange: &str) -> Result<Option<Product>, WriteError> {
    let code = text(row, &["product"])?;
    if code.is_empty() {
        return Ok(None);
    }
    let segment = text(row, &["segment"])?.to_uppercase();
    let derivative = DERIVATIVE_EXCHANGES.contains(&exchange.to_uppercase().as_str())
        || ["_FO", "_CD", "_COM"]
            .iter()
            .any(|part| segment.contains(part));
    let venue = if derivative {
        Exchange::Nfo
    } else {
        Exchange::Nse
    };
    from_upstox_product(&code, venue)
        .map(Some)
        .map_err(|_| INVALID)
}

/// Reads a row of the order book.
pub(super) fn order(row: &Value) -> Result<OrderRow, WriteError> {
    let row = row.as_object().ok_or(INVALID)?;
    let token = text(row, &["instrument_token"])?;
    let exchange = exchange(row, &token)?;
    let quantity = count(row, "quantity")?;
    let filled = count(row, "filled_quantity")?;
    let pending = count(row, "pending_quantity")?;
    if let Some(quantity) = quantity {
        let known = filled.unwrap_or(0).checked_add(pending.unwrap_or(0));
        if known.is_none_or(|known| known > quantity) {
            return Err(INVALID);
        }
    }
    let order_type = text(row, &["order_type"])?;
    if !order_type.is_empty() {
        from_upstox_order_type(&order_type).map_err(|_| INVALID)?;
    }
    for field in [
        "price",
        "trigger_price",
        "average_price",
        "disclosed_quantity",
    ] {
        number(row, field)?;
    }
    Ok(OrderRow {
        id: text(row, &["order_id"])?,
        status: text(row, &["status"])?,
        tag: text(row, &["tag"])?,
        side: text(row, &["transaction_type"])?,
        product: product(row, &exchange)?,
        quantity: quantity.unwrap_or(0),
        filled: filled.unwrap_or(0),
        token,
    })
}

/// Reads a row of the positions.
pub(super) fn position(row: &Value) -> Result<PositionRow, WriteError> {
    let row = row.as_object().ok_or(INVALID)?;
    let token = text(row, &["instrument_token"])?;
    let exchange = exchange(row, &token)?;
    let quantity = units(row, "quantity")?.ok_or(INVALID)?;
    let overnight = units(row, "overnight_quantity")?;
    let day = units(row, "day_buy_quantity")?.zip(units(row, "day_sell_quantity")?);
    if let (Some(overnight), Some((bought, sold))) = (overnight, day) {
        let net = overnight
            .checked_add(bought)
            .and_then(|held| held.checked_sub(sold));
        if net != Some(quantity) {
            return Err(INVALID);
        }
    }
    for field in ["average_price", "last_price", "pnl"] {
        number(row, field)?;
    }
    Ok(PositionRow {
        symbol: text(row, &["trading_symbol", "tradingsymbol"])?,
        product: product(row, &exchange)?,
        exchange,
        token,
        quantity,
        day,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// `row` with the fields of `changes` put over it.
    fn with(mut row: Value, changes: Value) -> Value {
        let Value::Object(changes) = changes else {
            panic!("an object")
        };
        row.as_object_mut().expect("a row").extend(changes);
        row
    }

    fn an_order() -> Value {
        json!({
            "order_id": "240108010445130", "status": "open", "instrument_token": "NSE_FO|43919",
            "exchange": "NFO", "segment": "NSE_FO", "tag": null, "transaction_type": "BUY",
            "order_type": "LIMIT", "product": "D", "quantity": 75, "filled_quantity": 25,
            "pending_quantity": 50, "price": 101.05, "trigger_price": 0.0,
        })
    }

    fn a_position() -> Value {
        json!({
            "trading_symbol": "NIFTY2540321800CE", "exchange": "NFO",
            "instrument_token": "NSE_FO|43919", "product": "D", "quantity": -75,
            "overnight_quantity": 0, "day_buy_quantity": 75, "day_sell_quantity": 150,
            "average_price": null, "last_price": 101, "pnl": "-12.5",
        })
    }

    #[test]
    fn an_order_is_read() {
        let read = order(&an_order()).expect("reads");
        assert_eq!(read.id, "240108010445130");
        assert_eq!(read.product, Some(Product::Nrml));
        assert_eq!((read.quantity, read.filled), (75, 25));
        assert_eq!(read.tag, "");
        let text = with(
            an_order(),
            json!({"quantity": "75.0", "filled_quantity": "25"}),
        );
        assert_eq!(order(&text).expect("reads").quantity, 75);
    }

    #[test]
    fn an_order_that_contradicts_itself_is_refused() {
        for changes in [
            json!({"pending_quantity": 51}),
            json!({"filled_quantity": -1}),
            json!({"quantity": 75.5}),
            json!({"quantity": true}),
            json!({"order_id": 240_108}),
            json!({"order_type": "ICEBERG"}),
            json!({"product": "X"}),
            json!({"price": "cheap"}),
            json!({"price": []}),
            json!({"exchange": null, "instrument_token": "ABC_EQ|1"}),
        ] {
            assert_eq!(
                order(&with(an_order(), changes.clone())),
                Err(INVALID),
                "{changes}"
            );
        }
        assert_eq!(order(&json!([])), Err(INVALID));
    }

    #[test]
    fn a_position_is_read() {
        let read = position(&a_position()).expect("reads");
        assert_eq!(read.symbol, "NIFTY2540321800CE");
        assert_eq!(read.quantity, -75);
        assert_eq!(read.day, Some((75, 150)));
        let old_name = with(
            a_position(),
            json!({"trading_symbol": " ", "tradingsymbol": "NIFTY", "overnight_quantity": null}),
        );
        assert_eq!(position(&old_name).expect("reads").symbol, "NIFTY");
    }

    #[test]
    fn a_position_that_contradicts_itself_is_refused() {
        for changes in [
            json!({"quantity": null}),
            json!({"quantity": ""}),
            json!({"quantity": "many"}),
            json!({"quantity": -76}),
            json!({"overnight_quantity": 1}),
            json!({"last_price": "NaN"}),
            json!({"product": "X"}),
        ] {
            assert_eq!(
                position(&with(a_position(), changes.clone())),
                Err(INVALID),
                "{changes}"
            );
        }
    }

    #[test]
    fn a_product_follows_the_exchange() {
        for (changes, product) in [
            (json!({"exchange": "NSE"}), Some(Product::Cnc)),
            (
                json!({"exchange": "NSE", "segment": "NSE_FO"}),
                Some(Product::Nrml),
            ),
            (
                json!({"exchange": "", "instrument_token": "NSE_EQ|INE1"}),
                Some(Product::Cnc),
            ),
            (
                json!({"exchange": null, "instrument_token": "MCX_FO|1"}),
                Some(Product::Nrml),
            ),
            (json!({"product": "CO"}), Some(Product::Mis)),
            (
                json!({"product": "MTF", "exchange": "NSE"}),
                Some(Product::Mtf),
            ),
            (json!({"product": ""}), None),
        ] {
            let read = position(&with(a_position(), changes.clone())).expect("reads");
            assert_eq!(read.product, product, "{changes}");
        }
    }
}
