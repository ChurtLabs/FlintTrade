//! The portfolio widget: what a broker account holds, its positions, its
//! money for trading and its pledged holdings, read through the engine
//! while the desk is signed in to it
//! ([`flinttrade_desk_core::portfolio_view`]). It reads a real account and
//! changes nothing in it: it places no order. Its screen is NSH's
//! ([`crate::screen_host`]).

use std::time::Duration;

use flinttrade_desk_core::{
    engine::client::{AccountId, Held, LinkError, PortfolioSnapshot},
    portfolio_view::{self as view, Tab},
};
use flinttrade_screens::tracking::{
    Action, Art, Choice, Choices, Group, Screen, Tone,
    board::{Board, Body, Cell, Column, Summary, Table},
    options::Figure,
};
use flinttrade_view::{
    en_in,
    engine::FundedShares,
    theme::LinkColour,
    words::{desk, portfolio as w},
};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    engine::{EngineLink, now_ist},
    screen_host::{self, Mount, OnShow, ScreenPanel},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Portfolio";

/// How often the account is read. The engine asks the broker each time, so
/// this is slower than the desk's own reads.
const POLL: Duration = Duration::from_secs(30);

/// The portfolio panel.
pub struct PortfolioPanel {
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    /// The last answer, with the link generation it was read with.
    read: Option<(u64, PortfolioSnapshot)>,
    /// The account the person chose, until the desk closes.
    picked: Option<AccountId>,
    tab: Tab,
    /// The shares an account's broker lends on, read once its tab is open.
    funded: Option<(AccountId, Held<FundedShares>)>,
    /// What is typed to look one of them up.
    find: String,
    reading: Option<Task<()>>,
    reading_funded: Option<Task<()>>,
    on_show: OnShow,
    mount: Option<Mount>,
    focus: FocusHandle,
    _poll: Task<()>,
    _subs: Vec<Subscription>,
}

impl PortfolioPanel {
    /// A portfolio widget.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        let engine = h.practice.read(cx).engine().clone();
        let poll = cx.spawn(async move |this, cx| {
            loop {
                let read = this.update(cx, |this, cx| {
                    // A broker slower than the poll still gets to answer, and
                    // one that is not on show does not ask it.
                    let wanted = this.on_show.seen() || this.read.is_none();
                    if wanted && this.reading.is_none() {
                        this.refresh(cx);
                    }
                });
                if read.is_err() {
                    break;
                }
                cx.background_executor().timer(POLL).await;
            }
        });
        Self {
            h: h.clone(),
            read: None,
            picked: None,
            tab: Tab::default(),
            funded: None,
            find: String::new(),
            reading: None,
            reading_funded: None,
            on_show: OnShow::default(),
            mount: None,
            focus: cx.focus_handle(),
            _poll: poll,
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&engine, |this, _, cx| this.follow(cx)),
            ],
            engine,
        }
    }

    /// Follows the link: reads at once with a new session, and forgets the
    /// account when there is none, so a signed-out desk shows no holding.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        match self.engine.read(cx).reader() {
            Some(reader) => {
                let current = self.read.as_ref().map(|(g, _)| *g);
                if current != Some(reader.generation) && self.reading.is_none() {
                    self.refresh(cx);
                }
            }
            None => {
                self.read = None;
                self.reading = None;
                self.picked = None;
                self.forget_funded();
            }
        }
        cx.notify();
    }

    /// Reads the account now; a read already on its way is dropped.
    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        let (now, picked) = (now_ist(), self.picked.clone());
        let job = cx.background_executor().spawn(async move {
            reader
                .client
                .portfolio_and_loans(&reader.session, picked.as_ref(), now)
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                this.answer(generation, result, cx);
                cx.notify();
            });
        }));
    }

    fn forget_funded(&mut self) {
        self.funded = None;
        self.reading_funded = None;
    }

    /// Reads the shares the broker lends on, while they are shown and not in.
    fn read_funded(&mut self, cx: &mut Context<'_, Self>) {
        let shown = self.read.as_ref();
        let Some(id) = shown.and_then(|(_, read)| view::listed_account(read)) else {
            return;
        };
        let stands = matches!(&self.funded, Some((of, Held::Read(_))) if of == id);
        if self.tab != Tab::Fundable || stands || self.reading_funded.is_some() {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let (generation, id) = (reader.generation, id.clone());
        let job = cx.background_executor().spawn(async move {
            let told = reader.client.funded_shares(&reader.session, &id);
            told.map(|told| (id, told))
        });
        self.reading_funded = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading_funded = None;
                match result {
                    Ok(told) => this.funded = Some(told),
                    Err(error) => {
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn answer(
        &mut self,
        generation: u64,
        result: Result<PortfolioSnapshot, LinkError>,
        cx: &mut Context<'_, Self>,
    ) {
        if self.engine.read(cx).reader().map(|r| r.generation) != Some(generation) {
            return;
        }
        match result {
            Ok(snapshot) => {
                self.read = Some((generation, snapshot));
                self.read_funded(cx);
            }
            Err(error) => {
                let engine = self.engine.clone();
                engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
            }
        }
    }

    fn view(&self) -> view::View {
        let read = self.read.as_ref().map(|(_, read)| read);
        let mut shown = view::view(read, self.picked.as_ref(), self.tab);
        let held = read.and_then(|read| read.held.as_ref());
        if let (Tab::Fundable, Some((id, told)), Some(held)) = (self.tab, &self.funded, held)
            && *id == held.id
            && !shown.tabs.is_empty()
        {
            shown.sheet = view::fundable(told, held, &self.find);
            if let Held::Read(list) = told {
                shown.read_at = Some(w::list_of(&en_in::date(list.as_of)));
            }
        }
        shown
    }
}

impl EventEmitter<PanelEvent> for PortfolioPanel {}
impl Focusable for PortfolioPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for PortfolioPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(Value::Null, LinkColour::Unlinked));
        state
    }
}
impl Panel for PortfolioPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_PORTFOLIO,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_PORTFOLIO.into())
    }
}

const fn tone(tone: view::Tone) -> Tone {
    match tone {
        view::Tone::Plain => Tone::Plain,
        view::Tone::Quiet => Tone::Muted,
        view::Tone::Up => Tone::Up,
        view::Tone::Down => Tone::Down,
    }
}

/// `sheet` as a board, read at `read_at`; an empty one is drawn with `art`.
#[must_use]
pub fn sheet_board(sheet: view::Sheet, read_at: Option<String>, art: Art) -> Board {
    let body = match sheet.body {
        view::Body::Table { columns, rows } => Body::Table(Table {
            columns: columns
                .into_iter()
                .enumerate()
                .map(|(i, (title, width))| Column {
                    title: title.to_owned(),
                    width,
                    grow: i == 0,
                    end: i > 0,
                    numbers: i > 0,
                    ..Column::default()
                })
                .collect(),
            rows: rows
                .into_iter()
                .map(|row| {
                    row.into_iter()
                        .map(|cell| Cell {
                            text: cell.text,
                            tone: tone(cell.tone),
                            note: cell.note,
                            press: cell.press,
                        })
                        .collect()
                })
                .collect(),
        }),
        view::Body::Empty { heading, detail } => Body::Empty {
            heading,
            detail,
            art,
        },
        view::Body::Note(text) => Body::Note { text },
    };
    Board {
        summary: sheet.summary.map(|(total, parts)| Summary {
            label: total.label,
            value: total.value,
            tone: tone(total.tone),
            read_at,
            parts: parts
                .into_iter()
                .map(|f| Figure::new(f.label, f.value).toned(tone(f.tone)))
                .collect(),
        }),
        body,
        foot: sheet.foot,
        ..Board::default()
    }
}

/// The widget's view as a board, `tab` the one shown.
fn board(view: view::View, tab: Tab) -> Board {
    let choices = |group, list: Vec<(String, bool)>| {
        (!list.is_empty()).then(|| Choices {
            group,
            choices: list
                .into_iter()
                .map(|(label, chosen)| Choice { label, chosen })
                .collect(),
        })
    };
    let tabs = view
        .tabs
        .into_iter()
        .zip(Tab::ALL)
        .map(|(label, one)| (label, one == tab))
        .collect();
    Board {
        find: (tab == Tab::Fundable && view.sheet.summary.is_some())
            .then(|| w::FUNDABLE_FIND.to_owned()),
        tabs: choices(Group::Tab, tabs),
        account: choices(Group::Account, view.accounts),
        ..sheet_board(view.sheet, view.read_at, Art::Box)
    }
}

impl ScreenPanel for PortfolioPanel {
    fn shows_amounts(&self) -> bool {
        true
    }

    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        Screen::Board(if self.engine.read(cx).reader().is_none() {
            screen_host::empty_board(Art::Box, w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL)
        } else {
            board(self.view(), self.tab)
        })
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Choose {
                group: Group::Tab,
                index,
            } => {
                if let Some(&tab) = Tab::ALL.get(index) {
                    self.tab = tab;
                    self.find.clear();
                    self.read_funded(cx);
                    cx.notify();
                }
            }
            Action::Choose {
                group: Group::Account,
                index,
            } => {
                let picked = self
                    .read
                    .as_ref()
                    .and_then(|(_, read)| view::account_at(read, index));
                if picked.is_some() && picked != self.picked {
                    self.picked = picked;
                    self.forget_funded();
                    if self.tab == Tab::Fundable {
                        // Another broker may have no such list.
                        self.tab = Tab::default();
                    }
                    self.refresh(cx);
                    cx.notify();
                }
            }
            Action::FindShare { text } => {
                self.find = text;
                cx.notify();
            }
            _ => {}
        }
    }
}

impl Render for PortfolioPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.on_show.drawn();
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance,
            desk::WIDGET_PORTFOLIO,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}
