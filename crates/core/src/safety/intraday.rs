//! The intraday block list.
//!
//! NSE publishes scrips that may not be traded intraday (recent
//! suspensions, SME scrips, trade-for-trade settlement). The operator keeps
//! a list of them; an MIS order for a listed symbol is refused, and every
//! other product passes. Symbols are compared upper-cased. The list starts
//! empty. This is a port of `flinttrade_engine.safety.IntradayAllowList`.

use std::collections::BTreeSet;

/// An MIS order for a symbol on the block list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntradayBlocked {
    /// The symbol as given.
    pub symbol: String,
}

impl IntradayBlocked {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        "intraday_blocked"
    }
}

/// The symbols blocked for intraday (MIS) orders, upper-cased.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IntradayBlockList {
    blocked: BTreeSet<String>,
}

impl IntradayBlockList {
    /// A list of `symbols`, upper-cased.
    #[must_use]
    pub fn new<I, S>(symbols: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self {
            blocked: symbols
                .into_iter()
                .map(|symbol| symbol.as_ref().to_uppercase())
                .collect(),
        }
    }

    /// Whether an order for `symbol` with `product` may go: only MIS is
    /// checked.
    ///
    /// # Errors
    ///
    /// [`IntradayBlocked`] for an MIS order on a listed symbol.
    pub fn check(&self, symbol: &str, product: &str) -> Result<(), IntradayBlocked> {
        if product.to_uppercase() != "MIS" || !self.is_blocked(symbol) {
            return Ok(());
        }
        Err(IntradayBlocked {
            symbol: symbol.to_owned(),
        })
    }

    /// Whether `symbol` is listed.
    #[must_use]
    pub fn is_blocked(&self, symbol: &str) -> bool {
        self.blocked.contains(&symbol.to_uppercase())
    }

    /// Lists `symbol`.
    pub fn add(&mut self, symbol: &str) {
        self.blocked.insert(symbol.to_uppercase());
    }

    /// Unlists `symbol`, if listed.
    pub fn remove(&mut self, symbol: &str) {
        self.blocked.remove(&symbol.to_uppercase());
    }

    /// Replaces the whole list.
    pub fn replace<I, S>(&mut self, symbols: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        *self = Self::new(symbols);
    }

    /// The listed symbols, sorted.
    pub fn symbols(&self) -> impl Iterator<Item = &str> {
        self.blocked.iter().map(String::as_str)
    }

    /// How many symbols are listed.
    #[must_use]
    pub fn len(&self) -> usize {
        self.blocked.len()
    }

    /// Whether the list is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blocked.is_empty()
    }
}
