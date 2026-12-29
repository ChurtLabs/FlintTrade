//! The positions widget. In Practice it lists the open Practice positions
//! the engine reports ([`crate::practice_sheet::positions`]); with no mode
//! in effect it says where positions come from. It places no order; the
//! desk's orders go through the order gate. Its screen is NSH's
//! ([`crate::screen_host`]).

use flinttrade_screens::tracking::{
    Action, Art, Screen,
    board::{Board, Body, Cell, Summary},
    options::Figure,
};
use flinttrade_view::{
    theme::LinkColour,
    words::{desk, practice as w},
};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::screen_host::{self, Mount, ScreenPanel};

/// The name the layout knows this panel by.
pub const NAME: &str = "Positions";

/// The positions panel.
pub struct PositionsPanel {
    h: WidgetHandles,
    link: LinkColour,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl PositionsPanel {
    /// A positions widget restored from `saved`, or a new one on
    /// `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.practice, |_, _, cx| cx.notify()),
            ],
        }
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }
}

impl EventEmitter<PanelEvent> for PositionsPanel {}
impl Focusable for PositionsPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for PositionsPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(Value::Null, self.link));
        state
    }
}
impl Panel for PositionsPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_POSITIONS, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_POSITIONS.into())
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

/// The open Practice positions as a board: the account's P&L over its open
/// and booked parts, then a row per position.
#[must_use]
pub fn practice_board(practice: &crate::practice::PracticeDesk) -> Board {
    let mut board = day_board(practice);
    if crate::practice_sheet::pnl(practice.book()).is_some_and(|p| p.open_positions == 0) {
        board.body = Body::Empty {
            heading: w::NO_POSITIONS.to_owned(),
            detail: String::new(),
            art: Art::Positions,
        };
    }
    board
}

/// The day's P&L in the Practice account over its open and booked parts,
/// then a row per position, closed ones too.
#[must_use]
pub fn day_board(practice: &crate::practice::PracticeDesk) -> Board {
    let mut board = positions_board(practice);
    if let Some(pnl) = crate::practice_sheet::pnl(practice.book()) {
        let read_at = board.heading.take().and_then(|h| h.read_at);
        board.summary = Some(Summary {
            label: w::pnl_of(pnl.open_positions),
            value: pnl.total.value,
            tone: screen_host::tone(pnl.total.tone),
            read_at,
            parts: [pnl.open, pnl.booked]
                .into_iter()
                .map(|f| Figure::new(f.label, f.value).toned(screen_host::tone(f.tone)))
                .collect(),
        });
    }
    board
}

fn positions_board(practice: &crate::practice::PracticeDesk) -> Board {
    let mut board = screen_host::practice_board(
        crate::practice_sheet::positions(practice.book()),
        w::SYMBOL,
        &[
            (w::NET, 64.),
            (w::AVERAGE, 84.),
            (w::REALISED, 92.),
            (w::OPEN_PNL, 92.),
        ],
        |row| {
            let under = [
                Some(row.product),
                Some(row.exchange),
                row.note.map(Into::into),
            ];
            vec![
                Cell {
                    note: Some(under.into_iter().flatten().collect::<Vec<_>>().join(" ")),
                    ..Cell::plain(row.symbol)
                },
                Cell::plain(row.net),
                Cell::plain(row.average),
                Cell::plain(row.realised),
                Cell::toned(row.open, screen_host::tone(row.tone)),
            ]
        },
    );
    if let Body::Table(table) = &mut board.body {
        for column in table.columns.iter_mut().skip(1) {
            column.end = true;
        }
    }
    board
}

impl ScreenPanel for PositionsPanel {
    fn screen(&self, cx: &App) -> Screen {
        let practice = self.h.practice.read(cx);
        Screen::Board(if practice.in_practice() {
            practice_board(practice)
        } else {
            screen_host::empty_board(Art::Positions, desk::NO_MODE, desk::NO_POSITIONS_DETAIL)
        })
    }

    fn act(&mut self, _: Action, _: &mut Window, _: &mut Context<'_, Self>) {}
}

impl Render for PositionsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance,
            desk::WIDGET_POSITIONS,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}
