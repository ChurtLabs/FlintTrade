//! Reads a tool call's arguments. Nothing the model sends is trusted: every
//! key must be one the tool takes, every value must have the tool's type,
//! and prices must be decimal text, so money never passes through a float.

use serde_json::{Map, Value};

/// Why the arguments were refused, naming the argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadArgument(pub &'static str);

/// The arguments of `place_order` and `modify_order`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderArgs {
    pub symbol: String,
    pub exchange: String,
    pub action: String,
    pub product: String,
    pub pricetype: String,
    pub price: String,
    pub trigger_price: String,
    pub lots: u64,
    pub validity: Option<String>,
    pub exit_only: bool,
}

const ORDER_KEYS: [&str; 8] = [
    "symbol",
    "exchange",
    "action",
    "product",
    "pricetype",
    "price",
    "trigger_price",
    "lots",
];

fn object<'a>(args: &'a Value, allowed: &[&str]) -> Result<&'a Map<String, Value>, BadArgument> {
    let Value::Object(fields) = args else {
        return Err(BadArgument("arguments"));
    };
    // An unknown key is the model's own text, so it is not echoed back.
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(BadArgument("unknown_argument"));
    }
    Ok(fields)
}

fn required_text(fields: &Map<String, Value>, key: &'static str) -> Result<String, BadArgument> {
    match fields.get(key) {
        Some(Value::String(text)) if !text.is_empty() => Ok(text.clone()),
        _ => Err(BadArgument(key)),
    }
}

fn is_price_text(text: &str) -> bool {
    let mut parts = text.splitn(2, '.');
    let whole = parts.next().unwrap_or_default();
    let fraction = parts.next();
    !whole.is_empty()
        && whole.bytes().all(|byte| byte.is_ascii_digit())
        && fraction.is_none_or(|digits| {
            !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn price(fields: &Map<String, Value>, key: &'static str) -> Result<Option<String>, BadArgument> {
    match fields.get(key) {
        None => Ok(None),
        Some(Value::String(text)) if is_price_text(text) => Ok(Some(text.clone())),
        Some(_) => Err(BadArgument(key)),
    }
}

/// Reads an order's arguments; `extra` are the tool's own further keys.
pub fn order(args: &Value, extra: &[&str]) -> Result<OrderArgs, BadArgument> {
    let allowed: Vec<&str> = ORDER_KEYS.iter().chain(extra).copied().collect();
    let fields = object(args, &allowed)?;
    let lots = match fields.get("lots") {
        Some(Value::Number(number)) => number
            .as_u64()
            .filter(|lots| *lots >= 1)
            .ok_or(BadArgument("lots"))?,
        _ => return Err(BadArgument("lots")),
    };
    let validity = match fields.get("validity") {
        None => None,
        Some(Value::String(text)) if extra.contains(&"validity") => Some(text.clone()),
        Some(_) => return Err(BadArgument("validity")),
    };
    let exit_only = match fields.get("exit_only") {
        None => false,
        Some(Value::Bool(flag)) if extra.contains(&"exit_only") => *flag,
        Some(_) => return Err(BadArgument("exit_only")),
    };
    Ok(OrderArgs {
        symbol: required_text(fields, "symbol")?,
        exchange: required_text(fields, "exchange")?,
        action: required_text(fields, "action")?,
        product: required_text(fields, "product")?,
        pricetype: required_text(fields, "pricetype")?,
        price: price(fields, "price")?.ok_or(BadArgument("price"))?,
        trigger_price: price(fields, "trigger_price")?.unwrap_or_else(|| "0".to_owned()),
        lots,
        validity,
        exit_only,
    })
}

/// Reads the arguments of a tool that takes only `order_id`.
pub fn order_id(args: &Value) -> Result<String, BadArgument> {
    let fields = object(args, &["order_id"])?;
    required_text(fields, "order_id")
}

/// Reads one required text argument of arguments already checked.
pub fn text(args: &Value, key: &'static str) -> Result<String, BadArgument> {
    match args {
        Value::Object(fields) => required_text(fields, key),
        _ => Err(BadArgument("arguments")),
    }
}

/// Checks that a read tool got no arguments (an empty object or none).
pub fn none(args: &Value) -> Result<(), BadArgument> {
    match args {
        Value::Null => Ok(()),
        other => object(other, &[]).map(|_| ()),
    }
}
