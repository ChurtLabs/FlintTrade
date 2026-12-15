//! The journal's CSV export, as Python's `csv.DictWriter` wrote it.

use serde_json::Value;

use super::{Raise, pytext};

/// The export's columns, in order.
pub const FIELDS: [&str; 22] = [
    "id",
    "symbol",
    "exchange",
    "side",
    "quantity",
    "entry_price",
    "exit_price",
    "entry_time",
    "exit_time",
    "strategy",
    "tags",
    "notes",
    "screenshot_path",
    "emotion_before",
    "emotion_after",
    "setup_quality",
    "execution_quality",
    "pnl",
    "pnl_pct",
    "risk_reward_ratio",
    "created_at",
    "updated_at",
];

/// One field as `csv.writer` writes it: `None` empty, other values as `str()`,
/// quoted when they hold a comma, a quote or a line break, with quotes
/// doubled.
fn field(value: Option<&Value>, out: &mut String) -> Result<(), Raise> {
    let text = match value {
        None | Some(Value::Null) => String::new(),
        Some(value) => pytext::text(value)?,
    };
    if text.contains([',', '"', '\r', '\n']) {
        out.push('"');
        out.push_str(&text.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(&text);
    }
    Ok(())
}

/// The CSV text: a header row, then one row per entry row (the stored
/// column values), each ended by `\r\n`.
///
/// # Errors
///
/// [`Raise::ObjectText`] for a value only Python can write.
pub fn export(rows: &[serde_json::Map<String, Value>]) -> Result<String, Raise> {
    let mut out = FIELDS.join(",");
    out.push_str("\r\n");
    for row in rows {
        for (i, name) in FIELDS.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            field(row.get(*name), &mut out)?;
        }
        out.push_str("\r\n");
    }
    Ok(out)
}
