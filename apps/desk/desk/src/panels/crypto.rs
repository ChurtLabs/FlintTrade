//! The Crypto widget: Delta Exchange India's perpetual futures, at any hour
//! ([`flinttrade_view::crypto`]), and its options ([`options`]). A press on one shows what an order in it
//! would block, cost and risk at a chosen leverage. In Practice it can be
//! bought, sold and closed there; Live has no button.
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks ([`page`]).

use std::time::{Duration, Instant};

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::crypto::{EXCHANGE, rupees};
use flinttrade_core::practice::crypto_options::OptionName;
use flinttrade_desk_core::cancel_order;
use flinttrade_desk_core::crypto::{
    CryptoOrder, Held, Kind, Waiting, held, read_count, read_price, waiting,
};
use flinttrade_desk_core::engine::client::CompanyRead;
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{Field, Look, NotedField, Page},
};
use flinttrade_view::crypto::{
    Contract, CryptoTable, HIGH_LEVERAGE, dollars, dollars_exact, dollars_short,
};
use flinttrade_view::crypto_options::title;
use flinttrade_view::system::Line;
use flinttrade_view::words::{crypto as w, price_alerts as aw};
use flinttrade_view::{en_in, theme::LinkColour, words::desk};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;

use super::{WidgetHandles, price_alerts};
use crate::{
    engine::{EngineLink, now_ist},
    page::{Builder, button, column, noted, tab},
    price_alerts::Shown,
    screen_host::{self, Mount, OnShow, ScreenPanel},
};

mod options;

/// The name the layout knows the widget by.
pub const NAME: &str = "Crypto";
/// How long the list's prices stand.
const FRESH: Duration = Duration::from_secs(15);
/// How long those of the contract looked at do.
const FRESH_ONE: Duration = Duration::from_secs(5);
/// How long until a read that failed is tried again.
const AGAIN: Duration = Duration::from_secs(30);
/// How often the widget looks whether it is time to.
const BEAT: Duration = Duration::from_secs(1);
/// The rows shown before the rest is asked for.
const ROWS: usize = 25;

mod press {
    pub const AGAIN: &str = "again";
    pub const BACK: &str = "back";
    pub const ALL: &str = "all";
    pub const BUY: &str = "buy";
    pub const SELL: &str = "sell";
    pub const CLOSE: &str = "close";
    pub const COUNT: &str = "count";
    pub const PRICE: &str = "price";
    pub const KIND: &str = "kind-";
    pub const ONE: &str = "one-";
    pub const TIMES: &str = "times-";
}

/// The contracts, `None` while they are read.
type Known = Option<CompanyRead<CryptoTable>>;

/// Where a press on the button goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The Practice account.
    Practice,
    /// Nowhere: not from this widget yet.
    Live,
    /// Nowhere: no mode is chosen.
    None,
}

/// What the page shows besides the prices.
#[derive(Clone, Debug)]
pub struct View<'a> {
    /// The options, while their side is shown.
    pub options: Option<options::Shown<'a>>,
    /// The contract looked at.
    pub on: Option<&'a str>,
    /// Where orders go.
    pub place: Place,
    /// What is held in Practice.
    pub held: &'a [Held],
    /// The orders that wait in Practice.
    pub waiting: &'a [Waiting],
    /// Those whose cancel has not been answered.
    pub cancelling: &'a [String],
    /// Now, or at a price.
    pub kind: Kind,
    /// The price, as typed.
    pub price: &'a str,
    /// The leverage chosen.
    pub leverage: u32,
    /// The contracts, as typed.
    pub count: &'a str,
    /// An order is on its way to the engine.
    pub sending: bool,
    /// Every row, not only the first [`ROWS`].
    pub all: bool,
    /// The price of a new alert, as typed.
    pub alert: &'a price_alerts::Typed,
    /// The price alerts.
    pub alerts: Shown<'a>,
}

/// The Crypto widget's panel.
pub struct CryptoPanel {
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    on: Option<String>,
    leverage: u32,
    kind: Kind,
    price: String,
    count: String,
    /// The price of a new alert.
    alert: price_alerts::Typed,
    all: bool,
    known: Known,
    /// The options' side.
    chain: options::Chain,
    generation: Option<u64>,
    /// When the prices were asked for, for which contract, and whether they
    /// came.
    asked: Option<(Instant, Option<String>, bool)>,
    reading: Option<Task<()>>,
    on_show: OnShow,
    mount: Option<Mount>,
    focus: FocusHandle,
    _beat: Task<()>,
    _subs: Vec<Subscription>,
}

impl CryptoPanel {
    /// A new widget, or one of a saved layout: it keeps nothing.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        let engine = h.practice.read(cx).engine().clone();
        let beat = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                let beaten = this.update(cx, |this, cx| {
                    // A hidden one does not read.
                    if this.on_show.seen() {
                        this.ask(cx);
                    }
                });
                if beaten.is_err() {
                    break;
                }
            }
        });
        let mut panel = Self {
            h: h.clone(),
            on: None,
            leverage: 1,
            kind: Kind::Market,
            price: String::new(),
            count: "1".to_owned(),
            alert: price_alerts::Typed::default(),
            all: false,
            known: None,
            chain: options::Chain::default(),
            generation: None,
            asked: None,
            reading: None,
            on_show: OnShow::default(),
            mount: None,
            focus: cx.focus_handle(),
            _beat: beat,
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.account, |_, _, cx| cx.notify()),
                cx.observe(&h.price_alerts, |_, _, cx| cx.notify()),
                cx.observe(&h.practice, |_, _, cx| cx.notify()),
                cx.observe(&engine, |this, _, cx| this.follow_engine(cx)),
            ],
            engine,
        };
        panel.follow_engine(cx);
        panel
    }

    /// A new sign-in reads everything again.
    fn follow_engine(&mut self, cx: &mut Context<'_, Self>) {
        let now = self.engine.read(cx).reader().map(|r| r.generation);
        if now != self.generation {
            self.generation = now;
            self.forget();
        }
        self.ask(cx);
        cx.notify();
    }

    /// Drops the prices, to be read afresh.
    fn forget(&mut self) {
        self.known = None;
        self.asked = None;
        self.reading = None;
        self.chain.forget();
    }

    /// Asks for the prices when they were not read lately.
    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        if self.chain.open {
            self.ask_options(cx);
            return;
        }
        let stands = self.asked.as_ref().is_some_and(|(at, on, came)| {
            let long = match (came, &self.on) {
                (false, _) => AGAIN,
                (true, Some(_)) => FRESH_ONE,
                (true, None) => FRESH,
            };
            // The funding is told only for the contract that was asked about.
            (self.on.is_none() || *on == self.on) && at.elapsed() < long
        });
        if stands || self.reading.is_some() {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        let on = self.on.clone();
        let job = cx.background_executor().spawn({
            let on = on.clone();
            async move { reader.client.price_crypto(&reader.session, on.as_deref()) }
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != Some(generation) {
                    return;
                }
                this.reading = None;
                let read = result.unwrap_or_else(|error| {
                    let engine = this.engine.clone();
                    engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    CompanyRead::Later
                });
                let came = matches!(read, CompanyRead::Read(_));
                // One that fails keeps the prices read before, which say when
                // they are from.
                let kept = matches!(this.known, Some(CompanyRead::Read(_)))
                    && matches!(read, CompanyRead::Later);
                if !kept {
                    this.known = Some(read);
                }
                this.asked = Some((Instant::now(), on, came));
                // Another one was opened meanwhile.
                this.ask(cx);
                cx.notify();
            });
        }));
    }

    fn contract(&self) -> Option<&Contract> {
        let on = self.on.as_deref()?;
        let Some(CompanyRead::Read(table)) = &self.known else {
            return None;
        };
        table.contracts.iter().find(|one| one.symbol == on)
    }

    fn look_at(&mut self, symbol: &str, cx: &mut Context<'_, Self>) {
        if let Some(name) = OptionName::read(symbol) {
            self.look_at_option(symbol, &name, cx);
            return;
        }
        self.chain.open = false;
        if self.on.as_deref() != Some(symbol) {
            // A price is one contract's own.
            self.price.clear();
            self.alert.clear();
            self.kind = Kind::Market;
        }
        self.on = Some(symbol.to_owned());
        if let Some(contract) = self.contract() {
            let most = contract.leverages().last().unwrap_or(1);
            self.leverage = self.leverage.min(most);
        }
        self.ask(cx);
    }

    /// An order of another kind. Its price starts at the one now.
    fn choose(&mut self, kind: Kind) {
        self.kind = kind;
        if kind != Kind::Market && self.price.trim().is_empty() {
            let mark = if self.chain.open {
                self.option_mark()
            } else {
                self.contract().map(|on| on.on_step(Side::Buy, on.mark))
            };
            self.price = mark.map_or_else(String::new, |mark| mark.normalize().to_string());
        }
    }

    /// Places the order typed on `side`.
    fn place(&self, side: Side, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.chain.open {
            let held = held(self.h.practice.read(cx).positions());
            if let Some(order) = self.option_order(side, &held) {
                self.send(order, window, cx);
            }
            return;
        }
        let (Some(contract), Some(contracts)) = (self.contract(), read_count(&self.count)) else {
            return;
        };
        let price = match self.kind {
            Kind::Market => contract.mark,
            _ => match read_price(&self.price) {
                Some(price) => contract.on_step(side, price),
                None => return,
            },
        };
        if !self.kind.takes(side, price, contract.mark) {
            return;
        }
        let held = held(self.h.practice.read(cx).positions());
        let order = CryptoOrder {
            symbol: contract.symbol.clone(),
            side,
            contracts: contracts.into(),
            leverage: Some(self.leverage),
            kind: self.kind,
            price,
            coins: contract.coins,
        };
        let mine = held.iter().find(|one| one.symbol == order.symbol);
        self.send(order.against(mine), window, cx);
    }

    /// Ends what is held of the contract looked at.
    fn close(&self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let held = held(self.h.practice.read(cx).positions());
        if self.chain.open {
            if let Some(order) = self.option_closing(&held) {
                self.send(order, window, cx);
            }
            return;
        }
        let mine = held
            .iter()
            .find(|one| Some(&one.symbol) == self.on.as_ref());
        if let (Some(mine), Some(contract)) = (mine, self.contract()) {
            self.send(
                CryptoOrder::closing(mine, contract.mark, contract.coins),
                window,
                cx,
            );
        }
    }

    /// Sets the alert typed for the contract looked at.
    fn set_alert(&mut self, cx: &mut Context<'_, Self>) {
        let change = self
            .contract()
            .and_then(|on| alert_for(on, &self.alert).change(None));
        if let Some(change) = change {
            self.alert.clear();
            let alerts = self.h.price_alerts.clone();
            alerts.update(cx, |alerts, cx| alerts.change(&change, cx));
        }
    }

    fn send(&self, order: CryptoOrder, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.h.practice.read(cx).in_practice() {
            crate::order_gate::submit_crypto(order, window, cx);
        }
    }
}

/// The widget's page at `now`. `known` is `None` when the desk is not signed
/// in to the engine.
#[must_use]
pub fn page(known: Option<&Known>, view: &View<'_>, now: IstDateTime) -> Page {
    let mut b = Builder::widget();
    let Some(known) = known else {
        b.empty("nothing", w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL);
        return b.finish();
    };
    if let Some(options) = &view.options {
        b.place(format!(
            "options {:?} {}",
            options.on,
            options.surface.is_some()
        ));
        if options.on.is_none() {
            options::sides(&mut b, true);
        }
        match options.known {
            Some(CompanyRead::Read(table)) => {
                options::shown(&mut b, table, options, view, now);
            }
            other => unread(&mut b, other.as_ref()),
        }
        return b.finish();
    }
    b.place(format!("{:?}", view.on));
    if view.on.is_none() {
        options::sides(&mut b, false);
    }
    match known {
        Some(CompanyRead::Read(table)) => shown(&mut b, table, view, now),
        other => unread(&mut b, other.as_ref()),
    }
    b.finish()
}

/// Why there is nothing to show; `None` while it is read.
fn unread<T>(b: &mut Builder, read: Option<&CompanyRead<T>>) {
    let why = match read {
        None => (w::READING, ""),
        Some(CompanyRead::Never) => (w::NEVER, w::NEVER_DETAIL),
        Some(_) => (w::LATER, w::LATER_DETAIL),
    };
    b.empty("why", why.0, why.1);
    if !matches!(read, None | Some(CompanyRead::Never)) {
        b.controls(
            "retry",
            vec![button(press::AGAIN, w::AGAIN, Look::Outline, false)],
        );
    }
}

/// What is held in Practice, futures and options alike.
fn holdings(b: &mut Builder, view: &View<'_>) {
    if view.held.is_empty() {
        return;
    }
    b.heading("held", w::HELD, None);
    let rows = view.held.iter().map(|held| {
        let mut name = noted(title(&held.symbol), Some(holding(held)), Tone::Plain);
        name.press = Some(format!("{}{}", press::ONE, held.symbol));
        vec![name, noted(money(held.pnl, 2), None, sign(held.pnl))]
    });
    let rows = Table {
        columns: vec![
            column(w::CONTRACT, 170.0, true),
            column(w::PNL, 130.0, false),
        ],
        rows: rows.collect(),
    };
    b.table("held-list", rows);
}

fn shown(b: &mut Builder, table: &CryptoTable, view: &View<'_>, now: IstDateTime) {
    let on = view
        .on
        .and_then(|on| table.contracts.iter().find(|one| one.symbol == on));
    if let Some(on) = on {
        b.controls(
            "back",
            vec![button(press::BACK, w::BACK, Look::Outline, false)],
        );
        one(b, table, on, view, now);
        return;
    }
    if table.contracts.is_empty() {
        b.empty("none", w::NONE, w::NONE_DETAIL);
        return;
    }
    b.quiet("read", w::read_at(&at(table.as_of, now)));
    holdings(b, view);
    futures_wait(b, table, None, view);
    let most = if view.all { usize::MAX } else { ROWS };
    let rows = table.contracts.iter().take(most).map(|row| {
        let mut name = noted(row.symbol.as_str(), Some(row.name.clone()), Tone::Plain);
        name.press = Some(format!("{}{}", press::ONE, row.symbol));
        let change = row.change_percent;
        vec![
            name,
            noted(
                dollars(row.mark),
                change.map(|change| format!("{}%", en_in::signed(change, 2))),
                change.map_or(Tone::Plain, sign),
            ),
            Cell::plain(row.turnover.map_or_else(String::new, dollars_short)),
        ]
    });
    let rows = Table {
        columns: vec![
            column(w::CONTRACT, 118.0, true),
            column(w::PRICE, 112.0, false),
            column(w::TRADED, 96.0, false),
        ],
        rows: rows.collect(),
    };
    b.table("list", rows);
    if !view.all && table.contracts.len() > ROWS {
        b.controls("more", vec![button(press::ALL, w::ALL, Look::Ghost, false)]);
    }
    b.quiet("note", w::LIST_NOTE);
}

/// The waiting orders in the future `on`, or all of them.
fn futures_wait(b: &mut Builder, table: &CryptoTable, on: Option<&Contract>, view: &View<'_>) {
    waits(b, on.map(|on| on.symbol.as_str()), view, &|one| {
        let of = table.contracts.iter().find(|of| of.symbol == one.symbol);
        of?.order_price(one.rupees)
    });
}

/// The waiting orders in the contract `on`, or in every one, each with its
/// Cancel, and its price in dollars where `price` gives it.
fn waits(
    b: &mut Builder,
    on: Option<&str>,
    view: &View<'_>,
    price: &dyn Fn(&Waiting) -> Option<Decimal>,
) {
    let shown = |one: &&Waiting| on.is_none_or(|on| on == one.symbol);
    let rows: Vec<Vec<Cell>> = view
        .waiting
        .iter()
        .filter(shown)
        .map(|one| {
            let price = price(one).map_or_else(|| money(one.rupees, 2), dollars_exact);
            let side = if one.action == Side::Buy.code() {
                w::BUY
            } else {
                w::SELL
            };
            let symbol = on.is_none().then_some(one.symbol.as_str());
            let named = symbol.map(title);
            let mut name = noted(
                w::waits(side, &en_in::quantity(one.contracts)),
                Some(w::waits_as(one.kind.words(), named.as_deref())),
                Tone::Plain,
            );
            name.press = symbol.map(|symbol| format!("{}{symbol}", press::ONE));
            let (words, press) = cancel_order::button(&one.id, true, view.cancelling);
            let mut cancel = Cell::plain(words.to_owned());
            cancel.press = press;
            vec![name, Cell::plain(price), cancel]
        })
        .collect();
    if rows.is_empty() {
        return;
    }
    b.heading("waiting", w::WAITING, None);
    let columns = vec![
        column(w::WAITS, 130.0, true),
        column(w::WAITS_AT, 110.0, false),
        column("", 80.0, false),
    ];
    b.table("waiting-list", Table { columns, rows });
}

fn holding(held: &Held) -> String {
    let count = i64::try_from(held.count()).unwrap_or(i64::MAX);
    w::holding(&en_in::quantity(count), held.net > 0)
}

fn money(value: Decimal, places: u32) -> String {
    en_in::rupees(value, places)
}

/// Rupees to the paisa while a rupee matters.
fn sized(value: Decimal) -> String {
    let places = if value.abs() < Decimal::ONE_THOUSAND {
        2
    } else {
        0
    };
    money(value, places)
}

fn sign(value: Decimal) -> Tone {
    if value > Decimal::ZERO {
        Tone::Up
    } else if value < Decimal::ZERO {
        Tone::Down
    } else {
        Tone::Plain
    }
}

/// `at` as a time, with its day when that is not today.
fn at(at: IstDateTime, now: IstDateTime) -> String {
    if at.date() == now.date() {
        en_in::time_hm(at.time())
    } else {
        en_in::date_time(at)
    }
}

fn line(label: &'static str, value: String, detail: Option<String>) -> Line {
    Line {
        label,
        value,
        detail,
        tone: Default::default(),
    }
}

/// The price that ends a position, and how far off it is.
fn ends(contract: &Contract, label: &'static str, at: Option<Decimal>) -> Line {
    let away = at.and_then(|at| contract.away(at));
    line(
        label,
        at.map_or_else(|| w::NEVER_ENDS.to_owned(), dollars),
        away.map(|away| w::away(&en_in::number(away, 1))),
    )
}

/// One contract: its price, what is held of it, and an order worked out.
fn one(
    b: &mut Builder,
    table: &CryptoTable,
    contract: &Contract,
    view: &View<'_>,
    now: IstDateTime,
) {
    b.heading("who", &contract.symbol, Some(contract.name.clone()));
    let change = contract.change_percent.unwrap_or_default();
    let day = w::in_a_day(&en_in::signed(change, 2));
    b.figure("mark", &dollars(contract.mark), &day, sign(change));
    let each = contract.terms().worth().unwrap_or_default();
    let coins = |count: u32| {
        (contract.coins * Decimal::from(count))
            .normalize()
            .to_string()
    };
    b.quiet(
        "one-is",
        w::one_is(&coins(1), &contract.coin, &money(each, 2)),
    );
    if let Some(held) = view.held.iter().find(|held| held.symbol == contract.symbol) {
        mine(b, contract, held, view);
    }
    futures_wait(b, table, Some(contract), view);
    b.heading("order", w::ORDER, None);
    kinds(b, view.kind);
    let times = contract.leverages().map(|times| {
        tab(
            &format!("{}{times}", press::TIMES),
            &w::times(times),
            times == view.leverage,
        )
    });
    b.controls("leverage", times.collect());
    let count = read_count(view.count);
    let note = count.map(|count| w::is_coins(&coins(count), &contract.coin));
    count_box(b, view.count, note);
    let typed = read_price(view.price);
    let price = (view.kind != Kind::Market).then_some(typed).flatten();
    if view.kind != Kind::Market {
        price_box(b, w::AT, view.price, typed, contract.coins);
        if let Some(typed) = typed {
            stepped(b, contract.price_step, |side| contract.on_step(side, typed));
        }
    }
    let ready = count.is_some() && (view.kind == Kind::Market || price.is_some());
    match view.place {
        Place::Practice => {
            let off = |side| {
                let at = price.map_or(contract.mark, |price| contract.on_step(side, price));
                !ready || !view.kind.takes(side, at, contract.mark)
            };
            buttons(b, view.sending, off);
            b.quiet(
                "kind",
                match view.kind {
                    Kind::Market => w::MARKET_NOTE,
                    Kind::Limit => w::LIMIT_NOTE,
                    Kind::Stop => w::STOP_NOTE,
                },
            );
            let holds = view.held.iter().any(|held| held.symbol == contract.symbol);
            if holds && view.kind != Kind::Market {
                b.quiet("closes", w::CLOSES_NOTE);
            } else {
                b.quiet("place", w::PRACTICE_NOTE);
            }
        }
        Place::Live => {
            b.quiet("place", w::LIVE_NOTE);
        }
        Place::None => {
            b.quiet("place", w::NO_MODE_NOTE);
        }
    }
    let plan = count.filter(|_| ready);
    let plan = plan.and_then(|count| contract.plan(count, view.leverage, price));
    if let Some(plan) = plan {
        let nearest = contract.plan(1, view.leverage, None);
        let nearest = nearest.and_then(|now| contract.away(now.ends_long?));
        if let Some(nearest) = nearest.filter(|_| view.leverage >= HIGH_LEVERAGE) {
            b.warning("thin", w::thin(view.leverage, &en_in::number(nearest, 1)));
        }
        if contract.needs_more(plan.worth) {
            b.warning("big", w::BIG_NOTE);
        }
        b.heading("figures", w::FIGURES, None);
        let funding = |amount: Decimal| w::funding(&sized(amount.abs()), amount >= Decimal::ZERO);
        let missing = || w::NOT_GIVEN.to_owned();
        let rate = contract.funding_pct.unwrap_or_default().normalize();
        let when = contract
            .next_funding
            .map(|at| w::funding_at(&en_in::time_hm(at.time()), &rate.to_string()));
        b.line_list(
            "lines",
            &[
                line(w::WORTH, sized(plan.worth), None),
                line(w::MARGIN, sized(plan.margin), None),
                ends(contract, w::ENDS_LONG, plan.ends_long),
                ends(contract, w::ENDS_SHORT, plan.ends_short),
                line(w::FEES, sized(plan.fees), Some(w::FEES_DETAIL.to_owned())),
                even(w::EVEN_LONG, plan.even_long),
                even(w::EVEN_SHORT, plan.even_short),
                line(
                    w::FUNDING,
                    plan.funding.map_or_else(missing, funding),
                    when.filter(|_| plan.funding.is_some()),
                ),
                line(
                    w::FUNDING_DAY,
                    plan.funding
                        .map_or_else(missing, |each| funding(each * contract.fundings_a_day())),
                    plan.funding.map(|_| w::FUNDING_DAY_DETAIL.to_owned()),
                ),
            ],
        );
    }
    alerts(b, contract, view);
    if contract.high.is_some() || contract.low.is_some() {
        b.heading("day", w::DAY, None);
        let price = |price: Option<Decimal>| price.map_or_else(|| w::NOT_GIVEN.to_owned(), dollars);
        b.line_list(
            "day-lines",
            &[
                line(w::HIGH, price(contract.high), None),
                line(w::LOW, price(contract.low), None),
            ],
        );
    }
    b.quiet("read", w::read_at(&at(table.as_of, now)));
    b.quiet("risk", w::RISK_NOTE);
    if view.place == Place::Practice {
        b.quiet("away", w::AWAY_NOTE);
    }
}

/// The price from which an order makes money.
fn even(name: &'static str, price: Option<Decimal>) -> Line {
    let price = price.map_or_else(|| w::NOT_GIVEN.to_owned(), dollars);
    line(name, price, Some(w::EVEN_DETAIL.to_owned()))
}

/// Market, limit or stop.
fn kinds(b: &mut Builder, chosen: Kind) {
    let kinds = Kind::ALL.iter().enumerate().map(|(at, kind)| {
        tab(
            &format!("{}{at}", press::KIND),
            kind.words(),
            *kind == chosen,
        )
    });
    b.controls("kinds", kinds.collect());
}

/// The box for the number of contracts; it is wrong without a `note`.
fn count_box(b: &mut Builder, text: &str, note: Option<String>) {
    b.pair(
        "size",
        vec![NotedField {
            id: press::COUNT.to_owned(),
            field: Field {
                label: Some(w::CONTRACTS.to_owned()),
                value: Some(text.to_owned()),
                error: note.is_none().then(|| w::NOT_A_COUNT.to_owned()),
                numeric: true,
                ..Field::default()
            },
            note,
        }],
    );
}

/// Buy and sell, each greyed where `off` says so.
fn buttons(b: &mut Builder, sending: bool, off: impl Fn(Side) -> bool) {
    let act = |press, words, side| {
        let words = if sending { w::SENDING } else { words };
        button(press, words, Look::Primary, sending || off(side))
    };
    b.controls(
        "act",
        vec![
            act(press::BUY, w::BUY, Side::Buy),
            act(press::SELL, w::SELL, Side::Sell),
        ],
    );
}

/// The box for the price of an order that waits, and what a contract of
/// `coins` coins is worth at it.
fn price_box(b: &mut Builder, label: &str, text: &str, typed: Option<Decimal>, coins: Decimal) {
    let each = typed.and_then(|price| rupees(price, coins));
    b.pair(
        "at",
        vec![NotedField {
            id: press::PRICE.to_owned(),
            field: Field {
                label: Some(label.to_owned()),
                value: Some(text.to_owned()),
                error: typed.is_none().then(|| w::NOT_A_PRICE.to_owned()),
                numeric: true,
                ..Field::default()
            },
            note: each.map(|each| w::at_rupees(&money(each, 2))),
        }],
    );
}

/// What the price typed becomes `on` the exchange's `step`.
fn stepped(b: &mut Builder, step: Option<Decimal>, on: impl Fn(Side) -> Decimal) {
    let Some(step) = step else {
        return;
    };
    let [buy, sell] = [Side::Buy, Side::Sell].map(on);
    if buy != sell {
        b.quiet(
            "moved",
            w::moved(
                &dollars_exact(step),
                &dollars_exact(buy),
                &dollars_exact(sell),
            ),
        );
    }
}

/// What an alert at the price `typed` would be for.
fn alert_for<'a>(contract: &'a Contract, typed: &'a price_alerts::Typed) -> price_alerts::For<'a> {
    price_alerts::For {
        exchange: EXCHANGE,
        symbol: &contract.symbol,
        now: Some(contract.mark),
        typed,
    }
}

/// The price alerts of `contract`, and one more, in any mode. Nothing when
/// they were not read: the widget of their own says why.
fn alerts(b: &mut Builder, contract: &Contract, view: &View<'_>) {
    let Some(CompanyRead::Read(list)) = view.alerts.known else {
        return;
    };
    b.heading("alerts", aw::NEW, None);
    price_alerts::form(b, &alert_for(contract, view.alert), aw::PRICE, &view.alerts);
    price_alerts::rows(b, &list.alerts, view.alerts.removing, |one| {
        one.of(EXCHANGE, &contract.symbol)
    });
    b.quiet("alerts-how", aw::HOW_CRYPTO);
}

/// What is held of `contract`, and the button that ends it.
fn mine(b: &mut Builder, contract: &Contract, held: &Held, view: &View<'_>) {
    b.heading("mine", w::HELD, Some(holding(held)));
    let mut lines = vec![result(held)];
    if let Some(at) = contract.dollars(held.entry) {
        lines.push(line(w::OPENED_AT, dollars(at), None));
    }
    if let Some(margin) = held.margin {
        lines.push(line(
            w::AT_STAKE,
            sized(margin * Decimal::from(held.count())),
            None,
        ));
        lines.push(ends(
            contract,
            w::ENDS_AT,
            contract.ends_at(held.side(), held.entry, margin),
        ));
    }
    b.line_list("mine-lines", &lines);
    close_button(b, view);
}

/// The profit or loss on what is held.
fn result(held: &Held) -> Line {
    Line {
        tone: match sign(held.pnl) {
            Tone::Up => flinttrade_view::system::Tone::Good,
            Tone::Down => flinttrade_view::system::Tone::Bad,
            _ => Default::default(),
        },
        ..line(w::PNL, money(held.pnl, 2), None)
    }
}

fn close_button(b: &mut Builder, view: &View<'_>) {
    if view.place == Place::Practice {
        let label = if view.sending { w::SENDING } else { w::CLOSE };
        b.controls(
            "close",
            vec![button(press::CLOSE, label, Look::Outline, view.sending)],
        );
    }
}

impl ScreenPanel for CryptoPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        let signed_in = self.engine.read(cx).reader().is_some();
        let practice = self.h.practice.read(cx);
        let held = held(practice.positions());
        let waiting = waiting(practice.orders().filter(|_| practice.in_practice()));
        let view = View {
            options: self.chain.shown(),
            waiting: &waiting,
            cancelling: practice.cancelling(),
            kind: self.kind,
            price: &self.price,
            on: self.on.as_deref(),
            place: if practice.in_practice() {
                Place::Practice
            } else if practice.in_live() {
                Place::Live
            } else {
                Place::None
            },
            held: if practice.in_practice() { &held } else { &[] },
            leverage: self.leverage,
            count: &self.count,
            sending: self.h.account.read(cx).crypto_sent(),
            all: self.all,
            alert: &self.alert,
            alerts: self.h.price_alerts.read(cx).shown(),
        };
        Screen::Page(Box::new(page(
            signed_in.then_some(&self.known),
            &view,
            now_ist(),
        )))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Press { id } => match id.as_str() {
                press::AGAIN => {
                    self.forget();
                    self.ask(cx);
                }
                press::BACK => self.on = None,
                press::ALL => self.all = true,
                price_alerts::SET => self.set_alert(cx),
                press::BUY => self.place(Side::Buy, window, cx),
                press::SELL => self.place(Side::Sell, window, cx),
                press::CLOSE => self.close(window, cx),
                id => {
                    if self.press_options(id, cx) {
                        // Told apart there.
                    } else if let Some(symbol) = id.strip_prefix(press::ONE) {
                        self.look_at(symbol, cx);
                    } else if let Some(times) = id.strip_prefix(press::TIMES) {
                        self.leverage = times.parse().unwrap_or(1);
                    } else if let Some(at) = id.strip_prefix(press::KIND) {
                        let kind = at.parse().ok().and_then(|at: usize| Kind::ALL.get(at));
                        self.choose(kind.copied().unwrap_or_default());
                    } else if let Some(change) = price_alerts::removes(id) {
                        let alerts = self.h.price_alerts.clone();
                        alerts.update(cx, |alerts, cx| alerts.change(&change, cx));
                    } else if let Some(id) = id.strip_prefix(cancel_order::PRESS) {
                        crate::order_gate::cancel(id, window, cx);
                    }
                }
            },
            Action::Field { id, text } if id == press::COUNT => self.count = text,
            Action::Field { id, text } if id == press::PRICE => self.price = text,
            Action::Field { id, text } if id == price_alerts::PRICE => self.alert.text = text,
            _ => return,
        }
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for CryptoPanel {}
impl Focusable for CryptoPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for CryptoPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(NAME);
        state.info = PanelInfo::panel(serde_json::json!({}));
        state
    }
}
impl Panel for CryptoPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_CRYPTO,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_CRYPTO.into())
    }
}

impl Render for CryptoPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.on_show.drawn();
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_CRYPTO,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use time::macros::{date, time};

    use super::*;

    fn known() -> Known {
        let row = |symbol: &str, mark: &str, change: &str| {
            serde_json::json!({
                "symbol": symbol, "coin": "BTC", "name": "Bitcoin", "coins": "0.001",
                "mark": mark, "price_step": "0.0001", "change_percent": change, "high": "101000", "low": null,
                "turnover": "1250000000", "initial_pct": "1", "maintenance_pct": "0.5",
                "margin_grows_above": "200000", "funding_pct": "0.01", "funding_every": 28_800,
                "next_funding": "2026-12-31T05:30:00+05:30",
            })
        };
        let table = serde_json::from_value(serde_json::json!({
            "as_of": "2026-12-30T23:10:00+05:30", "rupees_per_dollar": "85",
            "contracts": [row("BTCUSD", "100000", "1.5"), row("DOGEUSD", "0.1234", "-2")],
        }));
        Some(CompanyRead::Read(table.expect("table")))
    }

    static NO_ALERT: price_alerts::Typed = price_alerts::Typed {
        text: String::new(),
        emptied: 0,
    };

    pub(super) const VIEW: View<'static> = View {
        options: None,
        on: None,
        place: Place::Practice,
        held: &[],
        waiting: &[],
        cancelling: &[],
        kind: Kind::Market,
        price: "",
        leverage: 10,
        count: "20",
        sending: false,
        all: false,
        alert: &NO_ALERT,
        alerts: Shown {
            known: None,
            refused: None,
            busy: false,
            removing: None,
        },
    };

    fn shown(view: &View<'_>) -> Page {
        let now = IstDateTime::new(date!(2026 - 12 - 30), time!(23:10));
        page(Some(&known()), view, now)
    }

    fn text(view: &View<'_>) -> String {
        format!("{:?}", shown(view).blocks)
    }

    fn has(view: &View<'_>, id: &str) -> bool {
        shown(view).blocks.iter().any(|block| block.id == id)
    }

    #[::core::prelude::v1::test]
    fn the_list_is_open_at_any_hour() {
        let list = text(&VIEW);
        for words in [
            "$100,000.00",
            "+1.50%",
            "$1.2B",
            "$0.1234",
            "-2.00%",
            "one-BTCUSD",
        ] {
            assert!(list.contains(words), "{words}: {list}");
        }
        assert!(!has(&VIEW, "held-list") && !has(&VIEW, "more"));
    }

    #[::core::prelude::v1::test]
    fn an_order_says_what_it_blocks_and_what_ends_it() {
        let on = View {
            on: Some("BTCUSD"),
            ..VIEW
        };
        let one = text(&on);
        for words in [
            "₹1,70,000",
            "₹17,000",
            "$90,500.00",
            "$109,500.00",
            "9.5% away",
            "Buyer pays ₹17.00",
            "05:30, 0.01%",
            "Buyer pays ₹51.00",
            "At 10x, a move of 9.5%",
        ] {
            assert!(one.contains(words), "{words}: {one}");
        }
        assert!(has(&on, "act") && !has(&on, "close") && !has(&on, "big"));
        // With less leverage there is nothing to warn about.
        assert!(!has(
            &View {
                leverage: 2,
                ..on.clone()
            },
            "thin"
        ));
        assert!(has(
            &View {
                count: "3000",
                ..on.clone()
            },
            "big"
        ));
        // A count that is not one places nothing.
        let wrong = View {
            count: "1.5",
            ..on.clone()
        };
        assert!(text(&wrong).contains(w::NOT_A_COUNT) && !has(&wrong, "lines"));
        assert!(!text(&wrong).contains("look: Primary, disabled: false"));
    }

    #[::core::prelude::v1::test]
    fn an_alert_can_be_set_in_any_mode_and_shows_its_own_contract_only() {
        let row = |id: u64, symbol: &str| {
            serde_json::json!({"id": id, "exchange": "CRYPTO", "symbol": symbol,
                "price": "95000", "rises": false, "watched": true})
        };
        let list = serde_json::json!({"alerts": [row(2, "BTCUSD"), row(1, "DOGEUSD")]});
        let known = CompanyRead::Read(serde_json::from_value(list).expect("alerts"));
        let price = price_alerts::Typed {
            text: "105000".to_owned(),
            ..NO_ALERT.clone()
        };
        let on = View {
            on: Some("BTCUSD"),
            place: Place::None,
            alert: &price,
            alerts: Shown {
                known: Some(&known),
                ..VIEW.alerts
            },
            ..VIEW
        };
        let page = text(&on);
        for words in [
            "Tells you when BTCUSD rises to $105,000.00.",
            "alert-remove-2",
            "$95,000.00",
        ] {
            assert!(page.contains(words), "{words}: {page}");
        }
        assert!(!page.contains("alert-remove-1"));
    }

    #[::core::prelude::v1::test]
    fn only_practice_has_buttons() {
        for (place, words) in [(Place::Live, w::LIVE_NOTE), (Place::None, w::NO_MODE_NOTE)] {
            let on = View {
                on: Some("BTCUSD"),
                place,
                ..VIEW
            };
            assert!(!has(&on, "act") && !has(&on, "close"));
            assert!(text(&on).contains(words));
        }
    }

    #[::core::prelude::v1::test]
    fn what_is_held_can_be_closed() {
        let d = |text: &str| text.parse::<Decimal>().expect("number");
        let held = [Held {
            symbol: "BTCUSD".to_owned(),
            net: -20,
            entry: d("8500"),
            margin: Some(d("850")),
            pnl: d("-120.5"),
        }];
        let list = View {
            held: &held,
            ..VIEW
        };
        assert!(text(&list).contains("20 sold") && text(&list).contains("-₹120.50"));
        let on = View {
            on: Some("BTCUSD"),
            ..list
        };
        assert!(has(&on, "close"));
        assert!(text(&on).contains("$109,500.00"), "where a sale ends");
    }

    /// Whether Buy and Sell can be pressed.
    fn open(view: &View<'_>) -> [bool; 2] {
        let page = format!("{:?}", shown(view).blocks);
        [press::BUY, press::SELL].map(|id| {
            let at = page.find(&format!("Button {{ id: {id:?}")).expect(id);
            let end = page[at..].find('}').expect("end");
            page[at..at + end].contains("disabled: false")
        })
    }

    #[::core::prelude::v1::test]
    fn an_order_at_a_price_waits_for_it() {
        let limit = View {
            on: Some("BTCUSD"),
            kind: Kind::Limit,
            price: "90000.00005",
            ..VIEW
        };
        let page = text(&limit);
        for words in [
            "₹7,650.00 a contract",
            "a buy goes at $90,000.00, a sale at $90,000.0001",
            w::LIMIT_NOTE,
            // Worked out at the order's own price.
            "₹1,53,000",
            "₹15,300",
        ] {
            assert!(page.contains(words), "{words}: {page}");
        }
        assert_eq!(open(&limit), [true, true]);
        let stop = |price| View {
            kind: Kind::Stop,
            price,
            ..limit.clone()
        };
        assert_eq!(open(&stop("90000")), [false, true]);
        assert_eq!(open(&stop("110000")), [true, false]);
        assert_eq!(open(&stop("100000")), [false, false]);
        for not in ["", "ten"] {
            assert_eq!(open(&stop(not)), [false, false]);
            let page = text(&stop(not));
            assert!(page.contains(w::NOT_A_PRICE) && !page.contains(w::FIGURES));
        }
    }

    #[::core::prelude::v1::test]
    fn an_order_that_waits_is_listed_and_can_be_cancelled() {
        let d = |text: &str| text.parse::<Decimal>().expect("number");
        let one = |id: &str, symbol: &str, kind, rupees: &str| Waiting {
            id: id.to_owned(),
            symbol: symbol.to_owned(),
            action: "SELL".to_owned(),
            contracts: 5,
            kind,
            rupees: d(rupees),
        };
        let orders = [
            one("a", "BTCUSD", Kind::Stop, "8075.0425"),
            one("b", "DOGEUSD", Kind::Limit, "0.0106"),
        ];
        let asked = ["b".to_owned()];
        let list = View {
            waiting: &orders,
            cancelling: &asked,
            ..VIEW
        };
        let page = text(&list);
        for words in [
            "Sell 5",
            "Stop, BTCUSD",
            "$95,000.50",
            "cancel:a",
            "Limit, DOGEUSD",
            "Cancelling",
        ] {
            assert!(page.contains(words), "{words}: {page}");
        }
        assert!(!page.contains("cancel:b"));
        let on = text(&View {
            on: Some("BTCUSD"),
            ..list
        });
        assert!(on.contains("cancel:a") && !on.contains("DOGEUSD"));
    }
}
