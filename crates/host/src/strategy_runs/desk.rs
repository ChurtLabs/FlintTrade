//! Where a strategy's trades go: the engine's own order route, by the way in
//! that reaches the Practice account and nothing else.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flinttrade_core::Decimal;
use flinttrade_core::codes::{self, Product};
use flinttrade_core::orders::rules::{InstrumentKind, instrument_kind, market_price_cap};
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};
use flinttrade_core::practice::PracticeStatus;
use flinttrade_engine::{Engine, InProcess, Request, Response};
use flinttrade_strategy::file::Side;
use flinttrade_strategy::orders::FillReason;
use flinttrade_strategy::plain::{Desk, NotDone, ToTrade};
use http::{HeaderMap, HeaderValue, Method};
use serde_json::{Map, Value, json};

const PLACE: &str = "/api/v1/orders/place";
const CANCEL: &str = "/api/v1/orders/cancel";
/// The refusal of an entry that would trade against a position the strategy
/// did not open.
const OTHER_POSITION: &str = "other_position";

/// The step an option's prices move in when the day's file does not say.
const OPTION_STEP: Decimal = Decimal::from_parts(5, 0, 0, false, 2);

/// What a strategy trades.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    pub exchange: String,
    pub symbol: String,
    /// Its id for prices.
    pub instrument: String,
    pub product: Product,
}

/// The units the Practice account holds in `contract`: below zero when sold
/// short.
pub fn net(engine: &Engine, contract: &Contract) -> i64 {
    let Contract {
        symbol,
        exchange,
        product,
        ..
    } = contract;
    engine.with_state(|state| {
        let held = state.practice.book.position(symbol, exchange, *product);
        held.map_or(0, |held| held.net_qty)
    })
}

/// The Practice account, for one strategy.
pub struct PracticeAccount {
    pub engine: Arc<Engine>,
    pub contract: Contract,
    /// The strategy's name, on each order.
    pub name: String,
    /// The next order's own note; written here when there is none.
    pub note: Option<String>,
    /// Nothing is sent once this is set, but for what `closing` allows.
    pub stopped: Arc<AtomicBool>,
    pub closing: bool,
    /// The last order not done: its code, and why in the app's words.
    pub refusal: Option<(String, String)>,
    /// An order whose end is not known.
    pub unclear: bool,
    pub fills: Fills,
}

/// What its record needs to know of the account's fills.
#[derive(Debug, Default)]
pub struct Fills {
    /// The charges of its own fills not in the record yet, the oldest first.
    pub charges: VecDeque<Decimal>,
    /// The account's fills from this number on are not its own.
    next: u64,
}

impl PracticeAccount {
    /// The account for the strategy called `name`, in `contract`, until
    /// `stopped` is set.
    pub fn new(
        engine: &Arc<Engine>,
        contract: Contract,
        name: &str,
        stopped: &Arc<AtomicBool>,
    ) -> Self {
        Self {
            engine: Arc::clone(engine),
            contract,
            name: name.to_owned(),
            note: None,
            stopped: Arc::clone(stopped),
            closing: false,
            refusal: None,
            unclear: false,
            fills: Fills::default(),
        }
    }

    /// The units held in the contract: below zero when sold short.
    pub fn net(&self) -> i64 {
        net(&self.engine, &self.contract)
    }

    /// The limit that stands in for a market order, which no option takes: as
    /// far from the last price, `last`, as a Practice market order may fill.
    /// `None` for what does take one.
    fn at_market(&self, side: Side, last: Decimal) -> Option<Decimal> {
        let Contract {
            symbol, exchange, ..
        } = &self.contract;
        if instrument_kind(symbol, exchange) != Ok(InstrumentKind::OptionContract) {
            return None;
        }
        let step = self.step().unwrap_or(OPTION_STEP);
        let limit = match side {
            Side::Buy => market_price_cap(last, codes::Side::Buy),
            Side::Sell => market_price_cap(last, codes::Side::Sell),
        };
        on_step(limit.ok()?, side, step)
    }

    /// The step the contract's prices move in, when it is known.
    fn step(&self) -> Option<Decimal> {
        let Contract {
            symbol, exchange, ..
        } = &self.contract;
        self.engine.price_step(exchange, symbol)
    }

    /// Takes note of the fill the account just made for this strategy.
    fn note_fill(&mut self) {
        let Contract {
            symbol,
            exchange,
            product,
            ..
        } = &self.contract;
        let (charges, next) = self.engine.with_state(|state| {
            let book = &state.practice.book;
            let own = book.trades.iter().rev().find(|trade| {
                (&trade.symbol, &trade.exchange, trade.product) == (symbol, exchange, *product)
            });
            let charges = own.map(|trade| trade.charges.total());
            (charges.unwrap_or_default(), book.next_trade_id)
        });
        self.fills.charges.push_back(charges);
        self.fills.next = next;
    }

    /// The average price and the charges at which `units` were closed by an
    /// order of `side` that was not this strategy's: none when the account's
    /// fills do not explain them all.
    pub fn closed_elsewhere(&mut self, side: Side, units: Decimal) -> (Option<Decimal>, Decimal) {
        let Contract {
            symbol,
            exchange,
            product,
            ..
        } = &self.contract;
        let side = match side {
            Side::Buy => codes::Side::Buy,
            Side::Sell => codes::Side::Sell,
        };
        let from = self.fills.next;
        let (mut left, mut worth, mut charges) = (units, Decimal::ZERO, Decimal::ZERO);
        self.fills.next = self.engine.with_state(|state| {
            let book = &state.practice.book;
            let theirs = book.trades.iter().rev().take_while(|one| one.id >= from);
            for trade in theirs.filter(|one| {
                (&one.symbol, &one.exchange, one.product) == (symbol, exchange, *product)
                    && one.side == side
            }) {
                let quantity = Decimal::from(trade.quantity);
                let part = left.min(quantity);
                if part.is_zero() {
                    break;
                }
                left -= part;
                worth = worth.saturating_add(part.saturating_mul(trade.price));
                let share = trade.charges.total().saturating_mul(part);
                charges = charges.saturating_add(share.checked_div(quantity).unwrap_or_default());
            }
            book.next_trade_id
        });
        if left.is_zero() {
            (worth.checked_div(units), charges)
        } else {
            (None, Decimal::ZERO)
        }
    }

    fn send(&self, path: &str, body: &Value) -> Response {
        let mut headers = HeaderMap::new();
        headers.insert("X-FlintTrade-Mode", HeaderValue::from_static("practice"));
        let body = body.to_string().into_bytes();
        let mut request = Request::new(Method::POST, path, headers, body, "strategy");
        request.in_process = Some(InProcess::PracticeStrategy);
        self.engine.handle(&request)
    }

    fn not_done(&mut self, code: &str, why: &str) -> String {
        self.refusal = Some((code.to_owned(), why.to_owned()));
        code.to_owned()
    }

    fn refused(&mut self, answer: &Response) -> String {
        let code = match answer.code() {
            "" => "order_refused",
            code => code,
        };
        let why = answer.message().to_owned();
        self.not_done(code, &why)
    }

    /// Takes back a limit whose price has gone again. Answers what it filled
    /// at, if it did before that.
    fn take_back(&mut self, id: &Value) -> Result<Decimal, NotDone> {
        let body = Map::from_iter([("order_id".to_owned(), id.clone())]);
        let answer = self.send(CANCEL, &Value::Object(body.clone()));
        let gone = "Not placed. The price had moved away from the limit again.";
        if answer.status.is_success() {
            return Err(NotDone::Later(self.not_done("price_gone", gone)));
        }
        let (status, price) = self.engine.with_state(|state| {
            let order = state.practice.named(&body);
            (
                order.map(|order| order.status),
                order.and_then(|order| order.fill_price),
            )
        });
        match (status, price) {
            (Some(PracticeStatus::Complete), Some(price)) => Ok(price),
            (Some(PracticeStatus::Cancelled | PracticeStatus::Rejected), _) => {
                Err(NotDone::Later(self.not_done("price_gone", gone)))
            }
            _ => {
                self.unclear = true;
                Err(NotDone::Later(self.refused(&answer)))
            }
        }
    }
}

/// The price nearest to `limit` on the step, never worse than it: down for a
/// buy, up for a sell. At least one step.
fn on_step(limit: Decimal, side: Side, step: Decimal) -> Option<Decimal> {
    let rounding = match side {
        Side::Buy => TickRounding::Down,
        Side::Sell => TickRounding::Up,
    };
    let price = round_to_tick(limit, step, rounding).ok()?;
    Some(price.max(step))
}

impl Desk for PracticeAccount {
    fn trade(&mut self, trade: &ToTrade) -> Result<Decimal, NotDone> {
        let price = self.order(trade)?;
        self.note_fill();
        Ok(price)
    }
}

impl PracticeAccount {
    fn order(&mut self, trade: &ToTrade) -> Result<Decimal, NotDone> {
        let is_entry = trade.reason == FillReason::Entry;
        if self.stopped.load(Ordering::SeqCst) && (is_entry || !self.closing) || self.unclear {
            return Err(NotDone::Later("stopped".to_owned()));
        }
        let (action, against) = match trade.side {
            Side::Buy => ("BUY", self.net() < 0),
            Side::Sell => ("SELL", self.net() > 0),
        };
        if is_entry && against {
            return Err(NotDone::Refused(self.not_done(
                OTHER_POSITION,
                "Not placed. The Practice account holds this contract the other way, from outside this run.",
            )));
        }
        let limit = trade.limit.map(|limit| {
            let step = self.step();
            step.and_then(|step| on_step(limit, trade.side, step))
                .unwrap_or(limit)
        });
        let limit = limit.or_else(|| {
            let last = self.engine.with_state(|state| {
                let (exchange, symbol) = (&self.contract.exchange, &self.contract.symbol);
                state.practice.ticks.last(exchange, symbol)
            });
            self.at_market(trade.side, last.unwrap_or(trade.price))
        });
        let mut body = json!({
            "exchange": self.contract.exchange,
            "symbol": self.contract.symbol,
            "instrument": self.contract.instrument,
            "product": self.contract.product.code(),
            "action": action,
            "quantity": trade.units.normalize().to_string(),
            "order_type": if limit.is_some() { "LIMIT" } else { "MARKET" },
            "strategy": self.name,
            "exit_only": !is_entry,
            "note": self.note.take().unwrap_or_else(|| format!(
                "{action} by the user's own written strategy \"{}\": its rules for {} were met at {}.",
                self.name,
                if is_entry { "an entry" } else { "an exit" },
                trade.price,
            )),
        });
        if let Some(limit) = limit {
            body["price"] = json!(limit.to_string());
        }
        let answer = self.send(PLACE, &body);
        if !answer.status.is_success() {
            let code = self.refused(&answer);
            return Err(NotDone::Refused(code));
        }
        let text = |key: &str| answer.body.get(key).and_then(Value::as_str);
        if text("order_status") == Some(PracticeStatus::Pending.code()) {
            return self.take_back(&answer.body["order_id"]);
        }
        let price = text("price").and_then(|price| price.parse().ok());
        price.ok_or_else(|| {
            self.unclear = true;
            NotDone::Later("order_unclear".to_owned())
        })
    }
}
