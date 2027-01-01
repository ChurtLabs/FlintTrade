//! The positions widget. In Practice it lists the open Practice positions
//! the engine reports ([`crate::practice_sheet::positions`]); in Live, those
//! at the broker Live orders go to ([`live_sheet::positions`]); with no mode
//! in effect it says where positions come from. A row's Close button hands
//! the order that closes it to the order gate ([`close_position`]); nothing
//! here sends anything itself. The net Greeks of what is held are at the
//! foot ([`position_greeks`]). Its screen is NSH's
//! ([`crate::screen_host`]).

use std::collections::BTreeSet;

use flinttrade_desk_core::{
    close_position::{self, Closer, Held},
    kept_stops, live_sheet,
    portfolio_view::{self, CloseCell, RowEnds},
    position_greeks,
};
use flinttrade_screens::tracking::{
    Action, Art, Screen,
    board::{Board, Body, Cell, Column, Summary},
    options::Figure,
};
use flinttrade_view::{
    engine::{AccountPosition, PracticePosition},
    theme::LinkColour,
    words::{self, desk, practice as w},
};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    app::Desk,
    instrument::Instrument,
    practice::PracticeDesk,
    screen_host::{self, Mount, ScreenPanel},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Positions";

/// The positions panel.
pub struct PositionsPanel {
    h: WidgetHandles,
    link: LinkColour,
    mount: Option<Mount>,
    focus: FocusHandle,
    /// Each open position's Close cell as last drawn, so that a tick which
    /// changes none draws nothing.
    closes: Vec<(&'static str, Option<String>)>,
    /// The net Greeks as last drawn.
    greeks: Option<String>,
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
        // The live prices stop streaming what is held once it closes.
        let id = cx.entity_id().as_u64();
        let bus = h.links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| l.chain_shows(id, None, cx));
        })
        .detach();
        let mut this = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            mount: None,
            focus: cx.focus_handle(),
            closes: Vec::new(),
            greeks: None,
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.practice, |this: &mut Self, _, cx| {
                    this.follow(cx);
                    cx.notify();
                }),
                cx.observe(&h.market, |this: &mut Self, _, cx| this.follow(cx)),
                cx.observe(&h.account, |this: &mut Self, _, cx| this.follow(cx)),
                cx.observe(&h.kept_stops, |_, _, cx| cx.notify()),
            ],
        };
        this.follow(cx);
        this
    }

    /// Asks the live prices to stream what is held, so that it can be
    /// closed, and draws again when a Close button came, went or was
    /// pressed.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        let held = held(self.h.practice.read(cx));
        let closer = closer(&self.h, cx);
        let shown: BTreeSet<Instrument> = held
            .iter()
            .filter_map(|held| held.watched(closer.book))
            .flat_map(|one| {
                let future = one.written_on().map(Instrument::future);
                std::iter::once(one).chain(future)
            })
            .collect();
        let closes: Vec<_> = held.iter().map(|held| closer.cell(Some(held))).collect();
        let greeks = position_greeks::words(&held, &self.h.market.read(cx).live);
        let id = cx.entity_id().as_u64();
        self.h.links.update(cx, |l, cx| {
            l.chain_shows(id, Some(shown).filter(|s| !s.is_empty()), cx);
        });
        if closes != self.closes || greeks != self.greeks {
            self.closes = closes;
            self.greeks = greeks;
            cx.notify();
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

/// The name the engine's list of stops knows a position by.
fn stop_key(p: &AccountPosition) -> String {
    let symbol = p.contract.as_ref().unwrap_or(&p.symbol);
    kept_stops::key(symbol, &p.exchange, &p.product)
}

/// The open positions of the mode in effect, in the order they were read.
fn held(practice: &PracticeDesk) -> Vec<Held> {
    if practice.in_live() {
        let read = practice.live_book().and_then(|b| b.positions.read());
        return read.map_or_else(Vec::new, |list| {
            list.rows.iter().filter_map(Held::broker).collect()
        });
    }
    practice
        .positions()
        .filter(|_| practice.in_practice())
        .map_or_else(Vec::new, |p| {
            p.positions.iter().filter_map(Held::practice).collect()
        })
}

/// What tells a Practice position from every other one.
#[must_use]
pub fn held_key(p: &PracticePosition) -> String {
    format!("{}:{}:{}", p.exchange, p.symbol, p.product)
}

/// What decides a row's Close button now.
fn closer<'a>(h: &WidgetHandles, cx: &'a App) -> Closer<'a> {
    crate::practice::closer_of(h.practice.read(cx), h.market.read(cx), h.account.read(cx))
}

/// What a row's Manage button posts, before the position's own key.
const MANAGE: &str = "manage:";

/// `board`, of the Practice positions, with Manage and Close on each row.
fn with_closes(mut board: Board, practice: &PracticeDesk, closer: &Closer<'_>) -> Board {
    if let (Body::Table(table), Some(read)) = (&mut board.body, practice.positions()) {
        for _ in 0..2 {
            table.columns.push(Column {
                width: 72.,
                end: true,
                ..Column::default()
            });
        }
        for (row, position) in table.rows.iter_mut().zip(&read.positions) {
            let open = position.net_qty != 0 && position.expired != Some(true);
            row.push(if open {
                Cell::press(
                    words::position::MANAGE,
                    format!("{MANAGE}{}", held_key(position)),
                )
            } else {
                Cell::plain("")
            });
            let (text, press) = closer.cell(Held::practice(position).as_ref());
            row.push(Cell {
                press,
                ..Cell::plain(text)
            });
        }
    }
    board
}

/// The open Practice positions as a board: the account's P&L over its open
/// and booked parts, then a row per position.
#[must_use]
pub fn practice_board(practice: &PracticeDesk) -> Board {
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

/// The positions at the broker Live orders go to, whichever app they came
/// from, each with the cells `ends` gives it.
#[must_use]
pub fn live_board(practice: &PracticeDesk, ends: RowEnds<'_>) -> Board {
    let book = practice.live_book();
    super::portfolio::sheet_board(
        live_sheet::positions(book, practice.live_account().map(|a| a.name.as_str()), ends),
        live_sheet::read_at(book),
        Art::Positions,
    )
}

/// The day's P&L in the Practice account over its open and booked parts,
/// then a row per position, closed ones too.
#[must_use]
pub fn day_board(practice: &PracticeDesk) -> Board {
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

fn positions_board(practice: &PracticeDesk) -> Board {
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
    fn shows_amounts(&self) -> bool {
        true
    }

    fn screen(&self, cx: &App) -> Screen {
        let practice = self.h.practice.read(cx);
        let mut board = if practice.in_practice() {
            with_closes(practice_board(practice), practice, &closer(&self.h, cx))
        } else if practice.in_live() {
            let closer = closer(&self.h, cx);
            let close: CloseCell<'_> = &|p| closer.cell(Held::broker(p).as_ref());
            let stops = self.h.kept_stops.read(cx);
            let account = practice.live_account().map(|account| &account.id);
            let stop = |p: &AccountPosition| {
                let named = stop_key(p);
                let cover = account
                    .filter(|_| !p.quantity.is_zero())
                    .and_then(|account| stops.cover(account, &named));
                kept_stops::cell(cover.as_ref(), &named)
            };
            let known = account.is_some_and(|account| stops.knows(account));
            let stop: Option<&dyn Fn(&AccountPosition) -> portfolio_view::Cell> =
                if known { Some(&stop) } else { None };
            live_board(
                practice,
                RowEnds {
                    stop,
                    close: Some(close),
                },
            )
        } else {
            screen_host::empty_board(Art::Positions, desk::NO_MODE, desk::NO_POSITIONS_DETAIL)
        };
        if let Some(greeks) = &self.greeks {
            board.foot = Some(greeks.clone());
        }
        Screen::Board(board)
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Action::Press { id } = &action else {
            return;
        };
        if let Some(named) = id.strip_prefix(kept_stops::PRESS) {
            let account = self.h.practice.read(cx).live_account();
            if let Some(account) = account.map(|account| account.id.clone()) {
                let at = (account, named.to_owned());
                self.h.kept_stops.update(cx, |stops, cx| stops.want(at, cx));
                Desk::global(cx).update(cx, Desk::open_kept_stops);
            }
            return;
        }
        if let Some(key) = id.strip_prefix(MANAGE) {
            let key = key.to_owned();
            Desk::global(cx).update(cx, |desk, cx| desk.open_position(key, cx));
            return;
        }
        let Some(key) = id.strip_prefix(close_position::PRESS) else {
            return;
        };
        let closer = closer(&self.h, cx);
        let order = held(self.h.practice.read(cx))
            .iter()
            .find(|held| held.key() == key)
            .and_then(|held| closer.order(held));
        if let Some(order) = order {
            crate::order_gate::submit(order, window, cx);
        }
    }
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
