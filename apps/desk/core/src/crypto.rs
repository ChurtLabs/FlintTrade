//! What the Crypto widget works out and sends: the perpetual futures held in
//! Practice, and an order in one. No Live order leaves from here.
//!
//! These contracts have no instrument id of FlintTrade's and no price in the
//! desk's stream: the engine reads both from the exchange when it places the
//! order. So the order is its own kind, and passes its own part of the gate
//! ([`crate::order_gate::crypto_gate`]).

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Product, Side};
use flinttrade_core::practice::crypto::EXCHANGE;
use flinttrade_view::engine::{PracticeOrder, PracticeOrders, PracticePositions};
use serde_json::json;

/// Contracts of one future held in Practice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    /// `BTCUSD`.
    pub symbol: String,
    /// How many, below zero when sold.
    pub net: i64,
    /// What each was worth when opened, in rupees.
    pub entry: Decimal,
    /// The margin each blocks.
    pub margin: Option<Decimal>,
    /// Profit or loss on them now, in rupees.
    pub pnl: Decimal,
}

impl Held {
    /// How many, whichever way.
    #[must_use]
    pub const fn count(&self) -> u64 {
        self.net.unsigned_abs()
    }

    /// The side they were opened on.
    #[must_use]
    pub const fn side(&self) -> Side {
        if self.net > 0 { Side::Buy } else { Side::Sell }
    }
}

/// The perpetuals in `positions`.
#[must_use]
pub fn held(positions: Option<&PracticePositions>) -> Vec<Held> {
    let positions = positions.map_or(&[][..], |held| held.positions.as_slice());
    let mut held: Vec<Held> = positions
        .iter()
        .filter(|p| p.exchange == EXCHANGE && p.net_qty != 0)
        .map(|p| Held {
            symbol: p.symbol.clone(),
            net: p.net_qty,
            entry: p.avg_price,
            margin: p.unit_margin,
            pnl: p.unrealised_pnl,
        })
        .collect();
    held.sort_by(|one, other| one.symbol.cmp(&other.symbol));
    held
}

/// The orders in `now` that ended a liquidated position and were not there
/// `before`, oldest first.
#[must_use]
pub fn liquidations<'a>(
    before: &PracticeOrders,
    now: &'a PracticeOrders,
) -> Vec<&'a PracticeOrder> {
    let known = |order: &PracticeOrder| before.orders.iter().any(|b| b.order_id == order.order_id);
    let fresh = now.orders.iter().rev();
    fresh
        .filter(|order| order.liquidated() && !known(order))
        .collect()
}

/// The contracts typed in the box; `None` for anything but a whole number
/// above zero.
#[must_use]
pub fn read_count(text: &str) -> Option<u32> {
    let text = text.trim();
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    digits
        .then(|| text.parse().ok())
        .flatten()
        .filter(|count| *count > 0)
}

/// A market order for a perpetual future.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CryptoOrder {
    /// `BTCUSD`.
    pub symbol: String,
    /// Buy or sell.
    pub side: Side,
    /// How many contracts.
    pub contracts: u64,
    /// How many times its margin the position is worth; `None` for one that
    /// only closes.
    pub leverage: Option<u32>,
    /// The mark price it was made at, in dollars, for the notice.
    pub price: Decimal,
}

impl CryptoOrder {
    /// The order that ends `held` at about `price`.
    #[must_use]
    pub fn closing(held: &Held, price: Decimal) -> Self {
        Self {
            symbol: held.symbol.clone(),
            side: match held.side() {
                Side::Buy => Side::Sell,
                Side::Sell => Side::Buy,
            },
            contracts: held.count(),
            leverage: None,
            price,
        }
    }

    /// Whether it only closes what is held: no halt holds it.
    #[must_use]
    pub const fn closes(&self) -> bool {
        self.leverage.is_none()
    }

    /// The JSON body the engine's place route reads.
    #[must_use]
    pub fn body(&self) -> Vec<u8> {
        let mut body = json!({
            "symbol": self.symbol,
            "exchange": EXCHANGE,
            "action": self.side.code(),
            "quantity": self.contracts,
            "product": Product::Nrml.code(),
            "order_type": "MARKET",
            "price": "0",
        });
        if let Some(leverage) = self.leverage {
            body["leverage"] = json!(leverage);
        } else {
            body["exit_only"] = json!(true);
        }
        serde_json::to_vec(&body).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("number")
    }

    #[test]
    fn what_is_held_is_ended_by_its_opposite() {
        let row = |symbol: &str, exchange: &str, net: i64| {
            json!({
                "symbol": symbol, "exchange": exchange, "product": "NRML", "net_qty": net,
                "avg_price": 8500.0, "realised_pnl": 0.0, "unrealised_pnl": -12.5,
                "updated_at": "", "unit_margin": "850",
            })
        };
        let positions: PracticePositions = serde_json::from_value(json!({"positions": [
            row("SOLUSD", "CRYPTO", -3), row("BTCUSD", "CRYPTO", 5),
            row("ETHUSD", "CRYPTO", 0), row("NIFTY27JAN27FUT", "NFO", 65),
        ]}))
        .expect("positions");
        let held = held(Some(&positions));
        let symbols: Vec<_> = held.iter().map(|held| held.symbol.as_str()).collect();
        assert_eq!(symbols, ["BTCUSD", "SOLUSD"]);
        assert_eq!(held[0].margin, Some(d("850")));
        let order = CryptoOrder::closing(&held[1], d("150"));
        assert_eq!((order.side, order.contracts), (Side::Buy, 3));
        let body: serde_json::Value = serde_json::from_slice(&order.body()).expect("json");
        assert_eq!(body["exit_only"], true);
        assert!(body.get("leverage").is_none());
    }

    #[test]
    fn a_liquidation_is_told_once() {
        let row = |id: &str, strategy: &str| {
            json!({
                "order_id": id, "symbol": "ETHUSD", "exchange": "CRYPTO", "action": "SELL",
                "quantity": 50, "price": 0, "order_type": "MARKET", "product": "NRML",
                "status": "COMPLETE", "filled_qty": 50, "avg_fill_px": 2482.88,
                "strategy": strategy, "created_at": "2026-12-30T09:17:13Z",
            })
        };
        let read = |rows: Vec<serde_json::Value>| -> PracticeOrders {
            serde_json::from_value(json!({ "orders": rows })).expect("orders")
        };
        let before = read(vec![row("b", "LIQUIDATED"), row("a", "manual")]);
        let now = read(vec![
            row("e", "LIQUIDATED"),
            row("d", "manual"),
            row("c", "LIQUIDATED"),
            row("b", "LIQUIDATED"),
            row("a", "manual"),
        ]);
        let ids: Vec<_> = liquidations(&before, &now)
            .iter()
            .map(|order| order.order_id.as_str())
            .collect();
        assert_eq!(ids, ["c", "e"]);
        assert!(liquidations(&now, &now).is_empty());
        // The day's list says it too, for whoever looks later.
        let rows = flinttrade_view::practice::order_rows(&now);
        assert_eq!((rows[0].status, rows[1].status), ("Liquidated", "Complete"));
    }

    #[test]
    fn an_order_carries_its_leverage() {
        let order = CryptoOrder {
            symbol: "BTCUSD".to_owned(),
            side: Side::Sell,
            contracts: 7,
            leverage: Some(5),
            price: d("100000"),
        };
        let body: serde_json::Value = serde_json::from_slice(&order.body()).expect("json");
        assert_eq!(
            body,
            json!({"symbol": "BTCUSD", "exchange": "CRYPTO", "action": "SELL", "quantity": 7,
                "product": "NRML", "order_type": "MARKET", "price": "0", "leverage": 5})
        );
        assert!(!order.closes());
    }

    #[test]
    fn only_a_whole_number_is_a_count() {
        assert_eq!(read_count(" 12 "), Some(12));
        for not in ["", "0", "1.5", "-2", "two", "99999999999"] {
            assert_eq!(read_count(not), None, "{not}");
        }
    }
}
