//! The orders widget. In Practice it lists today's Practice orders the
//! engine reports ([`crate::practice_sheet::orders`]); in Live, today's at the
//! broker Live orders go to ([`live_sheet::orders`]). With no mode it
//! lists today's orders at the desk order gate, newest first, as its
//! journal keeps them: the time in IST, the mode, the instrument, the side,
//! the lots and what became of it: the gate's reason for refusing it, or
//! the engine's answer for one sent to the Practice account. An order that
//! may still fill has a Cancel button, which the desk's order gate acts on;
//! nothing here sends anything itself.

use flinttrade_desk_core::{cancel_order, live_sheet};
use flinttrade_screens::tracking::{
    Action, Art, Choice, Choices, Group, Screen, Tone as Ink,
    board::{Board, Body, Cell, Column, Table},
};
use flinttrade_view::{
    theme::LinkColour,
    words::{desk, glossary, practice as w, settings},
};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::{Value, json};

use super::WidgetHandles;
use crate::orders_view::{self, OrdersView, Tone};
use crate::screen_host::{self, Mount, ScreenPanel};

/// The name the layout knows this panel by.
pub const NAME: &str = "Orders";

/// The saved setting that shows every order of the day.
const ALL: &str = "all";

/// The orders panel.
pub struct OrdersPanel {
    h: WidgetHandles,
    link: LinkColour,
    view: OrdersView,
    /// In Practice and Live: every order of the day, not only the open ones.
    all: bool,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl OrdersPanel {
    /// An orders widget restored from `saved`, or a new one on
    /// `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let on_account = cx.observe(&h.account, |this, _, cx| this.refresh(cx));
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        let mut panel = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            view: OrdersView::default(),
            all: saved.is_some_and(|v| v[ALL] == true),
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![
                on_account,
                on_look,
                cx.observe(&h.practice, |_, _, cx| cx.notify()),
            ],
        };
        panel.refresh(cx);
        panel
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let today = crate::top_bar::now().date();
        self.view = orders_view::build(self.h.account.read(cx).journal(), today);
        cx.notify();
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }
}

impl EventEmitter<PanelEvent> for OrdersPanel {}
impl Focusable for OrdersPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for OrdersPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(json!({ ALL: self.all }), self.link));
        state
    }
}
impl Panel for OrdersPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_ORDERS, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_ORDERS.into())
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

/// The open orders and every order of the day, `all` when the latter shows.
fn tabs(all: bool) -> Choices {
    let tab = |label: &str, chosen: bool| Choice {
        label: label.to_owned(),
        chosen,
    };
    Choices {
        group: Group::Tab,
        choices: vec![tab(w::OPEN_ORDERS, !all), tab(w::TODAYS_ORDERS, all)],
    }
}

/// Today's orders at the broker Live orders go to, whichever app they came
/// from: `all` of them or the open ones, under their two tabs.
#[must_use]
pub fn live_board(practice: &crate::practice::PracticeDesk, all: bool) -> Board {
    let book = practice.live_book();
    let sheet = live_sheet::orders(
        book,
        practice.live_account().map(|a| a.name.as_str()),
        all,
        practice.cancelling(),
    );
    let mut board = super::portfolio::sheet_board(sheet, None, Art::Orders);
    board.tabs = Some(tabs(all));
    board.foot = board.foot.or_else(|| live_sheet::read_at(book));
    board
}

/// Today's Practice orders as a board, `all` of them or the open ones,
/// under their two tabs.
#[must_use]
pub fn practice_board(practice: &crate::practice::PracticeDesk, all: bool) -> Board {
    use crate::practice_sheet::{open_only, orders};
    let sheet = orders(practice.book());
    let sheet = if all { sheet } else { open_only(sheet) };
    let none = matches!(sheet.body, Err(w::NO_ORDERS | w::NO_OPEN_ORDERS));
    let mut board = orders_board(sheet, practice.cancelling());
    if let (true, Body::Note { text }) = (none, &board.body) {
        board.body = Body::Empty {
            heading: text.clone(),
            detail: String::new(),
            art: Art::Orders,
        };
    }
    board.tabs = Some(tabs(all));
    board.foot = board.heading.take().and_then(|h| h.read_at);
    board
}

fn orders_board(
    sheet: crate::practice_sheet::Sheet<flinttrade_view::practice::OrderRow>,
    asked: &[String],
) -> Board {
    screen_host::practice_board(
        sheet,
        w::SYMBOL,
        &[
            (w::SIDE, 44.),
            (w::QTY, 56.),
            (w::TYPE, 56.),
            (w::PRICE, 84.),
            (w::FILLED_AT, 84.),
            (w::STATUS, 96.),
            ("", 84.),
        ],
        |row| {
            let (cancel, press) = cancel_order::button(&row.id, row.open, asked);
            vec![
                Cell::plain(format!("{} · {}", row.time, row.symbol)),
                Cell::plain(row.side),
                Cell::plain(row.quantity),
                Cell::plain(row.order_type),
                Cell::plain(row.price),
                Cell::plain(row.filled_at.unwrap_or_default()),
                Cell::toned(row.status, screen_host::tone(row.tone)),
                Cell {
                    press,
                    ..Cell::plain(cancel)
                },
            ]
        },
    )
}

/// The order gate's journal of today's orders as a board, with its note at
/// the foot.
#[must_use]
pub fn journal_board(view: &OrdersView) -> Board {
    let column = |title: &str, width: f32| Column {
        title: title.to_owned(),
        width,
        ..Column::default()
    };
    let body = if view.rows.is_empty() {
        Body::Empty {
            heading: desk::NO_ORDERS.to_owned(),
            detail: desk::NO_ORDERS_DETAIL.to_owned(),
            art: Art::Orders,
        }
    } else {
        Body::Table(Table {
            columns: vec![
                Column {
                    numbers: true,
                    ..column(desk::TIME, 76.)
                },
                column(settings::MODE, 72.),
                Column {
                    grow: true,
                    ..column(desk::INSTRUMENT, 120.)
                },
                column(desk::SIDE, 44.),
                Column {
                    end: true,
                    numbers: true,
                    ..column(glossary::LOTS, 40.)
                },
                column(desk::STATUS, 180.),
                Column {
                    small: true,
                    ..column(desk::PLACED_WITH, 56.)
                },
            ],
            rows: view
                .rows
                .iter()
                .map(|r| {
                    let ink = match r.tone {
                        Tone::Refused => Ink::Down,
                        Tone::Filled => Ink::Up,
                        Tone::Open => Ink::Plain,
                    };
                    vec![
                        Cell::plain(r.time.clone()),
                        Cell::plain(r.mode),
                        Cell::plain(r.symbol.clone()),
                        Cell::plain(r.side.clone()),
                        Cell::plain(r.lots.clone()),
                        Cell {
                            text: r.outcome.to_owned(),
                            tone: ink,
                            note: Some(r.reason.clone()),
                            press: None,
                        },
                        Cell::toned(r.source, Ink::Muted),
                    ]
                })
                .collect(),
        })
    };
    Board {
        body,
        foot: Some(desk::ORDERS_DETAIL.to_owned()),
        ..Board::default()
    }
}

impl ScreenPanel for OrdersPanel {
    fn shows_amounts(&self) -> bool {
        true
    }

    fn screen(&self, cx: &App) -> Screen {
        let practice = self.h.practice.read(cx);
        Screen::Board(if practice.in_practice() {
            practice_board(practice, self.all)
        } else if practice.in_live() {
            live_board(practice, self.all)
        } else {
            journal_board(&self.view)
        })
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Action::Press { id } = &action
            && let Some(id) = id.strip_prefix(cancel_order::PRESS)
        {
            crate::order_gate::cancel(id, window, cx);
            return;
        }
        let Action::Choose {
            group: Group::Tab,
            index,
        } = action
        else {
            return;
        };
        let all = index == 1;
        if all != self.all {
            self.all = all;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }
}

impl Render for OrdersPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance,
            desk::WIDGET_ORDERS,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}
