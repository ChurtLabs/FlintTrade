//! A Practice order as the desk sends it, and what the engine's answer
//! means.
//!
//! The desk sends a Practice order to the engine's one place route,
//! `POST /api/v1/orders/place` ([`route::ORDER_PLACE`]), the route Live
//! orders use too. The engine decides by the session's signed mode claim,
//! never by what the desk asks for: in Practice it places the order in its
//! Practice account (the sandbox), simulated at the live price, and nothing
//! reaches a broker. Every request also says `X-FlintTrade-Mode: practice`,
//! which the engine checks against the signed claim and refuses when they
//! differ, so a session that has become Live is refused before anything is
//! sent ([`crate::engine::http::Request::practice_only`]).
//!
//! A [`Ticket`] is built only from the engine's own word: the contract the
//! engine named ([`Contract`]: FlintTrade's symbol, the segment and the
//! broker's lot) and the last price the engine streamed in the last 30
//! seconds. The future goes at market with that price marked as the live
//! price (`price_basis: ltp`); an option goes as a limit at that price,
//! since FlintTrade never sends a plain market order on an option, and
//! rests in the Practice account until a price reaches it, unless the live
//! price has already met it when it arrives. At the market
//! ([`Ticket::at_market`]) its limit is just past the best price instead,
//! so it fills at once. A share goes at market as the future does, one
//! share a lot, for the day (MIS) or for delivery (CNC). The quantity is the
//! lots times the lot. Prices go as exact decimal text.
//!
//! Limits move in the contract's own step, as the engine names it
//! ([`Contract::price_step`]). When it named none, a price goes as it came;
//! at the market, where the limit is the desk's own sum, the order gate
//! refuses a new order ([`Ticket::unpriced`]) and one that only closes a
//! position goes at the best price itself.
//!
//! [`read_answer`] turns the engine's answer into an [`Answer`]: placed
//! (filled or resting), refused with the engine's own sentence, or unknown
//! when the desk cannot tell whether the engine placed it.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Product, Side};
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};
use flinttrade_feed::model::InstrumentId;
use flinttrade_view::engine::{PracticePositions, route};
use serde::Serialize;

use crate::live::book::Contract;

/// The product a desk Practice order uses unless the user picks another:
/// intraday.
pub const PRODUCT: Product = Product::Mis;

/// The most characters of the engine's sentence the desk shows.
const MOST_WORDS: usize = 300;

/// How the order is priced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pricing {
    /// At market, filled at the live price sent with it.
    Market,
    /// A limit at the live price sent with it.
    Limit,
}

/// One Practice order, ready to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    /// FlintTrade's symbol for the contract.
    pub symbol: String,
    /// FlintTrade's id for its live prices: the engine watches them by it,
    /// and fills the order from them.
    pub instrument: InstrumentId,
    /// The exchange segment.
    pub exchange: &'static str,
    /// Buy or sell.
    pub side: Side,
    /// How many lots.
    pub lots: u32,
    /// Units in one lot.
    pub lot_size: u32,
    /// The product: intraday, or delivery for a share.
    pub product: Product,
    /// The step its prices move in, when the engine named one.
    pub price_step: Option<Decimal>,
    /// At market or a limit.
    pub pricing: Pricing,
    /// The live price it goes with: the market order's fill price, or the
    /// limit.
    pub price: Decimal,
    /// Why the user places it, in their own words, for the engine's decision
    /// model; empty when they wrote none. The desk never writes one itself.
    pub note: String,
    /// It only closes what the Practice account holds, as last read. The
    /// engine decides that for itself; the desk lets such an order through
    /// while new ones are stopped.
    pub closes: bool,
    /// It asked for the market, and its limit could not be worked out: the
    /// price step is not known.
    pub unpriced: bool,
}

/// How far past the best price the Market button's limit goes: 1%, and no
/// less than two price steps.
const PAST_BEST: Decimal = Decimal::from_parts(1, 0, 0, false, 2);

/// The Market button's limit on `side` when `best` is the best price on the
/// other side of the book: just past it, on a whole `step`, so it fills at
/// once unless the price runs away. FlintTrade sends no plain market order on
/// an option. `None` when `step` is no step or the price is too large.
#[must_use]
pub fn market_limit(side: Side, best: Decimal, step: Decimal) -> Option<Decimal> {
    let past = (best * PAST_BEST).max(step + step);
    let (limit, way) = match side {
        Side::Buy => (best + past, TickRounding::Up),
        Side::Sell => (best - past, TickRounding::Down),
    };
    round_to_tick(limit, step, way)
        .ok()
        .map(|limit| limit.max(step))
}

/// The body the engine reads.
#[derive(Serialize)]
struct Body<'a> {
    symbol: &'a str,
    exchange: &'a str,
    action: &'a str,
    quantity: u64,
    lot_size: u32,
    product: &'a str,
    order_type: &'a str,
    price: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    price_basis: Option<&'a str>,
    instrument: String,
    #[serde(skip_serializing_if = "str::is_empty")]
    note: &'a str,
}

impl Ticket {
    /// `lots` lots of `contract` on `side` at `price`, the contract's last
    /// live price. A limit moves to the nearest whole price step.
    #[must_use]
    pub fn new(contract: &Contract, side: Side, lots: u32, price: Decimal) -> Self {
        let price = contract
            .price_step
            .filter(|_| contract.option)
            .and_then(|step| {
                round_to_tick(price, step, TickRounding::Nearest)
                    .ok()
                    .map(|on| on.max(step))
            })
            .unwrap_or(price);
        Self {
            symbol: contract.symbol.clone(),
            instrument: contract.instrument.clone(),
            exchange: contract.exchange,
            side,
            lots,
            lot_size: contract.lot_size,
            product: PRODUCT,
            price_step: contract.price_step,
            pricing: if contract.option {
                Pricing::Limit
            } else {
                Pricing::Market
            },
            price,
            note: String::new(),
            closes: false,
            unpriced: false,
        }
    }

    /// The same ticket for `product`.
    #[must_use]
    pub const fn for_product(mut self, product: Product) -> Self {
        self.product = product;
        self
    }

    /// The ticket at the market: a limit just past `best`, the best price on
    /// the other side of the book, in place of one at the live price. With no
    /// price step known it is at `best` itself and [`Self::unpriced`].
    #[must_use]
    pub fn at_market(mut self, best: Decimal) -> Self {
        if self.pricing == Pricing::Limit {
            let limit = self
                .price_step
                .and_then(|step| market_limit(self.side, best, step));
            self.unpriced = limit.is_none();
            self.price = limit.unwrap_or(best);
        }
        self
    }

    /// The ticket, marked as one that only closes when `held`, the open
    /// Practice positions, has one on the other side at least as large as
    /// this and the `unread` lots already sent that `held` may not show.
    #[must_use]
    pub fn against(mut self, held: Option<&PracticePositions>, unread: u32) -> Self {
        let unread = u64::from(unread) * u64::from(self.lot_size);
        let quantity = i64::try_from(self.quantity().saturating_add(unread)).unwrap_or(i64::MAX);
        self.closes = held.is_some_and(|held| {
            held.positions.iter().any(|open| {
                let other_side = match self.side {
                    Side::Buy => open.net_qty < 0,
                    Side::Sell => open.net_qty > 0,
                };
                other_side
                    && open.symbol == self.symbol
                    && open.exchange == self.exchange
                    && open.product == self.product.code()
                    && open.net_qty.saturating_abs() >= quantity
            })
        });
        self
    }

    /// Units: the lots times the lot.
    #[must_use]
    pub fn quantity(&self) -> u64 {
        u64::from(self.lots) * u64::from(self.lot_size)
    }

    /// The JSON body for [`route::ORDER_PLACE`].
    #[must_use]
    pub fn body(&self) -> Vec<u8> {
        let (order_type, price_basis) = match self.pricing {
            Pricing::Market => ("MARKET", Some("ltp")),
            Pricing::Limit => ("LIMIT", None),
        };
        let body = Body {
            symbol: &self.symbol,
            instrument: self.instrument.to_string(),
            exchange: self.exchange,
            action: self.side.code(),
            quantity: self.quantity(),
            lot_size: self.lot_size,
            product: self.product.code(),
            order_type,
            price: self.price.to_string(),
            price_basis,
            note: &self.note,
        };
        serde_json::to_vec(&body).unwrap_or_default()
    }
}

/// What the engine did with an order the desk sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Placed in the Practice account: filled, or resting at its limit.
    Placed {
        /// The Practice order's id.
        order_id: String,
        /// Whether it rests unfilled at its limit.
        resting: bool,
        /// What the decision model warned about, or empty. The order is
        /// placed either way.
        warning: String,
    },
    /// Refused by the engine, in its own words. Nothing was placed.
    Refused(String),
    /// The engine did not answer, or the desk cannot read whether it placed
    /// the order: check Practice orders before trying again.
    Unknown,
}

#[derive(serde::Deserialize)]
struct Placed {
    #[serde(default)]
    order_id: String,
    #[serde(default)]
    status: String,
    /// The order's own status, where the engine's Rust route puts it.
    order_status: Option<String>,
    #[serde(default)]
    decision_model: serde_json::Value,
    #[serde(default)]
    one_percent_move: serde_json::Value,
}

#[derive(serde::Deserialize)]
struct Refusal {
    #[serde(default)]
    status: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    order_outcome: Option<String>,
}

/// The engine's sentence, kept short and on one line.
fn plain(message: &str) -> String {
    let line: String = message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MOST_WORDS)
        .collect();
    line.trim().to_owned()
}

/// What an answer with `status` and `body` from [`route::ORDER_PLACE`]
/// means. `None` when the answer says the session has ended (401): nothing
/// was placed, and the desk signs out.
#[must_use]
pub fn read_answer(status: u16, body: &[u8]) -> Option<Answer> {
    if status == 401 {
        return None;
    }
    if status == 200 {
        let Ok(placed) = serde_json::from_slice::<Placed>(body) else {
            return Some(Answer::Unknown);
        };
        let order_id = placed.order_id.trim().to_owned();
        // The decision model's, then what a 1% move could lose.
        let warning = [&placed.decision_model, &placed.one_percent_move]
            .iter()
            .filter_map(|part| part["warning"].as_str().map(plain))
            .collect::<Vec<_>>()
            .join(" ");
        let standing = placed.order_status.unwrap_or(placed.status);
        return Some(match standing.trim().to_ascii_uppercase().as_str() {
            _ if order_id.is_empty() => Answer::Unknown,
            "COMPLETE" => Answer::Placed {
                order_id,
                resting: false,
                warning,
            },
            "PENDING" | "OPEN" => Answer::Placed {
                order_id,
                resting: true,
                warning,
            },
            _ => Answer::Unknown,
        });
    }
    let refusal = serde_json::from_slice::<Refusal>(body).ok();
    Some(match refusal {
        // The engine says it cannot tell either.
        Some(r) if r.order_outcome.as_deref() == Some("unknown") => Answer::Unknown,
        // A refusal the engine wrote before placing anything: a 4xx, or its
        // 503 for a broker that is not connected, in its own words.
        Some(r)
            if ((400..500).contains(&status) || status == 503)
                && r.status == "error"
                && !r.message.trim().is_empty() =>
        {
            Answer::Refused(plain(&r.message))
        }
        // Anything else may have been placed: a 500, a gateway timeout, a
        // 503 without the engine's words, and every 502. The host answers
        // 502 when the engine's answer does not reach it, which can be after
        // the engine took the order, and the engine's own 502 is a broker
        // fault that can come after placing.
        _ => Answer::Unknown,
    })
}

/// The route the desk sends Practice orders to.
pub const ROUTE: &str = route::ORDER_PLACE;

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    fn future() -> Contract {
        Contract {
            symbol: "NIFTY29DEC26FUT".to_owned(),
            exchange: "NFO",
            lot_size: 75,
            option: false,
            instrument: "NFO:49229".parse().expect("id"),
            price_step: "0.05".parse().ok(),
        }
    }

    fn call() -> Contract {
        Contract {
            symbol: "NIFTY22DEC2624000CE".to_owned(),
            exchange: "NFO",
            lot_size: 75,
            option: true,
            instrument: "NFO:50110".parse().expect("id"),
            price_step: "0.05".parse().ok(),
        }
    }

    fn json(ticket: &Ticket) -> serde_json::Value {
        serde_json::from_slice(&ticket.body()).expect("json")
    }

    /// The same bodies `packages/core/core/tests/test_desk_practice_place.py`
    /// sends to the engine's place route, which places them in Practice.
    #[test]
    fn bodies_are_what_the_engine_reads() {
        let fut = Ticket::new(&future(), Side::Buy, 1, d("24012.50"));
        assert_eq!(fut.quantity(), 75);
        assert_eq!(
            json(&fut),
            serde_json::json!({
                "symbol": "NIFTY29DEC26FUT",
                "exchange": "NFO",
                "action": "BUY",
                "quantity": 75,
                "lot_size": 75,
                "product": "MIS",
                "order_type": "MARKET",
                "price": "24012.50",
                "price_basis": "ltp",
                "instrument": "NFO:49229",
            })
        );
        let opt = Ticket::new(&call(), Side::Buy, 1, d("112.35"));
        assert_eq!(opt.pricing, Pricing::Limit);
        assert_eq!(
            json(&opt),
            serde_json::json!({
                "symbol": "NIFTY22DEC2624000CE",
                "exchange": "NFO",
                "action": "BUY",
                "quantity": 75,
                "lot_size": 75,
                "product": "MIS",
                "order_type": "LIMIT",
                "price": "112.35",
                "instrument": "NFO:50110",
            })
        );
        // Lots times the lot, a sell, and the price exactly as streamed.
        let many = Ticket::new(&call(), Side::Sell, 500, d("0.05"));
        let body = json(&many);
        assert_eq!(body["quantity"], 37_500);
        assert_eq!(body["action"], "SELL");
        assert_eq!(body["price"], "0.05");
        assert_eq!(ROUTE, "/api/v1/orders/place");
    }

    #[test]
    fn a_body_carries_the_users_note_and_leaves_an_empty_one_out() {
        let mut ticket = Ticket::new(&call(), Side::Buy, 1, d("112.35"));
        assert!(json(&ticket).get("note").is_none());
        ticket.note = "Breakout above the day's high on volume.".to_owned();
        assert_eq!(
            json(&ticket)["note"],
            "Breakout above the day's high on volume."
        );
    }

    #[test]
    fn a_body_never_names_a_mode_account_or_broker() {
        let text =
            String::from_utf8(Ticket::new(&future(), Side::Sell, 3, d("1")).body()).expect("utf8");
        for word in ["mode", "live", "broker", "account", "variety", "strategy"] {
            assert!(!text.to_lowercase().contains(word), "{word}");
        }
    }

    #[test]
    fn answers_read_as_placed_refused_or_unknown() {
        let placed = br#"{"order_id": "SB-1", "status": "COMPLETE", "message": "filled"}"#;
        assert_eq!(
            read_answer(200, placed),
            Some(Answer::Placed {
                order_id: "SB-1".to_owned(),
                resting: false,
                warning: String::new(),
            })
        );
        let resting = br#"{"order_id": "SB-2", "status": "PENDING"}"#;
        assert_eq!(
            read_answer(200, resting),
            Some(Answer::Placed {
                order_id: "SB-2".to_owned(),
                resting: true,
                warning: String::new(),
            })
        );
        // The decision model's warning comes with the order it is about.
        let warned = br#"{"order_id": "SB-3", "status": "PENDING",
            "decision_model": {"warning": "Decision model: note shows tilt or revenge."}}"#;
        assert_eq!(
            read_answer(200, warned),
            Some(Answer::Placed {
                order_id: "SB-3".to_owned(),
                resting: true,
                warning: "Decision model: note shows tilt or revenge.".to_owned(),
            })
        );
        // One the desk cannot read changes nothing about the order.
        // The engine's Rust route puts the order's own status beside "success".
        let rust = br#"{"status": "success", "order_id": "7", "order_status": "PENDING",
            "price": "118", "decision_model": {"warning": "Decision model is down."}}"#;
        assert_eq!(
            read_answer(200, rust),
            Some(Answer::Placed {
                order_id: "7".to_owned(),
                resting: true,
                warning: "Decision model is down.".to_owned(),
            })
        );
        let both = br#"{"status": "success", "order_id": "9", "order_status": "COMPLETE",
            "decision_model": {"warning": "Decision model is down."},
            "one_percent_move": {"warning": "A 1% move against you could lose."}}"#;
        assert!(matches!(
            read_answer(200, both),
            Some(Answer::Placed { warning, .. })
                if warning == "Decision model is down. A 1% move against you could lose."
        ));
        let filled = br#"{"status": "success", "order_id": "8", "order_status": "COMPLETE"}"#;
        assert_eq!(
            read_answer(200, filled),
            Some(Answer::Placed {
                order_id: "8".to_owned(),
                resting: false,
                warning: String::new(),
            })
        );
        let odd = br#"{"order_id": "SB-4", "status": "PENDING", "decision_model": 3}"#;
        assert!(matches!(
            read_answer(200, odd),
            Some(Answer::Placed { warning, .. }) if warning.is_empty()
        ));
        // A 200 the desk cannot read, or with no id, may still be placed.
        for body in [&b"{}"[..], b"not json", br#"{"status": "COMPLETE"}"#] {
            assert_eq!(read_answer(200, body), Some(Answer::Unknown));
        }
        // The engine's refusals, in its own words.
        let refused = br#"{"status": "error", "message": "Insufficient capital: need 1.00"}"#;
        for status in [400, 403, 409, 429, 503] {
            assert_eq!(
                read_answer(status, refused),
                Some(Answer::Refused(
                    "Insufficient capital: need 1.00".to_owned()
                ))
            );
        }
        // The session ended: nothing placed, and the desk signs out.
        assert_eq!(read_answer(401, refused), None);
        // A 502 may come after the engine took the order: the host's own
        // (its answer lost on the way back) and the engine's (a broker
        // fault) alike. So may a 503 without the engine's words.
        let host = br#"{"message":"Backend unavailable","status":"error"}"#;
        assert_eq!(read_answer(502, host), Some(Answer::Unknown));
        assert_eq!(read_answer(502, refused), Some(Answer::Unknown));
        assert_eq!(read_answer(502, b"Bad Gateway"), Some(Answer::Unknown));
        assert_eq!(
            read_answer(503, b"Service Unavailable"),
            Some(Answer::Unknown)
        );
        assert_eq!(read_answer(503, b"{}"), Some(Answer::Unknown));
        // The engine says the outcome is unknown, or it broke, or the host
        // gave up waiting: unknown.
        let unknown = br#"{"status": "error", "order_outcome": "unknown", "message": "x"}"#;
        assert_eq!(read_answer(500, unknown), Some(Answer::Unknown));
        assert_eq!(read_answer(400, unknown), Some(Answer::Unknown));
        assert_eq!(read_answer(500, b""), Some(Answer::Unknown));
        assert_eq!(read_answer(504, refused), Some(Answer::Unknown));
        assert_eq!(read_answer(400, b"{}"), Some(Answer::Unknown));
        // A long or broken sentence is kept short and on one line.
        let long = format!(
            r#"{{"status": "error", "message": "a\nb{}"}}"#,
            "c".repeat(900)
        );
        let Some(Answer::Refused(text)) = read_answer(400, long.as_bytes()) else {
            panic!("refused");
        };
        assert!(text.starts_with("a b"));
        assert_eq!(text.chars().count(), 300);
    }

    #[::core::prelude::v1::test]
    fn the_market_button_sends_a_limit_just_past_the_best_price() {
        for (side, best, limit) in [
            (Side::Buy, "118", "119.20"),
            (Side::Sell, "118", "116.80"),
            (Side::Buy, "2.05", "2.15"),
            (Side::Sell, "2.05", "1.95"),
            (Side::Sell, "0.05", "0.05"),
        ] {
            assert_eq!(
                market_limit(side, d(best), d("0.05")),
                Some(d(limit)),
                "{side:?} {best}"
            );
        }
        // On the contract's own step, whatever it is.
        assert_eq!(
            market_limit(Side::Buy, d("118"), d("0.10")),
            Some(d("119.20"))
        );
        assert_eq!(
            market_limit(Side::Buy, d("118.50"), d("0.10")),
            Some(d("119.70"))
        );
        assert_eq!(
            market_limit(Side::Sell, d("2.05"), d("0.01")),
            Some(d("2.02"))
        );
        assert_eq!(market_limit(Side::Buy, d("118"), d("0")), None);
        let option = Ticket::new(&call(), Side::Buy, 1, d("117")).at_market(d("118"));
        assert_eq!(json(&option)["order_type"], "LIMIT");
        assert_eq!(json(&option)["price"], "119.20");
        // The future already goes at market.
        let future = Ticket::new(&future(), Side::Buy, 1, d("24000")).at_market(d("24001"));
        assert_eq!(future.price, d("24000"));
        assert!(!future.unpriced);
    }

    #[::core::prelude::v1::test]
    fn with_no_step_known_a_price_goes_as_it_came() {
        let unknown = Contract {
            price_step: None,
            ..call()
        };
        let at_live = Ticket::new(&unknown, Side::Buy, 1, d("117.03"));
        assert_eq!((at_live.price, at_live.unpriced), (d("117.03"), false));
        let at_market = at_live.at_market(d("118.02"));
        assert_eq!((at_market.price, at_market.unpriced), (d("118.02"), true));
        // With one, a limit moves onto it.
        let coarse = Contract {
            price_step: Some(d("0.10")),
            ..call()
        };
        assert_eq!(
            Ticket::new(&coarse, Side::Buy, 1, d("117.03")).price,
            d("117.00")
        );
    }

    #[::core::prelude::v1::test]
    fn a_share_goes_by_its_code_intraday_or_for_delivery() {
        let share = Contract {
            symbol: "ITC".to_owned(),
            exchange: "NSE",
            lot_size: 1,
            option: false,
            instrument: "NSE:INE154A01025".parse().expect("id"),
            price_step: Some(d("0.05")),
        };
        let day = Ticket::new(&share, Side::Buy, 40, d("263.45"));
        let sent = json(&day);
        for (key, value) in [
            ("symbol", "ITC"),
            ("exchange", "NSE"),
            ("product", "MIS"),
            ("order_type", "MARKET"),
            ("price_basis", "ltp"),
            ("price", "263.45"),
        ] {
            assert_eq!(sent[key], value, "{key}");
        }
        assert_eq!(sent["quantity"], 40);
        assert_eq!(sent["lot_size"], 1);
        let keep = day.for_product(Product::Cnc);
        assert_eq!(json(&keep)["product"], "CNC");
        // A delivery sale closes shares held for delivery, not the day's.
        let held = |product: &str| -> PracticePositions {
            serde_json::from_value(serde_json::json!({
                "positions": [{
                    "symbol": "ITC", "exchange": "NSE", "product": product,
                    "net_qty": 40, "avg_price": "250", "realised_pnl": "0",
                    "unrealised_pnl": "0", "updated_at": "",
                }],
            }))
            .expect("positions")
        };
        let sale = Ticket::new(&share, Side::Sell, 40, d("263.45")).for_product(Product::Cnc);
        assert!(sale.clone().against(Some(&held("CNC")), 0).closes);
        assert!(!sale.against(Some(&held("MIS")), 0).closes);
    }

    #[::core::prelude::v1::test]
    fn a_second_exit_counts_the_one_already_sent() {
        let held: PracticePositions = serde_json::from_value(serde_json::json!({
            "positions": [{
                "symbol": "NIFTY29DEC26FUT", "exchange": "NFO", "product": PRODUCT.code(),
                "net_qty": 150, "avg_price": "100", "realised_pnl": "0",
                "unrealised_pnl": "0", "updated_at": "",
            }],
        }))
        .expect("positions");
        let exit = Ticket::new(&future(), Side::Sell, 1, d("100"));
        assert_eq!(exit.quantity(), 75);
        assert!(exit.clone().against(Some(&held), 0).closes);
        assert!(exit.clone().against(Some(&held), 1).closes);
        assert!(
            !exit.against(Some(&held), 2).closes,
            "it would open a short"
        );
    }
}
