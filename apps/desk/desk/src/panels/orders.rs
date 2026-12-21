//! The orders widget. In Practice it lists today's Practice orders the
//! engine reports ([`crate::practice_sheet::orders`]). Outside Practice it
//! lists today's orders at the desk order gate, newest first, as its
//! journal keeps them: the time in IST, the mode, the instrument, the side,
//! the lots and what became of it: the gate's reason for refusing it, or
//! the engine's answer for one sent to the Practice account. It only reads:
//! nothing here places, changes or cancels an order.

use flinttrade_screens::tracking::{
    Action, Screen, Tone as Ink,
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
use serde_json::Value;

use super::WidgetHandles;
use crate::orders_view::{self, OrdersView, Tone};
use crate::screen_host::{self, Mount, ScreenPanel};

/// The name the layout knows this panel by.
pub const NAME: &str = "Orders";

/// The orders panel.
pub struct OrdersPanel {
    h: WidgetHandles,
    link: LinkColour,
    view: OrdersView,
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
        state.info = PanelInfo::panel(super::with_link(Value::Null, self.link));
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

/// Today's Practice orders as a board.
#[must_use]
pub fn practice_board(practice: &crate::practice::PracticeDesk) -> Board {
    screen_host::practice_board(
        crate::practice_sheet::orders(practice.book()),
        w::SYMBOL,
        &[
            (w::SIDE, 44.),
            (w::QTY, 56.),
            (w::TYPE, 56.),
            (w::PRICE, 84.),
            (w::FILLED_AT, 84.),
            (w::STATUS, 96.),
        ],
        |row| {
            vec![
                Cell::plain(format!("{} · {}", row.time, row.symbol)),
                Cell::plain(row.side),
                Cell::plain(row.quantity),
                Cell::plain(row.order_type),
                Cell::plain(row.price),
                Cell::plain(row.filled_at.unwrap_or_default()),
                Cell::toned(row.status, screen_host::tone(row.tone)),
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
        heading: None,
        body,
        foot: Some(desk::ORDERS_DETAIL.to_owned()),
    }
}

impl ScreenPanel for OrdersPanel {
    fn screen(&self, cx: &App) -> Screen {
        let practice = self.h.practice.read(cx);
        Screen::Board(if practice.in_practice() {
            practice_board(practice)
        } else {
            journal_board(&self.view)
        })
    }

    fn act(&mut self, _: Action, _: &mut Window, _: &mut Context<'_, Self>) {}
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
