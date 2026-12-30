//! The Dates widget: what is coming for the shares held and watched, or for
//! every company. Ex-days with the last day to buy and what the shares held
//! get, results days, and companies going public
//! ([`flinttrade_view::dates`]).
//!
//! It only reads: nothing here places an order or applies for an IPO.
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks
//! ([`page`]).

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    time::{Duration, Instant},
};

use flinttrade_core::ist::IstDateTime;
use flinttrade_desk_core::{
    dates::{Buy, Gets, buy, chosen, gets, mine},
    engine::client::{CompanyRead, PortfolioSnapshot},
    portfolio_view::{self as portfolio, Tab as Shown},
};
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{Look, Page},
};
use flinttrade_view::company::{day, missing_line};
use flinttrade_view::dates::{Calendar, DatedEvent, Ipo, IpoList, Stage};
use flinttrade_view::system::Line;
use flinttrade_view::words::dates as w;
use flinttrade_view::{en_in, theme::LinkColour, words::desk};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::WidgetHandles;
use super::payoff::Following;
use super::share_box::share_on_link;
use crate::{
    covered_call::owned,
    engine::{EngineLink, client::LinkError, now_ist},
    instrument::Instrument,
    page::{Builder, button, column, noted, tab},
    screen_host::{self, Mount, OnShow, ScreenPanel},
    share::{Listed, Share},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Dates";

/// How far ahead the days are read.
const AHEAD: i64 = 60;
/// How long an answer stands before it is read again.
const FRESH: Duration = Duration::from_mins(30);
/// How long until a read that failed is tried again.
const AGAIN: Duration = Duration::from_mins(1);
/// How often the widget looks whether it is time to.
const BEAT: Duration = Duration::from_secs(20);
/// The most rows of one table.
const ROWS: usize = 100;
/// The most IPOs shown that already trade.
const TRADING: usize = 10;

mod press {
    pub const ACTIONS: &str = "actions";
    pub const RESULTS: &str = "results";
    pub const IPOS: &str = "ipos";
    pub const MINE: &str = "mine";
    pub const ALL: &str = "all";
    pub const AGAIN: &str = "again";
    pub const BACK: &str = "back";
    pub const SHARE: &str = "share-";
    pub const IPO: &str = "ipo-";
}

/// What is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    /// Ex-days.
    #[default]
    Actions,
    /// Results days.
    Results,
    /// IPOs.
    Ipos,
}

/// What the widget is set to; saved with the layout.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chosen {
    /// What is shown.
    pub tab: Tab,
    /// Every company's days, not only those of the shares held and watched.
    pub all: bool,
}

/// One read.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Ask {
    /// What is coming for every company.
    Calendar,
    /// The shares held.
    Held,
    /// The IPOs at a stage, by its place in [`Stage::ALL`].
    Ipos(usize),
    /// One IPO.
    Ipo(String),
}

enum Answer {
    Calendar(CompanyRead<Calendar>),
    Held(Box<PortfolioSnapshot>),
    Ipos(usize, CompanyRead<IpoList>),
    Ipo(String, Box<CompanyRead<Ipo>>),
}

/// What has been read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    /// What is coming; `None` while it is read.
    pub calendar: Option<CompanyRead<Calendar>>,
    /// The shares held by their codes, and the account.
    pub held: BTreeMap<String, u64>,
    /// The account's name.
    pub account: Option<String>,
    /// The IPOs, as [`Stage::ALL`] is.
    pub ipos: [Option<CompanyRead<IpoList>>; 4],
    /// The one IPO asked for, by its id.
    pub ipo: HashMap<String, CompanyRead<Ipo>>,
}

/// The dates panel.
pub struct DatesPanel {
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    link: LinkColour,
    chosen: Chosen,
    /// The IPO looked at.
    on: Option<String>,
    known: Known,
    generation: Option<u64>,
    /// When each was asked for, and whether it came.
    asked: HashMap<Ask, (Instant, bool)>,
    reading: HashMap<Ask, Task<()>>,
    on_show: OnShow,
    mount: Option<Mount>,
    focus: FocusHandle,
    _beat: Task<()>,
    _subs: Vec<Subscription>,
}

impl DatesPanel {
    /// A widget restored from `saved`, or a new one on `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let engine = h.practice.read(cx).engine().clone();
        Following::until_closed(h, cx);
        let beat = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                let beaten = this.update(cx, |this, cx| {
                    // A hidden one does not read.
                    if this.on_show.seen() {
                        this.ask(cx);
                        cx.notify();
                    }
                });
                if beaten.is_err() {
                    break;
                }
            }
        });
        let mut panel = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            chosen: saved
                .and_then(|saved| serde_json::from_value(saved.get("chosen")?.clone()).ok())
                .unwrap_or_default(),
            on: None,
            known: Known::default(),
            generation: None,
            asked: HashMap::new(),
            reading: HashMap::new(),
            on_show: OnShow::default(),
            mount: None,
            focus: cx.focus_handle(),
            _beat: beat,
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.watch, |_, _, cx| cx.notify()),
                cx.observe(&engine, |this, _, cx| this.follow_engine(cx)),
            ],
            engine,
        };
        panel.follow_engine(cx);
        panel
    }

    /// A new sign-in forgets what was read, holdings included.
    fn follow_engine(&mut self, cx: &mut Context<'_, Self>) {
        let now = self.engine.read(cx).reader().map(|r| r.generation);
        if now != self.generation {
            self.generation = now;
            self.known = Known::default();
            self.asked.clear();
            self.reading.clear();
        }
        self.ask(cx);
        cx.notify();
    }

    /// What the page shown needs.
    fn needs(&self) -> Vec<Ask> {
        match (self.chosen.tab, &self.on) {
            (Tab::Ipos, Some(id)) => vec![Ask::Ipo(id.clone())],
            (Tab::Ipos, None) => (0..Stage::ALL.len()).map(Ask::Ipos).collect(),
            _ => vec![Ask::Held, Ask::Calendar],
        }
    }

    /// Asks for what is needed and not read lately.
    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        for ask in self.needs() {
            let stands = self.asked.get(&ask).is_some_and(|(at, came)| {
                let lasts = if *came { FRESH } else { AGAIN };
                at.elapsed() < lasts
            });
            let Some(reader) = self.engine.read(cx).reader().filter(|_| !stands) else {
                continue;
            };
            if self.reading.contains_key(&ask) {
                continue;
            }
            let generation = reader.generation;
            let (what, now) = (ask.clone(), now_ist());
            let job = cx
                .background_executor()
                .spawn(async move { read(&reader, what, now) });
            let which = ask.clone();
            let task = cx.spawn(async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |this, cx| {
                    if this.generation != Some(generation) {
                        return;
                    }
                    this.reading.remove(&which);
                    let came = match result {
                        Ok(answer) => this.known.take(answer),
                        Err(error) => {
                            this.known.failed(&which);
                            let engine = this.engine.clone();
                            engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                            false
                        }
                    };
                    this.asked.insert(which, (Instant::now(), came));
                    cx.notify();
                });
            });
            self.reading.insert(ask, task);
        }
    }

    /// Asks for what the page shows again, now.
    fn again(&mut self, cx: &mut Context<'_, Self>) {
        for ask in self.needs() {
            self.asked.remove(&ask);
            self.known.forget(&ask);
        }
        self.ask(cx);
        cx.notify();
    }

    fn choose(&mut self, change: impl FnOnce(&mut Chosen), cx: &mut Context<'_, Self>) {
        change(&mut self.chosen);
        self.on = None;
        self.h.save.update(cx, |_, cx| cx.notify());
        self.ask(cx);
        cx.notify();
    }

    fn look_at(&mut self, on: Option<String>, cx: &mut Context<'_, Self>) {
        self.on = on;
        self.ask(cx);
        cx.notify();
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    /// NSE's shares on any watchlist.
    fn watched(&self, cx: &App) -> Vec<String> {
        let lists = &self.h.watch.read(cx).lists.lists;
        lists
            .iter()
            .flat_map(|list| &list.items)
            .filter_map(|item| match item {
                Instrument::Share(share) if share.exchange == Listed::Nse => {
                    Some(share.symbol.as_str().to_owned())
                }
                _ => None,
            })
            .collect()
    }
}

fn read(reader: &crate::engine::Reader, ask: Ask, now: IstDateTime) -> Result<Answer, LinkError> {
    let (client, session) = (&reader.client, &reader.session);
    Ok(match ask {
        Ask::Calendar => {
            let from = now.date();
            let to = from.saturating_add(time::Duration::days(AHEAD));
            Answer::Calendar(client.price_calendar(session, from, to)?)
        }
        Ask::Held => Answer::Held(Box::new(client.portfolio(session, None, now)?)),
        Ask::Ipos(at) => Answer::Ipos(at, client.price_ipos(session, Stage::ALL[at])?),
        Ask::Ipo(id) => {
            let read = client.price_ipo(session, &id)?;
            Answer::Ipo(id, Box::new(read))
        }
    })
}

impl Known {
    /// Keeps `answer`; whether it says something that lasts.
    fn take(&mut self, answer: Answer) -> bool {
        match answer {
            Answer::Calendar(read) => keep(&mut self.calendar, read),
            Answer::Ipos(at, read) => keep(&mut self.ipos[at], read),
            Answer::Ipo(id, read) => {
                let mut held = self.ipo.remove(&id);
                let came = keep(&mut held, *read);
                self.ipo.extend(held.map(|read| (id, read)));
                came
            }
            Answer::Held(read) => {
                let list = read.held.as_ref().and_then(|held| held.holdings.read());
                let Some(list) = list else {
                    return false;
                };
                self.held = owned(list)
                    .into_iter()
                    .map(|one| (one.on.as_str().to_owned(), one.held))
                    .collect();
                self.account = portfolio::view(Some(&read), None, Shown::Holdings)
                    .accounts
                    .into_iter()
                    .find_map(|(name, shown)| shown.then_some(name));
                true
            }
        }
    }

    /// An answer that never came: the page offers to try again, unless it
    /// still has the one before.
    fn failed(&mut self, ask: &Ask) {
        match ask {
            Ask::Held => {}
            Ask::Calendar => {
                keep(&mut self.calendar, CompanyRead::Later);
            }
            Ask::Ipos(at) => {
                keep(&mut self.ipos[*at], CompanyRead::Later);
            }
            Ask::Ipo(id) => {
                self.ipo.entry(id.clone()).or_insert(CompanyRead::Later);
            }
        }
    }

    fn forget(&mut self, ask: &Ask) {
        match ask {
            Ask::Held => {}
            Ask::Calendar => self.calendar = None,
            Ask::Ipos(at) => self.ipos[*at] = None,
            Ask::Ipo(id) => {
                self.ipo.remove(id);
            }
        }
    }
}

/// Puts `read` in `held`, unless it only says "not now" and `held` has an
/// answer. Whether it says something that lasts.
fn keep<T>(held: &mut Option<CompanyRead<T>>, read: CompanyRead<T>) -> bool {
    let came = !matches!(read, CompanyRead::Later | CompanyRead::SignIn);
    if !matches!(read, CompanyRead::Later) || !matches!(held, Some(CompanyRead::Read(_))) {
        *held = Some(read);
    }
    came
}

/// The widget's page at `now`; `known` is `None` when the desk is not signed
/// in to the engine. `mine` has the shares held and watched, and `on` the
/// IPO looked at.
#[must_use]
pub fn page(
    known: Option<&Known>,
    chosen: &Chosen,
    mine: &BTreeSet<String>,
    on: Option<&str>,
    now: IstDateTime,
) -> Page {
    let mut b = Builder::widget();
    let Some(known) = known else {
        b.empty("nothing", w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL);
        return b.finish();
    };
    b.place(format!("{:?} {on:?}", chosen.tab));
    b.controls(
        "tabs",
        vec![
            tab(press::ACTIONS, w::TAB_ACTIONS, chosen.tab == Tab::Actions),
            tab(press::RESULTS, w::TAB_RESULTS, chosen.tab == Tab::Results),
            tab(press::IPOS, w::TAB_IPOS, chosen.tab == Tab::Ipos),
        ],
    );
    match (chosen.tab, on) {
        (Tab::Ipos, Some(id)) => {
            b.controls(
                "back",
                vec![button(press::BACK, w::BACK, Look::Outline, false)],
            );
            let wait = (w::READING_IPOS, "");
            if let Some(ipo) = answered(&mut b, known.ipo.get(id), wait) {
                one_ipo(&mut b, ipo);
            }
        }
        (Tab::Ipos, None) => ipos(&mut b, known),
        (shown, _) => {
            b.controls(
                "whose",
                vec![
                    tab(press::MINE, w::MINE, !chosen.all),
                    tab(press::ALL, w::ALL, chosen.all),
                ],
            );
            let wait = (w::READING, w::READING_DETAIL);
            if let Some(calendar) = answered(&mut b, known.calendar.as_ref(), wait) {
                let only = (!chosen.all).then_some(mine);
                coming(&mut b, known, calendar, only, shown == Tab::Results, now);
            }
        }
    }
    b.finish()
}

/// The answer, or the words for why it is not there.
fn answered<'a, T>(
    b: &mut Builder,
    told: Option<&'a CompanyRead<T>>,
    wait: (&str, &str),
) -> Option<&'a T> {
    let (heading, detail) = match told {
        Some(CompanyRead::Read(read)) => return Some(read),
        None => wait,
        Some(CompanyRead::SignIn) => (w::SIGN_IN, w::SIGN_IN_DETAIL),
        Some(CompanyRead::Later) => (w::LATER, w::LATER_DETAIL),
        Some(CompanyRead::None | CompanyRead::Never) => (w::NEVER, w::NEVER_DETAIL),
    };
    b.empty("why", heading, detail);
    if matches!(told, Some(CompanyRead::Later | CompanyRead::SignIn)) {
        b.controls(
            "retry",
            vec![button(press::AGAIN, w::AGAIN, Look::Outline, false)],
        );
    }
    None
}

/// A share's code, which shows it on the link colour, over what happens.
fn share(row: &DatedEvent, what: String) -> Cell {
    let mut cell = noted(row.symbol.as_str(), Some(what), Tone::Plain);
    if Share::new(Listed::Nse, &row.symbol).is_some() {
        cell.press = Some(format!("{}{}", press::SHARE, row.symbol));
    }
    cell
}

fn coming(
    b: &mut Builder,
    known: &Known,
    calendar: &Calendar,
    mine: Option<&BTreeSet<String>>,
    results: bool,
    now: IstDateTime,
) {
    let found = chosen(calendar, results, mine);
    if found.is_empty() {
        let (heading, detail) = if mine.is_some() {
            (w::NONE_MINE, w::NONE_MINE_DETAIL)
        } else {
            (w::NONE_ALL, w::NONE_ALL_DETAIL)
        };
        b.empty("none", heading, detail);
    } else {
        let shown = found.iter().take(ROWS);
        let table = if results {
            Table {
                columns: vec![column(w::SHARE, 150.0, true), column(w::DAY, 110.0, false)],
                rows: shown
                    .map(|row| {
                        let day = row
                            .event
                            .on()
                            .map_or_else(|| desk::NO_VALUE.to_owned(), en_in::date);
                        vec![share(row, row.event.title()), Cell::plain(day)]
                    })
                    .collect(),
            }
        } else {
            let gives = found.iter().any(|row| known.held.contains_key(&row.symbol));
            let mut columns = vec![
                column(w::SHARE, 140.0, true),
                column(w::BUY_BY, 96.0, false),
            ];
            if gives {
                columns.push(column(w::YOU_GET, 84.0, false));
            }
            Table {
                columns,
                rows: shown
                    .map(|row| {
                        let mut cells = vec![share(row, what(row)), until(row, now)];
                        if gives {
                            cells.push(given(row, known.held.get(&row.symbol).copied()));
                        }
                        cells
                    })
                    .collect(),
            }
        };
        b.table("coming", table);
        if let Some(more) = found.len().checked_sub(ROWS).filter(|more| *more > 0) {
            b.quiet("more", w::more(more));
        }
        b.quiet(
            "note",
            if results {
                w::RESULTS_NOTE
            } else {
                w::ACTIONS_NOTE
            },
        );
        if !results && let Some(account) = &known.account {
            b.quiet("account", w::held_at(account));
        }
    }
    // NSE writes today's file in the evening.
    let today = now.date();
    let mut missing = calendar.missing.clone();
    missing.retain(|name| day(name) != Some(today));
    if let Some(line) = missing_line(&missing) {
        b.warning("missing", line);
    }
}

/// `Dividend, ₹8.50 a share`, without the record day.
pub(super) fn what(row: &DatedEvent) -> String {
    if let Some(change) = &row.event.shares {
        return w::turns(&row.event.title(), change.before, change.after);
    }
    let mut event = row.event.clone();
    event.record_day = None;
    let detail = event.detail();
    if detail.is_empty() {
        event.title()
    } else {
        format!(
            "{}{}{detail}",
            event.title(),
            flinttrade_view::words::company::JOIN
        )
    }
}

/// Until when to buy.
fn until(row: &DatedEvent, now: IstDateTime) -> Cell {
    let ex = row.event.on();
    let (text, tone) = match buy(row, now) {
        Buy::By(day) => (en_in::day_month(day), Tone::Plain),
        Buy::Today => (w::TODAY.to_owned(), Tone::Warn),
        Buy::Late => (w::TOO_LATE.to_owned(), Tone::Muted),
        Buy::Before => (
            ex.map_or_else(|| desk::NO_VALUE.to_owned(), w::before),
            Tone::Plain,
        ),
    };
    noted(text, ex.map(w::ex_day), tone)
}

/// What the shares held get.
fn given(row: &DatedEvent, held: Option<u64>) -> Cell {
    match held.and_then(|held| gets(&row.event, held)) {
        Some(Gets::Cash(amount)) => noted(
            en_in::rupees(amount, 0),
            Some(w::BEFORE_TAX.to_owned()),
            Tone::Plain,
        ),
        Some(Gets::Shares(after)) => noted(
            en_in::number(after, 0),
            Some(w::IN_ALL.to_owned()),
            Tone::Plain,
        ),
        None => Cell::toned(desk::NO_VALUE, Tone::Muted),
    }
}

/// A company's name for a narrow column.
fn short(name: &str) -> String {
    let name = name.trim();
    name.strip_suffix(" Limited")
        .map_or_else(|| name.to_owned(), |name| format!("{name} Ltd"))
}

fn board(ipo: &Ipo) -> Option<&'static str> {
    match ipo.board.as_deref()? {
        "main" => Some(w::MAIN),
        "sme" => Some(w::SME),
        _ => None,
    }
}

/// `28 Dec to 30 Dec`.
fn bids(ipo: &Ipo) -> Option<String> {
    let of = |text: &Option<String>| text.as_deref().and_then(day).map(en_in::day_month);
    match (of(&ipo.opens), of(&ipo.closes)) {
        (Some(from), Some(to)) => Some(w::bid_days(&from, &to)),
        (one, other) => one.or(other),
    }
}

fn ipos(b: &mut Builder, known: &Known) {
    // Each stage is asked for apart; without an account none is there.
    let [open, ..] = &known.ipos;
    if answered(b, open.as_ref(), (w::READING_IPOS, "")).is_none() {
        return;
    }
    for ((stage, told), heading) in
        Stage::ALL
            .into_iter()
            .zip(&known.ipos)
            .zip([w::OPEN, w::UPCOMING, w::CLOSED, w::LISTED])
    {
        let id = stage.code();
        b.heading(id, heading, None);
        let list = match told {
            Some(CompanyRead::Read(list)) => list,
            None => {
                b.quiet(&format!("{id}-wait"), w::READING_IPOS);
                continue;
            }
            Some(_) => {
                b.quiet(&format!("{id}-later"), w::LATER);
                continue;
            }
        };
        if list.ipos.is_empty() {
            b.quiet(&format!("{id}-none"), w::NO_IPOS);
            continue;
        }
        let most = if stage == Stage::Listed {
            TRADING
        } else {
            ROWS
        };
        let rows = list.ipos.iter().take(most).map(|ipo| {
            let mut name = noted(
                short(&ipo.name),
                board(ipo).map(ToOwned::to_owned),
                Tone::Plain,
            );
            name.press = Some(format!("{}{}", press::IPO, ipo.id));
            let price = w::band(ipo.lowest, ipo.highest);
            vec![
                name,
                noted(
                    price.unwrap_or_else(|| w::NOT_TOLD.to_owned()),
                    bids(ipo),
                    Tone::Plain,
                ),
            ]
        });
        let table = Table {
            columns: vec![
                column(w::COMPANY, 170.0, true),
                column(w::PRICE_AND_BIDS, 130.0, false),
            ],
            rows: rows.collect(),
        };
        b.table(&format!("{id}-list"), table);
    }
    b.quiet("note", w::IPO_NOTE);
}

fn one_ipo(b: &mut Builder, ipo: &Ipo) {
    b.heading("who", ipo.name.trim(), ipo.symbol.clone());
    if let Some(industry) = &ipo.industry {
        b.quiet("industry", industry);
    }
    let on = |text: &Option<String>| text.as_deref().and_then(day).map(en_in::date);
    let mut lines = Vec::new();
    let mut line = |label: &'static str, value: Option<String>| {
        if let Some(value) = value {
            lines.push(Line {
                label,
                value,
                detail: None,
                tone: Default::default(),
            });
        }
    };
    let price = w::band(ipo.lowest, ipo.highest).unwrap_or_else(|| w::NOT_TOLD.to_owned());
    line(w::PRICE, Some(price));
    line(w::BIDS, bids(ipo));
    let count = |count: u64| en_in::number(count.into(), 0);
    line(w::LOT, ipo.lot.map(|lot| w::shares(&count(lot))));
    line(
        w::LEAST,
        ipo.least
            .map(|least| w::least(&count(least), ipo.least_cost())),
    );
    line(w::ASKED, ipo.times_asked.map(w::times));
    line(w::ALLOTTED, on(&ipo.allotted));
    line(w::REFUNDS, on(&ipo.refunds));
    line(w::LISTS, on(&ipo.lists));
    line(
        w::LISTING_PRICE,
        ipo.listing_price.map(|price| en_in::rupees(price, 2)),
    );
    line(w::EXCHANGES, ipo.exchanges.as_deref().map(w::exchanges));
    line(w::BOARD, board(ipo).map(ToOwned::to_owned));
    line(w::SIZE, ipo.crore.map(w::crore));
    b.line_list("lines", &lines);
    if let Some(registrar) = &ipo.registrar {
        b.quiet("registrar", w::registrar(registrar));
    }
    b.quiet("note", w::IPO_NOTE);
}

impl ScreenPanel for DatesPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        let signed_in = self.engine.read(cx).reader().is_some();
        let mine = mine(&self.known.held, self.watched(cx));
        Screen::Page(Box::new(page(
            signed_in.then_some(&self.known),
            &self.chosen,
            &mine,
            self.on.as_deref(),
            now_ist(),
        )))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        let Action::Press { id } = action else {
            return;
        };
        match id.as_str() {
            press::ACTIONS => self.choose(|c| c.tab = Tab::Actions, cx),
            press::RESULTS => self.choose(|c| c.tab = Tab::Results, cx),
            press::IPOS => self.choose(|c| c.tab = Tab::Ipos, cx),
            press::MINE => self.choose(|c| c.all = false, cx),
            press::ALL => self.choose(|c| c.all = true, cx),
            press::AGAIN => self.again(cx),
            press::BACK => self.look_at(None, cx),
            _ => {
                if let Some(code) = id.strip_prefix(press::SHARE) {
                    if let Some(share) = Share::new(Listed::Nse, code) {
                        share_on_link(&self.h, self.link, share, cx);
                    }
                } else if let Some(ipo) = id.strip_prefix(press::IPO) {
                    self.look_at(Some(ipo.to_owned()), cx);
                }
            }
        }
    }
}

impl EventEmitter<PanelEvent> for DatesPanel {}
impl Focusable for DatesPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for DatesPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let saved = serde_json::json!({ "chosen": self.chosen });
        state.info = PanelInfo::panel(super::with_link(saved, self.link));
        state
    }
}
impl Panel for DatesPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_DATES, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_DATES.into())
    }
    fn dropdown_menu(
        &mut self,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> PopupMenu {
        let this = cx.entity().downgrade();
        super::link_menu(menu, self.link, move |link, cx| {
            let _ = this.update(cx, |p, cx| p.set_link(link, cx));
        })
    }
}

impl Render for DatesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.on_show.drawn();
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_DATES,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_core::Decimal;
    use flinttrade_screens::tracking::page::Part as Block;
    use flinttrade_view::company::CompanyEvent;
    use time::macros::{date, time};

    use super::*;

    fn now() -> IstDateTime {
        IstDateTime::new(date!(2026 - 12 - 30), time!(10:00))
    }

    fn dividend(symbol: &str) -> DatedEvent {
        DatedEvent {
            symbol: symbol.into(),
            buy_by: Some("2026-12-30".into()),
            event: CompanyEvent {
                kind: "action".into(),
                day: Some("2026-12-31".into()),
                record_day: Some("2026-12-31".into()),
                does: vec!["dividend".into()],
                pays: Some(Decimal::new(85, 1)),
                ..CompanyEvent::default()
            },
        }
    }

    fn known() -> Known {
        Known {
            calendar: Some(CompanyRead::Read(Calendar {
                events: vec![dividend("IOC"), dividend("BEL")],
                missing: vec!["2026-12-30".into()],
            })),
            held: BTreeMap::from([("BEL".to_owned(), 200)]),
            account: Some("Upstox ••••01".into()),
            ..Known::default()
        }
    }

    fn rows(page: &Page, id: &str) -> Vec<Vec<Cell>> {
        page.blocks
            .iter()
            .find(|block| block.id == id)
            .map(|block| match &block.part {
                Block::Table { table } => table.rows.clone(),
                other => panic!("{other:?}"),
            })
            .unwrap_or_default()
    }

    #[::core::prelude::v1::test]
    fn an_ex_day_says_until_when_to_buy_and_what_the_shares_held_get() {
        let known = known();
        let mine = mine(&known.held, []);
        let page = |all| {
            let chosen = Chosen {
                all,
                ..Chosen::default()
            };
            page(Some(&known), &chosen, &mine, None, now())
        };
        let own = rows(&page(false), "coming");
        assert_eq!(own.len(), 1);
        // Today's file comes in the evening: not worth a warning before.
        assert!(!page(false).blocks.iter().any(|block| block.id == "missing"));
        assert_eq!(own[0][0].text, "BEL");
        assert_eq!(own[0][0].note.as_deref(), Some("Dividend, ₹8.50 a share"));
        assert_eq!(own[0][1].text, w::TODAY);
        assert_eq!(own[0][1].note.as_deref(), Some("ex-day 31 Dec"));
        assert_eq!(own[0][2].text, "₹1,700");
        let all = rows(&page(true), "coming");
        assert_eq!(all.len(), 2);
        // IOC is not held.
        assert_eq!(all[0][2].text, desk::NO_VALUE);
    }

    #[::core::prelude::v1::test]
    fn ipos_need_an_account_and_say_when_no_price_is_told() {
        let mut known = known();
        let chosen = Chosen {
            tab: Tab::Ipos,
            all: false,
        };
        let none = BTreeSet::new();
        let ids = |page: &Page| -> Vec<String> {
            page.blocks.iter().map(|block| block.id.clone()).collect()
        };
        known.ipos[0] = Some(CompanyRead::SignIn);
        let shown = page(Some(&known), &chosen, &none, None, now());
        assert!(ids(&shown).contains(&"retry".to_owned()));
        let ipo = Ipo {
            id: "a-ipo".into(),
            name: "A Limited".into(),
            ..Ipo::default()
        };
        known.ipos[0] = Some(CompanyRead::Read(IpoList {
            ipos: vec![ipo.clone()],
            more: false,
        }));
        let shown = page(Some(&known), &chosen, &none, None, now());
        let open = rows(&shown, "open-list");
        assert_eq!(open[0][0].press.as_deref(), Some("ipo-a-ipo"));
        assert_eq!(open[0][0].text, "A Ltd");
        assert_eq!(open[0][1].text, w::NOT_TOLD);
        // The other stages are still on their way.
        assert!(ids(&shown).contains(&"upcoming-wait".to_owned()));
        known.ipo.insert("a-ipo".into(), CompanyRead::Read(ipo));
        let shown = page(Some(&known), &chosen, &none, Some("a-ipo"), now());
        assert_eq!(rows(&shown, "lines").len(), 1);
    }

    #[::core::prelude::v1::test]
    fn a_read_that_fails_keeps_what_was_read_before() {
        let mut known = known();
        known.failed(&Ask::Calendar);
        assert!(matches!(known.calendar, Some(CompanyRead::Read(_))));
        known.failed(&Ask::Ipos(1));
        assert_eq!(known.ipos[1], Some(CompanyRead::Later));
    }
}
