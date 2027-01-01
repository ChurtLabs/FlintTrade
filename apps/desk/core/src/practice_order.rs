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
//! sent ([`crate::engine::http::Request::mode`]).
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
use flinttrade_core::codes::{Mode, Product, Side};
use flinttrade_core::orders::rules::stop_loss_limit_price;
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};
use flinttrade_feed::model::InstrumentId;
use flinttrade_view::engine::{PracticePositions, route};
use serde::Serialize;
use time::Date;

use crate::engine::client::AccountId;
use crate::exits::Exits;
use crate::live::book::Contract;

/// The product a desk Practice order uses unless the user picks another:
/// intraday.
pub const PRODUCT: Product = Product::Mis;
/// The product shares are kept in.
pub const DELIVERY: Product = Product::Cnc;

/// The most characters of the engine's sentence the desk shows.
const MOST_WORDS: usize = 300;

/// How the order is priced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pricing {
    /// At market, filled at the live price sent with it.
    Market,
    /// A limit at the live price sent with it.
    Limit,
    /// A stop: a limit just past the trigger, sent once the price reaches it.
    Stop,
}

/// What an order says about the larger one it is a part of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// The first part of an order for so many lots.
    First(u32),
    /// A later part of the order whose first part has this id.
    Of(String),
}

/// One order, ready to send.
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
    /// What sets a stop off.
    pub trigger: Option<Decimal>,
    /// Why the user places it, in their own words, for the engine's decision
    /// model; empty when they wrote none. The desk never writes one itself.
    pub note: String,
    /// It only closes what the Practice account holds, as last read. The
    /// engine decides that for itself; the desk lets such an order through
    /// while new ones are stopped.
    pub closes: bool,
    /// It is sent as one that only closes: the engine cuts it to what is
    /// open, and refuses it when nothing is.
    pub exit_only: bool,
    /// It asked for the market, and its limit could not be worked out: the
    /// price step is not known.
    pub unpriced: bool,
    /// The broker account a Live order goes to. `None` for the Practice
    /// account, so one never goes where the other belongs.
    pub account: Option<AccountId>,
    /// The stop-loss and target that go with it.
    pub exits: Exits,
    /// The larger Practice order it is a part of.
    pub part: Option<Part>,
}

/// How far past the best price the Market button's limit goes: 1%, and no
/// less than two price steps.
const PAST_BEST: Decimal = Decimal::from_parts(1, 0, 0, false, 2);

/// [`PAST_BEST`] for a share or a future in Live: 0.5%, as they trade in
/// larger amounts and closer together.
const PAST_BEST_CASH: Decimal = Decimal::from_parts(5, 0, 0, false, 3);

/// The Market button's limit on `side` when `best` is the best price on the
/// other side of the book: just past it, on a whole `step`, so it fills at
/// once unless the price runs away. FlintTrade sends no plain market order on
/// an option. `None` when `step` is no step or the price is too large.
#[must_use]
pub fn market_limit(side: Side, best: Decimal, step: Decimal) -> Option<Decimal> {
    limit_past(side, best, step, PAST_BEST)
}

/// Which way a limit the user set moves onto the price step: never to a
/// worse price than theirs, so down for a buy and up for a sell.
#[must_use]
pub const fn limit_way(side: Side) -> TickRounding {
    match side {
        Side::Buy => TickRounding::Down,
        Side::Sell => TickRounding::Up,
    }
}

/// `price` on a whole `step`, moved the given `way`, and no less than one
/// step; as it came with no step known.
fn on_step(price: Decimal, step: Option<Decimal>, way: TickRounding) -> Decimal {
    step.and_then(|step| round_to_tick(price, step, way).ok().map(|on| on.max(step)))
        .unwrap_or(price)
}

fn limit_past(side: Side, best: Decimal, step: Decimal, share: Decimal) -> Option<Decimal> {
    let past = (best * share).max(step + step);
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
    trigger_price: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    price_basis: Option<&'a str>,
    instrument: String,
    #[serde(skip_serializing_if = "str::is_empty")]
    note: &'a str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    exit_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    parts_total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    part_of: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    broker: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    account_id: Option<&'a str>,
}

/// The body the engine reads for an order with its exits. The account is
/// named beside the entry too, as the engine picks it from there.
#[derive(Serialize)]
struct WithExits<'a> {
    entry: Body<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stoploss: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trailing_sl: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop_gap: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    broker: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    account_id: Option<&'a str>,
}

impl Ticket {
    /// `lots` lots of `contract` on `side` at `price`, the contract's last
    /// live price. A limit moves to the nearest whole price step.
    #[must_use]
    pub fn new(contract: &Contract, side: Side, lots: u32, price: Decimal) -> Self {
        let step = contract.price_step.filter(|_| contract.option);
        let price = on_step(price, step, TickRounding::Nearest);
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
            trigger: None,
            note: String::new(),
            closes: false,
            exit_only: false,
            unpriced: false,
            account: None,
            exits: Exits::default(),
            part: None,
        }
    }

    /// `lots` lots of `contract` on `side` for the broker account `account`,
    /// in Live. Always a limit: `limit` when the user typed one; else, at the
    /// market, just past `best`; else the live price itself. It is moved to
    /// the contract's step where that is known, and with none known a market
    /// order goes at `best` itself.
    #[must_use]
    pub fn live(
        contract: &Contract,
        (side, lots): (Side, u32),
        account: &AccountId,
        limit: Option<Decimal>,
        (best, at_market): (Decimal, bool),
    ) -> Self {
        let past = if contract.option {
            PAST_BEST
        } else {
            PAST_BEST_CASH
        };
        let on_step = |price: Decimal, way| on_step(price, contract.price_step, way);
        let price = match (limit, contract.price_step) {
            (Some(limit), _) => on_step(limit, limit_way(side)),
            (None, Some(step)) if at_market => limit_past(side, best, step, past).unwrap_or(best),
            (None, _) => on_step(best, TickRounding::Nearest),
        };
        Self {
            pricing: Pricing::Limit,
            price,
            account: Some(account.clone()),
            ..Self::new(contract, side, lots, price)
        }
    }

    /// The mode it goes in, which the engine checks against the session's.
    #[must_use]
    pub const fn mode(&self) -> Mode {
        if self.account.is_some() {
            Mode::Live
        } else {
            Mode::Practice
        }
    }

    /// The same ticket with `exits`, moved to the contract's step.
    #[must_use]
    pub fn with_exits(mut self, exits: Exits) -> Self {
        self.exits = exits.on_step(self.price_step);
        self
    }

    /// Where it goes: the engine's one place route, or its route for an
    /// order with a stop-loss or a target.
    #[must_use]
    pub const fn route(&self) -> &'static str {
        if self.exits.is_none() {
            ROUTE
        } else {
            route::ORDER_BRACKET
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
    /// price step known it is at `best` itself and [`Self::unpriced`]; a
    /// commodity's option goes at `best`, as MCX's file names no step for it.
    #[must_use]
    pub fn at_market(mut self, best: Decimal) -> Self {
        if self.pricing == Pricing::Limit {
            let limit = self
                .price_step
                .and_then(|step| market_limit(self.side, best, step));
            self.unpriced = limit.is_none() && self.exchange != "MCX";
            self.price = limit.unwrap_or(best);
        }
        self
    }

    /// The ticket at `limit`, the user's own price, moved to the contract's
    /// step and never past theirs. It waits in the Practice account until a price reaches it.
    #[must_use]
    pub fn at_limit(mut self, limit: Decimal) -> Self {
        self.pricing = Pricing::Limit;
        self.price = on_step(limit, self.price_step, limit_way(self.side));
        self
    }

    /// The ticket as a stop set off at `trigger`, moved to the nearest whole
    /// step. Its limit lies past the trigger, as far as the exchange's rules
    /// of the day `on` let it, so a quick move does not leave it unfilled.
    /// [`Self::unpriced`] when that can't be worked out.
    #[must_use]
    pub fn at_stop(mut self, trigger: Decimal, on: Date) -> Self {
        let trigger = on_step(trigger, self.price_step, TickRounding::Nearest);
        let limit = self.price_step.and_then(|step| {
            stop_loss_limit_price(
                &self.symbol,
                self.exchange,
                self.side,
                trigger,
                "",
                self.product.code(),
                step,
                on,
            )
            .ok()
        });
        self.pricing = Pricing::Stop;
        self.unpriced = limit.is_none();
        self.price = limit.unwrap_or(trigger);
        self.trigger = Some(trigger);
        self
    }

    /// The same ticket as a part of a larger order.
    #[must_use]
    pub fn as_part(mut self, part: Option<Part>) -> Self {
        self.part = part;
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

    /// The JSON body for [`Self::route`].
    #[must_use]
    pub fn body(&self) -> Vec<u8> {
        let (order_type, price_basis) = match self.pricing {
            Pricing::Market => ("MARKET", Some("ltp")),
            Pricing::Limit => ("LIMIT", None),
            Pricing::Stop => ("SL", None),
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
            trigger_price: self.trigger.map(|trigger| trigger.to_string()),
            price_basis,
            note: &self.note,
            exit_only: self.exit_only,
            parts_total: match &self.part {
                Some(Part::First(lots)) => Some(u64::from(*lots) * u64::from(self.lot_size)),
                _ => None,
            },
            part_of: match &self.part {
                Some(Part::Of(first)) => Some(first),
                _ => None,
            },
            broker: self.account.as_ref().map(|a| a.adapter.as_str()),
            account_id: self.account.as_ref().map(|a| a.account.as_str()),
        };
        if self.exits.is_none() {
            return serde_json::to_vec(&body).unwrap_or_default();
        }
        let price = |price: Option<Decimal>| price.map(|price| price.to_string());
        let with = WithExits {
            stoploss: price(self.exits.stop),
            target: price(self.exits.target),
            trailing_sl: price(self.exits.trail),
            stop_gap: price(self.exits.stop_gap),
            broker: body.broker,
            account_id: body.account_id,
            entry: body,
        };
        serde_json::to_vec(&with).unwrap_or_default()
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
    /// The broker took a Live order. Whether it fills, its orders say.
    Accepted {
        /// The order's id at the broker.
        order_id: String,
        /// What the engine warned about, or empty.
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
    /// What went wrong with its stop or target after it was sent.
    #[serde(default)]
    warning: serde_json::Value,
    #[serde(default)]
    decision_model: serde_json::Value,
    #[serde(default)]
    one_percent_move: serde_json::Value,
    #[serde(default)]
    price_range: serde_json::Value,
    #[serde(default)]
    surveillance: serde_json::Value,
    #[serde(default)]
    delivery: serde_json::Value,
}

#[derive(serde::Deserialize)]
struct Refusal {
    #[serde(default)]
    status: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    order_outcome: Option<String>,
    #[serde(default)]
    dispatch_outcome: Option<String>,
    #[serde(default)]
    code: Option<String>,
}

impl Refusal {
    /// Its words, and where to put it right when the desk has a page for it.
    fn words(&self) -> String {
        let words = plain(&self.message);
        if self.code.as_deref() == Some("sell_approval_needed") {
            return format!("{words} {}", flinttrade_view::words::selling::WHERE);
        }
        words
    }
}

/// The engine's sentence, kept short and on one line.
pub(crate) fn plain(message: &str) -> String {
    let line: String = message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MOST_WORDS)
        .collect();
    line.trim().to_owned()
}

/// What an answer with `status` and `body` from [`route::ORDER_PLACE`]
/// means for an order sent in `mode`. `None` when the answer says the session has ended (401): nothing
/// was placed, and the desk signs out.
#[must_use]
pub fn read_answer(mode: Mode, status: u16, body: &[u8]) -> Option<Answer> {
    if status == 401 {
        return None;
    }
    if status == 200 {
        let Ok(placed) = serde_json::from_slice::<Placed>(body) else {
            return Some(Answer::Unknown);
        };
        let order_id = placed.order_id.trim().to_owned();
        // A price outside the day's range, a share under surveillance, a
        // contract soon settled in shares, the decision model's, then what a 1% move could lose.
        let parts = [
            &placed.price_range,
            &placed.surveillance,
            &placed.delivery,
            &placed.decision_model,
            &placed.one_percent_move,
        ];
        let parts = parts.iter().map(|part| &part["warning"]);
        // A stop that may not follow comes before all of them.
        let warning = std::iter::once(&placed.warning)
            .chain(parts)
            .filter_map(|warning| warning.as_str().map(plain))
            .collect::<Vec<_>>()
            .join(" ");
        // The broker's answer to a Live order says only that it took it.
        if mode == Mode::Live {
            return Some(if order_id.is_empty() || placed.status != "success" {
                Answer::Unknown
            } else {
                Answer::Accepted { order_id, warning }
            });
        }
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
        // The engine says that nothing left it, whatever the status.
        Some(r)
            if r.dispatch_outcome.as_deref() == Some("refused_before_dispatch")
                && r.status == "error" =>
        {
            Answer::Refused(r.words())
        }
        // A refusal the engine wrote before placing anything: a 4xx, or its
        // 503 for a broker that is not connected, in its own words.
        Some(r)
            if ((400..500).contains(&status) || status == 503)
                && r.status == "error"
                && !r.message.trim().is_empty() =>
        {
            Answer::Refused(r.words())
        }
        // Anything else may have been placed: a 500, a gateway timeout, a
        // 503 without the engine's words, and every 502. The host answers
        // 502 when the engine's answer does not reach it, which can be after
        // the engine took the order, and the engine's own 502 is a broker
        // fault that can come after placing.
        _ => Answer::Unknown,
    })
}

/// A Practice position to move to a later expiry, for [`route::ORDER_ROLL`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Roll {
    /// Its exchange.
    pub exchange: String,
    /// Its contract.
    pub symbol: String,
    /// The contract to go to.
    pub to: String,
    /// How many units; `None` for all of them.
    pub units: Option<u64>,
}

impl Roll {
    /// The body the route reads.
    #[must_use]
    pub fn body(&self) -> Vec<u8> {
        let body = serde_json::json!({
            "exchange": self.exchange, "symbol": self.symbol,
            "to": self.to, "quantity": self.units,
        });
        body.to_string().into_bytes()
    }
}

/// The body [`route::ORDER_PAIR`] reads: both orders.
#[must_use]
pub fn pair_body(tickets: &[Ticket; 2]) -> Vec<u8> {
    let read = |ticket: &Ticket| serde_json::from_slice(&ticket.body()).unwrap_or_default();
    let legs: [serde_json::Value; 2] = [read(&tickets[0]), read(&tickets[1])];
    serde_json::to_vec(&serde_json::json!({ "legs": legs })).unwrap_or_default()
}

/// What an answer from [`route::ORDER_PAIR`] or [`route::ORDER_ROLL`] means
/// for each of the two.
/// `None` when it says the session has ended: nothing was placed.
#[must_use]
pub fn read_pair(status: u16, body: &[u8]) -> Option<[Answer; 2]> {
    if status == 200 {
        let orders = serde_json::from_slice::<serde_json::Value>(body)
            .ok()
            .and_then(|answer| answer.get("orders")?.as_array().cloned())
            .unwrap_or_default();
        let read = |leg: usize| {
            let order = serde_json::to_vec(orders.get(leg)?).ok()?;
            read_answer(Mode::Practice, 200, &order)
        };
        return Some([0, 1].map(|leg| read(leg).unwrap_or(Answer::Unknown)));
    }
    let answer = read_answer(Mode::Practice, status, body)?;
    let leg = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|answer| answer.get("leg")?.as_u64());
    let Some(leg) = leg.filter(|_| matches!(answer, Answer::Refused(_))) else {
        return Some([answer.clone(), answer]);
    };
    let other = Answer::Refused(flinttrade_view::words::arbitrage::OTHER_REFUSED.to_owned());
    Some(if leg == 0 {
        [answer, other]
    } else {
        [other, answer]
    })
}

/// The route the desk sends every order to that carries no stop or target.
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

    #[test]
    fn a_roll_names_both_contracts_and_leaves_all_to_the_engine() {
        let mut roll = Roll {
            exchange: "NFO".to_owned(),
            symbol: "NIFTY29DEC26FUT".to_owned(),
            to: "NIFTY26JAN27FUT".to_owned(),
            units: None,
        };
        let body = |roll: &Roll| -> serde_json::Value {
            serde_json::from_slice(&roll.body()).expect("json")
        };
        let whole = serde_json::json!({"exchange": "NFO", "symbol": "NIFTY29DEC26FUT",
            "to": "NIFTY26JAN27FUT", "quantity": null});
        assert_eq!(body(&roll), whole);
        roll.units = Some(75);
        assert_eq!(body(&roll)["quantity"], 75);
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
    fn a_pair_goes_and_is_answered_as_one() {
        let pair = [
            Ticket::new(&future(), Side::Sell, 1, d("24012.50")),
            Ticket::new(&call(), Side::Buy, 1, d("112.35")),
        ];
        let body: serde_json::Value = serde_json::from_slice(&pair_body(&pair)).expect("json");
        assert_eq!(
            body,
            serde_json::json!({"legs": [json(&pair[0]), json(&pair[1])]})
        );
        let filled = |id: &str| {
            serde_json::json!({
                "status": "success", "mode": "practice", "order_id": id,
                "order_status": "COMPLETE", "average_price": "100",
            })
        };
        let answer =
            |status, body: serde_json::Value| read_pair(status, body.to_string().as_bytes());
        let both = answer(
            200,
            serde_json::json!({"status": "success", "orders": [filled("1"), filled("2")]}),
        )
        .expect("answers");
        assert!(
            both.iter()
                .all(|one| matches!(one, Answer::Placed { resting: false, .. })),
            "{both:?}"
        );
        // An answer that misses one says nothing about it.
        let half = answer(
            200,
            serde_json::json!({"status": "success", "orders": [filled("1")]}),
        );
        assert_eq!(half.expect("answers")[1], Answer::Unknown);
        // The reason belongs to the order the engine names.
        let refused = answer(
            400,
            serde_json::json!({"status": "error", "message": "Too little money", "leg": 1}),
        )
        .expect("answers");
        let other = flinttrade_view::words::arbitrage::OTHER_REFUSED;
        assert_eq!(refused[0], Answer::Refused(other.to_owned()));
        assert_eq!(refused[1], Answer::Refused("Too little money".to_owned()));
        let lost = answer(502, serde_json::json!({})).expect("answers");
        assert_eq!(lost, [Answer::Unknown, Answer::Unknown]);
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
    fn only_a_close_tells_the_engine_that_it_closes() {
        let mut ticket = Ticket::new(&future(), Side::Sell, 1, d("1"));
        assert!(
            !String::from_utf8(ticket.body())
                .expect("utf8")
                .contains("exit_only")
        );
        ticket.exit_only = true;
        let body: serde_json::Value = serde_json::from_slice(&ticket.body()).expect("json");
        assert_eq!(body["exit_only"], serde_json::json!(true));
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
            read_answer(Mode::Practice, 200, placed),
            Some(Answer::Placed {
                order_id: "SB-1".to_owned(),
                resting: false,
                warning: String::new(),
            })
        );
        let resting = br#"{"order_id": "SB-2", "status": "PENDING"}"#;
        assert_eq!(
            read_answer(Mode::Practice, 200, resting),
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
            read_answer(Mode::Practice, 200, warned),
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
            read_answer(Mode::Practice, 200, rust),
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
            read_answer(Mode::Practice, 200, both),
            Some(Answer::Placed { warning, .. })
                if warning == "Decision model is down. A 1% move against you could lose."
        ));
        // What the exchange limits today comes first: it may refuse the order.
        let limits = br#"{"status": "success", "order_id": "9", "order_status": "PENDING",
            "one_percent_move": {"warning": "Fourth."},
            "price_range": {"warning": "First."}, "surveillance": {"warning": "Second."},
            "delivery": {"warning": "Third."}}"#;
        assert!(matches!(
            read_answer(Mode::Practice, 200, limits),
            Some(Answer::Placed { warning, .. }) if warning == "First. Second. Third. Fourth."
        ));
        let filled = br#"{"status": "success", "order_id": "8", "order_status": "COMPLETE"}"#;
        assert_eq!(
            read_answer(Mode::Practice, 200, filled),
            Some(Answer::Placed {
                order_id: "8".to_owned(),
                resting: false,
                warning: String::new(),
            })
        );
        let odd = br#"{"order_id": "SB-4", "status": "PENDING", "decision_model": 3}"#;
        assert!(matches!(
            read_answer(Mode::Practice, 200, odd),
            Some(Answer::Placed { warning, .. }) if warning.is_empty()
        ));
        // A 200 the desk cannot read, or with no id, may still be placed.
        for body in [&b"{}"[..], b"not json", br#"{"status": "COMPLETE"}"#] {
            assert_eq!(
                read_answer(Mode::Practice, 200, body),
                Some(Answer::Unknown)
            );
        }
        // The engine's refusals, in its own words.
        let refused = br#"{"status": "error", "message": "Insufficient capital: need 1.00"}"#;
        for status in [400, 403, 409, 429, 503] {
            assert_eq!(
                read_answer(Mode::Practice, status, refused),
                Some(Answer::Refused(
                    "Insufficient capital: need 1.00".to_owned()
                ))
            );
        }
        // The session ended: nothing placed, and the desk signs out.
        // A sale the depository has no approval for says where to give it.
        let unapproved = br#"{"status": "error", "message": "Approve the sale.",
            "code": "sell_approval_needed"}"#;
        assert_eq!(
            read_answer(Mode::Live, 400, unapproved),
            Some(Answer::Refused(
                "Approve the sale. Approve it in Settings, Brokers, Approve selling.".to_owned()
            ))
        );
        assert_eq!(read_answer(Mode::Practice, 401, refused), None);
        // A 502 may come after the engine took the order: the host's own
        // (its answer lost on the way back) and the engine's (a broker
        // fault) alike. So may a 503 without the engine's words.
        let host = br#"{"message":"Backend unavailable","status":"error"}"#;
        assert_eq!(
            read_answer(Mode::Practice, 502, host),
            Some(Answer::Unknown)
        );
        assert_eq!(
            read_answer(Mode::Practice, 502, refused),
            Some(Answer::Unknown)
        );
        assert_eq!(
            read_answer(Mode::Practice, 502, b"Bad Gateway"),
            Some(Answer::Unknown)
        );
        assert_eq!(
            read_answer(Mode::Practice, 503, b"Service Unavailable"),
            Some(Answer::Unknown)
        );
        assert_eq!(
            read_answer(Mode::Practice, 503, b"{}"),
            Some(Answer::Unknown)
        );
        // The engine says the outcome is unknown, or it broke, or the host
        // gave up waiting: unknown.
        let unknown = br#"{"status": "error", "order_outcome": "unknown", "message": "x"}"#;
        assert_eq!(
            read_answer(Mode::Practice, 500, unknown),
            Some(Answer::Unknown)
        );
        assert_eq!(
            read_answer(Mode::Practice, 400, unknown),
            Some(Answer::Unknown)
        );
        assert_eq!(read_answer(Mode::Practice, 500, b""), Some(Answer::Unknown));
        assert_eq!(
            read_answer(Mode::Practice, 504, refused),
            Some(Answer::Unknown)
        );
        assert_eq!(
            read_answer(Mode::Practice, 400, b"{}"),
            Some(Answer::Unknown)
        );
        // A long or broken sentence is kept short and on one line.
        let long = format!(
            r#"{{"status": "error", "message": "a\nb{}"}}"#,
            "c".repeat(900)
        );
        let Some(Answer::Refused(text)) = read_answer(Mode::Practice, 400, long.as_bytes()) else {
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
    fn a_typed_limit_goes_on_the_contracts_step() {
        for contract in [call(), future()] {
            let ticket = Ticket::new(&contract, Side::Buy, 1, d("117")).at_limit(d("110.03"));
            assert_eq!(json(&ticket)["order_type"], "LIMIT");
            assert_eq!(ticket.price, d("110.00"));
            let ticket = Ticket::new(&contract, Side::Sell, 1, d("117")).at_limit(d("110.03"));
            assert_eq!(ticket.price, d("110.05"));
        }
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

    #[test]
    fn a_live_order_takes_its_stop_and_target_to_a_route_of_its_own() {
        let to = AccountId {
            adapter: "dhan".to_owned(),
            account: "1100".to_owned(),
        };
        let limit = Some(d("181.10"));
        let plain = Ticket::live(&call(), (Side::Buy, 1), &to, limit, (d("181.10"), false));
        assert_eq!(plain.route(), "/api/v1/orders/place");
        let entry = json(&plain);
        let with = plain.clone().with_exits(Exits {
            stop: Some(d("170.02")),
            target: Some(d("200")),
            trail: Some(d("2")),
            stop_gap: None,
        });
        assert_eq!(with.route(), "/api/v1/orders/bracket");
        assert_eq!(with.mode(), Mode::Live);
        assert_eq!(
            json(&with),
            serde_json::json!({
                "entry": entry,
                "stoploss": "170.00",
                "target": "200.00",
                "trailing_sl": "2.00",
                "broker": "dhan",
                "account_id": "1100",
            })
        );
        let one = plain.with_exits(Exits {
            stop: Some(d("170")),
            ..Exits::default()
        });
        let one = json(&one);
        assert!(one.get("target").is_none() && one.get("trailing_sl").is_none());
        // In Practice a stop can be told from the fill, and no account is.
        let gap = Ticket::new(&call(), Side::Buy, 1, d("181.10")).with_exits(Exits {
            stop_gap: Some(d("10")),
            ..Exits::default()
        });
        let entry = json(&Ticket::new(&call(), Side::Buy, 1, d("181.10")));
        assert_eq!(
            json(&gap),
            serde_json::json!({"entry": entry, "stop_gap": "10.00"})
        );
    }

    #[test]
    fn a_stop_the_engine_may_not_send_is_said_first() {
        let body = br#"{"status": "success", "order_id": "77", "warning": "Watch it in Orders.",
            "price_range": {"warning": "Outside the range."}}"#;
        assert_eq!(
            read_answer(Mode::Live, 200, body),
            Some(Answer::Accepted {
                order_id: "77".to_owned(),
                warning: "Watch it in Orders. Outside the range.".to_owned(),
            })
        );
    }

    #[test]
    fn a_live_order_is_a_limit_for_one_account() {
        let to = AccountId {
            adapter: "upstox".to_owned(),
            account: "AB12CD".to_owned(),
        };
        let call = Contract {
            option: true,
            price_step: Some(d("0.05")),
            ..future()
        };
        let live = |contract: &Contract, side, limit, best: &str, at_market| {
            Ticket::live(contract, (side, 1), &to, limit, (d(best), at_market))
        };
        // The live price, a typed limit on the step, and just past the best.
        assert_eq!(
            live(&call, Side::Buy, None, "181.12", false).price,
            d("181.10")
        );
        let typed = live(&call, Side::Buy, Some(d("180.02")), "181.10", false);
        assert_eq!(typed.price, d("180.00"));
        assert_eq!(live(&call, Side::Buy, None, "200", true).price, d("202.00"));
        // A future goes half as far, and is a limit too.
        let step = Contract {
            price_step: Some(d("0.10")),
            ..future()
        };
        let sale = live(&step, Side::Sell, None, "26000", true);
        assert_eq!((sale.price, sale.pricing), (d("25870.0"), Pricing::Limit));
        // With no step known it goes at the best price, never held up.
        let bare = Contract {
            price_step: None,
            ..future()
        };
        let way_out = live(&bare, Side::Sell, None, "26000", true);
        assert_eq!((way_out.price, way_out.unpriced), (d("26000"), false));
        // It names its account and the mode it is for; a Practice one neither.
        let body: serde_json::Value = serde_json::from_slice(&sale.body()).expect("json");
        assert_eq!(body["broker"], "upstox");
        assert_eq!(body["account_id"], "AB12CD");
        assert_eq!(body["order_type"], "LIMIT");
        assert!(body.get("price_basis").is_none());
        assert_eq!(sale.mode(), Mode::Live);
        let practice = Ticket::new(&step, Side::Sell, 1, d("26000"));
        assert_eq!(practice.mode(), Mode::Practice);
        let body: serde_json::Value = serde_json::from_slice(&practice.body()).expect("json");
        assert!(body.get("broker").is_none() && body.get("account_id").is_none());
    }

    #[test]
    fn a_live_answer_says_only_what_is_known() {
        let read = |status, body: &str| read_answer(Mode::Live, status, body.as_bytes());
        assert_eq!(
            read(
                200,
                r#"{"status":"success","order_id":"25-1","message":"Sent"}"#
            ),
            Some(Answer::Accepted {
                order_id: "25-1".to_owned(),
                warning: String::new(),
            })
        );
        // Taken with no id, or anything else that is no clear yes.
        for odd in [r#"{"status":"success"}"#, r#"{"order_id":"1"}"#, "{}", "x"] {
            assert_eq!(read(200, odd), Some(Answer::Unknown), "{odd}");
        }
        // The engine says nothing left it, whatever the status.
        let not_sent = r#"{"status":"error","message":"Not sent.",
            "dispatch_outcome":"refused_before_dispatch"}"#;
        for status in [400, 500, 501, 503] {
            assert_eq!(
                read(status, not_sent),
                Some(Answer::Refused("Not sent.".to_owned()))
            );
        }
        let unclear = r#"{"status":"error","message":"Order status unknown.",
            "dispatch_outcome":"unknown_after_dispatch","order_outcome":"unknown"}"#;
        assert_eq!(read(500, unclear), Some(Answer::Unknown));
        assert_eq!(read(400, unclear), Some(Answer::Unknown));
        assert_eq!(read(401, not_sent), None);
        // Practice never reads a Live answer as placed.
        let taken = br#"{"status":"success","order_id":"25-1"}"#;
        assert_eq!(
            read_answer(Mode::Practice, 200, taken),
            Some(Answer::Unknown)
        );
    }
}
