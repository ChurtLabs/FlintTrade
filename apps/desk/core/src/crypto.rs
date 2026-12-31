//! What the Crypto widget works out and sends: the perpetual futures held in
//! Practice, and an order in one. No Live order leaves from here.
//!
//! These contracts have no instrument id of FlintTrade's and no price in the
//! desk's stream: the engine reads both from the exchange when it places the
//! order. So the order is its own kind, and passes its own part of the gate
//! ([`crate::order_gate::crypto_gate`]).

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Product, Side};
use flinttrade_core::practice::PracticeStatus;
use flinttrade_core::practice::crypto::{EXCHANGE, rupees};
use flinttrade_view::engine::{PracticeOrder, PracticeOrders, PracticePositions};
use flinttrade_view::words::crypto as w;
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

/// The price typed in the box, in dollars; `None` for anything but a number
/// above zero.
#[must_use]
pub fn read_price(text: &str) -> Option<Decimal> {
    let text = text.trim().trim_start_matches('$').replace(',', "");
    let price: Decimal = text.parse().ok()?;
    (price > Decimal::ZERO).then_some(price)
}

/// Whether an order goes now or waits for a price.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// Now, at the market.
    #[default]
    Market,
    /// At its price or better.
    Limit,
    /// At the market, once its price is reached.
    Stop,
}

impl Kind {
    /// All three.
    pub const ALL: [Self; 3] = [Self::Market, Self::Limit, Self::Stop];

    /// The exchange's code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Market => "MARKET",
            Self::Limit => "LIMIT",
            Self::Stop => "SL-M",
        }
    }

    /// In words.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Market => w::MARKET,
            Self::Limit => w::LIMIT,
            Self::Stop => w::STOP,
        }
    }

    /// Whether an order on `side` at `price` can be sent while the mark price
    /// is `mark`: a stop goes on the far side of it, or it would go at once.
    #[must_use]
    pub fn takes(self, side: Side, price: Decimal, mark: Decimal) -> bool {
        match (self, side) {
            (Self::Stop, Side::Buy) => price > mark,
            (Self::Stop, Side::Sell) => price < mark,
            _ => true,
        }
    }
}

/// An order for a perpetual that waits in Practice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    /// The order's id.
    pub id: String,
    /// `BTCUSD`.
    pub symbol: String,
    /// `BUY` or `SELL`.
    pub action: String,
    /// How many contracts.
    pub contracts: i64,
    /// Limit or stop.
    pub kind: Kind,
    /// Its price a contract, in rupees.
    pub rupees: Decimal,
}

/// The perpetuals' orders in `orders` that still wait, the newest first.
#[must_use]
pub fn waiting(orders: Option<&PracticeOrders>) -> Vec<Waiting> {
    let orders = orders.map_or(&[][..], |orders| orders.orders.as_slice());
    let waits = |o: &&PracticeOrder| {
        o.exchange == EXCHANGE
            && PracticeStatus::from_code(&o.status) == Ok(PracticeStatus::Pending)
    };
    let read = |o: &PracticeOrder| Waiting {
        id: o.order_id.clone(),
        symbol: o.symbol.clone(),
        action: o.action.clone(),
        contracts: o.quantity,
        kind: if o.trigger_price > Decimal::ZERO {
            Kind::Stop
        } else {
            Kind::Limit
        },
        rupees: if o.trigger_price > Decimal::ZERO {
            o.trigger_price
        } else {
            o.price
        },
    };
    orders.iter().filter(waits).map(read).collect()
}

/// An order for a perpetual future.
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
    /// Now, or at a price.
    pub kind: Kind,
    /// Its price in dollars a coin; of a market order the mark price it was
    /// made at, for the notice.
    pub price: Decimal,
    /// The coins in a contract: the Practice account's prices are what a
    /// contract is worth in rupees.
    pub coins: Decimal,
}

impl CryptoOrder {
    /// The order that ends `held` now, at about `price`; a contract is `coins`.
    #[must_use]
    pub fn closing(held: &Held, price: Decimal, coins: Decimal) -> Self {
        Self {
            symbol: held.symbol.clone(),
            side: match held.side() {
                Side::Buy => Side::Sell,
                Side::Sell => Side::Buy,
            },
            contracts: held.count(),
            leverage: None,
            kind: Kind::Market,
            price,
            coins,
        }
    }

    /// The order as one that only closes when it is no larger than what is
    /// `held` on the other side: it can then open nothing, whatever filled
    /// meanwhile, and no halt holds it.
    #[must_use]
    pub fn against(mut self, held: Option<&Held>) -> Self {
        if held.is_some_and(|held| held.side() != self.side && self.contracts <= held.count()) {
            self.leverage = None;
        }
        self
    }

    /// The order's price a contract, in rupees; `None` when it has none.
    fn rupees(&self) -> Option<Decimal> {
        rupees(self.price, self.coins)
    }

    /// Whether it names a price it needs.
    #[must_use]
    pub fn priced(&self) -> bool {
        self.kind == Kind::Market || self.rupees().is_some()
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
            "order_type": self.kind.code(),
            "price": "0",
        });
        let price = json!(self.rupees().unwrap_or_default().to_string());
        match self.kind {
            Kind::Market => {}
            Kind::Limit => body["price"] = price,
            Kind::Stop => body["trigger_price"] = price,
        }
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
        let order = CryptoOrder::closing(&held[1], d("150"), d("1"));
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

    fn sale() -> CryptoOrder {
        CryptoOrder {
            symbol: "BTCUSD".to_owned(),
            side: Side::Sell,
            contracts: 7,
            leverage: Some(5),
            kind: Kind::Market,
            price: d("100000"),
            coins: d("0.001"),
        }
    }

    #[test]
    fn an_order_at_a_price_is_sent_in_rupees_a_contract() {
        let body = |kind| -> serde_json::Value {
            let order = CryptoOrder {
                kind,
                price: d("99000.5"),
                ..sale()
            };
            assert!(order.priced());
            serde_json::from_slice(&order.body()).expect("json")
        };
        let limit = body(Kind::Limit);
        assert_eq!(
            (&limit["order_type"], &limit["price"]),
            (&json!("LIMIT"), &json!("8415.0425"))
        );
        let stop = body(Kind::Stop);
        assert_eq!(
            (&stop["order_type"], &stop["price"]),
            (&json!("SL-M"), &json!("0"))
        );
        assert_eq!(stop["trigger_price"], "8415.0425");
        let none = CryptoOrder {
            kind: Kind::Limit,
            price: d("0"),
            ..sale()
        };
        assert!(!none.priced());
    }

    #[test]
    fn an_order_no_larger_than_what_is_held_only_closes() {
        let held = |net| Held {
            symbol: "BTCUSD".to_owned(),
            net,
            entry: d("8500"),
            margin: None,
            pnl: d("0"),
        };
        assert!(sale().against(Some(&held(7))).closes());
        for open in [Some(held(6)), Some(held(-20)), None] {
            assert!(!sale().against(open.as_ref()).closes(), "{open:?}");
        }
    }

    #[test]
    fn a_stop_goes_on_the_far_side_of_the_price() {
        let mark = d("100000");
        assert!(Kind::Stop.takes(Side::Buy, d("100001"), mark));
        assert!(Kind::Stop.takes(Side::Sell, d("99999"), mark));
        assert!(!Kind::Stop.takes(Side::Buy, mark, mark));
        assert!(!Kind::Stop.takes(Side::Sell, d("100001"), mark));
        assert!(Kind::Limit.takes(Side::Buy, d("100001"), mark));
    }

    #[test]
    fn the_orders_that_wait_are_listed_with_their_prices() {
        let row = |id: &str,
                   exchange: &str,
                   kind: &str,
                   price: &str,
                   trigger: &str,
                   status: &str| {
            json!({
                "order_id": id, "symbol": "BTCUSD", "exchange": exchange, "action": "SELL",
                "quantity": 5, "price": d(price), "trigger_price": d(trigger), "order_type": kind,
                "product": "NRML", "status": status, "created_at": "2026-12-30T09:17:13Z",
            })
        };
        let orders: PracticeOrders = serde_json::from_value(json!({"orders": [
            row("a", "CRYPTO", "LIMIT", "8600", "0", "PENDING"),
            row("b", "CRYPTO", "SL-M", "0", "8075.5", "PENDING"),
            row("c", "CRYPTO", "LIMIT", "8600", "0", "COMPLETE"),
            row("d", "NSE", "LIMIT", "8600", "0", "PENDING"),
        ]}))
        .expect("orders");
        let waits = waiting(Some(&orders));
        let seen: Vec<_> = waits
            .iter()
            .map(|one| (one.id.as_str(), one.kind, one.rupees))
            .collect();
        assert_eq!(
            seen,
            [
                ("a", Kind::Limit, d("8600")),
                ("b", Kind::Stop, d("8075.5"))
            ]
        );
        assert!(waiting(None).is_empty());
    }

    #[test]
    fn a_price_can_be_typed_as_it_is_shown() {
        assert_eq!(read_price(" $99,000.50 "), Some(d("99000.5")));
        for not in ["", "0", "-5", "ten", "1.2.3"] {
            assert_eq!(read_price(not), None, "{not}");
        }
    }

    #[test]
    fn an_order_carries_its_leverage() {
        let order = sale();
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
