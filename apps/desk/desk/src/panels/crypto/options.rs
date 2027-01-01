//! The options side of the Crypto widget: one coin's options that expire on
//! one day, calls and puts on either side of their strikes. A press on a
//! price shows what buying it, or selling it first, would block, cost and
//! risk ([`flinttrade_view::crypto_options`]). Its other page is the coin's
//! volatility surface over several of its days
//! ([`flinttrade_desk_core::surface_view::of_coin`]).

use std::time::{Duration, Instant};

use flinttrade_core::codes::Side;
use flinttrade_core::practice::crypto_options::OptionName;
use flinttrade_desk_core::engine::{Reader, client::LinkError};
use flinttrade_desk_core::surface_view::{self, Surface};
use flinttrade_view::crypto_options::{OptionRow, OptionTable, Plan, strike, title};
use flinttrade_view::engine::ListedDay;
use flinttrade_view::words::crypto_options as o;
use flinttrade_view::words::study as v;
use time::Date;

use super::*;
use crate::panels::study_pages;

/// The strikes shown on either side of the coin's price.
const NEAR: usize = 8;
/// The days offered.
const DAYS: usize = 8;
/// How long a surface stands: it takes one read for each day.
const SURFACE_FRESH: Duration = Duration::from_secs(30);

pub(super) mod press {
    pub const FUTURES: &str = "side-futures";
    pub const OPTIONS: &str = "side-options";
    pub const BACK: &str = "back-options";
    pub const COIN: &str = "coin-";
    pub const DAY: &str = "day-";
    pub const ONE_DAY: &str = "view-day";
    pub const SURFACE: &str = "view-surface";
}

/// The options of a day, `None` while they are read.
pub(super) type Known = Option<CompanyRead<OptionTable>>;

/// The coin and the expiry the prices are read for.
type Wanted = (Option<String>, Option<Date>);

/// A coin's surface and when it was read, `None` while it is.
type Over = Option<CompanyRead<(Option<Surface>, IstDateTime)>>;

/// Which options are looked at, and what was read.
#[derive(Default)]
pub(super) struct Chain {
    /// The options' side is shown.
    pub open: bool,
    coin: Option<String>,
    expiry: Option<Date>,
    /// The option looked at.
    pub on: Option<String>,
    known: Known,
    asked: Option<(Instant, Wanted, bool)>,
    reading: Option<Task<()>>,
    /// The surface is shown in place of one day.
    surface: bool,
    over: Over,
    asked_over: Option<(Instant, Option<String>, bool)>,
    reading_over: Option<Task<()>>,
}

/// What the page shows of them.
#[derive(Clone, Debug)]
pub struct Shown<'a> {
    /// The prices.
    pub known: &'a Known,
    /// The option looked at.
    pub on: Option<&'a str>,
    /// The surface, where it is shown in place of one day.
    pub surface: Option<&'a Over>,
}

impl Chain {
    pub fn shown(&self) -> Option<Shown<'_>> {
        self.open.then_some(Shown {
            known: &self.known,
            on: self.on.as_deref(),
            surface: self.surface.then_some(&self.over),
        })
    }

    /// Drops the prices, to be read afresh.
    pub fn forget(&mut self) {
        self.known = None;
        self.asked = None;
        self.reading = None;
        self.forget_surface();
    }

    fn forget_surface(&mut self) {
        self.over = None;
        self.asked_over = None;
        self.reading_over = None;
    }

    fn table(&self) -> Option<&OptionTable> {
        match &self.known {
            Some(CompanyRead::Read(table)) => Some(table),
            _ => None,
        }
    }

    /// The option looked at, with its coin's price.
    fn row(&self) -> Option<(&OptionRow, Decimal)> {
        let table = self.table()?;
        Some((table.find(self.on.as_deref()?)?, table.index?))
    }

    /// The coin or the day pressed; `false` when it was neither.
    fn choose(&mut self, id: &str) -> bool {
        if let Some(coin) = id.strip_prefix(press::COIN) {
            // The days of another coin are its own.
            (self.coin, self.expiry) = (Some(coin.to_owned()), None);
            self.known = None;
            self.forget_surface();
        } else if let Some(day) = id.strip_prefix(press::DAY) {
            let days = self.table().map(|table| table.expiries.as_slice());
            let day = days.and_then(|days| days.iter().find(|one| one.0.to_string() == day));
            self.expiry = day.map(|day| day.0);
            self.known = None;
        } else if [press::ONE_DAY, press::SURFACE].contains(&id) {
            self.surface = id == press::SURFACE;
        } else {
            return false;
        }
        true
    }
}

/// Every day of `coin`'s that the surface shows, one after the other; a day
/// that can't be read is left out. Slow, for a background thread.
fn read_surface(
    reader: &Reader,
    coin: Option<&str>,
) -> Result<CompanyRead<(Option<Surface>, IstDateTime)>, LinkError> {
    let read = |expiry| {
        reader
            .client
            .price_crypto_options(&reader.session, coin, expiry)
    };
    let first = match read(None)? {
        CompanyRead::Read(table) => table,
        CompanyRead::None => return Ok(CompanyRead::None),
        CompanyRead::SignIn => return Ok(CompanyRead::SignIn),
        CompanyRead::Later => return Ok(CompanyRead::Later),
        CompanyRead::Never => return Ok(CompanyRead::Never),
    };
    let days: Vec<Date> = first.expiries.iter().map(|day| day.0).collect();
    let (as_of, near) = (first.as_of, first.expiry.map(|day| day.0));
    let mut tables = vec![first];
    for day in surface_view::shown_days(&days) {
        if Some(day) == near {
            continue;
        }
        if let CompanyRead::Read(table) = read(Some(day))? {
            tables.push(table);
        }
    }
    Ok(CompanyRead::Read((surface_view::of_coin(&tables), as_of)))
}

impl CryptoPanel {
    /// Asks for the options when they were not read lately.
    pub(super) fn ask_options(&mut self, cx: &mut Context<'_, Self>) {
        if self.chain.on.is_none() {
            self.ask_surface(cx);
        }
        let wanted = (self.chain.coin.clone(), self.chain.expiry);
        let stands = self.chain.asked.as_ref().is_some_and(|(at, of, came)| {
            *of == wanted && at.elapsed() < if *came { FRESH_ONE } else { super::AGAIN }
        });
        if stands || self.chain.reading.is_some() {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        let job = cx.background_executor().spawn({
            let (coin, expiry) = wanted.clone();
            async move {
                let session = &reader.session;
                reader
                    .client
                    .price_crypto_options(session, coin.as_deref(), expiry)
            }
        });
        self.chain.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != Some(generation) {
                    return;
                }
                this.chain.reading = None;
                let read = result.unwrap_or_else(|error| {
                    let engine = this.engine.clone();
                    engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    CompanyRead::Later
                });
                let came = matches!(read, CompanyRead::Read(_));
                // One that fails keeps the prices read before; an answer for
                // a day that is no longer looked at is dropped.
                let kept = this.chain.table().is_some() && matches!(read, CompanyRead::Later);
                if !kept && wanted == (this.chain.coin.clone(), this.chain.expiry) {
                    this.chain.known = Some(read);
                }
                this.chain.asked = Some((Instant::now(), wanted, came));
                this.ask(cx);
                cx.notify();
            });
        }));
    }

    /// Asks for the surface while it is the one shown.
    fn ask_surface(&mut self, cx: &mut Context<'_, Self>) {
        let coin = self.chain.coin.clone();
        let stands = self
            .chain
            .asked_over
            .as_ref()
            .is_some_and(|(at, of, came)| {
                *of == coin && at.elapsed() < if *came { SURFACE_FRESH } else { super::AGAIN }
            });
        if !self.chain.surface || stands || self.chain.reading_over.is_some() {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        let job = cx.background_executor().spawn({
            let coin = coin.clone();
            async move { read_surface(&reader, coin.as_deref()) }
        });
        self.chain.reading_over = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != Some(generation) {
                    return;
                }
                this.chain.reading_over = None;
                let read = result.unwrap_or_else(|error| {
                    let engine = this.engine.clone();
                    engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    CompanyRead::Later
                });
                let came = matches!(read, CompanyRead::Read(_));
                // As for one day: one that fails keeps the one before.
                let kept = matches!(this.chain.over, Some(CompanyRead::Read(_)))
                    && matches!(read, CompanyRead::Later);
                if !kept {
                    this.chain.over = Some(read);
                }
                this.chain.asked_over = Some((Instant::now(), coin, came));
                cx.notify();
            });
        }));
    }

    /// Opens the option `symbol`, on its own coin and day.
    pub(super) fn look_at_option(
        &mut self,
        symbol: &str,
        name: &OptionName,
        cx: &mut Context<'_, Self>,
    ) {
        if self.chain.on.as_deref() != Some(symbol) {
            self.price.clear();
            self.kind = Kind::Market;
        }
        let here = self.chain.table().is_some_and(|table| {
            table.coin.as_deref() == Some(name.coin.as_str())
                && table.expiry == Some(ListedDay(name.expiry))
        });
        if !here {
            self.chain.known = None;
        }
        self.chain.open = true;
        self.chain.coin = Some(name.coin.clone());
        self.chain.expiry = Some(name.expiry);
        self.chain.on = Some(symbol.to_owned());
        self.ask(cx);
    }

    /// Presses of this side alone; `false` for any other.
    pub(super) fn press_options(&mut self, id: &str, cx: &mut Context<'_, Self>) -> bool {
        match id {
            press::FUTURES => self.chain.open = false,
            press::OPTIONS => self.chain.open = true,
            press::BACK => self.chain.on = None,
            id => {
                if !self.chain.choose(id) {
                    return false;
                }
            }
        }
        self.all = false;
        self.ask(cx);
        true
    }

    /// The price a new waiting order starts at.
    pub(super) fn option_mark(&self) -> Option<Decimal> {
        let (row, _) = self.chain.row()?;
        Some(row.on_step(Side::Buy, row.mark))
    }

    /// The order typed on `side`; `None` while it can't be sent.
    pub(super) fn option_order(&self, side: Side, held: &[Held]) -> Option<CryptoOrder> {
        let (row, _) = self.chain.row()?;
        let contracts = read_count(&self.count)?;
        let price = match self.kind {
            Kind::Market => row.quoted(side).unwrap_or(row.mark),
            _ => row.on_step(side, read_price(&self.price)?),
        };
        let order = CryptoOrder {
            symbol: row.symbol.clone(),
            side,
            contracts: contracts.into(),
            leverage: Some(match side {
                Side::Buy => 1,
                Side::Sell => leverage(row, self.leverage),
            }),
            kind: self.kind,
            price,
            coins: row.coins,
        }
        .against(held.iter().find(|one| one.symbol == row.symbol));
        let met = self.kind != Kind::Market || row.quoted(side).is_some() || order.closes();
        (met && self.kind.takes(side, price, row.mark)).then_some(order)
    }

    /// The order that ends what is held of the option looked at.
    pub(super) fn option_closing(&self, held: &[Held]) -> Option<CryptoOrder> {
        let (row, _) = self.chain.row()?;
        let mine = held.iter().find(|one| one.symbol == row.symbol)?;
        let side = match mine.side() {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        };
        let price = row.quoted(side).unwrap_or(row.mark);
        Some(CryptoOrder::closing(mine, price, row.coins))
    }
}

/// The leverage chosen, or the most `row` takes.
fn leverage(row: &OptionRow, chosen: u32) -> u32 {
    chosen.min(row.leverages().last().unwrap_or(1))
}

/// The two sides of the widget.
pub(super) fn sides(b: &mut Builder, options: bool) {
    b.controls(
        "sides",
        vec![
            tab(press::FUTURES, o::FUTURES, !options),
            tab(press::OPTIONS, o::OPTIONS, options),
        ],
    );
}

pub(super) fn shown(
    b: &mut Builder,
    table: &OptionTable,
    options: &Shown<'_>,
    view: &View<'_>,
    now: IstDateTime,
) {
    if let Some(on) = options.on {
        b.controls(
            "back",
            vec![button(press::BACK, o::BACK, Look::Outline, false)],
        );
        match table.find(on).zip(table.index) {
            Some((row, index)) => one(b, table, row, index, view),
            None => {
                b.heading("who", &title(on), None);
                b.empty("gone", o::GONE, o::GONE_DETAIL);
                holdings(b, view);
            }
        }
        b.quiet("read", w::read_at(&at(table.as_of, now)));
        return;
    }
    let coins = table.coins.iter().map(|coin| {
        tab(
            &format!("{}{coin}", press::COIN),
            coin,
            table.coin.as_ref() == Some(coin),
        )
    });
    b.controls("coins", coins.collect());
    b.controls(
        "views",
        vec![
            tab(press::ONE_DAY, o::ONE_DAY, options.surface.is_none()),
            tab(press::SURFACE, v::SURFACE, options.surface.is_some()),
        ],
    );
    if let Some(over) = options.surface {
        match over {
            Some(CompanyRead::Read((surface, as_of))) => {
                if surface.is_some() {
                    study_pages::surface(b, surface.as_ref());
                    b.quiet("surface-note", o::SURFACE_NOTE);
                } else {
                    b.empty("none", o::NO_SURFACE, o::NO_SURFACE_DETAIL);
                }
                b.quiet("read", w::read_at(&at(*as_of, now)));
            }
            other => unread(b, other.as_ref()),
        }
        return;
    }
    holdings(b, view);
    waits(b, None, view);
    let (Some(coin), Some(index)) = (&table.coin, table.index) else {
        b.empty("none", o::NONE, o::NONE_DETAIL);
        return;
    };
    let days = table.expiries.iter().take(DAYS).map(|day| {
        tab(
            &format!("{}{}", press::DAY, day.0),
            &en_in::day_month(day.0),
            table.expiry == Some(*day),
        )
    });
    b.controls("days", days.collect());
    let settles = table.settles_at.map(en_in::date_time);
    let settles = settles.map_or_else(String::new, |at| o::settles(&at));
    b.figure("coin", &dollars(index), &o::now(coin), Tone::Plain);
    b.quiet("settles", settles);
    let strikes = table.strikes();
    let middle = table.at_the_money(&strikes).unwrap_or_default();
    let forward = table.forward().unwrap_or(index);
    let cell = |row: Option<&OptionRow>| {
        row.map_or_else(
            || Cell::plain(String::new()),
            |row| {
                let volatility = table.volatility(row, forward);
                let mut cell = noted(
                    dollars(row.mark),
                    volatility.map(|value| o::percent(&format!("{value:.1}"))),
                    Tone::Plain,
                );
                cell.press = Some(format!("{}{}", super::press::ONE, row.symbol));
                cell
            },
        )
    };
    let near = |at: usize| view.all || at.abs_diff(middle) <= NEAR;
    let rows = strikes
        .iter()
        .enumerate()
        .filter(|(at, _)| near(*at))
        .map(|(at, one)| {
            let nearest = (at == middle).then(|| o::NEAREST.to_owned());
            vec![
                cell(one.call),
                noted(strike(one.strike), nearest, Tone::Plain),
                cell(one.put),
            ]
        });
    let rows = Table {
        columns: vec![
            // A third each, so that a call and a put are pressed alike.
            column(o::CALL, 96.0, true),
            column(o::STRIKE, 72.0, true),
            column(o::PUT, 96.0, true),
        ],
        rows: rows.collect(),
    };
    let more = rows.rows.len() < strikes.len();
    b.table("chain", rows);
    if more {
        b.controls(
            "more",
            vec![button(super::press::ALL, o::ALL, Look::Ghost, false)],
        );
    }
    b.quiet("read", w::read_at(&at(table.as_of, now)));
    b.quiet("note", o::LIST_NOTE);
}

/// One option: its price, what is held of it, and an order worked out.
fn one(b: &mut Builder, table: &OptionTable, row: &OptionRow, index: Decimal, view: &View<'_>) {
    b.heading("who", &title(&row.symbol), None);
    b.figure("mark", &dollars(row.mark), o::MARK, Tone::Plain);
    let coins = |count: u32| (row.coins * Decimal::from(count)).normalize().to_string();
    let coin = table.coin.as_deref().unwrap_or_default();
    let each = rupees(row.mark, row.coins).unwrap_or_default();
    b.quiet("one-is", w::one_is(&coins(1), coin, &money(each, 2)));
    let quote = |price: Option<Decimal>| price.map_or_else(|| o::NOBODY.to_owned(), dollars);
    let mut lines = vec![
        line(o::COIN_NOW, dollars(index), None),
        line(o::BID, quote(row.bid), None),
        line(o::ASK, quote(row.ask), None),
    ];
    let forward = table.forward().unwrap_or(index);
    if let Some(volatility) = table.volatility(row, forward) {
        let volatility = o::percent(&format!("{volatility:.1}"));
        lines.push(line(o::VOLATILITY, volatility, None));
    }
    if let Some(delta) = row.delta {
        lines.push(line(
            o::DELTA,
            en_in::signed(delta, 2),
            Some(o::DELTA_DETAIL.to_owned()),
        ));
    }
    if let Some(turnover) = row.turnover {
        lines.push(line(o::TRADED, dollars_short(turnover), None));
    }
    b.tiles("quote", &lines);
    if let Some(held) = view.held.iter().find(|held| held.symbol == row.symbol) {
        mine(b, row, index, held, view);
    }
    waits(b, Some(row), view);
    order(b, row, index, view, &coins, coin);
    if let Some(at) = table.settles_at {
        b.quiet("settles", o::settles(&en_in::date_time(at)));
    }
    b.quiet("risk", o::RISK_NOTE);
    if view.place == Place::Practice {
        b.quiet("away", o::AWAY_NOTE);
    }
}

fn order(
    b: &mut Builder,
    row: &OptionRow,
    index: Decimal,
    view: &View<'_>,
    coins: &dyn Fn(u32) -> String,
    coin: &str,
) {
    b.heading("order", o::ORDER, None);
    kinds(b, view.kind);
    let times = leverage(row, view.leverage);
    let offered = row.leverages().map(|one| {
        let id = format!("{}{one}", super::press::TIMES);
        tab(&id, &w::times(one), one == times)
    });
    b.controls("leverage", offered.collect());
    b.quiet("leverage-is", o::LEVERAGE_NOTE);
    let count = read_count(view.count);
    count_box(
        b,
        view.count,
        count.map(|count| w::is_coins(&coins(count), coin)),
    );
    let typed = read_price(view.price);
    let price = (view.kind != Kind::Market).then_some(typed).flatten();
    if view.kind != Kind::Market {
        price_box(b, o::AT, view.price, typed, row.coins);
        if let Some(typed) = typed {
            stepped(b, row.price_step, |side| row.on_step(side, typed));
        }
    }
    let at = |side| {
        price.map_or_else(
            || row.quoted(side).unwrap_or(row.mark),
            |price| row.on_step(side, price),
        )
    };
    let ready = count.is_some() && (view.kind == Kind::Market || price.is_some());
    match view.place {
        Place::Practice => {
            let held = view.held.iter().find(|held| held.symbol == row.symbol);
            let off = |side: Side| {
                let closes = held.is_some_and(|held| {
                    held.side() != side && count.is_some_and(|n| u64::from(n) <= held.count())
                });
                let met = view.kind != Kind::Market || row.quoted(side).is_some() || closes;
                !ready || !met || !view.kind.takes(side, at(side), row.mark)
            };
            buttons(b, view.sending, off);
            b.quiet(
                "kind",
                match view.kind {
                    Kind::Market => o::MARKET_NOTE,
                    Kind::Limit => o::LIMIT_NOTE,
                    Kind::Stop => w::STOP_NOTE,
                },
            );
            if held.is_some() {
                b.quiet("closes", w::CLOSES_NOTE);
            }
        }
        Place::Live => {
            b.quiet("place", o::LIVE_NOTE);
        }
        Place::None => {
            b.quiet("place", w::NO_MODE_NOTE);
        }
    }
    let Some(count) = count.filter(|_| ready) else {
        return;
    };
    let plan = |side| row.plan(side, count, times, at(side), index);
    if let Some(plan) = plan(Side::Buy) {
        b.heading("bought", o::IF_BOUGHT, None);
        let mut lines = vec![line(
            o::PAID,
            sized(plan.premium),
            Some(o::PAID_DETAIL.to_owned()),
        )];
        lines.extend(ending(&plan));
        b.tiles("bought-lines", &lines);
    }
    if let Some(plan) = plan(Side::Sell) {
        b.heading("sold", o::IF_SOLD, None);
        let mut lines = vec![
            line(
                o::TAKEN,
                sized(plan.premium),
                Some(o::TAKEN_DETAIL.to_owned()),
            ),
            line(w::MARGIN, sized(plan.blocks), None),
        ];
        if let Some(at) = plan.ends_at {
            lines.push(line(
                o::ENDS_AT,
                dollars(at),
                Some(o::ENDS_DETAIL.to_owned()),
            ));
        }
        lines.extend(ending(&plan));
        b.tiles("sold-lines", &lines);
    }
}

/// The lines both sides end with.
fn ending(plan: &Plan) -> [Line; 3] {
    let closed = plan
        .even_closed
        .map_or_else(|| w::NOT_GIVEN.to_owned(), dollars);
    [
        line(
            o::EVEN,
            dollars(plan.even.max(Decimal::ZERO)),
            Some(o::EVEN_DETAIL.to_owned()),
        ),
        line(o::FEE, sized(plan.fee), Some(w::FEES_DETAIL.to_owned())),
        line(
            o::EVEN_CLOSED,
            closed,
            Some(o::EVEN_CLOSED_DETAIL.to_owned()),
        ),
    ]
}

/// What is held of `row`, and the button that ends it.
fn mine(b: &mut Builder, row: &OptionRow, index: Decimal, held: &Held, view: &View<'_>) {
    b.heading("mine", w::HELD, Some(holding(held)));
    let mut lines = vec![result(held)];
    if let Some(at) = row.dollars(held.entry) {
        lines.push(line(w::OPENED_AT, dollars(at), None));
    }
    if let Some(margin) = held.margin {
        let all = sized(margin * Decimal::from(held.count()));
        lines.push(line(w::AT_STAKE, all, None));
        let at = (held.side() == Side::Sell)
            .then(|| row.dollars(row.terms(index).liquidated_at(held.entry, margin)?))
            .flatten();
        if let Some(at) = at {
            lines.push(line(
                o::ENDS_AT,
                dollars(at),
                Some(o::ENDS_DETAIL.to_owned()),
            ));
        }
    }
    b.line_list("mine-lines", &lines);
    close_button(b, view);
}

/// The waiting orders in the option `on`, or all of them.
fn waits(b: &mut Builder, on: Option<&OptionRow>, view: &View<'_>) {
    super::waits(b, on.map(|on| on.symbol.as_str()), view, &|one| {
        on.filter(|on| on.symbol == one.symbol)?
            .order_price(one.rupees)
    });
}

#[cfg(test)]
mod tests {
    use time::macros::{date, time};

    use super::*;

    const CALL: &str = "C-BTC-90000-310127";

    fn d(text: &str) -> Decimal {
        text.parse().expect("number")
    }

    fn known() -> Known {
        let row = |symbol: &str, call: bool, strike: u32, mark: &str, ask: Option<&str>| {
            serde_json::json!({
                "symbol": symbol, "call": call, "strike": strike.to_string(), "coins": "0.001",
                "mark": mark, "bid": "5390", "ask": ask, "price_step": "0.1",
                "initial_pct": "5", "maintenance_pct": "2.5", "delta": "0.53",
                "turnover": "120000", "open_interest": null,
            })
        };
        let mut contracts: Vec<_> = (0..12)
            .map(|at| {
                let strike = 70_000 + at * 1_000;
                let symbol = format!("P-BTC-{strike}-310127");
                row(&symbol, false, strike, "100", None)
            })
            .collect();
        contracts.push(row(CALL, true, 90_000, "5400", Some("5410")));
        contracts.push(row("P-BTC-90000-310127", false, 90_000, "4900", None));
        let table = serde_json::from_value(serde_json::json!({
            "as_of": "2026-12-31T23:10:00+05:30", "rupees_per_dollar": "85",
            "coins": ["BTC", "ETH"], "coin": "BTC",
            "expiries": ["2027-01-01", "2027-01-31"], "expiry": "2027-01-31",
            "settles_at": "2027-01-31T17:30:00+05:30", "index": "90000",
            "contracts": contracts,
        }));
        Some(CompanyRead::Read(table.expect("table")))
    }

    fn page_of(on: Option<&str>, change: impl Fn(&mut View<'_>)) -> String {
        let known = known();
        let mut view = View {
            options: Some(Shown {
                known: &known,
                on,
                surface: None,
            }),
            ..super::super::tests::VIEW
        };
        change(&mut view);
        let now = IstDateTime::new(date!(2026 - 12 - 31), time!(23:10));
        format!("{:?}", page(Some(&None), &view, now).blocks)
    }

    #[::core::prelude::v1::test]
    fn a_days_options_stand_on_either_side_of_their_strikes() {
        let list = page_of(None, |_| {});
        for words in [
            "side-futures",
            "coin-ETH",
            "day-2027-01-01",
            "31 Jan",
            "$90,000.00",
            "$5,400.00",
            "90,000",
            o::NEAREST,
            &format!("one-{CALL}"),
        ] {
            assert!(list.contains(words), "{words}: {list}");
        }
        // The far strikes wait until they are asked for.
        assert!(!list.contains("70,000") && list.contains(o::ALL));
        let all = page_of(None, |view| view.all = true);
        assert!(all.contains("70,000") && !all.contains(o::ALL));
    }

    #[::core::prelude::v1::test]
    fn an_option_says_what_buying_and_selling_it_come_to() {
        let one = page_of(Some(CALL), |_| {});
        // 20 contracts at the $5,410 asked, and sold at the $5,390 bid.
        for words in [
            "BTC 90,000 call, 31 Jan",
            "₹9,197",
            "$95,410.00",
            "₹9,163",
            "₹15,300",
            o::ENDS_AT,
        ] {
            assert!(one.contains(words), "{words}: {one}");
        }
        assert!(one.contains("times-10") && !one.contains("times-25"));
        let gone = page_of(Some("C-BTC-1-310127"), |_| {});
        assert!(gone.contains(o::GONE) && !gone.contains("\"buy\""));
    }

    #[::core::prelude::v1::test]
    fn a_market_buy_waits_for_someone_who_sells() {
        let chain = |on: &str| Chain {
            open: true,
            on: Some(on.to_owned()),
            known: known(),
            ..Chain::default()
        };
        let row = |on: &str| {
            let chain = chain(on);
            let (row, index) = chain.row().expect("row");
            assert_eq!(index, d("90000"));
            row.quoted(Side::Buy)
        };
        assert_eq!(row(CALL), Some(d("5410")));
        assert_eq!(row("P-BTC-90000-310127"), None);
        let asked = page_of(Some("P-BTC-90000-310127"), |_| {});
        assert!(asked.contains(o::NOBODY), "{asked}");
    }

    #[::core::prelude::v1::test]
    fn another_coin_starts_at_its_own_nearest_day() {
        let mut chain = Chain {
            coin: Some("BTC".to_owned()),
            known: known(),
            ..Chain::default()
        };
        assert!(chain.choose("day-2027-01-31"));
        assert_eq!(chain.expiry, Some(date!(2027 - 01 - 31)));
        assert!(chain.choose("coin-ETH"));
        assert_eq!((chain.coin.as_deref(), chain.expiry), (Some("ETH"), None));
        assert!(!chain.choose("buy"));
    }

    #[::core::prelude::v1::test]
    fn a_coins_surface_stands_beside_one_day() {
        let mut chain = Chain {
            open: true,
            known: known(),
            ..Chain::default()
        };
        let drawn = |chain: &Chain| {
            let view = View {
                options: chain.shown(),
                ..super::super::tests::VIEW
            };
            let now = IstDateTime::new(date!(2026 - 12 - 31), time!(23:10));
            format!("{:?}", page(Some(&None), &view, now).blocks)
        };
        assert!(drawn(&chain).contains(press::SURFACE));
        assert!(chain.choose(press::SURFACE));
        assert!(drawn(&chain).contains(w::READING));
        let surface = |points: Vec<(f64, f64)>| {
            (!points.is_empty()).then(|| Surface {
                strikes: vec![80_000.0, 90_000.0, 100_000.0],
                centre: 90_000.0,
                slices: vec![surface_view::Slice {
                    day: date!(2027 - 01 - 31),
                    money: 90_000.0,
                    points,
                }],
            })
        };
        let now = IstDateTime::new(date!(2026 - 12 - 31), time!(23:10));
        let mut read = |points| {
            chain.over = Some(CompanyRead::Read((surface(points), now)));
            drawn(&chain)
        };
        assert!(read(vec![]).contains(o::NO_SURFACE));
        let grid = read(vec![(80_000.0, 61.0), (100_000.0, 48.0)]);
        // The strike between them is on the line.
        for words in ["31 Jan", "90,000", "54.5", o::SURFACE_NOTE, "coin-ETH"] {
            assert!(grid.contains(words), "{words}: {grid}");
        }
        assert!(!grid.contains("$5,400.00"));
        // Another coin's is read anew.
        assert!(chain.choose("coin-ETH"));
        assert!(chain.over.is_none());
        assert!(chain.choose(press::ONE_DAY) && !chain.surface);
    }
}
