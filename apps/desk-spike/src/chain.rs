//! Streaming option chain in a data table. Every tick reprices all strikes.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    dock::{BasePanel, Panel, PanelEvent},
    table::{Column, DataTable, TableDelegate, TableState},
};
use gpui_kit::*;

use crate::{feed::ChainRow, market::Market};

const HEADERS: [&str; 9] = [
    "Call OI", "Call IV", "Call Δ", "Call LTP", "Strike", "Put LTP", "Put Δ", "Put IV", "Put OI",
];

pub struct Chain {
    rows: Vec<ChainRow>,
    forward: f64,
    atm: f64,
}

impl TableDelegate for Chain {
    fn columns_count(&self, _: &App) -> usize {
        HEADERS.len()
    }
    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }
    fn column(&self, col: usize, _: &App) -> Column {
        let c = Column::new(HEADERS[col], HEADERS[col]).width(px(if col == 4 { 84. } else { 76. }));
        if col == 4 {
            c.text_center()
        } else {
            c.text_right()
        }
    }
    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let r = &self.rows[row];
        let theme = cx.theme();
        let itm = if col < 4 {
            r.strike < self.forward
        } else {
            r.strike > self.forward
        };
        let text = match col {
            0 => lakhs(r.call.oi),
            1 => format!("{:.1}", r.call.iv * 100.0),
            2 => format!("{:.2}", r.call.delta),
            3 => format!("{:.2}", r.call.ltp),
            4 => format!("{:.0}", r.strike),
            5 => format!("{:.2}", r.put.ltp),
            6 => format!("{:.2}", r.put.delta),
            7 => format!("{:.1}", r.put.iv * 100.0),
            _ => lakhs(r.put.oi),
        };
        let cell = div().w_full().child(text);
        if col == 4 {
            let atm = (r.strike - self.atm).abs() < 1e-6;
            cell.font_weight(if atm {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(if atm { theme.primary } else { theme.foreground })
        } else if itm {
            cell.bg(theme.muted.opacity(0.5))
                .text_color(theme.foreground)
        } else {
            cell.text_color(theme.foreground)
        }
    }
}

fn lakhs(oi: u64) -> String {
    format!("{:.1}L", oi as f64 / 100_000.0)
}

pub struct ChainPanel {
    table: Entity<TableState<Chain>>,
    focus: FocusHandle,
    _sub: Subscription,
}

impl ChainPanel {
    pub fn new(market: Entity<Market>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let feed = &market.read(cx).feed;
        let chain = Chain {
            rows: feed.chain.clone(),
            forward: feed.ltp,
            atm: feed.atm_strike,
        };
        let atm_row = chain
            .rows
            .iter()
            .position(|r| (r.strike - chain.atm).abs() < 1e-6)
            .unwrap_or(0);
        let table = cx.new(|cx| {
            let mut state = TableState::new(chain, window, cx);
            // Open with the at-the-money strike near the top.
            state.scroll_to_row(atm_row.saturating_sub(3), cx);
            state
        });
        let handle = table.clone();
        let _sub = cx.observe(&market, move |_, market, cx| {
            let feed = &market.read(cx).feed;
            let (rows, forward, atm) = (feed.chain.clone(), feed.ltp, feed.atm_strike);
            handle.update(cx, |t, cx| {
                let d = t.delegate_mut();
                d.rows = rows;
                d.forward = forward;
                d.atm = atm;
                cx.notify();
            });
        });
        Self {
            table,
            focus: cx.focus_handle(),
            _sub,
        }
    }
}

impl EventEmitter<PanelEvent> for ChainPanel {}
impl Focusable for ChainPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for ChainPanel {
    fn panel_name(&self) -> &'static str {
        "Chain"
    }
}
impl Panel for ChainPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Option chain · synthetic"
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Chain".into())
    }
}
impl Render for ChainPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        DataTable::new(&self.table)
            .stripe(true)
            .bordered(true)
            .small()
    }
}
