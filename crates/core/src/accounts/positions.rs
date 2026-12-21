//! A source account's positions: reading its rows, the changes between two
//! snapshots, and the order each change asks the targets for.
//!
//! The Python's `normalise_position_row`, the snapshot checks and change
//! detection of `PositionWatcher`, and the session's source quantities and
//! delta (`DittoRuntime._handle_position_change`). The poll loop, its thread
//! and the broker read stay with the caller.

use serde_json::Value;

use super::py_strip;
use crate::codes::Side;

/// One position, by exchange, symbol and product, with its net quantity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionRow {
    /// The trading symbol, trimmed.
    pub symbol: String,
    /// The exchange, trimmed and upper-cased.
    pub exchange: String,
    /// The product, trimmed and upper-cased.
    pub product: String,
    /// The net quantity: positive long, negative short.
    pub quantity: i64,
}

/// What names a position: exchange, symbol and product.
pub type Identity = (String, String, String);

impl PositionRow {
    /// Its identity.
    #[must_use]
    pub fn identity(&self) -> Identity {
        (
            self.exchange.clone(),
            self.symbol.clone(),
            self.product.clone(),
        )
    }

    fn same_position(&self, other: &Self) -> bool {
        self.exchange == other.exchange
            && self.symbol == other.symbol
            && self.product == other.product
    }
}

/// A source position read the Python refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotRefusal {
    /// The answer is not an object.
    InvalidResponse,
    /// Its status is not `success`, or it has no `data`.
    IncompleteResponse,
    /// Its `data` is not a list.
    InvalidData,
    /// A row lacks a symbol, exchange or product, or a whole-number
    /// quantity.
    MalformedRow,
    /// Two rows name the same position.
    DuplicateRow,
}

impl SnapshotRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::InvalidResponse => "invalid_response",
            Self::IncompleteResponse => "incomplete_response",
            Self::InvalidData => "invalid_data",
            Self::MalformedRow => "malformed_row",
            Self::DuplicateRow => "duplicate_row",
        }
    }
}

fn text_field(row: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    let text = py_strip(row.get(key)?.as_str()?);
    (!text.is_empty()).then(|| text.to_owned())
}

/// Python's `int(text)` for ASCII digits: surrounding white space (Unicode
/// white space, which unlike `str.strip()` leaves out U+001C to U+001F), one
/// sign, and single underscores between digits.
fn py_int_text(text: &str) -> Option<i64> {
    let text = text.trim_matches(char::is_whitespace);
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let bytes = digits.as_bytes();
    if bytes.is_empty()
        || !bytes[0].is_ascii_digit()
        || !bytes[bytes.len() - 1].is_ascii_digit()
        || bytes.windows(2).any(|pair| pair == b"__")
        || bytes.iter().any(|b| !b.is_ascii_digit() && *b != b'_')
    {
        return None;
    }
    let mut value: i64 = 0;
    for digit in bytes.iter().filter(|b| b.is_ascii_digit()) {
        let digit = i64::from(digit - b'0');
        value = value.checked_mul(10)?;
        value = if negative {
            value.checked_sub(digit)?
        } else {
            value.checked_add(digit)?
        };
    }
    Some(value)
}

/// Reads one position row: a non-blank text `symbol`, `exchange` and
/// `product`, and a `quantity` that is a whole JSON number or text Python's
/// `int()` reads. The exchange and product are upper-cased.
///
/// # Errors
///
/// [`SnapshotRefusal::MalformedRow`] for anything else.
pub fn read_row(row: &Value) -> Result<PositionRow, SnapshotRefusal> {
    let malformed = SnapshotRefusal::MalformedRow;
    let row = row.as_object().ok_or(malformed)?;
    let symbol = text_field(row, "symbol").ok_or(malformed)?;
    let exchange = text_field(row, "exchange").ok_or(malformed)?;
    let product = text_field(row, "product").ok_or(malformed)?;
    let quantity = match row.get("quantity").ok_or(malformed)? {
        Value::Number(number) => number.as_i64().ok_or(malformed)?,
        Value::String(text) => py_int_text(text).ok_or(malformed)?,
        _ => return Err(malformed),
    };
    Ok(PositionRow {
        symbol,
        exchange: exchange.to_uppercase(),
        product: product.to_uppercase(),
        quantity,
    })
}

/// Reads a position-book answer (`{"status": "success", "data": [...]}`)
/// into its rows, in the broker's order.
///
/// # Errors
///
/// A [`SnapshotRefusal`] for the first thing wrong.
pub fn read_snapshot(answer: &Value) -> Result<Vec<PositionRow>, SnapshotRefusal> {
    let answer = answer.as_object().ok_or(SnapshotRefusal::InvalidResponse)?;
    let status = answer.get("status").and_then(Value::as_str).unwrap_or("");
    if py_strip(status).to_lowercase() != "success" || !answer.contains_key("data") {
        return Err(SnapshotRefusal::IncompleteResponse);
    }
    let data = answer["data"]
        .as_array()
        .ok_or(SnapshotRefusal::InvalidData)?;
    let mut rows: Vec<PositionRow> = Vec::with_capacity(data.len());
    for item in data {
        let row = read_row(item)?;
        if rows.iter().any(|seen| seen.same_position(&row)) {
            return Err(SnapshotRefusal::DuplicateRow);
        }
        rows.push(row);
    }
    Ok(rows)
}

/// The positions that changed from `previous` to `current`: first each
/// position that is gone, with quantity 0, in `previous`'s order (so a
/// product conversion reduces the old leg first), then each new position or
/// one whose quantity moved, in `current`'s order.
#[must_use]
pub fn changes(previous: &[PositionRow], current: &[PositionRow]) -> Vec<PositionRow> {
    let mut changed = Vec::new();
    for old in previous {
        if !current.iter().any(|row| row.same_position(old)) {
            changed.push(PositionRow {
                quantity: 0,
                ..old.clone()
            });
        }
    }
    for row in current {
        match previous.iter().find(|old| old.same_position(row)) {
            Some(old) if old.quantity == row.quantity => {}
            _ => changed.push(row.clone()),
        }
    }
    changed
}

/// The order a source change asks each target for, before sizing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeltaOrder {
    /// The symbol.
    pub symbol: String,
    /// The exchange.
    pub exchange: String,
    /// The product.
    pub product: String,
    /// Buy when the source quantity rose, sell when it fell.
    pub side: Side,
    /// How far it moved.
    pub quantity: u64,
}

/// A source quantity whose change does not fit 64 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeltaOverflow;

/// The source quantities a session has mirrored so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceBook {
    quantities: Vec<(Identity, i64)>,
}

impl SourceBook {
    /// The book at session start: the positions already open, which are not
    /// mirrored.
    #[must_use]
    pub fn primed(rows: &[PositionRow]) -> Self {
        let mut book = Self::default();
        for row in rows {
            book.set(row.identity(), row.quantity);
        }
        book
    }

    fn set(&mut self, identity: Identity, quantity: i64) {
        match self.quantities.iter_mut().find(|(id, _)| *id == identity) {
            Some(entry) => entry.1 = quantity,
            None => self.quantities.push((identity, quantity)),
        }
    }

    /// The quantity last seen for a position (0 when never seen).
    #[must_use]
    pub fn quantity(&self, identity: &Identity) -> i64 {
        self.quantities
            .iter()
            .find(|(id, _)| id == identity)
            .map_or(0, |(_, quantity)| *quantity)
    }

    /// Records a changed source row and answers the order it asks for, or
    /// `None` when its quantity did not move.
    ///
    /// # Errors
    ///
    /// [`DeltaOverflow`] when the move does not fit 64 bits; the book still
    /// records the new quantity, as the Python did before it sized.
    pub fn apply(&mut self, row: &PositionRow) -> Result<Option<DeltaOrder>, DeltaOverflow> {
        let identity = row.identity();
        let previous = self.quantity(&identity);
        self.set(identity, row.quantity);
        let delta = i128::from(row.quantity) - i128::from(previous);
        if delta == 0 {
            return Ok(None);
        }
        let quantity = u64::try_from(delta.unsigned_abs()).map_err(|_| DeltaOverflow)?;
        Ok(Some(DeltaOrder {
            symbol: row.symbol.clone(),
            exchange: row.exchange.clone(),
            product: row.product.clone(),
            side: if delta > 0 { Side::Buy } else { Side::Sell },
            quantity,
        }))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn python_int_text() {
        assert_eq!(py_int_text(" -1_000 "), Some(-1000));
        assert_eq!(py_int_text("+7"), Some(7));
        assert_eq!(py_int_text("1__0"), None);
        assert_eq!(py_int_text("_1"), None);
        assert_eq!(py_int_text("1.0"), None);
        assert_eq!(py_int_text("-"), None);
        assert_eq!(py_int_text("\u{1f}9"), None);
        assert_eq!(py_int_text("\u{2000}9\u{85}"), Some(9));
    }

    #[test]
    fn a_float_quantity_is_malformed() {
        let row = json!({"symbol": "X", "exchange": "nse", "product": "mis", "quantity": 1.0});
        assert_eq!(read_row(&row), Err(SnapshotRefusal::MalformedRow));
    }

    #[test]
    fn delta_sides() {
        let row = |q| PositionRow {
            symbol: "X".into(),
            exchange: "NSE".into(),
            product: "MIS".into(),
            quantity: q,
        };
        let mut book = SourceBook::primed(&[row(2)]);
        assert_eq!(book.apply(&row(2)), Ok(None));
        let order = book.apply(&row(-3)).unwrap().unwrap();
        assert_eq!((order.side, order.quantity), (Side::Sell, 5));
    }
}
