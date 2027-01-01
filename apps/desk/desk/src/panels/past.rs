//! The Past prices widget: charts of what the desk's live charts do not
//! have, a coin of Delta Exchange's and a future or option that has expired.
//! A page of lists to choose from ([`page`]), then the chart
//! ([`LiveChart`]) with the same tools as the Chart widget's.
//!
//! Nothing here is a live price and nothing places an order. A coin's chart
//! gains its newest minutes once a minute while it is on show.

use std::rc::Rc;
use std::time::{Duration, Instant};

use flinttrade_desk_core::candles::Candle;
use flinttrade_desk_core::engine::client::{BrokerTold, CompanyRead};
use flinttrade_desk_core::live::history::candles_of;
use flinttrade_desk_core::past_prices::{self, Past};
use flinttrade_screens::tracking::{
    Action, Choice, Choices, Group, Screen, Tone,
    board::{Cell, Table},
    candles::{CandleWidget, ChartInput},
    page::{Field, Look, NotedField, Page},
};
use flinttrade_view::crypto::{CryptoTable, dollars};
use flinttrade_view::past::{ExpiredContracts, ExpiredDays, Ladder, strike_words};
use flinttrade_view::{en_in, theme::LinkColour, words::desk, words::past as w};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::Date;

use super::WidgetHandles;
use super::study::Subject;
use crate::{
    chart_screen::LiveChart,
    engine::{EngineLink, now_ist},
    page::{Builder, button, column, noted, tab},
    screen_host::{self, Mount, OnShow, ScreenPanel},
    share::Listed,
};

/// The name the layout knows the widget by.
pub const NAME: &str = "PastPrices";
/// How long a coin's candles, and the coins' prices, stand.
const FRESH: Duration = Duration::from_secs(60);
/// How long until a read that failed is tried again.
const AGAIN: Duration = Duration::from_secs(60);
/// How often the widget looks whether it is time to.
const BEAT: Duration = Duration::from_secs(5);
/// The expiry days shown before the rest is asked for.
const DAYS: usize = 8;
/// What the contracts are first listed of.
const FIRST: &str = "NIFTY";

mod press {
    pub const COINS: &str = "coins";
    pub const EXPIRED: &str = "expired";
    pub const AGAIN: &str = "again";
    pub const ON: &str = "on";
    pub const ON_GO: &str = "on-go";
    pub const STRIKE: &str = "strike";
    pub const ALL_DAYS: &str = "all-days";
    pub const DAY: &str = "day-";
    pub const COIN: &str = "coin-";
    pub const CONTRACT: &str = "was-";
    pub const KEPT: &str = "kept-";
}

/// Which list is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum List {
    /// Delta Exchange's coins.
    #[default]
    Coins,
    /// Futures and options that have expired.
    Expired,
}

/// What the widget keeps in a saved layout.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    list: List,
    shown: Option<Past>,
    kept: Vec<Past>,
    chart: Option<Value>,
}

/// An index or a share as the engine lists its expired contracts:
/// `NFO:NIFTY`.
fn written_on(subject: &Subject) -> String {
    let venue = match subject {
        Subject::Share(share) if share.exchange == Listed::Bse => "BFO",
        Subject::Index(index) if subject.key().starts_with("BSE_INDEX") => {
            return format!("BFO:{}", index.code);
        }
        _ => "NFO",
    };
    format!("{venue}:{}", subject.code())
}

/// A list as far as it was read, and when that was; what has not been
/// asked for has neither.
#[derive(Debug)]
struct Part<T> {
    told: Option<BrokerTold<T>>,
    asked: Option<Instant>,
}

impl<T> Default for Part<T> {
    fn default() -> Self {
        Self {
            told: None,
            asked: None,
        }
    }
}

impl<T> Part<T> {
    /// Whether it is time to ask: never read, or `fresh` or a failure's
    /// pause ago. What a broker refused is not asked for again by itself.
    fn due(&self, fresh: Option<Duration>) -> bool {
        let Some(asked) = self.asked else {
            return true;
        };
        match &self.told {
            None | Some(BrokerTold::Later) => asked.elapsed() >= AGAIN,
            Some(BrokerTold::Read(_)) => fresh.is_some_and(|fresh| asked.elapsed() >= fresh),
            Some(_) => false,
        }
    }

    /// Takes an answer. One that did not come leaves what was read before.
    fn take(&mut self, told: BrokerTold<T>) {
        let keeps =
            matches!(told, BrokerTold::Later) && matches!(self.told, Some(BrokerTold::Read(_)));
        if !keeps {
            self.told = Some(told);
        }
    }

    fn read(&self) -> Option<&T> {
        match &self.told {
            Some(BrokerTold::Read(read)) => Some(read),
            _ => None,
        }
    }
}

/// Why `told` shows nothing, in words; none when it was read.
fn why<T>(told: Option<&BrokerTold<T>>, candles: bool) -> Option<&'static str> {
    Some(match told {
        None if candles => w::READING_CANDLES,
        None => w::READING,
        Some(BrokerTold::Read(_)) => return None,
        Some(BrokerTold::None) if candles => w::NO_CANDLES,
        Some(BrokerTold::None) => w::NONE,
        Some(BrokerTold::SignIn) => w::SIGN_IN,
        Some(BrokerTold::Plan) => w::PLAN,
        Some(BrokerTold::Later) if candles => w::LATER_CANDLES,
        Some(BrokerTold::Later) => w::LATER,
        Some(BrokerTold::Never) => w::NEVER,
    })
}

/// The candles of one length.
type Candles = Part<Rc<Vec<Candle>>>;

/// The box that names an index or a share.
#[derive(Debug, Clone, Default)]
pub struct Named {
    text: String,
    wrong: bool,
    emptied: u64,
}

/// What the page of lists shows.
#[derive(Debug, Clone, Copy)]
pub struct View<'a> {
    /// Which list.
    pub list: List,
    /// The charts looked at before.
    pub kept: &'a [Past],
    /// The coins.
    pub coins: Option<&'a BrokerTold<CryptoTable>>,
    /// What the contracts are of, by its code.
    pub on: &'a str,
    /// The box that changes it.
    pub named: &'a Named,
    /// The days they expired on.
    pub days: Option<&'a BrokerTold<ExpiredDays>>,
    /// Every day, not only the newest.
    pub all_days: bool,
    /// The day chosen.
    pub day: Option<Date>,
    /// Its contracts.
    pub contracts: Option<&'a BrokerTold<ExpiredContracts>>,
    /// The figures a strike is looked for by.
    pub strike: &'a str,
}

/// The Past prices panel.
pub struct PastPanel {
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    list: List,
    shown: Option<Past>,
    kept: Vec<Past>,
    chart: LiveChart,
    minutes: Candles,
    days: Candles,
    coins: Part<CryptoTable>,
    on: Subject,
    named: Named,
    expiries: Part<ExpiredDays>,
    all_days: bool,
    expiry: Option<Date>,
    contracts: Part<ExpiredContracts>,
    strike: String,
    generation: Option<u64>,
    reading: Option<Task<()>>,
    on_show: OnShow,
    mount: Option<Mount>,
    focus: FocusHandle,
    _beat: Task<()>,
    _subs: Vec<Subscription>,
}

/// One thing to ask the engine.
enum Ask {
    Coins,
    Days(String),
    Contracts(String, Date),
    Candles(Past, bool, Date, Date),
}

/// Its answer.
enum Answer {
    Coins(BrokerTold<CryptoTable>),
    Days(BrokerTold<ExpiredDays>),
    Contracts(BrokerTold<ExpiredContracts>),
    Candles(bool, BrokerTold<Vec<Candle>>),
}

fn told_with<T, U>(told: BrokerTold<T>, with: impl FnOnce(T) -> U) -> BrokerTold<U> {
    match told {
        BrokerTold::Read(read) => BrokerTold::Read(with(read)),
        BrokerTold::None => BrokerTold::None,
        BrokerTold::SignIn => BrokerTold::SignIn,
        BrokerTold::Plan => BrokerTold::Plan,
        BrokerTold::Later => BrokerTold::Later,
        BrokerTold::Never => BrokerTold::Never,
    }
}

/// The coins' list in the other lists' words.
fn of_coins(read: CompanyRead<CryptoTable>) -> BrokerTold<CryptoTable> {
    match read {
        CompanyRead::Read(table) => BrokerTold::Read(table),
        CompanyRead::None => BrokerTold::None,
        CompanyRead::SignIn => BrokerTold::SignIn,
        CompanyRead::Later => BrokerTold::Later,
        CompanyRead::Never => BrokerTold::Never,
    }
}

impl Ask {
    /// The answer to give for a read that failed.
    fn failed(&self) -> Answer {
        match self {
            Self::Coins => Answer::Coins(BrokerTold::Later),
            Self::Days(_) => Answer::Days(BrokerTold::Later),
            Self::Contracts(..) => Answer::Contracts(BrokerTold::Later),
            Self::Candles(_, daily, ..) => Answer::Candles(*daily, BrokerTold::Later),
        }
    }
}

impl PastPanel {
    /// A widget restored from `saved`, or a new one.
    pub fn new(h: &WidgetHandles, saved: Option<&Value>, cx: &mut Context<'_, Self>) -> Self {
        let engine = h.practice.read(cx).engine().clone();
        let saved: Saved = saved
            .and_then(|saved| serde_json::from_value(saved.clone()).ok())
            .unwrap_or_default();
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
        let scale = h.appearance.read(cx).text_scale();
        let mut panel = Self {
            list: saved.list,
            shown: saved.shown,
            kept: saved.kept,
            chart: LiveChart::new(saved.chart.as_ref(), scale),
            minutes: Candles::default(),
            days: Candles::default(),
            coins: Part::default(),
            on: Subject::typed(FIRST).unwrap_or_else(|| unreachable!("NIFTY is an index")),
            named: Named::default(),
            expiries: Part::default(),
            all_days: false,
            expiry: None,
            contracts: Part::default(),
            strike: String::new(),
            generation: None,
            reading: None,
            on_show: OnShow::default(),
            mount: None,
            focus: cx.focus_handle(),
            _beat: beat,
            _subs: vec![
                cx.observe(&engine, |this, _, cx| this.follow_engine(cx)),
                cx.observe(&h.appearance, |this, appearance, cx| {
                    let scale = appearance.read(cx).text_scale();
                    this.chart.set_scale(scale);
                    cx.notify();
                }),
            ],
            engine,
            h: h.clone(),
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

    /// Drops what was read, to be read afresh.
    fn forget(&mut self) {
        self.reading = None;
        self.coins = Part::default();
        self.expiries = Part::default();
        self.contracts = Part::default();
        self.minutes = Candles::default();
        self.days = Candles::default();
    }

    /// What to ask for next, for what is on show.
    fn next(&self, today: Date) -> Option<Ask> {
        if let Some(past) = &self.shown {
            let fresh = past.trades().then_some(FRESH);
            // A chart of minutes needs the days as well: pivots and the
            // reading over several lengths are worked out from them.
            let (daily, part) = if !self.chart.is_daily() && self.minutes.due(fresh) {
                (false, &self.minutes)
            } else if self.days.due(fresh) {
                (true, &self.days)
            } else {
                return None;
            };
            let newest = part
                .read()
                .and_then(|candles| candles.last())
                .map(|candle| candle.time.date());
            let (from, to) = past.days(daily, newest, today)?;
            return Some(Ask::Candles(past.clone(), daily, from, to));
        }
        if self.list == List::Coins {
            return self.coins.due(Some(FRESH)).then_some(Ask::Coins);
        }
        let on = written_on(&self.on);
        if self.expiries.due(None) {
            return Some(Ask::Days(on));
        }
        let day = self.expiry.filter(|_| self.contracts.due(None))?;
        Some(Ask::Contracts(on, day))
    }

    /// Asks for what is missing or old, one thing at a time.
    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        if self.reading.is_some() {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let Some(ask) = self.next(now_ist().date()) else {
            return;
        };
        let asked = Some(Instant::now());
        match &ask {
            Ask::Coins => self.coins.asked = asked,
            Ask::Days(_) => self.expiries.asked = asked,
            Ask::Contracts(..) => self.contracts.asked = asked,
            Ask::Candles(_, true, ..) => self.days.asked = asked,
            Ask::Candles(..) => self.minutes.asked = asked,
        }
        let generation = reader.generation;
        let job = cx.background_executor().spawn(async move {
            let (client, session) = (&reader.client, &reader.session);
            let answer = match &ask {
                Ask::Coins => client
                    .price_crypto(session, None)
                    .map(|read| Answer::Coins(of_coins(read))),
                Ask::Days(on) => client.expired_days(session, on).map(Answer::Days),
                Ask::Contracts(on, day) => client
                    .expired_contracts(session, on, *day)
                    .map(Answer::Contracts),
                Ask::Candles(past, daily, from, to) => client
                    .past_candles(session, past, if *daily { "1d" } else { "1m" }, *from, *to)
                    .map(|told| Answer::Candles(*daily, told_with(told, |read| candles_of(&read)))),
            };
            answer.map_err(|error| (error, ask.failed()))
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                let answer = result.unwrap_or_else(|(error, answer)| {
                    let engine = this.engine.clone();
                    engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    answer
                });
                this.take(answer);
                this.ask(cx);
                cx.notify();
            });
        }));
    }

    fn take(&mut self, answer: Answer) {
        match answer {
            Answer::Coins(told) => self.coins.take(told),
            Answer::Days(told) => {
                self.expiries.take(told);
                // The newest day opens by itself.
                if self.expiry.is_none() {
                    self.expiry = self
                        .expiries
                        .read()
                        .and_then(|days| days.newest_first().first().copied());
                }
            }
            Answer::Contracts(told) => self.contracts.take(told),
            Answer::Candles(daily, told) => {
                let part = if daily {
                    &mut self.days
                } else {
                    &mut self.minutes
                };
                let had = part.read().map(|had| had.to_vec());
                let told = match (told, had) {
                    // Nothing newer yet.
                    (BrokerTold::None, Some(_)) => return,
                    (told, had) => told_with(told, |newer| {
                        Rc::new(past_prices::joined(had.unwrap_or_default(), newer))
                    }),
                };
                part.take(told);
                self.draw();
            }
        }
    }

    /// Gives the chart what was read.
    fn draw(&mut self) {
        let Some(past) = &self.shown else {
            return;
        };
        let of = |part: &Candles| part.read().cloned().unwrap_or_default();
        self.chart
            .show_ended(past, of(&self.minutes), of(&self.days));
    }

    fn save(&self, cx: &mut Context<'_, Self>) {
        self.h.save.update(cx, |_, cx| cx.notify());
    }

    /// Opens the chart of `past`.
    fn show(&mut self, past: Past, cx: &mut Context<'_, Self>) {
        past_prices::keep(&mut self.kept, &past);
        self.shown = Some(past);
        self.minutes = Candles::default();
        self.days = Candles::default();
        self.reading = None;
        self.draw();
        self.save(cx);
    }

    /// Lists the contracts of what was typed.
    fn name_it(&mut self) {
        let subject = Subject::typed(&self.named.text);
        self.named.wrong = subject.is_none();
        if let Some(subject) = subject {
            self.named.text.clear();
            self.named.emptied += 1;
            self.on = subject;
            self.expiries = Part::default();
            self.contracts = Part::default();
            self.expiry = None;
            self.all_days = false;
            self.strike.clear();
            self.reading = None;
        }
    }

    fn pressed(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        match id {
            press::COINS => self.list = List::Coins,
            press::EXPIRED => self.list = List::Expired,
            press::AGAIN => self.forget(),
            press::ON_GO => self.name_it(),
            press::ALL_DAYS => self.all_days = true,
            id => {
                if let Some(symbol) = id.strip_prefix(press::COIN) {
                    self.show(Past::Coin(symbol.to_owned()), cx);
                } else if let Some(name) = id.strip_prefix(press::CONTRACT) {
                    self.show(Past::Expired(name.to_owned()), cx);
                } else if let Some(at) = id.strip_prefix(press::KEPT) {
                    let past = at.parse().ok().and_then(|at: usize| self.kept.get(at));
                    if let Some(past) = past.cloned() {
                        self.show(past, cx);
                    }
                } else if let Some(day) = id.strip_prefix(press::DAY) {
                    let days = self.expiries.read().map(ExpiredDays::newest_first);
                    let day = days
                        .unwrap_or_default()
                        .into_iter()
                        .find(|one| one.to_string() == day);
                    if day.is_some() && day != self.expiry {
                        self.expiry = day;
                        self.contracts = Part::default();
                        self.reading = None;
                    }
                }
            }
        }
        if matches!(id, press::COINS | press::EXPIRED) {
            self.save(cx);
        }
        self.ask(cx);
    }
}

/// The page of lists; `None` while the desk is signed out.
#[must_use]
pub fn page(view: Option<&View<'_>>) -> Page {
    let mut b = Builder::widget();
    let Some(view) = view else {
        b.empty("nothing", w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL);
        return b.finish();
    };
    b.place(format!("{:?}", view.list));
    b.controls(
        "lists",
        vec![
            tab(press::COINS, w::COINS, view.list == List::Coins),
            tab(press::EXPIRED, w::EXPIRED, view.list == List::Expired),
        ],
    );
    if !view.kept.is_empty() {
        let kept = view.kept.iter().enumerate().map(|(at, past)| {
            let id = format!("{}{at}", press::KEPT);
            button(&id, &past.words(), Look::Ghost, false)
        });
        b.controls("kept", kept.collect());
    }
    match view.list {
        List::Coins => coins(&mut b, view),
        List::Expired => expired(&mut b, view),
    }
    b.finish()
}

/// Says why `told` shows nothing, with a button to ask again where that can
/// help; whether it did.
fn unread<T>(b: &mut Builder, id: &str, told: Option<&BrokerTold<T>>) -> bool {
    let Some(why) = why(told, false) else {
        return false;
    };
    b.quiet(id, why);
    let helps = matches!(
        told,
        Some(BrokerTold::SignIn | BrokerTold::Plan | BrokerTold::Later)
    );
    if helps {
        b.controls(
            "retry",
            vec![button(
                press::AGAIN,
                flinttrade_view::words::crypto::AGAIN,
                Look::Outline,
                false,
            )],
        );
    }
    true
}

fn coins(b: &mut Builder, view: &View<'_>) {
    b.quiet("detail", w::COINS_DETAIL);
    if unread(b, "coins-why", view.coins) {
        return;
    }
    let Some(BrokerTold::Read(table)) = view.coins else {
        return;
    };
    let rows = table.contracts.iter().map(|one| {
        let mut name = noted(one.symbol.as_str(), Some(one.name.clone()), Tone::Plain);
        name.press = Some(format!("{}{}", press::COIN, one.symbol));
        let change = one.change_percent;
        let tone = match change {
            Some(change) if change.is_sign_negative() && !change.is_zero() => Tone::Down,
            Some(change) if !change.is_zero() => Tone::Up,
            _ => Tone::Plain,
        };
        vec![
            name,
            noted(
                dollars(one.mark),
                change.map(|change| format!("{}%", en_in::signed(change, 2))),
                tone,
            ),
        ]
    });
    let rows = rows.collect();
    b.table(
        "coin-list",
        Table {
            columns: vec![
                column(w::COIN, 180.0, false),
                column(w::PRICE, 130.0, false),
            ],
            rows,
        },
    );
}

fn expired(b: &mut Builder, view: &View<'_>) {
    b.quiet("detail", w::EXPIRED_DETAIL);
    b.pair(
        "what",
        vec![NotedField {
            id: press::ON.to_owned(),
            field: Field {
                label: Some(w::ON.to_owned()),
                hint: w::ON_HINT.to_owned(),
                value: Some(view.named.text.clone()),
                error: view.named.wrong.then(|| w::NOT_A_CODE.to_owned()),
                submit: Some(press::ON_GO.to_owned()),
                reset: view.named.emptied,
                width: Some(300.0),
                ..Field::default()
            },
            note: None,
        }],
    );
    b.heading("on", view.on, None);
    if unread(b, "days-why", view.days) {
        return;
    }
    let Some(BrokerTold::Read(days)) = view.days else {
        return;
    };
    let days = days.newest_first();
    let most = if view.all_days { usize::MAX } else { DAYS };
    let mut tabs: Vec<_> = days
        .iter()
        .take(most)
        .map(|day| {
            let id = format!("{}{day}", press::DAY);
            tab(&id, &en_in::date(*day), view.day == Some(*day))
        })
        .collect();
    if days.len() > DAYS && !view.all_days {
        tabs.push(button(press::ALL_DAYS, w::ALL_DAYS, Look::Ghost, false));
    }
    b.small("expired-on", w::EXPIRED_ON, Tone::Muted)
        .controls("days", tabs);
    if view.day.is_none() {
        return;
    }
    b.heading("contracts", w::CONTRACTS, None);
    if unread(b, "contracts-why", view.contracts) {
        return;
    }
    if let Some(BrokerTold::Read(listed)) = view.contracts {
        contracts(b, &Ladder::of(&listed.contracts), view.strike);
    }
}

/// An expiry's future, and its options by strike: those with `typed` in
/// their strike.
fn contracts(b: &mut Builder, ladder: &Ladder, typed: &str) {
    if let Some(future) = &ladder.future {
        let id = format!("{}{future}", press::CONTRACT);
        b.controls("future", vec![button(&id, w::FUTURE, Look::Outline, false)]);
    }
    if ladder.strikes.is_empty() {
        return;
    }
    b.field(
        press::STRIKE,
        Field {
            hint: w::FIND_STRIKE.to_owned(),
            numeric: true,
            width: Some(180.0),
            value: Some(typed.to_owned()),
            ..Field::default()
        },
    );
    let typed: String = typed
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let option = |name: Option<&String>, words: &str| {
        name.map_or_else(Cell::default, |name| Cell {
            press: Some(format!("{}{name}", press::CONTRACT)),
            ..Cell::plain(words)
        })
    };
    let rows: Vec<Vec<Cell>> = ladder
        .strikes
        .iter()
        .filter(|(strike, ..)| strike.normalize().to_string().contains(&typed))
        .map(|(strike, call, put)| {
            vec![
                Cell::plain(strike_words(*strike)),
                option(call.as_ref(), w::CALL),
                option(put.as_ref(), w::PUT),
            ]
        })
        .collect();
    if rows.is_empty() {
        b.quiet("no-strike", w::NO_STRIKE);
        return;
    }
    let columns = vec![
        column(w::STRIKE, 110.0, false),
        column(w::CALL, 90.0, false),
        column(w::PUT, 90.0, false),
    ];
    b.table("strikes", Table { columns, rows });
}

impl ScreenPanel for PastPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        let signed_in = self.engine.read(cx).reader().is_some();
        if self.shown.is_none() || !signed_in {
            let view = View {
                list: self.list,
                kept: &self.kept,
                coins: self.coins.told.as_ref(),
                on: self.on.code(),
                named: &self.named,
                days: self.expiries.told.as_ref(),
                all_days: self.all_days,
                day: self.expiry,
                contracts: self.contracts.told.as_ref(),
                strike: &self.strike,
            };
            return Screen::Page(Box::new(page(signed_in.then_some(&view))));
        }
        let part = if self.chart.is_daily() {
            &self.days
        } else {
            &self.minutes
        };
        let mut bar = self.chart.toolbar(None);
        bar.picker = Some(Choices {
            group: Group::Instrument,
            choices: std::iter::once(Choice {
                label: w::CHOOSE.to_owned(),
                chosen: false,
            })
            .chain(self.kept.iter().map(|past| Choice {
                label: past.words(),
                chosen: self.shown.as_ref() == Some(past),
            }))
            .collect(),
        });
        Screen::Candles(Box::new(CandleWidget {
            bar,
            chart: self.chart.screen(0, None),
            no_price: why(part.told.as_ref(), true)
                .unwrap_or(w::NO_CANDLES)
                .to_owned(),
        }))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Press { id } => self.pressed(&id, cx),
            Action::Field { id, text } if id == press::ON => {
                self.named.text = text;
                self.named.wrong = false;
            }
            Action::Field { id, text } if id == press::STRIKE => self.strike = text,
            // The way back to the lists, then the charts looked at before.
            Action::Choose {
                group: Group::Instrument,
                index,
            } => {
                match index.checked_sub(1).and_then(|at| self.kept.get(at)) {
                    Some(past) if self.shown.as_ref() == Some(past) => return,
                    Some(past) => self.show(past.clone(), cx),
                    None if index == 0 => {
                        self.shown = None;
                        self.reading = None;
                        self.save(cx);
                    }
                    None => return,
                }
                self.ask(cx);
            }
            Action::Chart { chart: 0, input } => {
                let length = matches!(input, ChartInput::Interval { .. });
                let changed = self.chart.input(input);
                if length {
                    // Days and minutes are read apart.
                    self.draw();
                    self.ask(cx);
                }
                if changed.saved {
                    self.save(cx);
                }
                if !changed.shown {
                    return;
                }
            }
            _ => return,
        }
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for PastPanel {}
impl Focusable for PastPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for PastPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(NAME);
        let saved = Saved {
            list: self.list,
            shown: self.shown.clone(),
            kept: self.kept.clone(),
            chart: Some(self.chart.saved_state()),
        };
        state.info = PanelInfo::panel(serde_json::to_value(saved).unwrap_or_default());
        state
    }
}
impl Panel for PastPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let words = self
            .shown
            .as_ref()
            .map_or_else(|| desk::WIDGET_PAST.to_owned(), Past::words);
        super::title(words, LinkColour::Unlinked, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_PAST.into())
    }
}

impl Render for PastPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.on_show.drawn();
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_PAST,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view<'a>(
        list: List,
        named: &'a Named,
        days: Option<&'a BrokerTold<ExpiredDays>>,
        contracts: Option<&'a BrokerTold<ExpiredContracts>>,
    ) -> View<'a> {
        let day = match days {
            Some(BrokerTold::Read(days)) => days.newest_first().first().copied(),
            _ => None,
        };
        View {
            list,
            kept: &[],
            coins: None,
            on: "NIFTY",
            named,
            days,
            all_days: false,
            day,
            contracts,
            strike: "",
        }
    }

    fn text(view: &View<'_>) -> String {
        serde_json::to_string(&page(Some(view))).expect("page")
    }

    fn days() -> BrokerTold<ExpiredDays> {
        let all: Vec<String> = (1..=12).map(|day| format!("2026-11-{day:02}")).collect();
        BrokerTold::Read(ExpiredDays {
            underlying: "NFO:NIFTY".to_owned(),
            expiries: all,
        })
    }

    fn listed() -> BrokerTold<ExpiredContracts> {
        BrokerTold::Read(
            serde_json::from_str(
                r#"{"underlying":"NFO:NIFTY","contracts":[
                {"contract":"NFO:NIFTY:2026-11-12:FUT","lot_size":65},
                {"contract":"NFO:NIFTY:2026-11-12:26000:CE","lot_size":65},
                {"contract":"NFO:NIFTY:2026-11-12:26000:PE","lot_size":65},
                {"contract":"NFO:NIFTY:2026-11-12:26050:CE","lot_size":65}]}"#,
            )
            .expect("contracts"),
        )
    }

    #[::core::prelude::v1::test]
    fn an_index_and_a_share_are_named_by_their_market() {
        let on = |text| written_on(&Subject::typed(text).expect("one"));
        assert_eq!(on("NIFTY"), "NFO:NIFTY");
        assert_eq!(on("SENSEX"), "BFO:SENSEX");
        assert_eq!(on("RELIANCE"), "NFO:RELIANCE");
    }

    #[::core::prelude::v1::test]
    fn what_is_missing_is_said_and_why() {
        let named = Named::default();
        let said =
            |told: BrokerTold<ExpiredDays>| text(&view(List::Expired, &named, Some(&told), None));
        assert!(text(&view(List::Expired, &named, None, None)).contains(w::READING));
        assert!(said(BrokerTold::SignIn).contains(w::SIGN_IN));
        assert!(said(BrokerTold::Plan).contains(w::PLAN));
        assert!(said(BrokerTold::Plan).contains(press::AGAIN));
        assert!(!said(BrokerTold::Never).contains("\"again\""));
        let out = serde_json::to_string(&page(None)).expect("page");
        assert!(out.contains(w::NEEDS_ENGINE_DETAIL));
    }

    #[::core::prelude::v1::test]
    fn an_expirys_options_are_found_by_strike() {
        let (named, days, listed) = (Named::default(), days(), listed());
        let mut view = view(List::Expired, &named, Some(&days), Some(&listed));
        let all = text(&view);
        assert!(all.contains("was-NFO:NIFTY:2026-11-12:FUT"));
        assert!(all.contains("was-NFO:NIFTY:2026-11-12:26000:PE"));
        assert!(all.contains("26,050"));
        // The newest days, and the rest when asked for.
        assert!(all.contains("day-2026-11-12") && !all.contains("day-2026-11-01"));
        view.all_days = true;
        assert!(text(&view).contains("day-2026-11-01"));
        view.strike = "26,05";
        let found = text(&view);
        assert!(found.contains("26,050") && !found.contains("\"26,000\""));
        view.strike = "9";
        assert!(text(&view).contains(w::NO_STRIKE));
    }

    #[::core::prelude::v1::test]
    fn a_refusal_is_not_asked_about_again_and_a_failure_is_later() {
        let mut part: Part<u8> = Part::default();
        assert!(part.due(None));
        part.asked = Some(Instant::now());
        for told in [BrokerTold::Plan, BrokerTold::SignIn, BrokerTold::None] {
            part.take(told);
            assert!(!part.due(Some(Duration::ZERO)));
        }
        part.take(BrokerTold::Read(1));
        assert!(part.due(Some(Duration::ZERO)) && !part.due(None));
        // What was read stays when the next ask fails.
        part.take(BrokerTold::Later);
        assert_eq!(part.read(), Some(&1));
    }
}
