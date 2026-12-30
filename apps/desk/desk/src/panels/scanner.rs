//! The Scanner widget: NSE's shares ranked by their live prices (movers,
//! gaps, unusual volume, turnover, and near the day's or the year's high or
//! low), narrowed to shares with futures and options, a price range or a
//! least turnover. A click on a share shows it on this widget's colour.
//!
//! The engine ranks. It reads the prices at most every 15 seconds, so the
//! widget asks no more often, only while it is on screen, and rarely while
//! the market is closed. What the list leaves out and what could not be read
//! stand under it. Nothing here places an order.
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks ([`page`])
//! worked out from what was read ([`flinttrade_view::scanner`]).

use std::time::{Duration, Instant};

use flinttrade_core::{Decimal, ist::IstDateTime};
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Column, Table},
    page::{Control, Field, Look, NotedField, Page},
};
use flinttrade_view::scanner::{
    Filters, Kind, ROWS, ROWS_MOST, ScanAsk, ScanList, ScanRow, Unread, Way,
};
use flinttrade_view::words::scanner as w;
use flinttrade_view::{en_in, theme::LinkColour, words::desk};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::{Date, Time, Weekday};

use super::WidgetHandles;
use crate::{
    engine::{EngineLink, client::ScanRead, now_ist},
    instrument::Instrument,
    page::{Builder, button, column, note, noted, tab},
    screen_host::{self, Mount, OnShow, ScreenPanel},
    share::{Listed, Share},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Scanner";

/// How often the widget looks whether it is time to ask.
const BEAT: Duration = Duration::from_secs(5);
/// How long a list stands while the market is open, and while it is closed.
const OPEN: Duration = Duration::from_secs(15);
const CLOSED: Duration = Duration::from_mins(5);

mod press {
    pub const KIND: &str = "kind-";
    pub const UP: &str = "way-up";
    pub const DOWN: &str = "way-down";
    pub const DERIVATIVES: &str = "derivatives";
    pub const FILTER: &str = "filter";
    pub const LOWEST: &str = "lowest";
    pub const HIGHEST: &str = "highest";
    pub const CRORE: &str = "crore";
    pub const APPLY: &str = "apply";
    pub const CLEAR: &str = "clear";
    pub const MORE: &str = "more";
    pub const SHARE: &str = "share-";
}

/// What the widget is set to; saved with the layout.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chosen {
    /// The list.
    pub kind: Kind,
    /// Which end of it.
    pub way: Way,
    /// Only shares with futures and options.
    pub derivatives: bool,
    /// The filters in use.
    pub filters: Filters,
}

/// The filters' boxes while they are open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Boxes {
    /// What is typed.
    pub typed: Filters,
    /// The box that did not read when they were applied.
    pub wrong: Option<Unread>,
    /// Moves when the boxes take new text.
    pub reset: u64,
}

/// What the widget has to show.
#[derive(Clone, Debug, PartialEq)]
pub enum Sight {
    /// The desk is not signed in to the engine.
    NoEngine,
    /// The first answer for this list is on its way.
    Reading,
    /// There is none, and why.
    Not(ScanRead),
    /// The list, and whether a newer one could not be read.
    List(Box<ScanList>, bool),
}

/// The scanner panel.
pub struct ScannerPanel {
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    link: LinkColour,
    chosen: Chosen,
    boxes: Option<Boxes>,
    /// Moves with every fresh set of boxes.
    resets: u64,
    rows: usize,
    /// The last list for what is asked now, and the last answer when it was
    /// no list.
    list: Option<ScanList>,
    refused: Option<ScanRead>,
    /// The engine session all this was read in.
    generation: Option<u64>,
    /// When it was last asked for; `None` once something new is wanted.
    asked: Option<Instant>,
    /// It was drawn since the last beat.
    on_show: OnShow,
    reading: Option<Task<()>>,
    mount: Option<Mount>,
    focus: FocusHandle,
    _beat: Task<()>,
    _subs: Vec<Subscription>,
}

/// How long an answer stands at `now` before it is asked for again.
fn stands(refused: Option<&ScanRead>, now: IstDateTime) -> Duration {
    if matches!(refused, Some(ScanRead::Preparing)) {
        return BEAT;
    }
    let hm = |h, m| Time::from_hms(h, m, 0).unwrap_or(Time::MIDNIGHT);
    let day = !matches!(now.date().weekday(), Weekday::Saturday | Weekday::Sunday);
    if refused.is_some() || day && (hm(9, 0)..hm(15, 45)).contains(&now.time()) {
        OPEN
    } else {
        CLOSED
    }
}

/// The ask for what is chosen; filters that do not read narrow nothing.
fn ask_of(chosen: &Chosen, rows: usize) -> ScanAsk {
    ScanAsk {
        list: chosen.kind.ranking(chosen.way),
        derivatives: chosen.derivatives,
        limits: chosen.filters.read().unwrap_or_default(),
        rows,
    }
}

impl ScannerPanel {
    /// A scanner restored from `saved`, or a new one on `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let engine = h.practice.read(cx).engine().clone();
        let beat = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                let beaten = this.update(cx, |this, cx| {
                    // A hidden one does not read.
                    if this.on_show.seen() {
                        this.ask(cx);
                    }
                    cx.notify();
                });
                if beaten.is_err() {
                    break;
                }
            }
        });
        let chosen = saved
            .and_then(|saved| serde_json::from_value(saved.get("chosen")?.clone()).ok())
            .unwrap_or_default();
        Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            chosen,
            boxes: None,
            resets: 0,
            rows: ROWS,
            list: None,
            refused: None,
            generation: None,
            asked: None,
            on_show: OnShow::default(),
            reading: None,
            mount: None,
            focus: cx.focus_handle(),
            _beat: beat,
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&engine, |this, _, cx| {
                    this.follow(cx);
                    cx.notify();
                }),
            ],
            engine,
        }
    }

    /// Forgets what another session of the engine told.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        let now = self.engine.read(cx).reader().map(|r| r.generation);
        if now != self.generation {
            self.generation = now;
            self.forget();
        }
    }

    /// What is wanted changed: nothing read before answers it, and an
    /// answer on its way is no longer waited for.
    fn forget(&mut self) {
        self.list = None;
        self.refused = None;
        self.asked = None;
        self.reading = None;
    }

    /// Asks when it is time to.
    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        self.follow(cx);
        let stands = stands(self.refused.as_ref(), now_ist());
        if self.reading.is_some() || self.asked.is_some_and(|at| at.elapsed() < stands) {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        self.asked = Some(Instant::now());
        let ask = ask_of(&self.chosen, self.rows);
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.price_scan(&reader.session, &ask) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                match result {
                    Ok(read) => this.take(read),
                    Err(error) => {
                        this.take(ScanRead::Later);
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn take(&mut self, read: ScanRead) {
        match read {
            ScanRead::Read(list) => {
                self.list = Some(list);
                self.refused = None;
            }
            // Signed out or not allowed: an old list would look live.
            ScanRead::SignIn | ScanRead::Never => {
                self.list = None;
                self.refused = Some(read);
            }
            ScanRead::Later | ScanRead::Preparing => self.refused = Some(read),
        }
    }

    /// Changes what is wanted, keeps it with the layout and asks at once.
    fn choose(&mut self, change: impl FnOnce(&mut Chosen), cx: &mut Context<'_, Self>) {
        let mut chosen = self.chosen.clone();
        change(&mut chosen);
        if chosen == self.chosen {
            return;
        }
        self.chosen = chosen;
        self.rows = ROWS;
        self.forget();
        self.h.save.update(cx, |_, cx| cx.notify());
        self.ask(cx);
    }

    /// Opens or closes the filters' boxes.
    fn open_filters(&mut self) {
        self.boxes = match self.boxes {
            Some(_) => None,
            None => {
                self.resets += 1;
                Some(Boxes {
                    typed: self.chosen.filters.clone(),
                    wrong: None,
                    reset: self.resets,
                })
            }
        };
    }

    fn typed(&mut self, id: &str, text: String) {
        let Some(boxes) = &mut self.boxes else {
            return;
        };
        boxes.wrong = None;
        match id {
            press::LOWEST => boxes.typed.lowest = text,
            press::HIGHEST => boxes.typed.highest = text,
            press::CRORE => boxes.typed.crore = text,
            _ => {}
        }
    }

    fn apply(&mut self, cx: &mut Context<'_, Self>) {
        let Some(boxes) = &mut self.boxes else {
            return;
        };
        match boxes.typed.read() {
            Err(wrong) => boxes.wrong = Some(wrong),
            Ok(_) => {
                let filters = boxes.typed.clone();
                self.boxes = None;
                self.choose(|chosen| chosen.filters = filters, cx);
            }
        }
    }

    fn pressed(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        if let Some(code) = id.strip_prefix(press::KIND) {
            if let Some(kind) = Kind::ALL.into_iter().find(|k| kind_id(*k) == code) {
                self.choose(|chosen| chosen.kind = kind, cx);
            }
            return;
        }
        if let Some(symbol) = id.strip_prefix(press::SHARE) {
            if let Some(share) = Share::new(Listed::Nse, symbol) {
                let link = self.link;
                self.h
                    .links
                    .update(cx, |l, cx| l.set(link, Instrument::Share(share), cx));
            }
            return;
        }
        match id {
            press::UP => self.choose(|chosen| chosen.way = Way::Up, cx),
            press::DOWN => self.choose(|chosen| chosen.way = Way::Down, cx),
            press::FILTER => self.open_filters(),
            press::APPLY => self.apply(cx),
            press::CLEAR => {
                self.boxes = None;
                self.choose(|chosen| chosen.filters = Filters::default(), cx);
            }
            press::MORE => {
                // The list shown stays until the longer one is there.
                self.rows = ROWS_MOST;
                self.asked = None;
                self.reading = None;
                self.ask(cx);
            }
            _ => {}
        }
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    fn sight(&self, cx: &App) -> Sight {
        if self.engine.read(cx).reader().is_none() {
            return Sight::NoEngine;
        }
        match (&self.list, &self.refused) {
            (Some(list), refused) => Sight::List(Box::new(list.clone()), refused.is_some()),
            (None, Some(refused)) => Sight::Not(refused.clone()),
            (None, None) => Sight::Reading,
        }
    }
}

/// A kind's part of its tab's id.
const fn kind_id(kind: Kind) -> &'static str {
    kind.ranking(Way::Up).code()
}

fn figure(title: &str, width: f32) -> Column {
    let mut c = column(title, width, false);
    c.end = true;
    c.numbers = true;
    c
}

fn sign(value: Option<Decimal>) -> Tone {
    match value {
        Some(v) if v > Decimal::ZERO => Tone::Up,
        Some(v) if v < Decimal::ZERO => Tone::Down,
        Some(_) => Tone::Plain,
        None => Tone::Muted,
    }
}

/// The widget's page on `today`.
#[must_use]
pub fn page(
    sight: &Sight,
    chosen: &Chosen,
    boxes: Option<&Boxes>,
    rows: usize,
    today: Date,
) -> Page {
    let mut b = Builder::widget();
    if *sight == Sight::NoEngine {
        b.empty("nothing", w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL);
        return b.finish();
    }
    b.place(format!("{:?} {:?}", chosen.kind, chosen.way));
    head(&mut b, chosen, boxes);
    match sight {
        Sight::NoEngine => {}
        Sight::Reading => {
            b.empty("why", w::READING, w::READING_DETAIL);
        }
        Sight::Not(refused) => {
            let (heading, detail) = match refused {
                ScanRead::Preparing => (w::PREPARING, w::PREPARING_DETAIL),
                ScanRead::SignIn => (w::SIGN_IN, w::SIGN_IN_DETAIL),
                ScanRead::Never => (w::NEVER, w::NEVER_DETAIL),
                ScanRead::Later | ScanRead::Read(_) => (w::LATER, w::LATER_DETAIL),
            };
            b.empty("why", heading, detail);
        }
        Sight::List(list, stale) => ranked(&mut b, list, *stale, chosen, rows, today),
    }
    b.finish()
}

/// Which list, and what narrows it.
fn head(b: &mut Builder, chosen: &Chosen, boxes: Option<&Boxes>) {
    b.controls(
        "kinds",
        Kind::ALL
            .into_iter()
            .map(|kind| {
                tab(
                    &format!("{}{}", press::KIND, kind_id(kind)),
                    kind.name(),
                    kind == chosen.kind,
                )
            })
            .collect(),
    );
    let mut row = Vec::new();
    if let Some((up, down)) = chosen.kind.ways() {
        row.push(tab(press::UP, up, chosen.way == Way::Up));
        row.push(tab(press::DOWN, down, chosen.way == Way::Down));
    }
    row.push(Control::Switch {
        id: press::DERIVATIVES.to_owned(),
        label: w::DERIVATIVES.to_owned(),
        on: chosen.derivatives,
    });
    row.push(button(press::FILTER, w::FILTER, Look::Ghost, false));
    b.controls("narrow", row);
    let limits = chosen.filters.read().unwrap_or_default();
    let Some(boxes) = boxes else {
        if let Some(filters) = limits.worded() {
            b.controls(
                "only",
                vec![
                    note(w::only(&filters), Tone::Muted),
                    button(press::CLEAR, w::CLEAR, Look::Ghost, false),
                ],
            );
        }
        return;
    };
    let typed = |id: &str, label: &str, value: &str, error: Option<&str>| NotedField {
        id: id.to_owned(),
        field: Field {
            label: Some(label.to_owned()),
            value: Some(value.to_owned()),
            reset: boxes.reset,
            numeric: true,
            error: error.map(str::to_owned),
            submit: Some(press::APPLY.to_owned()),
            ..Field::default()
        },
        note: None,
    };
    let wrong = |at| (boxes.wrong == Some(at)).then_some(w::BAD_NUMBER);
    b.pair(
        "boxes",
        vec![
            typed(
                press::LOWEST,
                w::LOWEST,
                &boxes.typed.lowest,
                wrong(Unread::Lowest),
            ),
            typed(
                press::HIGHEST,
                w::HIGHEST,
                &boxes.typed.highest,
                wrong(Unread::Highest)
                    .or((boxes.wrong == Some(Unread::Crossed)).then_some(w::BAD_RANGE)),
            ),
            typed(
                press::CRORE,
                w::LEAST,
                &boxes.typed.crore,
                wrong(Unread::Crore),
            ),
        ],
    )
    .controls(
        "boxes-go",
        vec![
            button(press::APPLY, w::APPLY, Look::Primary, false),
            button(press::CLEAR, w::CLEAR, Look::Ghost, false),
        ],
    );
}

fn ranked(
    b: &mut Builder,
    list: &ScanList,
    stale: bool,
    chosen: &Chosen,
    asked: usize,
    today: Date,
) {
    if stale {
        b.warning("stale", w::STALE);
    }
    b.quiet("when", list.when(today));
    let warnings = list.warnings();
    for (n, warning) in warnings.iter().enumerate() {
        b.warning(&format!("missing-{n}"), *warning);
    }
    let cannot = warnings.iter().any(|&why| why != w::NO_ACTIONS);
    if !list.rows.is_empty() {
        b.table("list", table(list, chosen));
        if list.rows.len() >= asked && asked < ROWS_MOST {
            b.controls(
                "more-row",
                vec![button(press::MORE, w::MORE, Look::Outline, false)],
            );
        }
    } else if !cannot {
        let filtered = list.left_out.filtered > 0;
        b.empty(
            "none",
            w::NOTHING,
            if filtered {
                w::NOTHING_FILTERED_DETAIL
            } else {
                w::NOTHING_DETAIL
            },
        );
    }
    if let Some(left_out) = list.left_out() {
        b.quiet("left-out", left_out);
    }
    if chosen.kind == Kind::Volume {
        b.quiet("volume-note", w::VOLUME_NOTE);
    }
    b.quiet("note", w::NOTE);
}

fn table(list: &ScanList, chosen: &Chosen) -> Table {
    let ordered = chosen.kind.figure(chosen.way);
    let mut columns = vec![
        column(w::SHARE, 108.0, true),
        figure(w::PRICE, 92.0),
        figure(w::CHANGE, 76.0),
    ];
    if let Some(title) = ordered {
        columns.push(figure(title, 86.0));
    }
    // Turnover says how much was traded already.
    let volume = chosen.kind != Kind::Turnover;
    if volume {
        columns.push(figure(w::TRADED, 82.0));
    }
    let not_given = || Cell::toned(w::NOT_GIVEN, Tone::Muted);
    let row = |r: &ScanRow| {
        let mut name = Cell::press(&r.symbol, format!("{}{}", press::SHARE, r.symbol));
        name.note = Some(r.company.trim().to_owned());
        let mut cells = vec![
            name,
            noted(
                en_in::number(r.last, 2),
                r.at_limit().map(str::to_owned),
                Tone::Plain,
            ),
            r.change_percent.map_or_else(not_given, |change| {
                Cell::toned(format!("{}%", en_in::signed(change, 2)), sign(Some(change)))
            }),
        ];
        if ordered.is_some() {
            let tone = if chosen.kind == Kind::Gaps {
                sign(Some(r.figure))
            } else {
                Tone::Plain
            };
            cells.push(Cell::toned(chosen.kind.worded(r.figure), tone));
        }
        if volume {
            cells.push(r.volume.map_or_else(not_given, |shares| {
                Cell::plain(en_in::lakh_crore(
                    shares.into(),
                    if shares < 100_000 { 0 } else { 1 },
                ))
            }));
        }
        cells
    };
    Table {
        rows: list.rows.iter().map(row).collect(),
        columns,
    }
}

impl ScreenPanel for ScannerPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(page(
            &self.sight(cx),
            &self.chosen,
            self.boxes.as_ref(),
            self.rows,
            now_ist().date(),
        )))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Press { id } => self.pressed(&id, cx),
            Action::Check { id, on } if id == press::DERIVATIVES => {
                self.choose(|chosen| chosen.derivatives = on, cx);
            }
            Action::Field { id, text } => self.typed(&id, text),
            _ => return,
        }
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for ScannerPanel {}
impl Focusable for ScannerPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for ScannerPanel {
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
impl Panel for ScannerPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_SCANNER, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_SCANNER.into())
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

impl Render for ScannerPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        // The first time it shows, and when it comes back after a while.
        self.on_show.drawn();
        self.ask(cx);
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_SCANNER,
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
    use flinttrade_screens::tracking::page::Part as Block;
    use time::Month;

    fn at(day: u8, hour: u8, minute: u8) -> IstDateTime {
        // 30 Dec 2026 is a Wednesday.
        let text = format!("2026-12-{day:02}T{hour:02}:{minute:02}:00+05:30");
        serde_json::from_value(Value::String(text)).expect("moment")
    }

    fn today() -> Date {
        Date::from_calendar_date(2026, Month::December, 30).expect("day")
    }

    fn list(rows: usize, missing: &str) -> ScanList {
        let row = serde_json::json!({
            "exchange": "NSE", "symbol": "M&M", "company": "Dune Mills ", "instrument": "NSE:X",
            "figure": "12345678", "last": "1234.5", "change_percent": null,
            "volume": 99000, "lower_limit": "1000", "upper_limit": "1234.5"
        });
        serde_json::from_value(serde_json::json!({
            "day": "2026-12-30", "as_of": "2026-12-30T10:30:00+05:30", "shares": 2400,
            "rows": vec![row; rows], "missing": [missing],
            "left_out": {"untraded": 0, "unknown": 0, "filtered": 9}
        }))
        .expect("list")
    }

    fn of(sight: &Sight, chosen: &Chosen) -> Page {
        page(sight, chosen, None, ROWS, today())
    }

    fn ids(page: &Page) -> Vec<&str> {
        page.blocks.iter().map(|b| b.id.as_str()).collect()
    }

    fn part<'a>(page: &'a Page, id: &str) -> &'a Block {
        &page.blocks.iter().find(|b| b.id == id).expect("block").part
    }

    #[::core::prelude::v1::test]
    fn it_asks_often_only_while_the_market_is_open() {
        assert_eq!(stands(None, at(30, 9, 15)), OPEN);
        assert_eq!(stands(None, at(30, 15, 45)), CLOSED);
        assert_eq!(stands(None, at(27, 11, 0)), CLOSED);
        assert_eq!(stands(Some(&ScanRead::Preparing), at(27, 11, 0)), BEAT);
        assert_eq!(stands(Some(&ScanRead::SignIn), at(27, 11, 0)), OPEN);
    }

    #[::core::prelude::v1::test]
    fn each_reason_for_no_list_has_its_words() {
        for (sight, id, words) in [
            (Sight::NoEngine, "nothing", w::NEEDS_ENGINE),
            (Sight::Reading, "why", w::READING),
            (Sight::Not(ScanRead::Preparing), "why", w::PREPARING),
            (Sight::Not(ScanRead::SignIn), "why", w::SIGN_IN),
            (Sight::Not(ScanRead::Later), "why", w::LATER),
            (Sight::Not(ScanRead::Never), "why", w::NEVER),
        ] {
            let page = of(&sight, &Chosen::default());
            let Block::Empty { heading, .. } = part(&page, id) else {
                panic!("not empty");
            };
            assert_eq!(heading, words);
            // The lists stay to choose from, once there is an engine.
            assert_eq!(ids(&page).contains(&"kinds"), sight != Sight::NoEngine);
        }
    }

    #[::core::prelude::v1::test]
    fn a_row_opens_its_share_and_never_makes_up_a_change() {
        let chosen = Chosen {
            kind: Kind::Turnover,
            ..Chosen::default()
        };
        let page = of(&Sight::List(Box::new(list(1, "")), false), &chosen);
        let Block::Table { table } = part(&page, "list") else {
            panic!("not a table");
        };
        let row = &table.rows[0];
        assert_eq!(row.len(), table.columns.len());
        assert_eq!(row[0].press.as_deref(), Some("share-M&M"));
        assert_eq!(row[0].note.as_deref(), Some("Dune Mills"));
        let texts: Vec<&str> = row.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["M&M", "1,234.50", w::NOT_GIVEN, "1.2 Cr"]);
        assert_eq!(row[1].note.as_deref(), Some(w::AT_UPPER));
        assert!(!ids(&page).contains(&"more-row"));
        for kind in Kind::ALL {
            let table = table_of(kind);
            assert_eq!(table.rows[0].len(), table.columns.len());
        }
    }

    fn table_of(kind: Kind) -> Table {
        super::table(
            &list(1, ""),
            &Chosen {
                kind,
                ..Chosen::default()
            },
        )
    }

    #[::core::prelude::v1::test]
    fn a_full_list_offers_more_once_and_an_empty_one_says_why() {
        let full = Sight::List(Box::new(list(ROWS, "")), true);
        let page = of(&full, &Chosen::default());
        assert!(ids(&page).contains(&"more-row") && ids(&page).contains(&"stale"));
        let none = |missing| Sight::List(Box::new(list(0, missing)), false);
        let page = of(&none("corporate_actions"), &Chosen::default());
        assert!(ids(&page).contains(&"none") && ids(&page).contains(&"missing-0"));
        let Block::Empty { detail, .. } = part(&page, "none") else {
            panic!("not empty");
        };
        assert_eq!(detail, w::NOTHING_FILTERED_DETAIL);
        // The year's highs could not be read: that is no quiet market.
        let page = of(&none("year_range"), &Chosen::default());
        assert!(!ids(&page).contains(&"none") && ids(&page).contains(&"missing-0"));
    }

    #[::core::prelude::v1::test]
    fn filters_in_use_are_said_and_a_wrong_box_is_named() {
        let chosen = Chosen {
            filters: Filters {
                lowest: "100".into(),
                ..Filters::default()
            },
            ..Chosen::default()
        };
        let sight = Sight::Reading;
        assert!(ids(&of(&sight, &chosen)).contains(&"only"));
        assert!(!ids(&of(&sight, &Chosen::default())).contains(&"only"));
        let boxes = Boxes {
            wrong: Some(Unread::Crossed),
            ..Boxes::default()
        };
        let page = page(&sight, &chosen, Some(&boxes), ROWS, today());
        let Block::Pair { boxes } = part(&page, "boxes") else {
            panic!("no boxes");
        };
        let errors: Vec<Option<&str>> = boxes.iter().map(|b| b.field.error.as_deref()).collect();
        assert_eq!(errors, [None, Some(w::BAD_RANGE), None]);
    }

    #[::core::prelude::v1::test]
    fn what_was_chosen_comes_back_with_the_layout() {
        let chosen = Chosen {
            kind: Kind::Year,
            way: Way::Down,
            derivatives: true,
            filters: Filters::default(),
        };
        let saved = serde_json::to_value(&chosen).expect("json");
        assert_eq!(serde_json::from_value::<Chosen>(saved).ok(), Some(chosen));
        let ask = ask_of(&Chosen::default(), ROWS);
        assert_eq!(ask.list.code(), "gainers");
    }
}
