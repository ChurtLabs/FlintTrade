//! What the checks on a Live order read of a signed-in broker account:
//! [`LiveReads`] is the engine's [`LiveAccounts`] over [`Accounts`].
//!
//! It only reads. The books are read together and kept for [`FRESH`], as one
//! order's checks ask for them several times. Whatever is missing or does not
//! add up leaves the day's profit or loss out ([`LiveInputs::daily_pnl`]),
//! which refuses a new entry and still lets an order that closes a position
//! through; it is never a zero or an empty list.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use flinttrade_brokers::account::MarginFor;
use flinttrade_brokers::kept::Kept as KeptAtBroker;
use flinttrade_brokers::loss_exit::LossExit;
use flinttrade_brokers::{BrokerAccount, BrokerSession, ReadError};
use flinttrade_core::Decimal;
use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade};
use flinttrade_core::accounts::today::{self, Greek, Net, Price};
use flinttrade_core::brokers::Broker;
use flinttrade_core::codes::{Exchange, OptionKind, Product, Side};
use flinttrade_core::instrument::symbol::{ContractExpiry, parse_contract};
use flinttrade_core::instrument::{InstrumentKind, SymbolStyle};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::safety::closed::{Carried, Fill};
use flinttrade_core::session::{Contract, Instrument, Venue};
use flinttrade_engine::contracts::ContractListings as _;
use flinttrade_engine::live::{
    LiveAccounts, LiveInputs, LivePosition, OpenOrder, OrderBody, Unread, reduces,
};
use flinttrade_engine::margins::Opening as NewPosition;
use flinttrade_engine::market::LoadedMarket;
use flinttrade_feed::model::InstrumentId;
use flinttrade_feed::subscribe::key_for;
use flinttrade_store::broker_trades::{AccountDay as TradedDay, BrokerFill, Opening};
use time::format_description::well_known::Rfc3339;
use time::macros::{format_description, offset};
use time::{Date, OffsetDateTime, PrimitiveDateTime};
use tokio::runtime::Handle;

use super::Accounts;
use super::loss_watch::AccountDay;
use super::names::{Called, Names};
use super::seen::{Comparisons, Row};
use crate::link::AccountRef;
use crate::previous_close::{Named, PreviousCloses};
use crate::prices::hub::Clock;

/// How long the books of an account are used again.
const FRESH: Duration = Duration::from_secs(1);
/// How long one set of reads may take.
const READ_LIMIT: Duration = Duration::from_secs(5);

/// How long a price waits for the exchanges' files, which go on loading.
const CLOSES_LIMIT: Duration = Duration::from_secs(2);

/// An account's books, read together. `None` marks one that could not be
/// read, or not whole.
struct Books {
    /// The positions that could be read, and whether that is all of them.
    positions: Vec<Position>,
    all_positions: bool,
    holdings: Option<Vec<Holding>>,
    orders: Option<Vec<OrderRow>>,
    trades: Option<Vec<Trade>>,
    funds: Option<Funds>,
}

/// The books added up, one instrument at a time.
struct Added {
    nets: Vec<Net>,
    /// The rows of instruments whose books disagree, as the broker has them.
    odd: Vec<Position>,
}

/// A signed-in account ready to be read.
pub(super) struct Desk {
    pub(super) account: AccountRef,
    broker: Arc<dyn BrokerAccount>,
    pub(super) session: Arc<BrokerSession>,
    /// Which broker it is at.
    pub(super) at: Broker,
    /// What that broker calls each contract.
    names: Called,
}

/// When an account's books were read, in which session, and the books.
type Kept = (Instant, Arc<BrokerSession>, Arc<Books>);

/// The Live account reads over the accounts signed in here.
pub struct LiveReads {
    accounts: Arc<Accounts>,
    names: Names,
    market: Arc<LoadedMarket>,
    clock: Arc<dyn Clock>,
    runtime: Handle,
    closes: Option<Arc<PreviousCloses>>,
    kept: Mutex<HashMap<AccountRef, Kept>>,
    /// Each rupee account's profit or loss as last measured, and on which
    /// day.
    measured: Mutex<BTreeMap<String, (Date, Decimal)>>,
}

impl fmt::Debug for LiveReads {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveReads").finish_non_exhaustive()
    }
}

/// When a fill was made, as the broker writes it.
fn filled_at(text: &str) -> Option<IstDateTime> {
    let text = text.trim();
    if let Ok(at) = OffsetDateTime::parse(text, &Rfc3339) {
        return Some(IstDateTime::from_offset(at));
    }
    let named = format_description!(
        "[day]-[month repr:short case_sensitive:false]-[year] [hour]:[minute]:[second]"
    );
    let plain = format_description!("[year]-[month]-[day] [hour]:[minute]:[second]");
    let joined = format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]");
    let numbered = format_description!("[day]-[month]-[year] [hour]:[minute]:[second]");
    let time_first = format_description!("[hour]:[minute]:[second] [day]-[month]-[year]");
    PrimitiveDateTime::parse(text, named)
        .or_else(|_| PrimitiveDateTime::parse(text, plain))
        .or_else(|_| PrimitiveDateTime::parse(text, joined))
        .or_else(|_| PrimitiveDateTime::parse(text, numbered))
        .or_else(|_| PrimitiveDateTime::parse(text, time_first))
        .ok()
        .map(|at| IstDateTime::from_offset(at.assume_offset(offset!(+5:30))))
}

/// Whole units; `None` for a part of one.
fn whole(units: Decimal) -> Option<i64> {
    units.is_integer().then(|| i64::try_from(units).ok())?
}

/// The units of a position that an order on `side` closes.
pub(super) fn closing(held: &Row, side: Side) -> i64 {
    let net: Decimal = held.quantity.parse().unwrap_or_default();
    let open = match side {
        Side::Sell => net,
        Side::Buy => -net,
    };
    whole(open.trunc()).unwrap_or_default().max(0)
}

/// How the rupee is written where a row names its currency.
const RUPEES: &str = "INR";

/// The currency of a figure: a row names one only where it is not the rupee.
fn money(named: Option<&String>) -> &str {
    named.map_or(RUPEES, String::as_str)
}

/// The money the account's day began with. Kotak Neo does not say, so there
/// it is what is free and in use now, less the day's profit `made` so far. A
/// loss is not added back, so the daily loss limit comes sooner for it. Money
/// added today and pledged margin count as there from the start.
fn opening(at: Broker, funds: &Funds, made: Option<Decimal>) -> Option<Decimal> {
    if at != Broker::KotakNeo {
        return funds.opening;
    }
    let now = funds.available.checked_add(funds.used?)?;
    now.checked_sub(made?.max(Decimal::ZERO))
}

/// The margin in use. INDmoney does not say, so there it is what the day's
/// money, with the profit `made` in it, does not leave free. A loss counts as
/// in use too, which is never too little.
fn used(at: Broker, funds: &Funds, made: Option<Decimal>) -> Option<Decimal> {
    if at != Broker::IndMoney {
        return funds.used;
    }
    let all = (funds.opening?)
        .checked_add(funds.added?)?
        .checked_sub(funds.withdrawn?)?
        .checked_add(made?.max(Decimal::ZERO))?;
    Some(all.checked_sub(funds.available)?.max(Decimal::ZERO))
}

/// Whether a contract symbol, FlintTrade's or the broker's, is an option's.
fn is_option(exchange: Exchange, symbol: &str) -> bool {
    // Delta Exchange puts the kind first (`C-BTC-90000-310127`), and only what
    // is worked out from an option has one.
    if exchange == Exchange::Crypto {
        return symbol.contains('-');
    }
    !matches!(exchange, Exchange::Nse | Exchange::Bse)
        && (symbol.ends_with("CE")
            || symbol.ends_with("PE")
            || symbol.split(' ').any(|word| matches!(word, "CE" | "PE"))
            || strike_last(symbol))
}

/// Whether a symbol ends as TradeSmart writes an option's on NSE: the
/// expiry's year, `C` or `P`, then the strike (`NIFTY29DEC26C24500`).
fn strike_last(symbol: &str) -> bool {
    let start = symbol.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    let year = start.strip_suffix(['C', 'P']).unwrap_or_default();
    start.len() < symbol.len() && year.ends_with(|c: char| c.is_ascii_digit())
}

fn whole_book<T>(book: Result<Book<T>, ReadError>) -> Option<Vec<T>> {
    book.ok().filter(Book::is_whole).map(|book| book.rows)
}

impl Books {
    fn add_up(&self) -> Added {
        let holdings = self.holdings.as_deref().unwrap_or_default();
        let trades = self.trades.as_deref().unwrap_or_default();
        let instruments: BTreeSet<&str> = (self.positions.iter().map(|row| &row.instrument))
            .chain(holdings.iter().map(|row| &row.instrument))
            .chain(trades.iter().map(|row| &row.instrument))
            .map(String::as_str)
            .collect();
        let mut added = Added {
            nets: Vec::new(),
            odd: Vec::new(),
        };
        for instrument in instruments {
            let positions: Vec<Position> = (self.positions.iter())
                .filter(|row| row.instrument == instrument)
                .cloned()
                .collect();
            let holdings: Vec<Holding> = (holdings.iter())
                .filter(|row| row.instrument == instrument)
                .cloned()
                .collect();
            let trades: Vec<Trade> = (trades.iter())
                .filter(|row| row.instrument == instrument)
                .cloned()
                .collect();
            match today::nets(&positions, &holdings, &trades) {
                Ok(nets) => added.nets.extend(nets),
                Err(_) => added.odd.extend(positions),
            }
        }
        added
    }

    /// Whether everything the day's profit or loss comes from was read.
    fn all(&self) -> bool {
        self.all_positions
            && self.holdings.is_some()
            && self.orders.is_some()
            && self.trades.is_some()
            && self.funds.is_some()
    }
}

impl LiveReads {
    /// The reads over `accounts`, naming instruments by `names` and days
    /// by `market`. They block on `runtime`, so call them off its threads.
    #[must_use]
    pub fn new(
        accounts: Arc<Accounts>,
        names: Names,
        market: Arc<LoadedMarket>,
        clock: Arc<dyn Clock>,
        runtime: Handle,
    ) -> Self {
        Self {
            accounts,
            names,
            market,
            clock,
            runtime,
            closes: None,
            kept: Mutex::default(),
            measured: Mutex::default(),
        }
    }

    /// Takes the previous close a broker does not give from `closes`.
    #[must_use]
    pub fn with_closes(mut self, closes: Arc<PreviousCloses>) -> Self {
        self.closes = Some(closes);
        self
    }

    /// The broker's prices of `asked`, those of what `nets` began the day
    /// with given the exchange's previous close where it gives none.
    fn prices(
        &self,
        desk: &Desk,
        nets: &[Net],
        asked: &[String],
    ) -> Option<BTreeMap<String, Price>> {
        let prices = self.wait(desk.broker.prices(&desk.session, asked))?;
        let mut prices = self.heard(desk, prices)?;
        let Some(closes) = self.closes.as_ref() else {
            return Some(prices);
        };
        let now = self.clock.now();
        let without: Vec<(&str, Named)> = nets
            .iter()
            .filter(|net| !net.opening.is_zero())
            .filter(|net| {
                let price = prices.get(&net.instrument);
                price.is_some_and(|price| price.previous_close.is_none())
            })
            .filter_map(|net| {
                let key = net.instrument.as_str();
                let symbol = desk.names.symbol(net.exchange.code(), key, now)?;
                Some((key, (net.exchange, symbol)))
            })
            .collect();
        if without.is_empty() {
            return Some(prices);
        }
        let named = without.iter().map(|(_, named)| named.clone()).collect();
        let found = Arc::clone(closes).of(named);
        let found = self
            .runtime
            .block_on(async { tokio::time::timeout(CLOSES_LIMIT, found).await })
            .unwrap_or_default();
        for (key, named) in without {
            if let Some(price) = prices.get_mut(key) {
                price.previous_close = found.get(&named).copied();
            }
        }
        Some(prices)
    }

    fn wait<T>(&self, read: impl Future<Output = T>) -> Option<T> {
        self.runtime
            .block_on(async { tokio::time::timeout(READ_LIMIT, read).await })
            .ok()
    }

    /// The account `selector` (`upstox:main`) names, when it is signed in.
    pub(super) fn desk(&self, selector: &str) -> Option<Desk> {
        let (adapter, name) = selector.split_once(':')?;
        let at = Broker::from_code(adapter)?;
        let names = self.names.of(at);
        let account = AccountRef::parse(&format!("{adapter}/{name}"))?;
        let broker = Arc::clone(self.accounts.broker(adapter)?);
        self.runtime.block_on(self.accounts.wake());
        let session = self.accounts.session(&account)?;
        Some(Desk {
            account,
            broker,
            session,
            at,
            names,
        })
    }

    /// The rupees a broker signed in to here blocks for `opening` on its own;
    /// `None` when none of them says. It blocks.
    #[must_use]
    pub fn margin_anywhere(&self, opening: &NewPosition) -> Option<Decimal> {
        let at = self.clock.now();
        let asked: InstrumentId = opening.instrument.parse().ok()?;
        let exchange = asked.exchange().code();
        let symbol = (self.names.upstox).symbol(exchange, &key_for(&asked).ok()?, at)?;
        self.runtime.block_on(self.accounts.wake());
        self.accounts
            .signed_in()
            .into_iter()
            .find_map(|(place, _)| {
                let desk = self.desk(&format!("{}:{}", place.adapter, place.account))?;
                let order = MarginFor {
                    instrument: desk.names.key(exchange, &symbol, at)?,
                    side: opening.side,
                    product: opening.product,
                    units: i64::try_from(opening.units).ok()?,
                    price: opening.price,
                };
                let margin = self.wait(desk.broker.margin(&desk.session, &order))?;
                self.heard(&desk, margin)
            })
    }

    /// Every account FlintTrade holds, by selector, and whether it is at a
    /// broker signed in to here; `None` when they cannot be read.
    #[must_use]
    pub fn accounts(&self) -> Option<Vec<(String, bool)>> {
        let held = self.runtime.block_on(self.accounts.everywhere())?;
        let told = held.into_iter().map(|place| {
            let here = self.accounts.broker(&place.adapter).is_some();
            (format!("{}:{}", place.adapter, place.account), here)
        });
        Some(told.collect())
    }

    /// Every account signed in here, with its session.
    pub(super) fn signed_in(&self) -> Vec<(AccountRef, Arc<BrokerSession>)> {
        self.runtime.block_on(self.accounts.wake());
        self.accounts.signed_in()
    }

    pub(super) fn comparisons(&self) -> &Comparisons {
        &self.accounts.comparisons
    }

    pub(super) fn now(&self) -> IstDateTime {
        self.clock.now()
    }

    pub(super) const fn names(&self) -> &Names {
        &self.names
    }

    pub(super) const fn runtime(&self) -> &Handle {
        &self.runtime
    }

    /// The contract's last price, asked of the broker now.
    pub(super) fn last_price(&self, desk: &Desk, exchange: &str, symbol: &str) -> Option<Decimal> {
        let key = desk.names.key(exchange, symbol, self.clock.now())?;
        let asked = [key];
        let prices = self.wait(desk.broker.prices(&desk.session, &asked))?;
        let prices = self.heard(desk, prices)?;
        asked.first().and_then(|key| Some(prices.get(key)?.last))
    }

    /// Reads the account afresh from here on: something was written to it.
    /// `ended` when the broker no longer takes the session.
    pub(super) fn written(&self, desk: &Desk, ended: bool) {
        self.forget(&desk.account);
        if ended {
            self.accounts.ended(&desk.account, &desk.session);
        }
    }

    /// Reads the account afresh from here on.
    pub(super) fn forget(&self, account: &AccountRef) {
        self.kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(account);
    }

    /// The broker the account is at, when it is signed in to here.
    pub(super) fn broker(&self, account: &AccountRef) -> Option<Arc<dyn BrokerAccount>> {
        self.accounts.broker(&account.adapter).cloned()
    }

    /// `answer`'s value. A session the broker no longer takes is forgotten.
    fn heard<T>(&self, desk: &Desk, answer: Result<T, ReadError>) -> Option<T> {
        if matches!(answer, Err(ReadError::SignInNeeded)) {
            self.accounts.ended(&desk.account, &desk.session);
        }
        answer.ok()
    }

    /// The account's books, no older than [`FRESH`]; `None` when its
    /// positions could not be asked for at all.
    fn books(&self, desk: &Desk) -> Option<Arc<Books>> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((read, session, books)) = kept.get(&desk.account)
            && read.elapsed() < FRESH
            && Arc::ptr_eq(session, &desk.session)
        {
            return Some(Arc::clone(books));
        }
        kept.remove(&desk.account);
        // From before the first answer, so a book is never older than it says.
        let asked = Instant::now();
        let (broker, session) = (&desk.broker, &desk.session);
        let (positions, holdings, orders, trades, funds) = self.wait(async {
            tokio::join!(
                broker.positions(session),
                broker.holdings(session),
                broker.orders(session),
                broker.trades(session),
                broker.funds(session),
            )
        })?;
        let positions = self.heard(desk, positions)?;
        let books = Arc::new(Books {
            all_positions: positions.is_whole(),
            positions: positions.rows,
            holdings: whole_book(holdings),
            orders: whole_book(orders),
            trades: whole_book(trades),
            funds: funds.ok(),
        });
        kept.insert(
            desk.account.clone(),
            (asked, Arc::clone(&desk.session), Arc::clone(&books)),
        );
        Some(books)
    }

    /// The account's whole order book as it is now, each order with
    /// FlintTrade's symbol where it has one; `None` when it cannot be read or
    /// some of it cannot be told.
    pub(super) fn order_book(&self, desk: &Desk) -> Option<Vec<(Option<String>, OrderRow)>> {
        self.written(desk, false);
        let books = self.books(desk)?;
        let at = self.clock.now();
        let named = books.orders.as_ref()?.iter().map(|order| {
            let symbol = desk
                .names
                .symbol(order.exchange.code(), &order.instrument, at);
            (symbol, order.clone())
        });
        Some(named.collect())
    }

    /// Every order of the account's day as the broker has it now, asked for
    /// alone; `None` when they cannot be read or some of them cannot be told.
    pub(super) fn orders_now(&self, selector: &str) -> Option<Vec<OrderRow>> {
        let desk = self.desk(selector)?;
        let orders = self.wait(desk.broker.orders(&desk.session))?;
        whole_book(Ok(self.heard(&desk, orders)?))
    }

    /// FlintTrade's symbol for a broker's instrument, else the broker's own:
    /// it still counts as held, and matches no order's.
    fn symbol(
        names: &Called,
        exchange: Exchange,
        key: &str,
        brokers: &str,
        at: IstDateTime,
    ) -> String {
        names
            .symbol(exchange.code(), key, at)
            .unwrap_or_else(|| brokers.to_owned())
    }

    fn held(names: &Called, added: &Added, at: IstDateTime) -> Vec<LivePosition> {
        let row =
            |exchange: Exchange, key: &str, symbol: &str, product: Product, units: Decimal| {
                LivePosition {
                    symbol: Self::symbol(names, exchange, key, symbol, at),
                    exchange: exchange.code().to_owned(),
                    product: product.code().to_owned(),
                    quantity: units.normalize().to_string(),
                }
            };
        let nets = added
            .nets
            .iter()
            .filter(|net| !net.now.is_zero())
            .map(|net| {
                row(
                    net.exchange,
                    &net.instrument,
                    &net.symbol,
                    net.product,
                    net.now,
                )
            });
        let odd = added
            .odd
            .iter()
            .filter(|held| !held.quantity.is_zero())
            .map(|held| {
                row(
                    held.exchange,
                    &held.instrument,
                    &held.symbol,
                    held.product,
                    held.quantity,
                )
            });
        nets.chain(odd).collect()
    }

    fn resting(names: &Called, books: &Books, at: IstDateTime) -> Option<Vec<OpenOrder>> {
        books
            .orders
            .as_ref()?
            .iter()
            .filter(|order| today::is_working(order))
            .map(|order| {
                Some(OpenOrder {
                    order_id: order.order_id.clone(),
                    symbol: Self::symbol(
                        names,
                        order.exchange,
                        &order.instrument,
                        &order.symbol,
                        at,
                    ),
                    exchange: order.exchange.code().to_owned(),
                    side: order.side,
                    product: order.product,
                    order_type: order.order_type,
                    quantity: whole(order.quantity)?,
                    price: order.price.unwrap_or_default(),
                    trigger_price: order.trigger_price.unwrap_or_default(),
                })
            })
            .collect()
    }

    /// What was held as the day began. Where the average of what is left of
    /// it is not known, as once it has traded today, the previous close
    /// stands in, as in the day's profit or loss.
    fn carried(
        names: &Called,
        nets: &[Net],
        prices: &BTreeMap<String, Price>,
        at: IstDateTime,
    ) -> Option<Vec<Carried>> {
        nets.iter()
            .filter(|net| !net.opening.is_zero())
            .map(|net| {
                Some(Carried {
                    symbol: Self::symbol(names, net.exchange, &net.instrument, &net.symbol, at),
                    exchange: net.exchange.code().to_owned(),
                    product: net.product.code().to_owned(),
                    quantity: whole(net.opening)?,
                    average: net
                        .opening_average
                        .or_else(|| prices.get(&net.instrument)?.previous_close)?,
                })
            })
            .collect()
    }

    fn fills(names: &Called, books: &Books, at: IstDateTime) -> Option<Vec<Fill>> {
        let mut fills = books
            .trades
            .as_ref()?
            .iter()
            .map(|trade| {
                Some(Fill {
                    order_id: trade.order_id.clone(),
                    symbol: Self::symbol(
                        names,
                        trade.exchange,
                        &trade.instrument,
                        &trade.symbol,
                        at,
                    ),
                    exchange: trade.exchange.code().to_owned(),
                    product: trade.product.code().to_owned(),
                    side: trade.side,
                    quantity: whole(trade.quantity)?,
                    price: trade.price,
                    at: filled_at(trade.traded_at.as_deref()?)?,
                })
            })
            .collect::<Option<Vec<Fill>>>()?;
        fills.sort_by_key(|fill| fill.at.as_offset());
        Some(fills)
    }

    /// The options' net delta and vega with `order` in; `None` when they are
    /// not known.
    fn greeks(
        &self,
        desk: &Desk,
        books: &Books,
        nets: &[Net],
        (order, key): (&OrderBody, &str),
    ) -> Option<(f64, f64)> {
        let held: Vec<(&str, Decimal)> = nets
            .iter()
            .filter(|net| !net.now.is_zero() && is_option(net.exchange, &net.symbol))
            .map(|net| (net.instrument.as_str(), net.now))
            .collect();
        let resting: Vec<(&str, Decimal)> = books
            .orders
            .as_ref()?
            .iter()
            .filter(|row| today::is_working(row) && is_option(row.exchange, &row.symbol))
            .map(|row| (row.instrument.as_str(), today::working_units(row)))
            .collect();
        let exchange = Exchange::from_code(&order.exchange).ok()?;
        let units = Decimal::from(order.quantity);
        let units = match order.side {
            flinttrade_core::codes::Side::Buy => units,
            flinttrade_core::codes::Side::Sell => -units,
        };
        let added: Vec<(&str, Decimal)> = is_option(exchange, &order.symbol)
            .then_some((key, units))
            .into_iter()
            .collect();
        let options: BTreeSet<&str> = held
            .iter()
            .chain(&resting)
            .chain(&added)
            .map(|(key, _)| *key)
            .collect();
        let options: Vec<String> = options.into_iter().map(ToOwned::to_owned).collect();
        let each = match self.wait(desk.broker.greeks(&desk.session, &options))? {
            Err(ReadError::Unsupported) => self.worked_out(desk, &options)?,
            each => self.heard(desk, each)?,
        };
        today::greeks(&held, &resting, &added, &each)
    }

    /// The Greeks of `options` at a broker that gives none, from the last
    /// prices of each and of what it is on. `None` unless all are known.
    fn worked_out(&self, desk: &Desk, options: &[String]) -> Option<BTreeMap<String, Greek>> {
        let now = self.clock.now();
        let mut terms = Vec::new();
        for key in options {
            let exchange = [Exchange::Nfo, Exchange::Bfo]
                .into_iter()
                .find(|exchange| desk.names.symbol(exchange.code(), key, now).is_some())?;
            let symbol = desk.names.symbol(exchange.code(), key, now)?;
            let contract = parse_contract(SymbolStyle::Canonical, &symbol)?;
            let ContractExpiry::Date(expiry) = contract.expiry else {
                return None;
            };
            let kind = match contract.kind {
                InstrumentKind::Call => OptionKind::Call,
                InstrumentKind::Put => OptionKind::Put,
                _ => return None,
            };
            let on = desk
                .names
                .underlying_key(exchange.code(), &contract.underlying)?;
            terms.push((key, kind, contract.strike?, expiry, on));
        }
        let mut asked: BTreeSet<&String> = terms.iter().map(|(.., on)| on).collect();
        asked.extend(options);
        let asked: Vec<String> = asked.into_iter().cloned().collect();
        let prices = self.wait(desk.broker.prices(&desk.session, &asked))?;
        let prices = self.heard(desk, prices)?;
        terms
            .into_iter()
            .map(|(key, kind, strike, expiry, on)| {
                let (last, on) = (prices.get(key)?.last, prices.get(&on)?.last);
                let greek = today::greek(kind, strike, expiry, now, last, on)?;
                Some((key.clone(), greek))
            })
            .collect()
    }
}

impl LiveReads {
    /// The account's day as the broker has it now; `None` when anything it
    /// comes from could not be read.
    pub(super) fn day(&self, selector: &str) -> Option<AccountDay> {
        let desk = self.desk(selector)?;
        let books = self.books(&desk)?;
        let added = books.add_up();
        if !books.all() || !added.odd.is_empty() {
            return None;
        }
        let asked: Vec<String> = today::priced(&added.nets)
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
        let prices = if asked.is_empty() {
            BTreeMap::new()
        } else {
            self.prices(&desk, &added.nets, &asked)?
        };
        let funds = books.funds.as_ref()?;
        let pnl = today::profit(&added.nets, &prices).ok()?;
        let rupees = |currency: &Option<String>| money(currency.as_ref()) == RUPEES;
        let mut traded = added.nets.clone();
        traded.retain(|net| !matches!(net.product, Product::Cnc | Product::Mtf));
        let in_rupees =
            rupees(&funds.currency) && books.positions.iter().all(|row| rupees(&row.currency));
        if in_rupees {
            self.measured
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(selector.to_owned(), (self.clock.now().date(), pnl));
        }
        Some(AccountDay {
            pnl,
            traded: today::profit(&traded, &prices).ok()?,
            opening: opening(desk.at, funds, Some(pnl)),
            rupees: in_rupees,
            held: Self::held(&desk.names, &added, self.clock.now())
                .into_iter()
                .map(|held| (held.exchange, held.symbol))
                .collect(),
            waiting: books.orders.as_ref()?.iter().any(today::is_working),
        })
    }

    /// All the account holds, and the session it was read in; `None` unless
    /// its positions, holdings and trades were read whole and agree.
    pub(super) fn whole(&self, selector: &str) -> Option<(Arc<BrokerSession>, Vec<Row>)> {
        let desk = self.desk(selector)?;
        let books = self.books(&desk)?;
        let added = books.add_up();
        let read = books.all_positions && books.holdings.is_some() && books.trades.is_some();
        if !read || !added.odd.is_empty() {
            return None;
        }
        let at = self.clock.now();
        let held = added.nets.iter().filter(|net| !net.now.is_zero());
        let rows = held.map(|net| Row {
            instrument: net.instrument.clone(),
            symbol: Self::symbol(&desk.names, net.exchange, &net.instrument, &net.symbol, at),
            exchange: net.exchange.code().to_owned(),
            product: net.product.code().to_owned(),
            quantity: net.now.normalize().to_string(),
        });
        Some((Arc::clone(&desk.session), rows.collect()))
    }

    /// What the broker keeps for the account, as it is now; `None` when it
    /// cannot be read, or not whole.
    pub(super) fn kept_at_broker(&self, desk: &Desk) -> Option<Vec<KeptAtBroker>> {
        let kept = self.wait(desk.broker.kept(&desk.session))?;
        whole_book(Ok(self.heard(desk, kept)?))
    }

    /// The broker's own daily loss exit; `None` when it did not say.
    pub(super) fn loss_exit(&self, desk: &Desk) -> Option<Option<LossExit>> {
        let on = self.wait(desk.broker.loss_exit(&desk.session))?;
        self.heard(desk, on)
    }

    /// Asks the broker to close positions at `loss` today. Read what it has
    /// to know whether it does.
    pub(super) fn set_loss_exit(&self, desk: &Desk, loss: Decimal) {
        if let Some(set) = self.wait(desk.broker.set_loss_exit(&desk.session, loss)) {
            self.heard(desk, set);
        }
    }

    /// Asks the broker to end its daily loss exit. Read what it has to know
    /// whether it did.
    pub(super) fn end_loss_exit(&self, desk: &Desk) {
        if let Some(ended) = self.wait(desk.broker.end_loss_exit(&desk.session)) {
            self.heard(desk, ended);
        }
    }

    /// FlintTrade's symbol for the contract of an exit the broker keeps.
    pub(super) fn kept_name(&self, desk: &Desk, kept: &KeptAtBroker) -> Option<String> {
        desk.names
            .symbol(kept.exchange.code(), &kept.instrument, self.clock.now())
    }

    /// The broker's key for a contract.
    pub(super) fn key(&self, desk: &Desk, exchange: &str, symbol: &str) -> Option<String> {
        desk.names.key(exchange, symbol, self.clock.now())
    }

    /// The units of a position that an order on `side` can close, and how
    /// many of them no other order waits to close, of the day or kept by the
    /// broker. `None` unless all of that was read whole, now.
    pub(super) fn free_to_close(
        &self,
        desk: &Desk,
        selector: &str,
        (exchange, symbol): (&str, &str),
        (side, product): (Side, Product),
    ) -> Option<(i64, i64)> {
        self.written(desk, false);
        let key = self.key(desk, exchange, symbol)?;
        // The exits first, so that one that fills in between is not missed.
        let kept = self.kept_at_broker(desk)?;
        let resting = self.open_orders(selector)?;
        let (_, held) = self.whole(selector)?;
        let open = held
            .iter()
            .filter(|row| row.instrument == key && row.product == product.code())
            .map(|row| closing(row, side))
            .fold(0_i64, i64::saturating_add);
        let day = resting
            .iter()
            .filter(|order| order.symbol.eq_ignore_ascii_case(symbol))
            .filter(|order| order.exchange.eq_ignore_ascii_case(exchange))
            .filter(|order| order.side == side && order.product == product)
            .map(|order| order.quantity);
        let kept = kept
            .iter()
            .filter(|kept| kept.instrument == key)
            .filter(|kept| kept.side == side && kept.product == product)
            // Part of a unit counts as one.
            .map(|kept| whole(kept.quantity.ceil()).unwrap_or(i64::MAX));
        let waiting = day.chain(kept).fold(0_i64, i64::saturating_add);
        Some((open, open.saturating_sub(waiting)))
    }

    /// The delivery shares of `symbol` the account owns, those of earlier
    /// days and today's trades together; 0 when they cannot be read whole.
    pub(super) fn shares(&self, desk: &Desk, selector: &str, exchange: &str, symbol: &str) -> i64 {
        self.written(desk, false);
        let owned = self
            .key(desk, exchange, symbol)
            .and_then(|key| Some((key, self.whole(selector)?.1)));
        owned.map_or(0, |(key, held)| {
            held.iter()
                .filter(|row| row.instrument == key && row.product == Product::Cnc.code())
                .map(|row| closing(row, Side::Sell))
                .fold(0, i64::saturating_add)
        })
    }

    /// Whether any exchange the account trades on is open.
    pub(super) fn any_open(&self, selector: &str) -> bool {
        // Delta Exchange never closes, and no other broker trades there.
        let crypto = Broker::from_code(selector.split(':').next().unwrap_or_default());
        let crypto = crypto == Some(Broker::Delta);
        Venue::ALL
            .iter()
            .filter(|venue| venue.runner_schedule().always_open == crypto)
            .any(|venue| self.open(venue.code(), None))
    }

    /// The account's fills today and what its contracts began the day with;
    /// `None` unless every book was read and agrees. `ended` says the day's
    /// trade is over.
    pub(super) fn trades(&self, selector: &str, ended: bool) -> Option<TradedDay> {
        let desk = self.desk(selector)?;
        let books = self.books(&desk)?;
        let added = books.add_up();
        if !books.all_positions || books.holdings.is_none() || !added.odd.is_empty() {
            return None;
        }
        let now = self.clock.now();
        let mut unnamed = Vec::new();
        let mut contract = |exchange: Exchange, key: &str, theirs: &str, product: Product| {
            let ours = desk.names.symbol(exchange.code(), key, now);
            let known = ours.is_some();
            let symbol = ours.unwrap_or_else(|| theirs.to_owned());
            let contract = [exchange.code(), &symbol, product.code()].map(str::to_owned);
            if !known {
                unnamed.push(contract.clone());
            }
            contract
        };
        let fills = books.trades.as_ref()?.iter().map(|trade| {
            let (key, theirs) = (&trade.instrument, &trade.symbol);
            let contract = contract(trade.exchange, key, theirs, trade.product);
            let terms = self.names.upstox.terms(&contract[0], &contract[1], now);
            Some(BrokerFill {
                trade_id: trade.trade_id.clone(),
                order_id: trade.order_id.clone(),
                contract,
                side: trade.side,
                quantity: whole(trade.quantity).filter(|units| *units > 0)?,
                price: trade.price,
                // Yesterday's list still there: the broker's day has not begun.
                at: filled_at(trade.traded_at.as_deref()?).filter(|at| at.date() == now.date())?,
                lot: terms.map(|terms| terms.lot_size),
            })
        });
        let fills = fills.collect::<Option<_>>()?;
        let openings = added.nets.iter().map(|net| {
            Some(Opening {
                contract: contract(net.exchange, &net.instrument, &net.symbol, net.product),
                quantity: whole(net.opening)?,
                average: net.opening_average,
            })
        });
        let openings = openings.collect::<Option<_>>()?;
        Some(TradedDay {
            day: now.date(),
            fills,
            openings,
            unnamed,
            ended,
        })
    }

    /// Whether `exchange` trades `symbol` now, or any contract when none is
    /// given. One whose holiday list is not here goes by the usual hours.
    pub(super) fn open(&self, exchange: &str, symbol: Option<&str>) -> bool {
        let Some(venue) = Venue::parse(exchange) else {
            return true;
        };
        let now = self.clock.now();
        // A name that cannot be read goes by its exchange's hours.
        let symbol = symbol
            .filter(|name| Contract::from_canonical_symbol(Some(name)) != Contract::Unreadable);
        let instrument = Instrument {
            symbol,
            contract: Contract::from_canonical_symbol(symbol),
            expiry_calendar: None,
            risk_increasing: false,
            pre_open: false,
        };
        self.market
            .calendar(exchange, now.date())
            .unwrap_or_default()
            .session_active(venue, now, &instrument)
    }
}

impl LiveAccounts for LiveReads {
    fn together(&self) -> Option<Decimal> {
        let today = self.clock.now().date();
        self.measured
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .filter(|(day, _)| *day == today)
            .map(|(_, pnl)| *pnl)
            .reduce(|sum, pnl| sum.saturating_add(pnl))
    }

    fn safety_inputs(&self, selector: &str, order: &OrderBody) -> Result<LiveInputs, Unread> {
        let now = self.clock.now();
        let calendar = self
            .market
            .calendar(&order.exchange, now.date())
            .ok_or(Unread::Calendar)?;
        let desk = self.desk(selector).ok_or(Unread::Account)?;
        let names = &desk.names;
        let key = names
            .key(&order.exchange, &order.symbol, now)
            .ok_or(Unread::Contract)?;
        let books = self.books(&desk).ok_or(Unread::Positions)?;
        let added = books.add_up();
        let positions = Self::held(names, &added, now);

        let mut asked = today::priced(&added.nets);
        asked.insert(&key);
        let asked: Vec<String> = asked.into_iter().map(ToOwned::to_owned).collect();
        let prices = self.prices(&desk, &added.nets, &asked).unwrap_or_default();

        // An order that only closes a position is not held back for want of
        // its Greeks.
        let closes = Self::resting(names, &books, now)
            .is_some_and(|resting| reduces(order, &positions, &resting));
        let (net_delta, net_vega) = if closes {
            (0.0, 0.0)
        } else {
            self.greeks(&desk, &books, &added.nets, (order, &key))
                .ok_or(if books.orders.is_none() {
                    Unread::Orders
                } else {
                    Unread::Greeks
                })?
        };

        let carried = Self::carried(names, &added.nets, &prices, now);
        let fills = Self::fills(names, &books, now);
        let made = today::profit(&added.nets, &prices).ok();
        let used = (books.funds.as_ref()).and_then(|funds| used(desk.at, funds, made));
        let currency = (books.funds.as_ref()).map(|funds| money(funds.currency.as_ref()));
        let one_money = books
            .positions
            .iter()
            .all(|row| Some(money(row.currency.as_ref())) == currency);
        let sound = books.all()
            && added.odd.is_empty()
            && carried.is_some()
            && fills.is_some()
            && used.is_some()
            && one_money;
        let daily_pnl = made.filter(|_| sound);
        let used = used.unwrap_or_default();
        Ok(LiveInputs {
            rupees: currency.is_none_or(|own| own == RUPEES),
            ltp: prices.get(&key).map(|price| price.last),
            positions,
            waiting: 0,
            used_margin: used,
            total_balance: books
                .funds
                .as_ref()
                .map(|funds| funds.available.saturating_add(used))
                .unwrap_or_default(),
            net_delta,
            net_vega,
            daily_pnl,
            starting_capital: (books.funds.as_ref())
                .and_then(|funds| opening(desk.at, funds, made)),
            carried: carried.unwrap_or_default(),
            fills: fills.unwrap_or_default(),
            calendar,
            expiry_calendar: None,
        })
    }

    fn open_order(&self, selector: &str, order_id: &str) -> Option<OpenOrder> {
        self.open_orders(selector)?
            .into_iter()
            .find(|order| order.order_id == order_id)
    }

    fn open_orders(&self, selector: &str) -> Option<Vec<OpenOrder>> {
        let desk = self.desk(selector)?;
        let books = self.books(&desk)?;
        Self::resting(&desk.names, &books, self.clock.now())
    }

    fn required_margin(&self, selector: &str, order: &OrderBody) -> Option<Decimal> {
        let desk = self.desk(selector)?;
        let instrument = desk
            .names
            .key(&order.exchange, &order.symbol, self.clock.now())?;
        let asked = MarginFor {
            instrument,
            side: order.side,
            product: order.product,
            units: order.quantity,
            price: Some(order.price).filter(|price| *price > Decimal::ZERO),
        };
        let margin = self.wait(desk.broker.margin(&desk.session, &asked))?;
        self.heard(&desk, margin)
    }

    fn positions(&self, selector: &str) -> Option<Vec<LivePosition>> {
        let desk = self.desk(selector)?;
        let books = self.books(&desk)?;
        Some(Self::held(&desk.names, &books.add_up(), self.clock.now()))
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::{Exchange, filled_at, is_option};

    #[test]
    fn an_option_is_known_however_a_broker_names_it() {
        for symbol in [
            "NIFTY29DEC2624500CE",
            "NIFTY26DEC24500PE",
            "NIFTY 24500 CE 29 DEC 26",
            "NIFTY29DEC26C24500",
            "M&M29DEC26P102.5",
        ] {
            assert!(is_option(Exchange::Nfo, symbol), "{symbol}");
        }
        for symbol in ["NIFTY29DEC26F", "NIFTY26DECFUT", "NIFTY FUT 29 DEC 26"] {
            assert!(!is_option(Exchange::Nfo, symbol), "{symbol}");
        }
        assert!(!is_option(Exchange::Nse, "RELIANCE"), "a share");
    }

    #[test]
    fn a_fills_time_is_read_however_a_broker_writes_it() {
        for text in [
            "2026-12-02T09:31:03+05:30",
            "02-Dec-2026 09:31:03",
            "2026-12-02 09:31:03",
            "02-12-2026 09:31:03",
            "09:31:03 02-12-2026",
            "2026-12-02T09:31:03",
        ] {
            let at = filled_at(text).map(|at| at.as_offset());
            assert_eq!(at, Some(datetime!(2026-12-02 09:31:03 +5:30)), "{text}");
        }
        assert_eq!(filled_at("09:31:03"), None, "no day");
    }
}
