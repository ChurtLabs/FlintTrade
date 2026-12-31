//! Price alerts: the prices the user waits for, and what is said when one
//! comes.
//!
//! The engine keeps them and looks at the prices for as long as it runs
//! ([`crate::engine::route::PRICE_ALERTS`]); a client lists them, and says a
//! reached one once. None of them places an order.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::crypto::EXCHANGE as CRYPTO;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::words::price_alerts as w;
use crate::{crypto, en_in};

/// The engine's answer, inside an [`Answer`](crate::engine::Answer): the
/// newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct PriceAlertList {
    /// Every alert kept.
    pub alerts: Vec<PriceAlert>,
}

/// One alert.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PriceAlert {
    /// Its number, never used again.
    pub id: u64,
    /// The exchange segment.
    pub exchange: String,
    /// The symbol as the exchange writes it.
    pub symbol: String,
    /// The price waited for: rupees, or dollars a coin for a crypto future.
    pub price: Decimal,
    /// The price is to rise to it; else to fall to it.
    pub rises: bool,
    /// When it was reached; `None` while it waits.
    #[serde(default)]
    pub reached: Option<Reached>,
    /// Whether its price can be had now; `None` before the engine looked.
    #[serde(default)]
    pub watched: Option<bool>,
}

/// When an alert's price came, and what it was.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Reached {
    /// When.
    pub at: IstDateTime,
    /// The price then.
    pub price: Decimal,
}

/// A change to the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlertChange {
    /// One more.
    Add {
        /// The exchange segment.
        exchange: String,
        /// The symbol as the exchange writes it.
        symbol: String,
        /// FlintTrade's id for its live prices; none for a crypto future.
        instrument: Option<String>,
        /// The price waited for.
        price: Decimal,
        /// The price is to rise to it; else to fall to it.
        rises: bool,
    },
    /// The one with this number goes.
    Remove(u64),
}

impl AlertChange {
    /// What is posted for it.
    #[must_use]
    pub fn body(&self) -> Value {
        match self {
            Self::Add {
                exchange,
                symbol,
                instrument,
                price,
                rises,
            } => json!({
                "exchange": exchange, "symbol": symbol, "instrument": instrument,
                "price": price.normalize().to_string(), "rises": rises,
            }),
            Self::Remove(id) => json!({ "id": id }),
        }
    }
}

/// Whether the price must rise from `now` to reach `price`; `None` when it is
/// there already.
#[must_use]
pub fn rises(now: Decimal, price: Decimal) -> Option<bool> {
    (now != price).then_some(price > now)
}

/// `price` as `exchange` writes it: dollars for a crypto future, else rupees,
/// with every figure it has.
#[must_use]
pub fn price_text(exchange: &str, price: Decimal) -> String {
    if exchange == CRYPTO {
        crypto::dollars_exact(price)
    } else {
        en_in::rupees(price, price.normalize().scale().max(2))
    }
}

impl PriceAlert {
    /// Whether it is for `symbol` on `exchange`.
    #[must_use]
    pub fn of(&self, exchange: &str, symbol: &str) -> bool {
        self.exchange == exchange && self.symbol.eq_ignore_ascii_case(symbol)
    }

    /// The price waited for, in words.
    #[must_use]
    pub fn target(&self) -> String {
        price_text(&self.exchange, self.price)
    }

    /// What is said once it is reached: which price, when, and what was
    /// waited for. `None` while it waits.
    #[must_use]
    pub fn said(&self) -> Option<String> {
        let reached = self.reached.as_ref()?;
        Some(w::said(
            &self.symbol,
            self.rises,
            &price_text(&self.exchange, reached.price),
            &en_in::date_time(reached.at),
            &self.target(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> PriceAlertList {
        serde_json::from_value(json!({"alerts": [
            {"id": 2, "exchange": "CRYPTO", "symbol": "BTCUSD", "instrument": null,
             "price": "100000", "rises": true, "created_at": "2026-12-30T21:00:00+05:30",
             "reached": {"at": "2026-12-31T03:10:00+05:30", "price": "100002.5"}, "watched": null},
            {"id": 1, "exchange": "NSE", "symbol": "ITC", "instrument": "NSE:1660",
             "price": "410.5", "rises": false, "created_at": "2026-12-30T21:00:00+05:30",
             "reached": null, "watched": false},
        ]}))
        .expect("alerts")
    }

    #[test]
    fn a_reached_one_says_the_price_and_the_time() {
        let list = list();
        let said = list.alerts[0].said().expect("reached");
        assert!(said.starts_with("BTCUSD rose to $100,002.50 on "), "{said}");
        assert!(
            said.contains("03:10") && said.contains("$100,000.00"),
            "{said}"
        );
        assert_eq!(list.alerts[1].said(), None);
        assert_eq!(list.alerts[1].target(), "₹410.50");
        assert_eq!(list.alerts[1].watched, Some(false));
    }

    #[test]
    fn which_way_the_price_must_go_comes_from_the_price_now() {
        let d = Decimal::from;
        assert_eq!(rises(d(100), d(101)), Some(true));
        assert_eq!(rises(d(100), d(99)), Some(false));
        assert_eq!(rises(d(100), d(100)), None);
        assert_eq!(
            price_text("CDS", "85.1275".parse().expect("price")),
            "₹85.1275"
        );
    }

    #[test]
    fn a_new_one_is_posted_with_its_price_as_text() {
        let add = AlertChange::Add {
            exchange: "NSE".to_owned(),
            symbol: "ITC".to_owned(),
            instrument: Some("NSE:1660".to_owned()),
            price: "410.50".parse().expect("price"),
            rises: true,
        };
        let body = add.body();
        assert_eq!(
            (&body["price"], &body["rises"]),
            (&json!("410.5"), &json!(true))
        );
        assert_eq!(AlertChange::Remove(4).body(), json!({"id": 4}));
    }
}
