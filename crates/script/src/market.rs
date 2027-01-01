//! The past, one candle at a time, and an account in it.

use std::collections::{BTreeSet, VecDeque};

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::orders::{Candle, Fill, FillReason, OrderState, OrderUpdate, Side};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// More questions than this without waiting for the next candle and the
/// script is going round in circles.
const MOST_QUESTIONS: u32 = 20_000;

/// The most units one order may ask for.
const MOST_UNITS: Decimal = Decimal::from_parts(1_000_000_000, 0, 0, false, 0);

/// The most prices the script is given inside a candle.
const MOST_PRICES: usize = 40;

/// They are this part of the price apart, or more where that would be too
/// many: half a thousandth.
const APART: Decimal = Decimal::from_parts(5, 0, 0, false, 4);

/// The most notes the script's side may leave.
const MOST_NOTES: usize = 40;

/// What a script is tested on.
#[derive(Debug, Clone, Copy)]
pub struct Setup<'a> {
    pub symbol: &'a str,
    pub exchange: &'a str,
    /// The candles' size; 1,440 for a day.
    pub minutes: u16,
    /// Oldest first.
    pub candles: &'a [Candle],
    /// The script starts as this candle opens. Those before it are its past.
    pub from: usize,
    /// What else it can ask about and trade, in candles of the same size.
    pub others: &'a [Other],
}

/// Another symbol that a script uses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Other {
    pub symbol: String,
    pub exchange: String,
    /// Oldest first.
    pub candles: Vec<Candle>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderKind {
    Market,
    Limit,
    /// At any price once the trigger is reached.
    Stop,
    /// A limit order once the trigger is reached.
    StopLimit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderStatus {
    Open,
    /// At this average price.
    Filled(Decimal),
    Cancelled,
}

/// An order the script gave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    pub number: u64,
    pub symbol: String,
    pub exchange: String,
    /// As the script wrote it, such as `MIS`.
    pub product: String,
    pub time: IstDateTime,
    pub side: Side,
    pub kind: OrderKind,
    pub units: Decimal,
    pub price: Decimal,
    pub trigger: Decimal,
    pub status: OrderStatus,
    /// A stop whose trigger was reached and whose limit was not.
    #[serde(skip)]
    is_triggered: bool,
    #[serde(skip)]
    book: usize,
}

/// Units held from one order.
struct Lot {
    number: u64,
    units: Decimal,
    price: Decimal,
}

/// What a script sees and holds of one symbol.
struct Book<'a> {
    symbol: &'a str,
    exchange: &'a str,
    candles: &'a [Candle],
    /// The candle that is open, or else the next one.
    now: usize,
    /// Whether that candle is open. A symbol can have none at a time when
    /// another has one.
    is_open: bool,
    /// The prices of the open candle, when they are given one by one.
    path: Vec<Decimal>,
    /// What is known of the open candle.
    high: Decimal,
    low: Decimal,
    last: Decimal,
    lots: VecDeque<Lot>,
    /// Of `lots`.
    side: Side,
    product: Option<String>,
}

/// What the script's side may ask.
#[derive(Deserialize)]
#[serde(tag = "ask", rename_all = "snake_case")]
enum Question {
    /// The script itself.
    Script,
    /// Begins at the first candle.
    Start {
        /// Whether it takes the prices inside a candle one by one.
        #[serde(default)]
        live: bool,
    },
    /// Waits for the next candle, and on to the one open at `until`.
    Next {
        until: i64,
    },
    /// Waits for the next price.
    Price,
    /// The prices of a symbol, without the first `have` candles.
    Look {
        symbol: String,
        exchange: String,
        have: usize,
    },
    Place {
        symbol: String,
        exchange: String,
        action: String,
        kind: String,
        quantity: String,
        price: String,
        trigger: String,
        product: String,
    },
    /// Puts another order in the place of one that waits.
    Change {
        order: u64,
        action: String,
        kind: String,
        quantity: String,
        price: String,
        trigger: String,
    },
    Cancel {
        order: u64,
    },
    /// Something the reader of the result should know.
    Note {
        what: String,
    },
    Orders,
    /// Everything held.
    Positions,
    /// The script wants something its side has no answer for.
    Stop {
        why: String,
    },
}

/// Answers a script from past candles and fills its orders.
///
/// The script lives at the opening of a candle: it sees every finished
/// candle and the opening price of the one it is in, as it would when it
/// asks its platform at that moment. A market order fills at that price.
/// Inside a candle, a stop is taken to be reached before a limit.
///
/// A script that follows live prices gets those inside a candle one by one.
/// A candle doesn't say in which order they came, so the side that hurts what
/// the script holds comes first.
pub struct Market<'a> {
    script: &'a str,
    setup: Setup<'a>,
    /// The first is the one the test is about.
    books: Vec<Book<'a>>,
    /// When each candle of any symbol opens, from the start of the test.
    times: Vec<IstDateTime>,
    /// Of `times`; past the end when it is over.
    now: usize,
    is_live: bool,
    /// Which price inside the candles it is, and of how many.
    step: usize,
    steps: usize,
    orders: Vec<Order>,
    updates: Vec<OrderUpdate>,
    questions: u32,
    refused: u32,
    closed_with_the_day: u32,
    /// Candles in which more than one waiting order filled.
    crowded: u32,
    /// Whether the clock went from one day to the next.
    nights: bool,
    /// Notes from the script's side.
    said: Vec<String>,
    stopped: Option<String>,
    needed: Option<(String, String)>,
}

impl<'a> Market<'a> {
    #[must_use]
    pub fn new(script: &'a str, setup: &Setup<'a>) -> Self {
        let first = setup.candles.get(setup.from).map(|c| c.open_time);
        let main = (setup.symbol, setup.exchange, setup.candles);
        let others = setup.others.iter();
        let others = others.map(|o| (&*o.symbol, &*o.exchange, &*o.candles));
        let books: Vec<Book<'a>> = [main]
            .into_iter()
            .chain(others)
            .map(|(symbol, exchange, candles)| Book {
                symbol,
                exchange,
                candles,
                now: first.map_or(candles.len(), |first| {
                    candles.partition_point(|candle| candle.open_time < first)
                }),
                is_open: false,
                path: Vec::new(),
                high: Decimal::ZERO,
                low: Decimal::ZERO,
                last: Decimal::ZERO,
                lots: VecDeque::new(),
                side: Side::Buy,
                product: None,
            })
            .collect();
        let times: BTreeSet<IstDateTime> = books
            .iter()
            .flat_map(|book| &book.candles[book.now..])
            .map(|candle| candle.open_time)
            .collect();
        let mut market = Self {
            script,
            setup: *setup,
            books,
            times: times.into_iter().collect(),
            now: 0,
            is_live: false,
            step: 0,
            steps: 1,
            orders: Vec::new(),
            updates: Vec::new(),
            questions: 0,
            refused: 0,
            closed_with_the_day: 0,
            crowded: 0,
            nights: false,
            said: Vec::new(),
            stopped: None,
            needed: None,
        };
        market.open();
        market
    }

    /// How much of the candles it has gone through, in percent.
    #[must_use]
    pub fn percent(&self) -> usize {
        let all = self.times.len();
        (self.now.min(all) * 100).checked_div(all).unwrap_or(100)
    }

    /// Why the test could not go on, if it could not.
    #[must_use]
    pub fn stopped(&self) -> Option<&str> {
        self.stopped.as_deref()
    }

    /// The symbol and exchange that the script asked for and that the test
    /// was not given, which ended it.
    #[must_use]
    pub fn needed(&self) -> Option<(&str, &str)> {
        let needed = self.needed.as_ref();
        needed.map(|(symbol, exchange)| (&**symbol, &**exchange))
    }

    /// Answers one question, or refuses it once the test has ended.
    pub fn answer(&mut self, question: &[u8]) -> Option<Vec<u8>> {
        if self.stopped.is_some() {
            return None;
        }
        self.questions += 1;
        if self.questions > MOST_QUESTIONS {
            return self.stop("The script never waits for the next candle.");
        }
        let Ok(question) = serde_json::from_slice(question) else {
            return self.stop("The script's side of the test asked for something unknown.");
        };
        let answer = match question {
            Question::Script => json!({"script": self.script}),
            Question::Start { live } => {
                self.is_live = live;
                self.open();
                let mut answer = self.moment();
                answer["minutes"] = self.setup.minutes.into();
                answer
            }
            Question::Next { until } => {
                self.questions = 0;
                self.advance();
                while self
                    .times
                    .get(self.now + 1)
                    .is_some_and(|time| time.unix_millis() <= until)
                {
                    self.advance();
                }
                self.moment()
            }
            Question::Price => {
                self.questions = 0;
                self.follow();
                self.moment()
            }
            Question::Look {
                symbol,
                exchange,
                have,
            } => {
                let book = self.book(&symbol, &exchange)?;
                self.seen(book, have)
            }
            Question::Place {
                symbol,
                exchange,
                action,
                kind,
                quantity,
                price,
                trigger,
                product,
            } => {
                let book = self.book(&symbol, &exchange)?;
                let used = self.books[book].product.as_deref();
                if used.is_some_and(|used| is_intraday(used) != is_intraday(&product)) {
                    return self
                        .stop("The script holds intraday and carried positions side by side.");
                }
                match self.read_order(&action, &kind, [&quantity, &price, &trigger]) {
                    Ok(order) => {
                        self.books[book].product = Some(product.clone());
                        let number = order.number;
                        self.orders.push(Order {
                            symbol,
                            exchange,
                            product,
                            book,
                            ..order
                        });
                        self.touch(self.orders.len() - 1);
                        json!({"order": number})
                    }
                    Err(why) => {
                        self.refused += 1;
                        json!({"refused": why})
                    }
                }
            }
            Question::Change {
                order,
                action,
                kind,
                quantity,
                price,
                trigger,
            } => {
                let changed = self.waiting(order).ok_or("the order no longer waits");
                let changed = changed.and_then(|index| {
                    let new = self.read_order(&action, &kind, [&quantity, &price, &trigger])?;
                    Ok((index, new))
                });
                match changed {
                    Ok((index, new)) => {
                        let old = &self.orders[index];
                        self.orders[index] = Order {
                            number: order,
                            symbol: old.symbol.clone(),
                            exchange: old.exchange.clone(),
                            product: old.product.clone(),
                            book: old.book,
                            ..new
                        };
                        self.touch(index);
                        json!({"order": order})
                    }
                    Err(why) => {
                        self.refused += 1;
                        json!({"refused": why})
                    }
                }
            }
            Question::Cancel { order } => {
                let found = self.waiting(order);
                if let Some(index) = found {
                    self.cancel(index);
                }
                json!({"done": found.is_some()})
            }
            Question::Note { what } => {
                if self.said.len() < MOST_NOTES && !self.said.contains(&what) {
                    self.said.push(what);
                }
                json!({})
            }
            Question::Orders => json!({
                "orders": self.orders.iter().map(shown).collect::<Vec<_>>()
            }),
            Question::Positions => json!({
                "positions": self.books.iter().filter_map(position).collect::<Vec<_>>()
            }),
            Question::Stop { why } => return self.stop(&why),
        };
        Some(answer.to_string().into_bytes())
    }

    /// What the result depends on, in words.
    #[must_use]
    pub fn notes(&self) -> Vec<String> {
        let mut notes = self.said.clone();
        if self.closed_with_the_day > 0 {
            notes.push(format!(
                "An intraday position was closed at the last price of the day {} times. A broker closes it some minutes earlier.",
                self.closed_with_the_day
            ));
        }
        if self.crowded > 0 {
            notes.push(format!(
                "More than one waiting order filled inside a candle {} times. A candle doesn't say which came first, so stops were taken first.",
                self.crowded
            ));
        }
        if self.refused > 0 {
            notes.push(format!(
                "Orders refused, because what they asked for made no sense: {}.",
                self.refused
            ));
        }
        if self.nights {
            notes.push(
                "The script never saw the time between two trading days: each day's last candle led straight to the next day's first."
                    .to_owned(),
            );
        }
        if self.is_live {
            notes.push(
                "The script followed prices inside the candles. A candle doesn't say in which order they came, so the script got those that hurt what it held first."
                    .to_owned(),
            );
        }
        if self.books.iter().any(|book| !book.lots.is_empty()) {
            notes.push("A position was still open at the end.".to_owned());
        }
        notes
    }

    /// Every order, and what became of it.
    #[must_use]
    pub fn finish(self) -> (Vec<Order>, Vec<OrderUpdate>) {
        (self.orders, self.updates)
    }

    fn waiting(&self, number: u64) -> Option<usize> {
        self.orders
            .iter()
            .position(|order| order.number == number && order.status == OrderStatus::Open)
    }

    fn stop(&mut self, why: &str) -> Option<Vec<u8>> {
        self.stopped = Some(why.to_owned());
        None
    }

    /// The symbol's place in `books`. Without one the test ends, and
    /// `needed` says which it was.
    fn book(&mut self, symbol: &str, exchange: &str) -> Option<usize> {
        let found = self
            .books
            .iter()
            .position(|book| (book.symbol, book.exchange) == (symbol, exchange));
        if found.is_none() {
            self.needed = Some((symbol.to_owned(), exchange.to_owned()));
            self.stop(&format!(
                "The script asks for {symbol} on {exchange}, and this test has no candles of it."
            ));
        }
        found
    }

    /// The time, and when the next price comes.
    fn moment(&self) -> Value {
        let Some(now) = self.times.get(self.now) else {
            return json!({"over": true});
        };
        let size = i64::from(self.setup.minutes) * 60_000;
        let at = |step: usize| {
            let part = i64::try_from(step).unwrap_or(0) * size;
            now.unix_millis() + part / i64::try_from(self.steps).unwrap_or(1)
        };
        json!({
            "opened": now.unix_millis(),
            "at": at(self.step),
            "then": at(self.step + 1),
        })
    }

    /// The finished candles of a symbol after the first `have`, and what is
    /// known of the one that is open.
    fn seen(&self, book: usize, have: usize) -> Value {
        let book = &self.books[book];
        let past: Vec<Value> = book.candles[have.min(book.now)..book.now]
            .iter()
            .map(|c| {
                json!([
                    c.open_time.unix_millis(),
                    c.open,
                    c.high,
                    c.low,
                    c.close,
                    c.volume
                ])
            })
            .collect();
        let now = book.open_candle().map(|candle| {
            let opened = candle.open_time.unix_millis();
            json!([opened, candle.open, book.high, book.low, book.last])
        });
        json!({"past": past, "now": now})
    }

    fn read_order(
        &self,
        action: &str,
        kind: &str,
        [quantity, price, trigger]: [&str; 3],
    ) -> Result<Order, &'static str> {
        let Some(now) = self.times.get(self.now) else {
            return Err("the test is over");
        };
        let number = |text: &str| Decimal::from_str_exact(text.trim()).ok();
        let side = match action {
            "BUY" => Side::Buy,
            "SELL" => Side::Sell,
            _ => return Err("the action is not BUY or SELL"),
        };
        let kind = match kind {
            "MARKET" => OrderKind::Market,
            "LIMIT" => OrderKind::Limit,
            "SL-M" => OrderKind::Stop,
            "SL" => OrderKind::StopLimit,
            _ => return Err("the price type is not MARKET, LIMIT, SL or SL-M"),
        };
        let units = number(quantity)
            .filter(|units| units.fract().is_zero())
            .filter(|units| *units > Decimal::ZERO && *units <= MOST_UNITS)
            .ok_or("the quantity is not a whole number above zero")?;
        let price = number(price).ok_or("the price is not a number")?;
        let trigger = number(trigger).ok_or("the trigger price is not a number")?;
        let needs_price = matches!(kind, OrderKind::Limit | OrderKind::StopLimit);
        let needs_trigger = matches!(kind, OrderKind::Stop | OrderKind::StopLimit);
        if needs_price && price <= Decimal::ZERO {
            return Err("this order needs a price");
        }
        if needs_trigger && trigger <= Decimal::ZERO {
            return Err("this order needs a trigger price");
        }
        Ok(Order {
            number: self.orders.len() as u64 + 1,
            symbol: String::new(),
            exchange: String::new(),
            product: String::new(),
            book: 0,
            time: *now,
            side,
            kind,
            units,
            price,
            trigger,
            status: OrderStatus::Open,
            is_triggered: false,
        })
    }

    /// Lets every symbol that has a candle now open it.
    fn open(&mut self) {
        let Some(now) = self.times.get(self.now).copied() else {
            return;
        };
        (self.step, self.steps) = (0, 1);
        for book in &mut self.books {
            let next = book.candles.get(book.now);
            let Some(candle) = next.filter(|candle| candle.open_time == now) else {
                book.is_open = false;
                continue;
            };
            book.is_open = true;
            (book.high, book.low, book.last) = (candle.open, candle.open, candle.open);
            if self.is_live {
                book.path = path(candle, (!book.lots.is_empty()).then_some(book.side));
                self.steps = self.steps.max(book.path.len());
            }
        }
    }

    /// Goes on to the next price inside the candles, or the next candle.
    fn follow(&mut self) {
        if self.step + 1 >= self.steps {
            self.advance();
            return;
        }
        let before = self.step;
        self.step += 1;
        for index in 0..self.books.len() {
            let book = &mut self.books[index];
            if !book.is_open {
                continue;
            }
            // One with fewer prices than another keeps each for longer.
            let place = |step: usize| step * book.path.len() / self.steps;
            let (from, to) = (book.path[place(before)], book.path[place(self.step)]);
            book.last = to;
            book.high = book.high.max(to);
            book.low = book.low.min(to);
            let opened = book.candles[book.now].open_time;
            self.pass_all(index, (from.min(to), from.max(to)), opened);
        }
    }

    /// Finishes the current candles and opens the next.
    fn advance(&mut self) {
        let Some(now) = self.times.get(self.now).copied() else {
            return;
        };
        let next = self.times.get(self.now + 1).copied();
        let day_ends = next.is_some_and(|next| next.date() != now.date());
        for index in 0..self.books.len() {
            let Some(candle) = self.books[index].open_candle() else {
                continue;
            };
            // The last of the prices that came one by one was the close.
            if !self.is_live {
                self.pass_all(index, (candle.low, candle.high), candle.open_time);
            }
            self.books[index].now += 1;
            self.books[index].is_open = false;
        }
        self.now += 1;
        if day_ends && self.setup.minutes < 1440 {
            self.nights = true;
            for index in 0..self.books.len() {
                let product = self.books[index].product.as_deref();
                if product.is_some_and(is_intraday) {
                    self.end_day(index);
                }
            }
        }
        self.open();
        for index in 0..self.orders.len() {
            if self.orders[index].status == OrderStatus::Open {
                self.touch(index);
            }
        }
    }

    /// Fills the waiting orders that prices from `low` to `high` reach.
    fn pass_all(&mut self, book: usize, (low, high): (Decimal, Decimal), opened: IstDateTime) {
        let mut fills = 0;
        // Stops first: a candle doesn't say which was reached first, and a
        // test should not choose the kinder answer.
        for stops in [true, false] {
            for index in 0..self.orders.len() {
                let order = &self.orders[index];
                let waits = order.book == book && order.status == OrderStatus::Open;
                if waits && order.trigger_waits() == stops {
                    fills += u32::from(self.pass(index, (low, high), opened));
                }
            }
        }
        self.crowded += u32::from(fills > 1);
    }

    fn end_day(&mut self, book: usize) {
        for index in 0..self.orders.len() {
            let order = &self.orders[index];
            if order.book == book && order.status == OrderStatus::Open {
                self.cancel(index);
            }
        }
        let book = &mut self.books[book];
        let Some(candle) = book.now.checked_sub(1).and_then(|i| book.candles.get(i)) else {
            return;
        };
        self.closed_with_the_day += u32::from(!book.lots.is_empty());
        while let Some(lot) = book.lots.pop_front() {
            let fill = made(
                candle.close_time,
                opposite(book.side),
                candle.close,
                lot.units,
                FillReason::Close,
                lot.number,
            );
            self.updates.push(OrderUpdate {
                number: lot.number,
                state: OrderState::Filled(fill),
            });
        }
    }

    /// Fills an order that the present price already allows.
    fn touch(&mut self, index: usize) {
        let order = &mut self.orders[index];
        let book = &self.books[order.book];
        let Some(candle) = book.open_candle() else {
            return;
        };
        let (price, time) = (book.last, candle.open_time);
        if order.trigger_waits() {
            let reached = match order.side {
                Side::Buy => price >= order.trigger,
                Side::Sell => price <= order.trigger,
            };
            if !reached {
                return;
            }
            order.is_triggered = true;
        }
        if order.allows(price) {
            self.fill(index, price, time);
        }
    }

    /// Whether the order fills while the price goes from `low` to `high`, or
    /// the other way.
    fn pass(&mut self, index: usize, (low, high): (Decimal, Decimal), time: IstDateTime) -> bool {
        let order = &mut self.orders[index];
        let price = if order.trigger_waits() {
            let reached = match order.side {
                Side::Buy => high >= order.trigger,
                Side::Sell => low <= order.trigger,
            };
            if !reached {
                return false;
            }
            order.is_triggered = true;
            order.trigger
        } else {
            order.price
        };
        let is_reached = low <= price && price <= high;
        if !is_reached || !order.allows(price) {
            return false;
        }
        self.fill(index, price, time);
        true
    }

    fn cancel(&mut self, index: usize) {
        let order = &mut self.orders[index];
        order.status = OrderStatus::Cancelled;
        self.updates.push(OrderUpdate {
            number: order.number,
            state: OrderState::Cancelled,
        });
    }

    /// Closes what is held the other way, oldest first, and opens the rest.
    fn fill(&mut self, index: usize, price: Decimal, time: IstDateTime) {
        let order = &mut self.orders[index];
        order.status = OrderStatus::Filled(price);
        let (number, side, mut left) = (order.number, order.side, order.units);
        let reason = match order.kind {
            OrderKind::Market => FillReason::Close,
            OrderKind::Limit => FillReason::Target,
            OrderKind::Stop | OrderKind::StopLimit => FillReason::Stop,
        };
        let book = &mut self.books[order.book];
        while book.side != side
            && left > Decimal::ZERO
            && let Some(lot) = book.lots.front_mut()
        {
            let units = left.min(lot.units);
            let fill = made(time, side, price, units, reason, lot.number);
            lot.units -= units;
            left -= units;
            if lot.units.is_zero() {
                book.lots.pop_front();
            }
            self.updates.push(OrderUpdate {
                number,
                state: OrderState::Filled(fill),
            });
        }
        if left > Decimal::ZERO {
            book.side = side;
            book.lots.push_back(Lot {
                number,
                units: left,
                price,
            });
            let fill = made(time, side, price, left, FillReason::Entry, number);
            self.updates.push(OrderUpdate {
                number,
                state: OrderState::Filled(fill),
            });
        }
    }
}

impl Book<'_> {
    fn open_candle(&self) -> Option<&Candle> {
        self.candles.get(self.now).filter(|_| self.is_open)
    }
}

impl Order {
    /// Whether it is a stop that has not been set off.
    fn trigger_waits(&self) -> bool {
        matches!(self.kind, OrderKind::Stop | OrderKind::StopLimit) && !self.is_triggered
    }

    fn allows(&self, price: Decimal) -> bool {
        match (self.kind, self.side) {
            (OrderKind::Market | OrderKind::Stop, _) => true,
            (_, Side::Buy) => price <= self.price,
            (_, Side::Sell) => price >= self.price,
        }
    }
}

fn made(
    time: IstDateTime,
    side: Side,
    price: Decimal,
    units: Decimal,
    reason: FillReason,
    entry: u64,
) -> Fill {
    Fill {
        time,
        side,
        price,
        units,
        reason,
        entry,
        slippage: Decimal::ZERO,
        charges: Decimal::ZERO,
    }
}

const fn opposite(side: Side) -> Side {
    match side {
        Side::Buy => Side::Sell,
        Side::Sell => Side::Buy,
    }
}

fn shown(order: &Order) -> Value {
    let (status, average) = match order.status {
        OrderStatus::Open if order.trigger_waits() => ("trigger pending", Decimal::ZERO),
        OrderStatus::Open => ("open", Decimal::ZERO),
        OrderStatus::Filled(price) => ("complete", price),
        OrderStatus::Cancelled => ("cancelled", Decimal::ZERO),
    };
    json!({
        "order": order.number,
        "symbol": order.symbol,
        "exchange": order.exchange,
        "product": order.product,
        "time": order.time.unix_millis(),
        "action": if order.side == Side::Buy { "BUY" } else { "SELL" },
        "kind": match order.kind {
            OrderKind::Market => "MARKET",
            OrderKind::Limit => "LIMIT",
            OrderKind::Stop => "SL-M",
            OrderKind::StopLimit => "SL",
        },
        "units": order.units.normalize().to_string(),
        "price": order.price,
        "trigger": order.trigger,
        "average": average,
        "status": status,
    })
}

/// Closed with the day.
fn is_intraday(product: &str) -> bool {
    product == "MIS"
}

fn position(book: &Book<'_>) -> Option<Value> {
    let (mut units, mut paid) = (Decimal::ZERO, Decimal::ZERO);
    for lot in &book.lots {
        units += lot.units;
        paid += lot.units * lot.price;
    }
    let average = paid.checked_div(units)?;
    if book.side == Side::Sell {
        units = -units;
    }
    Some(json!({
        "symbol": book.symbol,
        "exchange": book.exchange,
        "product": book.product,
        "units": units.normalize().to_string(),
        "average": average.normalize().to_string(),
    }))
}

/// The prices of a candle in an order they may have come in: the opening,
/// one end, the other end and the close, with some in between. The end that
/// hurts `held` comes first, or else the one nearer to the opening.
fn path(candle: &Candle, held: Option<Side>) -> Vec<Decimal> {
    let Candle {
        open,
        high,
        low,
        close,
        ..
    } = *candle;
    let low_first = held.map_or(open - low <= high - open, |held| held == Side::Buy);
    let (first, second) = if low_first { (low, high) } else { (high, low) };
    let ways = [(open, first), (first, second), (second, close)];
    let whole: Decimal = ways.iter().map(|(from, to)| (to - from).abs()).sum();
    let apart = (open * APART).max(whole / Decimal::from(MOST_PRICES - 4));
    let mut prices = vec![open];
    for (from, to) in ways {
        let way = to - from;
        if way.is_zero() {
            continue;
        }
        let parts = way.abs().checked_div(apart).unwrap_or_default().ceil();
        let parts = parts.max(Decimal::ONE);
        let mut part = Decimal::ONE;
        while part < parts {
            let price = from + way * part / parts;
            prices.push(price.round_dp(2).clamp(low, high));
            part += Decimal::ONE;
        }
        prices.push(to);
    }
    prices
}
