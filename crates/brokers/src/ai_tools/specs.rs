//! The tools an AI agent is given: names, words for the model and the
//! JSON schema of each tool's arguments.
//!
//! The schemas tell the model what to send; the handler does not trust
//! them. Every argument is read again in [`super::args`], and every limit
//! is the policy's and the layers', not the schema's.

use serde_json::{Value, json};

/// One tool as a model is given it.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolSpec {
    /// The tool's name.
    pub name: &'static str,
    /// What it does, for the model.
    pub description: &'static str,
    /// The JSON schema of its arguments.
    pub input_schema: Value,
}

impl ToolSpec {
    /// The spec as one JSON object: `name`, `description`, `input_schema`.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "input_schema": self.input_schema,
        })
    }
}

/// Places one order.
pub const PLACE_ORDER: &str = "place_order";
/// Changes one open order.
pub const MODIFY_ORDER: &str = "modify_order";
/// Cancels one open order.
pub const CANCEL_ORDER: &str = "cancel_order";
/// Reads the account's positions.
pub const GET_POSITIONS: &str = "get_positions";
/// Reads the account's orders.
pub const GET_ORDERS: &str = "get_orders";

/// Every tool's name, in the order [`tool_specs`] lists them.
pub const TOOL_NAMES: [&str; 5] = [
    PLACE_ORDER,
    MODIFY_ORDER,
    CANCEL_ORDER,
    GET_POSITIONS,
    GET_ORDERS,
];

const PRICE_PATTERN: &str = "^[0-9]+(\\.[0-9]+)?$";

fn text(description: &str) -> Value {
    json!({"type": "string", "description": description})
}

fn price(description: &str) -> Value {
    json!({"type": "string", "pattern": PRICE_PATTERN, "description": description})
}

fn order_fields() -> serde_json::Map<String, Value> {
    let mut fields = serde_json::Map::new();
    fields.insert(
        "symbol".into(),
        text("FlintTrade symbol, exactly as listed for the AI"),
    );
    fields.insert(
        "exchange".into(),
        json!({"type": "string", "enum": ["NSE", "BSE", "NFO", "BFO", "MCX", "CDS", "BCD"]}),
    );
    fields.insert(
        "action".into(),
        json!({"type": "string", "enum": ["BUY", "SELL"]}),
    );
    fields.insert(
        "product".into(),
        json!({"type": "string", "enum": ["MIS", "NRML", "CNC"]}),
    );
    fields.insert(
        "pricetype".into(),
        json!({
            "type": "string",
            "enum": ["LIMIT", "SL"],
            "description": "Live orders are limits priced near the last traded price; market orders are refused",
        }),
    );
    fields.insert(
        "price".into(),
        price("Limit price in rupees, as decimal text such as \"2510.5\""),
    );
    fields.insert(
        "trigger_price".into(),
        price("Stop trigger in rupees for an SL order, as decimal text"),
    );
    fields.insert(
        "lots".into(),
        json!({"type": "integer", "minimum": 1, "description": "Whole lots; one lot unless the owner allows more"}),
    );
    fields
}

fn object(properties: serde_json::Map<String, Value>, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

/// The five tools.
#[must_use]
pub fn tool_specs() -> Vec<ToolSpec> {
    let mut place = order_fields();
    place.insert(
        "validity".into(),
        json!({"type": "string", "enum": ["DAY", "IOC"]}),
    );
    place.insert(
        "exit_only".into(),
        json!({"type": "boolean", "description": "True only to reduce an open position; it is cut to the position"}),
    );
    let mut modify = order_fields();
    modify.insert("order_id".into(), text("The broker's order id"));
    let mut cancel = serde_json::Map::new();
    cancel.insert("order_id".into(), text("The broker's order id"));
    vec![
        ToolSpec {
            name: PLACE_ORDER,
            description: "Place one order. It passes the AI limits, the account's safety layers and the broker's rules; a refusal says which step refused and why.",
            input_schema: object(
                place,
                &[
                    "symbol",
                    "exchange",
                    "action",
                    "product",
                    "pricetype",
                    "price",
                    "lots",
                ],
            ),
        },
        ToolSpec {
            name: MODIFY_ORDER,
            description: "Change one open order to the order given. It passes the same checks as a new order.",
            input_schema: object(
                modify,
                &[
                    "order_id",
                    "symbol",
                    "exchange",
                    "action",
                    "product",
                    "pricetype",
                    "price",
                    "lots",
                ],
            ),
        },
        ToolSpec {
            name: CANCEL_ORDER,
            description: "Cancel one open order.",
            input_schema: object(cancel, &["order_id"]),
        },
        ToolSpec {
            name: GET_POSITIONS,
            description: "Read the account's open positions.",
            input_schema: object(serde_json::Map::new(), &[]),
        },
        ToolSpec {
            name: GET_ORDERS,
            description: "Read the account's orders today.",
            input_schema: object(serde_json::Map::new(), &[]),
        },
    ]
}
